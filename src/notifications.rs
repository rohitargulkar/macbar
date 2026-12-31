//! Notification Center, hanging from the clock at the right of the main screen: Windows'
//! notifications (see `news`) over widgets (see `widgets`). Edit Widgets, under the widgets,
//! adds, removes and moves them. The pointer or the keyboard work it, as Control Center: Tab
//! and the arrows go from one to the next, and Delete clears a notification. Esc or a click
//! elsewhere closes it.

use std::cell::RefCell;

use tiny_skia::{Color, Paint, Pixmap};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, SWP_SHOWWINDOW, SetForegroundWindow, WA_INACTIVE, WM_ACTIVATE,
    WM_APP, WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::{PCWSTR, w};

use crate::news::{News, Part};
use crate::render::Canvas;
use crate::render::rounded_rect;
use crate::surface::Surface;
use crate::text;
use crate::widgets::{self, Widget, Widgets, default_widgets};

/// Looks at the processor, memory and the drive again while open.
const REFRESH_TIMER: usize = 1;
const REFRESH_MS: u32 = 3000;
/// Draws again as each minute turns, for the clock.
const CLOCK_TIMER: usize = 2;
/// The second look at the processor, soon after the first, which gives its first figure.
const SAMPLE_TIMER: usize = 3;
const SAMPLE_MS: u32 = 700;
/// Reads Windows' notifications again while open, which doesn't tell when there's a new one.
const NEWS_TIMER: usize = 4;
const NEWS_MS: u32 = 5000;
/// Posted to the panel once those are read, if anything is new.
const WM_NEWS: u32 = WM_APP + 1;

/// Sizes in points: the panel, the room between its cards and round them for their shadows,
/// and how far it stays from the screen's edge and the menu bar.
const WIDTH: f32 = widgets::WIDE;
const GAP: f32 = 12.0;
const MARGIN: f32 = 24.0;
const EDGE: f32 = 10.0;
const BELOW: f32 = 8.0;
/// The height of the buttons, and a remove badge's radius.
const BUTTON_H: f32 = 32.0;
const BADGE: f32 = 9.0;
/// The words on the button that starts editing, and the room at their ends.
const EDIT_TEXT: f32 = 12.0;
const EDIT_END: f32 = 15.0;
/// A card's corner radius.
const RADIUS: f32 = crate::design::CARD_RADIUS;

/// What a point on the panel is over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    /// Something on the card of notifications.
    News(Part),
    /// Opens Windows' own calendar.
    Calendar,
    /// The widgets that open what they show.
    System,
    Storage,
    Clock,
    Notes,
    /// The button under the widgets that starts editing.
    Edit,
    /// The buttons that end it, and put the widgets back as they came.
    Done,
    Reset,
    /// A widget's remove badge, and the button that adds a removed one back.
    Remove(Widget),
    Add(Widget),
    /// Says, in the add buttons' place, that there's no room for another widget.
    Full,
}

impl Target {
    /// Whether it's one of the buttons of editing, which are all that answer while editing.
    fn edits(self) -> bool {
        matches!(
            self,
            Target::Done | Target::Reset | Target::Remove(_) | Target::Add(_)
        )
    }
}

/// What a click on `widget` does.
fn opener(widget: Widget) -> Target {
    match widget {
        Widget::System => Target::System,
        Widget::Storage => Target::Storage,
        Widget::Calendar => Target::Calendar,
        Widget::Clock => Target::Clock,
        Widget::Notes => Target::Notes,
    }
}

/// Reads Windows' notifications, for the panel to have them at once when it opens.
pub fn prepare() {
    read_news(HWND::default());
}

/// Has them read again, and the panel at `hwnd` told.
fn read_news(hwnd: HWND) {
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let side = (crate::news::ICON * scale).round() as u32;
    crate::toasts::read(side, hwnd, WM_NEWS);
}

/// A card to draw: where it is, and its corners' radius.
type Card = ([f32; 4], f32);

/// Where everything goes, in the window.
struct Plan {
    /// The card of notifications, if there's one.
    news: Option<[f32; 4]>,
    widgets: Vec<(Widget, [f32; 4])>,
    buttons: Vec<(Target, [f32; 4])>,
    /// From the top of the first card to the bottom of the last.
    height: f32,
}

/// What Notification Center shows.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// The clock widget reads as the menu bar's does.
    pub hour24: bool,
    /// The widgets to show, in order.
    pub order: Widgets,
}

struct State {
    hwnd: HWND,
    scale: f32,
    surface: Option<Surface>,
    position: POINT,
    size: (i32, i32),
    hovered: Option<Target>,
    /// What the keyboard is on, once it's been used.
    keyed: Option<Target>,
    /// What the button went down on: it's clicked only if let go there too.
    pressed: Option<Target>,
    targets: Vec<(Target, [f32; 4])>,
    /// The screen's right edge and the menu bar's bottom, where the panel hangs from.
    anchor: POINT,
    monitor: RECT,
    done: bool,
    /// What to do once the panel is gone.
    after: Option<After>,
    /// Each card, as last drawn, and the glass under each.
    cards: Vec<Card>,
    glasses: Vec<crate::glass::Glass>,
    coming: crate::fade::Coming,
    options: Options,
    stats: widgets::Stats,
    /// The note's first lines.
    note: Vec<String>,
    /// The processor's times at the last look.
    cpu_before: Option<widgets::CpuTimes>,
    /// Where each widget shown is, in the window, as last drawn.
    placed: Vec<(Widget, [f32; 4])>,
    /// Windows' notifications, over the widgets; put away while those are edited.
    news: News,
    /// The panel as last drawn, over glass: scrolling the notifications draws only their card
    /// anew.
    drawn: Option<Pixmap>,
    /// The widgets are being added, removed and moved.
    editing: bool,
    /// The widget being dragged to another place.
    moving: Option<Widget>,
    /// The widget it last changed places with, until the pointer is off it: without this
    /// they would swap back and forth.
    swapped: Option<Widget>,
}

impl State {
    /// How tall `widget` is now, in points.
    fn tall(&self, widget: Widget) -> f32 {
        let now = today();
        let first = first_weekday(now.wDay, now.wDayOfWeek);
        let weeks = widgets::weeks(days_in(now.wYear, now.wMonth), first);
        widget.height(weeks, self.note.len())
    }

    /// How tall the card of notifications is: as tall as it would like, as far as the widgets
    /// and Edit Widgets leave room, but never so low that nothing can be read on it.
    fn news_height(&self) -> f32 {
        let wants = match self.editing {
            true => 0.0,
            false => self.news.wants(self.scale),
        };
        if wants <= 0.0 {
            return 0.0;
        }
        let all = (self.monitor.bottom - self.anchor.y) as f32 - self.px(2.0 * BELOW);
        let gap = self.px(GAP).round();
        let widgets = self.rows(self.options.order.shown(), 0.0).1 - self.px(MARGIN);
        let left = all - widgets - gap - self.px(BUTTON_H).round() - gap;
        wants.min(left.max(self.px(crate::news::LEAST)).floor())
    }

    /// Where `shown` go, as many of them as the screen has room for with the top `taken` by
    /// something else: a row for each, but for two small ones after another, which share one.
    /// Also returns where the next would start.
    fn rows(&self, shown: &[Widget], taken: f32) -> (Vec<(Widget, [f32; 4])>, f32) {
        let m = self.px(MARGIN);
        let at = |v: f32| self.px(v).round();
        // The buttons under them need room too: Edit Widgets, and while editing two rows,
        // which are left free otherwise as well, so that none drops out of sight then.
        let buttons = if taken > 0.0 { 1.0 } else { 2.0 };
        let room = (self.monitor.bottom - self.anchor.y) as f32
            - self.px(2.0 * BELOW)
            - buttons * self.px(BUTTON_H + GAP);
        let mut placed: Vec<(Widget, [f32; 4])> = Vec::new();
        let mut top = m + taken;
        let mut left = shown;
        while let [widget, rest @ ..] = left {
            let mut tall = at(self.tall(*widget));
            // A long note shows fewer of its lines, rather than not at all.
            let over = (top + tall - m - room) / self.scale;
            if *widget == Widget::Notes && over > 0.0 {
                let lines = widgets::lines_in(self.tall(*widget) - over);
                tall = at(widget.height(0, lines.min(self.note.len())));
            }
            // One always shows, however small the screen.
            if !placed.is_empty() && top + tall - m > room {
                break;
            }
            match rest {
                [beside, rest @ ..] if widget.is_small() && beside.is_small() => {
                    let half = at(widgets::HALF);
                    let right = m + at(WIDTH) - half;
                    placed.push((*widget, [m, top, half, tall]));
                    placed.push((*beside, [right, top, half, tall]));
                    left = rest;
                }
                rest => {
                    placed.push((*widget, [m, top, at(WIDTH), tall]));
                    left = rest;
                }
            }
            top += tall + at(GAP);
        }
        (placed, top)
    }

    /// Where the widgets and the buttons under them go: while editing those that can be added
    /// and Reset and Done, otherwise Edit Widgets.
    fn plan(&self) -> Plan {
        let m = self.px(MARGIN);
        let gap = self.px(GAP).round();
        let (wide, button) = (self.px(WIDTH).round(), self.px(BUTTON_H).round());
        let half = self.px(widgets::HALF).round();
        let across = |i: usize| m + (i % 2) as f32 * (wide - half);
        let shown = self.options.order.shown();
        let news = self.news_height();
        let taken = if news > 0.0 { news + gap } else { 0.0 };
        let (placed, mut top) = self.rows(shown, taken);
        let mut plan = Plan {
            news: (news > 0.0).then_some([m, m, wide, news]),
            widgets: placed,
            buttons: Vec::new(),
            height: 0.0,
        };
        if self.editing {
            // Those there's room for; without any, it says so, as it does where one that's
            // shown has none.
            let mut hidden = self.options.order.hidden();
            let some = !hidden.is_empty() || plan.widgets.len() < shown.len();
            hidden.retain(|&widget| {
                let with: Vec<Widget> = shown.iter().copied().chain([widget]).collect();
                self.rows(&with, 0.0).0.len() == with.len()
            });
            if some && hidden.is_empty() {
                plan.buttons.push((Target::Full, [m, top, wide, button]));
                top += button + gap;
            }
            for pair in hidden.chunks(2) {
                for (i, &widget) in pair.iter().enumerate() {
                    let area = [across(i), top, half, button];
                    plan.buttons.push((Target::Add(widget), area));
                }
                top += button + gap;
            }
            for (i, target) in [Target::Reset, Target::Done].into_iter().enumerate() {
                plan.buttons.push((target, [across(i), top, half, button]));
            }
            top += button + gap;
        } else {
            let style = self.style(EDIT_TEXT, false);
            let words = "Edit Widgets";
            let narrow = text::place(words, words.len(), &style) + 2.0 * self.px(EDIT_END);
            let left = (m + (wide - narrow) / 2.0).round();
            plan.buttons
                .push((Target::Edit, [left, top, narrow.round(), button]));
            top += button + gap;
        }
        plan.height = (top - gap - m).max(0.0);
        plan
    }

    /// The panel's height.
    fn height(&self) -> f32 {
        self.plan().height
    }

    /// The widget under `(x, y)`.
    fn widget_at(&self, x: i32, y: i32) -> Option<Widget> {
        let (x, y) = (x as f32, y as f32);
        self.placed
            .iter()
            .find(|(_, [l, t, w, h])| x >= *l && x < l + w && y >= *t && y < t + h)
            .map(|(widget, _)| *widget)
    }

    /// Takes hold of the widget under `(x, y)`, to move it.
    fn start_moving(&mut self, x: i32, y: i32) {
        self.moving = self.widget_at(x, y);
        self.swapped = None;
    }

    /// Moves the held widget to the place under `(x, y)`; below them all, to the last place
    /// shown. Returns whether anything moved.
    fn move_over(&mut self, x: i32, y: i32) -> bool {
        let Some(moving) = self.moving else {
            return false;
        };
        let before = self.options.order;
        match self.widget_at(x, y) {
            Some(over) if over == moving => self.swapped = None,
            Some(over) if self.swapped != Some(over) => {
                self.options.order.move_to(moving, over);
                self.swapped = Some(over);
            }
            Some(_) => {}
            None => {
                let bottom = self
                    .placed
                    .iter()
                    .map(|(_, a)| a[1] + a[3])
                    .fold(0.0, f32::max);
                // The last one in view, not the last there is: on a short screen the end of
                // the list is past what fits, and the widget would drop out of sight.
                if y as f32 >= bottom
                    && let Some(&(last, _)) = self.placed.last()
                {
                    self.options.order.move_to(moving, last);
                }
            }
        }
        // Where it is now the ones before it may take all the room: then it goes before them,
        // so that it stays in sight.
        loop {
            let shown = self.options.order.shown();
            let seen = self.rows(shown, 0.0).0.iter().any(|(w, _)| *w == moving);
            let at = shown.iter().position(|&w| w == moving).unwrap_or(0);
            let Some(earlier) = at.checked_sub(1).filter(|_| !seen) else {
                break;
            };
            let earlier = shown[earlier];
            self.options.order.move_to(moving, earlier);
        }
        self.options.order != before
    }

    /// Starts or ends editing.
    fn set_editing(&mut self, editing: bool) {
        self.editing = editing;
        self.moving = None;
        self.hovered = None;
        let button = if editing { Target::Done } else { Target::Edit };
        self.keyed = self.keyed.map(|_| button);
    }

    /// What the keyboard goes to, in order: all that answers now.
    fn stops(&self) -> Vec<Target> {
        let plan = self.plan();
        let widgets = plan.widgets.iter().map(|&(widget, _)| match self.editing {
            true => Target::Remove(widget),
            false => opener(widget),
        });
        let buttons = plan.buttons.iter().map(|&(target, _)| target);
        let news = match plan.news {
            Some(_) => self.news.stops(self.scale),
            None => Vec::new(),
        };
        news.into_iter()
            .map(Target::News)
            .chain(widgets)
            .chain(buttons)
            .filter(|&target| target != Target::Full)
            .collect()
    }

    /// Has the keyboard's next stop after the one it's on, or the one before that.
    fn step(&mut self, on: bool) {
        // There's always a button.
        let stops = self.stops();
        let n = stops.len();
        let at = self.keyed.and_then(|k| stops.iter().position(|&t| t == k));
        let next = match (at, on) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.keyed = Some(stops[next]);
        self.news.left();
        if let Target::News(part) = stops[next] {
            let tall = self.news_height();
            self.news.reveal(part, tall, self.scale);
        }
    }

    /// Does what the keyboard is on, `target`. A widget taken out or put back leaves it on the
    /// next of the same kind.
    fn press_key(&mut self, target: Target) {
        let alike = |state: &Self| -> Vec<Target> {
            let kind = std::mem::discriminant(&target);
            let mut stops = state.stops();
            stops.retain(|stop| std::mem::discriminant(stop) == kind);
            stops
        };
        let at = alike(self).iter().position(|&stop| stop == target);
        self.click(target);
        if self.editing && !self.stops().contains(&self.keyed.unwrap_or(target)) {
            let left = alike(self);
            let next = left.get(at.unwrap_or_default()).or(left.last());
            self.keyed = Some(next.copied().unwrap_or(Target::Done));
        }
    }

    /// Clears the notification the keyboard is on, and goes to the next. Returns whether it's
    /// on one.
    fn clear_keyed(&mut self) -> bool {
        let Some(Target::News(Part::Open(id) | Part::More(id))) = self.keyed else {
            return false;
        };
        let on = |state: &Self| -> Vec<Target> {
            let mut stops = state.stops();
            stops.retain(|stop| matches!(stop, Target::News(Part::Open(_))));
            stops
        };
        let open = Target::News(Part::Open(id));
        let at = on(self).iter().position(|&stop| stop == open);
        self.click(Target::News(Part::Clear(id)));
        let left = on(self);
        let next = left.get(at.unwrap_or_default()).or(left.last()).copied();
        self.keyed = next.or(self.stops().first().copied());
        if let Some(Target::News(part)) = self.keyed {
            let tall = self.news_height();
            self.news.reveal(part, tall, self.scale);
        }
        true
    }

    /// Does what `key` asks of the panel. Returns whether that's anything.
    fn key(&mut self, key: u16, shift: bool) -> bool {
        match (key, self.keyed) {
            (k, _) if k == VK_TAB.0 => self.step(!shift),
            (k, _) if k == VK_DOWN.0 || k == VK_RIGHT.0 => self.step(true),
            (k, _) if k == VK_UP.0 || k == VK_LEFT.0 => self.step(false),
            (k, _) if k == VK_DELETE.0 || k == VK_BACK.0 => return self.clear_keyed(),
            (k, Some(target)) if k == VK_RETURN.0 || k == VK_SPACE.0 => self.press_key(target),
            _ => return false,
        }
        true
    }

    /// Does what a click on `target` does: for editing's buttons here, and for a widget or
    /// the calendar once the panel is put away.
    fn click(&mut self, target: Target) {
        let after = match target {
            Target::Full => return,
            Target::News(part) => match self.press_news(part) {
                Some(after) => after,
                None => return,
            },
            Target::Edit => return self.set_editing(true),
            Target::Done => return self.set_editing(false),
            Target::Reset => return self.options.order = default_widgets(),
            Target::Remove(widget) => return self.options.order.remove(widget),
            Target::Add(widget) => return self.options.order.add(widget),
            Target::Calendar => After::WindowsPanel,
            Target::System => After::Run(w!("taskmgr.exe")),
            Target::Storage => After::Run(w!("ms-settings:storagesense")),
            Target::Clock => After::Run(w!("ms-settings:dateandtime")),
            Target::Notes => After::Note,
        };
        self.after = Some(after);
        self.done = true;
    }

    /// Does what a click on `part` of the notifications does. Returns what's to be done once
    /// the panel is gone, if it's to go.
    fn press_news(&mut self, part: Part) -> Option<After> {
        let mut gone = self.news.press(part);
        let after = match part {
            Part::Allow => Some(After::Run(w!("ms-settings:privacy-notifications"))),
            Part::Open(id) => {
                let app = self.news.app(id).unwrap_or_default();
                match crate::toasts::opens(&app) {
                    // As in Windows, one that has been opened is done with.
                    Some(target) => {
                        gone.push(id);
                        Some(After::App(target))
                    }
                    None => Some(After::WindowsPanel),
                }
            }
            _ => None,
        };
        if !gone.is_empty() {
            crate::toasts::clear(gone);
            self.news.show(crate::toasts::latest());
        }
        after
    }

    /// Takes another look at the processor, memory, the drive and the note.
    fn sample(&mut self) {
        let now = widgets::cpu_times();
        if let (Some(before), Some(now)) = (self.cpu_before, now) {
            self.stats.cpu = widgets::busy(before, now).or(self.stats.cpu);
        }
        self.cpu_before = now;
        self.stats.read();
        self.note = widgets::read_note();
    }
}

enum After {
    /// The app the Start menu names so.
    App(String),
    Run(PCWSTR),
    WindowsPanel,
    /// The note, in Notepad.
    Note,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Shows Notification Center hanging below the menu bar at the right of the screen around
/// `anchor`, until it's put away. Runs its own loop, so nothing may be borrowed.
/// Returns whether something was opened from it, and which widgets it has then.
pub fn show(anchor: POINT, options: Options) -> (bool, Widgets) {
    let mut order = options.order;
    if STATE.with_borrow(|s| s.is_some()) {
        return (false, order);
    }
    register_class();
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let Ok(hwnd) = crate::win::popup(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        w!("MacbarNotifications"),
        w!("Notification Center"),
    ) else {
        return (false, order);
    };
    let monitor = crate::shell::screen_at(anchor).work;
    let mut state = State {
        hwnd,
        scale,
        surface: None,
        position: POINT::default(),
        size: (0, 0),
        hovered: None,
        keyed: None,
        pressed: None,
        targets: Vec::new(),
        anchor,
        monitor,
        done: false,
        after: None,
        cards: Vec::new(),
        glasses: Vec::new(),
        coming: Default::default(),
        options,
        stats: widgets::Stats::default(),
        note: Vec::new(),
        cpu_before: None,
        placed: Vec::new(),
        editing: false,
        moving: None,
        swapped: None,
        news: News::default(),
        drawn: None,
    };
    // As they were last read; what's new since comes a moment later.
    state.news.show(crate::toasts::latest());
    read_news(hwnd);
    state.sample();
    state.coming.start(hwnd);
    state.draw();
    crate::win::raise(hwnd, SWP_SHOWWINDOW);
    for glass in &state.glasses {
        glass.restack(hwnd);
    }
    STATE.with_borrow_mut(|s| *s = Some(state));
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        // Every click comes here, so one outside the panel puts it away.
        SetCapture(hwnd);
        crate::win::start_timer(hwnd, CLOCK_TIMER, ms_to_next_minute());
    }
    crate::win::start_timer(hwnd, SAMPLE_TIMER, SAMPLE_MS);
    crate::win::start_timer(hwnd, REFRESH_TIMER, REFRESH_MS);
    crate::win::start_timer(hwnd, NEWS_TIMER, NEWS_MS);
    loop {
        if STATE.with_borrow(|s| s.as_ref().is_none_or(|s| s.done)) {
            break;
        }
        if !crate::win::pump() {
            break;
        }
    }
    let state = STATE.with_borrow_mut(|s| s.take());
    let after = state.and_then(|s| {
        order = s.options.order;
        let from = s.coming.opacity();
        crate::fade::away(s.surface, s.position, s.glasses, from);
        s.after
    });
    unsafe {
        let _ = ReleaseCapture();
        let _ = DestroyWindow(hwnd);
    }
    match after {
        Some(After::WindowsPanel) => crate::shell::press_win_key(b'N'),
        Some(After::Run(target)) => crate::shell::open(target),
        Some(After::Note) => open_note(),
        Some(After::App(target)) => open_app(&target),
        None => return (false, order),
    }
    (true, order)
}

/// Brings the app that `target` starts to the front, or starts it. One the Start menu doesn't
/// have can only be opened from Windows' own list.
fn open_app(target: &str) {
    let app = crate::apps::App::from_start("", target);
    let mut windows = crate::running::taskbar_windows(true);
    windows.retain(|window| app.owns(window));
    let windows: Vec<HWND> = windows.iter().map(|window| window.hwnd).collect();
    if !windows.is_empty() {
        crate::running::activate_app(&windows);
    } else if app.shell_item().is_some() {
        app.launch();
    } else {
        crate::shell::press_win_key(b'N');
    }
}

/// Opens the note in Notepad, making an empty one first where there's none.
fn open_note() {
    let Some(path) = widgets::note_path() else {
        return;
    };
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path);
    crate::shell::edit_in_notepad(&path);
}

/// The date and time now.
fn today() -> SYSTEMTIME {
    // Tests can have another day.
    #[cfg(test)]
    if let Some(day) = tests::TODAY.get() {
        return day;
    }
    unsafe { GetLocalTime() }
}

fn ms_to_next_minute() -> u32 {
    let now = unsafe { GetLocalTime() };
    let gone = u32::from(now.wSecond) * 1000 + u32::from(now.wMilliseconds);
    60_020 - gone.min(59_999)
}

/// Days in `month` of `year`.
fn days_in(year: u16, month: u16) -> u16 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// The weekday (0 Sunday) of the 1st, given today's day of the month and weekday.
fn first_weekday(day: u16, weekday: u16) -> u16 {
    ((weekday as i32 - (day as i32 - 1)).rem_euclid(7)) as u16
}

impl State {
    fn px(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn style(&self, size: f32, bold: bool) -> text::Style {
        text::Style {
            size: size * self.scale,
            bold,
        }
    }

    fn draw(&mut self) {
        let height = self.height();
        let m = self.px(MARGIN);
        let width = self.px(WIDTH);
        let (sw, sh) = ((width + 2.0 * m) as u32, (height + 2.0 * m) as u32);
        if self.surface.as_ref().map(Surface::size) != Some((sw, sh)) {
            self.surface = Surface::new(sw, sh);
        }
        self.size = (sw as i32, sh as i32);
        self.position = POINT {
            x: self.monitor.right - self.px(EDGE).round() as i32 - sw as i32 + m as i32,
            y: self.anchor.y + self.px(BELOW).round() as i32 - m as i32,
        };
        let Some(canvas) = self.paint(sw, sh) else {
            return;
        };
        if let Some(surface) = &self.surface {
            surface.present_faded(self.hwnd, &canvas, self.position, self.coming.alpha());
        }
        // Without glass the card's shadow and edge would have to be drawn anew as well.
        self.drawn = crate::glass::on().then_some(canvas);
        // A glass under each card; those left over hide.
        while self.glasses.len() < self.cards.len() {
            self.glasses
                .push(crate::glass::Glass::new(crate::glass::CARD));
        }
        for (i, glass) in self.glasses.iter_mut().enumerate() {
            match self.cards.get(i) {
                Some(&([left, top, width, height], radius)) => {
                    let bar = crate::glass::Bar {
                        left,
                        top,
                        width,
                        height,
                        radius,
                    };
                    glass.sync_panel(self.hwnd, self.position, (sw, sh), bar);
                    glass.fade(self.coming.opacity());
                }
                None => glass.hide(),
            }
        }
    }

    /// Draws the card of notifications anew and leaves the rest as it is, which takes a third of
    /// the time.
    fn draw_news(&mut self) {
        match self.repaint_news() {
            Some(canvas) => {
                if let Some(surface) = &self.surface {
                    let alpha = self.coming.alpha();
                    surface.present_faded(self.hwnd, &canvas, self.position, alpha);
                }
                self.drawn = Some(canvas);
            }
            None => self.draw(),
        }
    }

    /// The panel as last drawn with the card of notifications as it is now. None where it has
    /// to be drawn whole.
    fn repaint_news(&mut self) -> Option<Pixmap> {
        let area = self.plan().news?;
        let mut canvas = self.drawn.take()?;
        let [x, y, w, h] = area;
        let rect = tiny_skia::Rect::from_xywh(x, y, w, h)?;
        let clear = Paint {
            blend_mode: tiny_skia::BlendMode::Clear,
            anti_alias: false,
            ..Paint::default()
        };
        canvas.fill_rect(rect, &clear, tiny_skia::Transform::identity(), None);
        let r = RADIUS * self.scale;
        let bare = crate::theme::ink(1);
        crate::render::fill_rounded(&mut canvas, x, y, w, h, r, bare);
        self.targets.retain(|(t, _)| !matches!(t, Target::News(_)));
        let found = self.paint_news(&mut canvas, area);
        self.targets.splice(0..0, found);
        Some(canvas)
    }

    /// Draws what's on the card of notifications, at `area`. Returns what can be pressed.
    fn paint_news(&mut self, canvas: &mut Pixmap, area: [f32; 4]) -> Vec<(Target, [f32; 4])> {
        let part = |target| match target {
            Some(Target::News(part)) => Some(part),
            _ => None,
        };
        let on = (part(self.hovered), part(self.keyed));
        let found = self.news.draw(canvas, area, self.scale, on).into_iter();
        found
            .map(|(part, area)| (Target::News(part), area))
            .collect()
    }

    fn paint(&mut self, sw: u32, sh: u32) -> Option<Pixmap> {
        let mut canvas = Pixmap::new(sw, sh)?;
        let s = self.scale;
        self.targets.clear();
        // Over glass, which draws each card's shadow, background and edge, a card is only
        // kept clickable, and lit a little while the pointer is on it.
        let glass = crate::glass::on();
        let cards = RefCell::new(Vec::new());
        let card = |canvas: &mut Pixmap, [x, y, w, h]: [f32; 4], radius: f32, lit: bool| {
            let mut paint = Paint::default();
            if glass {
                cards.borrow_mut().push(([x, y, w, h], radius));
                if let Some(shape) = rounded_rect(x, y, w, h, radius) {
                    paint.set_color(if lit {
                        crate::theme::hover()
                    } else {
                        crate::theme::ink(1)
                    });
                    canvas.fill_shape(&shape, &paint);
                }
                return;
            }
            crate::render::shadow(
                canvas,
                x,
                y,
                w,
                h,
                radius,
                crate::render::Shadow {
                    steps: 6,
                    spread: 1.5 * s,
                    drop: 3.0 * s,
                    alpha: 9,
                },
            );
            if let Some(shape) = rounded_rect(x, y, w, h, radius) {
                paint.set_color(crate::theme::sheet());
                canvas.fill_shape(&shape, &paint);
                if lit {
                    paint.set_color(crate::theme::hover());
                    canvas.fill_shape(&shape, &paint);
                }
                crate::render::edge(canvas, &shape, 36);
                let share = crate::player::OWN_EDGE;
                crate::design::lit_edge(canvas, &shape, (x, y, w, h), s, share);
            }
        };

        let today = today();
        let (year, month, day, weekday) = (today.wYear, today.wMonth, today.wDay, today.wDayOfWeek);

        let names = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let month_name = names.get(month as usize - 1).copied().unwrap_or("");
        let month_name = format!("{month_name} {year}");

        let plan = self.plan();
        if let Some(area) = plan.news {
            card(&mut canvas, area, RADIUS * s, false);
            let found = self.paint_news(&mut canvas, area);
            self.targets.extend(found);
        }
        for &(widget, area) in &plan.widgets {
            let [x, top, wide, tall] = area;
            let target = opener(widget);
            let lit = if self.editing {
                self.moving == Some(widget)
            } else {
                self.hovered == Some(target)
            };
            card(&mut canvas, area, RADIUS * s, lit);
            self.targets.push((target, area));
            match widget {
                Widget::System => widgets::system(&mut canvas, (x, top, wide), s, &self.stats),
                Widget::Storage => widgets::storage(&mut canvas, (x, top, wide), s, &self.stats),
                Widget::Clock => {
                    let (time, day) = crate::menubar::time_and_day(self.options.hour24);
                    widgets::clock(&mut canvas, x, top, s, &time, &day);
                }
                Widget::Notes => {
                    let lines = widgets::lines_in(tall / s).min(self.note.len());
                    widgets::notes(&mut canvas, x, top, s, &self.note[..lines]);
                }
                Widget::Calendar => {
                    let days = (days_in(year, month), first_weekday(day, weekday), day);
                    widgets::calendar(&mut canvas, (x, top), s, &month_name, days);
                }
            }
        }
        for &(target, area) in &plan.buttons {
            let [x, top, w, h] = area;
            card(&mut canvas, area, h / 2.0, self.hovered == Some(target));
            self.targets.push((target, area));
            let primary = target == Target::Done;
            if primary {
                let fill = if self.hovered == Some(target) {
                    crate::theme::accent_hover(255)
                } else {
                    crate::theme::accent_row(255)
                };
                crate::design::piece(&mut canvas, area.into(), h / 2.0, fill);
            }
            let words = match target {
                Target::Edit => "Edit Widgets".to_owned(),
                Target::Done => "Done".to_owned(),
                Target::Reset => "Reset".to_owned(),
                Target::Add(widget) => format!("+  {}", widget.name()),
                Target::Full => "Remove a widget to make room".to_owned(),
                _ => continue,
            };
            let (size, bold, opacity) = match target {
                Target::Edit => (EDIT_TEXT, false, crate::theme::faint()),
                _ => (12.0, true, 1.0),
            };
            if let Some((glyphs, used)) = text::render(&words, &self.style(size, bold), w as u32) {
                crate::render::blit_text_on(
                    &mut canvas,
                    &glyphs,
                    (x + (w - used as f32) / 2.0).round(),
                    (top + (h - glyphs.height() as f32) / 2.0 - 0.7 * s).round(),
                    opacity,
                    primary,
                );
            }
        }
        if self.editing {
            for (i, &(widget, [x, top, ..])) in plan.widgets.iter().enumerate() {
                let r = BADGE * s;
                let (cx, cy) = (x + r / 2.0, top + r / 2.0);
                let target = Target::Remove(widget);
                // A little past the badge, so it's easy to press, and found before the
                // widget it sits on.
                let reach = r + 3.0 * s;
                let area = [cx - reach, cy - reach, 2.0 * reach, 2.0 * reach];
                self.targets.insert(i, (target, area));
                badge(&mut canvas, cx, cy, s, self.hovered == Some(target));
                if self.keyed == Some(target) {
                    let disc = (cx - r, cy - r, 2.0 * r, 2.0 * r);
                    crate::design::focus_ring(&mut canvas, disc, r, s);
                }
            }
        }
        // Badges have their ring already; everything else is a card.
        let widgets = plan.widgets.iter().map(|&(w, area)| (opener(w), area));
        let ringed = widgets
            .chain(plan.buttons.iter().copied())
            .find(|&(target, _)| self.keyed == Some(target));
        if let Some((_, [x, y, w, h])) = ringed {
            let r = (RADIUS * s).min(h / 2.0);
            crate::design::focus_ring(&mut canvas, (x, y, w, h), r, s);
        }
        self.placed = plan.widgets;
        self.cards = cards.into_inner();
        Some(canvas)
    }

    fn target_at(&self, x: i32, y: i32) -> Option<Target> {
        let (x, y) = (x as f32, y as f32);
        self.targets
            .iter()
            .filter(|(target, _)| !self.editing || target.edits())
            .find(|(_, [l, t, w, h])| x >= *l && x < l + w && y >= *t && y < t + h)
            .map(|(target, _)| *target)
    }

    /// A turn of the wheel with the pointer at `(x, y)`: over the notifications they scroll.
    fn wheel(&mut self, delta: i32, x: i32, y: i32) {
        let Some([left, top, wide, tall]) = self.plan().news else {
            return;
        };
        let (fx, fy) = (x as f32, y as f32);
        if fx < left || fx >= left + wide || fy < top || fy >= top + tall {
            return;
        }
        if self.news.wheel(delta, tall, self.scale) {
            // What's under the pointer now is only known once it's drawn.
            self.hovered = None;
            self.draw_news();
            self.hovered = self.target_at(x, y);
            if self.hovered.is_some() {
                self.draw_news();
            }
        }
    }

    /// Whether window point `(x, y)` is on one of the cards.
    fn inside(&self, x: i32, y: i32) -> bool {
        let m = self.px(MARGIN) as i32;
        x >= m && x < self.size.0 - m && y >= m && y < self.size.1 - m
    }
}

/// The grey disc with a minus on it that removes a widget.
fn badge(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, lit: bool) {
    let grey = if lit { 232 } else { 190 };
    let disc = Color::from_rgba8(grey, grey, grey + 6, 255);
    crate::render::circle(canvas, cx, cy, BADGE * s, disc);
    let minus = Color::from_rgba8(40, 40, 44, 255);
    crate::render::fill_rounded(canvas, cx - 4.5 * s, cy - s, 9.0 * s, 2.0 * s, s, minus);
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn notifications_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let point = || crate::win::point(lparam);
    match message {
        WM_TIMER if wparam.0 == SAMPLE_TIMER => {
            crate::win::stop_timer(hwnd, SAMPLE_TIMER);
            with(|s| {
                s.sample();
                s.draw();
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CLOCK_TIMER => {
            crate::win::start_timer(hwnd, CLOCK_TIMER, ms_to_next_minute());
            with(|s| {
                // Both the clock and how long ago a notification came.
                s.draw();
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REFRESH_TIMER => {
            with(|s| {
                s.sample();
                s.draw();
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == NEWS_TIMER => {
            read_news(hwnd);
            LRESULT(0)
        }
        WM_NEWS => {
            with(|s| {
                s.news.show(crate::toasts::latest());
                s.draw();
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // The wheel's position comes in screen pixels.
            let (x, y) = point();
            with(|s| s.wheel(delta, x - s.position.x, y - s.position.y));
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => {
            with(|s| {
                if s.editing {
                    s.set_editing(false);
                    s.draw();
                } else {
                    s.done = true;
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            // Held down, these would go on taking widgets out.
            let held = lparam.0 & (1 << 30) != 0;
            if held && [VK_RETURN.0, VK_SPACE.0].contains(&key) {
                return LRESULT(0);
            }
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
            let done = with(|s| {
                let done = s.key(key, shift);
                if done && !s.done {
                    s.draw();
                }
                done
            });
            if done != Some(true) {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point();
            with(|s| {
                if s.moving.is_some() {
                    if s.move_over(x, y) {
                        s.draw();
                    }
                    return;
                }
                let hovered = s.target_at(x, y);
                if hovered != s.hovered {
                    if s.hovered == Some(Target::News(Part::ClearAll)) {
                        s.news.left();
                    }
                    let within = |target| matches!(target, None | Some(Target::News(_)));
                    let news = within(s.hovered) && within(hovered);
                    s.hovered = hovered;
                    if news {
                        s.draw_news();
                    } else {
                        s.draw();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = point();
            // A click outside the cards puts the panel away; it was captured, so it came here.
            with(|s| {
                if message == WM_LBUTTONDOWN {
                    s.pressed = s.target_at(x, y);
                    // The ring goes: the pointer is in use now.
                    if s.keyed.take().is_some() {
                        s.draw();
                    }
                }
                // A badge reaches a little past its card, so a press there counts too.
                if !s.inside(x, y) && s.target_at(x, y).is_none() {
                    if message == WM_LBUTTONDOWN {
                        crate::win::pressed_outside(crate::win::cursor());
                    }
                    s.done = true;
                } else if s.editing && message == WM_LBUTTONDOWN && s.target_at(x, y).is_none() {
                    s.start_moving(x, y);
                    s.draw();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point();
            with(|s| {
                let pressed = s.pressed.take();
                if s.moving.take().is_some() {
                    s.draw();
                    return;
                }
                if let Some(target) = s.target_at(x, y)
                    && pressed == Some(target)
                {
                    s.click(target);
                    if !s.done {
                        s.draw();
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == crate::fade::TIMER => {
            with(|s| {
                s.coming
                    .step(hwnd, s.surface.as_ref(), s.position, &s.glasses);
            });
            LRESULT(0)
        }
        // Another window took the mouse (a menu, or Windows itself): put the panel away.
        WM_CAPTURECHANGED if lparam.0 != hwnd.0 as isize => {
            with(|s| s.done = true);
            LRESULT(0)
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            with(|s| s.done = true);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn register_class() {
    crate::win::register(crate::win::class(
        w!("MacbarNotifications"),
        notifications_proc,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrangement::Item;

    thread_local! {
        /// The day it is, for a test that needs a month of its own.
        pub static TODAY: std::cell::Cell<Option<SYSTEMTIME>> =
            const { std::cell::Cell::new(None) };
    }

    /// Has it be day `day` of `month` in `year`, which falls on `weekday` (0 Sunday).
    fn set_day(year: u16, month: u16, day: u16, weekday: u16) {
        TODAY.set(Some(SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDay: day,
            wDayOfWeek: weekday,
            ..Default::default()
        }));
    }

    fn panel() -> State {
        State {
            hwnd: HWND::default(),
            scale: 1.0,
            surface: None,
            position: POINT::default(),
            size: (0, 0),
            hovered: None,
            keyed: None,
            pressed: None,
            targets: Vec::new(),
            anchor: POINT { x: 1900, y: 28 },
            monitor: RECT {
                left: 0,
                top: 28,
                right: 1920,
                bottom: 1080,
            },
            done: false,
            after: None,
            cards: Vec::new(),
            glasses: Vec::new(),
            coming: Default::default(),
            options: Options {
                hour24: true,
                order: default_widgets(),
            },
            stats: widgets::Stats::default(),
            note: Vec::new(),
            cpu_before: None,
            placed: Vec::new(),
            editing: false,
            moving: None,
            swapped: None,
            news: News::default(),
            drawn: None,
        }
    }

    /// Draws the panel, which also finds where everything is.
    fn painted(state: &mut State) -> Pixmap {
        let m = 2.0 * state.px(MARGIN);
        let (width, height) = (state.px(WIDTH) + m, state.height() + m);
        state.size = (width as i32, height as i32);
        state.paint(width as u32, height as u32).unwrap()
    }

    fn middle(state: &State, wanted: Target) -> (i32, i32) {
        let found = state.targets.iter().find(|(target, _)| *target == wanted);
        let [x, y, w, h] = found.unwrap().1;
        ((x + w / 2.0) as i32, (y + h / 2.0) as i32)
    }

    #[test]
    fn editing_removes_adds_and_moves_widgets() {
        let mut state = panel();
        painted(&mut state);
        let bare = state.height();
        let (x, y) = middle(&state, Target::Edit);
        assert_eq!(state.target_at(x, y), Some(Target::Edit));
        state.click(Target::Edit);
        painted(&mut state);
        // Widgets don't open anything while editing; their badges answer.
        let (x, y) = middle(&state, Target::Storage);
        assert_eq!(state.target_at(x, y), None);
        assert_eq!(state.widget_at(x, y), Some(Widget::Storage));
        let (x, y) = middle(&state, Target::Remove(Widget::Storage));
        assert_eq!(state.target_at(x, y), Some(Target::Remove(Widget::Storage)));
        state.click(Target::Remove(Widget::Storage));
        painted(&mut state);
        assert_eq!(state.placed.len(), 3);
        assert_eq!(
            state.options.order.hidden(),
            [Widget::Storage, Widget::Notes]
        );
        state.click(Target::Add(Widget::Storage));
        painted(&mut state);
        assert_eq!(state.options.order.shown().last(), Some(&Widget::Storage));
        // The clock, dragged onto the system widget, takes its place.
        let from = middle(&state, Target::Clock);
        let to = middle(&state, Target::System);
        state.start_moving(from.0, from.1);
        assert!(state.move_over(to.0, to.1));
        painted(&mut state);
        assert!(!state.move_over(to.0, to.1), "it doesn't swap back");
        assert_eq!(state.options.order.shown()[0], Widget::Clock);
        state.moving = None;
        state.click(Target::Reset);
        assert_eq!(state.options.order, default_widgets());
        state.click(Target::Done);
        painted(&mut state);
        assert_eq!(state.height(), bare);
        assert!(!state.done);
    }

    #[test]
    fn a_widget_dragged_below_the_rest_stays_in_view_on_a_short_screen() {
        let mut state = panel();
        // Room for two rows of widgets, and more widgets than fit.
        state.monitor.bottom = 560;
        state.options.order = Widgets::of(Widget::ALL);
        state.click(Target::Edit);
        painted(&mut state);
        assert!(state.options.order.shown().len() > state.placed.len());
        let (first, [left, top, side, _]) = state.placed[0];
        state.start_moving((left + side / 2.0) as i32, (top + side / 2.0) as i32);
        let below = state
            .placed
            .iter()
            .map(|(_, a)| a[1] + a[3])
            .fold(0.0, f32::max);
        assert!(state.move_over(left as i32, below as i32 + 4));
        painted(&mut state);
        assert!(
            state.placed.iter().any(|(widget, _)| *widget == first),
            "{first:?} dropped out of view"
        );
        assert_ne!(state.placed[0].0, first, "it did move");
    }

    #[test]
    fn a_full_screen_says_so_instead_of_offering_more() {
        let mut state = panel();
        // Room for two rows and the buttons, not for a third.
        state.monitor.bottom = 560;
        state.click(Target::Edit);
        painted(&mut state);
        assert_eq!(state.placed.len(), 3);
        middle(&state, Target::Full);
        assert!(
            !state
                .targets
                .iter()
                .any(|(t, _)| matches!(t, Target::Add(_)))
        );
        let done = middle(&state, Target::Done);
        assert!(done.1 - (MARGIN as i32) < 560 - 28);
        state.click(Target::Remove(Widget::Calendar));
        painted(&mut state);
        middle(&state, Target::Add(Widget::Notes));
    }

    /// The panel on a screen `tall` pixels high at `scale`, under the menu bar.
    fn on_screen(scale: f32, tall: i32) -> State {
        let mut state = panel();
        state.scale = scale;
        let bar = (28.0 * scale).round() as i32;
        (state.anchor.y, state.monitor.top) = (bar, bar);
        state.monitor.bottom = tall;
        state
    }

    /// 1366 × 768, 1280 × 800 and 1920 × 1080 screens: their scale and height in pixels.
    const SCREENS: [(f32, i32); 4] = [(1.0, 768), (1.25, 800), (1.5, 1080), (2.0, 1080)];

    fn long_note() -> Vec<String> {
        let line = "a line of the note that is a good deal longer than its card is wide";
        (1..=6).map(|i| format!("{i}. {line}")).collect()
    }

    #[test]
    fn everything_stays_on_a_short_screen_and_answers_where_it_is_drawn() {
        // May 2027 has six weeks from Sunday.
        set_day(2027, 5, 30, 0);
        widgets::WEEK_START.set(Some(1));
        for (scale, tall) in SCREENS {
            for shown in [&Widget::ALL[..], &Widget::ALL[..1], &Widget::ALL[2..3], &[]] {
                for editing in [false, true] {
                    let mut state = on_screen(scale, tall);
                    state.note = long_note();
                    state.options.order = Widgets::of(shown);
                    state.set_editing(editing);
                    painted(&mut state);
                    let what = format!("{shown:?} at {scale}, {tall} high, editing {editing}");
                    let end = state.anchor.y as f32 + state.px(BELOW) + state.height();
                    assert!(end <= tall as f32, "{what}: {end}");
                    let stops = state.stops();
                    for &target in &stops {
                        let (x, y) = middle(&state, target);
                        assert_eq!(state.target_at(x, y), Some(target), "{what}");
                        state.key(VK_TAB.0, false);
                        assert_eq!(state.keyed, Some(target), "{what}");
                    }
                    state.key(VK_TAB.0, false);
                    assert_eq!(state.keyed, stops.first().copied());
                }
            }
        }
    }

    #[test]
    fn a_long_note_gives_up_lines_before_it_goes() {
        set_day(2026, 12, 30, 3);
        widgets::WEEK_START.set(Some(0));
        let mut state = panel();
        state.options.order = Widgets::of(Widget::ALL);
        state.note = long_note();
        let note = |state: &State| {
            let widgets = state.plan().widgets.into_iter();
            let mut notes = widgets.filter(|(widget, _)| *widget == Widget::Notes);
            notes.next().map(|(_, area)| widgets::lines_in(area[3]))
        };
        assert_eq!(note(&state), Some(6));
        // The rest and the buttons take 575 of the screen: this leaves room for three lines.
        state.monitor.bottom = 28 + 575 + 76 + 3 * 18 + 5;
        assert_eq!(note(&state), Some(3));
        painted(&mut state);
        state.monitor.bottom = 28 + 575 + 76 + 18;
        assert_eq!(note(&state), Some(1));
        // No room at all: while editing it says that something is to go.
        state.monitor.bottom -= 1;
        assert_eq!(note(&state), None);
        state.set_editing(true);
        painted(&mut state);
        middle(&state, Target::Full);
    }

    #[test]
    fn a_widget_dragged_on_a_short_screen_never_drops_out_of_sight() {
        set_day(2026, 12, 30, 3);
        widgets::WEEK_START.set(Some(0));
        for (scale, tall) in SCREENS {
            let mut state = on_screen(scale, tall);
            state.note = long_note();
            state.options.order = Widgets::of(Widget::ALL);
            state.set_editing(true);
            painted(&mut state);
            let places = |state: &State| -> Vec<(i32, i32)> {
                let middle =
                    |a: &[f32; 4]| ((a[0] + a[2] / 2.0) as i32, (a[1] + a[3] / 2.0) as i32);
                let below = state.size.1 - 1;
                let on = state.placed.iter().map(|(_, a)| middle(a));
                on.chain([(state.size.0 / 2, below)]).collect()
            };
            for from in 0..state.placed.len() {
                for to in 0..=state.placed.len() {
                    let (x, y) = places(&state)[from.min(state.placed.len() - 1)];
                    state.start_moving(x, y);
                    let held = state.moving.unwrap();
                    let Some(&(x, y)) = places(&state).get(to) else {
                        continue;
                    };
                    for _ in 0..3 {
                        state.move_over(x, y);
                        painted(&mut state);
                    }
                    assert!(state.placed.iter().any(|(widget, _)| *widget == held));
                    assert_eq!(state.options.order.shown().len(), 5);
                    state.moving = None;
                }
            }
        }
    }

    #[test]
    fn the_keyboard_goes_from_one_to_the_next_and_works_them() {
        let mut state = panel();
        assert!(!state.key(VK_RETURN.0, false), "it's on nothing yet");
        state.key(VK_TAB.0, false);
        assert_eq!(state.keyed, Some(Target::System));
        state.key(VK_DOWN.0, false);
        assert_eq!(state.keyed, Some(Target::Storage));
        state.key(VK_UP.0, false);
        state.key(VK_TAB.0, true);
        assert_eq!(state.keyed, Some(Target::Edit), "round to the last");
        // Into editing and back.
        state.key(VK_RETURN.0, false);
        assert!(state.editing);
        assert_eq!(state.keyed, Some(Target::Done));
        state.key(VK_TAB.0, false);
        assert_eq!(state.keyed, Some(Target::Remove(Widget::System)));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Remove(Widget::Storage)));
        state.keyed = Some(Target::Add(Widget::System));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Add(Widget::Notes)));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Done));
        state.key(VK_RETURN.0, false);
        assert_eq!((state.editing, state.keyed), (false, Some(Target::Edit)));
        state.key(VK_TAB.0, false);
        state.key(VK_RETURN.0, false);
        assert!(state.done && state.after.is_some());
    }

    #[test]
    fn with_every_widget_removed_the_button_still_offers_them_back() {
        let mut state = panel();
        state.options.order = Widgets::of(&[]);
        painted(&mut state);
        assert!(state.placed.is_empty());
        state.click(Target::Edit);
        painted(&mut state);
        for &widget in Widget::ALL {
            middle(&state, Target::Add(widget));
        }
        middle(&state, Target::Done);
    }

    #[test]
    fn small_widgets_share_a_row_and_the_others_have_one_each() {
        let mut state = panel();
        let rows = |state: &State| -> Vec<(Widget, i32, i32)> {
            let placed = state.plan().widgets.into_iter();
            let at = |v: f32| (v - MARGIN) as i32;
            placed.map(|(w, a)| (w, at(a[0]), a[2] as i32)).collect()
        };
        // The order that's saved is kept.
        assert_eq!(
            rows(&state),
            [
                (Widget::System, 0, 163),
                (Widget::Storage, 175, 163),
                (Widget::Calendar, 0, 338),
                (Widget::Clock, 0, 338),
            ]
        );
        // Apart, each has a row to itself.
        state.options.order = Widgets::of(&[Widget::System, Widget::Clock, Widget::Storage]);
        assert!(
            rows(&state)
                .iter()
                .all(|&(_, left, wide)| (left, wide) == (0, 338))
        );
        // None of them touch.
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut state = panel();
            state.scale = scale;
            state.options.order = Widgets::of(Widget::ALL);
            state.monitor.bottom = 9000;
            let placed = state.plan().widgets;
            assert_eq!(placed.len(), 5);
            for (i, (_, a)) in placed.iter().enumerate() {
                for (_, b) in &placed[i + 1..] {
                    assert!(a[1] + a[3] < b[1] || a[0] + a[2] < b[0]);
                }
            }
        }
    }

    /// The panel on Rohit's screen, with every widget and made-up notifications.
    fn with_news() -> State {
        set_day(2026, 12, 30, 3);
        widgets::WEEK_START.set(Some(0));
        let mut state = on_screen(1.25, 1200);
        state.options.order = Widgets::of(Widget::ALL);
        state.note = vec!["Try Spotlight with the Windows key.".to_owned()];
        state.news.show(Some(crate::news::tests::some()));
        state
    }

    #[test]
    fn notifications_take_the_room_the_widgets_leave() {
        let mut state = with_news();
        painted(&mut state);
        let plan = state.plan();
        assert_eq!(plan.widgets.len(), 5, "none has to go");
        let [_, top, _, tall] = plan.news.unwrap();
        assert!(top + tall < plan.widgets[0].1[1]);
        assert!(tall >= state.px(230.0), "{tall}");
        let end = state.anchor.y as f32 + state.px(BELOW) + plan.height;
        assert!(end <= 1200.0, "{end}");
        // With fewer widgets it's as tall as it likes, and no taller.
        state.options.order = Widgets::of(&Widget::ALL[..1]);
        assert_eq!(state.plan().news.unwrap()[3], state.news.wants(1.25));
        // Editing has all the room.
        state.click(Target::Edit);
        assert!(state.plan().news.is_none());
        assert!(!state.stops().iter().any(|s| matches!(s, Target::News(_))));
        // On short screens it still ends in sight.
        for (scale, tall) in SCREENS {
            for shown in [Widget::ALL, &Widget::ALL[2..3], &[]] {
                let mut state = on_screen(scale, tall);
                state.news.show(Some(crate::news::tests::some()));
                state.options.order = Widgets::of(shown);
                painted(&mut state);
                let end = state.anchor.y as f32 + state.px(BELOW) + state.height();
                assert!(
                    end <= tall as f32,
                    "{shown:?} at {scale}, {tall} high: {end}"
                );
                for target in state.stops() {
                    state.key(VK_TAB.0, false);
                    assert_eq!(state.keyed, Some(target));
                    painted(&mut state);
                    let (x, y) = middle(&state, target);
                    let found = state.target_at(x, y);
                    assert!(found.is_some(), "{target:?} at {scale}, {tall} high");
                }
            }
        }
    }

    #[test]
    fn the_card_drawn_by_itself_is_as_in_the_whole() {
        crate::glass::set_on(true);
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            let mut state = with_news();
            state.click(Target::News(Part::More(9)));
            state.drawn = Some(painted(&mut state));
            let tall = state.news_height();
            assert!(state.news.wheel(-120, tall, 1.25));
            state.hovered = Some(Target::News(Part::Open(6)));
            let alone = state.repaint_news().unwrap();
            let targets = state.targets.clone();
            let whole = painted(&mut state);
            assert!(alone.data() == whole.data(), "dark {dark}");
            assert_eq!(targets, state.targets);
        }
    }

    #[test]
    fn a_click_on_a_notification_opens_its_app() {
        let mut state = with_news();
        painted(&mut state);
        let open = |id| Target::News(Part::Open(id));
        let (x, y) = middle(&state, open(8));
        assert_eq!(state.target_at(x, y), Some(open(8)));
        // The button that clears comes with the pointer, over the rest.
        state.hovered = Some(open(8));
        painted(&mut state);
        let (x, y) = middle(&state, Target::News(Part::Clear(8)));
        assert_eq!(state.target_at(x, y), Some(Target::News(Part::Clear(8))));
        state.click(Target::News(Part::More(9)));
        assert!(!state.done, "its others show here");
        state.click(Target::News(Part::ClearAll));
        assert!(
            !state.done && state.news.wants(1.0) > 100.0,
            "it asks first"
        );
    }

    /// Draws the panel with made-up notifications as on Rohit's screen, and times it.
    #[test]
    #[ignore = "writes target/coast/news-*.png"]
    fn preview_news() {
        crate::glass::set_on(true);
        let icon = |id: &str| {
            let _ = unsafe {
                windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                )
            };
            let name = windows::core::HSTRING::from(format!(r"shell:AppsFolder\{id}"));
            let item: windows::Win32::UI::Shell::IShellItem =
                unsafe { windows::Win32::UI::Shell::SHCreateItemFromParsingName(&name, None) }
                    .ok()?;
            let icon = crate::icon_helper::pictures(Some(&item), &[40], false).pop()?;
            icon.map(std::sync::Arc::new)
        };
        let reading = || {
            let mut some = crate::news::tests::some();
            for (app, id) in [
                ("messages", "Microsoft.YourPhone_8wekyb3d8bbwe!App"),
                (
                    "outlook",
                    "Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows",
                ),
                ("claude", "Claude_pzs8sxrjxfjjc!Claude"),
                (
                    "microsoft store",
                    "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
                ),
            ] {
                some.icons.insert(app.to_owned(), icon(id));
            }
            some
        };
        let reading = reading();
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            for name in [
                "news",
                "news-hover",
                "news-open",
                "news-end",
                "news-none",
                "news-no",
            ] {
                let mut state = with_news();
                state.options.hour24 = false;
                state.news.show(Some(reading.clone()));
                match name {
                    "news-hover" => state.hovered = Some(Target::News(Part::Open(9))),
                    "news-open" => {
                        state.click(Target::News(Part::More(9)));
                        state.click(Target::News(Part::ClearAll));
                        state.hovered = Some(Target::News(Part::Clear(7)));
                    }
                    "news-end" => {
                        let last = state.stops().into_iter();
                        let last = last.filter(|s| matches!(s, Target::News(_))).last();
                        for _ in 0..state.stops().iter().position(|&s| Some(s) == last).unwrap() + 1
                        {
                            state.key(VK_TAB.0, false);
                        }
                    }
                    "news-none" => state.news.show(Some(Default::default())),
                    "news-no" => state.news.show(Some(crate::toasts::Reading {
                        refused: true,
                        ..Default::default()
                    })),
                    _ => {}
                }
                painted(&mut state);
                let start = std::time::Instant::now();
                let picture = painted(&mut state);
                let whole = start.elapsed();
                state.drawn = Some(picture.clone());
                let start = std::time::Instant::now();
                state.repaint_news();
                println!(
                    "{name}: drawn in {whole:?}, the card in {:?}",
                    start.elapsed()
                );
                let sheets: Vec<_> = (state.cards.iter())
                    .map(|&([left, top, width, height], radius)| {
                        let bar = crate::glass::Bar {
                            left,
                            top,
                            width,
                            height,
                            radius,
                        };
                        (bar, crate::glass::CARD)
                    })
                    .collect();
                let at = |px| crate::reference::at(px) - state.px(MARGIN) as i32;
                let at = (at(1165), at(45));
                crate::reference::compare(name, "", &picture, at, &sheets);
            }
        }
    }

    /// Draws the panel beside the design's, and while editing.
    #[test]
    #[ignore = "writes target/coast/widgets-*.png"]
    fn preview() {
        crate::glass::set_on(true);
        const GB: u64 = 1 << 30;
        let stats = widgets::Stats {
            cpu: Some(0.12),
            memory: Some((54 * GB / 10, 10 * GB)),
            disk: Some((208 * GB, 512 * GB)),
        };
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            for (name, reference, edits) in
                [("widgets", "widgets", false), ("widgets-edit", "", true)]
            {
                let mut state = panel();
                state.scale = crate::reference::scale();
                state.stats = stats;
                state.options.hour24 = false;
                state.monitor.bottom = 2000;
                state.note = vec!["Try Spotlight with the Windows key.".to_owned()];
                state.options.order = Widgets::of(&[
                    Widget::Calendar,
                    Widget::System,
                    Widget::Storage,
                    Widget::Clock,
                    Widget::Notes,
                ]);
                if edits {
                    state.note = ["Shopping", "milk and eggs", "", "call the plumber"]
                        .map(str::to_owned)
                        .to_vec();
                    state.click(Target::Edit);
                    state.click(Target::Remove(Widget::Storage));
                }
                let m = state.px(MARGIN);
                let wide = state.px(WIDTH) + 2.0 * m;
                let tall = state.height() + 2.0 * m;
                let picture = state.paint(wide as u32, tall as u32).unwrap();
                let sheets: Vec<_> = (state.cards.iter())
                    .map(|&([left, top, width, height], radius)| {
                        let bar = crate::glass::Bar {
                            left,
                            top,
                            width,
                            height,
                            radius,
                        };
                        (bar, crate::glass::CARD)
                    })
                    .collect();
                let at = |px| crate::reference::at(px) - m as i32;
                let at = (at(1165), at(45));
                crate::reference::compare(name, reference, &picture, at, &sheets);
            }
        }
    }

    /// Draws the states the design doesn't show, without glass: beside the design's own at
    /// first, then on short screens, with one widget, a long note, a month of six weeks, weeks
    /// from Monday, and with the keyboard on one thing after another.
    #[test]
    #[ignore = "writes target/coast/nc-*.png"]
    fn preview_states() {
        crate::glass::set_on(false);
        const GB: u64 = 1 << 30;
        let plain = |w: u32, h: u32| {
            let mut plain = Pixmap::new(w, h).unwrap();
            plain.fill(Color::from_rgba8(96, 132, 160, 255));
            plain
        };
        let blue = |picture: Pixmap| {
            let mut shot = plain(picture.width(), picture.height());
            crate::render::blit(&mut shot, &picture, 0.0, 0.0, 1.0);
            shot
        };
        let full = |scale: f32, tall: i32| {
            let mut state = on_screen(scale, tall);
            state.stats = widgets::Stats {
                cpu: Some(1.0),
                memory: Some((62 * GB, 64 * GB)),
                disk: Some((1863 * GB, 1907 * GB)),
            };
            state.note = long_note();
            state.options.order = Widgets::of(Widget::ALL);
            state
        };
        let hung = |state: &mut State| {
            let picture = painted(state);
            let mut shot = plain(state.px(380.0) as u32, state.monitor.bottom as u32);
            let (wide, bar) = (shot.width() as f32, state.anchor.y as f32);
            let sheet = crate::theme::sheet();
            crate::render::fill_rounded(&mut shot, 0.0, 0.0, wide, bar, 0.0, sheet);
            let x = wide - state.px(EDGE).round() + state.px(MARGIN) - picture.width() as f32;
            let y = bar + state.px(BELOW).round() - state.px(MARGIN);
            crate::render::blit(&mut shot, &picture, x, y, 1.0);
            shot
        };
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            set_day(2026, 12, 29, 2);
            widgets::WEEK_START.set(Some(0));
            let mut state = on_screen(crate::reference::scale(), 4000);
            state.options.hour24 = false;
            state.stats = widgets::Stats {
                cpu: Some(0.12),
                memory: Some((54 * GB / 10, 10 * GB)),
                disk: Some((208 * GB, 512 * GB)),
            };
            state.note = vec!["Try Spotlight with the Windows key.".to_owned()];
            state.options.order = Widgets::of(&[
                Widget::Calendar,
                Widget::System,
                Widget::Storage,
                Widget::Clock,
                Widget::Notes,
            ]);
            let picture = painted(&mut state);
            let at = |px| crate::reference::at(px) - state.px(MARGIN) as i32;
            let at = (at(1165), at(45));
            crate::reference::compare("nc-solid", "widgets-solid", &picture, at, &[]);

            // Six weeks, from Monday.
            set_day(2027, 5, 30, 0);
            widgets::WEEK_START.set(Some(1));
            for (scale, tall) in SCREENS {
                let mut all = full(scale, tall);
                let mut editing = full(scale, tall);
                editing.set_editing(true);
                let mut held = full(scale, tall);
                held.set_editing(true);
                painted(&mut held);
                held.moving = Some(held.placed[0].0);
                held.move_over(held.size.0 / 2, held.size.1 - 1);
                let mut few = full(scale, tall);
                few.options.order = Widgets::of(&Widget::ALL[..3]);
                few.set_editing(true);
                let shots = [&mut all, &mut editing, &mut held, &mut few].map(hung);
                let name = format!("nc-short-{tall}-{}", (scale * 100.0) as i32);
                crate::control::save_sheet(&name, &shots, 4);
            }

            let mut shots: Vec<Pixmap> = Vec::new();
            for &widget in Widget::ALL {
                let mut state = full(1.25, 2000);
                state.options.order = Widgets::of(&[widget]);
                state.stats = Default::default();
                state.note.truncate(0);
                shots.push(blue(painted(&mut state)));
            }
            let mut none = full(1.25, 2000);
            none.options.order = Widgets::of(&[]);
            none.set_editing(true);
            shots.push(blue(painted(&mut none)));
            crate::control::save_sheet("nc-one", &shots, 3);

            let keyed = |editing: bool, target| {
                let mut state = full(1.25, 2000);
                state.options.order.remove(Widget::Clock);
                state.set_editing(editing);
                state.keyed = Some(target);
                blue(painted(&mut state))
            };
            let shots = [
                keyed(false, Target::Storage),
                keyed(false, Target::Edit),
                keyed(true, Target::Remove(Widget::Calendar)),
                keyed(true, Target::Add(Widget::Clock)),
            ];
            crate::control::save_sheet("nc-keys", &shots, 4);
        }
    }

    #[test]
    fn the_calendar_knows_month_lengths_and_where_the_1st_falls() {
        assert_eq!(days_in(2024, 2), 29);
        assert_eq!(days_in(2026, 2), 28);
        assert_eq!(days_in(2026, 12), 31);
        // 5 December 2026 is a Saturday (6): the 1st was a Tuesday (2).
        assert_eq!(first_weekday(5, 6), 2);
    }
}
