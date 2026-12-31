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

use tiny_skia::{BlendMode, Color, IntRect, Pixmap, PixmapPaint, Transform};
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
    DefWindowProcW, DestroyWindow, GetForegroundWindow, IDC_ARROW, IDC_IBEAM, PostMessageW,
    SW_HIDE, SW_SHOWNORMAL, SWP_SHOWWINDOW, SetForegroundWindow, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
};
use windows::core::{HSTRING, w};

use crate::actions::Action;
use crate::clipboard::Clip;
use crate::field::{Change, Field, Place};
use crate::render::rounded_rect;
use crate::search::{self, Entry, Hit, Kind, Line, MACBAR_SETTINGS};
use crate::signs::Sign;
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

/// Sizes at 100% scaling. On a narrow screen it's as wide as leaves `BESIDE` at each side.
const WIDTH: f32 = 660.0;
const BESIDE: f32 = 24.0;
/// The field is a capsule while it's alone; with results under it, the panel's corners are as
/// round as the others'.
const FIELD: f32 = 58.0;
const HEADING: f32 = 28.0;
/// The first hit, with two lines, and a sum's answer, with large figures.
const LEAD: f32 = 56.0;
const ANSWER: f32 = 76.0;
const ROW: f32 = 40.0;
const ICON: f32 = 26.0;
/// The tallest the list gets before it scrolls.
const LIST: f32 = 422.0;
/// How far a notch of the wheel moves it.
const NOTCH: f32 = 120.0;
/// Under the line below the field, and under the list.
const GAP: f32 = 3.0;
const FOOT: f32 = 10.0;
/// The room between the panel's edge and the marked row, at the sides.
const INSET: f32 = 10.0;
/// From the panel's edge to the icons and headings, and to the words at the right.
const EDGE: f32 = 22.0;
/// From the panel's edge to the results' names, and to what's typed above them.
const NAMES: f32 = EDGE + ICON + 12.0;
const QUERY: f32 = 58.0;
/// The round button that clears the field, and how far in its middle is.
const KNOB: f32 = 26.0;
const KNOB_IN: f32 = 31.0;
/// The room at the end of each row for what Return does with it, kept in every row so that
/// marking one moves nothing.
const GUTTER: f32 = 78.0;
/// How strong the field's name is.
const PLACEHOLDER: f32 = 0.78;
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

/// The buttons in the field.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Knob {
    /// Goes from everything to files only and to the clipboard history, and back.
    Scope,
    Clear,
}

struct Spot {
    hwnd: HWND,
    host: Host,
    scale: f32,
    /// How wide the panel is, in points.
    wide: f32,
    surface: Option<Surface>,
    field: Field,
    lines: Vec<Line>,
    /// The line marked, always a hit.
    selected: Option<usize>,
    /// How far down the list is scrolled, in pixels.
    scroll: f32,
    /// What was used lately shows while nothing is typed: Down asks for it.
    recent: bool,
    /// The host's recent things and open windows, asked for once each time Spotlight opens,
    /// when they're first wanted.
    recents: Option<Vec<Entry>>,
    windows: Option<Vec<Entry>>,
    /// The mouse button went down in the field and is held, to select in it.
    picking: bool,
    /// The button under the pointer, and the one that's held down.
    hovered: Option<Knob>,
    pressed: Option<Knob>,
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
            wide: WIDTH,
            lines: Vec::new(),
            selected: None,
            scroll: 0.0,
            recent: false,
            recents: None,
            windows: None,
            picking: false,
            hovered: None,
            pressed: None,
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
            coming: Default::default(),
        }));
    }
    let front = unsafe { GetForegroundWindow() };
    let Some(hwnd) = with(|s| {
        s.previous = usable_previous(front, s.hwnd);
        s.visible = true;
        s.clipboard = false;
        s.files = false;
        s.recent = false;
        (s.hovered, s.pressed) = (None, None);
        s.paste = None;
        s.field.caret_on = true;
        // The last search stays, marked so typing replaces it, as on macOS.
        s.field.select_all();
        s.place();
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

/// Puts Spotlight away as its Quick Look, which had the keyboard, goes for another app.
pub fn put_away() {
    hide();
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

    /// The panel's corners: half the field while that's alone, which makes a capsule of it.
    fn radius(&self) -> f32 {
        match self.lines.is_empty() {
            true => self.px(FIELD) / 2.0,
            false => self.px(crate::design::PANEL_RADIUS),
        }
    }

    /// Centred on the screen with the pointer, a fifth of the way down.
    fn place(&mut self) {
        let screen = crate::shell::screen_at(crate::win::cursor()).monitor;
        let across = (screen.right - screen.left) as f32 / self.scale;
        self.wide = WIDTH.min(across - 2.0 * BESIDE);
        let width = self.px(self.wide) as i32;
        self.origin = POINT {
            x: (screen.left + screen.right - width) / 2,
            y: screen.top + (screen.bottom - screen.top) / 5,
        };
        // Room for the shadow below it, as above.
        self.room = (screen.bottom as f32 - self.origin.y as f32 - self.px(MARGIN)).max(0.0);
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
        self.recent &= empty;
        self.lines = if self.clipboard {
            let found = crate::clipboard::find(&crate::clipboard::history(), query);
            let heading = match (found.is_empty(), empty) {
                (true, true) => "Nothing copied yet",
                (true, false) => "Nothing found in the clipboard",
                _ => search::CLIPBOARD,
            };
            let rows = found.into_iter().map(|clip| Line::Hit(Hit::Clip(clip)));
            std::iter::once(Line::Heading(heading))
                .chain(rows)
                .collect()
        } else if empty {
            match self.recent {
                true => {
                    let recents = self.recents.get_or_insert_with(self.host.recents);
                    recent_lines(recents, sources)
                }
                false => Vec::new(),
            }
        } else {
            let mut lines = match sources.calculator {
                true => money(query, self.hwnd),
                false => Vec::new(),
            };
            let windows = self.windows.get_or_insert_with(self.host.windows);
            let index = search::index().lock().unwrap_or_else(|e| e.into_inner());
            let entries = index.entries().chain(windows.iter());
            lines.extend(search::find(entries, query, &index.uses, sources));
            if lines.is_empty() {
                let nothing = if self.files {
                    "No files found"
                } else {
                    "Nothing found"
                };
                lines.push(Line::Heading(nothing));
            }
            lines
        };
        self.selected = self.lines.iter().position(|l| matches!(l, Line::Hit(_)));
        self.scroll = 0.0;
        self.texts.clear();
        self.draw();
    }

    /// Searches once more as there's something new to find, keeping to the result that's marked
    /// and to where the list is scrolled.
    fn search_again(&mut self) {
        let (marked, scroll) = (self.hit().cloned(), self.scroll);
        // Only a mark that was moved is kept: otherwise it goes to what's on top now.
        let top = (self.lines.iter()).position(|line| matches!(line, Line::Hit(_)));
        let moved = self.selected != top;
        self.search();
        let first = self.selected;
        let same = |line: &Line| matches!((line, &marked), (Line::Hit(a), Some(b)) if a == b);
        if moved
            && let Some(at) = self.lines.iter().position(same)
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

    /// Whether line `i` is a first hit, which has two lines.
    fn leads(&self, i: usize) -> bool {
        let over = i.checked_sub(1).and_then(|over| self.lines.get(over));
        matches!(over, Some(Line::Heading(search::TOP_HIT | search::ACTION)))
    }

    fn line_height(&self, i: usize) -> f32 {
        self.px(match &self.lines[i] {
            Line::Heading(_) => HEADING,
            Line::Hit(Hit::Sum(..)) => ANSWER,
            Line::Hit(_) if self.leads(i) => LEAD,
            Line::Hit(_) => ROW,
        })
    }

    /// How tall all the lines are together.
    fn list_height(&self) -> f32 {
        (0..self.lines.len()).map(|i| self.line_height(i)).sum()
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
        (0..self.lines.len())
            .map(|i| {
                let (top, h) = (y, self.line_height(i));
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
        let heights: Vec<f32> = (0..self.lines.len()).map(|i| self.line_height(i)).collect();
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

    /// What's searched, as the button in the field says it.
    fn scope(&self) -> &'static str {
        match (self.clipboard, self.files) {
            (true, _) => "Clipboard",
            (_, true) => "Files",
            _ => "All",
        }
    }

    /// The place of `knob` on the panel, in pixels: left, top, width and height; None while
    /// it isn't there.
    fn knob(&self, knob: Knob) -> Option<[f32; 4]> {
        let side = self.px(KNOB);
        let top = ((self.px(FIELD) - side) / 2.0).round();
        let clear = self.px(self.wide - KNOB_IN) - (side / 2.0).round();
        let empty = self.field.is_empty();
        match knob {
            Knob::Clear => (!empty).then_some([clear, top, side, side]),
            Knob::Scope => {
                let style = text::Style {
                    size: crate::design::LABEL_TEXT * self.scale,
                    bold: false,
                };
                let words = self.scope();
                let wide = text::place(words, words.len(), &style) + self.px(18.0);
                let end = match empty {
                    true => clear + side,
                    false => clear - self.px(14.0),
                };
                Some([(end - wide).round(), top, wide.round(), side])
            }
        }
    }

    /// The button in the field at panel point `(x, y)`.
    fn knob_at(&self, x: f32, y: f32) -> Option<Knob> {
        [Knob::Scope, Knob::Clear].into_iter().find(|&knob| {
            self.knob(knob).is_some_and(|[left, top, w, h]| {
                x >= left && x < left + w && y >= top && y < top + h
            })
        })
    }

    /// Does what `knob` is for.
    fn use_knob(&mut self, knob: Knob) {
        match knob {
            Knob::Clear => {
                self.field.clear();
            }
            Knob::Scope => {
                let files = SOURCES.get().files_only().any_files();
                (self.files, self.clipboard) = match (self.files, self.clipboard) {
                    (false, false) if files => (true, false),
                    (_, false) if crate::clipboard::on() => (false, true),
                    _ => (false, false),
                };
                self.field.deselect();
            }
        }
        self.search();
    }

    /// Where the field's words are, in the window.
    fn field_place(&self) -> Place {
        let s = self.scale;
        let x = self.px(MARGIN) + self.px(QUERY);
        let scope = self.knob(Knob::Scope).map_or(0.0, |[left, ..]| left);
        Place {
            x,
            mid: self.px(MARGIN) + self.px(FIELD) / 2.0,
            room: self.px(MARGIN) + scope - self.px(14.0) - x,
            size: crate::design::FIELD_TEXT * s,
            caret_height: 24.0 * s,
            // Before the field's name, clear of its first letter.
            empty_caret: -4.0 * s,
            faint: PLACEHOLDER,
            scale: s,
        }
    }

    /// Where an icon for `hit` comes from: something the shell can name. None for one that has
    /// a sign.
    fn icon_source(hit: &Hit) -> Option<String> {
        match hit {
            _ if sign_of(hit).is_some() => None,
            Hit::Entry(e) if e.target == MACBAR_SETTINGS => {
                Some(std::env::current_exe().ok()?.to_string_lossy().into_owned())
            }
            Hit::Entry(e) => Some(match e.as_window() {
                Some((_, icon)) => icon.to_owned(),
                None => e.target.clone(),
            }),
            _ => None,
        }
    }

    fn icon(&mut self, hit: &Hit) -> Option<&Pixmap> {
        let side = self.px(ICON) as u32;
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
        let Some(canvas) = self.paint() else {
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
                width: self.px(self.wide),
                height: self.panel_height(),
                radius: self.radius(),
            };
            surface.present_faded(self.hwnd, &canvas, origin, self.coming.alpha());
            self.glass.sync_panel(self.hwnd, origin, size, bar);
            self.glass.fade(self.coming.opacity());
        }
    }

    /// The panel's picture, with room around it for the shadow.
    fn paint(&mut self) -> Option<Pixmap> {
        let s = self.scale;
        let m = self.px(MARGIN);
        let width = self.px(self.wide);
        let height = self.panel_height();
        let (sw, sh) = ((width + 2.0 * m) as u32, (height + 2.0 * m) as u32);
        let mut canvas = Pixmap::new(sw, sh)?;
        let id = Transform::identity();
        let radius = self.radius();

        // The sheet: over glass, which draws its shadow, background and edge, only kept
        // clickable.
        if self.glass.shows() {
            let clear = Color::from_rgba8(0, 0, 0, 1);
            crate::render::fill_rounded(&mut canvas, m, m, width, height, radius, clear);
        } else {
            let look = crate::render::Shadow {
                steps: 8,
                spread: 2.5 * s,
                drop: 6.0 * s,
                alpha: 10,
            };
            crate::render::shadow(&mut canvas, m, m, width, height, radius, look);
            let sheet = crate::theme::sheet();
            crate::render::fill_rounded(&mut canvas, m, m, width, height, radius, sheet);
            let edge = rounded_rect(m + 0.5, m + 0.5, width - 1.0, height - 1.0, radius)?;
            crate::render::edge(&mut canvas, &edge, 46);
            let place = (m, m, width, height);
            crate::design::lit_edge(&mut canvas, &edge, place, s, crate::player::OWN_EDGE);
        }

        let ink = crate::theme::ink(255);
        let glass_x = m + 32.5 * s;
        let field_mid = m + self.px(FIELD) / 2.0;
        crate::signs::draw(&mut canvas, Sign::Search, glass_x, field_mid, 23.0 * s, ink);
        self.paint_knobs(&mut canvas);

        // The list, whose first and last rows may show only in part: what they cover beyond it
        // is put back.
        if !self.lines.is_empty() {
            let (top, tall) = (m + self.px(FIELD) + self.px(GAP), self.view_height());
            // Restore both clipped rows. The bottom margin can be shorter than a row.
            let scrolls = self.most_scroll() > 0.0;
            let row = self.px(ANSWER).ceil() as u32;
            let beyond = if scrolls {
                let above = top as u32;
                let below = (top + tall) as u32;
                let strips = [
                    (above.saturating_sub(row), above.min(row)),
                    (below, sh.saturating_sub(below).min(row)),
                ];
                strips.map(|(y, h)| {
                    let rect = IntRect::from_xywh(0, y as i32, sw, h)?;
                    Some((y as i32, canvas.clone_rect(rect)?))
                })
            } else {
                [None, None]
            };
            self.paint_list(&mut canvas, top..top + tall);
            for (y, strip) in beyond.iter().flatten() {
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
            let (left, long) = (m + self.px(INSET), width - 2.0 * self.px(INSET));
            let (y, line) = (m + self.px(FIELD), crate::theme::line());
            crate::render::fill_rounded(&mut canvas, left, y, long, 1.0, 0.0, line);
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

    /// Draws the buttons in the field.
    fn paint_knobs(&mut self, canvas: &mut Pixmap) {
        let (s, m) = (self.scale, self.px(MARGIN));
        for knob in [Knob::Scope, Knob::Clear] {
            let Some([x, y, w, h]) = self.knob(knob) else {
                continue;
            };
            let (x, y) = (m + x, m + y);
            let scoped = knob == Knob::Scope && (self.files || self.clipboard);
            let fill = match (scoped, self.hovered == Some(knob)) {
                (true, true) => crate::theme::accent_hover(255),
                (true, false) => crate::theme::accent_row(255),
                (false, true) => crate::theme::pressed(),
                (false, false) => crate::theme::hover(),
            };
            crate::design::piece(canvas, (x, y, w, h), h / 2.0, s, fill);
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let faint = crate::theme::faint();
            if knob == Knob::Clear {
                let mut ink = crate::theme::ink(255);
                ink.apply_opacity(faint);
                crate::signs::draw(canvas, Sign::Close, cx, cy, 15.0 * s, ink);
                continue;
            }
            let size = crate::design::LABEL_TEXT * s;
            if let Some((glyphs, used)) = self.text(self.scope(), size, false, w) {
                let left = (cx - *used as f32 / 2.0).round();
                let top = cy - glyphs.height() as f32 / 2.0;
                crate::render::blit_text_on(
                    canvas,
                    glyphs,
                    left,
                    top,
                    if scoped { 1.0 } else { faint },
                    scoped,
                );
            }
        }
    }

    /// Draws the lines that show between the tops and bottoms in `shown`, in window pixels.
    fn paint_list(&mut self, canvas: &mut Pixmap, shown: std::ops::Range<f32>) {
        let s = self.scale;
        let (m, width) = (self.px(MARGIN), self.px(self.wide));
        let icon_x = m + self.px(EDGE);
        let end = m + width - self.px(EDGE);
        let layout = self.layout();
        let leads: Vec<bool> = (0..self.lines.len()).map(|i| self.leads(i)).collect();
        // Out of the way while drawing keeps the text it makes.
        let lines = std::mem::take(&mut self.lines);
        for (i, line) in lines.iter().enumerate() {
            let (top, h) = layout[i];
            let top = m + top;
            if top + h <= shown.start || top >= shown.end {
                continue;
            }
            match line {
                Line::Heading(title) => {
                    let mid = top + 15.0 * s;
                    let faint = crate::theme::faint();
                    let words = (*title, 11.5, true);
                    self.words(canvas, words, (icon_x, end), mid, faint, false);
                }
                Line::Hit(hit) => {
                    let lit = self.selected == Some(i);
                    if lit {
                        let inset = self.px(INSET);
                        let (x, w) = (m + inset, width - 2.0 * inset);
                        let r = crate::design::ROW_RADIUS * s;
                        let accent = crate::theme::accent_row(255);
                        crate::design::piece(canvas, (x, top, w, h), r, s, accent);
                    }
                    self.paint_hit(canvas, hit, (top, h), (lit, leads[i]));
                }
            }
        }
        self.lines = lines;
    }

    /// Draws one hit in the row at `top`, `h` tall: its icon, its name, what stands under or
    /// beside that, and while it's marked, what Return does with it.
    fn paint_hit(
        &mut self,
        canvas: &mut Pixmap,
        hit: &Hit,
        (top, h): (f32, f32),
        (lit, leads): (bool, bool),
    ) {
        let s = self.scale;
        let m = self.px(MARGIN);
        let (icon_side, icon_x) = (self.px(ICON), m + self.px(EDGE));
        let name_x = m + self.px(NAMES);
        let end = m + self.px(self.wide - EDGE);
        let mid = top + h / 2.0;
        let white = |canvas: &mut Pixmap, sign: Sign, x: f32, size: f32| {
            crate::signs::draw(canvas, sign, x, mid, size, Color::WHITE);
        };

        let icon_y = (mid - icon_side / 2.0).round();
        let icon_mid = icon_x + icon_side / 2.0;
        if let Hit::Clip(Clip::Picture(picture)) = hit {
            // In the middle of the icon's place, as wide or as tall as that.
            let small = &picture.small;
            let k = icon_side / small.width().max(small.height()) as f32;
            let (w, h) = (small.width() as f32 * k, small.height() as f32 * k);
            let (x, y) = ((icon_mid - w / 2.0).round(), (mid - h / 2.0).round());
            crate::render::draw_scaled(canvas, small, x, y, icon_side, 1.0);
        } else if let Some(sign) = sign_of(hit) {
            let size = match hit {
                Hit::Entry(_) | Hit::Clip(_) => 23.0,
                Hit::Web(_) | Hit::Spotify(_) => 20.0,
                _ => 22.0,
            };
            if lit {
                white(canvas, sign, icon_mid, size * s);
            } else {
                let ink = match sign {
                    Sign::Folder => crate::theme::rgba([64, 162, 232, 255], [23, 138, 211, 255]),
                    _ => crate::theme::ink(255),
                };
                crate::signs::draw(canvas, sign, icon_mid, mid, size * s, ink);
            }
        } else if let Some(icon) = self.icon(hit) {
            crate::render::draw_scaled(canvas, icon, icon_x, icon_y, icon_side, 1.0);
        } else {
            let ink = match lit {
                true => Color::from_rgba8(255, 255, 255, 50),
                false => crate::theme::ink(24),
            };
            crate::app_tile::waiting(canvas, icon_x, icon_y, icon_side, ink);
        }

        let (name, detail) = describe(hit);
        // Marked or not, what Return does has its room.
        let last = end - GUTTER * s;
        let faint = if lit { 1.0 } else { crate::theme::faint() };
        let mut ends = end;
        if lit {
            let sign = end - 7.5 * s;
            white(canvas, Sign::Enter, sign, 15.0 * s);
            let verb = verb_of(hit);
            let size = crate::design::LABEL_TEXT * s;
            if let Some((glyphs, used)) = self.text(verb, size, true, GUTTER * s) {
                ends = sign - 13.5 * s - *used as f32;
                let y = mid - glyphs.height() as f32 / 2.0;
                crate::render::blit(canvas, glyphs, ends, y, 1.0);
                ends -= 20.0 * s;
            }
        }
        // Two lines: its name, and what it is under that.
        let two = match hit {
            Hit::Sum(..) => Some((22.0, 29.2, 53.3)),
            _ if leads => Some((15.0, 19.2, 38.7)),
            _ => None,
        };
        if let Some((size, first, second)) = two {
            let room = (name_x, last);
            self.words(canvas, (&name, size, true), room, top + first * s, 1.0, lit);
            let small = crate::design::LABEL_TEXT;
            let below = self.shortened(&detail, small, last - name_x);
            let below = (below.as_str(), small, false);
            self.words(canvas, below, room, top + second * s, faint, lit);
            return;
        }
        // One: its name, and beside it where it is or how much there is of it.
        let small = crate::design::LABEL_TEXT;
        let detail = self.shortened(&detail, small, self.px(self.wide) * 0.42);
        let wide = self.wide_of(&detail, small);
        let room = last - if wide > 0.0 { wide + 16.0 * s } else { 0.0 };
        self.words(canvas, (&name, 14.0, true), (name_x, room), mid, 1.0, lit);
        if let Some((glyphs, used)) = self.text(&detail, small * s, false, wide + 2.0) {
            let (x, y) = (ends - *used as f32, mid - glyphs.height() as f32 / 2.0);
            crate::render::blit_text_on(canvas, glyphs, x.round(), y, faint, lit);
        }
    }

    /// Writes words of a size, in points, and boldness from `x` on, no further than `end`,
    /// their middle at `mid`; in white if `lit`.
    fn words(
        &mut self,
        canvas: &mut Pixmap,
        (words, size, bold): (&str, f32, bool),
        (x, end): (f32, f32),
        mid: f32,
        opacity: f32,
        lit: bool,
    ) {
        // Letters stand a little low in their picture.
        let mid = mid - 0.7 * self.scale;
        if let Some((glyphs, _)) = self.text(words, size * self.scale, bold, end - x) {
            let y = mid - glyphs.height() as f32 / 2.0;
            crate::render::blit_text_on(canvas, glyphs, x, y, opacity, lit);
        }
    }

    /// How wide `words` are at `size` points, in pixels.
    fn wide_of(&self, words: &str, size: f32) -> f32 {
        let style = text::Style {
            size: size * self.scale,
            bold: false,
        };
        text::place(words, words.len(), &style)
    }

    /// `path` with folders left out of its middle until it fits in `room`.
    fn shortened(&self, path: &str, size: f32, room: f32) -> String {
        shortened(path, |text| self.wide_of(text, size) <= room)
    }
}

/// `path`, whose folders stand apart by " › ", as much of it as `fits`: where it starts and
/// where it ends say most, so "…" stands for those between.
fn shortened(path: &str, fits: impl Fn(&str) -> bool) -> String {
    const APART: &str = " › ";
    let parts: Vec<&str> = path.split(APART).collect();
    if parts.len() < 2 || fits(path) {
        return path.to_owned();
    }
    for kept in (2..parts.len()).rev() {
        let last = parts[parts.len() + 1 - kept..].join(APART);
        let text = format!("{}{APART}…{APART}{last}", parts[0]);
        if fits(&text) {
            return text;
        }
    }
    format!("…{APART}{}", parts[parts.len() - 1])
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
        Some(Answer::Is(answer, how)) => vec![
            Line::Heading(search::CONVERSION),
            Line::Hit(Hit::Sum(answer, how)),
        ],
        _ if coming => vec![Line::Heading("Getting the exchange rates…")],
        _ => vec![Line::Heading("The exchange rates can't be had right now")],
    }
}

/// The sign of a hit that has one and not an icon of the shell's.
fn sign_of(hit: &Hit) -> Option<Sign> {
    Some(match hit {
        Hit::Entry(e) => match e.kind {
            Kind::App | Kind::Window => return None,
            Kind::Setting if e.target == MACBAR_SETTINGS => return None,
            Kind::Setting => match e.target.as_str() {
                "ms-settings:sound" => Sign::Sound,
                "ms-settings:display" => Sign::Screen,
                "ms-settings:bluetooth" => Sign::Bluetooth,
                "ms-settings:network-wifi" => Sign::Wifi,
                _ => Sign::Sliders,
            },
            Kind::Folder => Sign::Folder,
            // One without an ending is a file all the same, as "LICENSE".
            Kind::File if !e.name.contains('.') => Sign::File,
            Kind::File => return sign_of_file(&e.target),
        },
        Hit::Sum(_, how) if crate::calc::calculate(how).is_some() => Sign::Calculator,
        Hit::Sum(..) => Sign::Convert,
        Hit::Web(_) => Sign::Search,
        Hit::Spotify(_) => Sign::Note,
        Hit::Clip(Clip::Text(_)) => Sign::Lines,
        Hit::Clip(Clip::Files(paths)) => {
            let first = paths.first().map_or("", String::as_str);
            sign_of_file(first).unwrap_or(Sign::File)
        }
        Hit::Clip(Clip::Picture(_)) => Sign::Picture,
        Hit::Action(action) => match action {
            Action::PlayPause => Sign::Play,
            Action::NextSong => Sign::Next,
            Action::PreviousSong => Sign::Previous,
            Action::Sleep | Action::DoNotDisturb => Sign::Moon,
            Action::Lock => Sign::Lock,
            Action::Restart => Sign::Restart,
            Action::ShutDown => Sign::Power,
            Action::LogOut => Sign::Person,
            Action::DarkMode => Sign::Dark,
            Action::EmptyBin => Sign::Bin,
            Action::Mute => Sign::Mute,
            Action::Volume(_) => Sign::Sound,
            Action::Screenshot | Action::ScreenshotPart => Sign::Screenshot,
            Action::Timer(_) | Action::CancelTimer => Sign::Timer,
        },
    })
}

/// The sign of the file at `path`, by what its name ends with. None for a program or a
/// shortcut, whose own icon says more.
fn sign_of_file(path: &str) -> Option<Sign> {
    let name = path.rsplit('\\').next().unwrap_or(path);
    let ending = match name.rsplit_once('.') {
        Some((_, ending)) => ending.to_ascii_lowercase(),
        None => return Some(Sign::Folder),
    };
    Some(match ending.as_str() {
        "exe" | "lnk" | "url" | "msi" | "appref-ms" => return None,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "heic" | "svg" | "ico" | "tif"
        | "tiff" | "arw" | "raw" => Sign::Picture,
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "wmv" => Sign::Film,
        "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "mid" => Sign::Note,
        "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "c" | "h" | "cpp" | "cs" | "java" | "go"
        | "html" | "css" | "json" | "toml" | "yml" | "yaml" | "xml" | "sh" | "ps1" | "bat"
        | "ino" | "rc" | "sql" | "ipynb" => Sign::Code,
        _ => Sign::File,
    })
}

/// What Return does with `hit`, in a word.
fn verb_of(hit: &Hit) -> &'static str {
    match hit {
        Hit::Entry(e) if e.kind == Kind::Window => "Show",
        Hit::Entry(_) => "Open",
        Hit::Sum(..) => "Copy",
        Hit::Web(_) | Hit::Spotify(_) => "Search",
        Hit::Clip(_) => "Paste",
        Hit::Action(action) => action.verb(),
    }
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
                Kind::Setting => "System Settings".to_owned(),
            };
            (e.name.clone(), detail)
        }
        Hit::Sum(answer, how) => (answer.clone(), how.clone()),
        Hit::Web(query) => (format!("Search the web for “{query}”"), String::new()),
        Hit::Spotify(query) => (
            format!("Search Spotify for “{query}”"),
            "Opens Needle".to_owned(),
        ),
        Hit::Clip(clip) => (clip.title(), clip.detail()),
        Hit::Action(action) => {
            let name = match action {
                Action::DarkMode if crate::theme::windows_dark() => "Switch to Light Mode",
                Action::DarkMode => "Switch to Dark Mode",
                action => return (action.title(), action.note().to_owned()),
            };
            (name.to_owned(), action.note().to_owned())
        }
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
                menu.add(
                    MENU_REVEAL,
                    format!("Show in {}", crate::shell::files_app()),
                )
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
        Hit::Sum(answer, _) => {
            crate::clipboard::set_text(hwnd, &answer);
        }
        Hit::Web(query) => shell_open(&web_address(ENGINE.get(), browser().as_deref(), &query)),
        // Spaces aren't pluses there.
        Hit::Spotify(query) => {
            let words = url_encode(&query).replace('+', "%20");
            shell_open(&format!("spotify:search:{words}"));
        }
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

/// Moves the mark, and Quick Look with it if that's open. With nothing typed, Down lists what
/// was used lately.
fn step(hwnd: HWND, down: bool) {
    with(|s| {
        if s.lines.is_empty() && down {
            s.recent = true;
            s.search();
        } else {
            s.move_selection(down);
        }
    });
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
        // Alt+F4 puts it away; Windows would do away with the window for good.
        WM_CLOSE => {
            dismiss();
            LRESULT(0)
        }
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
                k if k == VK_TAB.0 => {
                    let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    step(hwnd, !back);
                }
                k if k == VK_DOWN.0 => step(hwnd, true),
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
                let m = s.px(MARGIN);
                let y = y as f32 - m;
                s.pressed = s.knob_at(x as f32 - m, y);
                s.picking = s.pressed.is_none() && y >= 0.0 && y < s.px(FIELD);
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
                let m = s.px(MARGIN);
                let knob = s.knob_at(x as f32 - m, y as f32 - m);
                if s.hovered != knob {
                    s.hovered = knob;
                    s.draw();
                }
                if up
                    && s.pressed
                        .take()
                        .is_some_and(|pressed| knob == Some(pressed))
                {
                    if let Some(knob) = knob {
                        s.use_knob(knob);
                    }
                    return (false, false);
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
                if x < 0.0 || x > s.px(s.wide) || y < 0.0 || s.knob_at(x, y).is_some() {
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

    #[test]
    fn the_best_match_that_comes_late_is_marked() {
        let mut spot = listing(0);
        SOURCES.set(search::Sources::ALL);
        spot.host.windows = Vec::new;
        spot.field = Field::with("abc");
        spot.search();
        // Nothing gathered yet: only the web search is there, and marked by itself.
        assert!(matches!(spot.hit(), Some(Hit::Web(_))), "{:?}", spot.lines);
        spot.host.windows = || vec![Entry::window(1, "abc", "App", "none", false)];
        spot.windows = None;
        spot.search_again();
        assert!(
            matches!(spot.hit(), Some(Hit::Entry(_))),
            "marked: {:?}",
            spot.hit()
        );
    }

    #[test]
    fn a_scrolled_answer_stays_in_the_list() {
        let mut bad = Vec::new();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut spot = spot("12-25", scale);
            spot.lines = vec![
                Line::Heading("Calculator"),
                Line::Hit(Hit::Sum("-13".into(), "12-25".into())),
                Line::Heading("Documents"),
            ];
            let files = (0..40).map(|i| entry(&format!("{i}.txt"), Kind::File, ""));
            spot.lines.extend(files);
            spot.selected = Some(1);
            let rest = spot.paint().unwrap();
            spot.scroll = spot.px(HEADING) + spot.px(ANSWER) - 4.0;
            let scrolled = spot.paint().unwrap();
            let (x, m) = (spot.px(MARGIN + INSET + 300.0) as u32, spot.px(MARGIN));
            let list = (m + spot.px(FIELD)) as u32;
            let wrong: Vec<i32> = (0..list - 1)
                .filter(|&y| rest.pixel(x, y) != scrolled.pixel(x, y))
                .map(|y| y as i32 - m as i32)
                .collect();
            println!("at {scale}: rows changed over the list, from the panel's top: {wrong:?}");
            if !wrong.is_empty() {
                bad.push(scale);
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn alt_f4_leaves_the_window() {
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SendMessageW, WM_SYSCOMMAND};
        register_class();
        let hwnd = crate::win::popup(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            w!("MacbarSpotlight"),
            w!("test"),
        )
        .unwrap();
        unsafe {
            SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(0xF060)), Some(LPARAM(0)));
            assert!(
                IsWindow(Some(hwnd)).as_bool(),
                "the window is gone for good"
            );
        }
    }

    /// Spotlight as it stands with `query` typed, for a picture.
    fn spot(query: &str, scale: f32) -> Spot {
        Spot {
            wide: WIDTH,
            recent: false,
            hovered: None,
            pressed: None,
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

    fn entry(name: &str, kind: Kind, detail: &str) -> Line {
        let target = format!("made-up:{name}");
        Line::Hit(Hit::Entry(Entry::new(name, kind, target, detail, "")))
    }

    #[test]
    fn partial_answers_cannot_paint_over_the_field_or_footer() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut s = spot("5", scale);
            s.lines = (0..12)
                .map(|_| Line::Hit(Hit::Sum("5 km".into(), "conversion".into())))
                .collect();
            s.scroll = s.px(64.0);
            let top = s.px(MARGIN) + s.px(FIELD) + s.px(GAP);
            let bottom = top + s.view_height();
            let blank = s.paint().unwrap();
            for i in [0, 6] {
                s.selected = Some(i);
                let marked = s.paint().unwrap();
                for y in [top as u32 - 3, bottom as u32 + 3] {
                    let row = IntRect::from_xywh(0, y as i32, marked.width(), 1).unwrap();
                    assert!(
                        blank.clone_rect(row).unwrap().data()
                            == marked.clone_rect(row).unwrap().data()
                    );
                }
            }
        }
    }

    fn copied_picture(width: u32, height: u32) -> Clip {
        let mut pixels = Pixmap::new(width, height).unwrap();
        pixels.fill(Color::from_rgba8(80, 150, 90, 255));
        let (w, h) = (width as f32, height as f32);
        let ink = Color::from_rgba8(240, 210, 90, 255);
        crate::render::circle(&mut pixels, w * 0.6, h * 0.4, h * 0.25, ink);
        crate::clipboard::picture(&pixels)
    }

    /// Draws Spotlight beside the design's, in both looks at 125 %, and what the design
    /// doesn't show: the clipboard, a list too long to show at once, and recent things.
    #[test]
    #[ignore = "writes target/coast/spotlight-*.png"]
    fn preview() {
        crate::glass::set_on(true);
        let heading = |words| Line::Heading(words);
        let act = |action| Line::Hit(Hit::Action(action));
        let sum = |answer: &str, how: &str| Line::Hit(Hit::Sum(answer.into(), how.into()));
        let (folder, file) = (Kind::Folder, Kind::File);
        let found = vec![
            heading(search::TOP_HIT),
            entry("Macbar", Kind::App, ""),
            heading("Folders"),
            entry("macbar", folder, "Projects"),
            entry("Macbar", folder, "My Files › Design"),
            heading("Documents"),
            entry("macbar.rc", file, "Projects › macbar"),
            entry("macbar.png", file, "Projects › macbar › assets"),
            heading("Web"),
            Line::Hit(Hit::Web("macbar".to_owned())),
        ];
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
        let mut copied = vec![heading(search::CLIPBOARD)];
        copied.extend(clips.into_iter().map(|clip| Line::Hit(Hit::Clip(clip))));
        let mut long = vec![heading("Documents")];
        let deep = "Projects › school › physics › second term › lab reports › finished";
        long.extend((0..30).map(|n| entry(&format!("Lecture {n}.pdf"), file, deep)));
        let recent = vec![
            heading("Recent Applications"),
            entry("Macbar", Kind::App, ""),
            heading("Recent Documents"),
            entry("notes.docx", file, "Documents › School"),
        ];
        let actions = vec![
            heading("Actions"),
            act(Action::Sleep),
            act(Action::Lock),
            act(Action::DarkMode),
            act(Action::EmptyBin),
            act(Action::ScreenshotPart),
            heading("Getting the exchange rates…"),
            heading("Calculator"),
            sum("1,550", "1,250 + 300"),
        ];
        let sheets: [(&str, &str, &str, Vec<Line>, usize); 9] = [
            ("found", "spot", "macbar", found, 1),
            ("empty", "spotempty", "", Vec::new(), 0),
            (
                "answer",
                "answer",
                "5 miles in km",
                vec![
                    heading(search::CONVERSION),
                    sum("8.04672 km", "5 mi × 1.609344"),
                ],
                1,
            ),
            (
                "timer",
                "timer",
                "timer 12 min",
                vec![heading(search::ACTION), act(Action::Timer(720))],
                1,
            ),
            (
                "restart",
                "restart",
                "restart",
                vec![heading(search::ACTION), act(Action::Restart)],
                1,
            ),
            ("clips", "", "", copied, 3),
            ("long", "", "lecture", long, 14),
            ("recent", "", "", recent, 1),
            ("actions", "", "s", actions, 2),
        ];
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            for (name, reference, query, lines, marked) in &sheets {
                let mut spot = spot(query, crate::reference::scale());
                spot.clipboard = *name == "clips";
                spot.lines = lines.clone();
                // Nothing is asked of the shell.
                let icon = crate::reference::part("spot-light", (415, 348, 33, 33));
                for line in lines {
                    if let Line::Hit(hit) = line
                        && let Some(source) = Spot::icon_source(hit)
                    {
                        spot.icons.insert(source, icon.clone());
                    }
                }
                spot.selected = Some(*marked).filter(|&marked| marked > 0);
                if let Some(marked) = spot.selected {
                    spot.reveal(marked);
                }
                if *name == "long" {
                    // Between two rows.
                    spot.scroll += 17.0;
                }
                let m = spot.px(MARGIN);
                let bar = crate::glass::Bar {
                    left: m,
                    top: m,
                    width: spot.px(spot.wide),
                    height: spot.panel_height(),
                    radius: spot.radius(),
                };
                // Where the design has it on its screen.
                let at = |px| crate::reference::at(px) - m as i32;
                let at = (at(388), at(218));
                let picture = spot.paint().unwrap();
                let sheets = [(bar, crate::glass::PANEL)];
                let name = format!("spotlight-{name}");
                crate::reference::compare(&name, reference, &picture, at, &sheets);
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
        assert_eq!(spot.panel_height(), FIELD + GAP + LIST + FOOT);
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
    fn the_first_hit_and_answers_are_taller_and_rows_are_found_by_their_own_height() {
        let mut spot = spot("a", 1.0);
        spot.lines = vec![
            Line::Heading(search::TOP_HIT),
            entry("a", Kind::File, ""),
            Line::Heading("Documents"),
            entry("b", Kind::File, ""),
            Line::Heading(search::CONVERSION),
            Line::Hit(Hit::Sum("1".to_owned(), "1".to_owned())),
        ];
        let heights: Vec<f32> = spot.layout().iter().map(|(_, h)| *h).collect();
        assert_eq!(heights, [HEADING, LEAD, HEADING, ROW, HEADING, ANSWER]);
        for (i, (top, h)) in spot.layout().into_iter().enumerate() {
            let hit = matches!(spot.lines[i], Line::Hit(_)).then_some(i);
            assert_eq!(spot.hit_at(top), hit);
            assert_eq!(spot.hit_at(top + h - 1.0), hit);
        }
        assert_eq!(
            spot.panel_height(),
            FIELD + GAP + heights.iter().sum::<f32>() + FOOT
        );
    }

    #[test]
    fn the_fields_buttons_clear_it_and_change_what_is_searched() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut spot = spot("query", scale);
            spot.visible = false;
            let middle = |spot: &Spot, knob| {
                let [x, y, w, h] = spot.knob(knob).unwrap();
                (x + w / 2.0, y + h / 2.0)
            };
            for knob in [Knob::Scope, Knob::Clear] {
                let (x, y) = middle(&spot, knob);
                assert_eq!(spot.knob_at(x, y), Some(knob));
                assert!(x < spot.px(WIDTH) && y < spot.px(FIELD));
            }
            // What's typed ends before them.
            let place = spot.field_place();
            let [scope, ..] = spot.knob(Knob::Scope).unwrap();
            assert!(place.x + place.room < spot.px(MARGIN) + scope);
            spot.use_knob(Knob::Scope);
            assert_eq!((spot.scope(), spot.files), ("Files", true));
            spot.use_knob(Knob::Scope);
            assert_eq!(spot.scope(), "All");
            spot.use_knob(Knob::Clear);
            assert!(spot.field.is_empty() && spot.knob(Knob::Clear).is_none());
        }
    }

    #[test]
    fn a_long_path_keeps_where_it_starts_and_ends() {
        let path = "Projects › macbar › assets › icons";
        let cut = |most: usize| shortened(path, |text| text.chars().count() <= most);
        assert_eq!(cut(99), path);
        assert_eq!(cut(29), "Projects › … › assets › icons");
        assert_eq!(cut(20), "Projects › … › icons");
        assert_eq!(cut(9), "… › icons");
        assert_eq!(shortened("Application", |_| false), "Application");
    }

    #[test]
    fn a_file_has_the_sign_of_its_kind_and_a_program_its_own_icon() {
        for (path, sign) in [
            (r"C:\a\main.rs", Some(Sign::Code)),
            (r"C:\a\Photo.JPG", Some(Sign::Picture)),
            (r"C:\a\essay.docx", Some(Sign::File)),
            (r"C:\a.b\folder", Some(Sign::Folder)),
            (r"C:\a\setup.exe", None),
        ] {
            assert_eq!(sign_of_file(path), sign, "{path}");
        }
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
    fn what_was_used_lately_is_listed_once_its_asked_for() {
        let mut spot = listing(0);
        spot.host.recents = || {
            let app = |n: usize| Entry::new(format!("App {n}"), Kind::App, "", "", "");
            let file = Entry::new("a.txt", Kind::File, "", "", "");
            (0..9).map(app).chain([file]).collect()
        };
        spot.field = Field::default();
        // Only the field, until Down asks what was used lately.
        spot.search();
        assert!(spot.lines.is_empty() && spot.selected.is_none());
        assert_eq!(spot.radius(), FIELD / 2.0);
        spot.recent = true;
        spot.search();
        let count = |spot: &Spot, kind| {
            let is = |line: &&Line| matches!(line, Line::Hit(Hit::Entry(e)) if e.kind == kind);
            spot.lines.iter().filter(is).count()
        };
        assert_eq!(spot.selected, Some(1));
        assert_eq!(
            (count(&spot, Kind::App), count(&spot, Kind::File)),
            (RECENTS, 1)
        );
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
