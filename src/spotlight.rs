//! Spotlight: a search field in the middle of the screen, as on macOS. Typing lists apps,
//! settings, files and folders, sums and a web search as you go; Return opens the one marked
//! (Ctrl+Return shows a file in its folder), the arrows move between them, Ctrl+1 switches to
//! Apps, Ctrl+2 to files and folders only, Ctrl+4 to the clipboard history, and Esc or a click elsewhere puts it away. It opens with Win+S, or with a tap of the
//! Windows key if that's chosen in Settings.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use tiny_skia::{Color, IntRect, Paint, Pixmap, Transform};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW, IShellItem, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_IDLIST, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHCreateItemFromParsingName,
    SHELLEXECUTEINFOW, SHGetIDListFromObject, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetForegroundWindow, IDC_ARROW, IDC_IBEAM, IsWindowVisible,
    PostMessageW, SW_HIDE, SW_SHOWNORMAL, SWP_SHOWWINDOW, SetForegroundWindow, ShowWindow,
    WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::{HSTRING, w};

use crate::field::{Change, Field, Place};
use crate::render::Canvas;
use crate::render::rounded_rect;
use crate::search::{self, Hit, Kind, Line, MACBAR_SETTINGS};
use crate::surface::Surface;
use crate::text;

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

/// Sizes at 100% scaling.
const WIDTH: f32 = 660.0;
/// The field is a capsule while it's alone, and its curve stays the panel's corners as the
/// results open under it.
const FIELD: f32 = 54.0;
const HEADING: f32 = 24.0;
const ROW: f32 = 36.0;
const ICON: f32 = 28.0;
/// The room between the panel's edge and the marked row, at the sides and under the last.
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
/// How many copies the clipboard history lists at once.
const CLIPS_SHOWN: usize = 12;

/// What Spotlight asks of the dock.
pub struct Host {
    /// Open Macbar's settings window.
    pub settings: fn(),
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
        s.glass.hide();
        s.behind = None;
        s.hwnd
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            crate::win::stop_timer(hwnd, CARET_TIMER);
            crate::win::stop_timer(hwnd, FOCUS_TIMER);
            crate::win::start_timer(hwnd, TRIM_TIMER, TRIM_MS);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Puts Spotlight away and gives the front back to the window that had it, as Esc does.
fn dismiss() {
    let previous = with(|s| s.previous).flatten();
    hide();
    if let Some(window) = previous {
        unsafe {
            let _ = SetForegroundWindow(window);
        }
    }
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
    /// its results, so the picture reaches the bottom of the screen.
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
            bottom: screen.bottom,
        });
        self.behind = if flat {
            None
        } else {
            crate::lens::behind(area, crate::lens::PANEL)
        };
    }

    fn search(&mut self) {
        let _span = crate::trace::Span::new("  a search");
        let lines = if self.clipboard {
            let found = crate::clipboard::find(&crate::clipboard::history(), &self.field.query);
            let mut lines = vec![Line::Heading(if found.is_empty() {
                "Nothing copied yet"
            } else {
                search::CLIPBOARD
            })];
            // The newest that fit on screen; typing finds older ones.
            lines.extend(
                found
                    .into_iter()
                    .take(CLIPS_SHOWN)
                    .map(|text| Line::Hit(Hit::Clip(text))),
            );
            lines
        } else {
            let index = search::index().lock().unwrap_or_else(|e| e.into_inner());
            let query = &self.field.query;
            let sources = match self.files {
                true => SOURCES.get().files_only(),
                false => SOURCES.get(),
            };
            search::find(index.entries(), query, &index.uses, sources)
        };
        let mut lines = lines;
        search::fit(&mut lines, self.room, |lines| self.height_of(lines));
        self.lines = lines;
        self.selected = self.lines.iter().position(|l| matches!(l, Line::Hit(_)));
        self.texts.clear();
        self.draw();
    }

    /// The height of a panel listing `lines`.
    fn height_of(&self, lines: &[Line]) -> f32 {
        let rows: f32 = lines
            .iter()
            .map(|line| match line {
                Line::Heading(_) => self.px(HEADING),
                Line::Hit(_) => self.px(ROW),
            })
            .sum();
        match lines.is_empty() {
            true => self.px(FIELD),
            false => self.px(FIELD) + self.px(GAP) + rows + self.px(INSET),
        }
    }

    /// The top and height of each line, from the panel's top.
    fn layout(&self) -> Vec<(f32, f32)> {
        let mut y = self.px(FIELD) + self.px(GAP);
        self.lines
            .iter()
            .map(|line| {
                let h = match line {
                    Line::Heading(_) => self.px(HEADING),
                    Line::Hit(_) => self.px(ROW),
                };
                let top = y;
                y += h;
                (top, h)
            })
            .collect()
    }

    fn panel_height(&self) -> f32 {
        self.height_of(&self.lines)
    }

    /// The line under panel point `y`.
    fn line_at(&self, y: f32) -> Option<usize> {
        self.layout()
            .iter()
            .position(|&(top, h)| y >= top && y < top + h)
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
            (None, _) => 0,
            (Some(i), true) => (i + 1) % hits.len(),
            (Some(i), false) => (i + hits.len() - 1) % hits.len(),
        };
        self.selected = Some(hits[next]);
        self.draw();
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
            Hit::Clip(_) => return None,
        })
    }

    fn icon(&mut self, hit: &Hit) -> Option<&Pixmap> {
        let source = Self::icon_source(hit)?;
        let side = self.px(ICON) as u32;
        let app = matches!(hit, Hit::Entry(e) if e.kind == Kind::App);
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

        // The query, or the field's name while it's empty, in line with the results' names.
        let name_x = m + self.px(NAMES);
        let end = m + width - self.px(EDGE);
        let room = end - name_x;
        let field_size = 22.0 * s;
        let placeholder = if self.clipboard {
            "Search Clipboard"
        } else if self.files {
            "Search Files"
        } else {
            "Spotlight Search"
        };
        let glyphs = if self.field.is_empty() {
            self.text(placeholder, field_size, false, room).cloned()
        } else {
            None
        };
        let place = Place {
            x: name_x,
            mid: field_mid,
            room,
            size: field_size,
            caret_height: 24.0 * s,
            // Before the field's name, clear of its first letter.
            empty_caret: -4.0 * s,
            faint: PLACEHOLDER,
            scale: s,
        };
        self.field.draw(&mut canvas, glyphs.as_ref(), &place);

        if !self.lines.is_empty() {
            let rule = tiny_skia::Rect::from_xywh(icon_x, m + self.px(FIELD), end - icon_x, 1.0);
            if let Some(rule) = rule {
                paint.set_color(crate::theme::ink(30));
                canvas.fill_rect(rule, &paint, id, None);
            }
        }
        let layout = self.layout();
        let lines = self.lines.clone();
        for (i, line) in lines.iter().enumerate() {
            let (top, h) = layout[i];
            let top = m + top;
            let mid = top + h / 2.0;
            match line {
                Line::Heading(title) => {
                    if let Some((glyphs, _)) = self.text(title, 11.0 * s, true, room) {
                        // Low in its row, close to the results it names.
                        let y = top + h - 2.0 * s - glyphs.height() as f32;
                        crate::render::blit_text(
                            &mut canvas,
                            glyphs,
                            icon_x,
                            y,
                            crate::theme::faint(),
                        );
                    }
                }
                Line::Hit(hit) => {
                    let lit = self.selected == Some(i);
                    if lit {
                        // Its corners turn round the same points as the panel's, so the room
                        // between them is as wide round the bend as along the sides.
                        let inset = self.px(INSET);
                        let row = rounded_rect(
                            m + inset,
                            top,
                            width - 2.0 * inset,
                            h,
                            self.radius() - inset,
                        );
                        if let Some(shape) = row {
                            paint.set_color(crate::theme::accent_row(255));
                            canvas.fill_shape(&shape, &paint);
                        }
                    }
                    // Copied text has no icon: its words start where the icons would.
                    let name_x = if matches!(hit, Hit::Clip(_)) {
                        icon_x
                    } else {
                        let y = (mid - icon_side / 2.0).round();
                        match self.icon(hit) {
                            Some(icon) => {
                                let canvas = &mut canvas;
                                crate::render::draw_scaled(canvas, icon, icon_x, y, icon_side, 1.0);
                            }
                            None => {
                                let ink = match lit {
                                    true => Color::from_rgba8(255, 255, 255, 50),
                                    false => crate::theme::ink(24),
                                };
                                crate::app_tile::waiting(&mut canvas, icon_x, y, icon_side, ink);
                            }
                        }
                        name_x
                    };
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
                        crate::render::blit_text_on(&mut canvas, glyphs, name_x, y, 1.0, lit);
                        detail_room -= *used as f32 + 16.0 * s;
                    }
                    if !detail.is_empty() && detail_room > 30.0 * s {
                        if let Some((glyphs, used)) = self.text(&detail, 12.0 * s, false, width) {
                            // Long folder paths keep their end, the folder the file is in.
                            let shown = (*used as f32).min(detail_room).floor();
                            let (x, y) = (end - shown, mid - glyphs.height() as f32 / 2.0);
                            let opacity = if lit { 0.85 } else { crate::theme::faint() };
                            let cut = *used - shown as u32;
                            let part = (cut > 0)
                                .then(|| {
                                    let end = IntRect::from_xywh(
                                        cut as i32,
                                        0,
                                        (shown as u32).max(1),
                                        glyphs.height(),
                                    );
                                    end.and_then(|r| glyphs.clone_rect(r))
                                })
                                .flatten();
                            let words = part.as_ref().unwrap_or(glyphs);
                            crate::render::blit_text_on(&mut canvas, words, x, y, opacity, lit);
                        }
                    }
                }
            }
        }
        Some(canvas)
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
                Kind::File | Kind::Folder => e.detail.clone(),
                Kind::App => "Application".to_owned(),
                Kind::Setting => String::new(),
            };
            (e.name.clone(), detail)
        }
        Hit::Sum(answer) => (format!("= {answer}"), "Return to copy".to_owned()),
        Hit::Web(query) => (format!("Search the web for “{query}”"), String::new()),
        Hit::Clip(text) => {
            // The first line that says something, and how much more there is.
            let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            let lines = text.lines().count();
            let detail = if lines > 1 {
                format!("{lines} lines")
            } else {
                String::new()
            };
            (first.trim().chars().take(200).collect(), detail)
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

/// A right-click on result line `line`: selects it and offers what can be done with it.
fn result_menu(line: usize) {
    let Some((entry, hwnd)) = with(|s| {
        let Some(Line::Hit(Hit::Entry(entry))) = s.lines.get(line) else {
            return None;
        };
        let entry = entry.clone();
        if s.selected != Some(line) {
            s.selected = Some(line);
            s.draw();
        }
        Some((entry, s.hwnd))
    })
    .flatten() else {
        return;
    };
    if entry.target == MACBAR_SETTINGS {
        return;
    }
    let is_path = matches!(entry.kind, Kind::File | Kind::Folder);
    let mut menu = crate::menu::Menu::new();
    menu.add(MENU_OPEN, "Open");
    if RUN_AS_ADMIN.load(Ordering::Relaxed) && matches!(entry.kind, Kind::App | Kind::File) {
        menu.add(MENU_ADMIN, "Run as administrator");
    }
    if is_path {
        menu.separator();
        menu.add(MENU_REVEAL, "Show in File Explorer");
        menu.add(MENU_COPY_PATH, "Copy Path");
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
        MENU_REVEAL => open_selected(How::Reveal),
        MENU_COPY_PATH => {
            set_clipboard(hwnd, &entry.target);
            dismiss();
        }
        _ => {}
    }
}

/// Opens the marked line's hit, the way `how` says.
fn open_selected(how: How) {
    let Some((hit, settings, hwnd)) = with(|s| {
        let hit = match s.selected.and_then(|i| s.lines.get(i)) {
            Some(Line::Hit(hit)) => Some(hit.clone()),
            _ => None,
        };
        (hit, s.host.settings, s.hwnd)
    }) else {
        return;
    };
    let Some(hit) = hit else { return };
    hide();
    match hit {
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
        Hit::Sum(answer) => set_clipboard(hwnd, &answer),
        // Copied again, ready to paste where it's wanted, as macOS's clipboard history does.
        Hit::Clip(text) => set_clipboard(hwnd, &text),
        Hit::Web(query) => shell_open(&web_address(ENGINE.get(), browser().as_deref(), &query)),
    }
}

const CF_UNICODETEXT: u32 = 13;

fn set_clipboard(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let target = GlobalLock(memory).cast::<u16>();
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
                let _ = GlobalUnlock(memory);
                let _ = SetClipboardData(
                    CF_UNICODETEXT,
                    Some(windows::Win32::Foundation::HANDLE(memory.0)),
                );
            }
        }
        let _ = CloseClipboard();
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
            // Clicking anywhere else, or switching apps, puts Spotlight away.
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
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
                            s.field.all_selected = false;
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
                            s.field.all_selected = false;
                            s.search();
                        });
                    }
                }
                k if k == VK_DOWN.0 || (k == VK_TAB.0) => {
                    with(|s| s.move_selection(true));
                }
                k if k == VK_UP.0 => {
                    with(|s| s.move_selection(false));
                }
                k if k == VK_RETURN.0 => open_selected(how_held()),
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
                _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let unit = wparam.0 as u16;
            // Read before borrowing: the clipboard is Windows' to hand over.
            let pasted = (unit == crate::field::PASTE)
                .then(|| crate::field::clipboard_text(hwnd))
                .flatten();
            with(|s| match s.field.char(unit, pasted) {
                Change::Text => s.search(),
                Change::Look => s.draw(),
                Change::None => {}
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let open = with(|s| {
                let moved = s.last_mouse != (x, y);
                s.last_mouse = (x, y);
                let m = s.px(MARGIN);
                let line = s.line_at(y as f32 - m);
                let on_hit = line.filter(|&i| matches!(s.lines[i], Line::Hit(_)));
                if let Some(i) = on_hit {
                    if moved && s.selected != Some(i) {
                        s.selected = Some(i);
                        s.draw();
                    }
                }
                message == WM_LBUTTONUP && on_hit.is_some()
            });
            if open == Some(true) {
                open_selected(how_held());
            }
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
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let line = with(|s| {
                let m = s.px(MARGIN);
                s.line_at(y as f32 - m)
                    .filter(|&i| matches!(s.lines[i], Line::Hit(_)))
            })
            .flatten();
            if let Some(line) = line {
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
                    s.search();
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
            host: Host { settings: || {} },
            scale,
            surface: None,
            field: Field::with(query),
            lines: Vec::new(),
            selected: None,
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
            spot.field.all_selected = all_selected;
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
        // The clipboard history, whose rows have no icons.
        let mut spot = spot("", 2.0);
        spot.clipboard = true;
        spot.lines = vec![Line::Heading(search::CLIPBOARD)];
        for text in ["A line copied earlier", "Several\nlines\nof it"] {
            spot.lines.push(Line::Hit(Hit::Clip(text.to_owned())));
        }
        spot.selected = Some(2);
        spot.paint()
            .unwrap()
            .save_png("spotlight-clips.png")
            .unwrap();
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
