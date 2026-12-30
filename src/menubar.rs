//! The bar along the top of the screen, as on macOS: a system menu and the name of the app in
//! front on the left; status icons and the clock on the right.

use std::cell::RefCell;
use std::rc::Rc;

use tiny_skia::{
    Color, ColorU8, IntRect, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke,
    Transform,
};
use windows::Win32::Foundation::{HWND, POINT, RECT, SYSTEMTIME};
use windows::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SMONTHDAY, TIME_NOSECONDS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};
use windows::core::{PCWSTR, w};

use crate::bar_order::{self, BarOrder};
use crate::devices::Kind;
use crate::render::Canvas;
use crate::render::rounded_rect;
use crate::settings::Extra;
use crate::signs::Sign;
use crate::stats::{Usage, speed_text};
use crate::status::{Battery, Network, Status, Volume};
use crate::surface::Surface;
use crate::text;

/// Bar height at 100% display scaling.
const HEIGHT: f32 = 28.0;
/// The room between what one item at the bar's right draws and what the next does, as even
/// as on macOS. Every item there takes its place through `slot`, which keeps it so.
const SPACING: f32 = 16.0;
/// How far the pointer goes with the button down before a press on an item becomes a drag.
const DRAG_AFTER: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    /// The system menu, under the mark at the far left.
    System,
    /// The name of the app in front.
    App,
    Battery,
    /// The Wi-Fi icon, opening the Wi-Fi menu.
    Wifi,
    /// The cable's icon, or the only network icon.
    Network,
    /// The speaker, opening the Sound menu.
    Sound,
    /// An app's tray icon, by its place among the icons shown.
    Tray(usize),
    /// The arrow the tray icons are tucked behind.
    TrayArrow,
    Clock,
    /// What's playing, with a play or pause mark.
    NowPlaying,
    /// The orange and green dots for an app using the microphone or camera.
    Privacy,
    /// Two switches, opening Control Center.
    ControlCenter,
    /// How busy the processor, memory and network are.
    Stats,
    /// The charge of a Bluetooth device, opening the Bluetooth menu.
    Charge(Kind),
    /// The magnifying glass, opening Spotlight.
    Spotlight,
    /// The keyboard language, like "EN", opening the input menu.
    Language,
    /// One of the items shown always or only while active, such as Bluetooth.
    Extra(Extra),
}

impl Item {
    /// The piece of the bar's right side that `self` is dragged with, None for the items that
    /// stay put: those at the left, and the clock with what stands beside it.
    fn piece(self) -> Option<Piece> {
        Some(match self {
            Item::System | Item::App | Item::Clock | Item::Privacy | Item::ControlCenter => {
                return None;
            }
            Item::Spotlight => Piece::Own("spotlight"),
            Item::Sound => Piece::Own("sound"),
            Item::Network | Item::Wifi => Piece::Own("network"),
            Item::Battery => Piece::Own("battery"),
            Item::Charge(_) => Piece::Own(bar_order::CHARGES),
            Item::Extra(extra) => Piece::Own(extra.key()),
            Item::Language => Piece::Own("language"),
            Item::Stats => Piece::Own("stats"),
            Item::NowPlaying => Piece::Own("now_playing"),
            Item::TrayArrow => Piece::Own(bar_order::TRAY_ARROW),
            Item::Tray(index) => Piece::Tray(index),
        })
    }
}

/// What moves as one when the user drags it to another place in the bar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    /// One of the bar's own, by its key in the user's order.
    Own(&'static str),
    /// An app's tray icon, by its place among the icons shown.
    Tray(usize),
}

/// The left button is down on an item that can be dragged.
struct Press {
    item: Item,
    /// The key of its piece. A tray icon keeps it as others come and go.
    key: String,
    /// Where the pointer was in the bar.
    at: (i32, i32),
    /// Once it's a drag, the user's order from before it.
    before: Option<Vec<String>>,
}

/// What a press on an item came to.
#[derive(Debug, PartialEq)]
pub enum Release {
    Click(Item),
    /// A drag that put the items in another order.
    Moved,
    /// A drag that changed nothing, or a press on something that's gone by now.
    Nothing,
}

/// How one of the extra items looks just now.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtraLook {
    pub extra: Extra,
    /// Off items, such as Bluetooth switched off, are drawn faint.
    pub on: bool,
    /// Written beside the sign: the time left on the timer.
    pub text: Option<String>,
}

/// What the Dynamic Island has to show in the place of the bar's own items, and where it stands,
/// in pixels from the bar's left end. While it stands there the bar leaves those items out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct OnIsland {
    playing: bool,
    timer: bool,
    span: Option<(f32, f32)>,
}

/// The menu bars: the primary screen's first, then one for every other screen when that's
/// asked for. They show the same things, but each slides, hides and takes clicks on its own.
pub struct MenuBars {
    bars: Vec<MenuBar>,
    /// How many are on a screen. The rest wait, put away, for one to be plugged in again.
    used: usize,
    /// The one the pointer was last on: hits and menus are about it.
    current: usize,
    /// The order the user gave the items at the right.
    order: BarOrder,
}

impl MenuBars {
    pub fn new(mut main: MenuBar, order: BarOrder) -> Self {
        main.order = order.keys.clone();
        main.chosen = order.chosen.clone();
        Self {
            bars: vec![main],
            used: 1,
            current: 0,
            order,
        }
    }

    /// The primary screen's bar, whose window runs the bars' timers and gets their messages.
    pub fn main(&self) -> &MenuBar {
        &self.bars[0]
    }

    pub fn main_mut(&mut self) -> &mut MenuBar {
        &mut self.bars[0]
    }

    pub fn current(&self) -> &MenuBar {
        &self.bars[self.current]
    }

    pub fn current_mut(&mut self) -> &mut MenuBar {
        &mut self.bars[self.current]
    }

    /// The bar with window `hwnd`.
    pub fn at(&mut self, hwnd: HWND) -> Option<&mut MenuBar> {
        self.all_mut().find(|bar| bar.hwnd == hwnd)
    }

    /// Makes the bar with window `hwnd` the current one.
    pub fn point_at(&mut self, hwnd: HWND) {
        let found = self.all().position(|bar| bar.hwnd == hwnd);
        if let Some(i) = found {
            self.current = i;
        }
    }

    /// The bars on a screen.
    pub fn all(&self) -> impl Iterator<Item = &MenuBar> {
        self.bars[..self.used].iter()
    }

    pub fn all_mut(&mut self) -> impl Iterator<Item = &mut MenuBar> {
        self.bars[..self.used].iter_mut()
    }

    /// Every bar made so far, on a screen or not.
    pub fn made(&self) -> usize {
        self.bars.len()
    }

    /// Gives every bar the same mark, those on no screen too.
    pub fn set_mark(&mut self, mark: Option<Mark>) {
        for bar in &mut self.bars {
            bar.set_mark(mark.clone());
        }
    }

    /// Keeps the order the items were dragged into on the bar with window `hwnd`, and puts
    /// those of the other bars in it too.
    pub fn keep_order(&mut self, hwnd: HWND) {
        self.share_order(hwnd);
        self.order.save();
    }

    /// Whether the icon with `key` stays in the bar.
    pub fn stays(&self, key: &str) -> bool {
        bar_order::stays(&self.order.chosen, key, self.main().parts.tray_arrow)
    }

    /// The icon with `key` is to stay in the bar, or to go behind the arrow; kept for good.
    pub fn choose(&mut self, key: &str, stays: bool) {
        let tuck_all = self.main().parts.tray_arrow;
        bar_order::choose(&mut self.order.chosen, key, stays, tuck_all);
        for bar in &mut self.bars {
            bar.chosen = self.order.chosen.clone();
            // An open arrow shows the tucked ones too, so tucking one would change nothing.
            bar.tray_open &= stays;
            bar.draw();
        }
        self.order.save();
    }

    /// A click on the current bar's arrow, which every bar follows.
    pub fn toggle_tray(&mut self) {
        self.current_mut().toggle_tray();
        let now = (self.current().tray_open, self.current().tray_past);
        for bar in &mut self.bars {
            if (bar.tray_open, bar.tray_past) != now {
                (bar.tray_open, bar.tray_past) = now;
                bar.draw();
            }
        }
    }

    /// Whether the tucked icons are out with the pointer on none of the bars, so that it's time
    /// for them to go back.
    pub fn tray_waits(&self) -> bool {
        self.bars.iter().any(|bar| bar.tray_open)
            && self.bars.iter().all(|bar| bar.hovered.is_none())
    }

    /// Puts the tucked icons back behind the arrow.
    pub fn close_tray(&mut self) {
        for bar in &mut self.bars {
            if std::mem::take(&mut bar.tray_open) {
                bar.draw();
            }
        }
    }

    fn share_order(&mut self, hwnd: HWND) {
        let Some(order) = self.at(hwnd).map(|bar| bar.order.clone()) else {
            return;
        };
        for bar in &mut self.bars {
            if bar.order != order {
                bar.order = order.clone();
                bar.draw();
            }
        }
        self.order.keys = order;
    }

    pub fn add(&mut self, mut bar: MenuBar) {
        bar.mirror(&self.bars[0]);
        self.bars.push(bar);
    }

    /// Lays the bars on `screens`, the primary one first, each with its display scale.
    pub fn lay(&mut self, screens: &[(RECT, f32)]) {
        let before = self.used;
        self.used = screens.len().clamp(1, self.bars.len());
        // One that was put away has missed what the others were told.
        if let [first, others @ ..] = &mut self.bars[..self.used] {
            for bar in others.iter_mut().skip(before - 1) {
                bar.mirror(first);
            }
        }
        if self.current >= self.used {
            self.current = 0;
        }
        let off = self.bars[0].off;
        for (i, bar) in self.bars.iter_mut().enumerate() {
            match screens.get(i) {
                Some((monitor, scale)) => {
                    // The primary screen's scale is the one everything else is drawn at.
                    if i > 0 {
                        bar.set_scale(*scale);
                    }
                    bar.place(monitor);
                    bar.set_off(off);
                }
                None => bar.put_away(),
            }
        }
    }
}

pub struct MenuBar {
    pub hwnd: HWND,
    scale: f32,
    monitor: RECT,
    canvas: Option<(Pixmap, Surface)>,
    /// The texts of the last drawing. Windows takes far longer over a text than all the rest of
    /// the bar does, and most stay the same from one drawing to the next.
    words: RefCell<Vec<Words>>,
    /// The front app's name, in bold after the system menu.
    app_name: String,
    status: Option<Status>,
    /// The extra items showing now, right to left.
    extras: Vec<ExtraLook>,
    /// The apps' tray icons, in the order shown.
    tray: Vec<Pixmap>,
    /// Each tray icon's tooltip, in the same order.
    tips: Vec<String>,
    /// Each tray icon's key in the user's order, in the same order.
    tray_keys: Vec<String>,
    /// Tucked tray icons are out, until the arrow is clicked again.
    tray_open: bool,
    /// How many of them were out before these, where there's no room for all at once, and how
    /// many will have been when the arrow is clicked next: 0 if that puts them back.
    tray_past: usize,
    tray_next: usize,
    clock: String,
    /// Each item's left and right edge, as last drawn.
    items: Vec<(Item, f32, f32)>,
    /// The pieces that can be dragged, right to left, each with the left and right edge of its
    /// room, as last drawn.
    pieces: Vec<(Piece, f32, f32)>,
    /// The user's order of the pieces, by key and right to left. Empty until they drag one.
    order: Vec<String>,
    /// The apps' icons the user chose to keep in the bar, or to tuck behind the arrow.
    chosen: Vec<(String, bool)>,
    /// It's the primary screen's bar, which says where the icons are to the apps that ask.
    first: bool,
    press: Option<Press>,
    /// The item whose menu is open, drawn highlighted.
    open: Option<Item>,
    /// The item under the pointer, drawn lightly highlighted.
    hovered: Option<Item>,
    /// A full-screen app is in front.
    hidden: bool,
    /// Turned off in the settings.
    off: bool,
    /// Which parts show, and how the clock reads.
    parts: Parts,
    /// The keyboard language's two-letter code, like "EN".
    language: String,
    now_playing: Option<crate::media::NowPlaying>,
    /// How high the music visualizer's four bars are, each from 0 to `EQ_STEPS`.
    bars: [u8; 4],
    island: OnIsland,
    /// The processor, memory and network, while they're shown.
    usage: Option<Usage>,
    /// The charges of Bluetooth devices by kind, right to left.
    charges: Vec<(Kind, u8)>,
    privacy: crate::privacy::InUse,
    /// The user's own picture in place of the mark.
    mark: Option<Mark>,
    /// Show only while the pointer is at the top of the screen.
    auto_hide: bool,
    /// A maximized app is in front on the bar's screen and the bar should give it the room.
    over_maximized: bool,
    /// The pointer reached the top of the screen and hasn't left the bar since.
    pointer_near: bool,
    /// How far the bar has slid into view, 0 to 1.
    shown: f32,
    last_step: std::time::Instant,
    window_visible: bool,
    /// The clear bar's text is white rather than black, once the wallpaper has said.
    white_text: Option<bool>,
    /// The glass under the bar.
    glass: crate::glass::Glass,
    /// That glass bent at its lower edge, over a wallpaper that holds still.
    pub lens: crate::lens::Lens,
}

impl MenuBar {
    pub fn new(hwnd: HWND, scale: f32) -> Self {
        Self {
            hwnd,
            scale,
            monitor: RECT::default(),
            canvas: None,
            words: RefCell::default(),
            app_name: String::new(),
            status: None,
            extras: Vec::new(),
            tray: Vec::new(),
            tips: Vec::new(),
            tray_keys: Vec::new(),
            tray_open: false,
            tray_past: 0,
            tray_next: 0,
            clock: clock_text(true, ClockFormat::default()),
            items: Vec::new(),
            pieces: Vec::new(),
            order: Vec::new(),
            chosen: Vec::new(),
            first: true,
            press: None,
            open: None,
            hovered: None,
            hidden: false,
            off: false,
            parts: Parts::default(),
            language: String::new(),
            now_playing: None,
            bars: [0; 4],
            island: OnIsland::default(),
            usage: None,
            charges: Vec::new(),
            privacy: crate::privacy::InUse::default(),
            mark: None,
            auto_hide: false,
            over_maximized: false,
            pointer_near: false,
            shown: 1.0,
            last_step: std::time::Instant::now(),
            // Its window is made out of sight, until `appear`.
            window_visible: false,
            white_text: None,
            glass: crate::glass::Glass::new(crate::glass::MENU_BAR),
            lens: crate::lens::Lens::new(crate::lens::MENU_BAR),
        }
    }

    /// A bar for another screen: out of sight until it's laid on one.
    pub fn extra(hwnd: HWND, scale: f32) -> Self {
        Self {
            off: true,
            first: false,
            ..Self::new(hwnd, scale)
        }
    }

    /// Takes on what `from` shows, leaving how it sits on its own screen alone.
    fn mirror(&mut self, from: &MenuBar) {
        self.app_name = from.app_name.clone();
        self.status = from.status;
        self.extras = from.extras.clone();
        self.tray = from.tray.clone();
        self.tips = from.tips.clone();
        self.tray_keys = from.tray_keys.clone();
        self.order = from.order.clone();
        self.tray_open = from.tray_open;
        self.tray_past = from.tray_past;
        self.chosen = from.chosen.clone();
        self.clock = from.clock.clone();
        self.parts = from.parts;
        self.language = from.language.clone();
        self.now_playing = from.now_playing.clone();
        self.bars = from.bars;
        self.usage = from.usage;
        self.charges = from.charges.clone();
        self.privacy = from.privacy.clone();
        self.mark = from.mark.clone();
        self.auto_hide = from.auto_hide;
    }

    /// Lets go of what a bar on no screen needs none of.
    fn put_away(&mut self) {
        self.off = true;
        self.update_window();
        self.canvas = None;
        self.monitor = RECT::default();
        self.pointer_near = false;
        self.open = None;
        self.hovered = None;
        self.glass.put_away();
        self.lens.stop();
    }

    fn set_scale(&mut self, scale: f32) {
        if scale != self.scale {
            self.scale = scale;
            self.draw();
        }
    }

    /// Where the bar is on the screen when fully shown.
    fn place_on_screen(&self) -> RECT {
        RECT {
            bottom: self.monitor.top + self.height(),
            ..self.monitor
        }
    }

    /// Notices windows over the bar while there's bent glass to show, and says whether it's
    /// time to read the wallpaper behind it.
    pub fn watch_lens(&mut self) -> Option<crate::lens::Tick> {
        if !self.window_visible || !self.glass.shows() || !crate::lens::on() {
            return None;
        }
        let place = self.place_on_screen();
        let (redraw, tick) = self.lens.watch(place, place, false);
        if redraw {
            self.draw();
        }
        Some(tick)
    }

    /// When the wallpaper behind the bar is to be read next, while it shows.
    pub fn lens_due(&self) -> Option<std::time::Instant> {
        let shows = self.window_visible && self.glass.shows() && crate::lens::on();
        shows.then(|| self.lens.due_at()).flatten()
    }

    /// Looks again at what's under the bar, when the last look may be out of date: none is
    /// taken while there's no glass.
    pub fn look_under_bar(&mut self) {
        let place = self.place_on_screen();
        self.lens.look(place, false);
    }

    pub fn lens_received(&mut self) {
        if self.lens.receive() {
            self.draw();
        }
    }

    /// Bar height in pixels: what it takes from the top of the screen.
    pub fn height(&self) -> i32 {
        (HEIGHT * self.scale).round() as i32
    }

    /// Lays the bar along the top of `monitor`.
    pub fn place(&mut self, monitor: &RECT) {
        if *monitor != self.monitor {
            self.monitor = *monitor;
            self.draw();
        }
    }

    /// Puts the bar on the screen as Macbar starts, unless it has reason to stay away.
    pub fn appear(&mut self) {
        self.update_window();
        self.draw();
    }

    /// Hides the bar while a full-screen app is in front.
    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        self.update_window();
        if !hidden {
            self.draw();
        }
    }

    /// Turns the bar off altogether, or back on.
    pub fn set_off(&mut self, off: bool) {
        if off != self.off {
            self.off = off;
            self.update_window();
            self.draw();
            // Apps that ask where the taskbar is hear Explorer's own answer again.
            if off && self.first {
                crate::tray::set_places(None, Vec::new());
            }
        }
    }

    /// Which parts of the bar show, and how the clock reads.
    pub fn set_parts(&mut self, parts: Parts) {
        if parts != self.parts {
            // Switching the arrow on starts with the icons behind it.
            self.tray_open &= parts.tray_arrow == self.parts.tray_arrow;
            self.parts = parts;
            self.clock = clock_text(parts.date, parts.clock);
            self.draw();
        }
    }

    /// Milliseconds until the clock next changes: the next second if it shows seconds,
    /// otherwise the next minute.
    pub fn ms_to_next_tick(&self) -> u32 {
        let now: SYSTEMTIME = unsafe { GetLocalTime() };
        if self.parts.clock.seconds {
            1000 - (now.wMilliseconds as u32).min(999)
        } else {
            let into_minute = now.wSecond as u32 * 1000 + now.wMilliseconds as u32;
            60_000 - into_minute.min(59_999)
        }
    }

    /// Whether the bar stays away until the pointer reaches the top of the screen, as
    /// macOS's "Automatically hide and show the menu bar: Always".
    pub fn set_auto_hide(&mut self, auto_hide: bool) {
        self.auto_hide = auto_hide;
    }

    /// A maximized app is in front and the bar slides away for it, whatever the auto-hide
    /// setting.
    pub fn set_over_maximized(&mut self, over_maximized: bool) {
        self.over_maximized = over_maximized;
    }

    /// Whether the bar stays out of the way unless the pointer brings it down.
    fn keeps_away(&self) -> bool {
        self.auto_hide || self.over_maximized
    }

    fn wants_shown(&self) -> bool {
        !self.keeps_away() || self.pointer_near || self.open.is_some() || self.press.is_some()
    }

    /// Whether the bar needs `step` called: it's watching for the pointer or sliding.
    pub fn needs_steps(&self) -> bool {
        !self.off && (self.keeps_away() || self.sliding())
    }

    /// Hidden and at rest, only waiting for the pointer to reach the top of the screen: an
    /// edge strip can watch for that, so no steps are needed until it does.
    pub fn waiting(&self) -> bool {
        self.needs_steps()
            && self.shown == 0.0
            && !self.pointer_near
            && self.open.is_none()
            && !self.sliding()
    }

    /// Whether the bar can show at all: it isn't off, nor hidden for a full-screen app.
    pub fn can_show(&self) -> bool {
        !self.off && !self.hidden
    }

    pub fn monitor(&self) -> RECT {
        self.monitor
    }

    pub fn sliding(&self) -> bool {
        self.shown != if self.wants_shown() { 1.0 } else { 0.0 }
    }

    /// Follows the pointer at `cursor` and slides the bar in or out. Returns whether it needs
    /// more steps.
    pub fn step(&mut self, cursor: POINT) -> bool {
        let m = self.monitor;
        // Screens may stand one above another.
        let over_screen =
            cursor.x >= m.left && cursor.x < m.right && cursor.y >= m.top && cursor.y < m.bottom;
        if !over_screen || cursor.y >= m.top + self.height() {
            self.pointer_near = false;
        } else if cursor.y <= m.top {
            self.pointer_near = true;
        }
        let now = std::time::Instant::now();
        let target = if self.wants_shown() { 1.0 } else { 0.0 };
        // A slide starting from rest moves one frame's worth, not the time since the last
        // slide, which would make it jump.
        let at_rest = self.shown == 0.0 || self.shown == 1.0;
        let dt = if at_rest {
            1.0 / 60.0
        } else {
            now.duration_since(self.last_step).as_secs_f32().min(0.05)
        };
        self.last_step = now;
        if self.shown != target {
            // A full slide takes about 0.15 s, and none with Windows' animations off or on the
            // battery saver.
            let still = crate::island::song::still();
            let change = if still { 1.0 } else { dt / 0.15 };
            self.shown = if target > self.shown {
                (self.shown + change).min(1.0)
            } else {
                (self.shown - change).max(0.0)
            };
            self.update_window();
            self.draw();
        }
        self.needs_steps()
    }

    /// Shows the bar's window when there's something of it to see.
    fn update_window(&mut self) {
        let visible = !self.hidden && !self.off && self.shown > 0.0;
        if !visible {
            self.glass.hide();
            if self.cancel_press() {
                self.hovered = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
        }
        if visible != self.window_visible {
            self.window_visible = visible;
            unsafe {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }

    pub fn set_app_name(&mut self, name: &str) {
        if name != self.app_name {
            self.app_name = name.to_owned();
            self.draw();
        }
    }

    /// The keyboard language's two-letter code, like "EN".
    pub fn set_language(&mut self, code: &str) {
        if code != self.language {
            self.language = code.to_owned();
            self.draw();
        }
    }

    /// Draws `mark` at the far left in place of Macbar's own, or that one again for None.
    pub fn set_mark(&mut self, mark: Option<Mark>) {
        if mark != self.mark {
            self.mark = mark;
            self.draw();
        }
    }

    pub fn control_center(&self) -> bool {
        self.parts.control_center
    }

    /// Something is playing, and the Now Playing item shows it.
    pub fn playing(&self) -> bool {
        self.parts.now_playing && self.music_playing() && !self.on_island(Item::NowPlaying)
    }

    /// Whether the island shows `item`, so the bar leaves it out.
    fn on_island(&self, item: Item) -> bool {
        let shows = match item {
            Item::NowPlaying => self.island.playing,
            Item::Extra(Extra::Timer) => self.island.timer,
            _ => false,
        };
        shows && self.island.span.is_some()
    }

    /// The island has what's playing or a timer to show, or neither, and stands over `span` of
    /// the bar, or nowhere for want of room. Returns whether that changed what's left to it.
    pub fn set_island(&mut self, playing: bool, timer: bool, span: Option<(f32, f32)>) -> bool {
        let left_out = |bar: &Self| {
            [Item::NowPlaying, Item::Extra(Extra::Timer)].map(|item| bar.on_island(item))
        };
        let shows = self.shown_items();
        let before = left_out(self);
        self.island = OnIsland {
            playing,
            timer,
            span,
        };
        // Nothing to draw where the bar had no such item anyway.
        if shows != self.shown_items() {
            self.draw();
        }
        before != left_out(self)
    }

    /// Whether what's playing and a timer have an item in the bar as it's set now.
    fn shown_items(&self) -> (bool, bool) {
        let timer = Item::Extra(Extra::Timer);
        (
            self.parts.now_playing
                && self.now_playing.is_some()
                && !self.on_island(Item::NowPlaying),
            self.extras.iter().any(|look| look.extra == Extra::Timer) && !self.on_island(timer),
        )
    }

    /// The room left and right of the bar's middle, from the app's name to the first item right
    /// of it, for an island that has what's `playing` or a `timer` to show. Those count as gone,
    /// and the tray icons that come in then as there, so this never changes because the island
    /// came or went.
    pub fn middle_room(&self, playing: bool, timer: bool) -> (f32, f32) {
        let s = self.scale;
        let width = (self.monitor.right - self.monitor.left) as f32;
        let middle = width / 2.0;
        let mut from = 0.0_f32;
        let mut to = width - 8.0 * s;
        for &(item, left, right) in &self.items {
            match item {
                Item::System | Item::App => from = from.max(right),
                _ if item.piece().is_none() => to -= right - left,
                _ => {}
            }
        }
        for &(piece, left, right) in &self.pieces {
            let gone = match piece {
                Piece::Tray(_) | Piece::Own(bar_order::TRAY_ARROW) => true,
                Piece::Own("now_playing") => playing,
                Piece::Own(key) => timer && key == Extra::Timer.key(),
            };
            if !gone {
                to -= right - left;
            }
        }
        let count = if self.parts.tray { self.tray.len() } else { 0 };
        let (kept, arrow) = self.tray_split(count, middle, to);
        if arrow {
            to = self.whole(to - self.arrow_slot());
        }
        let out = self.tray_out(count, kept);
        let icons = self.tray_room(out, from, middle, to).min(kept + out);
        to -= icons as f32 * self.tray_slot();
        (middle - from, to - middle)
    }

    /// Something is playing, whether or not the bar has an item for it.
    pub fn music_playing(&self) -> bool {
        self.now_playing.as_ref().is_some_and(|now| now.playing)
    }

    /// The play or pause mark after the title, or with the visualizer the four bars while it plays.
    fn paint_mark(
        &self,
        canvas: &mut Pixmap,
        x: f32,
        mid: f32,
        room: f32,
        mark: f32,
        playing: bool,
    ) {
        if self.parts.visualizer && playing {
            draw_equalizer(canvas, x, mid, room / EQ_WIDTH, &self.bars);
        } else {
            draw_play_mark(canvas, x + (room - mark) / 2.0, mid, mark, playing);
        }
    }

    /// The bar is on the screen at the moment, not hidden away.
    pub fn showing(&self) -> bool {
        self.can_show() && !self.waiting()
    }

    /// The visualizer's bars have moved: draws them if they are showing.
    pub fn set_bars(&mut self, bars: [u8; 4]) {
        if bars != self.bars {
            self.bars = bars;
            if self.parts.visualizer && self.playing() {
                self.draw();
            }
        }
    }

    pub fn set_now_playing(&mut self, now: Option<crate::media::NowPlaying>) {
        if now != self.now_playing {
            self.now_playing = now;
            if !self.on_island(Item::NowPlaying) {
                self.draw();
            }
        }
    }

    pub fn set_usage(&mut self, usage: Option<Usage>) {
        let reads = |usage: Option<Usage>| usage.map(|u| readout(&u));
        let changed = reads(usage) != reads(self.usage);
        self.usage = usage;
        if changed {
            self.draw();
        }
    }

    pub fn usage(&self) -> Option<Usage> {
        self.usage
    }

    pub fn set_privacy(&mut self, in_use: crate::privacy::InUse) {
        if in_use != self.privacy {
            self.privacy = in_use;
            self.draw();
        }
    }

    pub fn privacy(&self) -> &crate::privacy::InUse {
        &self.privacy
    }

    pub fn set_extras(&mut self, extras: Vec<ExtraLook>) {
        if self.extras != extras {
            // A timer the island shows changes nothing here as it counts down.
            let timer = self.on_island(Item::Extra(Extra::Timer));
            let shown = |looks: &[ExtraLook]| {
                let own = looks.iter().filter(|l| !timer || l.extra != Extra::Timer);
                own.cloned().collect::<Vec<_>>()
            };
            let changed = shown(&self.extras) != shown(&extras);
            self.extras = extras;
            if changed {
                self.draw();
            }
        }
    }

    pub fn set_charges(&mut self, charges: Vec<(Kind, u8)>) {
        if self.charges != charges {
            self.charges = charges;
            self.draw();
        }
    }

    /// The network, sound and battery as it shows them.
    pub fn last_status(&self) -> Option<Status> {
        self.status
    }

    pub fn set_status(&mut self, status: Status) {
        let old = self.status.replace(status);
        // The sound changes often, and only its own item shows it.
        let volume = self.parts.volume;
        let seen = |status: Status| Status {
            volume: status.volume.filter(|_| volume),
            headphones: status.headphones && volume,
            ..status
        };
        if old.map(seen) != Some(seen(status)) {
            self.draw();
        }
    }

    /// Whether the network icon stands for a cable. Beside Wi-Fi's own icon it always does.
    pub fn shows_cable(&self) -> bool {
        self.status
            .is_some_and(|s| self.wifi_icon(&s) || s.network == Network::Wired)
    }

    /// Whether Wi-Fi has an icon of its own, as on macOS.
    fn wifi_icon(&self, status: &Status) -> bool {
        self.parts.wifi && status.wifi.is_some()
    }

    /// The speaker's volume changed.
    pub fn set_volume(&mut self, volume: Option<Volume>) {
        if let Some(status) = self.status {
            self.set_status(Status { volume, ..status });
        }
    }

    /// Size of a tray icon in pixels.
    pub fn tray_icon_size(&self) -> u32 {
        (16.0 * self.scale).round() as u32
    }

    /// Shows `icons`, each with its tooltip and its key in the user's order.
    pub fn set_tray(&mut self, icons: Vec<(Pixmap, String, String)>) {
        let (mut tray, mut tips, mut keys) = (Vec::new(), Vec::new(), Vec::new());
        for (picture, tip, key) in icons {
            tray.push(picture);
            tips.push(tip);
            keys.push(key);
        }
        let keys = bar_order::distinct(keys);
        self.tips = tips;
        // Some apps set the same picture again every second or so, and one behind the arrow
        // changes unseen.
        let seen = |i| self.items.iter().any(|(item, ..)| *item == Item::Tray(i));
        let same = |i| self.tray.get(i) == tray.get(i) || !seen(i);
        let drawn = self.tray_keys == keys && (0..tray.len()).all(same);
        self.tray = tray;
        self.tray_keys = keys;
        if !drawn {
            self.draw();
        }
    }

    /// Where an app should open things for tray icon `index`: centred under it, at the
    /// bottom of the bar.
    pub fn tray_anchor(&self, index: usize) -> POINT {
        let (left, right) = self.span(self.stand_in(Item::Tray(index)));
        self.below((left + right) / 2.0)
    }

    /// Reads the clock again; redraws only when the text changed.
    pub fn tick_clock(&mut self) {
        let clock = clock_text(self.parts.date, self.parts.clock);
        if clock != self.clock {
            self.clock = clock;
            self.draw();
        }
    }

    /// Brings the tucked tray icons out, or puts them back. With more of them than there's room
    /// for, each click brings the next ones out first.
    fn toggle_tray(&mut self) {
        self.tray_past = if self.tray_open { self.tray_next } else { 0 };
        self.tray_open = !self.tray_open || self.tray_past > 0;
        self.draw();
    }

    pub fn set_open(&mut self, item: Option<Item>) {
        if std::mem::replace(&mut self.open, item) != item {
            self.draw();
        }
    }

    /// Highlights `item` as the one under the pointer. Returns whether that changed. An item
    /// that's pressed stays highlighted until the release.
    pub fn set_hovered(&mut self, item: Option<Item>) -> bool {
        if item == self.hovered || self.press.is_some() {
            return false;
        }
        self.hovered = item;
        self.draw();
        true
    }

    pub fn hovered(&self) -> Option<Item> {
        self.hovered
    }

    /// The tooltip of tray icon `index`, if it has one.
    pub fn tray_tip(&self, index: usize) -> Option<&str> {
        self.tips
            .get(index)
            .map(String::as_str)
            .filter(|tip| !tip.trim().is_empty())
    }

    pub fn hit(&self, x: i32) -> Option<Item> {
        let x = x as f32;
        // The last one drawn is on top, should the right run into the app's name.
        self.items
            .iter()
            .rfind(|(_, left, right)| x >= *left && x < *right)
            .map(|(item, _, _)| *item)
    }

    /// The left button went down at `x`, `y` in the bar. Returns whether that was on an item
    /// that can be dragged: `release` then says what the press came to.
    pub fn press(&mut self, x: i32, y: i32) -> bool {
        let Some(item) = self.hit(x) else {
            return false;
        };
        let Some(piece) = item.piece() else {
            return false;
        };
        self.press = Some(Press {
            item,
            key: self.key(piece).to_owned(),
            at: (x, y),
            before: None,
        });
        // Its click counts only once it's let go, so it says at once that it's held.
        self.draw();
        true
    }

    /// The pointer is at `x`, `y` with the button still down. Far enough from the press, its
    /// item is dragged: it changes places with each neighbour whose middle the pointer passes.
    /// Returns whether there is a press.
    pub fn drag_to(&mut self, x: i32, y: i32) -> bool {
        let Some(mut press) = self.press.take() else {
            return false;
        };
        let mut changed = false;
        if press.before.is_none() {
            let gone = (x - press.at.0).abs().max((y - press.at.1).abs());
            if gone as f32 <= DRAG_AFTER * self.scale {
                self.press = Some(press);
                return true;
            }
            press.before = Some(self.order.clone());
            changed = true;
        }
        if let Some((from, item)) = self.pressed(&press) {
            let others = self.pieces.iter().enumerate().filter(|(i, _)| *i != from);
            let edges = others.map(|(_, &(_, left, right))| (left, right));
            let to = bar_order::place(edges, x as f32);
            if to != from {
                let shown: Vec<&str> = self.pieces.iter().map(|p| self.key(p.0)).collect();
                self.order = bar_order::moved(&self.order, &shown, from, to);
                changed = true;
            }
            changed |= self.hovered.replace(item) != Some(item);
        }
        self.press = Some(press);
        if changed {
            self.draw();
        }
        true
    }

    /// The button came up. Says what the press came to, None if there was none.
    pub fn release(&mut self) -> Option<Release> {
        let press = self.press.take()?;
        self.draw();
        let Some(before) = &press.before else {
            let item = self.pressed(&press).map(|(_, item)| item);
            let shows = |item: &Item| self.items.iter().any(|(i, ..)| i == item);
            return Some(item.filter(shows).map_or(Release::Nothing, Release::Click));
        };
        let moved = *before != self.order;
        Some(if moved {
            Release::Moved
        } else {
            Release::Nothing
        })
    }

    /// Forgets the press. A drag cut short puts the items back as they were. Returns whether
    /// there was a press.
    pub fn cancel_press(&mut self) -> bool {
        let Some(press) = self.press.take() else {
            return false;
        };
        if let Some(before) = press.before {
            self.order = before;
        }
        self.draw();
        true
    }

    /// The place among the pieces of what's pressed and its item, as they are now.
    fn pressed(&self, press: &Press) -> Option<(usize, Item)> {
        let at = (self.pieces.iter()).position(|&(piece, ..)| self.key(piece) == press.key)?;
        let item = match self.pieces[at].0 {
            Piece::Tray(index) => Item::Tray(index),
            Piece::Own(_) => press.item,
        };
        Some((at, item))
    }

    /// The key of `piece` in the user's order.
    fn key(&self, piece: Piece) -> &str {
        match piece {
            Piece::Own(key) => key,
            Piece::Tray(index) => self.tray_keys.get(index).map_or("", String::as_str),
        }
    }

    /// Where the Buddy can walk in the bar: from the app's menus at the left to the first thing
    /// to their right, with its feet near the bar's bottom edge. None unless the bar is fully
    /// shown with nothing open and the stretch is wide enough.
    pub fn walkway(&self) -> Option<crate::buddy::Stand> {
        if self.off
            || self.hidden
            || self.shown < 1.0
            || !self.window_visible
            || self.open.is_some()
            || self.items.is_empty()
        {
            return None;
        }
        let width = (self.monitor.right - self.monitor.left) as f32;
        let (from, to) = free_stretch(&self.items, width - 8.0 * self.scale);
        // It turns back at the island.
        let to = self.island.span.map_or(to, |(left, _)| to.min(left));
        // Items at the right have room of their own around what they draw, so a hair more
        // is enough to keep the Buddy off them.
        let margin = 2.0 * self.scale;
        if to - from < 120.0 * self.scale {
            return None;
        }
        let height = self.height();
        Some(crate::buddy::Stand {
            left: self.monitor.left + (from + margin).round() as i32,
            right: self.monitor.left + (to - margin).round() as i32,
            top: self.monitor.top + height - (2.0 * self.scale).round() as i32,
            room: height - (4.0 * self.scale).round() as i32,
        })
    }

    /// The bottom-left corner of `item` on screen, where its menu opens.
    pub fn menu_point(&self, item: Item) -> POINT {
        self.below(self.span(self.stand_in(item)).0)
    }

    /// The bottom-right corner of `item` on screen.
    pub fn menu_point_right(&self, item: Item) -> POINT {
        self.below(self.span(self.stand_in(item)).1)
    }

    /// The item that `item`'s menu opens under: itself while it's showing. What the bar leaves
    /// out opens under Control Center, which has it instead, and an app's icon under the arrow
    /// it's behind; without those, it's the clock.
    pub fn stand_in(&self, item: Item) -> Item {
        let instead = match item {
            Item::Tray(_) => Item::TrayArrow,
            _ => Item::ControlCenter,
        };
        [item, instead, Item::ControlCenter, Item::Clock]
            .into_iter()
            .find(|&item| self.span(item) != (0.0, 0.0))
            .unwrap_or(item)
    }

    /// `item`'s left and right edge in the bar, as last drawn; (0, 0) if it isn't showing. For
    /// what the island shows they're the island's.
    fn span(&self, item: Item) -> (f32, f32) {
        if let Some(span) = self.island.span.filter(|_| self.on_island(item)) {
            return span;
        }
        self.items
            .iter()
            .find(|(i, _, _)| *i == item)
            .map_or((0.0, 0.0), |&(_, left, right)| (left, right))
    }

    /// The screen point at bar position `x`, along the bar's bottom edge.
    fn below(&self, x: f32) -> POINT {
        POINT {
            x: self.monitor.left + x.round() as i32,
            y: self.monitor.top + self.height(),
        }
    }

    /// The bar as it's painted, for pictures of it with what stands over it.
    #[cfg(test)]
    pub fn picture(&mut self) -> Pixmap {
        let width = (self.monitor.right - self.monitor.left) as u32;
        let mut picture = Pixmap::new(width, self.height() as u32).unwrap();
        self.paint(&mut picture);
        picture
    }

    pub fn draw(&mut self) {
        let width = (self.monitor.right - self.monitor.left).max(0) as u32;
        let height = self.height() as u32;
        if width == 0 || height == 0 || self.hidden || self.off || self.shown == 0.0 {
            return;
        }
        let resized = self
            .canvas
            .as_ref()
            .is_none_or(|(pixmap, _)| pixmap.width() != width || pixmap.height() != height);
        if resized {
            let (Some(pixmap), Some(surface)) =
                (Pixmap::new(width, height), Surface::new(width, height))
            else {
                return;
            };
            self.canvas = Some((pixmap, surface));
        }
        let Some((mut pixmap, surface)) = self.canvas.take() else {
            return;
        };
        // Sliding in or out: what's over the bar is looked at right away.
        if self.glass.shows() && crate::lens::on() && self.shown < 1.0 {
            let place = self.place_on_screen();
            self.lens.look(place, false);
        }
        // Clear, there's no glass under the bar: the wallpaper itself shows.
        let _drawing = crate::trace::Span::new("  drawing the bar");
        let clear = self.clear();
        let writing = crate::trace::Span::new("  writing the bar");
        if clear {
            self.white_text = white_text(self.white_text, self.lens.light());
            let white = self.white_text.unwrap_or_else(crate::theme::dark);
            crate::theme::in_look(white, || self.paint(&mut pixmap));
        } else {
            self.paint(&mut pixmap);
        }
        drop(writing);
        let glass = self.glass.shows() && !self.lens.solid() && !clear;
        // Sliding in from above: fast at first, gentle at the end.
        let eased = 1.0 - (1.0 - self.shown).powi(3);
        let position = POINT {
            x: self.monitor.left,
            y: self.monitor.top - ((1.0 - eased) * height as f32).round() as i32,
        };
        if glass && crate::lens::on() {
            // Past the screen on three sides, so only the lower edge bends.
            let past = crate::lens::MARGIN as f32;
            let bar = crate::glass::Bar {
                left: -past,
                top: -past,
                width: width as f32 + 2.0 * past,
                height: height as f32 + past,
                radius: 0.0,
            };
            let _bending = crate::trace::Span::new("  bending the bar's glass");
            self.lens.paint(&mut pixmap, position, &bar);
        }
        let area = RECT {
            left: position.x,
            top: position.y,
            right: position.x + width as i32,
            bottom: position.y + height as i32,
        };
        let under = crate::glass::Bar {
            left: 0.0,
            top: 0.0,
            width: width as f32,
            height: height as f32,
            radius: 0.0,
        };
        // Coming back from solid: the glass is there before the bar turns see-through.
        if glass && !self.glass.placed() {
            self.glass.sync(self.hwnd, Some(area), under);
        }
        let showing = crate::trace::Span::new("  showing the bar");
        surface.present(self.hwnd, &pixmap, position);
        drop(showing);
        let placing = crate::trace::Span::new("  placing the bar's glass");
        self.glass.sync(self.hwnd, glass.then_some(area), under);
        drop(placing);
        self.canvas = Some((pixmap, surface));
        if self.first {
            self.tell_places(area);
        }
    }

    /// Which of the `count` icons show now, with `room` for so many. The tucked ones come first
    /// while the arrow is open: they were asked for, and the others are back in a moment.
    /// Of those that stay, only the first `kept` do: the others go behind the arrow too.
    fn tray_that_fits(&self, count: usize, kept: usize, room: usize) -> Vec<usize> {
        let past = if self.tray_open {
            self.tray_past
        } else {
            count
        };
        let mut kept: Vec<usize> = (0..count).filter(|&i| self.stays(i)).take(kept).collect();
        let tucked = (0..count).filter(|i| !kept.contains(i)).skip(past);
        let mut wanted: Vec<usize> = tucked.take(room).collect();
        kept.truncate(room - wanted.len());
        wanted.append(&mut kept);
        wanted.sort_unstable();
        wanted
    }

    /// How many of the `count` icons stay in the bar, with the room there is from `right` to its
    /// `middle`, and whether there's an arrow left of `right`, for the tucked ones and those
    /// without room.
    fn tray_split(&self, count: usize, middle: f32, right: f32) -> (usize, bool) {
        let kept = (0..count).filter(|&i| self.stays(i)).count();
        let fit = |right: f32| ((right - middle) / self.tray_slot()).max(0.0) as usize;
        if kept == count && fit(right) >= kept {
            return (kept, false);
        }
        (kept.min(fit(self.whole(right - self.arrow_slot()))), true)
    }

    /// How many of the `count` icons the open arrow has to bring out, with `kept` in the bar.
    fn tray_out(&self, count: usize, kept: usize) -> usize {
        let out = (count - kept).saturating_sub(self.tray_past);
        if self.tray_open { out } else { 0 }
    }

    /// How many icons have room left of `right`: those up to the bar's `middle`. The tucked ones
    /// that come `out` may go on to the end of the app's `name`, and one always does come, as
    /// they can't be reached any other way.
    fn tray_room(&self, out: usize, name: f32, middle: f32, right: f32) -> usize {
        let fits = |left: f32| ((right - left) / self.tray_slot()).max(0.0) as usize;
        fits(middle).max(out.min(fits(name).max(1)))
    }

    /// The room a tray icon takes, in pixels.
    fn tray_slot(&self) -> f32 {
        self.tray_icon_size() as f32 + SPACING * self.scale
    }

    /// The room the arrow takes, in pixels.
    fn arrow_slot(&self) -> f32 {
        (crate::glyphs::CHEVRON + SPACING) * self.scale
    }

    /// Whether the app's icon `index` stays in the bar rather than behind the arrow.
    fn stays(&self, index: usize) -> bool {
        let key = self.tray_keys.get(index).map_or("", String::as_str);
        bar_order::stays(&self.chosen, key, self.parts.tray_arrow)
    }

    /// Says where the bar and the apps' icons are, for the apps that ask Windows. A bar that
    /// hides leaves the taskbar's place to Explorer.
    fn tell_places(&self, bar: RECT) {
        let arrow = self.span(Item::TrayArrow);
        let place = |index| {
            let own = self.span(Item::Tray(index));
            let (left, right) = if own == (0.0, 0.0) { arrow } else { own };
            RECT {
                left: bar.left + left.round() as i32,
                right: bar.left + right.round() as i32,
                ..bar
            }
        };
        let icons = (0..self.tray.len()).map(place).collect();
        crate::tray::set_places((!self.auto_hide).then_some(bar), icons);
    }

    /// Whether the bar is see-through: over the wallpaper, with glass on and the background
    /// off.
    fn clear(&self) -> bool {
        !self.parts.background && self.glass.shows() && !self.lens.solid()
    }

    fn paint(&mut self, canvas: &mut Pixmap) {
        for words in self.words.get_mut() {
            words.used = false;
        }
        let (width, height) = (canvas.width() as f32, canvas.height() as f32);
        canvas.fill(Color::TRANSPARENT);
        let mut paint = Paint::default();
        if self.clear() {
            shade(canvas);
        } else {
            // Over glass the bar is only kept clickable; the glass under it is its background.
            if self.glass.shows() && !self.lens.solid() {
                paint.set_color(Color::from_rgba8(0, 0, 0, 1));
            } else {
                paint.set_color(crate::theme::sheet());
            }
            if let Some(bar) = Rect::from_xywh(0.0, 0.0, width, height) {
                canvas.fill_rect(bar, &paint, Transform::identity(), None);
            }
        }

        self.items.clear();
        self.pieces.clear();
        let s = self.scale;
        let pad = 8.0 * s;
        let edge = 8.0 * s;

        // Left: the system mark, then the app name.
        let mark = 17.0 * s;
        let mut x = edge;
        self.add_item(canvas, Item::System, x, x + mark + 2.0 * pad);
        // The mark has a little of the room beside it, over the same middle.
        let middle = x + pad + mark / 2.0;
        match &self.mark {
            Some(own) => own.draw(canvas, middle, height / 2.0, PICTURE * s),
            None => {
                let ink = crate::theme::ink(255);
                crate::signs::draw(canvas, Sign::Anchor, middle, height / 2.0, mark, ink);
            }
        }
        x += mark + 2.0 * pad;
        // The name is drawn last, in the room that's left.
        let app = self.text(&self.app_name.clone(), true);
        let name = x + app.as_ref().map_or(0.0, |(_, used)| used + 2.0 * pad);

        // Right: the clock, then the status icons to its left.
        let mut right = width - edge;
        let mid = height / 2.0;
        let spacing = SPACING * s;
        if let Some((text, used)) = self.text(&self.clock.clone(), true) {
            let x = self.slot(canvas, Item::Clock, &mut right, used);
            draw_text(canvas, &text, x, height);
        }
        // An orange dot while an app uses the microphone, a green one for the camera.
        let (mic, camera) = (
            !self.privacy.microphone.is_empty(),
            !self.privacy.camera.is_empty(),
        );
        if mic || camera {
            let r = 3.5 * s;
            let dots: Vec<(u8, u8, u8)> = [(camera, (48, 209, 88)), (mic, (255, 159, 10))]
                .into_iter()
                .filter(|(on, _)| *on)
                .map(|(_, colour)| colour)
                .collect();
            let wide = dots.len() as f32 * (2.0 * r) + (dots.len() as f32 - 1.0) * 4.0 * s;
            let mut x = self.slot(canvas, Item::Privacy, &mut right, wide) + r;
            for (red, green, blue) in dots {
                if let Some(dot) = PathBuilder::from_circle(x, mid, r) {
                    let mut paint = ink(255);
                    paint.set_color(Color::from_rgba8(red, green, blue, 255));
                    canvas.fill_shape(&dot, &paint);
                }
                x += 2.0 * r + 4.0 * s;
            }
        }
        // Control Center, left of the clock and its dots as on macOS.
        if self.parts.control_center {
            let wide = 18.0 * s;
            let x = self.slot(canvas, Item::ControlCenter, &mut right, wide);
            let ink = crate::theme::ink(255);
            crate::signs::draw(canvas, Sign::Sliders, x + wide / 2.0, mid, wide, ink);
        }
        // From here on the items can be dragged. They are drawn in the bar's own order, and
        // put in the user's at the end.
        let fixed = self.items.len();
        right = self.whole(right);
        if self.parts.spotlight {
            let wide = 17.0 * s;
            let x = self.slot(canvas, Item::Spotlight, &mut right, wide);
            let ink = crate::theme::ink(255);
            crate::signs::draw(canvas, Sign::Search, x + wide / 2.0, mid, wide, ink);
        }
        if let Some(status) = self.status.filter(|_| self.parts.status) {
            if let Some(volume) = status.volume.filter(|_| self.parts.volume) {
                // Headphones take the speaker's place while sound plays on them, unless the bar
                // has a pair already, with its charge.
                let charge = |(kind, _): &(Kind, u8)| *kind == Kind::Headphones;
                let headphones = status.headphones && !self.charges.iter().any(charge);
                let wide = s * if headphones {
                    crate::glyphs::HEADPHONES
                } else {
                    crate::glyphs::SPEAKER
                };
                let x = self.slot(canvas, Item::Sound, &mut right, wide);
                if headphones {
                    let ink = crate::theme::ink(235);
                    let cx = x + wide / 2.0;
                    crate::glyphs::headphones(canvas, cx, mid, s, ink, silent(volume));
                } else {
                    draw_volume(canvas, x, mid, s, volume);
                }
            }
            // Wi-Fi has its own icon, and the cable's shows beside it while one's plugged in.
            let wifi = self.wifi_icon(&status);
            let mut networks = Vec::new();
            if self.parts.network && (!wifi || status.wired) {
                let shown = if wifi { Network::Wired } else { status.network };
                networks.push((Item::Network, shown));
            }
            if self.parts.network && wifi {
                let shown = match status.wifi {
                    Some(Some(quality)) => Network::WiFi(quality),
                    _ => Network::Offline,
                };
                networks.push((Item::Wifi, shown));
            }
            for (item, shown) in networks {
                let wide = s * match shown {
                    Network::Wired => crate::glyphs::WIRED,
                    _ => crate::glyphs::WIFI,
                };
                let x = self.slot(canvas, item, &mut right, wide);
                draw_network(canvas, x + wide / 2.0, mid, s, shown);
            }
            if let Some(battery) = status.battery.filter(|_| self.parts.battery) {
                self.paint_battery(canvas, &mut right, battery);
            }
        }

        // The charges stand beside the Bluetooth item, or where it would be.
        let bluetooth = self.extras.iter().any(|e| e.extra == Extra::Bluetooth);
        if !bluetooth {
            self.paint_charges(canvas, &mut right);
        }
        for look in self.extras.clone() {
            if self.on_island(Item::Extra(look.extra)) {
                continue;
            }
            self.paint_extra(canvas, &mut right, &look);
            if look.extra == Extra::Bluetooth {
                self.paint_charges(canvas, &mut right);
            }
        }

        // The keyboard language, as macOS's input menu: a letter cut out of a box.
        if self.parts.language
            && !self.language.is_empty()
            && let Some((letter, used)) = self.text(input_letter(&self.language.clone()), true)
        {
            let wide = crate::glyphs::input_box_width(used, s);
            let x = self.slot(canvas, Item::Language, &mut right, wide);
            let ink = crate::theme::ink(235);
            crate::glyphs::input_box(canvas, x, s, ink, &letter, used);
        }
        if let Some(usage) = self.usage.filter(|_| self.parts.stats) {
            self.paint_stats(canvas, &mut right, usage);
        }

        // What's playing, in a capsule: its picture, the title, cut short if it's long, and a
        // play or pause mark. An app that gives no picture has the mark before the title.
        let playing = self.parts.now_playing && !self.on_island(Item::NowPlaying);
        if let Some(now) = self.now_playing.clone().filter(|_| playing) {
            let title = shorten(&now.title, 32);
            if let Some((text, used)) = self.text(&title, false) {
                let (mark, side) = (9.0 * s, 18.0 * s);
                // With the visualizer the room after the title is the bars' even when paused,
                // so the capsule keeps its width as the music stops and starts.
                let room = if self.parts.visualizer {
                    EQ_WIDTH * s
                } else {
                    mark
                };
                let wide = match now.art {
                    Some(_) => 2.0 * s + side + 7.0 * s + used + 9.0 * s + room + 10.0 * s,
                    None => 10.0 * s + room + 6.0 * s + used + 11.0 * s,
                };
                if right - wide - spacing > width / 2.0 {
                    let left = self.capsule(canvas, Item::NowPlaying, &mut right, wide);
                    match &now.art {
                        Some(art) => {
                            let (x, y) = (left + 2.0 * s, mid - side / 2.0);
                            crate::render::rounded_picture(canvas, art, x, y, side, side / 2.0);
                            let x = x + side + 7.0 * s;
                            draw_text(canvas, &text, x, height);
                            let at = x + used + 9.0 * s;
                            self.paint_mark(canvas, at, mid, room, mark, now.playing);
                        }
                        None => {
                            let x = left + 10.0 * s;
                            self.paint_mark(canvas, x, mid, room, mark, now.playing);
                            draw_text(canvas, &text, x + room + 6.0 * s, height);
                        }
                    }
                }
            }
        }

        // The apps' tray icons, right to left so the first added sits nearest the status.
        let size = self.tray_icon_size() as f32;
        let tray = std::mem::take(&mut self.tray);
        let shown = if self.parts.tray { tray.len() } else { 0 };
        let (kept, arrow) = self.tray_split(shown, width / 2.0, right);
        let out = self.tray_out(shown, kept);
        // The arrow stands right of the icons, so it stays put as they come and go.
        let wide = crate::glyphs::CHEVRON * s;
        let arrow =
            arrow.then(|| self.slot(canvas, Item::TrayArrow, &mut right, wide) + wide / 2.0);
        let room = self.tray_room(out, name, width / 2.0, right);
        // Those that come out are first, so any without room are the arrow's to bring next.
        let more = out > room;
        self.tray_next = if more { self.tray_past + room } else { 0 };
        if let Some(x) = arrow {
            let ink = crate::theme::ink(235);
            crate::glyphs::chevron(canvas, x, mid, s, ink, !self.tray_open || more);
        }
        for i in self.tray_that_fits(shown, kept, room) {
            let picture = &tray[i];
            let x = self.slot(canvas, Item::Tray(i), &mut right, size);
            let plain = match self.tray_keys.get(i) {
                Some(key) if key.starts_with(PHONE_LINK) => {
                    crate::glyphs::phone_link(size, crate::theme::ink(235))
                }
                _ => Some(one_colour(picture)),
            };
            if let Some(plain) = plain {
                crate::render::blit(canvas, &plain, x, (height - size) / 2.0, 1.0);
            }
        }
        self.tray = tray;
        self.rearrange(canvas, fixed);
        if let Some((text, used)) =
            app.and_then(|whole| self.name_within(whole, right - x - 2.0 * pad))
        {
            self.add_item(canvas, Item::App, x, x + used + 2.0 * pad);
            draw_text(canvas, &text, x + pad, height);
            // Left to right, as they stand.
            self.items[1..].rotate_right(1);
        }
        self.words.get_mut().retain(|words| words.used);
    }

    /// The app's name, `whole` as drawn, or as much of it as goes in `room` on a bar so full
    /// that its other items need the rest.
    fn name_within(&self, whole: (Rc<Pixmap>, f32), room: f32) -> Option<(Rc<Pixmap>, f32)> {
        if whole.1 <= room {
            return Some(whole);
        }
        let most = (self.app_name.chars().count() as f32 * room / whole.1) as usize;
        (2..=most).rev().find_map(|most| {
            let cut = self.text(&shorten(&self.app_name, most), true)?;
            (cut.1 <= room).then_some(cut)
        })
    }

    /// Puts the pieces, all drawn by now, in the user's order: each one's strip of the bar
    /// moves to its new place, and so do its items, those from `fixed` on. What fits in the
    /// bar is decided before that, so an item never goes missing for where it was dragged.
    fn rearrange(&mut self, canvas: &mut Pixmap, fixed: usize) {
        let (Some(&(_, _, end)), Some(&(_, start, _))) = (self.pieces.first(), self.pieces.last())
        else {
            return;
        };
        if self.order.is_empty() || start < 0.0 {
            return;
        }
        let keys: Vec<&str> = self.pieces.iter().map(|p| self.key(p.0)).collect();
        let places = bar_order::arrange(&keys, &self.order);
        if places.is_sorted() {
            return;
        }
        let drawn = std::mem::take(&mut self.pieces);
        // Where each strip was, counted from the start of the leftmost, and where it goes.
        let mut strips = Vec::with_capacity(drawn.len());
        let mut right = end;
        for (piece, from, to) in places.into_iter().map(|place| drawn[place]) {
            let left = right - (to - from);
            self.pieces.push((piece, left, right));
            strips.push((
                (from - start) as usize..(to - start) as usize,
                left as usize,
            ));
            for (item, item_left, item_right) in &mut self.items[fixed..] {
                if item.piece() == Some(piece) {
                    *item_left += left - from;
                    *item_right += left - from;
                }
            }
            right = left;
        }
        let width = canvas.width() as usize;
        let mut row = Vec::new();
        for pixels in canvas.pixels_mut().chunks_exact_mut(width) {
            row.clear();
            row.extend_from_slice(&pixels[start as usize..end as usize]);
            for (strip, left) in &strips {
                pixels[*left..*left + strip.len()].copy_from_slice(&row[strip.clone()]);
            }
        }
    }

    /// `x` as the edge of an item's room: on a whole pixel once the items have an order of the
    /// user's, so that their strips can be moved.
    fn whole(&self, x: f32) -> f32 {
        if self.order.is_empty() { x } else { x.floor() }
    }

    /// Records the room an item took as its piece's, or as more of it.
    fn add_piece(&mut self, item: Item, left: f32, right: f32) {
        let Some(piece) = item.piece() else {
            return;
        };
        match self.pieces.last_mut() {
            Some((last, edge, _)) if *last == piece => *edge = left,
            _ => self.pieces.push((piece, left, right)),
        }
    }

    /// Whether `item` is held down, or part of the piece being dragged.
    fn lit(&self, item: Item) -> bool {
        self.press.as_ref().is_some_and(|press| {
            if press.before.is_none() {
                return item.piece().is_some_and(|p| self.key(p) == press.key);
            }
            self.hovered.is_some_and(|hovered| {
                hovered == item || item.piece().is_some_and(|p| hovered.piece() == Some(p))
            })
        })
    }

    /// The charge: the battery, after the percentage if that's asked for.
    fn paint_battery(&mut self, canvas: &mut Pixmap, right: &mut f32, battery: Battery) {
        let s = self.scale;
        let height = canvas.height() as f32;
        let words = format!("{}%", battery.percent);
        let words = match self.parts.battery_percent {
            true => self.text(&words, true),
            false => None,
        };
        let before = words.as_ref().map_or(0.0, |(_, used)| used + 6.0 * s);
        let x = self.slot(canvas, Item::Battery, right, before + 24.0 * s);
        if let Some((words, _)) = words {
            draw_text(canvas, &words, x, height);
        }
        draw_battery(canvas, x + before, height / 2.0, s, battery);
    }

    /// The processor, memory and network, each as two small lines: its name over its share,
    /// and the speed up over the speed down. The columns keep the width of their widest
    /// reading, so nothing beside them moves as the numbers change.
    fn paint_stats(&mut self, canvas: &mut Pixmap, right: &mut f32, usage: Usage) {
        let s = self.scale;
        let mid = canvas.height() as f32 / 2.0;
        let [cpu, memory, up, down] = readout(&usage);
        let widest = |text: &str| self.text_at(text, STATS_SIZE, true).map_or(0.0, |t| t.1);
        let share = widest("100%");
        let speed = widest("↓ 888 MB/s");
        let gap = 9.0 * s;
        let wide = 2.0 * share + speed + 2.0 * gap;
        // The same limit as for what's playing: the right never runs into the left's half.
        if *right - wide - SPACING * s < canvas.width() as f32 / 2.0 {
            return;
        }
        let x = self.slot(canvas, Item::Stats, right, wide);
        let columns = [
            (x, share, "CPU", cpu),
            (x + share + gap, share, "MEM", memory),
        ];
        for (x, column, name, value) in columns {
            for (text, size, bold, line) in [
                (name, 8.0, false, -5.0),
                (value.as_str(), STATS_SIZE, true, 5.0),
            ] {
                if let Some((picture, used)) = self.text_at(text, size, bold) {
                    let x = x + (column - used) / 2.0;
                    draw_text(canvas, &picture, x, 2.0 * (mid + line * s));
                }
            }
        }
        for (text, line) in [(up, -5.5), (down, 5.5)] {
            if let Some((picture, used)) = self.text_at(&text, STATS_SIZE, false) {
                let x = x + wide - used;
                draw_text(canvas, &picture, x, 2.0 * (mid + line * s));
            }
        }
    }

    /// Records `item`'s place and highlights it if its menu is open.
    fn add_item(&mut self, canvas: &mut Pixmap, item: Item, left: f32, right: f32) {
        self.items.push((item, left, right));
        // Under the pointer, and more so while its menu is open or it's dragged.
        let colour = if self.open == Some(item) || self.lit(item) {
            crate::theme::pressed()
        } else if self.hovered == Some(item) {
            crate::theme::hover()
        } else {
            return;
        };
        // Keep adjacent highlights separate without reducing their hit targets.
        let inset = (2.0 * self.scale).round();
        let side = self.scale.round().max(1.0);
        let height = canvas.height() as f32 - 2.0 * inset;
        let r = crate::design::ITEM_RADIUS * self.scale;
        let width = right - left - 2.0 * side;
        if width > 0.0 {
            crate::render::fill_rounded(canvas, left + side, inset, width, height, r, colour);
            if self.open == Some(item)
                && let Some(rim) = crate::render::rounded_rect(
                    left + side + 0.5,
                    inset + 0.5,
                    width - 1.0,
                    height - 1.0,
                    r,
                )
            {
                crate::render::edge(canvas, &rim, 50);
            }
        }
    }

    /// Takes room left of `right` for an item at the bar's right that draws `width` pixels
    /// wide, with half the spacing on either side, and moves `right` past it. Returns where to
    /// draw it from.
    fn slot(&mut self, canvas: &mut Pixmap, item: Item, right: &mut f32, width: f32) -> f32 {
        let half = SPACING * self.scale / 2.0;
        let left = self.whole(*right - width - 2.0 * half);
        self.add_item(canvas, item, left, *right);
        self.add_piece(item, left, *right);
        *right = left;
        left + half
    }

    /// As `slot`, for an item with a capsule of its own always behind it, which lights up
    /// in the highlight's place. Returns the capsule's left edge.
    fn capsule(&mut self, canvas: &mut Pixmap, item: Item, right: &mut f32, width: f32) -> f32 {
        let s = self.scale;
        let half = SPACING * s / 2.0;
        let edge = *right - half;
        let left = edge - width;
        self.items.push((item, left, edge));
        let next = self.whole(left - half);
        self.add_piece(item, next, *right);
        *right = next;
        let (dark, light) = if self.open == Some(item) {
            (70, 52)
        } else if self.lit(item) {
            (52, 38)
        } else {
            (34, 24)
        };
        let (top, tall) = (3.0 * s, canvas.height() as f32 - 6.0 * s);
        if let Some(shape) = rounded_rect(left, top, width, tall, tall / 2.0) {
            canvas.fill_shape(&shape, &ink(crate::theme::pick(dark, light)));
        }
        left
    }

    fn paint_extra(&mut self, canvas: &mut Pixmap, right: &mut f32, look: &ExtraLook) {
        let s = self.scale;
        let mid = canvas.height() as f32 / 2.0;
        let sign = s * match look.extra {
            Extra::Focus => 13.4,
            Extra::Bluetooth => 8.0,
            Extra::Display => crate::glyphs::DISPLAY,
            Extra::Mirroring => 15.6,
            Extra::Timer => crate::glyphs::TIMER,
        };
        let text = look.text.as_deref().and_then(|t| self.text(t, false));
        let wide = sign + text.as_ref().map_or(0.0, |(_, used)| 5.0 * s + used);
        let x = self.slot(canvas, Item::Extra(look.extra), right, wide);
        let ink = crate::theme::ink(if look.on { 235 } else { 90 });
        let cx = x + sign / 2.0;
        match look.extra {
            Extra::Focus => crate::control::draw_moon(canvas, cx, mid, 1.03 * s, ink),
            Extra::Bluetooth => crate::control::draw_bluetooth(canvas, cx, mid, 0.83 * s, ink),
            Extra::Display => crate::glyphs::display(canvas, cx, mid, s, ink),
            Extra::Mirroring => crate::control::draw_mirroring(canvas, cx, mid, 0.92 * s, ink),
            Extra::Timer => crate::glyphs::timer(canvas, cx, mid, s, ink),
        }
        if let Some((picture, _)) = text {
            draw_text(canvas, &picture, x + sign + 5.0 * s, canvas.height() as f32);
        }
    }

    /// The sign of each kind of Bluetooth device, with its charge beside it.
    fn paint_charges(&mut self, canvas: &mut Pixmap, right: &mut f32) {
        let s = self.scale;
        let mid = canvas.height() as f32 / 2.0;
        for (kind, percent) in self.charges.clone() {
            let Some((number, used)) = self.text(&format!("{percent}%"), false) else {
                continue;
            };
            let sign = s * crate::glyphs::device_width(kind);
            let x = self.slot(canvas, Item::Charge(kind), right, sign + 5.0 * s + used);
            let (cx, ink) = (x + sign / 2.0, crate::theme::ink(235));
            crate::glyphs::device(canvas, kind, cx, mid, s, ink);
            draw_text(canvas, &number, x + sign + 5.0 * s, canvas.height() as f32);
        }
    }

    fn text(&self, text: &str, bold: bool) -> Option<(Rc<Pixmap>, f32)> {
        self.text_at(text, 13.0, bold)
    }

    /// `text` at `size`, as measured on a screen at 100%.
    fn text_at(&self, text: &str, size: f32, bold: bool) -> Option<(Rc<Pixmap>, f32)> {
        if text.is_empty() {
            return None;
        }
        let size = size * self.scale;
        let mut kept = self.words.borrow_mut();
        // Letters are drawn a little heavier for light text than for dark.
        let dark = crate::theme::dark();
        let same = |words: &&mut Words| {
            (words.text == text && words.size == size) && (words.bold == bold && words.dark == dark)
        };
        if let Some(words) = kept.iter_mut().find(same) {
            words.used = true;
            return Some((words.picture.clone(), words.width));
        }
        let style = text::Style { size, bold };
        let (pixmap, width) = text::render(text, &style, (400.0 * self.scale) as u32)?;
        // Only what's written on is kept, with a little room for a letter that leans over.
        let most = pixmap.width().min(width + 4);
        let written = tiny_skia::IntRect::from_xywh(0, 0, most, pixmap.height());
        let picture = written.and_then(|part| pixmap.as_ref().clone_rect(part));
        let words = Words {
            text: text.to_owned(),
            size,
            bold,
            dark,
            picture: Rc::new(picture.unwrap_or(pixmap)),
            width: width as f32,
            used: true,
        };
        let answer = (words.picture.clone(), words.width);
        kept.push(words);
        Some(answer)
    }
}

/// A text as it was drawn.
struct Words {
    text: String,
    size: f32,
    bold: bool,
    dark: bool,
    picture: Rc<Pixmap>,
    width: f32,
    /// It's in the drawing under way.
    used: bool,
}

/// The room between the left-hand items (the mark and the app's name) and whichever other
/// item comes first after them, or `end` with none there.
fn free_stretch(items: &[(Item, f32, f32)], end: f32) -> (f32, f32) {
    let (mut from, mut to) = (0.0_f32, end);
    for &(item, left, right) in items {
        if matches!(item, Item::System | Item::App) {
            from = from.max(right);
        } else {
            to = to.min(left);
        }
    }
    (from, to)
}

/// The text size of the processor, memory and network readout.
const STATS_SIZE: f32 = 10.0;

/// The readout's four texts: processor, memory, upload and download.
fn readout(usage: &Usage) -> [String; 4] {
    [
        format!("{}%", usage.cpu),
        format!("{}%", usage.memory()),
        format!("↑ {}", speed_text(usage.up)),
        format!("↓ {}", speed_text(usage.down)),
    ]
}

/// `text` cut to `most` characters, with an ellipsis if it was longer.
fn shorten(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let cut: String = text.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

/// How many steps high the visualizer's bars go, and how wide the four are together, in
/// points.
pub const EQ_STEPS: u8 = 12;
pub const EQ_WIDTH: f32 = 14.0;

/// The visualizer's four bars, standing on the line through `mid`, in `ink`.
pub fn draw_equalizer(canvas: &mut Pixmap, x: f32, mid: f32, s: f32, bars: &[u8; 4]) {
    let (width, gap) = (2.0 * s, 2.0 * s);
    for (i, &step) in bars.iter().enumerate() {
        let high = (2.4 + 9.6 * f32::from(step.min(EQ_STEPS)) / f32::from(EQ_STEPS)) * s;
        let left = x + i as f32 * (width + gap);
        crate::render::fill_rounded(
            canvas,
            left,
            mid - high / 2.0,
            width,
            high,
            width / 2.0,
            crate::theme::ink(225),
        );
    }
}

/// Two bars while something plays (click to pause), a triangle while it's paused.
pub fn draw_play_mark(canvas: &mut Pixmap, x: f32, mid: f32, size: f32, playing: bool) {
    let paint = ink(230);
    let top = mid - size / 2.0;
    let mut path = PathBuilder::new();
    if playing {
        let bar = size * 0.32;
        for left in [x + size * 0.08, x + size * 0.6] {
            if let Some(rect) = Rect::from_xywh(left, top, bar, size) {
                path.push_rect(rect);
            }
        }
    } else {
        path.move_to(x + size * 0.1, top);
        path.line_to(x + size, mid);
        path.line_to(x + size * 0.1, top + size);
        path.close();
    }
    if let Some(path) = path.finish() {
        canvas.fill_shape(&path, &paint);
    }
}

/// A soft shade down the clear bar, away from the text's colour, gone by its lower edge. It
/// never quite reaches nothing, as a clear pixel would let clicks through.
fn shade(canvas: &mut Pixmap) {
    let (width, height) = (canvas.width() as usize, canvas.height());
    let towards = if crate::theme::dark() { 0.0 } else { 1.0 };
    let rows = canvas.pixels_mut().chunks_exact_mut(width);
    for (row, pixels) in rows.enumerate() {
        let strength = 0.34 * (1.0 - (row as f32 + 0.5) / height as f32);
        let alpha = (strength * 255.0).round().max(1.0);
        let colour = (alpha * towards) as u8;
        if let Some(shade) =
            tiny_skia::PremultipliedColorU8::from_rgba(colour, colour, colour, alpha as u8)
        {
            pixels.fill(shade);
        }
    }
}

/// How the key of Phone Link's tray icon starts. Its picture, a phone before a screen in many
/// shades, is a blot in one colour, so it gets a drawing of its own.
const PHONE_LINK: &str = "tray:phoneexperiencehost.exe";

/// `picture`, an app's tray icon, as macOS shows one: a single shape in the text's colour, so
/// it's seen on any bar and goes with the icons beside it. What stands out in the icon by being
/// lighter or darker, as a white letter on a blue badge does, is cut out of the shape.
pub fn one_colour(picture: &Pixmap) -> Pixmap {
    let brightness = |pixel: &tiny_skia::PremultipliedColorU8| {
        let own = pixel.demultiply();
        0.2126 * f32::from(own.red())
            + 0.7152 * f32::from(own.green())
            + 0.0722 * f32::from(own.blue())
    };
    let mut seen: Vec<f32> = (picture.pixels().iter())
        .filter(|pixel| pixel.alpha() > 128)
        .map(brightness)
        .collect();
    seen.sort_by(f32::total_cmp);
    let at = |share: f32| {
        let last = seen.len().saturating_sub(1) as f32;
        seen.get((last * share) as usize).copied().unwrap_or(0.0)
    };
    let (dark, light) = (at(0.04), at(0.96));
    let range = light - dark;
    // Most of the icon is its shape, whether that's the darker part or the lighter.
    let mostly_light = at(0.5) > dark + range / 2.0;
    let (r, g, b) = crate::theme::ink_rgb();
    let mut shape = picture.clone();
    for (pixel, was) in shape.pixels_mut().iter_mut().zip(picture.pixels()) {
        let mut kept = 1.0;
        if range > 60.0 && was.alpha() > 0 {
            let up = ((brightness(was) - dark) / range).clamp(0.0, 1.0);
            let of_shape = if mostly_light { up } else { 1.0 - up };
            let sharp = ((of_shape - 0.25) / 0.45).clamp(0.0, 1.0);
            kept = sharp * sharp * (3.0 - 2.0 * sharp);
        }
        let alpha = (f32::from(was.alpha()) * kept * 0.92 + 0.5) as u8;
        *pixel = tiny_skia::ColorU8::from_rgba(r, g, b, alpha).premultiply();
    }
    shape
}

/// Whether the clear bar's text is white, after a look at a wallpaper `light` bright, 0 to
/// 255, or none. It was `before`, and one close to the line doesn't change it.
fn white_text(before: Option<bool>, light: Option<f32>) -> Option<bool> {
    let Some(light) = light else {
        return before;
    };
    let most = match before {
        Some(true) => 160.0,
        Some(false) => 140.0,
        None => 150.0,
    };
    Some(light < most)
}

/// Draws a line of text centred on the bar. The line keeps room below for the tails of
/// letters like g and y, so an odd pixel left over goes above rather than below: that puts
/// the letters themselves in line with the icons' middle.
fn draw_text(canvas: &mut Pixmap, text: &Pixmap, x: f32, bar_height: f32) {
    let y = ((bar_height - text.height() as f32) / 2.0).floor();
    crate::render::blit_text(canvas, text, x.round(), y, 1.0);
}

/// A paint in the colour of text at `alpha`: white in dark, a near-black in light.
fn ink(alpha: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(crate::theme::ink(alpha));
    paint
}

/// The height and width the mark, or a picture in its place, is fitted into, before scaling.
const PICTURE: f32 = 16.0;

/// The size a picture is loaded at, well above what any screen draws it at.
const MARK_SOURCE: u32 = 128;

/// The user's picture for the far left of the bar.
#[derive(Clone, PartialEq)]
pub struct Mark {
    /// Cut down to what it shows.
    picture: Pixmap,
    /// A black or white shape on nothing, which takes the colour of the bar's text, as
    /// macOS's template pictures do.
    template: bool,
}

impl Mark {
    /// The picture the user chose, if any.
    pub fn load() -> Option<Self> {
        let picture = crate::custom_icons::load(crate::custom_icons::MENU_BAR_MARK, MARK_SOURCE)?;
        Self::new(&picture)
    }

    /// None for a picture with nothing to see in it.
    fn new(picture: &Pixmap) -> Option<Self> {
        let (width, height) = (picture.width(), picture.height());
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        let (mut dark, mut light, mut coloured) = (false, false, false);
        for (i, pixel) in picture.pixels().iter().enumerate() {
            let (x, y) = (i as u32 % width, i as u32 / width);
            if pixel.alpha() <= 8 {
                continue;
            }
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
            // Faint edge pixels say too little about the colour.
            if pixel.alpha() >= 128 {
                let c = pixel.demultiply();
                let (low, high) = (
                    c.red().min(c.green()).min(c.blue()),
                    c.red().max(c.green()).max(c.blue()),
                );
                if high <= 64 {
                    dark = true;
                } else if low >= 192 && high - low <= 24 {
                    light = true;
                } else {
                    coloured = true;
                }
            }
        }
        let shown = IntRect::from_ltrb(left as i32, top as i32, right as i32, bottom as i32)?;
        let picture = picture.clone_rect(shown)?;
        // Room around it on every side, or holes within. Room on two sides only is what
        // squares a wide or tall picture, and doesn't make it a shape.
        let around = (left > 0 || right < width) && (top > 0 || bottom < height);
        let holes = around || picture.pixels().iter().any(|p| p.alpha() <= 8);
        Some(Self {
            picture,
            template: holes && !coloured && (dark != light),
        })
    }

    /// Draws it as large as fits a square of `size` pixels around (`cx`, `cy`).
    fn draw(&self, canvas: &mut Pixmap, cx: f32, cy: f32, size: f32) {
        let (w, h) = (self.picture.width() as f32, self.picture.height() as f32);
        let k = size / w.max(h);
        let (w, h) = ((w * k).round().max(1.0), (h * k).round().max(1.0));
        let Some(mut small) = crate::render::shrink(&self.picture, w as u32, h as u32) else {
            return;
        };
        if self.template {
            let (r, g, b) = crate::theme::ink_rgb();
            for pixel in small.pixels_mut() {
                let alpha = (pixel.alpha() as u32 * 235 / 255) as u8;
                *pixel = ColorU8::from_rgba(r, g, b, alpha).premultiply();
            }
        }
        canvas.draw_pixmap(
            (cx - w / 2.0).round() as i32,
            (cy - h / 2.0).round() as i32,
            small.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        ..Stroke::default()
    }
}

/// What stands for a keyboard language in its box: macOS's own letter for English and Greek,
/// and the language's code for the rest.
fn input_letter(code: &str) -> &str {
    match code {
        "EN" => "A",
        "EL" => "\u{3bb}",
        other => other,
    }
}

/// How many of the Wi-Fi mark's three bars a signal from 0 to 100 lights.
pub fn wifi_bars(quality: u32) -> usize {
    match quality {
        67.. => 3,
        34.. => 2,
        _ => 1,
    }
}

/// Wi-Fi lit by signal strength, or the mark for a cable; all dimmed when offline.
fn draw_network(canvas: &mut Pixmap, cx: f32, mid: f32, s: f32, network: Network) {
    let (lit, dim) = (crate::theme::ink(255), crate::theme::ink(70));
    let bars = match network {
        Network::Wired => return crate::glyphs::wired(canvas, cx, mid, s, lit),
        Network::WiFi(q) => wifi_bars(q),
        _ => 0,
    };
    crate::glyphs::wifi(canvas, cx, mid, s, bars, lit, dim);
}

/// No sound comes out: muted, or all the way down.
fn silent(volume: Volume) -> bool {
    volume.muted || volume.level <= 0.001
}

/// A speaker with more of its waves lit the louder it is, the rest dim as Wi-Fi's bars are,
/// so it stays as wide; struck through when silent.
pub fn draw_volume(canvas: &mut Pixmap, left: f32, mid: f32, s: f32, volume: Volume) {
    let waves = match volume.level {
        l if l > 0.66 => 3,
        l if l > 0.33 => 2,
        _ => 1,
    };
    let ink = crate::theme::ink(235);
    if silent(volume) {
        // The struck speaker is narrower: in the middle of the same room.
        crate::glyphs::speaker(canvas, left + 2.0 * s, mid, s, ink, 0, true);
        return;
    }
    crate::glyphs::speaker(canvas, left, mid, s, crate::theme::ink(70), 3, false);
    crate::glyphs::speaker(canvas, left, mid, s, ink, waves, false);
}

/// Green while charging, red when nearly empty, otherwise the colour of text.
fn charge_colour(battery: Battery) -> Color {
    if battery.charging {
        Color::from_rgba8(90, 210, 110, 255)
    } else if battery.percent <= 20 {
        Color::from_rgba8(255, 85, 75, 255)
    } else {
        crate::theme::ink(235)
    }
}

/// A battery outline filled to the charge, in `charge_colour`.
pub fn draw_battery(canvas: &mut Pixmap, x: f32, mid: f32, s: f32, battery: Battery) {
    let (width, height) = (21.0 * s, 10.0 * s);
    let top = mid - height / 2.0;
    if let Some(body) = rounded_rect(x, top, width, height, 3.0 * s) {
        canvas.stroke_shape(&body, &ink(235), &stroke(1.0 * s));
    }
    if let Some(nub) = rounded_rect(
        x + width + 1.0 * s,
        mid - 2.0 * s,
        1.8 * s,
        4.0 * s,
        0.8 * s,
    ) {
        canvas.fill_shape(&nub, &ink(235));
    }
    let inset = 1.6 * s;
    let level = (battery.percent as f32 / 100.0).clamp(0.05, 1.0);
    let mut paint = ink(235);
    paint.set_color(charge_colour(battery));
    if let Some(fill) = rounded_rect(
        x + inset,
        top + inset,
        (width - 2.0 * inset) * level,
        height - 2.0 * inset,
        1.5 * s,
    ) {
        canvas.fill_shape(&fill, &paint);
    }
}

/// Which parts of the bar show, and how the clock reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parts {
    /// The battery, network and volume icons; each also has its own part below.
    pub status: bool,
    pub volume: bool,
    /// The cable's and Wi-Fi's icons.
    pub network: bool,
    pub battery: bool,
    /// The battery's percentage, inside its icon.
    pub battery_percent: bool,
    /// An icon for Wi-Fi beside the cable's.
    pub wifi: bool,
    /// The apps' tray icons.
    pub tray: bool,
    /// An arrow the tray icons are tucked behind.
    pub tray_arrow: bool,
    /// The date by the clock.
    pub date: bool,
    pub clock: ClockFormat,
    pub now_playing: bool,
    /// Four bars beside the title that move to the music.
    pub visualizer: bool,
    /// The processor, memory and network.
    pub stats: bool,
    /// The Control Center item; with it, the network icon opens Control Center too.
    pub control_center: bool,
    /// The magnifying glass that opens Spotlight.
    pub spotlight: bool,
    /// The keyboard language.
    pub language: bool,
    /// A blurred background under the bar; without it the bar is see-through.
    pub background: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            status: true,
            volume: false,
            network: true,
            battery: true,
            battery_percent: true,
            wifi: true,
            tray: true,
            tray_arrow: false,
            date: true,
            clock: ClockFormat::default(),
            now_playing: true,
            visualizer: false,
            stats: false,
            control_center: true,
            spotlight: false,
            language: false,
            background: false,
        }
    }
}

/// How the clock reads, as macOS's Clock options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockFormat {
    /// The day of the week before the date.
    pub weekday: bool,
    pub seconds: bool,
    /// A 24-hour clock, whatever Windows' own format says.
    pub hour24: bool,
}

impl Default for ClockFormat {
    fn default() -> Self {
        Self {
            weekday: true,
            seconds: false,
            hour24: false,
        }
    }
}

/// The time to the minute, as the bar writes it, and the day in full: "Tuesday, December 29".
pub fn time_and_day(hour24: bool) -> (String, String) {
    let now = unsafe { GetLocalTime() };
    let format = if hour24 { w!("HH:mm") } else { PCWSTR::null() };
    let time = format_with(|buffer| unsafe {
        GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&now), format, buffer)
    });
    let format = match month_first() {
        true => w!("dddd, MMMM d"),
        false => w!("dddd, d MMMM"),
    };
    let day = format_with(|buffer| unsafe {
        let none = PCWSTR::null();
        GetDateFormatEx(none, Default::default(), Some(&now), format, buffer, none)
    });
    (time.trim().to_owned(), day.trim().to_owned())
}

/// Whether the region says the month before the day, as "December 2".
fn month_first() -> bool {
    let format =
        format_with(|buffer| unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SMONTHDAY, buffer) });
    month_leads(&format)
}

/// Whether the month comes before the day in `format`, as in "MMMM d".
fn month_leads(format: &str) -> bool {
    match (format.find('M'), format.find('d')) {
        (Some(month), Some(day)) => month < day,
        _ => false,
    }
}

/// The date and time in the user's own format, like "Wed 2 Dec  18:49", or "Wed Dec 2" where
/// the month comes first.
pub fn clock_text(with_date: bool, clock: ClockFormat) -> String {
    let now = unsafe { GetLocalTime() };
    let date_format = match (clock.weekday, with_date && month_first()) {
        (true, true) => w!("ddd MMM d"),
        (false, true) => w!("MMM d"),
        (true, false) => w!("ddd d MMM"),
        (false, false) => w!("d MMM"),
    };
    let date = format_with(|buffer| unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            Default::default(),
            Some(&now),
            date_format,
            buffer,
            PCWSTR::null(),
        )
    });
    // Windows' own time format, unless a 24-hour clock is asked for.
    let time_format = match (clock.hour24, clock.seconds) {
        (true, true) => w!("HH:mm:ss"),
        (true, false) => w!("HH:mm"),
        (false, _) => PCWSTR::null(),
    };
    let flags = if clock.seconds {
        Default::default()
    } else {
        TIME_NOSECONDS
    };
    let time = format_with(|buffer| unsafe {
        GetTimeFormatEx(PCWSTR::null(), flags, Some(&now), time_format, buffer)
    });
    if with_date {
        format!("{date}   {time}")
    } else {
        time
    }
}

fn format_with(format: impl FnOnce(Option<&mut [u16]>) -> i32) -> String {
    let mut buffer = [0u16; 64];
    let written = format(Some(&mut buffer));
    let len = (written.max(1) - 1) as usize;
    String::from_utf16_lossy(&buffer[..len.min(buffer.len())])
}

#[cfg(test)]
mod hiding_tests {
    use super::*;

    #[test]
    fn the_date_goes_by_the_region() {
        assert!(month_leads("MMMM d"));
        assert!(!month_leads("d MMMM"));
        assert!(!month_leads("dd. MMMM"));
        assert!(!month_leads(""));
    }

    /// A 20 by 20 picture with `rgba` filling the rows and columns in `inked`.
    fn picture(rgba: [u8; 4], inked: std::ops::Range<u32>) -> Pixmap {
        let mut picture = Pixmap::new(20, 20).unwrap();
        let [r, g, b, a] = rgba;
        for (i, pixel) in picture.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (i as u32 % 20, i as u32 / 20);
            if inked.contains(&x) && inked.contains(&y) {
                *pixel = ColorU8::from_rgba(r, g, b, a).premultiply();
            }
        }
        picture
    }

    #[test]
    fn a_bar_told_of_a_full_screen_app_before_it_appears_stays_away() {
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        bar.set_hidden(true);
        bar.appear();
        assert!(!bar.window_visible);
        bar.set_hidden(false);
        assert!(bar.window_visible);
    }

    #[test]
    fn a_picture_for_the_mark_loses_its_empty_margins() {
        let mark = Mark::new(&picture([200, 30, 30, 255], 5..15)).unwrap();
        assert_eq!((mark.picture.width(), mark.picture.height()), (10, 10));
        assert!(Mark::new(&picture([0, 0, 0, 0], 0..20)).is_none());
    }

    #[test]
    fn only_a_black_or_white_shape_takes_the_text_colour() {
        let template = |rgba, inked| Mark::new(&picture(rgba, inked)).unwrap().template;
        assert!(template([0, 0, 0, 255], 5..15));
        assert!(template([255, 255, 255, 255], 5..15));
        assert!(!template([200, 30, 30, 255], 5..15));
        // Filling its square, it's a picture of black, not a shape.
        assert!(!template([0, 0, 0, 255], 0..20));
        // Nor is a wide one that fills all but the margins squaring it.
        let mut wide = picture([0, 0, 0, 255], 0..20);
        for pixel in wide.pixels_mut().iter_mut().take(20 * 5) {
            *pixel = ColorU8::from_rgba(0, 0, 0, 0).premultiply();
        }
        assert!(!Mark::new(&wide).unwrap().template);
    }

    #[test]
    fn shrinking_a_picture_averages_what_each_pixel_covers() {
        let small = crate::render::shrink(&picture([255, 255, 255, 255], 0..10), 2, 2).unwrap();
        assert_eq!(small.pixels()[0].alpha(), 255);
        assert_eq!(small.pixels()[3].alpha(), 0);
        let one = crate::render::shrink(&picture([255, 255, 255, 255], 0..10), 1, 1).unwrap();
        assert_eq!(one.pixels()[0].alpha(), 64);
    }

    #[test]
    fn every_item_at_the_right_stands_the_same_distance_from_its_neighbours() {
        even_spacing(false, false);
        even_spacing(true, false);
        even_spacing(false, true);
    }

    /// A bar with every item it can have at the right but what's playing, and two tray icons.
    fn full_bar(scale: f32, headphones: bool) -> MenuBar {
        let mut bar = MenuBar::new(HWND::default(), scale);
        bar.status = Some(Status {
            network: Network::WiFi(90),
            wifi: Some(Some(90)),
            wired: true,
            volume: Some(Volume {
                level: 0.5,
                muted: false,
            }),
            headphones,
            battery: Some(Battery {
                percent: 50,
                charging: false,
            }),
        });
        bar.language = "EN".to_owned();
        bar.clock = "Fri 4 Dec 23:45".to_owned();
        bar.charges = Kind::ALL.map(|kind| (kind, 82)).to_vec();
        bar.privacy.microphone = vec!["App".to_owned()];
        let size = bar.tray_icon_size();
        let mut icon = Pixmap::new(size, size).unwrap();
        icon.fill(Color::WHITE);
        bar.tray = vec![icon.clone(), icon];
        bar.tray_keys = vec!["tray:a.exe:1".to_owned(), "tray:b.exe:1".to_owned()];
        bar.extras = Extra::ALL
            .into_iter()
            .map(|extra| ExtraLook {
                extra,
                on: true,
                text: (extra == Extra::Timer).then(|| "4:59".to_owned()),
            })
            .collect();
        bar.parts.tray_arrow = true;
        bar.tray_open = true;
        put_in_basics(&mut bar);
        bar
    }

    /// Shows what the bar leaves to Control Center by itself: sound, Spotlight and language.
    fn put_in_basics(bar: &mut MenuBar) {
        (bar.parts.volume, bar.parts.spotlight, bar.parts.language) = (true, true, true);
    }

    /// The keys of the pieces the bar shows, right to left.
    fn shown(bar: &MenuBar) -> Vec<String> {
        let keys = bar.pieces.iter().map(|p| bar.key(p.0).to_owned());
        keys.collect()
    }

    fn even_spacing(headphones: bool, dragged: bool) {
        let scale = 2.0;
        let mut bar = full_bar(scale, headphones);
        if dragged {
            bar.order = ["tray:b.exe:1", "charges", "network", "spotlight"]
                .map(str::to_owned)
                .to_vec();
        }
        let mut canvas = Pixmap::new(4800, (HEIGHT * scale) as u32).unwrap();
        bar.paint(&mut canvas);

        let background = canvas.pixel(1600, 0).unwrap();
        let drawn = |x: u32| (0..canvas.height()).any(|y| canvas.pixel(x, y) != Some(background));
        let half = SPACING * scale / 2.0;
        let right_of_app: Vec<_> = bar
            .items
            .iter()
            .filter(|(item, ..)| !matches!(item, Item::System | Item::App))
            .collect();
        assert_eq!(right_of_app.len(), 24);
        for &&(item, left, right) in &right_of_app {
            let columns = left.ceil() as u32..right.floor() as u32;
            let first = columns.clone().find(|&x| drawn(x)).unwrap();
            let last = columns.rev().find(|&x| drawn(x)).unwrap();
            let (before, after) = (first as f32 - left, right - (last + 1) as f32);
            assert!(
                (before - half).abs() <= 3.0 && (after - half).abs() <= 3.0,
                "{item:?}: {before} before and {after} after, for {half}"
            );
        }
    }

    #[test]
    fn the_bars_own_order_is_the_one_its_items_are_drawn_in() {
        let mut bar = full_bar(1.0, false);
        bar.parts.stats = true;
        bar.usage = Some(Usage {
            cpu: 3,
            used: 9 << 30,
            total: 32 << 30,
            down: 0,
            up: 0,
        });
        bar.now_playing = Some(crate::media::NowPlaying {
            title: "A Song".to_owned(),
            artist: String::new(),
            app: String::new(),
            playing: true,
            art: None,
        });
        bar.paint(&mut Pixmap::new(4800, HEIGHT as u32).unwrap());
        let shown = shown(&bar);
        let keys: Vec<&str> = shown.iter().map(String::as_str).collect();
        // Nothing is missing here, so a first drag adds nothing to what shows.
        assert_eq!(bar_order::moved(&[], &keys, 0, 0), shown);
        assert_eq!(shown.len(), 16);
    }

    #[test]
    fn in_another_order_every_item_looks_the_same_somewhere_else() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut bar = full_bar(scale, false);
            let size = (4800, (HEIGHT * scale) as u32);
            let paint = |bar: &mut MenuBar| {
                let mut canvas = Pixmap::new(size.0, size.1).unwrap();
                bar.paint(&mut canvas);
                canvas
            };
            paint(&mut bar);
            let own = shown(&bar);
            bar.order = own.clone();
            bar.hovered = Some(Item::Sound);
            let before = paint(&mut bar);
            let (pieces, items) = (bar.pieces.clone(), bar.items.clone());
            let mut wanted = own.clone();
            wanted.reverse();
            bar.order = wanted.clone();
            let after = paint(&mut bar);
            assert_eq!(shown(&bar), wanted);

            let strip = |canvas: &Pixmap, left: f32, right: f32| -> Vec<_> {
                let columns = left as u32..right as u32;
                let rows = 0..size.1;
                rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
                    .map(|(x, y)| canvas.pixel(x, y))
                    .collect()
            };
            let of = |pieces: &[(Piece, f32, f32)], wanted: Piece| {
                let found = pieces.iter().find(|(piece, ..)| *piece == wanted);
                found.map(|&(_, left, right)| (left, right)).unwrap()
            };
            for &(piece, left, right) in &pieces {
                let (new_left, new_right) = of(&bar.pieces, piece);
                assert_eq!(new_right - new_left, right - left);
                assert!(
                    strip(&before, left, right) == strip(&after, new_left, new_right),
                    "{piece:?} changed at {scale}"
                );
            }
            // All of them together take the room they took, and each item is found in its
            // piece's new place; the ones that stay put did.
            let ends = |pieces: &[(Piece, f32, f32)]| (pieces[0].2, pieces[pieces.len() - 1].1);
            assert_eq!(ends(&bar.pieces), ends(&pieces));
            for (&(item, left, right), &(same, new_left, new_right)) in items.iter().zip(&bar.items)
            {
                assert_eq!(item, same);
                let by = item
                    .piece()
                    .map_or(0.0, |piece| of(&bar.pieces, piece).0 - of(&pieces, piece).0);
                assert_eq!((new_left, new_right), (left + by, right + by), "{item:?}");
                assert_eq!(bar.hit(((new_left + new_right) / 2.0) as i32), Some(item));
            }
        }
    }

    /// A bar of its own on a screen 1200 wide, with the speaker, the language and three tray
    /// icons to drag.
    fn bar_to_drag(scale: f32) -> MenuBar {
        let mut bar = MenuBar::new(HWND::default(), scale);
        bar.monitor = area(0, 0, (1200.0 * scale) as i32, 800);
        (bar.parts.volume, bar.parts.language) = (true, true);
        bar.language = "EN".to_owned();
        bar.clock = "Fri 4 Dec 23:45".to_owned();
        bar.status = Some(Status {
            network: Network::Offline,
            wifi: None,
            wired: false,
            volume: Some(Volume {
                level: 0.5,
                muted: false,
            }),
            headphones: false,
            battery: None,
        });
        bar.parts.network = false;
        let size = bar.tray_icon_size();
        let icon = |key: &str| {
            let picture = Pixmap::new(size, size).unwrap();
            (picture, String::new(), format!("tray:{key}"))
        };
        bar.set_tray(["a", "b", "c"].map(icon).to_vec());
        bar
    }

    /// The middle of `item`, as last drawn.
    fn middle(bar: &MenuBar, item: Item) -> i32 {
        let (left, right) = bar.span(item);
        assert!(right > left, "{item:?} isn't showing");
        ((left + right) / 2.0) as i32
    }

    #[test]
    fn a_press_that_hardly_moves_is_a_click() {
        for scale in [1.0, 2.0] {
            let mut bar = bar_to_drag(scale);
            for item in [Item::Sound, Item::Language, Item::Tray(1)] {
                let x = middle(&bar, item);
                let slack = (DRAG_AFTER * scale) as i32;
                assert!(bar.press(x, 10));
                assert!(bar.drag_to(x + slack, 10 - slack));
                assert_eq!(bar.release(), Some(Release::Click(item)));
                assert!(bar.order.is_empty());
                assert_eq!(bar.release(), None, "it's over");
            }
            // The clock and Control Center open on press and can't be dragged.
            for item in [Item::System, Item::Clock, Item::ControlCenter] {
                let x = middle(&bar, item);
                assert!(!bar.press(x, 10));
                assert!(!bar.drag_to(x + 100, 10));
                assert_eq!(bar.release(), None);
            }
            assert!(!bar.press(600, 10), "nor is there anything between");
        }
    }

    #[test]
    fn an_item_looks_held_until_it_is_let_go() {
        for scale in [1.0, 1.25, 2.0] {
            let mut bar = bar_to_drag(scale);
            let item = Item::Tray(1);
            let x = middle(&bar, item);
            bar.set_hovered(Some(item));
            let look = |bar: &mut MenuBar| {
                let picture = bar.picture();
                // Near the item's left edge, where only what's behind it is.
                let left = bar.items.iter().find(|(i, ..)| *i == item).unwrap().1;
                let (x, y) = (left as u32 + 2, picture.height() / 2);
                picture.pixel(x, y).unwrap()
            };
            let hovered = look(&mut bar);
            assert!(bar.press(x, 10));
            let held = look(&mut bar);
            assert!(held != hovered);
            bar.release();
            assert!(look(&mut bar) == hovered);
            assert!(bar.press(x, 10));
            bar.cancel_press();
            assert!(look(&mut bar) == hovered);
            bar.set_hovered(None);
            assert!(look(&mut bar) != hovered);
        }
    }

    #[test]
    fn a_dragged_item_changes_places_as_the_pointer_passes_its_neighbours() {
        let mut bar = bar_to_drag(1.0);
        let own = ["sound", "language", "tray:a", "tray:b", "tray:c"];
        assert_eq!(shown(&bar), own);
        let (from, a) = (middle(&bar, Item::Tray(1)), middle(&bar, Item::Tray(0)));
        assert!(bar.press(from, 10));
        // A drag, but not past the first icon's middle yet: nothing changes places.
        assert!(bar.drag_to(a - 1, 10));
        assert_eq!(shown(&bar), own);
        assert!(bar.order.is_empty());
        assert_eq!(bar.hovered(), Some(Item::Tray(1)), "it's highlighted");
        assert!(!bar.set_hovered(None), "and stays so");
        // Past it, they do, and the icon keeps its number: that's its place among the apps'.
        bar.drag_to(a + 1, 10);
        assert_eq!(
            shown(&bar),
            ["sound", "language", "tray:b", "tray:a", "tray:c"]
        );
        assert!(middle(&bar, Item::Tray(1)) > middle(&bar, Item::Tray(0)));
        // All the way to the right, it stops at the items that stay put.
        bar.drag_to(1190, 300);
        assert_eq!(
            shown(&bar),
            ["tray:b", "sound", "language", "tray:a", "tray:c"]
        );
        assert!(middle(&bar, Item::Tray(1)) < middle(&bar, Item::ControlCenter));
        assert_eq!(bar.release(), Some(Release::Moved));
        // From its new place it's clicked as before.
        let x = middle(&bar, Item::Tray(1));
        assert!(bar.press(x, 10));
        assert_eq!(bar.release(), Some(Release::Click(Item::Tray(1))));
    }

    #[test]
    fn a_drag_that_changes_nothing_or_is_cut_short_keeps_the_order() {
        let mut bar = bar_to_drag(1.0);
        let own = shown(&bar);
        let x = middle(&bar, Item::Sound);
        bar.press(x, 10);
        bar.drag_to(x, 200);
        assert_eq!(bar.release(), Some(Release::Nothing));
        assert!(bar.order.is_empty());

        bar.press(x, 10);
        bar.drag_to(0, 10);
        assert_ne!(shown(&bar), own);
        assert!(bar.cancel_press());
        assert!(bar.order.is_empty());
        assert_eq!(shown(&bar), own);
        assert!(!bar.cancel_press(), "it's over");

        // A bar put away for a full-screen app ends it too.
        bar.press(x, 10);
        bar.drag_to(0, 10);
        bar.set_hidden(true);
        assert!(bar.order.is_empty() && bar.press.is_none());
    }

    #[test]
    fn a_pressed_tray_icon_is_known_as_others_come_and_go() {
        let mut bar = bar_to_drag(1.0);
        let icon = |key: &str| (Pixmap::new(16, 16).unwrap(), String::new(), key.to_owned());
        bar.press(middle(&bar, Item::Tray(1)), 10);
        // The icon before it goes: it's the first one now.
        bar.set_tray(vec![icon("tray:b"), icon("tray:c")]);
        assert_eq!(bar.release(), Some(Release::Click(Item::Tray(0))));
        // Gone altogether, there's nothing to click.
        bar.press(middle(&bar, Item::Tray(0)), 10);
        bar.set_tray(vec![icon("tray:c")]);
        assert_eq!(bar.release(), Some(Release::Nothing));
        bar.press(middle(&bar, Item::Tray(0)), 10);
        bar.set_tray(Vec::new());
        assert!(bar.drag_to(0, 10));
        assert_eq!(bar.release(), Some(Release::Nothing));
    }

    #[test]
    fn an_item_is_never_dragged_out_of_the_bar_for_want_of_room() {
        let mut bar = bar_to_drag(1.0);
        let icon = |i: usize| {
            (
                Pixmap::new(16, 16).unwrap(),
                String::new(),
                format!("tray:{i}"),
            )
        };
        bar.set_tray((0..30).map(icon).collect());
        bar.set_now_playing(Some(crate::media::NowPlaying {
            title: "A Song".to_owned(),
            artist: String::new(),
            app: String::new(),
            playing: true,
            art: None,
        }));
        let all = shown(&bar);
        assert!(all.len() < 30, "not every icon fits");
        bar.press(middle(&bar, Item::NowPlaying), 10);
        bar.drag_to(0, 10);
        let mut wanted = all.clone();
        wanted.retain(|key| key != "now_playing");
        wanted.push("now_playing".to_owned());
        assert_eq!(shown(&bar), wanted);
    }

    #[test]
    fn a_new_order_is_shared_by_every_bar() {
        let mut bars = MenuBars::new(bar_to_drag(1.0), BarOrder::default());
        bars.add(MenuBar::extra(HWND::default(), 1.0));
        let screens = [
            (area(0, 0, 1200, 800), 1.0),
            (area(1200, 0, 1200, 800), 1.0),
        ];
        bars.lay(&screens);
        let bar = bars.current_mut();
        bar.press(middle(bar, Item::Sound), 10);
        bar.drag_to(0, 10);
        assert_eq!(bar.release(), Some(Release::Moved));
        bars.share_order(HWND::default());
        let wanted = ["language", "tray:a", "tray:b", "tray:c", "sound"];
        assert_eq!(shown(&bars.bars[0]), wanted);
        assert_eq!(shown(&bars.bars[1]), wanted);
        assert_eq!(bars.order.keys, bars.bars[1].order);
        // One for a screen plugged in later has it too.
        bars.add(MenuBar::extra(HWND::default(), 1.0));
        assert_eq!(bars.bars[2].order, bars.order.keys);
    }

    #[test]
    fn tray_icons_are_one_shape_in_the_texts_colour() {
        let filled = |r, g, b| {
            let mut icon = Pixmap::new(8, 8).unwrap();
            icon.fill(Color::from_rgba8(r, g, b, 255));
            icon
        };
        // A plain symbol of any colour is dark on a light bar and white on a dark one.
        for (r, g, b) in [(255, 255, 255), (20, 20, 20), (0, 90, 220)] {
            let on_light = crate::theme::in_look(false, || one_colour(&filled(r, g, b)));
            let on_dark = crate::theme::in_look(true, || one_colour(&filled(r, g, b)));
            let (a, b) = (on_light.pixel(4, 4).unwrap(), on_dark.pixel(4, 4).unwrap());
            assert!(a.alpha() > 220 && a.red() < 60);
            assert!(b.alpha() > 220 && b.red() > 200);
        }
        // A white mark on a blue badge is cut out of it, and so is a black one on a white badge.
        for (badge, mark) in [((0, 90, 220), 255), ((255, 255, 255), 0)] {
            let mut icon = filled(badge.0, badge.1, badge.2);
            icon.pixels_mut()[..16].fill(filled(mark, mark, mark).pixels()[0]);
            let seen = one_colour(&icon);
            assert!(seen.pixel(4, 0).unwrap().alpha() < 20);
            assert!(seen.pixel(4, 6).unwrap().alpha() > 220);
        }
        assert_eq!(
            one_colour(&Pixmap::new(8, 8).unwrap())
                .pixel(4, 4)
                .unwrap()
                .alpha(),
            0
        );
    }

    #[test]
    fn an_icon_that_is_tucked_goes_at_once_and_has_the_room_when_asked_for() {
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        let keys = ["tray:a:1", "tray:b:1", "tray:c:1", "tray:d:1"];
        bar.tray_keys = keys.map(str::to_owned).to_vec();
        let mut bars = MenuBars::new(bar, BarOrder::default());
        assert_eq!(bars.main().tray_that_fits(4, 4, 9), [0, 1, 2, 3]);
        // Unchecked while the arrow is open, which had it still showing.
        bars.main_mut().tray_open = true;
        bar_order::choose(&mut bars.order.chosen, "tray:c:1", false, false);
        bars.main_mut().chosen = bars.order.chosen.clone();
        assert_eq!(bars.main().tray_that_fits(4, 4, 9), [0, 1, 2, 3]);
        // With little room, the tucked one is there and the others make way.
        assert_eq!(bars.main().tray_that_fits(4, 4, 2), [0, 2]);
        bars.close_tray();
        assert!(!bars.main().tray_open);
        assert_eq!(bars.main().tray_that_fits(4, 4, 9), [0, 1, 3]);
        assert_eq!(bars.main().tray_that_fits(4, 4, 2), [0, 1]);
        assert!(bars.main().tray_that_fits(4, 4, 0).is_empty());
    }

    #[test]
    fn icons_without_room_go_behind_the_arrow() {
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        bar.tray_keys = (0..4).map(|i| format!("tray:a:{i}")).collect();
        let slot = bar.tray_slot();
        // Room for all four, and for no arrow beside them.
        assert_eq!(bar.tray_split(4, 100.0, 100.0 + 4.0 * slot), (4, false));
        // For three and a bit: the arrow takes its own, and has the rest behind it.
        let right = 100.0 + 3.0 * slot + bar.arrow_slot();
        assert_eq!(bar.tray_split(4, 100.0, right), (3, true));
        assert_eq!(bar.tray_that_fits(4, 3, 3), [0, 1, 2]);
        assert_eq!(bar.tray_split(4, 100.0, 90.0), (0, true));
        assert_eq!(bar.tray_split(0, 100.0, 90.0), (0, false));
        // A click brings out what had no room.
        bar.tray_open = true;
        assert_eq!(bar.tray_out(4, 3), 1);
        assert_eq!(bar.tray_that_fits(4, 3, 3), [0, 1, 3]);
    }

    #[test]
    fn sound_keeps_its_speaker_while_the_headphones_charge_shows() {
        let sound = |charges: &[(Kind, u8)]| {
            let mut bar = full_bar(1.0, true);
            bar.charges = charges.to_vec();
            bar.paint(&mut Pixmap::new(4800, HEIGHT as u32).unwrap());
            // Which of the two signs it is, by its width.
            let (left, right) = bar.span(Item::Sound);
            let is = |sign: f32| (right - left - SPACING - sign).abs() < 0.5;
            (is(crate::glyphs::SPEAKER), is(crate::glyphs::HEADPHONES))
        };
        assert_eq!(sound(&[(Kind::Headphones, 82)]), (true, false));
        assert_eq!(sound(&[(Kind::Mouse, 82)]), (false, true));
        assert_eq!(sound(&[]), (false, true));
    }

    #[test]
    fn tucked_tray_icons_come_out_when_the_arrow_is_clicked() {
        let scale = 2.0;
        let mut bar = MenuBar::new(HWND::default(), scale);
        bar.parts.tray_arrow = true;
        let shown = |bar: &mut MenuBar| {
            bar.paint(&mut Pixmap::new(1200, (HEIGHT * scale) as u32).unwrap());
            let of = |wanted: Item| bar.items.iter().find(|&&(i, ..)| i == wanted).copied();
            (of(Item::TrayArrow), of(Item::Tray(0)))
        };
        // No icons, nothing to tuck away.
        assert_eq!(shown(&mut bar), (None, None));
        let size = bar.tray_icon_size();
        bar.tray = vec![Pixmap::new(size, size).unwrap()];
        let (Some(arrow), None) = shown(&mut bar) else {
            panic!("the icon should be tucked behind the arrow");
        };
        bar.toggle_tray();
        let (Some(open), Some(icon)) = shown(&mut bar) else {
            panic!("the icon should be out");
        };
        assert_eq!(open, arrow);
        assert_eq!(icon.2, arrow.1);
        // The only one behind it is left out from now on: the arrow goes too.
        let tray = std::mem::take(&mut bar.tray);
        assert_eq!(shown(&mut bar), (None, None));
        bar.tray = tray;
        // Switched off and on again, they're tucked once more.
        let parts = bar.parts;
        bar.set_parts(Parts {
            tray_arrow: false,
            ..parts
        });
        bar.set_parts(parts);
        assert!(matches!(shown(&mut bar), (Some(_), None)));
    }

    /// The most icons the tests put in the bar.
    const MOST: usize = 5;

    /// Icons with these keys, each a stripe at a place of its own, so that the picture in the bar
    /// says which of them it is.
    fn striped(keys: &[&str]) -> Vec<(Pixmap, String, String)> {
        let icon = |(i, key): (usize, &&str)| {
            let mut picture = Pixmap::new(16, 16).unwrap();
            for (at, pixel) in picture.pixels_mut().iter_mut().enumerate() {
                if at % 16 / 3 == i {
                    *pixel = ColorU8::from_rgba(255, 255, 255, 255).premultiply();
                }
            }
            (picture, format!("Tip {i}"), key.to_string())
        };
        keys.iter().enumerate().map(icon).collect()
    }

    /// Which icon's picture stands at `item` in the bar.
    fn drawn_at(bar: &MenuBar, item: Item) -> Vec<usize> {
        let (canvas, _) = bar.canvas.as_ref().unwrap();
        let left = (bar.span(item).0 + SPACING / 2.0).round() as u32;
        let empty = canvas.pixel(left - 3, 14);
        let lit = |i: &usize| canvas.pixel(left + 3 * *i as u32 + 1, 14) != empty;
        (0..MOST).filter(lit).collect()
    }

    /// Two screens' bars, `width` pixels wide each, with these icons.
    fn striped_bars(width: i32, keys: &[&str], tuck_all: bool) -> MenuBars {
        let mut bar = bar_to_drag(1.0);
        bar.parts.tray_arrow = tuck_all;
        let mut bars = MenuBars::new(bar, BarOrder::default());
        bars.add(MenuBar::extra(HWND::default(), 1.0));
        let screens = [0, width].map(|left| (area(left, 0, width, 800), 1.0));
        bars.lay(&screens);
        for bar in bars.all_mut() {
            bar.set_tray(striped(keys));
        }
        bars
    }

    /// The tray icons in the bar, by their places among the apps'.
    fn icons_in(bar: &MenuBar) -> Vec<usize> {
        let index = |&(item, ..): &(Item, f32, f32)| match item {
            Item::Tray(index) => Some(index),
            _ => None,
        };
        let mut icons: Vec<usize> = bar.items.iter().filter_map(index).collect();
        icons.sort_unstable();
        icons
    }

    /// Checks what's true of the bar in every state: the arrow is there if anything is behind it,
    /// closed it shows nothing that's tucked, and each item is hit where it's drawn.
    fn check(bar: &MenuBar) {
        let has = |wanted| bar.items.iter().any(|(item, ..)| *item == wanted);
        let tucked = (0..bar.tray.len()).any(|i| !bar.stays(i));
        let icons = icons_in(bar);
        // One that stays but has no room is behind the arrow as well.
        let no_room = icons.len() < bar.tray.len();
        assert!(has(Item::TrayArrow) || !tucked && !no_room);
        assert!(!has(Item::TrayArrow) || tucked || no_room || bar.tray_open);
        assert!(icons.windows(2).all(|two| two[0] < two[1]), "one is twice");
        assert!(bar.tray_open || icons.iter().all(|&i| bar.stays(i)));
        // Over the mark at the left, the pictures can't be told.
        let clear = (bar.pieces.last()).is_none_or(|piece| piece.1 >= bar.span(Item::System).1);
        for &(item, ..) in &bar.items {
            if item.piece().is_none() {
                continue;
            }
            assert_eq!(bar.hit(middle(bar, item)), Some(item));
            if let Item::Tray(index) = item
                && clear
            {
                assert_eq!(drawn_at(bar, item), [index], "another icon's picture");
            }
        }
        // The island is told of the room there is, less a pixel for each that's rounded.
        let half = (bar.monitor.right - bar.monitor.left) as f32 / 2.0;
        let (_, to) = free_stretch(&bar.items, 2.0 * half - 8.0);
        let off = bar.middle_room(false, false).1 - (to - half);
        let most = if bar.order.is_empty() { 1.0 } else { 9.0 };
        assert!(off.abs() < most, "{off}");
    }

    /// Clicks `item` in the current bar as the user does.
    fn click(bars: &mut MenuBars, item: Item) {
        let bar = bars.current_mut();
        let x = middle(bar, item);
        assert!(bar.press(x, 10));
        assert_eq!(bar.release(), Some(Release::Click(item)));
        if item == Item::TrayArrow {
            bars.toggle_tray();
        }
    }

    #[test]
    fn every_tucked_icon_can_be_reached_and_clicks_go_to_the_icon_drawn_there() {
        // An app that runs twice has two with the same key.
        let keys = ["tray:a:1", "tray:b:1", "tray:b:1", "tray:c:1"];
        let known = bar_order::distinct(keys.map(str::to_owned).to_vec());
        let orders: [&[&str]; 4] = [
            &[],
            &["tray_arrow", "tray:c:1", "tray:a:1", "sound"],
            &[
                "tray:b:1#2",
                "language",
                "tray:a:1",
                "tray:c:1",
                "tray_arrow",
            ],
            &["tray:c:1", "tray_arrow", "tray:a:1", "sound"],
        ];
        // What the bar's own items take, with the arrow.
        let own = striped_bars(1200, &[], false);
        let taken = (1200.0 - own.main().pieces.last().unwrap().1).ceil() as i32
            + (crate::glyphs::CHEVRON + SPACING).ceil() as i32;
        // Room for one, over the bar's mark; for one beside it; for three; and with a song, whose
        // title leaves little up to the bar's middle.
        for (room, song) in [(34, false), (84, false), (146, false), (1200 - taken, true)] {
            for (order, tuck_all) in orders.iter().flat_map(|o| [(o, false), (o, true)]) {
                let mut bars = striped_bars(taken + room, &keys, tuck_all);
                for bar in bars.all_mut() {
                    bar.order = order.iter().map(|key| key.to_string()).collect();
                    bar.now_playing = tune().filter(|_| song);
                    bar.draw();
                }
                for choice in 0..1 << keys.len() {
                    let stay = |i: usize| choice >> i & 1 == 1;
                    for (i, key) in known.iter().enumerate() {
                        if bars.stays(key) != stay(i) {
                            bars.choose(key, stay(i));
                        }
                    }
                    let tucked: Vec<usize> = (0..keys.len()).filter(|&i| !stay(i)).collect();
                    bars.all().for_each(check);
                    let closed = icons_in(bars.main());
                    let mut reached = Vec::new();
                    // Those that stay but have no room are behind the arrow as well.
                    let arrow = bars.main().span(Item::TrayArrow) != (0.0, 0.0);
                    for _ in (0..=keys.len()).filter(|_| arrow) {
                        click(&mut bars, Item::TrayArrow);
                        bars.all().for_each(check);
                        if !bars.main().tray_open {
                            break;
                        }
                        let icons = icons_in(bars.main());
                        icons.iter().for_each(|&i| click(&mut bars, Item::Tray(i)));
                        reached.extend(icons.into_iter().filter(|&i| !stay(i)));
                    }
                    // Once they were all out, a click put them back.
                    assert!(bars.all().all(|bar| !bar.tray_open));
                    assert_eq!(icons_in(bars.main()), closed);
                    reached.sort_unstable();
                    assert_eq!(reached, tucked, "room {room}, order {order:?}");
                }
            }
        }
    }

    #[test]
    fn a_choice_shows_at_once_on_every_bar_with_the_arrow_open_or_closed() {
        let keys = ["tray:a:1", "tray:b:1", "tray:b:1"];
        let known = bar_order::distinct(keys.map(str::to_owned).to_vec());
        for tuck_all in [false, true] {
            for open in [false, true] {
                let mut bars = striped_bars(1600, &keys, tuck_all);
                assert_eq!(known.iter().any(|key| bars.stays(key)), !tuck_all);
                let mut stay = vec![!tuck_all; 3];
                // Every way from one set of choices to the next, one at a time.
                for i in [0, 1, 0, 2, 0, 1, 0, 2, 1, 1, 2, 2] {
                    if open && !bars.main().tray_open && stay.contains(&false) {
                        click(&mut bars, Item::TrayArrow);
                    }
                    let was_open = bars.main().tray_open;
                    stay[i] = !stay[i];
                    bars.choose(&known[i], stay[i]);
                    for (key, &stay) in known.iter().zip(&stay) {
                        assert_eq!(bars.stays(key), stay, "as the menu's check mark says");
                    }
                    for bar in bars.all() {
                        check(bar);
                        assert_eq!(icons_in(bar).contains(&i), stay[i]);
                        assert_eq!(bar.tray_open, was_open && stay[i]);
                    }
                }
            }
        }
    }

    #[test]
    fn a_choice_holds_as_apps_come_and_go() {
        let mut bars = striped_bars(1600, &["tray:a:1", "tray:b:1", "tray:c:1"], false);
        let shows = |bars: &mut MenuBars, keys: &[&str]| {
            for bar in bars.all_mut() {
                bar.set_tray(striped(keys));
                check(bar);
            }
            icons_in(bars.main())
        };
        bars.choose("tray:b:1", false);
        // Its app closes, and with nothing behind it the arrow goes; back in another place it's
        // still tucked.
        assert_eq!(shows(&mut bars, &["tray:a:1", "tray:c:1"]), [0, 1]);
        assert_eq!(
            shows(&mut bars, &["tray:a:1", "tray:c:1", "tray:b:1"]),
            [0, 1]
        );
        // It may take its icon away and add it again while the arrow is open.
        click(&mut bars, Item::TrayArrow);
        assert_eq!(shows(&mut bars, &["tray:a:1", "tray:c:1"]), [0, 1]);
        assert_eq!(
            shows(&mut bars, &["tray:b:1", "tray:a:1", "tray:c:1"]),
            [0, 1, 2]
        );
        click(&mut bars, Item::Tray(0));
        bars.close_tray();
        // Chosen while its app isn't there.
        bars.choose("tray:d:1", false);
        assert_eq!(shows(&mut bars, &["tray:d:1", "tray:a:1"]), [1]);
        // One that comes with another id is a new icon: it's in the bar until that is unchecked.
        assert_eq!(shows(&mut bars, &["tray:d:2", "tray:a:1"]), [0, 1]);
        // An app that runs twice: the second one's is tucked, and what's left when one of them
        // closes is taken for the first.
        bars.choose("tray:a:1#2", false);
        assert_eq!(
            shows(&mut bars, &["tray:a:1", "tray:c:1", "tray:a:1"]),
            [0, 1]
        );
        assert_eq!(shows(&mut bars, &["tray:c:1", "tray:a:1"]), [0, 1]);
    }

    #[test]
    fn anything_can_be_dragged_anywhere_with_icons_tucked_or_out() {
        let keys = ["tray:a:1", "tray:b:1", "tray:b:1"];
        let known = bar_order::distinct(keys.map(str::to_owned).to_vec());
        for state in 0..15 {
            let mut start = striped_bars(1600, &keys, false);
            for (i, key) in known.iter().enumerate() {
                start.choose(key, state >> i & 1 == 1);
            }
            if state & 8 != 0 {
                click(&mut start, Item::TrayArrow);
            }
            let count = shown(start.main()).len();
            // One after the other, each from the order the last one left.
            for (from, to) in (0..count * count).map(|n| (n / count, n % count)) {
                let bar = start.main_mut();
                let mut wanted = shown(bar);
                let mids = |&(_, left, right): &(Piece, f32, f32)| ((left + right) / 2.0) as i32;
                let mut others: Vec<i32> = bar.pieces.iter().map(mids).collect();
                let x = others.remove(from);
                assert!(bar.press(x, 10));
                bar.drag_to(x, 100);
                bar.drag_to(if to == 0 { 1590 } else { others[to - 1] - 2 }, 10);
                let moved = wanted.remove(from);
                wanted.insert(to, moved);
                assert_eq!(shown(bar), wanted, "{from} to {to} in {state}");
                assert_ne!(bar.release(), None);
                start.keep_order(HWND::default());
                start.all().for_each(check);
                assert_eq!(shown(&start.bars[1]), wanted);
                // The other way round they're all there, those that show in the same order.
                if state & 7 != 7 {
                    click(&mut start, Item::TrayArrow);
                    start.all().for_each(check);
                    let other = shown(start.main());
                    let (few, many) = if other.len() < wanted.len() {
                        (other, wanted)
                    } else {
                        (wanted, other)
                    };
                    assert_eq!(many.iter().filter(|k| k.starts_with("tray:")).count(), 3);
                    let same: Vec<_> = many.into_iter().filter(|k| few.contains(k)).collect();
                    assert_eq!(same, few);
                    click(&mut start, Item::TrayArrow);
                }
            }
        }
    }

    #[test]
    fn an_icon_behind_the_arrow_changes_without_the_bar_being_drawn() {
        let mut bars = striped_bars(1600, &["tray:a:1", "tray:b:1"], false);
        bars.choose("tray:b:1", false);
        let drawn = |bars: &mut MenuBars, changed: usize| {
            let bar = bars.main_mut();
            bar.canvas.as_mut().unwrap().0.fill(Color::TRANSPARENT);
            let mut icons = striped(&["tray:a:1", "tray:b:1"]);
            let old = bar.tray[changed].data()[0];
            icons[0].0 = bar.tray[0].clone();
            icons[1].0 = bar.tray[1].clone();
            icons[changed]
                .0
                .fill(Color::from_rgba8(255 - old, 0, 0, 255));
            bar.set_tray(icons.clone());
            assert!(
                bar.tray[changed] == icons[changed].0,
                "it's known all the same"
            );
            let (canvas, _) = bar.canvas.as_ref().unwrap();
            canvas.data().iter().any(|&byte| byte != 0)
        };
        assert!(!drawn(&mut bars, 1) && drawn(&mut bars, 0));
        bars.main_mut().toggle_tray();
        assert!(drawn(&mut bars, 1));
    }

    #[test]
    fn the_bars_of_several_screens_keep_the_same_icons_out() {
        let keys = ["tray:a:1", "tray:b:1"];
        let mut bars = striped_bars(1600, &keys, false);
        let screens = [0, 1600].map(|left| (area(left, 0, 1600, 800), 1.0));
        // The second screen is unplugged while an app closes, an icon is tucked and the arrow
        // is opened.
        bars.lay(&screens[..1]);
        for bar in bars.all_mut() {
            bar.set_tray(striped(&keys[1..]));
        }
        bars.choose("tray:b:1", false);
        click(&mut bars, Item::TrayArrow);
        bars.lay(&screens);
        assert_eq!(bars.bars[1].tray_keys, ["tray:b:1"]);
        assert_eq!(shown(&bars.bars[1]), shown(bars.main()));
        bars.all().for_each(check);
        // A click on either's arrow is for both.
        bars.current = 1;
        click(&mut bars, Item::TrayArrow);
        assert!(bars.all().all(|bar| !bar.tray_open));
        assert!(!bars.tray_waits());
        click(&mut bars, Item::TrayArrow);
        assert!(bars.all().all(|bar| bar.tray_open));
        // They go back once the pointer is on neither.
        bars.bars[1].hovered = Some(Item::Clock);
        assert!(!bars.tray_waits());
        bars.bars[1].hovered = None;
        assert!(bars.tray_waits());
        bars.close_tray();
        assert!(bars.all().all(|bar| !bar.tray_open));
        bars.all().for_each(check);
    }

    #[test]
    fn the_clear_bars_text_follows_the_wallpaper_without_flickering() {
        assert_eq!(white_text(None, None), None);
        assert_eq!(white_text(None, Some(60.0)), Some(true));
        assert_eq!(white_text(None, Some(220.0)), Some(false));
        // Near the line it stays as it was.
        assert_eq!(white_text(Some(true), Some(155.0)), Some(true));
        assert_eq!(white_text(Some(false), Some(145.0)), Some(false));
        assert_eq!(white_text(Some(true), Some(170.0)), Some(false));
        assert_eq!(white_text(Some(false), Some(130.0)), Some(true));
        // Nothing to go by keeps the colour.
        assert_eq!(white_text(Some(false), None), Some(false));
    }

    #[test]
    fn each_status_icon_can_be_left_out() {
        let status = Status {
            network: Network::WiFi(90),
            wifi: Some(Some(90)),
            wired: true,
            volume: Some(crate::status::Volume {
                level: 0.5,
                muted: false,
            }),
            headphones: false,
            battery: Some(Battery {
                percent: 50,
                charging: false,
            }),
        };
        let shown = |parts: Parts| {
            let mut bar = MenuBar::new(HWND::default(), 1.0);
            bar.status = Some(status);
            bar.parts = parts;
            bar.paint(&mut Pixmap::new(600, 28).unwrap());
            [Item::Sound, Item::Network, Item::Wifi, Item::Battery]
                .map(|item| bar.items.iter().any(|&(i, ..)| i == item))
        };
        // The sound is in Control Center, and in the bar only for who wants it there.
        assert_eq!(shown(Parts::default()), [false, true, true, true]);
        let parts = Parts {
            volume: true,
            ..Parts::default()
        };
        assert_eq!(shown(parts), [true, true, true, true]);
        let without = Parts {
            network: false,
            ..parts
        };
        assert_eq!(shown(without), [true, false, false, true]);
        let without = Parts {
            battery: false,
            ..parts
        };
        assert_eq!(shown(without), [true, true, true, false]);
    }

    #[test]
    fn the_percentage_stands_before_the_battery_or_is_left_out() {
        let scale = 2.0;
        let mut bar = MenuBar::new(HWND::default(), scale);
        let wide = |bar: &mut MenuBar| {
            bar.paint(&mut Pixmap::new(1200, (HEIGHT * scale) as u32).unwrap());
            let found = bar.items.iter().find(|&&(i, ..)| i == Item::Battery);
            found.map(|&(_, left, right)| right - left).unwrap()
        };
        bar.status = Some(Status {
            network: Network::Offline,
            wifi: None,
            wired: false,
            volume: None,
            headphones: false,
            battery: Some(Battery {
                percent: 100,
                charging: false,
            }),
        });
        let both = wide(&mut bar);
        bar.parts.battery_percent = false;
        let alone = wide(&mut bar);
        assert_eq!(alone, (24.0 + SPACING) * scale);
        assert!(both > alone + 24.0 * scale);
    }

    /// Draws the battery at several charges, at 100% and 200% in the dark and light looks, to
    /// see that the number reads.
    #[test]
    #[ignore = "writes menubar-battery-<n>.png"]
    fn preview_battery() {
        let charges = [
            (5, false),
            (20, false),
            (50, false),
            (97, false),
            (100, false),
            (62, true),
        ];
        for (n, (scale, dark)) in [(1.0, true), (1.0, false), (2.0, true), (2.0, false)]
            .into_iter()
            .enumerate()
        {
            let (width, height) = (360 * scale as u32, (HEIGHT * scale) as u32);
            let mut sheet = Pixmap::new(width, height * charges.len() as u32).unwrap();
            for (row, (percent, charging)) in charges.into_iter().enumerate() {
                let mut bar = MenuBar::new(HWND::default(), scale);
                bar.status = Some(Status {
                    network: Network::Wired,
                    wifi: None,
                    wired: true,
                    volume: None,
                    headphones: false,
                    battery: Some(Battery { percent, charging }),
                });
                bar.clock = "Fri 4 Dec 23:45".to_owned();
                let mut canvas = Pixmap::new(width, height).unwrap();
                crate::theme::in_look(dark, || bar.paint(&mut canvas));
                sheet.draw_pixmap(
                    0,
                    (row as u32 * height) as i32,
                    canvas.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            sheet.save_png(format!("menubar-battery-{n}.png")).unwrap();
        }
    }

    /// Draws the readout in both looks at 100% and 200%, quiet and busy.
    #[test]
    #[ignore = "writes menubar-stats-<n>.png"]
    fn preview_stats() {
        for (n, (scale, dark)) in [(1.0, true), (1.0, false), (2.0, true), (2.0, false)]
            .into_iter()
            .enumerate()
        {
            let (width, height) = (760 * scale as u32, (HEIGHT * scale) as u32);
            let mut sheet = Pixmap::new(width, height * 2).unwrap();
            for (row, (cpu, used, down, up)) in
                [(3, 9 << 30, 0, 0), (100, 31 << 30, 125_000_000, 999_000)]
                    .into_iter()
                    .enumerate()
            {
                let mut bar = MenuBar::new(HWND::default(), scale);
                bar.parts.stats = true;
                bar.usage = Some(Usage {
                    cpu,
                    used,
                    total: 32 << 30,
                    down,
                    up,
                });
                bar.clock = "Fri 4 Dec 23:45".to_owned();
                let mut canvas = Pixmap::new(width, height).unwrap();
                crate::theme::in_look(dark, || bar.paint(&mut canvas));
                sheet.draw_pixmap(
                    0,
                    (row as u32 * height) as i32,
                    canvas.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            sheet.save_png(format!("menubar-stats-{n}.png")).unwrap();
        }
    }

    /// Draws the bar's right end four times, with nothing, the status icons, the language and
    /// Control Center hovered, one under the other, to check each item's background.
    #[test]
    #[ignore = "writes menubar-items.png"]
    fn preview_items() {
        let (width, height) = (420u32, 28u32);
        let mut sheet = Pixmap::new(width, height * 4).unwrap();
        for (row, hovered) in [
            None,
            Some(Item::Sound),
            Some(Item::Language),
            Some(Item::ControlCenter),
        ]
        .into_iter()
        .enumerate()
        {
            let mut bar = MenuBar::new(HWND::default(), 1.0);
            put_in_basics(&mut bar);
            use crate::status::Network;
            let network = [
                Network::Wired,
                Network::WiFi(90),
                Network::WiFi(40),
                Network::Offline,
            ];
            bar.status = Some(Status {
                network: network[row],
                wifi: None,
                wired: false,
                volume: Some(crate::status::Volume {
                    level: [1.0, 0.6, 0.2, 0.5][row],
                    muted: row == 3,
                }),
                headphones: false,
                battery: None,
            });
            bar.language = ["EN", "EL", "FIL", "EN"][row].to_owned();
            bar.clock = "Fri 4 Dec 23:45".to_owned();
            bar.hovered = hovered;
            let mut canvas = Pixmap::new(width, height).unwrap();
            bar.paint(&mut canvas);
            sheet.draw_pixmap(
                0,
                (row as u32 * height) as i32,
                canvas.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        sheet.save_png("menubar-items.png").unwrap();
    }

    /// The bar as Rohit has it, with the computer's figures in it and without.
    #[test]
    #[ignore = "writes target/own-bar.png"]
    fn preview_own_bar() {
        let scale = 1.25;
        let (width, height) = (640u32, 35u32);
        let mut sheet = Pixmap::new(width, 4 * height).unwrap();
        for (row, (stats, dark)) in [(true, false), (false, false), (true, true), (false, true)]
            .into_iter()
            .enumerate()
        {
            crate::theme::set_dark(dark);
            let mut bar = MenuBar::new(HWND::default(), scale);
            bar.parts.stats = stats;
            bar.usage = Some(Usage {
                cpu: 7,
                used: 43,
                total: 100,
                down: 27_000,
                up: 14_000,
            });
            bar.status = Some(Status {
                network: crate::status::Network::WiFi(90),
                wifi: None,
                wired: false,
                volume: None,
                headphones: false,
                battery: Some(Battery {
                    percent: 100,
                    charging: false,
                }),
            });
            let side = bar.tray_icon_size();
            let mut dots = Pixmap::new(side, side).unwrap();
            let step = side as f32 / 3.0;
            for i in 0..9 {
                let at = |n: i32| (n as f32 + 0.5) * step;
                let (x, y) = (at(i % 3), at(i / 3));
                crate::render::circle(&mut dots, x, y, 0.3 * step, Color::BLACK);
            }
            bar.tray = vec![dots, Pixmap::new(side, side).unwrap()];
            bar.tray_keys = vec!["tray:tailscale-ipn.exe:1".into(), format!("{PHONE_LINK}:1")];
            bar.clock = "Tue Dec 29   5:03 PM".to_owned();
            let mut canvas = Pixmap::new(width, height).unwrap();
            canvas.fill(crate::theme::rgba([40, 44, 52, 255], [214, 226, 234, 255]));
            let mut shown = Pixmap::new(width, height).unwrap();
            bar.paint(&mut shown);
            crate::render::blit(&mut canvas, &shown, 0.0, 0.0, 1.0);
            let y = (row as u32 * height) as f32;
            crate::render::blit(&mut sheet, &canvas, 0.0, y, 1.0);
        }
        sheet.save_png("target/own-bar.png").unwrap();
    }

    /// Draws the bar beside the design's.
    #[test]
    #[ignore = "writes target/coast/bar-*.png"]
    fn preview_design() {
        crate::glass::set_on(true);
        use crate::reference::{at, scale};
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            let mut bar = MenuBar::new(HWND::default(), scale());
            bar.parts.background = true;
            bar.app_name = "File Pilot".to_owned();
            bar.clock = "Tue Dec 29  9:41 PM".to_owned();
            bar.status = Some(Status {
                network: crate::status::Network::WiFi(90),
                wifi: None,
                wired: false,
                volume: None,
                headphones: false,
                battery: Some(Battery {
                    percent: 82,
                    charging: false,
                }),
            });
            let mut canvas = Pixmap::new(at(1600) as u32, at(35) as u32).unwrap();
            bar.paint(&mut canvas);
            let place = crate::glass::Bar {
                left: 0.0,
                top: 0.0,
                width: at(1600) as f32,
                height: at(35) as f32,
                radius: 0.0,
            };
            let sheets = [(place, crate::glass::MENU_BAR)];
            for (name, from, wide) in [("bar-left", 0, 420), ("bar-right", 1130, 470)] {
                let part =
                    tiny_skia::IntRect::from_xywh(at(from), 0, at(wide) as u32, at(35) as u32)
                        .unwrap();
                let part = canvas.clone_rect(part).unwrap();
                crate::reference::compare(name, "widgets", &part, (at(from), 0), &sheets);
            }
        }
        crate::glass::set_on(false);
    }

    /// Steps the bar with the pointer at `(x, y)` until it stops sliding.
    fn settle(bar: &mut MenuBar, x: i32, y: i32) {
        for _ in 0..40 {
            bar.step(POINT { x, y });
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn area(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn the_buddys_stroll_runs_from_the_apps_menus_to_the_first_thing_right_of_them() {
        let scale = 1.0;
        let mut bar = MenuBar::new(HWND::default(), scale);
        bar.monitor = area(100, 0, 1920, 1080);
        bar.window_visible = true;
        bar.parts.spotlight = true;
        bar.app_name = "Notes".to_owned();
        bar.clock = "Fri 4 Dec 23:45".to_owned();
        let stroll = |bar: &mut MenuBar| {
            bar.paint(&mut Pixmap::new(1920, HEIGHT as u32).unwrap());
            let stand = bar.walkway().unwrap();
            let (from, to) = (stand.left - 100, stand.right - 100);
            let of = |wanted: Item| bar.items.iter().find(|&&(i, ..)| i == wanted).copied();
            assert_eq!(from, (of(Item::App).unwrap().2 + 2.0).round() as i32);
            // Nothing lies under the stretch, and it ends right at the first thing there.
            for &(item, left, right) in &bar.items {
                assert!(
                    right <= from as f32 || left >= to as f32,
                    "{item:?} is under the stretch"
                );
            }
            let first = bar
                .items
                .iter()
                .filter(|(item, ..)| !matches!(item, Item::System | Item::App))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .copied()
                .unwrap();
            assert_eq!(to, (first.1 - 2.0).round() as i32);
            first.0
        };
        assert_eq!(stroll(&mut bar), Item::Spotlight);
        (bar.parts.control_center, bar.parts.spotlight) = (false, false);
        assert_eq!(stroll(&mut bar), Item::Clock);
        let size = bar.tray_icon_size();
        bar.tray = vec![Pixmap::new(size, size).unwrap(); 2];
        assert_eq!(stroll(&mut bar), Item::Tray(1), "the leftmost tray icon");
        bar.parts.tray_arrow = true;
        assert_eq!(stroll(&mut bar), Item::TrayArrow);
        bar.now_playing = Some(crate::media::NowPlaying {
            title: "A Song".to_owned(),
            artist: String::new(),
            app: String::new(),
            playing: true,
            art: None,
        });
        bar.tray.clear();
        assert_eq!(stroll(&mut bar), Item::NowPlaying);
    }

    #[test]
    fn what_the_bar_leaves_out_opens_under_control_center() {
        let mut bar = full_bar(1.0, false);
        bar.monitor = area(100, 0, 3000, 1000);
        bar.draw();
        let basics = [Item::Sound, Item::Spotlight, Item::Language];
        for item in basics {
            assert_eq!(bar.stand_in(item), item);
            assert_eq!(
                bar.menu_point(item).x,
                100 + bar.span(item).0.round() as i32
            );
        }
        let parts = Parts {
            clock: bar.parts.clock,
            ..Parts::default()
        };
        bar.set_parts(parts);
        let (left, right) = bar.span(Item::ControlCenter);
        assert!(left > 1500.0);
        for item in basics {
            assert_eq!(bar.span(item), (0.0, 0.0), "{item:?} isn't there");
            assert_eq!(bar.stand_in(item), Item::ControlCenter);
            assert_eq!(bar.menu_point(item).x, 100 + left.round() as i32);
            assert_eq!(bar.menu_point_right(item).x, 100 + right.round() as i32);
        }
        // An icon behind the arrow is under that.
        bar.set_parts(Parts {
            tray_arrow: true,
            ..parts
        });
        assert_eq!(bar.stand_in(Item::Tray(0)), Item::TrayArrow);
        // Without Control Center there's still the clock.
        bar.set_parts(Parts {
            control_center: false,
            ..parts
        });
        assert_eq!(bar.stand_in(Item::Sound), Item::Clock);
        assert!(bar.menu_point(Item::Sound).x > 1600);
    }

    #[test]
    fn with_nothing_at_the_right_the_stretch_runs_to_the_end() {
        let items = [(Item::System, 8.0, 42.0), (Item::App, 42.0, 100.0)];
        assert_eq!(free_stretch(&items, 1912.0), (100.0, 1912.0));
        assert_eq!(free_stretch(&[], 1912.0), (0.0, 1912.0));
        // A gap between two things at the right is not part of it.
        let items = [
            (Item::App, 42.0, 100.0),
            (Item::NowPlaying, 300.0, 400.0),
            (Item::Clock, 1800.0, 1912.0),
        ];
        assert_eq!(free_stretch(&items, 1912.0), (100.0, 300.0));
    }

    fn tune() -> Option<crate::media::NowPlaying> {
        Some(crate::media::NowPlaying {
            title: "A Song with a Name That Takes Room".to_owned(),
            artist: String::new(),
            app: String::new(),
            playing: true,
            art: None,
        })
    }

    #[test]
    fn what_the_island_shows_is_left_out_of_the_bar_until_it_goes() {
        let timer = Item::Extra(Extra::Timer);
        let has = |bar: &MenuBar, item| bar.items.iter().any(|(i, ..)| *i == item);
        let mut bar = full_bar(1.0, false);
        bar.monitor = area(0, 0, 3000, 1000);
        bar.parts.now_playing = true;
        bar.now_playing = tune();
        bar.draw();
        assert!(has(&bar, Item::NowPlaying) && has(&bar, timer) && bar.playing());
        // No room for the island: the bar keeps what it has.
        assert!(!bar.set_island(true, true, None));
        assert!(has(&bar, Item::NowPlaying) && has(&bar, timer));
        assert!(bar.set_island(true, false, Some((1140.0, 1260.0))));
        assert!(!has(&bar, Item::NowPlaying) && has(&bar, timer) && !bar.playing());
        assert!(bar.set_island(true, true, Some((1140.0, 1260.0))));
        assert!(!has(&bar, timer));
        // Its menu opens under the island.
        assert_eq!(bar.menu_point(timer).x, 1140);
        assert!(bar.set_island(false, false, None));
        assert!(has(&bar, Item::NowPlaying) && has(&bar, timer));
    }

    #[test]
    fn the_room_for_the_island_does_not_change_as_it_comes_and_goes() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for icons in [0, 3, 12, 40] {
                for width in [900, 1366, 1920, 3000] {
                    let mut bar = full_bar(scale, false);
                    bar.monitor = area(0, 0, width, 1000);
                    bar.app_name = "An App".to_owned();
                    bar.parts.now_playing = true;
                    bar.now_playing = tune();
                    bar.tray = vec![bar.tray[0].clone(); icons];
                    bar.tray_keys = (0..icons).map(|i| format!("tray:{i}")).collect();
                    bar.draw();
                    let before = bar.middle_room(true, true);
                    bar.set_island(true, true, Some((0.0, 10.0)));
                    let after = bar.middle_room(true, true);
                    if before.1 < 0.0 {
                        // So full that the app's name is cut short: no island either way.
                        assert!(after.1 < 0.0, "{before:?} {after:?}");
                        continue;
                    }
                    assert!((before.0 - after.0).abs() < 1.0);
                    assert!((before.1 - after.1).abs() < 1.0, "{before:?} {after:?}");
                    // And it's the room there is in the bar as drawn without them.
                    let (from, to) = free_stretch(&bar.items, width as f32 - 8.0 * scale);
                    let middle = width as f32 / 2.0;
                    assert!((after.0 - (middle - from)).abs() < 1.0);
                    assert!((after.1 - (to - middle)).abs() < 1.0, "{after:?} {to}");
                }
            }
        }
    }

    #[test]
    fn a_timer_on_the_island_leaves_the_bar_undrawn_as_it_counts() {
        let look = |text: &str| {
            vec![ExtraLook {
                extra: Extra::Timer,
                on: true,
                text: Some(text.to_owned()),
            }]
        };
        let untouched = |bar: &MenuBar| {
            let (canvas, _) = bar.canvas.as_ref().unwrap();
            canvas.data().iter().all(|&byte| byte == 0)
        };
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        bar.place(&area(0, 0, 1200, 800));
        bar.set_extras(look("4:59"));
        bar.set_island(false, true, Some((560.0, 640.0)));
        bar.canvas.as_mut().unwrap().0.fill(Color::TRANSPARENT);
        bar.set_extras(look("4:58"));
        bar.set_island(false, true, Some((560.0, 640.0)));
        assert!(untouched(&bar));
        // Back in the bar, it reads as it stands.
        bar.set_island(false, false, None);
        assert!(!untouched(&bar));
        bar.canvas.as_mut().unwrap().0.fill(Color::TRANSPARENT);
        bar.set_extras(look("4:57"));
        assert!(!untouched(&bar));
    }

    #[test]
    fn music_is_known_without_an_item_for_it() {
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        bar.parts.now_playing = false;
        assert!(!bar.music_playing());
        bar.set_now_playing(Some(crate::media::NowPlaying {
            title: "A Song".to_owned(),
            artist: String::new(),
            app: String::new(),
            playing: true,
            art: None,
        }));
        assert!(bar.music_playing() && !bar.playing());
    }

    #[test]
    fn a_screen_unplugged_puts_its_bar_away_until_it_is_back() {
        let main = area(0, 0, 1920, 1080);
        let side = area(-1080, -674, 1080, 1920);
        let mut bars = MenuBars::new(MenuBar::new(HWND::default(), 1.0), BarOrder::default());
        bars.current_mut().app_name = "Notes".to_owned();
        bars.add(MenuBar::extra(HWND::default(), 1.0));
        assert_eq!(bars.bars[1].app_name, "Notes", "a new bar shows the same");

        bars.lay(&[(main, 1.0), (side, 1.5)]);
        assert_eq!(bars.all().count(), 2);
        assert_eq!(bars.bars[1].monitor(), side);
        assert_eq!(bars.bars[1].height(), 42, "at its own screen's scale");
        assert!(bars.bars[1].can_show());

        bars.current = 1;
        bars.lay(&[(main, 1.0)]);
        assert_eq!(bars.all().count(), 1);
        assert_eq!(bars.current, 0);
        assert!(!bars.bars[1].can_show());
        assert!(bars.bars[1].canvas.is_none());

        bars.lay(&[(main, 1.0), (side, 1.0)]);
        assert!(bars.bars[1].can_show());
        assert_eq!(bars.made(), 2);
    }

    #[test]
    fn a_screen_above_doesnt_bring_down_the_bar_of_the_one_below() {
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        bar.monitor = area(0, 0, 1920, 1080);
        bar.set_auto_hide(true);
        settle(&mut bar, 500, 500);
        assert_eq!(bar.shown, 0.0);
        settle(&mut bar, 500, -200);
        assert_eq!(bar.shown, 0.0);
    }

    #[test]
    fn auto_hide_shows_the_bar_only_when_the_pointer_is_at_the_top() {
        let mut bar = MenuBar::new(HWND::default(), 1.0);
        bar.monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        bar.set_auto_hide(true);
        settle(&mut bar, 500, 500);
        assert_eq!(bar.shown, 0.0, "it keeps away, the desktop or an app");
        assert!(bar.needs_steps(), "it keeps watching for the pointer");

        settle(&mut bar, 500, 10);
        assert_eq!(bar.shown, 0.0, "near the top isn't enough");
        settle(&mut bar, 500, 0);
        assert_eq!(bar.shown, 1.0, "the top edge brings it down");
        settle(&mut bar, 900, 20);
        assert_eq!(bar.shown, 1.0, "it stays while the pointer is on it");
        settle(&mut bar, 900, 200);
        assert_eq!(bar.shown, 0.0, "and goes once the pointer leaves");

        bar.open = Some(Item::System);
        settle(&mut bar, 900, 200);
        assert_eq!(bar.shown, 1.0, "an open menu keeps it");
        bar.open = None;

        bar.set_auto_hide(false);
        settle(&mut bar, 900, 200);
        assert_eq!(bar.shown, 1.0, "with hiding off it always shows");
        assert!(!bar.needs_steps());

        bar.set_over_maximized(true);
        settle(&mut bar, 900, 200);
        assert_eq!(bar.shown, 0.0, "a maximized app hides it even so");
        settle(&mut bar, 900, 0);
        assert_eq!(bar.shown, 1.0, "and the top edge still brings it down");
    }
}

#[cfg(test)]
mod cost {
    use super::*;

    #[test]
    fn a_text_is_drawn_once_and_let_go_of_when_it_changes() {
        let mut bar = MenuBar::new(HWND::default(), 1.25);
        bar.clock = "Fri 4 Dec 23:45".to_owned();
        bar.app_name = "Claude".to_owned();
        let mut canvas = Pixmap::new(1920, bar.height() as u32).unwrap();
        bar.paint(&mut canvas);
        let first = canvas.clone();
        let kept = |bar: &MenuBar| {
            let words = bar.words.borrow();
            let of = |w: &Words| (w.text.clone(), Rc::as_ptr(&w.picture));
            words.iter().map(of).collect::<Vec<_>>()
        };
        let before = kept(&bar);
        assert!(before.iter().any(|(text, _)| text == "Claude"));
        bar.paint(&mut canvas);
        assert_eq!(kept(&bar), before);
        assert!(canvas == first, "it looks the same");
        // The clock ticks: its old text is gone, and the others are the same pictures.
        bar.clock = "Fri 4 Dec 23:46".to_owned();
        bar.paint(&mut canvas);
        let after = kept(&bar);
        assert_eq!(after.len(), before.len());
        assert!(after.iter().all(|(text, _)| !text.ends_with("45")));
        assert_eq!(
            after.iter().filter(|w| before.contains(w)).count(),
            before.len() - 1
        );
        // From scratch it looks just the same.
        let ticked = canvas.clone();
        bar.words.get_mut().clear();
        bar.paint(&mut canvas);
        assert!(canvas == ticked);
    }

    /// `cargo test --release menubar::cost::what_a_draw_costs -- --exact --include-ignored --nocapture`
    #[test]
    #[ignore = "times how long the bar takes to paint"]
    fn what_a_draw_costs() {
        let mut bar = MenuBar::new(HWND::default(), 1.25);
        bar.status = Some(Status {
            network: Network::WiFi(90),
            wifi: Some(Some(90)),
            wired: false,
            volume: None,
            headphones: false,
            battery: Some(Battery {
                percent: 50,
                charging: true,
            }),
        });
        bar.clock = "Fri 4 Dec 23:45".to_owned();
        bar.app_name = "Claude".to_owned();
        let size = bar.tray_icon_size();
        let mut icon = Pixmap::new(size, size).unwrap();
        icon.fill(Color::WHITE);
        bar.tray = vec![icon.clone(), icon];
        bar.tray_keys = vec!["tray:a.exe:1".to_owned(), "tray:b.exe:1".to_owned()];
        let mut canvas = Pixmap::new(1920, bar.height() as u32).unwrap();
        for keep in [false, true] {
            let mut worst = 0.0_f64;
            let mut all = 0.0;
            for i in 0..200_u32 {
                if !keep {
                    bar.words.get_mut().clear();
                }
                // Other figures each time, as they are.
                bar.usage = Some(Usage {
                    cpu: (i * 7 % 100) as u8,
                    used: 9_000_000_000 + u64::from(i) * 400_000_000,
                    total: 32_000_000_000,
                    down: u64::from(i) * 9_000,
                    up: u64::from(i) * 3_000,
                });
                let at = std::time::Instant::now();
                bar.paint(&mut canvas);
                let ms = at.elapsed().as_secs_f64() * 1000.0;
                if i > 0 {
                    worst = worst.max(ms);
                    all += ms;
                }
            }
            let kept: usize = bar
                .words
                .get_mut()
                .iter()
                .map(|w| w.picture.data().len())
                .sum();
            println!(
                "texts kept {keep}: {:.2} ms on average, {worst:.2} at worst, {} KB",
                all / 199.0,
                kept / 1024
            );
        }
    }
}
