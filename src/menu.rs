//! Menus drawn the way macOS draws them: a dark, see-through rounded panel with a soft shadow,
//! the item under the pointer marked in the accent, check marks on the left and an arrow for
//! submenus. `show` works like Windows' own TrackPopupMenu: it runs until an item is chosen or
//! the menu is dismissed, keeping the rest of the app running meanwhile.

use std::cell::Cell;
use std::time::{Duration, Instant};

use tiny_skia::{Color, IntRect, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW, ReleaseCapture, SetCapture,
    VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetForegroundWindow, GetMessageW, MSG, PostQuitMessage,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, TranslateMessage, WM_CHAR, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::w;

use crate::render::Canvas;
use crate::render::rounded_rect;
use crate::signs::Sign;
use crate::surface::Surface;
use crate::text;

/// Sizes at 100% scaling, as macOS's menus have them. The panel's corners:
const RADIUS: f32 = crate::design::MENU_RADIUS;
/// The room between the panel's edge and its rows.
const PAD: f32 = 6.0;
/// The marked row's corners, which turn round the same points as the panel's.
const MARK_RADIUS: f32 = crate::design::ITEM_RADIUS;
const ROW: f32 = 29.0;
/// A device's or network's row, with room for its disc.
const BADGE_ROW: f32 = 34.0;
/// The menu's name, and that with a switch or a slider.
const TITLE_ROW: f32 = 31.0;
const CONTROL_ROW: f32 = 34.0;
const SEPARATOR: f32 = 11.0;
/// From a row's edge to its icon and to the words of titles and headings, and to the ends of
/// separators.
const INDENT: f32 = 11.0;
const RULE: f32 = 9.0;
/// An icon's size, and from the row's edge to the words after it.
const ICON: f32 = 16.0;
const WORDS: f32 = INDENT + ICON + 10.0;
/// The least a menu with icons is across, and one without.
const LEAST: (f32, f32) = (258.0, 150.0);
/// The arrow at an end of a menu that's taller than its room, in place of the rows past it.
const ARROW: f32 = 18.0;
/// How far the wheel turns to scroll such a menu by a row: a notch, 120, is three.
const WHEEL_ROW: i32 = 40;
/// A menu's distance from the ends and sides of the screen, as macOS keeps.
const APART: f32 = 8.0;
/// Letters typed no further apart than this are one name.
const TYPING: Duration = Duration::from_millis(1000);

#[derive(Default)]
pub struct Menu {
    entries: Vec<Entry>,
}

enum Entry {
    Item(Item),
    Separator,
    /// A small grey title over the items after it, as in a jump list ("Recent", "Tasks").
    Heading(String),
    /// The menu's own name in bold, as macOS's status menus have, and a grey word at the
    /// right.
    Title(String, Option<String>),
    /// A volume slider between a quiet speaker and a loud one.
    Slider(Slider),
    /// The menu's name with an on/off switch at the right.
    Switch(String, Switch),
    /// A heading that folds away the rows after it, up to the next separator; on while they
    /// show.
    Fold(String, Switch),
}

struct Switch {
    on: Cell<bool>,
    /// Told the new state when it's clicked.
    change: Box<dyn Fn(bool)>,
}

struct Slider {
    /// From 0 to 1.
    level: Cell<f32>,
    /// Told each new level as it's dragged.
    change: Box<dyn Fn(f32)>,
}

pub struct Item {
    id: usize,
    text: String,
    enabled: bool,
    checked: Cell<bool>,
    /// Told the new state as the check mark flips; the menu then stays open.
    change: Option<Box<dyn Fn(bool)>>,
    icon: Option<Icon>,
    /// A picture in the icon's place, such as a file's own icon, [`icon_size`] pixels square.
    picture: Option<Pixmap>,
    /// The picture is a white shape, drawn in the colour of the words.
    shape: bool,
    submenu: Option<Menu>,
    /// The icon sits in a disc, in the accent when checked, in place of a check mark.
    badge: bool,
    /// Only says something: it can't be chosen, and isn't greyed.
    info: bool,
    /// A padlock at the right, for a network with a password.
    lock: bool,
    /// The keys that do the same, faint at the right, as macOS's menus have them.
    shortcut: Option<std::borrow::Cow<'static, str>>,
}

/// A small line drawing to the left of an item's name, as macOS's menus have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    Gear,
    /// A shopping bag, for Microsoft Store.
    Store,
    /// A pulse line, for Task Manager.
    Activity,
    /// A cross in a circle, for Force Quit.
    ForceQuit,
    /// A Bluetooth device, by what it is.
    Device(crate::devices::Kind),
    Globe,
    /// A box with a cable under it, for a network address.
    Address,
    Trophy,
    /// The Wi-Fi mark with this many of its three bars lit.
    Wifi(usize),
    /// One of the signs Control Center and Spotlight have.
    Sign(Sign),
}

impl Item {
    pub fn icon(&mut self, icon: Icon) -> &mut Self {
        self.icon = Some(icon);
        self
    }

    pub fn lock(&mut self) -> &mut Self {
        self.lock = true;
        self
    }

    /// A row to read rather than choose.
    pub fn info(&mut self) -> &mut Self {
        self.info = true;
        self.enabled(false)
    }

    /// Shows `keys`, which do the same, at the right.
    pub fn shortcut(&mut self, keys: &'static str) -> &mut Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// Says `text` at the right, faint as a shortcut is, such as a device's charge.
    pub fn detail(&mut self, text: String) -> &mut Self {
        self.shortcut = Some(text.into());
        self
    }

    /// `icon` in a disc that takes the accent when the item is checked, as macOS lists devices.
    pub fn badge(&mut self, icon: Icon) -> &mut Self {
        self.badge = true;
        self.icon(icon)
    }

    /// Draws `picture` where the icon goes. Make it [`icon_size`] pixels square.
    pub fn picture(&mut self, picture: Pixmap) -> &mut Self {
        self.picture = Some(picture);
        self
    }

    /// Draws `picture` as `picture` does, all of it in the colour of the words beside it.
    pub fn shape(&mut self, picture: &Pixmap) -> &mut Self {
        self.shape = true;
        self.picture(crate::render::tinted(picture, (255, 255, 255)))
    }

    pub fn checked(&mut self, checked: bool) -> &mut Self {
        self.checked.set(checked);
        self
    }

    /// Clicking the item flips its check mark where it is and tells `change`, and the menu
    /// stays open for the next one.
    pub fn stays_open(&mut self, change: impl Fn(bool) + 'static) -> &mut Self {
        self.change = Some(Box::new(change));
        self
    }

    pub fn enabled(&mut self, enabled: bool) -> &mut Self {
        self.enabled = enabled;
        self
    }

    /// Whether it has something in front of its words.
    fn leads(&self) -> bool {
        self.badge
            || self.icon.is_some()
            || self.picture.is_some()
            || self.change.is_some()
            || self.checked.get()
    }

    /// Where its picture starts, from the row's left: past the check mark, if it can have both.
    fn picture_at(&self) -> f32 {
        INDENT + if self.change.is_some() { 24.0 } else { 0.0 }
    }

    /// Where its words start, in a menu some of whose items have an icon or a check mark, or
    /// one without.
    fn words_at(&self, led: bool) -> f32 {
        if self.badge {
            WORDS + 6.0
        } else if self.change.is_some() && self.picture.is_some() {
            WORDS + 24.0
        } else if led {
            WORDS
        } else {
            INDENT
        }
    }
}

impl Menu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether some of its items have an icon or a check mark, which the words of all stand
    /// clear of.
    fn led(&self) -> bool {
        let leads = |entry: &Entry| matches!(entry, Entry::Item(item) if item.leads());
        self.entries.iter().any(leads)
    }

    pub fn title(&mut self, text: impl Into<String>) {
        self.title_with(text, None);
    }

    pub fn title_with(&mut self, text: impl Into<String>, detail: Option<String>) {
        self.entries.push(Entry::Title(text.into(), detail));
    }

    /// The menu's name with a switch, which stays open when clicked.
    pub fn switch(&mut self, text: impl Into<String>, on: bool, change: impl Fn(bool) + 'static) {
        let switch = Switch {
            on: Cell::new(on),
            change: Box::new(change),
        };
        self.entries.push(Entry::Switch(text.into(), switch));
    }

    pub fn slider(&mut self, level: f32, change: impl Fn(f32) + 'static) {
        self.entries.push(Entry::Slider(Slider {
            level: Cell::new(level.clamp(0.0, 1.0)),
            change: Box::new(change),
        }));
    }

    fn slider_at(&self, row: usize) -> Option<&Slider> {
        match self.entries.get(row) {
            Some(Entry::Slider(slider)) => Some(slider),
            _ => None,
        }
    }

    /// A heading that shows or hides the rows added after it, up to the next separator, as
    /// macOS's "Other Networks" does. The menu stays open when it's clicked.
    pub fn fold(&mut self, text: impl Into<String>, open: bool, change: impl Fn(bool) + 'static) {
        let switch = Switch {
            on: Cell::new(open),
            change: Box::new(change),
        };
        self.entries.push(Entry::Fold(text.into(), switch));
    }

    /// Whether `row` is folded away.
    fn hidden(&self, row: usize) -> bool {
        if matches!(self.entries.get(row), Some(Entry::Separator)) {
            return false;
        }
        self.entries[..row.min(self.entries.len())]
            .iter()
            .rev()
            .find_map(|entry| match entry {
                Entry::Separator => Some(false),
                Entry::Fold(_, fold) => Some(!fold.on.get()),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// Adds an item that gives back `id` when chosen.
    pub fn add(&mut self, id: usize, text: impl Into<String>) -> &mut Item {
        self.push(Item {
            id,
            text: text.into(),
            enabled: true,
            checked: Cell::new(false),
            change: None,
            icon: None,
            picture: None,
            shape: false,
            submenu: None,
            badge: false,
            info: false,
            lock: false,
            shortcut: None,
        })
    }

    pub fn separator(&mut self) {
        self.entries.push(Entry::Separator);
    }

    pub fn heading(&mut self, text: impl Into<String>) {
        self.entries.push(Entry::Heading(text.into()));
    }

    pub fn submenu(&mut self, text: impl Into<String>, menu: Menu) -> &mut Item {
        self.push(Item {
            id: 0,
            text: text.into(),
            enabled: !menu.is_empty(),
            checked: Cell::new(false),
            change: None,
            icon: None,
            picture: None,
            shape: false,
            submenu: Some(menu),
            badge: false,
            info: false,
            lock: false,
            shortcut: None,
        })
    }

    fn push(&mut self, item: Item) -> &mut Item {
        self.entries.push(Entry::Item(item));
        match self.entries.last_mut() {
            Some(Entry::Item(item)) => item,
            _ => unreachable!(),
        }
    }

    fn item(&self, row: usize) -> Option<&Item> {
        match self.entries.get(row) {
            Some(Entry::Item(item)) => Some(item),
            _ => None,
        }
    }

    /// Whether the pointer or keys can land on `row`.
    fn selectable(&self, row: usize) -> bool {
        let lands = match self.entries.get(row) {
            Some(Entry::Item(item)) => item.enabled,
            Some(Entry::Fold(..)) => true,
            _ => false,
        };
        lands && !self.hidden(row)
    }

    /// Flips the check mark of `row` if it's one that leaves the menu open. It's drawn, with
    /// `draw`, before the change is told, which may take a moment.
    fn flip(&self, row: usize, draw: impl FnOnce()) -> bool {
        let item = self.item(row).filter(|item| item.enabled);
        let Some((item, change)) = item.and_then(|i| Some((i, i.change.as_ref()?))) else {
            return false;
        };
        let checked = !item.checked.get();
        item.checked.set(checked);
        draw();
        change(checked);
        true
    }

    /// The row the keys go to when `typed`, in lower case, is typed: the next one from `from`
    /// on, and round to the top, whose name starts with it. While more than a letter is typed
    /// the row they're on may stay.
    fn named(&self, from: Option<usize>, typed: &str) -> Option<usize> {
        let count = self.entries.len();
        let first = match from {
            Some(row) if typed.chars().nth(1).is_some() => row,
            Some(row) => row + 1,
            None => 0,
        };
        (0..count).map(|i| (first + i) % count).find(|&row| {
            let name = match &self.entries[row] {
                Entry::Item(item) => &item.text,
                Entry::Fold(name, _) => name,
                _ => return false,
            };
            self.selectable(row) && name.to_lowercase().starts_with(typed)
        })
    }

    /// The next row the keys move to from `from`, going `down` or up, wrapping around.
    fn next_selectable(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let count = self.entries.len();
        let mut row = from;
        for _ in 0..count {
            row = Some(match (row, down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(r), true) => (r + 1) % count,
                (Some(r), false) => (r + count - 1) % count,
            });
            if row.is_some_and(|r| self.selectable(r)) {
                return row;
            }
        }
        None
    }
}

/// Where a menu opens.
pub struct Anchor {
    pub point: POINT,
    pub align: Align,
    /// Which edge of the menu sits on the point.
    pub edge: Edge,
}

pub enum Align {
    /// The menu's left edge is at the point.
    Left,
    /// The menu is centred on the point.
    Centre,
    /// The menu's right edge is at the point.
    Right,
}

pub enum Edge {
    /// The menu hangs below the point.
    Top,
    /// The menu sits above the point.
    Bottom,
}

/// The side, in pixels, of the pictures [`Item::picture`] takes: 16 points at the display's scale.
pub fn icon_size() -> u32 {
    (16.0 * unsafe { GetDpiForSystem() } as f32 / 96.0).round() as u32
}

/// Shows `menu` for `owner` until something is chosen or it's dismissed. Returns the chosen
/// item's id, or 0.
pub fn show(owner: HWND, menu: &Menu, anchor: Anchor) -> usize {
    show_until(owner, menu, anchor, &|_| false).0
}

/// Shows `menu` as [`show`] does, and also puts it away once the pointer is on a point `leaves`
/// says so of, as the next item of the menu bar. The second answer is whether that was it.
pub fn show_until(
    owner: HWND,
    menu: &Menu,
    anchor: Anchor,
    leaves: &dyn Fn(POINT) -> bool,
) -> (usize, bool) {
    if menu.is_empty() {
        return (0, false);
    }
    register_class();
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let Some(first) = Level::open(menu, scale, None) else {
        return (0, false);
    };
    let mut menus = Menus {
        levels: vec![first],
        scale,
        dragging: None,
        turned: 0,
        typed: (String::new(), Instant::now()),
        pointer: crate::win::cursor(),
        leaves,
        left: false,
    };
    menus.levels[0].place_at(&anchor);

    let watcher = menus.levels[0].hwnd;
    unsafe {
        let _ = SetForegroundWindow(owner);
        SetCapture(watcher);
        crate::win::start_timer(watcher, 1, 100);
    }
    // Switching to another app takes the front away from the owner: the menu closes.
    let front = unsafe { GetForegroundWindow() };
    let chosen = menus.run(watcher, front);
    unsafe {
        crate::win::stop_timer(watcher, 1);
        if GetCapture() == watcher {
            let _ = ReleaseCapture();
        }
    }
    // The next one takes its place at once; otherwise it fades, as on macOS.
    if !menus.left {
        for level in &mut menus.levels {
            level.fade_away();
        }
    }
    (chosen, menus.left)
}

struct Menus<'a> {
    /// The open menu and its open submenus, outermost first.
    levels: Vec<Level<'a>>,
    scale: f32,
    /// The menu and row of the slider being dragged.
    dragging: Option<(usize, usize)>,
    /// How far the wheel has turned past the last row it scrolled.
    turned: i32,
    /// The letters typed to go to a row by its name, and when the last one was.
    typed: (String, Instant),
    /// Where the pointer was last. Windows says it moved whenever something appears under it,
    /// and at rest it has to leave the row the keys marked alone.
    pointer: POINT,
    /// Where the pointer puts the menu away for another, and whether it did.
    leaves: &'a dyn Fn(POINT) -> bool,
    left: bool,
}

impl Menus<'_> {
    fn run(&mut self, watcher: HWND, front: HWND) -> usize {
        loop {
            let mut msg = MSG::default();
            let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if got.0 <= 0 {
                // Leave the quit for the app's own loop.
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                return 0;
            }
            let pt = msg.pt;
            match msg.message {
                WM_MOUSEMOVE if std::mem::replace(&mut self.pointer, pt) == pt => {}
                WM_MOUSEMOVE => match self.dragging {
                    Some((level, row)) => self.levels[level].slide(row, pt),
                    None if self.hit(pt).is_none() && (self.leaves)(pt) => {
                        self.left = true;
                        return 0;
                    }
                    None => self.hover(pt),
                },
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                    let Some((level, row)) = self.hit(pt) else {
                        if msg.message == WM_LBUTTONDOWN {
                            crate::win::pressed_outside(pt);
                        }
                        return 0;
                    };
                    if msg.message == WM_LBUTTONDOWN
                        && let Some(row) = row
                        && self.levels[level].on_track(row, pt)
                    {
                        self.dragging = Some((level, row));
                        self.levels[level].slide(row, pt);
                    }
                }
                // Only the left button ends a drag, and the right one does nothing meanwhile.
                WM_RBUTTONUP if self.dragging.is_some() => {}
                WM_LBUTTONUP | WM_RBUTTONUP => {
                    // Letting go of the slider leaves the menu open.
                    if self.dragging.take().is_none()
                        && let Some((level, Some(row))) = self.hit(pt)
                        && !(msg.message == WM_LBUTTONUP && self.levels[level].toggle(row, pt))
                        && let Some(id) = self.choose(level, row)
                    {
                        return id;
                    }
                }
                WM_MOUSEWHEEL => {
                    self.turned += i32::from((msg.wParam.0 >> 16) as i16);
                    let rows = self.turned / WHEEL_ROW;
                    self.turned -= rows * WHEEL_ROW;
                    self.scroll(pt, -rows);
                }
                WM_MOUSEHWHEEL | WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => {}
                WM_KEYDOWN | WM_SYSKEYDOWN => match self.key(msg.wParam.0 as u16) {
                    Key::Stay => {}
                    Key::Close => return 0,
                    Key::Chose(id) => return id,
                },
                WM_TIMER if msg.hwnd == watcher => {
                    let lost = unsafe { GetCapture() != watcher || GetForegroundWindow() != front };
                    if lost {
                        return 0;
                    }
                    // Resting on the arrow of a menu taller than its room scrolls it.
                    if let Some((level, None)) = self.hit(pt) {
                        self.scroll(pt, self.levels[level].arrow_at(pt));
                    }
                }
                _ => {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                    }
                    crate::win::dispatch(&msg);
                }
            }
        }
    }

    /// The menu and row at screen point `pt`, innermost menu first; the row is None over the
    /// menu's margins.
    fn hit(&self, pt: POINT) -> Option<(usize, Option<usize>)> {
        (0..self.levels.len())
            .rev()
            .find_map(|i| self.levels[i].hit(pt).map(|row| (i, row)))
    }

    fn hover(&mut self, pt: POINT) {
        match self.hit(pt) {
            Some((level, row)) => {
                let row = row.filter(|&r| self.levels[level].menu.selectable(r));
                let opened_from = self.levels.get(level + 1).and_then(|l| l.from);
                if row.is_some() && row == opened_from {
                    // Back on the item whose submenu is open: just close anything deeper.
                    self.close_after(level + 1);
                    self.levels[level + 1].set_hovered(None);
                    return;
                }
                if row.is_none() && opened_from.is_some() {
                    // Between items while a submenu is open: leave it be.
                    return;
                }
                self.close_after(level);
                self.levels[level].set_hovered(row);
                if let Some(row) = row {
                    if self.levels[level]
                        .menu
                        .item(row)
                        .is_some_and(|i| i.submenu.is_some())
                    {
                        self.open_submenu(level, row);
                    }
                }
            }
            None => {
                // Off the menus: unmark the innermost one, unless its item has a submenu open.
                if let Some(last) = self.levels.last_mut() {
                    last.set_hovered(None);
                }
            }
        }
    }

    /// Scrolls the menu under `pt` by `rows`, up when below 0, if it's taller than its room.
    fn scroll(&mut self, pt: POINT, rows: i32) {
        let Some((level, _)) = self.hit(pt).filter(|_| self.dragging.is_none()) else {
            return;
        };
        if self.levels[level].scroll(rows) {
            // A submenu would be left beside another row.
            self.close_after(level);
            let menu = &mut self.levels[level];
            // Another row is under the pointer now.
            let row = menu.hit(pt).flatten();
            menu.hovered = row.filter(|&row| menu.menu.selectable(row));
            menu.draw();
        }
    }

    /// Picks `row` of menu `level`: returns its id, or opens its submenu or flips its check
    /// mark, and returns None.
    fn choose(&mut self, level: usize, row: usize) -> Option<usize> {
        let item = self.levels[level].menu.item(row)?;
        if !item.enabled {
            return None;
        }
        if item.submenu.is_some() {
            if self.levels.get(level + 1).and_then(|l| l.from) != Some(row) {
                self.close_after(level);
                self.levels[level].set_hovered(Some(row));
                self.open_submenu(level, row);
            }
            return None;
        }
        let open = &self.levels[level];
        if open.menu.flip(row, || open.draw()) {
            // The Dock comes to the front when a setting changes.
            crate::win::raise(open.hwnd, SWP_NOACTIVATE);
            open.glass.borrow().restack(open.hwnd);
            return None;
        }
        Some(item.id)
    }

    fn key(&mut self, key: u16) -> Key {
        let deepest = self.levels.len() - 1;
        let hovered = self.levels[deepest].hovered;
        let menu = self.levels[deepest].menu;
        match key {
            k if k == VK_DOWN.0 || k == VK_UP.0 => {
                let next = menu.next_selectable(hovered, k == VK_DOWN.0);
                self.levels[deepest].go_to(next);
            }
            k if k == VK_RIGHT.0 => {
                if let Some(row) = hovered {
                    if menu
                        .item(row)
                        .is_some_and(|i| i.submenu.is_some() && i.enabled)
                    {
                        self.open_submenu(deepest, row);
                        if let Some(sub) = self.levels.get_mut(deepest + 1) {
                            sub.set_hovered(sub.menu.next_selectable(None, true));
                        }
                    }
                }
            }
            k if k == VK_HOME.0 || k == VK_END.0 => {
                let end = menu.next_selectable(None, k == VK_HOME.0);
                self.levels[deepest].go_to(end);
            }
            k if k == VK_NEXT.0 || k == VK_PRIOR.0 => {
                let far = self.levels[deepest].paged(k == VK_NEXT.0);
                self.levels[deepest].go_to(far);
            }
            k if k == VK_LEFT.0 => {
                if deepest > 0 {
                    self.close_after(deepest - 1);
                }
            }
            k if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                if let Some(row) = hovered {
                    if self.levels[deepest].unfold(row) {
                        return Key::Stay;
                    }
                    if menu.item(row).is_some_and(|i| i.submenu.is_some()) {
                        return self.key(VK_RIGHT.0);
                    }
                    if let Some(id) = self.choose(deepest, row) {
                        return Key::Chose(id);
                    }
                }
            }
            k if k == VK_ESCAPE.0 => {
                if deepest == 0 {
                    return Key::Close;
                }
                self.close_after(deepest - 1);
            }
            _ => {
                if let Some(letter) = letter_of(key) {
                    self.spell(letter);
                }
            }
        }
        Key::Stay
    }

    /// Goes to the row whose name starts with what's typed, `letter` being the last of it.
    fn spell(&mut self, letter: char) {
        let (typed, at) = &mut self.typed;
        if at.elapsed() > TYPING {
            typed.clear();
        }
        *at = Instant::now();
        typed.extend(letter.to_lowercase());
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        let mut row = level.menu.named(level.hovered, typed);
        if row.is_none() {
            // The same letter again goes on to the next one that has it.
            *typed = letter.to_lowercase().collect();
            row = level.menu.named(level.hovered, typed);
        }
        if row.is_some() {
            level.go_to(row);
        }
    }

    /// Closes every menu inside menu `level`.
    fn close_after(&mut self, level: usize) {
        self.levels.truncate(level + 1);
        if self.dragging.is_some_and(|(l, _)| l > level) {
            self.dragging = None;
        }
    }

    fn open_submenu(&mut self, level: usize, row: usize) {
        let parent = &self.levels[level];
        let Some(menu) = parent.menu.item(row).and_then(|i| i.submenu.as_ref()) else {
            return;
        };
        let Some(mut sub) = Level::open(menu, self.scale, Some(row)) else {
            return;
        };
        // Beside the parent, its first item level with the one it opened from; on the other
        // side if there's no room.
        let row_top = parent.panel.top + parent.place_of(row).map_or(0, |(top, _)| top);
        let screen = crate::shell::screen_at(POINT {
            x: parent.panel.right,
            y: row_top,
        })
        .monitor;
        let gap = (2.0 * self.scale).round() as i32;
        let left = beside(
            &parent.panel,
            sub.panel_width(),
            gap,
            sub.px(APART),
            &screen,
        );
        let top = row_top - sub.pad();
        sub.fit(screen.bottom - screen.top - 2 * sub.px(APART));
        sub.place(left, top, &screen);
        self.levels.push(sub);
    }
}

/// The letter or figure that `key` types on this keyboard, with nothing held that makes a
/// shortcut of it.
fn letter_of(key: u16) -> Option<char> {
    let held = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    if held(VK_CONTROL.0) || held(VK_MENU.0) {
        return None;
    }
    char::from_u32(unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_CHAR) })
        .filter(|letter| letter.is_alphanumeric())
}

/// The left edge of a submenu `width` across: `gap` to the right of the menu at `parent`, or to
/// its left where it would come closer than `apart` to the end of `screen`.
fn beside(parent: &RECT, width: i32, gap: i32, apart: i32, screen: &RECT) -> i32 {
    let right = parent.right + gap;
    if right + width + apart > screen.right {
        return parent.left - gap - width;
    }
    right
}

/// Where a panel of `size` that belongs at `(left, top)` goes, so that it keeps `apart` from the
/// ends and sides of `screen`.
fn kept_on(screen: &RECT, (left, top): (i32, i32), size: (i32, i32), apart: i32) -> (i32, i32) {
    let left = left.min(screen.right - size.0 - apart);
    let top = top.min(screen.bottom - size.1 - apart);
    (left.max(screen.left + apart), top.max(screen.top + apart))
}

enum Key {
    Stay,
    Close,
    Chose(usize),
}

/// One open menu.
struct Level<'a> {
    menu: &'a Menu,
    hwnd: HWND,
    scale: f32,
    /// Each row's top and height within the panel, before any scrolling; no height while
    /// folded away.
    rows: Vec<(i32, i32)>,
    /// The first row in view, in a menu taller than its room.
    first: usize,
    /// How tall the panel may be.
    most: i32,
    /// Each row's height when it shows.
    heights: Vec<i32>,
    /// Each item's text, rendered.
    texts: Vec<Option<Pixmap>>,
    /// The shortcuts shown at the right, by row, with how wide each is.
    shortcuts: std::collections::HashMap<usize, (Pixmap, u32)>,
    /// The panel's size, without the shadow.
    size: (i32, i32),
    /// The panel on screen.
    panel: RECT,
    /// Where the panel's top was first put: unfolding may move it up, folding brings it back.
    home: i32,
    hovered: Option<usize>,
    /// The parent's row this submenu opened from.
    from: Option<usize>,
    surface: Option<Surface>,
    glass: std::cell::RefCell<crate::glass::Glass>,
}

impl<'a> Level<'a> {
    fn open(menu: &'a Menu, scale: f32, from: Option<usize>) -> Option<Self> {
        let px = |v: f32| (v * scale).round() as i32;
        let style = text::Style {
            size: 13.0 * scale,
            bold: false,
        };
        let mut heights = Vec::new();
        let mut texts = Vec::new();
        let mut shortcuts = std::collections::HashMap::new();
        let mut widest = 0;
        let mut y = px(PAD);
        let led = menu.led();
        for entry in &menu.entries {
            match entry {
                Entry::Item(item) => {
                    // Devices have long names; cut short, as the menu would grow too wide.
                    let room = if item.badge { 230.0 } else { 420.0 };
                    let rendered = text::render(&item.text, &style, px(room) as u32);
                    // A disc takes more room than a check mark, across and down.
                    let h = px(if item.badge { BADGE_ROW } else { ROW });
                    let indent = px(item.words_at(led));
                    let mut indent = indent + if item.lock { px(20.0) } else { 0 };
                    let small = text::Style {
                        size: crate::design::LABEL_TEXT * scale,
                        bold: false,
                    };
                    if let Some(keys) = &item.shortcut
                        && let Some((picture, used)) = text::render(keys, &small, px(160.0) as u32)
                    {
                        indent += px(28.0) + used as i32;
                        shortcuts.insert(texts.len(), (picture, used));
                    }
                    widest =
                        widest.max(indent + rendered.as_ref().map_or(0, |(_, used)| *used as i32));
                    texts.push(rendered.and_then(words));
                    heights.push(h);
                    y += h;
                }
                Entry::Title(title, detail) => {
                    let bold = text::Style {
                        bold: true,
                        ..style
                    };
                    let rendered = text::render(title, &bold, px(420.0) as u32);
                    let aside = detail
                        .as_ref()
                        .and_then(|d| text::render(d, &detail_style(scale), px(420.0) as u32))
                        .map_or(0, |(_, used)| px(24.0) + used as i32);
                    let aside = aside + px(INDENT);
                    widest =
                        widest.max(aside + rendered.as_ref().map_or(0, |(_, used)| *used as i32));
                    texts.push(rendered.and_then(words));
                    heights.push(px(TITLE_ROW));
                    y += px(TITLE_ROW);
                }
                Entry::Switch(title, _) => {
                    let bold = text::Style {
                        bold: true,
                        ..style
                    };
                    let rendered = text::render(title, &bold, px(420.0) as u32);
                    widest = widest
                        .max(px(70.0) + rendered.as_ref().map_or(0, |(_, used)| *used as i32));
                    texts.push(rendered.and_then(words));
                    heights.push(px(CONTROL_ROW));
                    y += px(CONTROL_ROW);
                }
                Entry::Slider(_) => {
                    texts.push(None);
                    heights.push(px(CONTROL_ROW));
                    y += px(CONTROL_ROW);
                }
                Entry::Separator => {
                    texts.push(None);
                    heights.push(px(SEPARATOR));
                    y += px(SEPARATOR);
                }
                Entry::Heading(title) => {
                    let rendered = text::render(title, &heading_style(scale), px(420.0) as u32);
                    let used = rendered.as_ref().map_or(0, |(_, used)| *used as i32);
                    widest = widest.max(px(INDENT) + used);
                    texts.push(rendered.and_then(words));
                    // A little air above it, as it starts a new part of the menu.
                    let h = if y > px(PAD) { px(24.0) } else { px(20.0) };
                    heights.push(h);
                    y += h;
                }
                Entry::Fold(title, _) => {
                    let rendered = text::render(title, &heading_style(scale), px(420.0) as u32);
                    widest = widest
                        .max(px(38.0) + rendered.as_ref().map_or(0, |(_, used)| *used as i32));
                    texts.push(rendered.and_then(words));
                    heights.push(px(ROW));
                    y += px(ROW);
                }
            }
        }
        let has_submenu = menu
            .entries
            .iter()
            .any(|e| matches!(e, Entry::Item(i) if i.submenu.is_some()));
        let least = if led { LEAST.0 } else { LEAST.1 };
        let after = px(INDENT) + if has_submenu { px(18.0) } else { 0 };
        let width = (px(PAD) * 2 + widest + after).max(px(least));
        let slides = menu.entries.iter().any(|e| matches!(e, Entry::Slider(_)));
        let width = if slides { width.max(px(260.0)) } else { width };
        // A menu with a switch is a status menu: not a sliver while it has little to list.
        let switches = menu.entries.iter().any(|e| matches!(e, Entry::Switch(..)));
        let width = if switches {
            width.max(px(230.0))
        } else {
            width
        };
        let (rows, height) = lay_out(menu, &heights, px(PAD));
        let hwnd = crate::win::popup(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("MacbarMenu"),
            w!("Macbar"),
        )
        .ok()?;
        Some(Self {
            menu,
            hwnd,
            scale,
            rows,
            first: 0,
            most: height,
            heights,
            texts,
            shortcuts,
            size: (width, height),
            panel: RECT::default(),
            home: 0,
            hovered: None,
            from,
            surface: None,
            glass: std::cell::RefCell::new(crate::glass::Glass::new(crate::glass::PANEL)),
        })
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    /// Leaves its picture to fade as the menu closes.
    fn fade_away(&mut self) {
        let m = self.margin();
        let position = POINT {
            x: self.panel.left - m,
            y: self.panel.top - m,
        };
        let new = crate::glass::Glass::new(crate::glass::PANEL);
        let glass = self.glass.replace(new);
        crate::fade::away(self.surface.take(), position, vec![glass], 1.0);
    }

    fn pad(&self) -> i32 {
        self.px(PAD)
    }

    fn margin(&self) -> i32 {
        self.px(16.0)
    }

    fn panel_width(&self) -> i32 {
        self.size.0
    }

    /// Keeps the panel to `most` pixels tall, the rows past that to be scrolled to, and makes
    /// the bitmap it's shown with.
    fn fit(&mut self, most: i32) {
        self.most = most;
        self.size.1 = self.size.1.min(most);
        let margin = 2 * self.margin();
        self.surface = Surface::new((self.size.0 + margin) as u32, (self.size.1 + margin) as u32);
    }

    /// What shows of the rows.
    fn view(&self) -> View {
        view(
            &self.rows,
            self.first,
            self.size.1,
            self.pad(),
            self.px(ARROW),
        )
    }

    /// Where `row` is in the panel, its top and height; None while it's folded or scrolled away.
    fn place_of(&self, row: usize) -> Option<(i32, i32)> {
        self.view().place(self.rows[row])
    }

    /// Which way the arrow at screen point `pt` scrolls: -1 for up, 1 for down, 0 for none.
    fn arrow_at(&self, pt: POINT) -> i32 {
        let (y, view) = (pt.y - self.panel.top, self.view());
        i32::from(y >= view.bottom) - i32::from(y < view.top)
    }

    /// Scrolls by `rows`, up when below 0, without drawing. Returns whether there was more
    /// that way.
    fn scroll(&mut self, rows: i32) -> bool {
        let last = last_first(&self.rows, self.size.1, self.pad(), self.px(ARROW));
        let before = self.first.min(last);
        self.first = before.saturating_add_signed(rows as isize).min(last);
        self.first != before
    }

    /// The row a panel's height from the one marked, `down` or up, or the last there is.
    fn paged(&self, down: bool) -> Option<usize> {
        let far = match most_offset(&self.rows, self.size.1, self.pad()) {
            // All of it shows: a page is the whole menu.
            0 => self.size.1,
            _ => self.size.1 - 2 * self.px(ARROW) - self.px(ROW),
        };
        let at = self.hovered.map_or(0, |row| self.rows[row].0);
        let mut rows = (0..self.rows.len()).filter(|&row| self.menu.selectable(row));
        match down {
            true => rows.rfind(|&row| self.rows[row].0 <= at + far),
            false => rows.find(|&row| self.rows[row].0 >= at - far),
        }
    }

    /// Marks `row`, which the keys moved to, scrolling to where it's in view.
    fn go_to(&mut self, row: Option<usize>) {
        let before = self.view();
        if let Some(row) = row
            && self.place_of(row).is_none()
        {
            if self.rows[row].0 - before.offset < before.top {
                // With the heading over it when it's the first there is.
                let first = self.menu.next_selectable(None, true) == Some(row);
                self.first = if first { 0 } else { row };
            } else {
                while self.place_of(row).is_none() && self.scroll(1) {}
            }
        }
        if self.hovered != row || self.view() != before {
            self.hovered = row;
            self.draw();
        }
    }

    fn place_at(&mut self, anchor: &Anchor) {
        let screen = crate::shell::screen_at(anchor.point).monitor;
        self.fit(room(anchor, &screen, self.px(APART)));
        let (width, height) = self.size;
        let left = match anchor.align {
            Align::Left => anchor.point.x,
            Align::Centre => anchor.point.x - width / 2,
            Align::Right => anchor.point.x - width,
        };
        let top = match anchor.edge {
            Edge::Top => anchor.point.y,
            Edge::Bottom => anchor.point.y - height,
        };
        self.place(left, top, &screen);
    }

    /// Puts the panel's corner at `(left, top)`, kept on `screen`, and shows it.
    fn place(&mut self, left: i32, top: i32, screen: &RECT) {
        let (width, height) = self.size;
        let (left, top) = kept_on(screen, (left, top), self.size, self.px(APART));
        self.panel = RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        self.home = top;
        self.draw();
        // Above every window, even ones that also stay on top (Task Manager).
        crate::win::raise(self.hwnd, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        self.glass.borrow().restack(self.hwnd);
    }

    /// Where the switch in a title row stands, from the panel's left edge, and its size.
    fn switch_place(&self) -> (f32, f32, f32) {
        let s = self.scale;
        let (width, height) = crate::design::SWITCH;
        let (width, height) = (width * s, height * s);
        let end = (PAD + INDENT) * s;
        (self.size.0 as f32 - width - end, width, height)
    }

    /// Flips the fold in `row`, resizing the panel to the rows left showing.
    fn unfold(&mut self, row: usize) -> bool {
        let Some(Entry::Fold(_, fold)) = self.menu.entries.get(row) else {
            return false;
        };
        fold.on.set(!fold.on.get());
        let (rows, height) = lay_out(self.menu, &self.heights, self.pad());
        let height = height.min(self.most);
        let margin = 2 * self.margin();
        let Some(surface) = Surface::new((self.size.0 + margin) as u32, (height + margin) as u32)
        else {
            fold.on.set(!fold.on.get());
            return true;
        };
        (fold.change)(fold.on.get());
        self.surface = Some(surface);
        self.rows = rows;
        self.size.1 = height;
        let screen = crate::shell::screen_at(POINT {
            x: self.panel.left,
            y: self.panel.top,
        })
        .monitor;
        let at = (self.panel.left, self.home);
        self.panel.top = kept_on(&screen, at, self.size, self.px(APART)).1;
        self.panel.bottom = self.panel.top + height;
        self.draw();
        true
    }

    /// Flips the fold in `row`, or its switch if screen point `pt` is on it.
    fn toggle(&mut self, row: usize, pt: POINT) -> bool {
        let top = self.panel.top;
        if self.unfold(row) {
            // The panel moved from under the pointer: what's lit would be the wrong row.
            if self.panel.top != top {
                self.set_hovered(None);
            }
            return true;
        }
        let Some(Entry::Switch(_, switch)) = self.menu.entries.get(row) else {
            return false;
        };
        let (left, width, _) = self.switch_place();
        let x = (pt.x - self.panel.left) as f32;
        if x < left || x > left + width {
            return false;
        }
        switch.on.set(!switch.on.get());
        (switch.change)(switch.on.get());
        self.draw();
        true
    }

    /// The slider's track from left to right, in pixels from the panel's left edge.
    fn track(&self) -> (f32, f32) {
        let s = self.scale;
        (36.0 * s, self.size.0 as f32 - 42.0 * s)
    }

    /// Whether screen point `pt` is on the slider in `row`: its track, or the knob hanging
    /// over either end. The speakers beside it aren't buttons.
    fn on_track(&self, row: usize, pt: POINT) -> bool {
        let (left, right) = self.track();
        let x = (pt.x - self.panel.left) as f32;
        self.menu.slider_at(row).is_some() && x >= left && x <= right
    }

    /// Moves the slider in `row` to screen point `pt`.
    fn slide(&self, row: usize, pt: POINT) {
        let Some(slider) = self.menu.slider_at(row) else {
            return;
        };
        let (left, right) = self.track();
        let x = (pt.x - self.panel.left) as f32;
        let level = crate::design::slider_at(x, left, right - left, self.scale);
        if level != slider.level.get() {
            slider.level.set(level);
            (slider.change)(level);
            self.draw();
        }
    }

    /// The row at screen point `pt`: Some(None) over the panel but not on an item.
    fn hit(&self, pt: POINT) -> Option<Option<usize>> {
        let p = self.panel;
        if pt.x < p.left || pt.x >= p.right || pt.y < p.top || pt.y >= p.bottom {
            return None;
        }
        let y = pt.y - p.top;
        let view = self.view();
        Some(self.rows.iter().position(|&row| {
            view.place(row)
                .is_some_and(|(top, h)| y >= top && y < top + h)
        }))
    }

    fn set_hovered(&mut self, row: Option<usize>) {
        if self.hovered != row {
            self.hovered = row;
            self.draw();
        }
    }

    fn draw(&self) {
        let Some(surface) = &self.surface else { return };
        let (sw, sh) = surface.size();
        let Some(canvas) = self.paint(sw, sh) else {
            return;
        };
        let s = self.scale;
        let margin = self.margin();
        let position = POINT {
            x: self.panel.left - margin,
            y: self.panel.top - margin,
        };
        let bar = crate::glass::Bar {
            left: margin as f32,
            top: margin as f32,
            width: self.size.0 as f32,
            height: self.size.1 as f32,
            radius: RADIUS * s,
        };
        surface.present(self.hwnd, &canvas, position);
        self.glass.borrow_mut().sync_panel(
            self.hwnd,
            position,
            (canvas.width(), canvas.height()),
            bar,
        );
    }

    /// The menu's picture, its shadow's room around the panel included.
    fn paint(&self, sw: u32, sh: u32) -> Option<Pixmap> {
        let mut canvas = Pixmap::new(sw, sh)?;
        let s = self.scale;
        let m = self.margin() as f32;
        let (width, height) = (self.size.0 as f32, self.size.1 as f32);
        let mut paint = Paint::default();
        let id = Transform::identity();

        // A soft shadow, a little below the panel; over glass, which draws the shadow, the
        // panel and its edge, the panel is only kept clickable.
        let glass = self.glass.borrow().shows();
        if !glass {
            crate::render::shadow(
                &mut canvas,
                m,
                m,
                width,
                height,
                RADIUS * s,
                crate::render::Shadow {
                    steps: 8,
                    spread: 1.5 * s,
                    drop: 4.0 * s,
                    alpha: 9,
                },
            );
        }
        let panel = rounded_rect(m + 0.5, m + 0.5, width - 1.0, height - 1.0, RADIUS * s)?;
        if glass {
            paint.set_color(Color::from_rgba8(0, 0, 0, 1));
            canvas.fill_shape(&panel, &paint);
        } else {
            paint.set_color(crate::theme::sheet());
            canvas.fill_shape(&panel, &paint);
            crate::render::edge(&mut canvas, &panel, 44);
        }

        let pad = self.pad() as f32;
        let line = |canvas: &mut Pixmap, points: &[(f32, f32)], width: f32, colour: Color| {
            let mut path = PathBuilder::new();
            path.move_to(points[0].0, points[0].1);
            for &(x, y) in &points[1..] {
                path.line_to(x, y);
            }
            let Some(path) = path.finish() else { return };
            let mut paint = Paint::default();
            paint.set_color(colour);
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            canvas.stroke_shape(&path, &paint, &stroke);
        };
        // Headings are small: on light glass, half as dark as the rest would be hard to read.
        let grey = crate::theme::faint();
        let view = self.view();
        let led = self.menu.led();
        // The arrows, where there are more rows than there's room for.
        let more = [
            (view.top > 0, view.top as f32 / 2.0, 1.0),
            (
                view.bottom < self.size.1,
                height - (height - view.bottom as f32) / 2.0,
                -1.0,
            ),
        ];
        for (_, y, up) in more.into_iter().filter(|(shows, ..)| *shows) {
            let (x, y, up) = (m + width / 2.0, m + y, up * 2.0 * s);
            let chevron = [(x - 5.0 * s, y + up), (x, y - up), (x + 5.0 * s, y + up)];
            line(&mut canvas, &chevron, 1.6 * s, crate::theme::ink(150));
        }
        for (row, entry) in self.menu.entries.iter().enumerate() {
            let Some((top, h)) = view.place(self.rows[row]) else {
                continue;
            };
            let top = m + top as f32;
            let h = h as f32;
            let mid = top + h / 2.0;
            match entry {
                Entry::Separator => {
                    if let Some(rule) = tiny_skia::Rect::from_xywh(
                        m + pad + RULE * s,
                        (mid - 0.5).round(),
                        width - 2.0 * (pad + RULE * s),
                        1.0,
                    ) {
                        paint.set_color(crate::theme::line());
                        canvas.fill_rect(rule, &paint, id, None);
                    }
                }
                Entry::Heading(_) => {
                    if let Some(glyphs) = &self.texts[row] {
                        // Its text sits low in its row, close to the items it names.
                        crate::render::blit_text(
                            &mut canvas,
                            glyphs,
                            m + pad + INDENT * s,
                            top + h - 4.0 * s - glyphs.height() as f32,
                            grey,
                        );
                    }
                }
                Entry::Fold(_, fold) => {
                    let lit = self.hovered == Some(row);
                    if lit
                        && let Some(shape) =
                            rounded_rect(m + pad, top, width - 2.0 * pad, h, MARK_RADIUS * s)
                    {
                        paint.set_color(crate::theme::accent_row(255));
                        canvas.fill_shape(&shape, &paint);
                    }
                    if let Some(glyphs) = &self.texts[row] {
                        crate::render::blit_text_on(
                            &mut canvas,
                            glyphs,
                            (m + pad + INDENT * s).floor(),
                            (mid - glyphs.height() as f32 / 2.0).round(),
                            if lit { 1.0 } else { grey },
                            lit,
                        );
                    }
                    let ink = if lit {
                        Color::WHITE
                    } else {
                        crate::theme::ink(128)
                    };
                    let right = m + width - pad - 9.0 * s;
                    // Down while its rows show, on to the right while they're folded away.
                    let chevron = if fold.on.get() {
                        [
                            (right - 6.5 * s, mid - 2.0 * s),
                            (right - 2.0 * s, mid + 2.0 * s),
                            (right + 2.5 * s, mid - 2.0 * s),
                        ]
                    } else {
                        [
                            (right - 3.5 * s, mid - 4.5 * s),
                            (right + 0.5 * s, mid),
                            (right - 3.5 * s, mid + 4.5 * s),
                        ]
                    };
                    line(&mut canvas, &chevron, 1.6 * s, ink);
                }
                Entry::Title(_, detail) => {
                    if let Some((glyphs, used)) = detail
                        .as_ref()
                        .and_then(|d| text::render(d, &detail_style(s), width as u32))
                    {
                        crate::render::blit_text(
                            &mut canvas,
                            &glyphs,
                            (m + width - pad - INDENT * s - used as f32).floor(),
                            (mid - glyphs.height() as f32 / 2.0).round(),
                            crate::theme::faint(),
                        );
                    }
                    if let Some(glyphs) = &self.texts[row] {
                        crate::render::blit_text(
                            &mut canvas,
                            glyphs,
                            m + pad + INDENT * s,
                            (mid - glyphs.height() as f32 / 2.0).round(),
                            1.0,
                        );
                    }
                }
                Entry::Switch(_, switch) => {
                    if let Some(glyphs) = &self.texts[row] {
                        crate::render::blit_text(
                            &mut canvas,
                            glyphs,
                            m + pad + INDENT * s,
                            (mid - glyphs.height() as f32 / 2.0).round(),
                            1.0,
                        );
                    }
                    let (left, ..) = self.switch_place();
                    crate::design::switch(&mut canvas, m + left, mid, s, switch.on.get());
                }
                Entry::Slider(slider) => {
                    let ink = crate::theme::ink(220);
                    let speaker = crate::glyphs::speaker;
                    speaker(&mut canvas, m + 13.0 * s, mid, s, ink, 0, false);
                    speaker(&mut canvas, m + width - 31.0 * s, mid, s, ink, 3, false);
                    let (left, right) = self.track();
                    let (left, w) = (m + left, right - left);
                    let level = slider.level.get();
                    crate::design::slider(&mut canvas, (left, w, mid), s, level);
                }
                Entry::Item(item) => {
                    let lit = self.hovered == Some(row) && item.enabled;
                    if lit {
                        if let Some(shape) =
                            rounded_rect(m + pad, top, width - 2.0 * pad, h, MARK_RADIUS * s)
                        {
                            paint.set_color(crate::theme::accent_row(255));
                            canvas.fill_shape(&shape, &paint);
                        }
                    }
                    let opacity = if item.enabled || item.info { 1.0 } else { 0.48 };
                    let x = m + pad;
                    // White on the accent of the row under the pointer, otherwise in ink.
                    let mut ink = if lit {
                        Color::WHITE
                    } else {
                        crate::theme::ink(255)
                    };
                    // A greyed item's check mark and arrow are as faint as its words.
                    ink.apply_opacity(opacity);
                    if item.badge {
                        let disc = if lit && item.checked.get() {
                            Color::from_rgba8(255, 255, 255, 65)
                        } else if item.checked.get() {
                            crate::theme::accent_row(255)
                        } else {
                            crate::theme::ink(if lit { 70 } else { 36 })
                        };
                        if let Some(shape) = PathBuilder::from_circle(x + 21.0 * s, mid, 12.0 * s) {
                            paint.set_color(disc);
                            canvas.fill_shape(&shape, &paint);
                        }
                        if let Some(picture) = item.icon.and_then(|icon| icon_picture(icon, s)) {
                            let half = picture.width() as f32 / 2.0;
                            crate::render::blit_text_on(
                                &mut canvas,
                                &picture,
                                x + 21.0 * s - half,
                                mid - half,
                                opacity,
                                lit || item.checked.get(),
                            );
                        }
                    } else if item.checked.get() {
                        let at = x + (INDENT + ICON / 2.0) * s;
                        crate::signs::draw(&mut canvas, Sign::Check, at, mid, ICON * s, ink);
                    }
                    if let Some(picture) = &item.picture {
                        let half = picture.width() as f32 / 2.0;
                        let px = (x + (item.picture_at() + 8.0) * s - half).round();
                        let py = (mid - half).round();
                        if item.shape {
                            crate::render::blit_text_on(&mut canvas, picture, px, py, opacity, lit);
                        } else {
                            crate::render::blit(&mut canvas, picture, px, py, opacity);
                        }
                    } else if let Some(icon) = item.icon
                        && !item.badge
                        && let Some(picture) = icon_picture(icon, s)
                    {
                        let half = picture.width() as f32 / 2.0;
                        let (x, y) = (x + (INDENT + ICON / 2.0) * s - half, mid - half);
                        crate::render::blit_text_on(&mut canvas, &picture, x, y, opacity, lit);
                    }
                    if let Some(glyphs) = &self.texts[row] {
                        let (tx, ty) = (
                            x + item.words_at(led) * s,
                            (mid - glyphs.height() as f32 / 2.0 - 0.7 * s).round(),
                        );
                        crate::render::blit_text_on(
                            &mut canvas,
                            glyphs,
                            tx.floor(),
                            ty,
                            opacity,
                            lit,
                        );
                    }
                    if let Some((keys, used)) = self.shortcuts.get(&row) {
                        let right = m + width - pad - INDENT * s;
                        let ty = (mid - keys.height() as f32 / 2.0 - 0.7 * s).round();
                        let faint = if lit { 0.85 } else { crate::theme::faint() };
                        let left = (right - *used as f32).floor();
                        crate::render::blit_text_on(
                            &mut canvas,
                            keys,
                            left,
                            ty,
                            opacity * faint,
                            lit,
                        );
                    }
                    if item.lock
                        && let Some(picture) = icon_picture(Icon::Sign(Sign::Lock), s * 0.85)
                    {
                        let half = picture.width() as f32 / 2.0;
                        crate::render::blit_text_on(
                            &mut canvas,
                            &picture,
                            m + width - pad - 11.0 * s - half,
                            mid - half,
                            if lit { 0.85 } else { 0.55 },
                            lit,
                        );
                    }
                    if item.submenu.is_some() {
                        let at = m + width - pad - (INDENT + 6.0) * s;
                        crate::signs::draw(&mut canvas, Sign::Right, at, mid, 12.0 * s, ink);
                    }
                }
            }
        }
        Some(canvas)
    }
}

impl Drop for Level<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// How tall a menu at `anchor` may be, keeping `gap` from the ends of `screen`. One that hangs
/// from near the top, as those of the menu bar do, leaves the bar in view; any other can move
/// to where it has the whole screen.
fn room(anchor: &Anchor, screen: &RECT, gap: i32) -> i32 {
    let whole = screen.bottom - screen.top;
    let below = screen.bottom - anchor.point.y;
    match anchor.edge {
        Edge::Top if below * 4 >= whole * 3 => below - gap,
        _ => whole - 2 * gap,
    }
}

/// What shows of a menu's rows, which may be more than its panel has room for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    /// How far the rows are scrolled up.
    offset: i32,
    /// Rows show between these, from the panel's top; an end with more rows past it has an
    /// arrow there.
    top: i32,
    bottom: i32,
}

impl View {
    /// Where a row's `(top, height)` is in the panel; None for one that's folded away or not
    /// all in view.
    fn place(&self, (top, h): (i32, i32)) -> Option<(i32, i32)> {
        let top = top - self.offset;
        (h > 0 && top >= self.top && top + h <= self.bottom).then_some((top, h))
    }
}

/// How far `rows` can scroll in a panel `height` tall: 0 if they all fit.
fn most_offset(rows: &[(i32, i32)], height: i32, pad: i32) -> i32 {
    let end = rows.last().map_or(0, |&(top, h)| top + h);
    (end + pad - height).max(0)
}

/// What shows of `rows` in a panel `height` tall once they're scrolled to row `first`, with
/// arrows `arrow` tall.
fn view(rows: &[(i32, i32)], first: usize, height: i32, pad: i32, arrow: i32) -> View {
    let most = most_offset(rows, height, pad);
    let offset = match rows.get(first) {
        Some(&(top, _)) if first > 0 => (top - arrow).clamp(0, most),
        _ => 0,
    };
    View {
        offset,
        top: if offset > 0 { arrow } else { 0 },
        bottom: if offset < most {
            height - arrow
        } else {
            height
        },
    }
}

/// The furthest row `view` can be scrolled to: the last one is in view from there.
fn last_first(rows: &[(i32, i32)], height: i32, pad: i32, arrow: i32) -> usize {
    match most_offset(rows, height, pad) {
        0 => 0,
        most => (rows.iter())
            .position(|&(top, _)| top - arrow >= most)
            .unwrap_or(rows.len().saturating_sub(1)),
    }
}

/// Each row's top and height, and the panel's height, with folded rows taking no room.
fn lay_out(menu: &Menu, heights: &[i32], pad: i32) -> (Vec<(i32, i32)>, i32) {
    let mut y = pad;
    let rows = heights
        .iter()
        .enumerate()
        .map(|(row, &h)| {
            let h = if menu.hidden(row) { 0 } else { h };
            let top = y;
            y += h;
            (top, h)
        })
        .collect();
    (rows, y + pad)
}

/// Rendered text cut to its words, so drawing a row copies no empty room after them.
fn words((picture, used): (Pixmap, u32)) -> Option<Pixmap> {
    picture.clone_rect(IntRect::from_xywh(0, 0, used.max(1), picture.height())?)
}

/// A small title over part of a menu.
fn heading_style(scale: f32) -> text::Style {
    text::Style {
        size: crate::design::LABEL_TEXT * scale,
        bold: true,
    }
}

/// The grey word beside a menu's title.
fn detail_style(scale: f32) -> text::Style {
    text::Style {
        size: crate::design::LABEL_TEXT * scale,
        bold: false,
    }
}

/// `icon` drawn in white on a small clear square, `s` being the display scale.
pub fn icon_picture(icon: Icon, s: f32) -> Option<Pixmap> {
    let size = (18.0 * s).ceil() as u32;
    let mut canvas = Pixmap::new(size, size)?;
    let (cx, cy) = (size as f32 / 2.0, size as f32 / 2.0);
    if let Icon::Device(kind) = icon {
        // The same sign as in the menu bar.
        crate::glyphs::device(&mut canvas, kind, cx, cy, s, Color::WHITE);
        return Some(canvas);
    }
    if let Icon::Sign(sign) = icon {
        crate::signs::draw(&mut canvas, sign, cx, cy, ICON * s, Color::WHITE);
        return Some(canvas);
    }
    let white = {
        let mut paint = Paint::default();
        paint.set_color(Color::WHITE);
        paint
    };
    let pen = |width: f32| Stroke {
        width: width * s,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    // An arc around the centre, `from` and `to` in degrees counter-clockwise from the right.
    let mut stroke = PathBuilder::new();
    let mut fill = PathBuilder::new();
    let mut width = 1.4;
    match icon {
        Icon::Device(_) | Icon::Sign(_) => {}
        Icon::Gear => {
            // Eight square teeth around a ring with a hole.
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                let (dx, dy) = (a.cos(), a.sin());
                let (nx, ny) = (-dy, dx);
                let (inner, outer, half) = (3.5 * s, 6.6 * s, 1.35 * s);
                fill.move_to(cx + dx * inner + nx * half, cy + dy * inner + ny * half);
                fill.line_to(cx + dx * outer + nx * half, cy + dy * outer + ny * half);
                fill.line_to(cx + dx * outer - nx * half, cy + dy * outer - ny * half);
                fill.line_to(cx + dx * inner - nx * half, cy + dy * inner - ny * half);
                fill.close();
            }
            crate::render::arc(&mut stroke, cx, cy, 3.6 * s, 0.0, 360.0, 24);
            width = 2.6;
        }
        Icon::Store => {
            if let Some(bag) = rounded_rect(cx - 5.5 * s, cy - 2.5 * s, 11.0 * s, 9.0 * s, 2.0 * s)
            {
                stroke.push_path(&bag);
            }
            crate::render::arc(&mut stroke, cx, cy - 2.5 * s, 3.0 * s, 0.0, 180.0, 16);
        }
        Icon::Activity => {
            let points = [
                (-6.5, 0.0),
                (-3.5, 0.0),
                (-1.5, -5.0),
                (1.5, 5.0),
                (3.5, 0.0),
                (6.5, 0.0),
            ];
            stroke.move_to(cx + points[0].0 * s, cy + points[0].1 * s);
            for (x, y) in &points[1..] {
                stroke.line_to(cx + x * s, cy + y * s);
            }
        }
        Icon::ForceQuit => {
            crate::render::arc(&mut stroke, cx, cy, 6.3 * s, 0.0, 360.0, 24);
            let r = 2.6 * s;
            stroke.move_to(cx - r, cy - r);
            stroke.line_to(cx + r, cy + r);
            stroke.move_to(cx + r, cy - r);
            stroke.line_to(cx - r, cy + r);
            width = 1.3;
        }
        Icon::Globe => {
            crate::render::arc(&mut stroke, cx, cy, 6.2 * s, 0.0, 360.0, 32);
            if let Some(middle) =
                tiny_skia::Rect::from_xywh(cx - 2.8 * s, cy - 6.2 * s, 5.6 * s, 12.4 * s)
                    .and_then(PathBuilder::from_oval)
            {
                stroke.push_path(&middle);
            }
            stroke.move_to(cx - 6.2 * s, cy);
            stroke.line_to(cx + 6.2 * s, cy);
            width = 1.1;
        }
        Icon::Address => {
            if let Some(device) =
                rounded_rect(cx - 5.5 * s, cy - 6.0 * s, 11.0 * s, 7.5 * s, 2.0 * s)
            {
                stroke.push_path(&device);
            }
            stroke.move_to(cx, cy + 1.5 * s);
            stroke.line_to(cx, cy + 5.0 * s);
            stroke.move_to(cx - 6.0 * s, cy + 5.0 * s);
            stroke.line_to(cx + 6.0 * s, cy + 5.0 * s);
            width = 1.3;
        }
        Icon::Trophy => {
            // The cup, its two handles, the stem and the foot.
            fill.move_to(cx - 3.5 * s, cy - 6.0 * s);
            fill.line_to(cx + 3.5 * s, cy - 6.0 * s);
            fill.line_to(cx + 3.5 * s, cy - 2.0 * s);
            fill.cubic_to(
                cx + 3.5 * s,
                cy + 2.5 * s,
                cx - 3.5 * s,
                cy + 2.5 * s,
                cx - 3.5 * s,
                cy - 2.0 * s,
            );
            fill.close();
            crate::render::arc(
                &mut stroke,
                cx - 3.5 * s,
                cy - 2.8 * s,
                2.3 * s,
                90.0,
                270.0,
                12,
            );
            crate::render::arc(
                &mut stroke,
                cx + 3.5 * s,
                cy - 2.8 * s,
                2.3 * s,
                -90.0,
                90.0,
                12,
            );
            stroke.move_to(cx, cy + 1.0 * s);
            stroke.line_to(cx, cy + 4.5 * s);
            stroke.move_to(cx - 3.0 * s, cy + 5.5 * s);
            stroke.line_to(cx + 3.0 * s, cy + 5.5 * s);
            width = 1.2;
        }
        Icon::Wifi(bars) => {
            let solid = Color::WHITE;
            let faint = Color::from_rgba8(255, 255, 255, 90);
            crate::glyphs::wifi(&mut canvas, cx, cy, s * 0.85, bars, solid, faint);
        }
    }
    if let Some(path) = fill.finish() {
        canvas.fill_shape(&path, &white);
    }
    if let Some(path) = stroke.finish() {
        canvas.stroke_shape(&path, &white, &pen(width));
    }
    Some(canvas)
}

/// The menus handle their input in `show`'s loop; their windows do nothing themselves.
unsafe extern "system" fn menu_proc(
    hwnd: HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn register_class() {
    crate::win::register(crate::win::class(w!("MacbarMenu"), menu_proc));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Menu {
        let mut menu = Menu::new();
        menu.add(1, "One");
        menu.separator();
        menu.add(2, "Off").enabled(false);
        menu.add(3, "Three");
        menu
    }

    #[test]
    fn keys_skip_separators_and_greyed_items_and_wrap() {
        let menu = sample();
        assert_eq!(menu.next_selectable(None, true), Some(0));
        assert_eq!(menu.next_selectable(Some(0), true), Some(3));
        assert_eq!(menu.next_selectable(Some(3), true), Some(0));
        assert_eq!(menu.next_selectable(None, false), Some(3));
        assert_eq!(menu.next_selectable(Some(0), false), Some(3));
    }

    #[test]
    fn nothing_to_land_on_in_a_menu_of_greyed_items() {
        let mut menu = Menu::new();
        menu.add(1, "Off").enabled(false);
        menu.separator();
        assert_eq!(menu.next_selectable(None, true), None);
    }

    #[test]
    fn letters_go_to_the_next_item_that_starts_with_them() {
        let mut menu = Menu::new();
        menu.heading("Settings");
        menu.add(1, "Open");
        menu.add(2, "Quit").enabled(false);
        menu.add(3, "Settings…");
        menu.separator();
        menu.add(4, "Quick Look");
        menu.add(5, "Show in File Explorer");
        menu.fold("Other Networks", false, |_| {});
        menu.add(6, "Quiet Café");
        // The next one from here on, and round; what's greyed or folded away is passed over.
        assert_eq!(menu.named(None, "s"), Some(3));
        assert_eq!(menu.named(Some(3), "s"), Some(6));
        assert_eq!(menu.named(Some(6), "s"), Some(3));
        assert_eq!(menu.named(None, "q"), Some(5));
        assert_eq!(menu.named(Some(5), "q"), Some(5));
        assert_eq!(menu.named(Some(1), "o"), Some(7));
        assert_eq!(menu.named(None, "z"), None);
        // More letters can stay where the first one led, or go further.
        assert_eq!(menu.named(Some(3), "se"), Some(3));
        assert_eq!(menu.named(Some(3), "sh"), Some(6));
        assert_eq!(menu.named(Some(3), "ss"), None);
        assert_eq!(Menu::new().named(None, "a"), None);
    }

    #[test]
    fn a_menu_and_its_submenu_stay_on_the_screen() {
        let screens = [(1366, 768, 1.0), (1280, 800, 1.25), (1920, 1080, 2.0f32)];
        for (right, bottom, s) in screens {
            // Beside another screen, so that its edges aren't 0.
            let screen = RECT {
                left: -right,
                top: 100,
                right: 0,
                bottom: 100 + bottom,
            };
            let px = |v: f32| (v * s).round() as i32;
            let apart = px(APART);
            let most = bottom - 2 * apart;
            for (w, h) in [(px(150.0), px(41.0)), (px(500.0), most)] {
                for at in [
                    (-right, 100),
                    (-1, 99 + bottom),
                    (-right / 2, 400),
                    (90, -90),
                ] {
                    let (left, top) = kept_on(&screen, at, (w, h), apart);
                    assert!(left >= screen.left + apart && left + w <= screen.right - apart);
                    assert!(top >= screen.top + apart && top + h <= screen.bottom - apart);
                }
            }
            // The submenu of the Dock's last icon opens to the left, and touches nothing.
            let (w, sub) = (px(258.0), px(200.0));
            let parent = |left: i32| RECT {
                left,
                top: 300,
                right: left + w,
                bottom: 500,
            };
            let last = parent(-apart - w);
            assert_eq!(beside(&last, sub, 2, apart, &screen) + sub + 2, last.left);
            let first = parent(-right + apart);
            assert_eq!(beside(&first, sub, 2, apart, &screen), first.right + 2);
        }
    }

    #[test]
    fn page_up_and_down_go_through_a_long_menu_and_stop_at_its_ends() {
        let mut menu = Menu::new();
        for i in 0..40 {
            menu.add(i, "Item");
        }
        // As tall as a 1366 by 768 screen lets it be.
        let mut level = short(&menu, 752);
        let mut seen = Vec::new();
        for down in [true, true, true, false, false, false] {
            level.go_to(level.paged(down));
            let row = level.hovered.unwrap();
            assert!(level.place_of(row).is_some(), "{row}");
            seen.push(row);
        }
        assert_eq!(seen, [23, 39, 39, 16, 0, 0]);
        let menu = sample();
        let mut level = short(&menu, 110);
        level.go_to(level.paged(true));
        assert_eq!(level.hovered, Some(3));
        level.go_to(level.paged(false));
        assert_eq!(level.hovered, Some(0));
    }

    /// Whether what's faint can still be read where there's no glass, on the sheet and on the
    /// marked row: 4.5 to 1 for words, 3 to 1 for signs.
    #[test]
    fn a_menu_without_glass_can_be_read() {
        let share = |c: f32| match c {
            c if c <= 0.04045 => c / 12.92,
            c => ((c + 0.055) / 1.055).powf(2.4),
        };
        let light =
            |c: [f32; 3]| 0.2126 * share(c[0]) + 0.7152 * share(c[1]) + 0.0722 * share(c[2]) + 0.05;
        let of = |c: Color| [c.red(), c.green(), c.blue()];
        let contrast = |ink: Color, opacity: f32, on: Color| {
            let (ink, on) = (of(ink), of(on));
            let seen = [0, 1, 2].map(|i| on[i] + (ink[i] - on[i]) * opacity);
            let (a, b) = (light(seen), light(on));
            a.max(b) / a.min(b)
        };
        for dark in [false, true] {
            crate::theme::in_look(dark, || {
                let (ink, sheet) = (crate::theme::ink(255), crate::theme::sheet());
                assert!(contrast(ink, crate::theme::faint(), sheet) >= 4.5);
                // The padlock, and the arrow of a menu that goes on.
                assert!(contrast(ink, 0.55, sheet) >= 3.0);
                assert!(contrast(ink, 150.0 / 255.0, sheet) >= 3.0);
                let row = crate::theme::accent_row(255);
                assert!(contrast(Color::WHITE, 1.0, row) >= 4.5);
                assert!(contrast(Color::WHITE, 0.85, row) >= 3.0);
            });
        }
    }

    /// Draws what the design doesn't show: names too long for their row, on glass and without,
    /// and forty rows on a screen 768 pixels tall.
    #[test]
    #[ignore = "writes target/coast/menu-long-*.png and menu-rows-*.png"]
    fn preview_long() {
        let s = crate::reference::scale();
        register_class();
        let name = "The quarterly report of the committee on names that never seem to end";
        let mut long = Menu::new();
        long.title("Microsoft Visual Studio Code – Insiders");
        long.separator();
        long.heading(name);
        long.add(1, name)
            .icon(Icon::Sign(Sign::File))
            .shortcut("Ctrl Shift Alt F12");
        long.add(2, name).checked(true).enabled(false);
        let mut inner = Menu::new();
        inner.add(9, "Inside");
        long.submenu(name, inner).icon(Icon::Sign(Sign::Folder));
        long.submenu("Nothing in it", Menu::new());
        long.add(3, "A headset whose name goes on and on, far past the menu")
            .badge(Icon::Sign(Sign::Headphones))
            .checked(true)
            .detail("100%".to_owned());
        long.add(4, "A network whose name goes on and on, far past it")
            .badge(Icon::Wifi(2))
            .lock();
        let mut rows = Menu::new();
        rows.heading("Forty of them");
        for i in 0..40 {
            rows.add(i, format!("Row number {i}")).checked(i % 5 == 0);
        }
        for (dark, glass) in [(false, false), (true, false), (false, true), (true, true)] {
            crate::theme::set_dark(dark);
            crate::glass::set_on(glass);
            for (name, menu, marked) in [
                ("menu-long", &long, 8),
                ("menu-long-first", &long, 3),
                ("menu-rows", &rows, 20),
            ] {
                let mut level = Level::open(menu, s, None).unwrap();
                let most = 768 - 2 * level.px(APART);
                level.most = most;
                level.size.1 = level.size.1.min(most);
                level.go_to(Some(marked));
                let m = level.margin();
                let (w, h) = level.size;
                let bar = crate::glass::Bar {
                    left: m as f32,
                    top: m as f32,
                    width: w as f32,
                    height: h as f32,
                    radius: RADIUS * s,
                };
                let picture = level.paint((w + 2 * m) as u32, (h + 2 * m) as u32).unwrap();
                let sheets = [(bar, crate::glass::PANEL)];
                let sheets = if glass { &sheets[..] } else { &[] };
                let name = format!("{name}{}", if glass { "" } else { "-solid" });
                crate::reference::compare(&name, "", &picture, (40, 40), sheets);
            }
        }
        crate::glass::set_on(false);
    }

    /// Draws a menu beside the design's: the top bar's and one of the Dock's, without glass if
    /// `MACBAR_REFERENCE_SOLID` is there.
    #[test]
    #[ignore = "writes target/coast/menu-*.png"]
    fn preview() {
        use crate::reference::{at, scale};
        register_class();
        let solid = std::env::var_os("MACBAR_REFERENCE_SOLID").is_some();
        crate::glass::set_on(!solid);
        let sign = |sign| Icon::Sign(sign);
        let mut system = Menu::new();
        system.add(1, "About Macbar").icon(sign(Sign::Anchor));
        system.separator();
        system.add(2, "Macbar Settings…").icon(sign(Sign::Sliders));
        system.add(3, "Control Center").icon(sign(Sign::Task));
        system
            .add(4, "Spotlight")
            .icon(sign(Sign::Search))
            .shortcut("Win S");
        system.separator();
        system
            .add(5, "Switch to Windows")
            .icon(sign(Sign::Screen))
            .shortcut("Alt /");
        system.add(6, "Quit Macbar").icon(sign(Sign::Power));
        let mut dock = Menu::new();
        dock.title("Claude");
        dock.separator();
        dock.add(1, "Open").icon(sign(Sign::Screen));
        let mut options = Menu::new();
        options.add(9, "Keep in Dock").checked(true);
        dock.submenu("Options", options).icon(sign(Sign::Sliders));
        dock.separator();
        dock.add(2, "Show in File Explorer")
            .icon(sign(Sign::Folder));
        dock.add(3, "Hide").icon(sign(Sign::Moon));
        dock.add(4, "Quit").icon(sign(Sign::Power));
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            for (name, reference, menu, at) in [
                ("menu-system", "menu", &system, (at(10), at(43))),
                ("menu-dock", "dock", &dock, (at(629), at(613))),
            ] {
                let level = Level::open(menu, scale(), None).unwrap();
                let m = level.margin();
                let (w, h) = level.size;
                let bar = crate::glass::Bar {
                    left: m as f32,
                    top: m as f32,
                    width: w as f32,
                    height: h as f32,
                    radius: RADIUS * scale(),
                };
                let picture = level.paint((w + 2 * m) as u32, (h + 2 * m) as u32).unwrap();
                let at = (at.0 - m, at.1 - m);
                let sheets = [(bar, crate::glass::PANEL)];
                let sheets = if solid { &[] } else { &sheets[..] };
                crate::reference::compare(name, reference, &picture, at, sheets);
            }
        }
    }

    #[test]
    #[ignore = "writes pictures of the sound and network menus to the temp folder"]
    fn preview_sound() {
        let mut menu = Menu::new();
        menu.title_with("Ethernet", Some("1 Gbps".to_owned()));
        menu.add(0, "Connected")
            .badge(Icon::Globe)
            .checked(true)
            .info();
        menu.separator();
        menu.heading("Information");
        menu.add(0, "IPv4: 192.168.1.20")
            .badge(Icon::Address)
            .checked(true)
            .info();
        menu.add(0, "Preferred connection")
            .badge(Icon::Trophy)
            .checked(true)
            .info();
        menu.separator();
        menu.add(4, "Network Settings…");
        save(&menu, "macbar-ethernet-menu.png");

        // Invented networks: a look never shows real ones.
        let mut menu = Menu::new();
        menu.switch("Wi-Fi", true, |_| {});
        menu.separator();
        menu.heading("Known Networks");
        menu.add(1, "Home Network")
            .badge(Icon::Wifi(3))
            .checked(true)
            .lock();
        menu.separator();
        menu.fold("Other Networks", true, |_| {});
        menu.add(2, "Cafe Guest").badge(Icon::Wifi(2));
        menu.add(3, "Library").badge(Icon::Wifi(1)).lock();
        menu.add(4, "Other…");
        menu.separator();
        menu.add(5, "Wi-Fi Settings…");
        save(&menu, "macbar-wifi-menu.png");

        let mut menu = Menu::new();
        menu.switch("Wi-Fi", true, |_| {});
        menu.separator();
        menu.heading("Known Networks");
        menu.add(1, "Home Network")
            .badge(Icon::Wifi(3))
            .checked(true)
            .lock();
        menu.separator();
        menu.fold("Other Networks", false, |_| {});
        menu.add(2, "Cafe Guest").badge(Icon::Wifi(2));
        menu.add(3, "Other…");
        menu.separator();
        menu.add(4, "Wi-Fi Settings…");
        save(&menu, "macbar-wifi-folded.png");

        let mut menu = Menu::new();
        menu.switch("Wi-Fi", true, |_| {});
        menu.separator();
        menu.heading("Known Networks");
        menu.add(1, "Home Network").badge(Icon::Wifi(3));
        menu.separator();
        menu.add(4, "Other Networks…");
        menu.heading("Turn on Location to list them here");
        menu.add(2, "Location Settings…");
        menu.separator();
        menu.add(3, "Wi-Fi Settings…");
        save(&menu, "macbar-wifi-hidden.png");

        let mut menu = Menu::new();
        menu.title("Sound");
        menu.slider(0.45, |_| {});
        menu.separator();
        menu.heading("Output");
        menu.add(1, "Speakers")
            .badge(Icon::Sign(Sign::Sound))
            .checked(true);
        menu.add(2, "A headset whose name goes on and on, far past the menu")
            .badge(Icon::Sign(Sign::Headphones));
        menu.add(3, "1 - F27G3xTF").badge(Icon::Sign(Sign::Screen));
        menu.separator();
        menu.add(4, "Sound Settings…");
        save(&menu, "macbar-sound-menu.png");

        let mut menu = Menu::new();
        menu.add(1, "About This PC").icon(Icon::Sign(Sign::Screen));
        menu.separator();
        menu.add(2, "Settings…").icon(Icon::Gear).shortcut("Ctrl+,");
        menu.add(3, "Keep in Dock").checked(true);
        let mut recent = Menu::new();
        recent.add(4, "Notes");
        menu.submenu("Recent Items", recent)
            .icon(Icon::Sign(Sign::Clock));
        menu.add(5, "Force Quit…")
            .icon(Icon::ForceQuit)
            .enabled(false);
        menu.separator();
        menu.add(6, "Lock Screen")
            .icon(Icon::Sign(Sign::Lock))
            .shortcut("Win+L");
        save(&menu, "macbar-plain-menu.png");
    }

    /// Draws `menu` into the temp folder with its last row marked, for a look.
    fn save(menu: &Menu, name: &str) {
        register_class();
        let mut level = Level::open(menu, 1.5, None).unwrap();
        level.hovered = menu.next_selectable(None, false);
        let (w, h) = (level.size.0 as u32 + 48, level.size.1 as u32 + 48);
        let path = std::env::temp_dir().join(name);
        level.paint(w, h).unwrap().save_png(path).unwrap();
    }

    #[test]
    fn folded_rows_are_skipped_and_take_no_room() {
        let mut menu = Menu::new();
        menu.add(1, "Known");
        menu.separator();
        menu.fold("Others", false, |_| {});
        menu.add(2, "One");
        menu.add(3, "Two");
        menu.separator();
        menu.add(4, "Settings");

        assert_eq!(menu.next_selectable(Some(0), true), Some(2));
        assert_eq!(menu.next_selectable(Some(2), true), Some(6));
        assert_eq!(menu.next_selectable(Some(6), false), Some(2));
        let (rows, folded) = lay_out(&menu, &[10; 7], 5);
        assert_eq!((rows[3].1, rows[4].1, rows[5].1), (0, 0, 10));
        assert_eq!(folded, 60);

        let Entry::Fold(_, fold) = &menu.entries[2] else {
            panic!("the third row is the fold");
        };
        fold.on.set(true);
        assert_eq!(menu.next_selectable(Some(2), true), Some(3));
        assert_eq!(lay_out(&menu, &[10; 7], 5).1, 80);
    }

    #[test]
    fn a_check_mark_flips_where_it_is_and_tells_its_change() {
        let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut menu = Menu::new();
        menu.add(1, "Plain").checked(true);
        for (i, on) in [(2, true), (3, false)] {
            let told = told.clone();
            let change = move |on| told.borrow_mut().push((i, on));
            menu.add(0, "Stays").checked(on).stays_open(change);
        }
        menu.add(0, "Greyed")
            .stays_open(|_| panic!("it can't be clicked"));
        let greyed = menu.entries.len() - 1;
        if let Some(Entry::Item(item)) = menu.entries.last_mut() {
            item.enabled(false);
        }

        let drawn = Cell::new(0);
        let flip = |row| menu.flip(row, || drawn.set(drawn.get() + 1));
        assert!(flip(1) && flip(2) && flip(1));
        assert_eq!(*told.borrow(), [(2, false), (3, true), (2, true)]);
        assert_eq!(drawn.get(), 3);
        let checked = |row| menu.item(row).unwrap().checked.get();
        assert!(checked(1) && checked(2));
        // A plain item is chosen instead, and closes the menu.
        assert!(!flip(0) && !flip(greyed) && checked(0) && !checked(greyed));
        assert_eq!(drawn.get(), 3);
    }

    #[test]
    fn a_picture_beside_a_check_mark_has_room_of_its_own() {
        let mut menu = Menu::new();
        let picture = || Pixmap::new(16, 16).unwrap();
        let instead = menu.add(1, "A file").picture(picture());
        assert_eq!(
            (instead.picture_at(), instead.words_at(true)),
            (INDENT, WORDS)
        );
        let beside = menu.add(2, "An app").picture(picture()).stays_open(|_| {});
        assert_eq!(
            (beside.picture_at(), beside.words_at(true)),
            (INDENT + 24.0, WORDS + 24.0)
        );
        let without = menu.add(3, "The bar's own").stays_open(|_| {});
        assert_eq!(without.words_at(true), WORDS);
        // Where none has anything in front of it, the words start further left.
        let mut plain = Menu::new();
        plain.add(1, "Remove Spacer");
        assert!(menu.led() && !plain.led());
        assert_eq!(plain.item(0).unwrap().words_at(false), INDENT);
    }

    #[test]
    fn a_menu_is_never_taller_than_its_room() {
        let screen = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1200,
        };
        let at = |y, edge| Anchor {
            point: POINT { x: 900, y },
            align: Align::Left,
            edge,
        };
        // From the menu bar it stays under the bar; from elsewhere it can move up.
        assert_eq!(room(&at(35, Edge::Top), &screen, 12), 1153);
        assert_eq!(room(&at(700, Edge::Top), &screen, 12), 1176);
        assert_eq!(room(&at(1100, Edge::Bottom), &screen, 12), 1176);
    }

    /// `menu` in a panel `height` tall, never shown.
    fn short(menu: &Menu, height: i32) -> Level<'_> {
        register_class();
        let mut level = Level::open(menu, 1.0, None).unwrap();
        level.most = height;
        level.size.1 = height;
        level.panel = RECT {
            left: 0,
            top: 0,
            right: level.size.0,
            bottom: height,
        };
        level
    }

    #[test]
    fn a_menu_that_fits_has_no_arrows() {
        let menu = sample();
        let rows = [(6, 29), (35, 11), (46, 29), (75, 29)];
        let all = View {
            offset: 0,
            top: 0,
            bottom: 110,
        };
        assert_eq!(view(&rows, 0, 110, 6, 18), all);
        assert_eq!(view(&rows, 3, 110, 6, 18), all, "there's nowhere to scroll");
        let mut level = short(&menu, 110);
        assert!(!level.scroll(1) && !level.scroll(-1));
        assert_eq!(level.arrow_at(POINT { x: 9, y: 109 }), 0);
        assert_eq!(level.hit(POINT { x: 9, y: 85 }), Some(Some(3)));
    }

    #[test]
    fn every_row_of_a_long_menu_can_be_reached() {
        let mut menu = Menu::new();
        menu.heading("Keep");
        for i in 0..40 {
            menu.add(i, "Item");
        }
        menu.separator();
        menu.add(41, "Settings…");
        let mut level = short(&menu, 300);
        let last = menu.entries.len() - 1;
        // The end that isn't in view has an arrow, which isn't a row.
        let (up, down) = (POINT { x: 50, y: 4 }, POINT { x: 50, y: 295 });
        assert_eq!((level.arrow_at(up), level.arrow_at(down)), (0, 1));
        assert_eq!(level.hit(down), Some(None));
        assert_eq!(level.place_of(last), None);

        // With the keys, down through all of it and round to the top again.
        let mut row = None;
        for _ in 0..41 {
            row = menu.next_selectable(row, true);
            level.go_to(row);
            let (top, h) = level.place_of(row.unwrap()).unwrap();
            assert!(top >= 0 && top + h <= 300);
            assert_eq!(level.hovered, row);
        }
        assert_eq!(row, Some(last));
        assert_eq!((level.arrow_at(up), level.arrow_at(down)), (-1, 0));
        assert_eq!(level.place_of(last), Some((265, 29)), "at the panel's end");
        level.go_to(menu.next_selectable(row, true));
        assert_eq!(level.view().offset, 0, "with its heading");
        // And up from the top to the end.
        level.go_to(menu.next_selectable(Some(1), false));
        assert!(level.place_of(last).is_some());

        // With the wheel, until there's no more.
        assert!(!level.scroll(3));
        while level.scroll(-3) {}
        assert_eq!((level.first, level.view().offset), (0, 0));
        assert!(level.scroll(3) && level.scroll(1000) && !level.scroll(1));
        assert!(level.place_of(last).is_some());
    }

    /// Draws the list of what stays in the top bar on light glass and on dark, over invented
    /// wallpaper, whole and in a room too small for it.
    #[test]
    #[ignore = "writes top-bar-list.png to the temp folder"]
    fn preview_top_bar_list() {
        let scale = 1.5;
        let side = (16.0 * scale) as u32;
        // Tray icons as apps draw them: some white, which light glass would hide.
        let drawn = |draw: &dyn Fn(&mut Pixmap, f32, f32)| {
            let mut picture = Pixmap::new(side, side).unwrap();
            draw(&mut picture, side as f32 / 2.0, scale);
            picture
        };
        let round = |canvas: &mut Pixmap, x, y, r, colour| {
            crate::render::fill_rounded(canvas, x - r, y - r, 2.0 * r, 2.0 * r, r, colour);
        };
        let blue = Color::from_rgba8(20, 110, 220, 255);
        let grey = Color::from_rgba8(255, 255, 255, 90);
        let apps = [
            (
                "ChatGPT",
                drawn(&|p, c, s| round(p, c, c, 7.0 * s, Color::WHITE)),
            ),
            (
                "OneDrive",
                drawn(&|p, c, s| {
                    round(p, c - 3.0 * s, c + 1.0 * s, 4.0 * s, blue);
                    round(p, c + 2.0 * s, c - 0.5 * s, 5.0 * s, blue);
                }),
            ),
            (
                "Tailscale",
                drawn(&|p, c, s| {
                    for i in 0..9 {
                        let (x, y) = ((i % 3) as f32 - 1.0, (i / 3) as f32 - 1.0);
                        let ink = if i / 3 == 1 || i == 7 {
                            Color::WHITE
                        } else {
                            grey
                        };
                        round(p, c + x * 5.0 * s, c + y * 5.0 * s, 1.8 * s, ink);
                    }
                }),
            ),
            (
                "Windows' Own Speaker",
                drawn(&|p, c, s| crate::glyphs::speaker(p, 2.0 * s, c, s, Color::WHITE, 3, false)),
            ),
        ];
        let list = || {
            let mut menu = Menu::new();
            menu.heading("Keep in the Top Bar");
            for (i, (_, name)) in crate::BAR_ITEMS.into_iter().enumerate() {
                menu.add(0, name).checked(i % 4 != 3).stays_open(|_| {});
            }
            menu.separator();
            menu.heading("Apps (the rest go behind the arrow)");
            for (i, (name, picture)) in apps.iter().enumerate() {
                let shape = crate::menubar::one_colour(picture);
                let item = menu.add(0, *name).checked(i != 1).shape(&shape);
                item.stays_open(|_| {});
            }
            menu.separator();
            menu.add(1, "Macbar Settings…");
            menu
        };
        register_class();
        crate::glass::set_on(true);
        let mut looks = Vec::new();
        for (dark, height, marked) in [(false, None, 14), (false, Some(420), 8), (true, None, 14)] {
            let picture = crate::theme::in_look(dark, || {
                let menu = list();
                let mut level = Level::open(&menu, scale, None).unwrap();
                if let Some(height) = height {
                    level.most = height;
                    level.size.1 = height;
                    level.scroll(4);
                }
                level.hovered = Some(marked);
                let (w, h) = (level.size.0 as u32 + 48, level.size.1 as u32 + 48);
                let own = level.paint(w, h).unwrap();
                // The wallpaper, and over it the tint of a menu's glass, as `lens` lays it.
                let mut canvas = Pixmap::new(w, h).unwrap();
                let panel = 24..w - 24;
                let tint = crate::theme::pick([40.0, 40.0, 44.0], [255.0; 3]);
                for (i, pixel) in canvas.pixels_mut().iter_mut().enumerate() {
                    let (x, y) = (i as u32 % w, i as u32 / w);
                    let (across, down) = (x as f32 / w as f32, y as f32 / h as f32);
                    let mut rgb = [
                        60.0 + 150.0 * across,
                        110.0 + 60.0 * down,
                        190.0 - 60.0 * across,
                    ];
                    if panel.contains(&x) && (24..h - 24).contains(&y) {
                        let grey = 0.213 * rgb[0] + 0.715 * rgb[1] + 0.072 * rgb[2];
                        let glare = if dark { grey - 120.0 } else { 135.0 - grey };
                        let share = if dark { 0.2 } else { 0.31 } + glare.max(0.0) / 270.0;
                        for (c, t) in rgb.iter_mut().zip(tint) {
                            *c += (t - *c) * share;
                        }
                    }
                    let [r, g, b] = rgb.map(|c| c as u8);
                    *pixel = tiny_skia::ColorU8::from_rgba(r, g, b, 255).premultiply();
                }
                crate::render::blit(&mut canvas, &own, 0.0, 0.0, 1.0);
                canvas
            });
            looks.push(picture);
        }
        crate::glass::set_on(false);
        let width = looks.iter().map(|p| p.width()).sum();
        let height = looks.iter().map(|p| p.height()).max().unwrap();
        let mut sheet = Pixmap::new(width, height).unwrap();
        let mut left = 0.0;
        for look in &looks {
            crate::render::blit(&mut sheet, look, left, 0.0, 1.0);
            left += look.width() as f32;
        }
        let path = std::env::temp_dir().join("top-bar-list.png");
        sheet.save_png(path).unwrap();
    }

    #[test]
    fn an_empty_submenu_is_greyed() {
        let mut menu = Menu::new();
        menu.submenu("Nothing", Menu::new());
        assert!(!menu.selectable(0));
    }
}
