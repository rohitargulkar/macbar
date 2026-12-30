//! Spotlight: a search field in the middle of the screen, as on macOS. Typing lists apps,
//! open windows, settings, files and folders, sums, what it can be told to do (`actions.rs`)
//! and a web search as you go, and what was used lately before that. Return opens the one
//! marked (Ctrl+Return shows a file in its folder, Ctrl+Y a preview of it), the arrows and the
//! wheel go through them, Ctrl+1 switches to Apps, Ctrl+2 to files and folders only, Ctrl+4 to
//! the clipboard history, whose copies Return pastes, and Esc or a click elsewhere puts it
//! away. It opens with Win+S, or with a tap of the Windows key if that's chosen in Settings.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use tiny_skia::{BlendMode, Color, IntRect, Paint, Pixmap, PixmapPaint, Transform};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW, IShellItem, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_IDLIST, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHCreateItemFromParsingName,
    SHELLEXECUTEINFOW, SHGetIDListFromObject, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetForegroundWindow, IDC_ARROW, IDC_IBEAM, IsWindowVisible,
    PostMessageW, SW_HIDE, SW_SHOWNORMAL, SWP_SHOWWINDOW, SetForegroundWindow, ShowWindow,
    WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::{HSTRING, w};

use crate::actions::Action;
use crate::clipboard::Clip;
use crate::field::{Change, Field, Place};
use crate::menu::Icon;
use crate::render::Canvas;
use crate::render::rounded_rect;
use crate::search::{self, Entry, Hit, Kind, Line, MACBAR_SETTINGS};
use crate::surface::Surface;
use crate::text;
use crate::units::Answer;

/// Posted when the apps and files have been gathered again, to search them.
const WM_GATHERED: u32 = WM_APP + 1;
/// An icon a result was waiting for is there (see `ask_for_icon`).
const WM_ICON: u32 = WM_APP + 2;
const CARET_TIMER: usize = 1;
/// Asks for the front again while Windows holds it back, as it can while Win is still down.
const FOCUS_TIMER: usize = 2;
const FOCUS_TRIES: u32 = 12;
/// Put away this long, Spotlight lets go of its pictures and its index of apps and files:
/// some 5 MB. Opened again, it gathers them anew in a moment, as it does every minute anyway.
const TRIM_TIMER: usize = 3;
const TRIM_MS: u32 = 120_000;
/// Pastes what was picked from the clipboard history once the app it's for is in front again.
const PASTE_TIMER: usize = 4;
const PASTE_MS: u32 = 40;
const PASTE_TRIES: u32 = 15;
/// How many recent apps and how many documents are listed.
pub const RECENTS: usize = 4;

/// Sizes at 100% scaling.
const WIDTH: f32 = 660.0;
/// The field is a capsule while it's alone, and its curve stays the panel's corners as the
/// results open under it.
const FIELD: f32 = 54.0;
const HEADING: f32 = 24.0;
const ROW: f32 = 36.0;
const ICON: f32 = 28.0;
/// The tallest the list gets before it scrolls: some ten results and their headings.
const LIST: f32 = 452.0;
/// How far a notch of the wheel moves it.
const NOTCH: f32 = 108.0;
/// Under the list, where it says what the keys do.
const FOOT: f32 = 32.0;
/// The room between the panel's edge and the marked row, at the sides.
const INSET: f32 = 10.0;
/// From the panel's edge to the icons and headings, and to the words at the right.
const EDGE: f32 = 20.0;
/// From the panel's edge to the results' names, and to what's typed above them.
const NAMES: f32 = EDGE + ICON + 10.0;
/// Under the line below the field.
const GAP: f32 = 4.0;
/// The magnifying glass in the field, as a share of the menu bar's.
const FIELD_GLASS: f32 = 1.4;
/// How strong headings and the words at the right are, beside the names.
const PLACEHOLDER: f32 = 0.5;
/// Room around the panel for its shadow.
const MARGIN: f32 = 24.0;

/// What Spotlight asks of the dock.
pub struct Host {
    /// Open Macbar's settings window.
    pub settings: fn(),
    /// Do what Spotlight was told to.
    pub act: fn(Action),
    /// The apps and documents opened lately, newest first.
    pub recents: fn() -> Vec<Entry>,
    /// The windows open now, the one last used first.
    pub windows: fn() -> Vec<Entry>,
}

thread_local! {
    static SPOT: RefCell<Option<Spot>> = const { RefCell::new(None) };
    static SOURCES: Cell<search::Sources> = const { Cell::new(search::Sources::ALL) };
    static ENGINE: Cell<crate::settings::SearchEngine> =
        const { Cell::new(crate::settings::SearchEngine::Automatic) };
}

struct Spot {
    hwnd: HWND,
    host: Host,
    scale: f32,
    surface: Option<Surface>,
    field: Field,
    lines: Vec<Line>,
    /// The line marked, always a hit.
    selected: Option<usize>,
    /// How far down the list is scrolled, in pixels.
    scroll: f32,
    /// The host's recent things and open windows, asked for once each time Spotlight opens,
    /// when they're first wanted.
    recents: Option<Vec<Entry>>,
    windows: Option<Vec<Entry>>,
    /// The mouse button went down in the field and is held, to select in it.
    picking: bool,
    /// The window to paste into, and the tries left at it being in front.
    paste: Option<(HWND, u32)>,
    visible: bool,
    /// Tries left at taking the front.
    focus_tries: u32,
    /// The window in front before Spotlight opened, given back when it's put away.
    previous: Option<HWND>,
    /// The panel's top-left corner on screen.
    origin: POINT,
    /// How tall the panel may be before it runs off the bottom of the screen.
    room: f32,
    last_mouse: (i32, i32),
    icons: HashMap<String, Option<Pixmap>>,
    /// Rendered text by words, size, boldness, whether it was for the dark look and the room
    /// it had, each picture only as wide as its words.
    texts: HashMap<(String, u32, bool, bool, u32), text::Rendered>,
    /// Searching the clipboard history (Ctrl+4) rather than everything.
    clipboard: bool,
    /// Searching only files and folders (Ctrl+2) rather than everything.
    files: bool,
    glass: crate::glass::Glass,
    /// What was on the screen where Spotlight opened, which its edge bends.
    behind: Option<crate::lens::Picture>,
    coming: crate::fade::Coming,
}

/// Opens Spotlight, or puts it away if it's open, as Cmd+Space does.
pub fn toggle(host: Host) {
    let open = SPOT.with_borrow(|s| s.as_ref().is_some_and(|s| s.visible));
    if open {
        dismiss();
    } else {
        show(host);
    }
}

fn show(host: Host) {
    let _span = crate::trace::Span::new("opening the search box");
    register_class();
    let created = SPOT.with_borrow(|s| s.is_some());
    if !created {
        let hwnd = crate::win::popup(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("MacbarSpotlight"),
            w!("Spotlight"),
        );
        let Ok(hwnd) = hwnd else { return };
        SPOT.set(Some(Spot {
            hwnd,
            host,
            scale: unsafe { GetDpiForSystem() } as f32 / 96.0,
            surface: None,
            field: Field::default(),
            lines: Vec::new(),
            selected: None,
            scroll: 0.0,
            recents: None,
            windows: None,
            picking: false,
            paste: None,
            visible: false,
            focus_tries: 0,
            previous: None,
            origin: POINT::default(),
            room: f32::MAX,
            last_mouse: (-1, -1),
            icons: HashMap::new(),
            texts: HashMap::new(),
            clipboard: false,
            files: false,
            glass: crate::glass::Glass::new(crate::glass::PANEL),
            behind: None,
            coming: Default::default(),
        }));
    }
    let front = unsafe { GetForegroundWindow() };
    let Some(hwnd) = with(|s| {
        s.previous = usable_previous(front, s.hwnd);
        s.visible = true;
        s.clipboard = false;
        s.files = false;
        s.paste = None;
        s.field.caret_on = true;
        // The last search stays, marked so typing replaces it, as on macOS.
        s.field.select_all();
        s.place();
        s.look_behind();
        s.coming.start(s.hwnd);
        s.search();
        s.hwnd
    }) else {
        return;
    };
    crate::win::stop_timer(hwnd, TRIM_TIMER);
    let raw = hwnd.0 as isize;
    search::refresh(move || unsafe {
        let _ = PostMessageW(Some(HWND(raw as _)), WM_GATHERED, WPARAM(0), LPARAM(0));
    });
    crate::win::raise(hwnd, SWP_SHOWWINDOW);
    with(|s| s.glass.restack(hwnd));
    crate::win::start_timer(hwnd, CARET_TIMER, 530);
    // Spotlight is opened from the keyboard, while another app has it: bring it forward.
    crate::running::activate(hwnd);
    if unsafe { GetForegroundWindow() } != hwnd {
        with(|s| s.focus_tries = FOCUS_TRIES);
        crate::win::start_timer(hwnd, FOCUS_TIMER, 40);
    }
}

/// The window to give the front back to: not Spotlight, nor Start or Search, which close as
/// Spotlight opens.
fn usable_previous(front: HWND, own: HWND) -> Option<HWND> {
    (!front.is_invalid() && front != own && !crate::running::is_start_or_search(front))
        .then_some(front)
}

fn hide() {
    let hwnd = with(|s| {
        if s.visible {
            // What fades is the picture that's there; the next opening makes its own.
            let m = s.px(MARGIN) as i32;
            let position = POINT {
                x: s.origin.x - m,
                y: s.origin.y - m,
            };
            let new = crate::glass::Glass::new(crate::glass::PANEL);
            let glass = std::mem::replace(&mut s.glass, new);
            let from = s.coming.opacity();
            crate::fade::away(s.surface.take(), position, vec![glass], from);
        }
        s.visible = false;
        s.previous = None;
        (s.recents, s.windows) = (None, None);
        s.picking = false;
        s.glass.hide();
        s.behind = None;
        s.hwnd
    });
    if let Some(hwnd) = hwnd {
        crate::quicklook::close_for(hwnd);
        unsafe {
            crate::win::stop_timer(hwnd, CARET_TIMER);
            crate::win::stop_timer(hwnd, FOCUS_TIMER);
            crate::win::start_timer(hwnd, TRIM_TIMER, TRIM_MS);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Puts Spotlight away and gives the front back to the window that had it, as Esc does. Returns
/// that window.
fn dismiss() -> Option<HWND> {
    let previous = with(|s| s.previous).flatten();
    hide();
    if let Some(window) = previous {
        unsafe {
            let _ = SetForegroundWindow(window);
        }
    }
    previous
}

fn with<R>(f: impl FnOnce(&mut Spot) -> R) -> Option<R> {
    SPOT.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Spot {
    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// The panel's corners: half the field, which makes a capsule of it on its own.
    fn radius(&self) -> f32 {
        self.px(FIELD) / 2.0
    }

    /// Centred on the screen with the pointer, a fifth of the way down.
    fn place(&mut self) {
        let screen = crate::shell::screen_at(crate::win::cursor()).monitor;
        let width = self.px(WIDTH) as i32;
        self.origin = POINT {
            x: (screen.left + screen.right - width) / 2,
            y: screen.top + (screen.bottom - screen.top) / 5,
        };
        // Room for the shadow below it, as above.
        self.room = (screen.bottom as f32 - self.origin.y as f32 - self.px(MARGIN)).max(0.0);
    }

    /// Takes the picture of what's behind, before Spotlight shows. It grows downwards with
    /// its results, so the picture reaches as far as it can get.
    fn look_behind(&mut self) {
        if !crate::lens::on() || unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            return;
        }
        let screen = crate::shell::screen_at(crate::win::cursor()).monitor;
        let flat = crate::lens::over_app(windows::Win32::Foundation::RECT {
            left: self.origin.x,
            top: self.origin.y,
            right: self.origin.x + self.px(WIDTH) as i32,
            bottom: self.origin.y + self.panel_height() as i32,
        });
        self.glass.set_flat(flat);
        let area = crate::lens::widened(windows::Win32::Foundation::RECT {
            left: self.origin.x,
            top: self.origin.y,
            right: self.origin.x + self.px(WIDTH) as i32,
            bottom: screen.bottom.min(self.origin.y + self.tallest() as i32),
        });
        self.behind = if flat {
            None
        } else {
            crate::lens::behind(area, crate::lens::PANEL)
        };
    }

    /// Goes along with what a key did to the field.
    fn changed(&mut self, change: Change) {
        match change {
            Change::Text => self.search(),
            Change::Look => self.draw(),
            Change::None => {}
        }
    }

    fn search(&mut self) {
        let _span = crate::trace::Span::new("  a search");
        let sources = match self.files {
            true => SOURCES.get().files_only(),
            false => SOURCES.get(),
        };
        let query = &self.field.query;
        let empty = query.trim().is_empty();
        self.lines = if self.clipboard {
            let found = crate::clipboard::find(&crate::clipboard::history(), query);
            let heading = match (found.is_empty(), empty) {
                (true, true) => "Nothing copied yet",
                (true, false) => "Nothing found",
                _ => search::CLIPBOARD,
            };
            let rows = found.into_iter().map(|clip| Line::Hit(Hit::Clip(clip)));
            std::iter::once(Line::Heading(heading))
                .chain(rows)
                .collect()
        } else if empty {
            let recents = self.recents.get_or_insert_with(self.host.recents);
            recent_lines(recents, sources)
        } else {
            let mut lines = match sources.calculator {
                true => money(query, self.hwnd),
                false => Vec::new(),
            };
            let windows = self.windows.get_or_insert_with(self.host.windows);
            let index = search::index().lock().unwrap_or_else(|e| e.into_inner());
            let entries = index.entries().chain(windows.iter());
            lines.extend(search::find(entries, query, &index.uses, sources));
            lines
        };
        // Nothing was asked for yet, so Return opens nothing by accident.
        let first = self.lines.iter().position(|l| matches!(l, Line::Hit(_)));
        self.selected = first.filter(|_| self.clipboard || !empty);
        self.scroll = 0.0;
        self.texts.clear();
        self.draw();
    }

    /// Searches once more as there's something new to find, keeping to the result that's marked
    /// and to where the list is scrolled.
    fn search_again(&mut self) {
        let (marked, scroll) = (self.hit().cloned(), self.scroll);
        self.search();
        let first = self.selected;
        let same = |line: &Line| matches!((line, &marked), (Line::Hit(a), Some(b)) if a == b);
        if let Some(at) = self.lines.iter().position(same)
            && Some(at) != first
        {
            self.selected = Some(at);
            self.scroll = scroll.min(self.most_scroll());
            self.draw();
        }
    }

    /// The hit that's marked.
    fn hit(&self) -> Option<&Hit> {
        match self.lines.get(self.selected?)? {
            Line::Hit(hit) => Some(hit),
            Line::Heading(_) => None,
        }
    }

    fn line_height(&self, line: &Line) -> f32 {
        match line {
            Line::Heading(_) => self.px(HEADING),
            Line::Hit(_) => self.px(ROW),
        }
    }

    /// How tall all the lines are together.
    fn list_height(&self) -> f32 {
        self.lines.iter().map(|line| self.line_height(line)).sum()
    }

    /// How much of the list shows at once: all of it, unless that's too much for it or for the
    /// screen.
    fn view_height(&self) -> f32 {
        let around = self.px(FIELD) + self.px(GAP) + self.px(FOOT);
        let room = (self.room - around).max(self.px(ROW));
        self.list_height().min(self.px(LIST)).min(room)
    }

    /// How far down the list can be scrolled.
    fn most_scroll(&self) -> f32 {
        self.list_height() - self.view_height()
    }

    /// The top and height of each line, from the panel's top, as it's scrolled now.
    fn layout(&self) -> Vec<(f32, f32)> {
        let mut y = self.px(FIELD) + self.px(GAP) - self.scroll;
        self.lines
            .iter()
            .map(|line| {
                let (top, h) = (y, self.line_height(line));
                y += h;
                (top, h)
            })
            .collect()
    }

    fn panel_height(&self) -> f32 {
        match self.lines.is_empty() {
            true => self.px(FIELD),
            false => self.px(FIELD) + self.px(GAP) + self.view_height() + self.px(FOOT),
        }
    }

    /// The tallest the panel ever gets.
    fn tallest(&self) -> f32 {
        self.px(FIELD) + self.px(GAP) + self.px(LIST) + self.px(FOOT)
    }

    /// The hit under panel point `y`, if any of it shows there.
    fn hit_at(&self, y: f32) -> Option<usize> {
        let top = self.px(FIELD) + self.px(GAP);
        if y < top || y >= top + self.view_height() {
            return None;
        }
        let at = |&(top, h): &(f32, f32)| y >= top && y < top + h;
        let line = self.layout().iter().position(at)?;
        matches!(self.lines[line], Line::Hit(_)).then_some(line)
    }

    fn move_selection(&mut self, down: bool) {
        let hits: Vec<usize> = (0..self.lines.len())
            .filter(|&i| matches!(self.lines[i], Line::Hit(_)))
            .collect();
        if hits.is_empty() {
            return;
        }
        let at = self
            .selected
            .and_then(|s| hits.iter().position(|&h| h == s));
        let next = match (at, down) {
            (None, true) => 0,
            (None, false) => hits.len() - 1,
            (Some(i), true) => (i + 1) % hits.len(),
            (Some(i), false) => (i + hits.len() - 1) % hits.len(),
        };
        self.selected = Some(hits[next]);
        self.reveal(hits[next]);
        self.draw();
    }

    /// Scrolls no further than it takes for all of line `i` to show, and the heading over it.
    fn reveal(&mut self, i: usize) {
        let heights: Vec<f32> = self.lines.iter().map(|l| self.line_height(l)).collect();
        let above = |i: usize| heights[..i].iter().sum::<f32>();
        let headed = i > 0 && matches!(self.lines[i - 1], Line::Heading(_));
        let top = above(if headed { i - 1 } else { i });
        let bottom = above(i + 1);
        let least = bottom - self.view_height();
        self.scroll = self
            .scroll
            .min(top)
            .max(least)
            .clamp(0.0, self.most_scroll());
    }

    /// Scrolls by what the wheel or a touchpad says, `delta` being 120 for a notch up, and
    /// marks what's then under the pointer at panel point `y`.
    fn wheel(&mut self, delta: i32, y: f32) {
        let by = delta as f32 / 120.0 * self.px(NOTCH);
        let to = (self.scroll - by).clamp(0.0, self.most_scroll()).round();
        if to != self.scroll {
            self.scroll = to;
            self.selected = self.hit_at(y).or(self.selected);
            self.draw();
        }
    }

    /// Where the field's words are, in the window.
    fn field_place(&self) -> Place {
        let s = self.scale;
        let x = self.px(MARGIN) + self.px(NAMES);
        Place {
            x,
            mid: self.px(MARGIN) + self.px(FIELD) / 2.0,
            room: self.px(MARGIN) + self.px(WIDTH) - self.px(EDGE) - x,
            size: crate::design::FIELD_TEXT * s,
            caret_height: 24.0 * s,
            // Before the field's name, clear of its first letter.
            empty_caret: -4.0 * s,
            faint: PLACEHOLDER,
            scale: s,
        }
    }

    /// Where an icon for `hit` comes from: something the shell can name.
    fn icon_source(hit: &Hit) -> Option<String> {
        const SETTINGS_APP: &str = r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
        Some(match hit {
            Hit::Entry(e) if e.target == MACBAR_SETTINGS => {
                std::env::current_exe().ok()?.to_string_lossy().into_owned()
            }
            // Control Panel tasks have their own icons; Settings' pages share the app's.
            Hit::Entry(e) if e.kind == Kind::Setting && !e.target.starts_with("::") => {
                SETTINGS_APP.to_owned()
            }
            Hit::Entry(e) => e.target.clone(),
            Hit::Sum(_) => {
                r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_owned()
            }
            Hit::Web(_) => browser()?,
            Hit::Clip(Clip::Files(paths)) => paths.first()?.clone(),
            Hit::Clip(_) | Hit::Action(_) => return None,
        })
    }

    fn icon(&mut self, hit: &Hit) -> Option<&Pixmap> {
        let side = self.px(ICON) as u32;
        if let Some(sign) = sign_of(hit) {
            let tile = self.icons.entry(format!("::{sign:?}"));
            return tile.or_insert_with(|| signed_tile(sign, side)).as_ref();
        }
        let source = Self::icon_source(hit)?;
        let app = matches!(hit, Hit::Entry(e) if matches!(e.kind, Kind::App | Kind::Window));
        let hwnd = self.hwnd;
        self.icons
            .entry(source)
            .or_insert_with_key(|source| {
                ask_for_icon(source.clone(), side, app, hwnd);
                None
            })
            .as_ref()
    }

    /// Takes the icons that have come, and shows them.
    fn take_icons(&mut self) {
        let come = std::mem::take(&mut *ICONS.lock().unwrap_or_else(|e| e.into_inner()));
        if come.is_empty() {
            return;
        }
        for (source, icon) in come {
            self.icons.insert(source, icon);
        }
        self.draw();
    }

    /// `text` in at most `room`, shortened with an ellipsis past it.
    fn text(&mut self, text: &str, size: f32, bold: bool, room: f32) -> Option<&(Pixmap, u32)> {
        let room = room.max(1.0) as u32;
        let key = (
            text.to_owned(),
            (size * 10.0) as u32,
            bold,
            crate::theme::dark(),
            room,
        );
        self.texts
            .entry(key)
            .or_insert_with(|| {
                let (glyphs, used) = text::render(text, &text::Style { size, bold }, room)?;
                // Only the words are kept, so each frame copies no empty room after them.
                let words = IntRect::from_xywh(0, 0, used.max(1), glyphs.height())?;
                Some((glyphs.clone_rect(words)?, used))
            })
            .as_ref()
    }

    fn draw(&mut self) {
        if !self.visible {
            return;
        }
        let Some(mut canvas) = self.paint() else {
            return;
        };
        let size = (canvas.width(), canvas.height());
        if self.surface.as_ref().map(Surface::size) != Some(size) {
            self.surface = Surface::new(size.0, size.1);
        }
        let m = self.px(MARGIN);
        let origin = POINT {
            x: self.origin.x - m as i32,
            y: self.origin.y - m as i32,
        };
        if let Some(surface) = &self.surface {
            let bar = crate::glass::Bar {
                left: m,
                top: m,
                width: self.px(WIDTH),
                height: self.panel_height(),
                radius: self.radius(),
            };
            if let Some(behind) = &self.behind {
                let style = crate::lens::PANEL;
                crate::lens::paint(&mut canvas, behind, origin, &bar, style, self.scale);
            }
            surface.present_faded(self.hwnd, &canvas, origin, self.coming.alpha());
            self.glass.sync_panel(self.hwnd, origin, size, bar);
            self.glass.fade(self.coming.opacity());
        }
    }

    /// The panel's picture, with room around it for the shadow.
    fn paint(&mut self) -> Option<Pixmap> {
        let s = self.scale;
        let m = self.px(MARGIN);
        let width = self.px(WIDTH);
        let height = self.panel_height();
        let (sw, sh) = ((width + 2.0 * m) as u32, (height + 2.0 * m) as u32);
        let mut canvas = Pixmap::new(sw, sh)?;
        let id = Transform::identity();
        let mut paint = Paint::default();
        let radius = self.radius();

        // A soft shadow, then the panel: dark and slightly see-through, with a fine edge. Over
        // glass, which draws all three, the panel is only kept clickable.
        let panel = rounded_rect(m + 0.5, m + 0.5, width - 1.0, height - 1.0, radius)?;
        if self.glass.shows() {
            paint.set_color(Color::from_rgba8(0, 0, 0, 1));
            canvas.fill_shape(&panel, &paint);
        } else {
            crate::render::shadow(
                &mut canvas,
                m,
                m,
                width,
                height,
                radius,
                crate::render::Shadow {
                    steps: 8,
                    spread: 2.5 * s,
                    drop: 6.0 * s,
                    alpha: 10,
                },
            );
            paint.set_color(crate::theme::rgba([32, 32, 36, 253], [244, 244, 246, 253]));
            canvas.fill_shape(&panel, &paint);
            crate::render::edge(&mut canvas, &panel, 46);
        }

        // The magnifying glass, over the middle of the icons, its line as thick as the words
        // beside it.
        let field_mid = m + self.px(FIELD) / 2.0;
        let icon_side = self.px(ICON);
        let icon_x = m + self.px(EDGE);
        crate::glyphs::magnifier(
            &mut canvas,
            icon_x + icon_side / 2.0,
            field_mid,
            FIELD_GLASS * s,
            crate::theme::ink(150),
        );

        // The list, whose first and last rows may show only in part: what they cover beyond it
        // is put back.
        if !self.lines.is_empty() {
            let (top, tall) = (m + self.px(FIELD) + self.px(GAP), self.view_height());
            let row = self.px(ROW);
            let scrolls = self.most_scroll() > 0.0;
            let beyond: Vec<(i32, Pixmap)> = [top - row, top + tall]
                .into_iter()
                .filter(|_| scrolls)
                .filter_map(|y| {
                    let strip = IntRect::from_xywh(0, y as i32, sw, row as u32)?;
                    Some((y as i32, canvas.clone_rect(strip)?))
                })
                .collect();
            self.paint_list(&mut canvas, top..top + tall);
            for (y, strip) in &beyond {
                let over = PixmapPaint {
                    blend_mode: BlendMode::Source,
                    ..PixmapPaint::default()
                };
                canvas.draw_pixmap(0, *y, strip.as_ref(), &over, id, None);
            }
            if scrolls {
                // As wide of the marked row's end as of the panel's edge.
                let (w, all) = ((3.0 * s).round(), self.list_height());
                let thumb = (tall * tall / all).max(28.0 * s);
                let y = top + (tall - thumb) * self.scroll / self.most_scroll();
                let x = m + width - (self.px(INSET) + w) / 2.0;
                let ink = crate::theme::ink(80);
                crate::render::fill_rounded(&mut canvas, x, y, w, thumb, w / 2.0, ink);
            }
            let end = m + width - self.px(EDGE);
            let rule = tiny_skia::Rect::from_xywh(icon_x, m + self.px(FIELD), end - icon_x, 1.0);
            if let Some(rule) = rule {
                paint.set_color(crate::theme::ink(30));
                canvas.fill_rect(rule, &paint, id, None);
            }
            // What the keys do with what's marked, in the middle of the room under the list.
            let (keys, foot) = (self.keys(), self.px(FOOT));
            let note = crate::design::NOTE_TEXT * s;
            if let Some((glyphs, _)) = self.text(&keys, note, false, end - icon_x) {
                let y = m + height - (foot + glyphs.height() as f32) / 2.0;
                let faint = crate::theme::faint();
                crate::render::blit_text(&mut canvas, glyphs, icon_x, y.round(), faint);
            }
        }

        // The query, or the field's name while it's empty, in line with the results' names.
        let place = self.field_place();
        let placeholder = if self.clipboard {
            "Search Clipboard"
        } else if self.files {
            "Search Files"
        } else {
            "Spotlight Search"
        };
        let glyphs = if self.field.is_empty() {
            self.text(placeholder, place.size, false, place.room)
                .cloned()
        } else {
            None
        };
        self.field.draw(&mut canvas, glyphs.as_ref(), &place);
        Some(canvas)
    }

    /// Draws the lines that show between the tops and bottoms in `shown`, in window pixels.
    fn paint_list(&mut self, canvas: &mut Pixmap, shown: std::ops::Range<f32>) {
        let s = self.scale;
        let (m, width) = (self.px(MARGIN), self.px(WIDTH));
        let (icon_side, icon_x) = (self.px(ICON), m + self.px(EDGE));
        let name_x = m + self.px(NAMES);
        let end = m + width - self.px(EDGE);
        let layout = self.layout();
        // Out of the way while drawing keeps the text it makes.
        let lines = std::mem::take(&mut self.lines);
        for (i, line) in lines.iter().enumerate() {
            let (top, h) = layout[i];
            let top = m + top;
            if top + h <= shown.start || top >= shown.end {
                continue;
            }
            let mid = top + h / 2.0;
            let hit = match line {
                Line::Heading(title) => {
                    let size = crate::design::NOTE_TEXT * s;
                    if let Some((glyphs, _)) = self.text(title, size, true, end - icon_x) {
                        // Low in its row, close to the results it names.
                        let y = top + h - 2.0 * s - glyphs.height() as f32;
                        let faint = crate::theme::faint();
                        crate::render::blit_text(canvas, glyphs, icon_x, y, faint);
                    }
                    continue;
                }
                Line::Hit(hit) => hit,
            };
            let lit = self.selected == Some(i);
            if lit {
                // Its corners turn round the same points as the panel's, so the room between
                // them is as wide round the bend as along the sides.
                let inset = self.px(INSET);
                let (w, r) = (width - 2.0 * inset, self.radius() - inset);
                let accent = crate::theme::accent_row(255);
                crate::render::fill_rounded(canvas, m + inset, top, w, h, r, accent);
            }
            let y = (mid - icon_side / 2.0).round();
            if let Hit::Clip(Clip::Picture(picture)) = hit {
                // In the middle of the icon's place, as wide or as tall as that.
                let small = &picture.small;
                let k = icon_side / small.width().max(small.height()) as f32;
                let (w, h) = (small.width() as f32 * k, small.height() as f32 * k);
                let (x, y) = (icon_x + (icon_side - w) / 2.0, y + (icon_side - h) / 2.0);
                crate::render::draw_scaled(canvas, small, x.round(), y.round(), icon_side, 1.0);
            } else if let Some(icon) = self.icon(hit) {
                crate::render::draw_scaled(canvas, icon, icon_x, y, icon_side, 1.0);
            } else {
                let ink = match lit {
                    true => Color::from_rgba8(255, 255, 255, 50),
                    false => crate::theme::ink(24),
                };
                crate::app_tile::waiting(canvas, icon_x, y, icon_side, ink);
            }
            let (name, detail) = describe(hit);
            let room = end - name_x;
            let name_room = if detail.is_empty() {
                room
            } else {
                room - width * 0.42 - 16.0 * s
            };
            let mut detail_room = room;
            if let Some((glyphs, used)) = self.text(&name, 14.0 * s, false, name_room) {
                let y = mid - glyphs.height() as f32 / 2.0;
                crate::render::blit_text_on(canvas, glyphs, name_x, y, 1.0, lit);
                detail_room -= *used as f32 + 16.0 * s;
            }
            if detail.is_empty() || detail_room <= 30.0 * s {
                continue;
            }
            let size = crate::design::LABEL_TEXT * s;
            if let Some((glyphs, used)) = self.text(&detail, size, false, width) {
                // Long folder paths keep their end, the folder the file is in.
                let shown = (*used as f32).min(detail_room).floor();
                let (x, y) = (end - shown, mid - glyphs.height() as f32 / 2.0);
                let opacity = if lit { 0.85 } else { crate::theme::faint() };
                let cut = *used - shown as u32;
                let part = (cut > 0)
                    .then(|| {
                        let (wide, tall) = ((shown as u32).max(1), glyphs.height());
                        let end = IntRect::from_xywh(cut as i32, 0, wide, tall);
                        end.and_then(|r| glyphs.clone_rect(r))
                    })
                    .flatten();
                let words = part.as_ref().unwrap_or(glyphs);
                crate::render::blit_text_on(canvas, words, x, y, opacity, lit);
            }
        }
        self.lines = lines;
    }

    /// What the keys do now, for the foot of the panel.
    fn keys(&self) -> String {
        let admin = RUN_AS_ADMIN.load(Ordering::Relaxed);
        let keys: &[&str] = match self.hit() {
            Some(Hit::Entry(e)) => match e.kind {
                Kind::App if admin => &["Enter opens", "Ctrl+Shift+Enter runs as administrator"],
                Kind::App | Kind::Setting => &["Enter opens"],
                Kind::Window => &["Enter goes to the window"],
                Kind::File | Kind::Folder => &[
                    "Enter opens",
                    "Ctrl+Enter shows it in its folder",
                    "Ctrl+Y previews",
                ],
            },
            Some(Hit::Sum(_)) => &["Enter copies"],
            Some(Hit::Web(_)) => &["Enter searches"],
            Some(Hit::Clip(_)) => &["Enter pastes", "Ctrl+Enter only copies"],
            Some(Hit::Action(_)) => &["Enter does it"],
            None if self.clipboard => &["Ctrl+4 goes back"],
            None if self.files => &["Ctrl+2 goes back"],
            None if crate::clipboard::on() => &["Ctrl+1 Apps", "Ctrl+2 Files", "Ctrl+4 Clipboard"],
            None => &["Ctrl+1 Apps", "Ctrl+2 Files"],
        };
        keys.join("   ·   ")
    }
}

/// The lines for `recents`, a few of the apps and then of the documents, as far as `sources`
/// has them listed.
fn recent_lines(recents: &[Entry], sources: search::Sources) -> Vec<Line> {
    let mut lines = Vec::new();
    for (kind, heading) in [
        (Kind::App, "Recent Applications"),
        (Kind::File, "Recent Documents"),
    ] {
        let of_kind = recents.iter().filter(|e| e.kind == kind);
        let listed = of_kind.filter(|e| sources.lists(e)).take(RECENTS);
        let before = lines.len();
        lines.extend(listed.map(|e| Line::Hit(Hit::Entry(e.clone()))));
        if lines.len() > before {
            lines.insert(before, Line::Heading(heading));
        }
    }
    lines
}

/// The lines for a sum of money in another currency, if `query` is one. The day's rates come
/// from the European Central Bank, asked for only here, and `hwnd` is told once they've come.
fn money(query: &str, hwnd: HWND) -> Vec<Line> {
    if crate::units::convert(query, None) != Some(Answer::NeedsRates) {
        return Vec::new();
    }
    let raw = hwnd.0 as isize;
    let coming = crate::rates::renew(move || unsafe {
        let _ = PostMessageW(Some(HWND(raw as _)), WM_GATHERED, WPARAM(0), LPARAM(0));
    });
    match crate::units::convert(query, crate::rates::kept().as_ref()) {
        Some(Answer::Is(answer)) => vec![
            Line::Heading("Conversion, European Central Bank"),
            Line::Hit(Hit::Sum(answer)),
        ],
        _ if coming => vec![Line::Heading("Getting the exchange rates…")],
        _ => vec![Line::Heading("The exchange rates can't be had right now")],
    }
}

/// The sign on the tile of a hit that has no icon of the shell's.
fn sign_of(hit: &Hit) -> Option<Icon> {
    Some(match hit {
        Hit::Clip(Clip::Text(_)) => Icon::Lines,
        Hit::Action(action) => match action {
            Action::Sleep | Action::DoNotDisturb => Icon::Moon,
            Action::Lock => Icon::Lock,
            Action::Restart => Icon::Restart,
            Action::ShutDown => Icon::Power,
            Action::LogOut => Icon::Person,
            Action::DarkMode => Icon::Halves,
            Action::EmptyBin => Icon::Bin,
            Action::Mute | Action::Volume(_) => Icon::Speaker,
            Action::Screenshot | Action::ScreenshotPart => Icon::Frame,
            Action::Timer(_) | Action::CancelTimer => Icon::Clock,
        },
        _ => return None,
    })
}

/// A dark tile `side` pixels big with `sign` on it in white.
fn signed_tile(sign: Icon, side: u32) -> Option<Pixmap> {
    let (upper, lower) = crate::app_tile::dark();
    let mut tile = crate::app_tile::blank(side, upper, lower)?;
    // The signs are made for 18 in the menus.
    let sign = crate::menu::icon_picture(sign, tile.side * 0.8 / 18.0)?;
    let at = |size: u32| tile.at + (tile.side - size as f32) / 2.0;
    let (x, y) = (at(sign.width()), at(sign.height()));
    crate::render::blit(&mut tile.canvas, &sign, x, y, 1.0);
    crate::app_tile::finish(tile)
}

/// The icons that have come since they were last taken, by what they're of.
static ICONS: std::sync::Mutex<Vec<(String, Option<Pixmap>)>> = std::sync::Mutex::new(Vec::new());

/// Loads the icon of `source`, `side` pixels big, on a thread of its own, and posts `WM_ICON` to
/// `hwnd`: Windows can take several frames' time over one, and typing waits for nothing.
fn ask_for_icon(source: String, side: u32, app: bool, hwnd: HWND) {
    use std::sync::mpsc::{Sender, channel};
    type Request = (String, u32, bool, isize);
    static LOADER: std::sync::OnceLock<Sender<Request>> = std::sync::OnceLock::new();
    let loader = LOADER.get_or_init(|| {
        let (send, asked) = channel::<Request>();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            while let Ok((source, side, app, hwnd)) = asked.recv() {
                let icon = if app {
                    // Apps has it ready; otherwise the helper makes it, as the shell would keep
                    // a large picture of every app that's found.
                    crate::apps_view::kept_icon(&source, side).or_else(|| {
                        let address = crate::icon_helper::Address::name(&source);
                        crate::icon_helper::one(side, address)
                    })
                } else {
                    let item: Option<IShellItem> =
                        unsafe { SHCreateItemFromParsingName(&HSTRING::from(&source), None) }.ok();
                    item.and_then(|item| crate::icons::load(&item, side))
                };
                (ICONS.lock().unwrap_or_else(|e| e.into_inner())).push((source, icon));
                // Each message takes all that have come by the time it's read.
                unsafe {
                    let hwnd = HWND(hwnd as *mut _);
                    let _ = PostMessageW(Some(hwnd), WM_ICON, WPARAM(0), LPARAM(0));
                }
            }
        });
        send
    });
    let _ = loader.send((source, side, app, hwnd.0 as isize));
}

/// A hit's name and the dimmed words beside it.
fn describe(hit: &Hit) -> (String, String) {
    match hit {
        Hit::Entry(e) => {
            let detail = match e.kind {
                Kind::File | Kind::Folder | Kind::Window => e.detail.clone(),
                Kind::App => "Application".to_owned(),
                Kind::Setting => String::new(),
            };
            (e.name.clone(), detail)
        }
        Hit::Sum(answer) => (format!("= {answer}"), String::new()),
        Hit::Web(query) => (format!("Search the web for “{query}”"), String::new()),
        Hit::Clip(clip) => (clip.title(), clip.detail()),
        Hit::Action(Action::DarkMode) if crate::theme::dark() => {
            ("Switch to Light Mode".to_owned(), String::new())
        }
        Hit::Action(Action::DarkMode) => ("Switch to Dark Mode".to_owned(), String::new()),
        Hit::Action(action) => (action.title(), String::new()),
    }
}

/// The default web browser's program, for the web search's icon.
fn browser() -> Option<String> {
    let mut buffer = [0u16; 520];
    let mut len = buffer.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            w!("https"),
            w!("open"),
            Some(windows::core::PWSTR(buffer.as_mut_ptr())),
            &mut len,
        )
        .ok()
        .ok()?;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// Runs `target` as administrator, from a copy of Macbar made for it.
pub fn run_as_admin(target: &str) {
    if !crate::launch::admin_helper(target) {
        elevate(target);
    }
}

/// That copy's work: runs `target` as administrator through its own "Run as administrator"
/// command, as Start does, so an app from the Start menu works as well as a program file.
/// Anything without that command (a Store app, a document) just opens; declining the prompt
/// does nothing.
pub fn elevate(target: &str) {
    const ERROR_CANCELLED: i32 = 1223;
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let item =
        unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(target), None) };
    // The prompt, or whatever opens instead, comes up in front of this.
    let owner = crate::launch::front_window();
    match item.and_then(|item| unsafe { SHGetIDListFromObject(&item) }) {
        Ok(id_list) => {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
                hwnd: owner,
                lpVerb: w!("runas"),
                nShow: SW_SHOWNORMAL.0,
                lpIDList: id_list as *mut _,
                ..Default::default()
            };
            let result = unsafe { ShellExecuteExW(&mut info) };
            unsafe { CoTaskMemFree(Some(id_list as *const _)) };
            if let Err(error) = result
                && error.code().0 & 0xFFFF != ERROR_CANCELLED
            {
                open_here(target, SEE_MASK_NOASYNC);
            }
        }
        Err(_) => open_here(target, SEE_MASK_NOASYNC),
    }
    let _ = unsafe { DestroyWindow(owner) };
}

fn shell_open(target: &str) {
    // Shell items without a file, as the Control Panel's tasks, open by their item.
    if target.starts_with("::") {
        open_here(target, 0);
        return;
    }
    let file = HSTRING::from(target);
    crate::launch::open(file.clone(), None, None, move || crate::launch::here(&file));
}

/// Opens `target` from this process; `wait` is SEE_MASK_NOASYNC where it ends right after.
fn open_here(target: &str, wait: u32) {
    if target.starts_with("::") {
        if let Ok(item) =
            unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(target), None) }
        {
            if let Ok(id_list) = unsafe { SHGetIDListFromObject(&item) } {
                let mut info = SHELLEXECUTEINFOW {
                    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_IDLIST | wait,
                    nShow: SW_SHOWNORMAL.0,
                    lpIDList: id_list as *mut _,
                    ..Default::default()
                };
                unsafe {
                    let _ = ShellExecuteExW(&mut info);
                    CoTaskMemFree(Some(id_list as *const _));
                }
                return;
            }
        }
    }
    crate::launch::here(&HSTRING::from(target));
}

/// The address of a web search for `query`.
fn web_address(
    engine: crate::settings::SearchEngine,
    browser: Option<&str>,
    query: &str,
) -> String {
    engine
        .resolved(browser)
        .address()
        .replace("%s", &url_encode(query))
}

/// Percent-encodes `text` for a web address.
fn url_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_owned(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// How a result opens, by the keys held while choosing it.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Open,
    /// Ctrl: a file or folder shows in File Explorer instead.
    Reveal,
    /// Ctrl+Shift, as in Start: an app or program runs as administrator.
    Admin,
}

/// Whether Ctrl+Shift runs a result as administrator; a switch in Settings.
static RUN_AS_ADMIN: AtomicBool = AtomicBool::new(true);

pub fn set_sources(sources: search::Sources) {
    SOURCES.set(sources);
}

pub fn set_engine(engine: crate::settings::SearchEngine) {
    ENGINE.set(engine);
}

pub fn set_run_as_admin(on: bool) {
    RUN_AS_ADMIN.store(on, Ordering::Relaxed);
}

fn how_held() -> How {
    let held = |key: u16| unsafe { GetKeyState(key as i32) < 0 };
    match (held(VK_CONTROL.0), held(VK_SHIFT.0)) {
        (true, true) if RUN_AS_ADMIN.load(Ordering::Relaxed) => How::Admin,
        (true, _) => How::Reveal,
        _ => How::Open,
    }
}

const MENU_OPEN: usize = 1;
const MENU_ADMIN: usize = 2;
const MENU_REVEAL: usize = 3;
const MENU_COPY_PATH: usize = 4;
const MENU_LOOK: usize = 5;
const MENU_COPY: usize = 6;
const MENU_REMOVE: usize = 7;
const MENU_CLEAR: usize = 8;

/// A right-click on result line `line`: selects it and offers what can be done with it.
fn result_menu(line: usize) {
    let Some((hit, hwnd)) = with(|s| {
        let Some(Line::Hit(hit)) = s.lines.get(line) else {
            return None;
        };
        let hit = hit.clone();
        if s.selected != Some(line) {
            s.selected = Some(line);
            s.draw();
        }
        Some((hit, s.hwnd))
    })
    .flatten() else {
        return;
    };
    let mut menu = crate::menu::Menu::new();
    match &hit {
        Hit::Entry(entry) if entry.target != MACBAR_SETTINGS && entry.kind != Kind::Window => {
            menu.add(MENU_OPEN, "Open");
            let runs = matches!(entry.kind, Kind::App | Kind::File);
            if RUN_AS_ADMIN.load(Ordering::Relaxed) && runs {
                menu.add(MENU_ADMIN, "Run as administrator");
            }
            if matches!(entry.kind, Kind::File | Kind::Folder) {
                menu.separator();
                menu.add(MENU_LOOK, "Quick Look").shortcut("Ctrl+Y");
                menu.add(MENU_REVEAL, "Show in File Explorer")
                    .shortcut("Ctrl+Enter");
                menu.add(MENU_COPY_PATH, "Copy Path");
            }
        }
        Hit::Clip(_) => {
            menu.add(MENU_OPEN, "Paste");
            menu.add(MENU_COPY, "Copy").shortcut("Ctrl+Enter");
            menu.separator();
            menu.add(MENU_REMOVE, "Remove from History");
            menu.add(MENU_CLEAR, "Clear History");
        }
        _ => return,
    }
    let point = crate::win::cursor();
    // Spotlight isn't borrowed while the menu is open.
    let chosen = crate::menu::show(
        hwnd,
        &menu,
        crate::menu::Anchor {
            point,
            align: crate::menu::Align::Left,
            edge: crate::menu::Edge::Top,
        },
    );
    match chosen {
        MENU_OPEN => open_selected(How::Open),
        MENU_ADMIN => open_selected(How::Admin),
        MENU_REVEAL | MENU_COPY => open_selected(How::Reveal),
        MENU_LOOK => toggle_look(hwnd),
        MENU_COPY_PATH => {
            if let Hit::Entry(entry) = &hit {
                crate::clipboard::set_text(hwnd, &entry.target);
            }
            dismiss();
        }
        MENU_REMOVE | MENU_CLEAR => {
            crate::clipboard::forget(|clip| {
                chosen == MENU_CLEAR || matches!(&hit, Hit::Clip(this) if this == clip)
            });
            with(Spot::search);
        }
        _ => {}
    }
}

/// Opens the marked line's hit, the way `how` says.
fn open_selected(how: How) {
    let found = with(|s| Some((s.hit()?.clone(), s.host.settings, s.host.act, s.hwnd)));
    let Some((hit, settings, act, hwnd)) = found.flatten() else {
        return;
    };
    match hit {
        // These are for the app that was in front, or leave it there.
        Hit::Clip(clip) => return use_clip(hwnd, &clip, how == How::Open),
        Hit::Action(action) => {
            dismiss();
            return act(action);
        }
        _ => hide(),
    }
    match hit {
        Hit::Entry(entry) if entry.kind == Kind::Window => {
            if let Some((window, _)) = entry.as_window() {
                crate::running::activate(HWND(window as _));
            }
        }
        Hit::Entry(entry) => {
            search::used(&entry.target);
            if entry.target == MACBAR_SETTINGS {
                settings();
            } else if how == How::Reveal && matches!(entry.kind, Kind::File | Kind::Folder) {
                crate::shell::show_in_explorer(&entry.target);
            } else if how == How::Admin && matches!(entry.kind, Kind::App | Kind::File) {
                run_as_admin(&entry.target);
            } else {
                shell_open(&entry.target);
            }
        }
        Hit::Sum(answer) => {
            crate::clipboard::set_text(hwnd, &answer);
        }
        Hit::Web(query) => shell_open(&web_address(ENGINE.get(), browser().as_deref(), &query)),
        Hit::Clip(_) | Hit::Action(_) => {}
    }
}

/// The file or folder that's marked, if Quick Look can show it.
fn marked_file() -> Option<String> {
    with(|s| match s.hit() {
        Some(Hit::Entry(e)) if matches!(e.kind, Kind::File | Kind::Folder) => {
            Some(e.target.clone())
        }
        Some(Hit::Clip(Clip::Files(paths))) => paths.first().cloned(),
        _ => None,
    })
    .flatten()
}

/// Shows the marked file in Quick Look, or closes that.
fn toggle_look(hwnd: HWND) {
    if !crate::quicklook::close_for(hwnd)
        && let Some(file) = marked_file()
    {
        crate::quicklook::show_for(hwnd, &file);
    }
}

/// Moves the mark, and Quick Look with it if that's open.
fn step(hwnd: HWND, down: bool) {
    with(|s| s.move_selection(down));
    if crate::quicklook::is_for(hwnd) {
        match marked_file() {
            Some(file) => crate::quicklook::show_for(hwnd, &file),
            None => {
                crate::quicklook::close_for(hwnd);
            }
        }
    }
}

/// Puts `clip` on the clipboard and Spotlight away, and with `paste` pastes it into the app
/// that was in front before.
fn use_clip(hwnd: HWND, clip: &Clip, paste: bool) {
    let placed = crate::clipboard::put(hwnd, clip);
    let app = dismiss().filter(|&window| !crate::running::is_desktop(window));
    if let Some(window) = app.filter(|_| placed && paste) {
        with(|s| s.paste = Some((window, PASTE_TRIES)));
        crate::win::start_timer(hwnd, PASTE_TIMER, PASTE_MS);
    }
}

/// Pastes as soon as the app is in front and no key is held that would change what Ctrl+V does;
/// gives up if that takes too long.
fn paste_when_ready(hwnd: HWND) {
    let front = unsafe { GetForegroundWindow() };
    let ready = with(|s| {
        let (window, tries) = s.paste.take()?;
        let ready = front == window && !crate::shell::modifier_held();
        s.paste = (!ready && tries > 1).then_some((window, tries - 1));
        Some((ready, s.paste.is_some()))
    });
    let (ready, waits) = ready.flatten().unwrap_or_default();
    if !waits {
        crate::win::stop_timer(hwnd, PASTE_TIMER);
    }
    if ready {
        crate::shell::press_paste();
    }
}

unsafe extern "system" fn spotlight_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ACTIVATE => {
            // Clicking anywhere else, or switching apps, puts Spotlight away; its own Quick
            // Look doesn't.
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE
                && !crate::quicklook::is_window(HWND(lparam.0 as _))
            {
                hide();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match wparam.0 as u16 {
                // Ctrl+1 switches to Apps, as Cmd+1 does on macOS, taking what's typed along.
                0x31 if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                    let carried = with(|s| (s.field.kept().to_owned(), s.previous));
                    hide();
                    if let Some((query, previous)) = carried {
                        crate::apps_view::open_with(&query, previous);
                    }
                }
                // Ctrl+2 keeps to files and folders and back, as Cmd+2 does on macOS.
                0x32 if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                    with(|s| {
                        if SOURCES.get().files_only().any_files() {
                            s.files = !s.files;
                            s.clipboard = false;
                            s.field.deselect();
                            s.search();
                        }
                    });
                }
                // Ctrl+4 switches to the clipboard history and back, as Cmd+4 on Tahoe.
                0x34 if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => {
                    if crate::clipboard::on() {
                        with(|s| {
                            s.clipboard = !s.clipboard;
                            s.files = false;
                            s.field.deselect();
                            s.search();
                        });
                    }
                }
                // Ctrl+Y previews a file, as Cmd+Y does on macOS.
                0x59 if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 => toggle_look(hwnd),
                k if k == VK_DOWN.0 || (k == VK_TAB.0) => step(hwnd, true),
                k if k == VK_UP.0 => step(hwnd, false),
                k if k == VK_RETURN.0 => open_selected(how_held()),
                k if k == VK_ESCAPE.0 && crate::quicklook::close_for(hwnd) => {}
                k if k == VK_ESCAPE.0 => {
                    // Esc clears the search first, then puts Spotlight away.
                    let cleared = with(|s| {
                        let cleared = s.field.clear();
                        if cleared {
                            s.search();
                        }
                        cleared
                    });
                    if cleared == Some(false) {
                        dismiss();
                    }
                }
                key => {
                    let change = with(|s| {
                        let change = s.field.key(key)?;
                        s.changed(change);
                        Some(change)
                    });
                    if change.flatten().is_none() {
                        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
                    }
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let unit = wparam.0 as u16;
            // Read before borrowing: the clipboard is Windows' to hand over.
            let pasted = (unit == crate::field::PASTE)
                .then(|| crate::field::clipboard_text(hwnd))
                .flatten();
            let copied = with(|s| {
                let copied = s.field.copied(unit);
                let change = match &copied {
                    Some((_, change)) => *change,
                    None => s.field.char(unit, pasted),
                };
                s.changed(change);
                copied
            });
            if let Some((text, _)) = copied.flatten() {
                crate::clipboard::set_text(hwnd, &text);
            }
            LRESULT(0)
        }
        // A click in the field puts the caret there, and dragging on selects.
        WM_LBUTTONDOWN => {
            let (x, y) = crate::win::point(lparam);
            let picking = with(|s| {
                let y = y as f32 - s.px(MARGIN);
                s.picking = y >= 0.0 && y < s.px(FIELD);
                if s.picking {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    s.field.point_at(x as f32, &s.field_place(), shift);
                    s.draw();
                }
                s.picking
            });
            if picking == Some(true) {
                unsafe { SetCapture(hwnd) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let (x, y) = crate::win::point(lparam);
            let up = message == WM_LBUTTONUP;
            let (picked, open) = with(|s| {
                let moved = s.last_mouse != (x, y);
                s.last_mouse = (x, y);
                if s.picking {
                    if moved {
                        s.field.point_at(x as f32, &s.field_place(), true);
                        s.draw();
                    }
                    s.picking = !up;
                    return (up, false);
                }
                let on = s.hit_at(y as f32 - s.px(MARGIN));
                // A click opens what's under it, wherever the keys had gone.
                if on.is_some() && (moved || up) && s.selected != on {
                    s.selected = on;
                    s.draw();
                }
                (false, up && on.is_some())
            })
            .unwrap_or_default();
            if picked {
                let _ = unsafe { ReleaseCapture() };
            }
            if open {
                open_selected(how_held());
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // The wheel's position comes in screen pixels.
            let (_, y) = crate::win::point(lparam);
            with(|s| s.wheel(delta, (y - s.origin.y) as f32));
            LRESULT(0)
        }
        // The text pointer over the search field.
        WM_SETCURSOR if crate::win::over_inside(lparam) => {
            let (x, y) = crate::win::cursor_in(hwnd);
            let shape = with(|s| {
                let m = s.px(MARGIN);
                let (x, y) = (x as f32 - m, y as f32 - m);
                if x < 0.0 || x > s.px(WIDTH) || y < 0.0 {
                    IDC_ARROW
                } else if y < s.px(FIELD) {
                    IDC_IBEAM
                } else {
                    IDC_ARROW
                }
            });
            crate::win::show_pointer(shape.unwrap_or(IDC_ARROW))
        }
        WM_RBUTTONUP => {
            let (_, y) = crate::win::point(lparam);
            let line = with(|s| s.hit_at(y as f32 - s.px(MARGIN)));
            if let Some(line) = line.flatten() {
                result_menu(line);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == FOCUS_TIMER => {
            // If Start or Search was in front, the window it gives the front back to is the
            // one to return to.
            let front = unsafe { GetForegroundWindow() };
            with(|s| {
                if s.previous.is_none() {
                    s.previous = usable_previous(front, hwnd);
                }
            });
            crate::running::activate(hwnd);
            let got = unsafe { GetForegroundWindow() } == hwnd;
            let tries = with(|s| {
                s.focus_tries = s.focus_tries.saturating_sub(1);
                s.focus_tries
            })
            .unwrap_or(0);
            if got || tries == 0 {
                crate::win::stop_timer(hwnd, FOCUS_TIMER);
            }
            // Without the keyboard Spotlight is no use, and nothing would put it away.
            if !got && tries == 0 {
                hide();
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TRIM_TIMER => {
            crate::win::stop_timer(hwnd, TRIM_TIMER);
            let hidden = with(|s| {
                if !s.visible {
                    s.glass.put_away();
                    s.surface = None;
                    s.icons = HashMap::new();
                    s.texts = HashMap::new();
                    s.lines = Vec::new();
                    s.selected = None;
                }
                !s.visible
            });
            if hidden == Some(true) {
                search::forget();
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == PASTE_TIMER => {
            paste_when_ready(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CARET_TIMER => {
            with(|s| {
                s.field.caret_on = !s.field.caret_on;
                s.draw();
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == crate::fade::TIMER => {
            with(|s| {
                let m = s.px(MARGIN) as i32;
                let position = POINT {
                    x: s.origin.x - m,
                    y: s.origin.y - m,
                };
                s.coming
                    .step(hwnd, s.surface.as_ref(), position, [&s.glass]);
            });
            LRESULT(0)
        }
        WM_ICON => {
            with(Spot::take_icons);
            LRESULT(0)
        }
        WM_GATHERED => {
            with(|s| {
                if s.visible {
                    s.search_again();
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn register_class() {
    crate::win::register(crate::win::class(w!("MacbarSpotlight"), spotlight_proc));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spotlight as it stands with `query` typed, for a picture.
    fn spot(query: &str, scale: f32) -> Spot {
        Spot {
            behind: None,
            coming: Default::default(),
            hwnd: HWND::default(),
            host: Host {
                settings: || {},
                act: |_| {},
                recents: Vec::new,
                windows: Vec::new,
            },
            scale,
            surface: None,
            field: Field::with(query),
            lines: Vec::new(),
            selected: None,
            scroll: 0.0,
            recents: None,
            windows: None,
            picking: false,
            paste: None,
            visible: true,
            focus_tries: 0,
            previous: None,
            origin: POINT::default(),
            room: f32::MAX,
            last_mouse: (-1, -1),
            icons: HashMap::new(),
            texts: HashMap::new(),
            clipboard: false,
            files: false,
            glass: crate::glass::Glass::new(crate::glass::PANEL),
        }
    }

    #[test]
    #[ignore = "writes spotlight-*.png"]
    fn preview_field() {
        for (file, query, all_selected, caret_on) in [
            ("spotlight-empty.png", "", false, true),
            ("spotlight-typed.png", "visual studio", false, true),
            ("spotlight-selected.png", "visual studio", true, true),
            (
                "spotlight-long.png",
                &"a much longer search ".repeat(4),
                false,
                false,
            ),
        ] {
            let mut spot = spot(query, 1.0);
            if all_selected {
                spot.field.select_all();
            }
            spot.field.caret_on = caret_on;
            spot.paint().unwrap().save_png(file).unwrap();
        }
    }

    /// Draws made-up results in both looks at 100% and 200%, with an icon still to come, the
    /// first row marked and then the last, and says how long a frame takes.
    #[test]
    #[ignore = "writes spotlight-results-*.png"]
    fn preview_results() {
        let entry = |name: &str, kind, detail: &str| {
            let target = format!("made-up:{name}");
            Line::Hit(Hit::Entry(search::Entry::new(
                name, kind, target, detail, "",
            )))
        };
        let lines = vec![
            Line::Heading("Top Hit"),
            entry("Notes", Kind::App, ""),
            Line::Heading("Applications"),
            entry("Notepad", Kind::App, ""),
            entry("OneNote", Kind::App, ""),
            Line::Heading("Documents"),
            entry("notes from the lab.docx", Kind::File, r"Documents\School"),
            entry(
                "Notes on a very long subject whose name goes on and on past the room there is.pdf",
                Kind::File,
                r"Documents\School\Physics",
            ),
            Line::Heading("Web"),
            Line::Hit(Hit::Web("note".to_owned())),
        ];
        let icon = |side: u32, (r, g, b): (u8, u8, u8)| {
            let mut picture = Pixmap::new(128, 128).unwrap();
            crate::render::circle(
                &mut picture,
                64.0,
                64.0,
                56.0,
                Color::from_rgba8(r, g, b, 255),
            );
            crate::app_tile::tile(&picture, side)
        };
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                let mut spot = spot("note", scale);
                spot.lines = lines.clone();
                let side = spot.px(ICON) as u32;
                let colours = [(250, 190, 20), (60, 140, 220), (130, 60, 180)];
                for (n, line) in lines.iter().enumerate() {
                    let Line::Hit(hit) = line else { continue };
                    if let Some(source) = Spot::icon_source(hit) {
                        // The second app's is still on its way.
                        let come = (n != 4).then(|| icon(side, colours[n % 3])).flatten();
                        spot.icons.insert(source, come);
                    }
                }
                for (name, marked) in [("top", 1), ("last", lines.len() - 1)] {
                    spot.selected = Some(marked);
                    let panel = crate::theme::in_look(dark, || spot.paint()).unwrap();
                    let mut sheet = Pixmap::new(panel.width(), panel.height()).unwrap();
                    sheet.fill(Color::from_rgba8(96, 132, 160, 255));
                    crate::render::blit(&mut sheet, &panel, 0.0, 0.0, 1.0);
                    let look = if dark { "dark" } else { "light" };
                    sheet
                        .save_png(format!("spotlight-results-{look}-{name}-{scale}.png"))
                        .unwrap();
                }
                for glass in [false, true] {
                    crate::glass::set_on(glass);
                    // The quickest of many, as other programs' work only ever adds to it.
                    let quickest = (0..150)
                        .map(|_| {
                            let start = std::time::Instant::now();
                            crate::theme::in_look(dark, || spot.paint()).unwrap();
                            start.elapsed().as_micros()
                        })
                        .min();
                    println!("dark {dark}, glass {glass}, {scale}: {quickest:?} us a frame");
                }
                crate::glass::set_on(false);
            }
        }
    }

    fn entry(name: &str, kind: Kind, detail: &str) -> Line {
        let target = format!("made-up:{name}");
        Line::Hit(Hit::Entry(Entry::new(name, kind, target, detail, "")))
    }

    fn copied_picture(width: u32, height: u32) -> Clip {
        let mut pixels = Pixmap::new(width, height).unwrap();
        pixels.fill(Color::from_rgba8(80, 150, 90, 255));
        let (w, h) = (width as f32, height as f32);
        let ink = Color::from_rgba8(240, 210, 90, 255);
        crate::render::circle(&mut pixels, w * 0.6, h * 0.4, h * 0.25, ink);
        crate::clipboard::picture(&pixels)
    }

    /// Draws what else Spotlight lists, in both looks at his 125 %: recent things, what it can
    /// do, the clipboard, a list too long to show at once, and money on its way.
    #[test]
    #[ignore = "writes spotlight-new-*.png"]
    fn preview_new() {
        let clips = [
            Clip::Text("A line copied earlier".into()),
            Clip::Text("Several\nlines\nof it".into()),
            copied_picture(1920, 1080),
            copied_picture(300, 700),
            Clip::Files(std::sync::Arc::new(vec![
                r"C:\Users\me\Report.pdf".to_owned(),
                r"C:\Users\me\Table.xlsx".to_owned(),
            ])),
        ];
        let clips = clips.into_iter().map(|clip| Line::Hit(Hit::Clip(clip)));
        let act = |action| Line::Hit(Hit::Action(action));
        let long = (0..30).map(|n| entry(&format!("Lecture {n}.pdf"), Kind::File, "School"));
        let sheets: [(&str, &str, Vec<Line>, Option<usize>); 5] = [
            (
                "recent",
                "",
                vec![
                    Line::Heading("Recent Applications"),
                    entry("Spotify", Kind::App, ""),
                    entry("Word", Kind::App, ""),
                    Line::Heading("Recent Documents"),
                    entry("notes.docx", Kind::File, "Documents › School"),
                ],
                None,
            ),
            (
                "actions",
                "s",
                [Line::Heading("Actions")]
                    .into_iter()
                    .chain([
                        act(Action::Sleep),
                        act(Action::Lock),
                        act(Action::Restart),
                        act(Action::ShutDown),
                        act(Action::DarkMode),
                        act(Action::EmptyBin),
                        act(Action::Volume(40)),
                        act(Action::ScreenshotPart),
                        act(Action::Timer(720)),
                    ])
                    .collect(),
                Some(1),
            ),
            (
                "clips",
                "",
                [Line::Heading(search::CLIPBOARD)]
                    .into_iter()
                    .chain(clips)
                    .collect(),
                Some(3),
            ),
            (
                "long",
                "lecture",
                [Line::Heading("Documents")]
                    .into_iter()
                    .chain(long)
                    .collect(),
                Some(14),
            ),
            (
                "money",
                "20 usd in eur",
                vec![
                    Line::Heading("Getting the exchange rates…"),
                    Line::Heading("Web"),
                    Line::Hit(Hit::Web("20 usd in eur".to_owned())),
                ],
                Some(2),
            ),
        ];
        for dark in [true, false] {
            for (name, query, lines, marked) in &sheets {
                let mut spot = spot(query, 1.25);
                spot.clipboard = *name == "clips";
                spot.lines = lines.clone();
                for line in lines {
                    // Nothing is asked of the shell.
                    if let Line::Hit(hit) = line
                        && let Some(source) = Spot::icon_source(hit)
                    {
                        spot.icons.insert(source, None);
                    }
                }
                spot.selected = *marked;
                if let Some(marked) = marked {
                    spot.reveal(*marked);
                    if *name == "long" {
                        // Between two rows.
                        spot.scroll += 17.0;
                    }
                }
                let panel = crate::theme::in_look(dark, || spot.paint()).unwrap();
                let mut sheet = Pixmap::new(panel.width(), panel.height()).unwrap();
                sheet.fill(Color::from_rgba8(96, 132, 160, 255));
                crate::render::blit(&mut sheet, &panel, 0.0, 0.0, 1.0);
                let look = if dark { "dark" } else { "light" };
                let file = format!("spotlight-new-{name}-{look}.png");
                sheet.save_png(file).unwrap();
            }
        }
    }

    /// A list of `n` files under one heading.
    fn listing(n: usize) -> Spot {
        let mut spot = spot("a", 1.0);
        spot.lines = vec![Line::Heading("Documents")];
        let files = (0..n).map(|i| entry(&i.to_string(), Kind::File, ""));
        spot.lines.extend(files);
        spot.selected = Some(1);
        // Drawing isn't what's tested, and asks for icons.
        spot.visible = false;
        spot
    }

    #[test]
    fn a_long_list_scrolls_to_whats_marked_and_no_further() {
        let mut spot = listing(40);
        assert_eq!(spot.view_height(), LIST);
        assert_eq!(spot.panel_height(), spot.tallest());
        let shows = |spot: &Spot, i: usize| {
            let (top, h) = spot.layout()[i];
            let from = FIELD + GAP;
            top >= from && top + h <= from + LIST
        };
        for _ in 0..39 {
            spot.move_selection(true);
            assert!(shows(&spot, spot.selected.unwrap()), "{:?}", spot.selected);
        }
        assert_eq!(spot.scroll, spot.most_scroll());
        // Round to the first, whose heading shows with it.
        spot.move_selection(true);
        assert_eq!((spot.selected, spot.scroll), (Some(1), 0.0));
        spot.move_selection(false);
        assert_eq!((spot.selected, spot.scroll), (Some(40), spot.most_scroll()));
        // One that shows already doesn't move the list.
        spot.move_selection(false);
        assert_eq!(spot.scroll, spot.most_scroll());
        // The wheel stops at both ends.
        spot.wheel(-1200, 100.0);
        assert_eq!(spot.scroll, spot.most_scroll());
        for _ in 0..40 {
            spot.wheel(120, 100.0);
        }
        assert_eq!(spot.scroll, 0.0);
    }

    #[test]
    fn a_short_list_never_scrolls_and_the_screen_limits_a_long_one() {
        let mut spot = listing(3);
        assert_eq!(spot.most_scroll(), 0.0);
        spot.wheel(-120, 100.0);
        assert_eq!(spot.scroll, 0.0);
        let mut spot = listing(40);
        spot.room = 300.0;
        assert_eq!(spot.panel_height(), 300.0);
        spot.selected = Some(20);
        spot.reveal(20);
        assert!(spot.scroll > 0.0 && spot.scroll <= spot.most_scroll());
    }

    #[test]
    fn only_rows_that_show_are_under_the_pointer() {
        let mut spot = listing(40);
        let from = FIELD + GAP;
        // The field and the heading aren't results, nor is what's under the list.
        assert_eq!(spot.hit_at(FIELD / 2.0), None);
        assert_eq!(spot.hit_at(from + 1.0), None);
        assert_eq!(spot.hit_at(from + HEADING + 1.0), Some(1));
        assert_eq!(spot.hit_at(from + LIST + 1.0), None);
        // Scrolled by one row and a bit.
        spot.scroll = HEADING + ROW + 10.0;
        assert_eq!(spot.hit_at(from + 1.0), Some(2));
        assert_eq!(spot.hit_at(from - 1.0), None);
    }

    #[test]
    fn searching_again_keeps_to_whats_marked() {
        let mut spot = listing(0);
        spot.host.windows = || {
            let window = |n: isize| Entry::window(n, &format!("abc {n}"), "App", "none", false);
            (1..4).map(window).collect()
        };
        SOURCES.set(search::Sources {
            web: false,
            ..search::Sources::ALL.files_only()
        });
        // Windows aren't files, so nothing is found of them there.
        spot.field = Field::with("abc");
        spot.search();
        assert!(spot.lines.iter().all(|line| !matches!(line,
            Line::Hit(Hit::Entry(e)) if e.kind == Kind::Window)));
        SOURCES.set(search::Sources::ALL);
        spot.search();
        let marked = spot
            .lines
            .iter()
            .rposition(|line| matches!(line, Line::Hit(Hit::Entry(e)) if e.kind == Kind::Window));
        assert!(marked.is_some());
        spot.selected = marked;
        spot.search_again();
        assert_eq!(spot.selected, marked);
        // What's gone leaves the first marked.
        spot.host.windows = Vec::new;
        spot.windows = None;
        let first = spot.lines.iter().position(|l| matches!(l, Line::Hit(_)));
        spot.search_again();
        assert_eq!(spot.selected, first);
    }

    #[test]
    fn nothing_is_marked_before_anything_is_asked_for() {
        let mut spot = listing(0);
        spot.host.recents = || {
            let app = |n: usize| Entry::new(format!("App {n}"), Kind::App, "", "", "");
            let file = Entry::new("a.txt", Kind::File, "", "", "");
            (0..9).map(app).chain([file]).collect()
        };
        spot.field = Field::default();
        spot.search();
        let count = |spot: &Spot, kind| {
            let is = |line: &&Line| matches!(line, Line::Hit(Hit::Entry(e)) if e.kind == kind);
            spot.lines.iter().filter(is).count()
        };
        assert_eq!(spot.selected, None);
        assert_eq!(
            (count(&spot, Kind::App), count(&spot, Kind::File)),
            (RECENTS, 1)
        );
        spot.move_selection(true);
        assert_eq!(spot.selected, Some(1));
        // With files only, no apps.
        spot.files = true;
        spot.search();
        assert_eq!((count(&spot, Kind::App), count(&spot, Kind::File)), (0, 1));
    }

    #[test]
    fn the_web_search_goes_to_the_chosen_engine_or_the_browsers() {
        use crate::settings::SearchEngine::*;
        let brave = Some(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe");
        let edge = Some(r"C:\Program Files (x86)\Microsoft\Edge\Application\MSEDGE.EXE");
        let chrome = Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe");
        assert_eq!(
            web_address(Automatic, brave, "rust & c++"),
            "https://search.brave.com/search?q=rust+%26+c%2B%2B"
        );
        assert_eq!(
            web_address(Automatic, edge, "a"),
            "https://www.bing.com/search?q=a"
        );
        assert_eq!(
            web_address(Automatic, chrome, "a"),
            "https://www.google.com/search?q=a"
        );
        assert_eq!(
            web_address(Automatic, None, "a"),
            "https://www.google.com/search?q=a"
        );
        // A chosen engine ignores the browser.
        assert_eq!(
            web_address(DuckDuckGo, brave, "a b"),
            "https://duckduckgo.com/?q=a+b"
        );
        for engine in crate::settings::SearchEngine::ALL {
            assert!(engine.address().contains("%s"), "{engine:?}");
        }
    }

    #[test]
    fn web_searches_are_encoded() {
        assert_eq!(url_encode("rust & c++"), "rust+%26+c%2B%2B");
        assert_eq!(url_encode("café"), "caf%C3%A9");
    }
}
