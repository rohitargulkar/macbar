//! The apps' tray icons, for the menu bar. Apps hand their icons to the window of class
//! `Shell_TrayWnd` that Windows finds first. The dock puts up one of its own in front of
//! Explorer's, keeps a copy of each icon, and passes every message on to Explorer unchanged,
//! so Explorer and the apps carry on as if the dock weren't there.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{SHLockShared, SHUnlockShared};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DI_NORMAL, DefWindowProcW, DestroyWindow, DrawIconEx, EnumWindows,
    FindWindowW, GA_ROOT, GW_OWNER, GWL_STYLE, GetAncestor, GetPropW, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, HICON, HWND_BOTTOM, HWND_BROADCAST, InSendMessage,
    IsWindow, IsWindowVisible, PostMessageW, RegisterWindowMessageW, SMTO_ABORTIFHUNG,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SendMessageTimeoutW, SendNotifyMessageW, SetPropW, SetWindowLongW, SetWindowPos, WINDOWPOS,
    WM_ACTIVATEAPP, WM_COMMAND, WM_CONTEXTMENU, WM_COPYDATA, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_USER,
    WM_WINDOWPOSCHANGED, WS_MAXIMIZEBOX, WS_VISIBLE,
};
use windows::core::{BOOL, GUID, w};

use crate::control_layout::Kind;
use crate::settings::{Extra, Feature, Settings, Shown};
use crate::{bar_order, running, shell};

/// `COPYDATASTRUCT::dwData` of a tray icon message.
const TRAY_DATA: usize = 1;
/// The same of a question about the taskbar, and of one about where an icon is.
const APPBAR_DATA: usize = 0;
const PLACE_DATA: usize = 3;
/// What an app asks for in the last: the icon's top left, or its width and height.
const TOP_LEFT: u32 = 1;
const EXTENT: u32 = 2;
/// ABM_GETTASKBARPOS, and ABE_TOP.
const WHERE_IS_THE_TASKBAR: u32 = 5;
const AT_THE_TOP: u32 = 1;
/// Marks a tray icon message.
const SIGNATURE: u32 = 0x3475_3423;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
/// Version 4 icons expect a select message after a click, and the click's place.
const NIN_SELECT: u32 = WM_USER;

/// Windows' own icons for what Macbar shows too, by the GUIDs Explorer gives them.
const SPEAKER: GUID = GUID::from_u128(0x7820AE73_23E3_4229_82C1_E41CB67D5B9C);
const NETWORK: GUID = GUID::from_u128(0x7820AE74_23E3_4229_82C1_E41CB67D5B9C);
const POWER: GUID = GUID::from_u128(0x7820AE75_23E3_4229_82C1_E41CB67D5B9C);
const MICROPHONE: GUID = GUID::from_u128(0x7820AE82_23E3_4229_82C1_E41CB67D5B9C);
const BLUETOOTH: GUID = GUID::from_u128(0x6DA68F06_00F1_4E6E_8158_7F1FFD4F9DB9);

/// Which of Windows' own icons are doubles: Macbar has the same in the bar or in Control
/// Center, or for the microphone its orange `dot` is lit. Taken out of both places, Macbar's
/// leaves Windows' to come back, so there's always one to click.
pub fn doubles(s: &Settings, dot: bool) -> Vec<GUID> {
    let center = |kind| s.has(Feature::ControlCenter) && s.controls.shown().contains(&kind);
    let bar = |feature| s.has(Feature::MenuBarStatus) && s.has(feature);
    // Shown while Bluetooth is on counts too: Windows has its icon only then as well.
    let bluetooth = s.extras[Extra::Bluetooth as usize] != Shown::Never;
    [
        (SPEAKER, center(Kind::Sound) || bar(Feature::MenuBarVolume)),
        (NETWORK, center(Kind::Wifi) || bar(Feature::MenuBarNetwork)),
        (POWER, bar(Feature::MenuBarBattery)),
        (BLUETOOTH, center(Kind::Bluetooth) || bluetooth),
        (MICROPHONE, dot),
    ]
    .into_iter()
    .filter_map(|(icon, double)| double.then_some(icon))
    .collect()
}

pub struct Icon {
    owner: HWND,
    id: u32,
    guid: Option<GUID>,
    callback: u32,
    version: u32,
    pub picture: Option<Pixmap>,
    pub tip: String,
    /// What the menu bar knows it by in the order the user gave its items: the same each time
    /// the app runs.
    pub key: String,
    hidden: bool,
}

impl Icon {
    /// Whether its app shows it.
    fn shown(&self) -> bool {
        !self.hidden && self.picture.is_some()
    }

    /// Whether the bar has it at all, behind the arrow or not. An icon's place in the bar is
    /// its place among these.
    pub fn visible(&self) -> bool {
        let out = |guid| LEFT_OUT.with_borrow(|left_out| left_out.contains(&guid));
        self.shown() && !self.guid.is_some_and(out)
    }
}

#[derive(Clone, Copy)]
pub enum Button {
    Left,
    Right,
}

/// What happened to a mouse button over a tray icon.
#[derive(Clone, Copy)]
pub enum Press {
    Down,
    Double,
    Up,
}

/// How often the dock checks that apps still find its tray window first. It also checks
/// whenever Explorer shows a window (see `check_front`), the moment it might come forward.
const FRONT_CHECK_MS: u32 = 3000;
const FRONT_CHECK_TIMER: usize = 1;
/// After the dock had to take the front back, apps are asked for their icons again once it
/// has kept it this long, in case some went to Explorer meanwhile.
const RESEND_AFTER: std::time::Duration = std::time::Duration::from_secs(3);

struct Tray {
    hwnd: HWND,
    /// Where changes are announced, with `message`.
    notify: (HWND, u32),
    size: u32,
    icons: Vec<Icon>,
    /// When to ask apps for their icons again, if the dock keeps the front till then.
    resend_at: Option<std::time::Instant>,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    /// The icons the bar leaves out, see `doubles`.
    static LEFT_OUT: RefCell<Vec<GUID>> = const { RefCell::new(Vec::new()) };
    /// Set while the dock itself is announcing a new taskbar, so its own handler for that
    /// announcement can leave Explorer's taskbar alone.
    static ANNOUNCING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the "TaskbarCreated" message being handled is the dock's own.
pub fn announcing() -> bool {
    ANNOUNCING.get()
}

/// Asks every app, Explorer included, to add its tray icons again, which they now send to
/// the dock first. Explorer answers by bringing its taskbar to the front for a moment.
fn ask_everyone_for_icons() {
    ANNOUNCING.set(true);
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, taskbar_created(), WPARAM(0), LPARAM(0));
    }
    ANNOUNCING.set(false);
}

/// Asks apps other than Explorer to add their tray icons again. Explorer isn't told, so it
/// leaves its taskbar where it is and the answers all reach the dock.
fn ask_apps_for_icons() {
    let explorer = shell::explorer_tray().map(|tray| {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(tray, Some(&mut process)) };
        process
    });
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect_window), LPARAM((&raw mut windows) as isize));
    }
    let own = unsafe { GetCurrentProcessId() };
    let message = taskbar_created();
    for window in windows {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        if process == own || Some(process) == explorer {
            continue;
        }
        unsafe {
            let _ = SendNotifyMessageW(window, message, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn collect_window(hwnd: HWND, list: LPARAM) -> BOOL {
    let list = unsafe { &mut *(list.0 as *mut Vec<HWND>) };
    list.push(hwnd);
    true.into()
}

fn taskbar_created() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// Starts receiving tray icons in `hwnd`, a window of class `Shell_TrayWnd`, drawing them
/// `size` pixels square. Posts `message` to `notify` whenever the icons change.
pub fn start(hwnd: HWND, notify: HWND, message: u32, size: u32) {
    TRAY.set(Some(Tray {
        hwnd,
        notify: (notify, message),
        size,
        icons: Vec::new(),
        resend_at: None,
    }));
    take_front();
    crate::win::start_timer(hwnd, FRONT_CHECK_TIMER, FRONT_CHECK_MS);
    ask_everyone_for_icons();
    // Explorer takes the front for a moment when told; catch any icons that went to it.
    schedule_resend();
}

/// Stops receiving tray icons: from here on, apps and Windows find Explorer's taskbar.
pub fn stop() {
    if let Some(tray) = TRAY.take() {
        unsafe {
            let _ = DestroyWindow(tray.hwnd);
        }
    }
}

/// Makes sure apps find the dock's tray window before Explorer's. Returns true if it had
/// fallen behind; icon changes in the meantime went to Explorer only.
pub fn take_front() -> bool {
    let Some(hwnd) = TRAY.with_borrow(|tray| tray.as_ref().map(|t| t.hwnd)) else {
        return false;
    };
    let first = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok();
    if first == Some(hwnd) {
        return false;
    }
    unsafe {
        // Explorer's taskbar is hidden while the dock runs, so sending it to the back
        // changes nothing on screen.
        if let Some(explorer) = shell::explorer_tray() {
            let _ = SetWindowPos(
                explorer,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        crate::win::raise(hwnd, SWP_NOACTIVATE);
    }
    true
}

/// Called every few milliseconds: takes the front back if Explorer got it, and then, at most
/// every few seconds, asks apps for their icons again in case changes went to Explorer.
pub fn check_front() {
    keep_front();
}

fn keep_front() {
    share_taskband();
    if take_front() {
        schedule_resend();
        return;
    }
    let due = TRAY.with(|cell| {
        let Ok(mut tray) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(tray) = tray.as_mut() else {
            return false;
        };
        let due = tray
            .resend_at
            .is_some_and(|at| std::time::Instant::now() >= at);
        if due {
            tray.resend_at = None;
        }
        due
    });
    if due {
        ask_apps_for_icons();
    }
}

/// Points the dock's tray window at Explorer's task buttons, as Explorer's own taskbar window
/// does. Apps find the dock's window first when they ask Windows for the taskbar, and the
/// taskbar button API (progress bars, overlay icons, thumbnail buttons) reads this property
/// from it: without it, WPF windows with taskbar info fail to open ("not implemented").
/// With badges on, it's pointed at the dock's own window for them instead (see `badges`).
/// Checked with the front, as Explorer makes a new one when it restarts.
fn share_taskband() {
    if let Some(hwnd) = TRAY.with(|cell| cell.try_borrow().ok()?.as_ref().map(|t| t.hwnd)) {
        share_taskband_on(hwnd);
    }
}

/// The same for `hwnd`, which is to be the dock's tray window. Apps find it as soon as it's
/// made and ask only once, so this can't wait for `start`.
pub fn share_taskband_on(hwnd: HWND) {
    unsafe {
        let taskband = match crate::badges::window() {
            Some(window) => HANDLE(window.0),
            None => match shell::explorer_tray() {
                Some(explorer) => GetPropW(explorer, w!("TaskbandHWND")),
                None => return,
            },
        };
        if GetPropW(hwnd, w!("TaskbandHWND")) != taskband {
            let _ = SetPropW(hwnd, w!("TaskbandHWND"), Some(taskband));
        }
    }
}

/// Asks apps for their icons again once the dock has kept the front for a while.
fn schedule_resend() {
    TRAY.with(|cell| {
        if let Ok(mut tray) = cell.try_borrow_mut()
            && let Some(tray) = tray.as_mut()
        {
            tray.resend_at = Some(std::time::Instant::now() + RESEND_AFTER);
        }
    });
}

/// Leaves the icons with these `guids` out, and no others. The bar has to be given the icons
/// again right after, or its places for them would be wrong.
pub fn leave_out(guids: Vec<GUID>) {
    LEFT_OUT.set(guids);
}

/// Who uses the microphone, by Windows' own icon for it, left out or not. It's there only
/// while someone does.
pub fn microphone_user() -> Option<String> {
    with_icons(|icons| {
        let mut icons = icons.iter().filter(|icon| icon.shown());
        let icon = icons.find(|icon| icon.guid == Some(MICROPHONE))?;
        Some(user_in(&icon.tip))
    })?
}

/// The app that the `tip` of Windows' microphone icon names, or how many, as "2 apps". In
/// another language, or without a name, only that it's in use.
fn user_in(tip: &str) -> String {
    let says = tip.split_whitespace().collect::<Vec<_>>().join(" ");
    let who = [" is using your microphone", " are using your microphone"]
        .iter()
        .find_map(|rest| says.strip_suffix(rest));
    who.unwrap_or("In use").to_owned()
}

/// Runs `f` over the icons, in the order apps added them.
pub fn with_icons<R>(f: impl FnOnce(&[Icon]) -> R) -> Option<R> {
    TRAY.with(|cell| {
        let tray = cell.try_borrow().ok()?;
        tray.as_ref().map(|tray| f(&tray.icons))
    })
}

/// An app's icon to choose for the bar.
pub struct Choice {
    pub key: String,
    pub name: String,
    pub picture: Option<Pixmap>,
}

/// `name` as people say it: "OneDrive" for "Microsoft OneDrive", and "Tailscale" for "Tailscale
/// GUI client", which only adds what kind of program it is.
fn plain_name(name: &str) -> &str {
    const KINDS: [&str; 10] = [
        " gui client",
        " client bootstrapper",
        " notification icon",
        " tray icon",
        " tray application",
        " tray app",
        " system tray",
        " tray",
        " helper",
        " gui",
    ];
    let name = name.trim();
    // Not of "Microsoft 365", which would be a number.
    let name = (name.strip_prefix("Microsoft "))
        .filter(|rest| rest.starts_with(char::is_alphabetic))
        .unwrap_or(name);
    let short = KINDS.iter().find_map(|kind| {
        let (start, end) = name.split_at_checked(name.len().checked_sub(kind.len())?)?;
        (!start.is_empty() && end.eq_ignore_ascii_case(kind)).then_some(start)
    });
    short.unwrap_or(name).trim_end()
}

/// What Windows' own icon with this `key` is for, by the id it has on every PC: its tip says how
/// things are now instead, such as the network's name or the charge left.
fn windows_own(key: &str) -> Option<&'static str> {
    let id = key.strip_prefix("tray:explorer.exe:7820AE")?;
    match id.strip_suffix("-23E3-4229-82C1-E41CB67D5B9C")? {
        "73" => Some("Windows' Own Speaker"),
        "74" => Some("Windows' Own Network"),
        "75" => Some("Windows' Own Battery"),
        "77" => Some("Location in Use"),
        "82" => Some("Microphone in Use"),
        _ => None,
    }
}

/// What the icon of `program` is called in the list: its `app`'s name, or without one the
/// program's. Windows' own go by what their tip says, less what changes, as in "Speaker: 28%".
fn said_name(app: &str, tip: &str, program: &str) -> String {
    if !app.is_empty() && !app.eq_ignore_ascii_case("window") {
        return plain_name(app).to_owned();
    }
    // An app's tip says what it's doing, which changes.
    if !matches!(program, "" | "explorer.exe") {
        return program.trim_end_matches(".exe").to_owned();
    }
    if tip.contains("microphone") {
        return "Microphone in Use".to_owned();
    }
    let says = tip.lines().map(str::trim).find(|line| !line.is_empty());
    let says = says.map_or("", |line| line.split(": ").next().unwrap_or(line));
    match (says, program) {
        ("", program) => program.trim_end_matches(".exe").to_owned(),
        ("Speaker" | "Speakers" | "Headphones", "explorer.exe") => {
            "Windows' Own Speaker".to_owned()
        }
        (says, _) => says.to_owned(),
    }
}

/// The icons there are now, each with its picture, by the name of its app, or by what the icon
/// is for, for those of Windows.
pub fn choices() -> Vec<Choice> {
    let (icons, pictures): (Vec<_>, Vec<_>) = with_icons(|icons| {
        (icons.iter().filter(|icon| icon.visible()))
            .map(|icon| {
                let of = (icon.owner.0 as isize, icon.key.clone(), icon.tip.clone());
                (of, icon.picture.clone())
            })
            .unzip()
    })
    .unwrap_or_default();
    let keys = bar_order::distinct(icons.iter().map(|(_, key, _)| key.clone()).collect());
    let named = |(owner, own, tip): &(isize, String, String)| {
        if let Some(name) = windows_own(own) {
            return name.to_owned();
        }
        let program = own.split(':').nth(1).unwrap_or_default();
        // Explorer has several, each something else.
        let app = (program != "explorer.exe")
            .then(|| crate::apps::App::unpinned(&running::window(HWND(*owner as *mut _))).name)
            .unwrap_or_default();
        said_name(&app, tip, program)
    };
    let names: Vec<String> = icons.iter().map(named).collect();
    let mut choices: Vec<Choice> = (keys.into_iter().zip(names).zip(pictures))
        .map(|((key, name), picture)| Choice { key, name, picture })
        .collect();
    choices.sort_by_key(|choice| choice.name.to_lowercase());
    choices
}

/// Drops icons whose app has gone without removing them.
pub fn prune() {
    let changed = TRAY.with(|cell| {
        let Ok(mut tray) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(tray) = tray.as_mut() else {
            return false;
        };
        let before = tray.icons.len();
        tray.icons
            .retain(|icon| unsafe { IsWindow(Some(icon.owner)) }.as_bool());
        tray.icons.len() != before
    });
    if changed {
        announce();
    }
}

/// Passes a mouse button press on icon `index` to its app, as the taskbar would. `x` and `y`
/// are where on screen the app should open anything it shows, such as its menu.
pub fn press(index: usize, button: Button, press: Press, x: i32, y: i32) {
    OPENING.set(None);
    let Some((owner, id, callback, version)) = with_icons(|icons| {
        icons
            .iter()
            .filter(|icon| icon.visible())
            .nth(index)
            .map(|icon| (icon.owner, icon.id, icon.callback, icon.version))
    })
    .flatten() else {
        return;
    };
    if callback == 0 {
        return;
    }
    let events: &[u32] = match (button, press) {
        (Button::Left, Press::Down) => &[WM_LBUTTONDOWN],
        (Button::Left, Press::Double) => &[WM_LBUTTONDBLCLK],
        (Button::Left, Press::Up) if version >= 3 => &[WM_LBUTTONUP, NIN_SELECT],
        (Button::Left, Press::Up) => &[WM_LBUTTONUP],
        (Button::Right, Press::Down) => &[WM_RBUTTONDOWN],
        (Button::Right, Press::Double) => &[WM_RBUTTONDBLCLK],
        (Button::Right, Press::Up) if version >= 3 => &[WM_RBUTTONUP, WM_CONTEXTMENU],
        (Button::Right, Press::Up) => &[WM_RBUTTONUP],
    };
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(owner, Some(&mut process));
        // Lets the app bring its own window or menu to the front. The release says so too: a
        // press that closed a menu of the bar never got here.
        let _ = AllowSetForegroundWindow(process);
    }
    let explorers = running::exe_path(process)
        .and_then(|path| running::file_name(&path))
        .is_some_and(|name| name == "explorer.exe");
    if !explorers {
        OPENING.set(Some(Opening {
            process,
            under: POINT { x, y },
            until: Instant::now() + OPENS_WITHIN,
            window: 0,
            moves: 0,
        }));
    }
    for &event in events {
        let (wparam, lparam) = if version >= 4 {
            (
                (x as u16 as usize) | ((y as u16 as usize) << 16),
                (event as usize & 0xFFFF) | ((id as usize & 0xFFFF) << 16),
            )
        } else {
            (id as usize, event as usize)
        };
        unsafe {
            let _ = SendNotifyMessageW(owner, callback, WPARAM(wparam), LPARAM(lparam as isize));
        }
    }
}

/// A click on an app's icon that may open a window of its own.
#[derive(Clone, Copy)]
struct Opening {
    process: u32,
    /// The middle of the icon, at the bar's lower edge.
    under: POINT,
    until: Instant,
    /// The one window it opened, once that's there; 0 until then.
    window: isize,
    moves: u32,
}

/// How long after a click a window still counts as opened by it, and how often one that moves
/// by itself, as it slides in, is put back.
const OPENS_WITHIN: Duration = Duration::from_millis(1800);
const MOST_MOVES: u32 = 40;

thread_local! {
    static OPENING: Cell<Option<Opening>> = const { Cell::new(None) };
    /// Where the main menu bar is, and each icon that can be seen in it by its place among
    /// them; one behind the arrow is where the arrow is.
    static PLACES: RefCell<(Option<RECT>, Vec<RECT>)> = const { RefCell::new((None, Vec::new())) };
}

/// Notes where the bar and the icons are, for the apps that ask.
pub fn set_places(bar: Option<RECT>, icons: Vec<RECT>) {
    PLACES.set((bar, icons));
}

/// A window `appeared`, or moved. If a click on an icon opened it and it's somewhere else, as
/// where the taskbar would be, it goes under the icon. Only the first that appears does, and
/// only a pop-up: whatever else the app shows or moves meanwhile is where it belongs.
pub fn window_moved(hwnd: HWND, appeared: bool) {
    let Some(mut opening) = OPENING.get() else {
        return;
    };
    if Instant::now() > opening.until || opening.moves >= MOST_MOVES {
        OPENING.set(None);
        return;
    }
    let this = hwnd.0 as isize;
    if opening.window != this && (opening.window != 0 || !appeared) {
        return;
    }
    let mut process = 0;
    let mut place = RECT::default();
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        // The app's own window stays where the user has it, also while it's still cloaked or
        // has no title yet, and so does what belongs to one. Menus open at the pointer.
        if process != opening.process
            || GetAncestor(hwnd, GA_ROOT) != hwnd
            || GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| IsWindowVisible(owner).as_bool())
            || running::has_button(hwnd)
            || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_MAXIMIZEBOX.0 != 0
            || running::class_name(hwnd) == "#32768"
            || !IsWindowVisible(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut place).is_err()
        {
            return;
        }
    }
    // A sliver nobody sees isn't what was asked for; that's still to come.
    if place.right - place.left < 40 || place.bottom - place.top < 40 {
        return;
    }
    opening.window = this;
    OPENING.set(Some(opening));
    let screen = shell::screen_at(opening.under).monitor;
    let Some(to) = beneath(place, opening.under, screen) else {
        return;
    };
    opening.moves += 1;
    OPENING.set(Some(opening));
    unsafe {
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let _ = SetWindowPos(hwnd, None, to.x, to.y, 0, 0, flags);
    }
}

/// Where a window at `place` goes to hang under the point `under` on `screen`; None if it does
/// already, or isn't the kind that would: a sliver nobody sees, or one that takes the screen.
fn beneath(place: RECT, under: POINT, screen: RECT) -> Option<POINT> {
    const GAP: i32 = 6;
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    let (across, down) = (screen.right - screen.left, screen.bottom - screen.top);
    if width < 40 || height < 40 || width > across * 7 / 10 || height > down * 95 / 100 {
        return None;
    }
    let hangs = (under.y - 2..=under.y + 48).contains(&place.top);
    if hangs && place.left <= under.x && place.right >= under.x {
        return None;
    }
    let most = (screen.right - width - GAP).max(screen.left + GAP);
    Some(POINT {
        x: (under.x - width / 2).clamp(screen.left + GAP, most),
        y: under.y + GAP,
    })
}

/// The answer to an app that asks where its icon is, which Explorer would give for its own
/// taskbar. None when the bar doesn't have the icon.
fn answer_place(bytes: &[u8]) -> Option<LRESULT> {
    if u32_at(bytes, 0) != Some(SIGNATURE) {
        return None;
    }
    let (asked, owner, id) = (u32_at(bytes, 4)?, handle_at(bytes, 16)?, u32_at(bytes, 20)?);
    let guid = GUID::from_u128(u128::from_be_bytes(guid_bytes(bytes.get(24..40)?)));
    let index = with_icons(|icons| {
        icons.iter().filter(|icon| icon.visible()).position(|icon| {
            if guid == GUID::zeroed() {
                icon.owner.0 as isize == owner && icon.id == id
            } else {
                icon.guid == Some(guid)
            }
        })
    })??;
    let place = PLACES.with_borrow(|(_, icons)| icons.get(index).copied())?;
    // One there was no room for is nowhere in the bar.
    if place.right <= place.left {
        return None;
    }
    let pair = |low: i32, high: i32| {
        LRESULT((u32::from(low as u16) | (u32::from(high as u16) << 16)) as isize)
    };
    match asked {
        TOP_LEFT => Some(pair(place.left, place.top)),
        EXTENT => Some(pair(place.right - place.left, place.bottom - place.top)),
        _ => None,
    }
}

/// Puts the menu bar's place in Explorer's answer to an app that asked where the taskbar is, as
/// the bar is what has the icons. The answer is in memory the app shares.
fn correct_taskbar_place(bytes: &[u8]) {
    let bar = PLACES.with_borrow(|(bar, _)| *bar);
    let (Some(bar), Some(WHERE_IS_THE_TASKBAR)) = (bar, u32_at(bytes, 40)) else {
        return;
    };
    let shared = bytes.get(48..56).and_then(|b| b.try_into().ok());
    let (Some(shared), Some(process)) = (shared.map(isize::from_ne_bytes), u32_at(bytes, 56))
    else {
        return;
    };
    // Macbar itself asks about Explorer's own, and its questions aren't sent from elsewhere.
    // The process named is the one the memory was shared with, not the one that asks.
    if shared == 0 || !unsafe { InSendMessage() }.as_bool() {
        return;
    }
    unsafe {
        let data = SHLockShared(HANDLE(shared as *mut _), process);
        if data.is_null() {
            return;
        }
        // The edge, then the rectangle, after the size, the window and its message.
        let answer = data.cast::<u32>();
        answer.add(3).write_unaligned(AT_THE_TOP);
        answer.add(4).cast::<RECT>().write_unaligned(bar);
        let _ = SHUnlockShared(data);
    }
}

fn announce() {
    let notify = TRAY.with(|cell| cell.try_borrow().ok()?.as_ref().map(|t| t.notify));
    if let Some((hwnd, message)) = notify {
        unsafe {
            let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
        }
    }
}

/// The window procedure of the dock's `Shell_TrayWnd`.
pub unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_TIMER && wparam.0 == FRONT_CHECK_TIMER {
        keep_front();
        return LRESULT(0);
    }
    // Kept hidden: only apps looking for the taskbar should ever find it.
    if message == WM_WINDOWPOSCHANGED {
        let position = unsafe { &*(lparam.0 as *const WINDOWPOS) };
        if position.flags.contains(SWP_SHOWWINDOW) {
            unsafe {
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_VISIBLE.0 as i32));
            }
        }
    }
    if message == WM_COPYDATA {
        let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if data.dwData == TRAY_DATA && !data.lpData.is_null() {
            let bytes = unsafe {
                std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
            };
            if update(bytes) {
                announce();
            }
        }
        let bytes = (!data.lpData.is_null()).then(|| unsafe {
            std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
        });
        if data.dwData == PLACE_DATA
            && let Some(answer) = bytes.and_then(answer_place)
        {
            return answer;
        }
        // Explorer still answers, so every app gets the reply it would have had anyway.
        let answer = forward(message, wparam, lparam).unwrap_or(LRESULT(1));
        if data.dwData == APPBAR_DATA
            && let Some(bytes) = bytes
        {
            correct_taskbar_place(bytes);
        }
        return answer;
    }
    // Other messages apps send the taskbar go on to Explorer too.
    if message >= WM_USER || message == WM_COMMAND || message == WM_ACTIVATEAPP {
        if let Some(result) = forward(message, wparam, lparam) {
            return result;
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// A taskbar message Explorer expects posted rather than sent.
const FORWARD_POSTED: u32 = WM_USER + 372;

fn forward(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let explorer = shell::explorer_tray()?;
    if message == FORWARD_POSTED {
        unsafe {
            let _ = PostMessageW(Some(explorer), message, wparam, lparam);
        }
        return Some(LRESULT(0));
    }
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            explorer,
            message,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut result),
        )
    };
    (sent.0 != 0).then_some(LRESULT(result as isize))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let b = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// A handle passed between processes as 32 bits, widened as Windows does.
fn handle_at(bytes: &[u8], offset: usize) -> Option<isize> {
    Some(u32_at(bytes, offset)? as i32 as isize)
}

fn text_at(bytes: &[u8], offset: usize, chars: usize) -> Option<String> {
    let raw = bytes.get(offset..offset + chars * 2)?;
    let wide: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    Some(String::from_utf16_lossy(&wide))
}

/// Applies one tray icon message: the 8-byte header, then the icon's data laid out with
/// 32-bit handles. Returns whether anything shown changed.
fn update(bytes: &[u8]) -> bool {
    if u32_at(bytes, 0) != Some(SIGNATURE) {
        return false;
    }
    let Some(command) = u32_at(bytes, 4) else {
        return false;
    };
    let nid = &bytes[8..];
    let (Some(owner), Some(id), Some(flags)) = (handle_at(nid, 4), u32_at(nid, 8), u32_at(nid, 12))
    else {
        return false;
    };
    let owner = HWND(owner as *mut _);
    let guid = (flags & NIF_GUID != 0)
        .then(|| nid.get(936..952))
        .flatten()
        .map(|g| GUID::from_u128(u128::from_be_bytes(guid_bytes(g))));

    TRAY.with(|cell| {
        let Ok(mut tray) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(tray) = tray.as_mut() else {
            return false;
        };
        let size = tray.size;
        let position = tray.icons.iter().position(|icon| match (guid, icon.guid) {
            (Some(a), Some(b)) => a == b,
            _ => icon.owner == owner && icon.id == id,
        });
        match command {
            NIM_DELETE => match position {
                Some(i) => {
                    tray.icons.remove(i);
                    true
                }
                None => false,
            },
            NIM_SETVERSION => {
                if let (Some(i), Some(version)) = (position, u32_at(nid, 800)) {
                    tray.icons[i].version = version;
                }
                false
            }
            NIM_ADD | NIM_MODIFY => {
                let index = match position {
                    Some(i) => i,
                    None if command == NIM_ADD => {
                        tray.icons.push(Icon {
                            owner,
                            id,
                            guid,
                            callback: 0,
                            version: 0,
                            picture: None,
                            tip: String::new(),
                            key: key(owner, id, guid),
                            hidden: false,
                        });
                        tray.icons.len() - 1
                    }
                    None => return false,
                };
                let icon = &mut tray.icons[index];
                icon.owner = owner;
                if flags & NIF_MESSAGE != 0 {
                    icon.callback = u32_at(nid, 16).unwrap_or(0);
                }
                if flags & NIF_ICON != 0 {
                    if let Some(handle) = handle_at(nid, 20) {
                        icon.picture = render(HICON(handle as *mut _), size);
                    }
                }
                if flags & NIF_TIP != 0 {
                    icon.tip = text_at(nid, 24, 128).unwrap_or_default();
                }
                if flags & NIF_STATE != 0 {
                    if let (Some(state), Some(mask)) = (u32_at(nid, 280), u32_at(nid, 284)) {
                        if mask & NIS_HIDDEN != 0 {
                            icon.hidden = state & NIS_HIDDEN != 0;
                        }
                    }
                }
                true
            }
            _ => false,
        }
    })
}

/// The key of a new icon: its app's file name, and the id the app gave it.
fn key(owner: HWND, id: u32, guid: Option<GUID>) -> String {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(owner, Some(&mut process)) };
    let app = running::program_name(process);
    let id = guid.map_or_else(|| id.to_string(), |guid| format!("{guid:?}"));
    format!("{}{}:{id}", bar_order::TRAY, app.unwrap_or_default())
}

/// A GUID as stored in memory (first three fields little-endian), in big-endian byte order.
fn guid_bytes(g: &[u8]) -> [u8; 16] {
    [
        g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13],
        g[14], g[15],
    ]
}

/// Draws an icon into a picture with proper transparency, whether or not the icon has an
/// alpha channel: drawn once on black and once on white, the difference is its opacity.
pub fn render(icon: HICON, size: u32) -> Option<Pixmap> {
    if icon.is_invalid() || size == 0 {
        return None;
    }
    let on_black = draw_on(icon, size, 0x00)?;
    let on_white = draw_on(icon, size, 0xFF)?;
    let mut rgba = Vec::with_capacity(on_black.len());
    for (b, w) in on_black.chunks_exact(4).zip(on_white.chunks_exact(4)) {
        // Over black, each channel is already the colour times its opacity.
        let alpha = 255 - (w[1] as i32 - b[1] as i32).clamp(0, 255);
        let alpha = alpha as u8;
        let channel = |c: u8| c.min(alpha);
        rgba.extend_from_slice(&[channel(b[2]), channel(b[1]), channel(b[0]), alpha]);
    }
    Pixmap::from_vec(rgba, IntSize::from_wh(size, size)?)
}

/// The icon drawn over a background of grey level `background`, as BGRA bytes.
fn draw_on(icon: HICON, size: u32, background: u8) -> Option<Vec<u8>> {
    unsafe {
        let memory = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(memory);
            return None;
        };
        let old = SelectObject(memory, HGDIOBJ(bitmap.0));
        let len = (size * size * 4) as usize;
        std::ptr::write_bytes(bits.cast::<u8>(), background, len);
        let drawn = DrawIconEx(
            memory,
            0,
            0,
            icon,
            size as i32,
            size as i32,
            0,
            None,
            DI_NORMAL,
        );
        let pixels = drawn
            .is_ok()
            .then(|| std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec());
        SelectObject(memory, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_opens_elsewhere_goes_under_its_icon() {
        let screen = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1200,
        };
        let window = |left, top, width, height| RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let under = POINT { x: 1109, y: 35 };
        let to = |place| beneath(place, under, screen).map(|p| (p.x, p.y));
        // OneDrive's, where it opened for the taskbar: up under the bar, and at the bottom.
        assert_eq!(to(window(1365, 0, 450, 800)), Some((884, 41)));
        assert_eq!(to(window(1460, 330, 450, 800)), Some((884, 41)));
        assert_eq!(to(window(884, 41, 450, 800)), None, "it's there");
        // An icon near the screen's side: the window stays on the screen.
        let side = POINT { x: 1880, y: 35 };
        assert_eq!(
            beneath(window(0, 500, 450, 800), side, screen).unwrap().x,
            1464
        );
        // The whole app, and something nobody sees.
        assert_eq!(to(window(0, 200, 1800, 900)), None);
        assert_eq!(to(window(0, 0, 1, 1)), None);
    }

    #[test]
    fn icons_are_listed_by_names_that_hold_still() {
        assert_eq!(
            said_name("ChatGPT", "Codex is ready", "chatgpt.exe"),
            "ChatGPT"
        );
        let explorers = |tip| said_name("", tip, "explorer.exe");
        assert_eq!(explorers("Speaker: 28%"), "Windows' Own Speaker");
        assert_eq!(explorers("Bluetooth Devices"), "Bluetooth Devices");
        assert_eq!(
            explorers("Chrome\nis using your microphone"),
            "Microphone in Use"
        );
        assert_eq!(said_name("", "\n Sync paused ", "x.exe"), "x");
        assert_eq!(said_name("", "", "helper.exe"), "helper");
        assert_eq!(said_name("", "\n Sync paused ", ""), "Sync paused");
        // Windows' own are known by their ids, whatever their tips say just now.
        let own = |id| {
            windows_own(&format!(
                "tray:explorer.exe:{id}-23E3-4229-82C1-E41CB67D5B9C"
            ))
        };
        assert_eq!(own("7820AE73"), Some("Windows' Own Speaker"));
        assert_eq!(own("7820AE75"), Some("Windows' Own Battery"));
        assert_eq!(own("12345678"), None);
        assert_eq!(windows_own("tray:onedrive.exe:501"), None);
    }

    #[test]
    fn icons_are_listed_by_the_names_people_say() {
        let said = |app| said_name(app, "Up to date, 28%", "app.exe");
        assert_eq!(said("Microsoft OneDrive"), "OneDrive");
        assert_eq!(said("Tailscale GUI client"), "Tailscale");
        assert_eq!(
            said("Windows Security notification icon"),
            "Windows Security"
        );
        assert_eq!(said("Steam Client Bootstrapper"), "Steam");
        // Nothing is left out that the name needs.
        for name in [
            "Microsoft 365",
            "Microsoft",
            "Tray",
            "Docker Desktop",
            "Größe",
        ] {
            assert_eq!(said(name), name);
        }
    }

    #[test]
    fn each_choice_has_the_icon_its_app_shows() {
        let icon = |key: &str, tip: &str, side: u32| Icon {
            owner: HWND::default(),
            id: 1,
            guid: None,
            callback: 0,
            version: 0,
            picture: Pixmap::new(side, side),
            tip: tip.to_owned(),
            key: key.to_owned(),
            hidden: false,
        };
        TRAY.set(Some(Tray {
            icons: vec![
                icon("tray:explorer.exe:2", "Safe to remove", 5),
                // One with no picture yet isn't in the bar, nor in the list.
                icon("tray:explorer.exe:3", "Loading", 0),
                icon("tray:explorer.exe:4", "Bluetooth Devices", 6),
            ],
            hwnd: HWND::default(),
            notify: (HWND::default(), 0),
            size: 16,
            resend_at: None,
        }));
        let listed: Vec<_> = (choices().into_iter())
            .map(|c| (c.name, c.key, c.picture.map(|p| p.width())))
            .collect();
        let row = |name: &str, id: u32, side| {
            (
                name.to_owned(),
                format!("tray:explorer.exe:{id}"),
                Some(side),
            )
        };
        assert_eq!(
            listed,
            [row("Bluetooth Devices", 4, 6), row("Safe to remove", 2, 5)]
        );
    }

    #[test]
    fn an_app_that_asks_is_told_where_its_icon_is_in_the_bar() {
        // As shell32 asks for OneDrive's icon, 501 of the window 1041c.
        let question = |what: u8, id: [u8; 2]| {
            let mut bytes = vec![
                0x23, 0x34, 0x75, 0x34, what, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0,
            ];
            bytes.extend([0x1c, 0x04, 0x01, 0, id[0], id[1], 0, 0]);
            bytes.extend([0; 16]);
            bytes
        };
        TRAY.set(Some(Tray {
            icons: vec![Icon {
                owner: HWND(0x1041c as *mut _),
                id: 501,
                guid: None,
                callback: 0,
                version: 0,
                picture: Pixmap::new(4, 4),
                tip: String::new(),
                key: String::new(),
                hidden: false,
            }],
            hwnd: HWND::default(),
            notify: (HWND::default(), 0),
            size: 16,
            resend_at: None,
        }));
        let bar = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 35,
        };
        set_places(
            Some(bar),
            vec![RECT {
                left: 1094,
                right: 1124,
                ..bar
            }],
        );
        let answer = |what, id| answer_place(&question(what, id)).map(|r| r.0);
        assert_eq!(answer(1, [0xf5, 0x01]), Some(1094));
        assert_eq!(answer(2, [0xf5, 0x01]), Some(35 << 16 | 30));
        assert_eq!(
            answer(1, [0xf6, 0x01]),
            None,
            "another icon is left to Explorer"
        );
        assert_eq!(answer_place(&[1, 2, 3]), None);
        // Without room for it in the bar, Explorer is asked too.
        set_places(Some(bar), vec![RECT::default()]);
        assert_eq!(answer(1, [0xf5, 0x01]), None);
    }

    #[test]
    fn the_icons_to_choose_from_are_those_in_the_bar_by_the_same_keys() {
        let icon = |key: &str, tip: &str, hidden, drawn| Icon {
            owner: HWND::default(),
            id: 1,
            guid: None,
            callback: 0,
            version: 0,
            picture: Pixmap::new(4, 4).filter(|_| drawn),
            tip: tip.to_owned(),
            key: format!("tray:explorer.exe:{key}"),
            hidden,
        };
        TRAY.set(Some(Tray {
            icons: vec![
                icon("1", "Hidden", true, true),
                icon("1", "Second", false, true),
                icon("1", "No picture", false, false),
                icon("1", "First", false, true),
            ],
            hwnd: HWND::default(),
            notify: (HWND::default(), 0),
            size: 16,
            resend_at: None,
        }));
        let choices: Vec<_> = (choices().into_iter()).map(|c| (c.name, c.key)).collect();
        let named = |name: &str, key: &str| (name.to_owned(), format!("tray:explorer.exe:{key}"));
        assert_eq!(choices, [named("First", "1#2"), named("Second", "1")]);
    }

    #[test]
    fn windows_own_icons_are_left_out_while_macbar_has_the_same() {
        let mut s = Settings::default();
        s.features.set(Feature::MenuBarVolume, true);
        assert_eq!(doubles(&s, false), [SPEAKER, NETWORK, POWER, BLUETOOTH]);
        assert!(doubles(&s, true).contains(&MICROPHONE));
        // In Control Center or in the bar, one is enough; with neither, Windows' is back.
        let has = |s: &Settings, icon| doubles(s, false).contains(&icon);
        for (icon, kind, feature) in [
            (SPEAKER, Kind::Sound, Feature::MenuBarVolume),
            (NETWORK, Kind::Wifi, Feature::MenuBarNetwork),
        ] {
            s.controls.remove(kind);
            assert!(has(&s, icon));
            s.features.set(feature, false);
            assert!(!has(&s, icon));
            s.controls.add(kind);
            assert!(has(&s, icon));
        }
        s.features.set(Feature::MenuBarBattery, false);
        assert!(!has(&s, POWER));
        s.controls.remove(Kind::Bluetooth);
        for shown in [Shown::Never, Shown::WhenActive, Shown::Always] {
            s.extras[Extra::Bluetooth as usize] = shown;
            assert_eq!(has(&s, BLUETOOTH), shown != Shown::Never);
        }
        // What's in a Control Center that's off, or a status that's off, isn't there.
        let mut s = Settings::default();
        s.features.set(Feature::ControlCenter, false);
        s.features.set(Feature::MenuBarVolume, true);
        assert_eq!(doubles(&s, false), [SPEAKER, NETWORK, POWER]);
        s.features.set(Feature::MenuBarStatus, false);
        assert!(doubles(&s, false).is_empty());
    }

    #[test]
    fn windows_microphone_icon_says_who_uses_it() {
        assert_eq!(user_in("Chrome\nis using your microphone"), "Chrome");
        assert_eq!(
            user_in("Voice Recorder is using your microphone"),
            "Voice Recorder"
        );
        assert_eq!(user_in("2 apps are using your microphone"), "2 apps");
        assert_eq!(user_in("Your microphone is currently in use"), "In use");
        assert_eq!(user_in(""), "In use");
    }

    #[test]
    fn an_icon_left_out_is_in_no_list_and_takes_no_place() {
        // Windows' own of ejecting a drive, which Macbar has nothing for.
        let eject = GUID::from_u128(0x7820AE78_23E3_4229_82C1_E41CB67D5B9C);
        let icons = [SPEAKER, MICROPHONE, BLUETOOTH, eject].map(|guid| Icon {
            owner: HWND::default(),
            id: 0,
            guid: Some(guid),
            callback: 0,
            version: 0,
            picture: Pixmap::new(4, 4),
            tip: String::new(),
            key: format!("tray:explorer.exe:{guid:?}"),
            hidden: false,
        });
        TRAY.set(Some(Tray {
            icons: icons.into(),
            hwnd: HWND::default(),
            notify: (HWND::default(), 0),
            size: 16,
            resend_at: None,
        }));
        let place = |left| RECT {
            left,
            right: left + 30,
            top: 0,
            bottom: 35,
        };
        let ask = |guid: GUID| {
            let mut bytes = vec![0; 40];
            bytes[..4].copy_from_slice(&SIGNATURE.to_le_bytes());
            bytes[4] = TOP_LEFT as u8;
            // The same shuffle puts the bytes back as they are in memory.
            bytes[24..].copy_from_slice(&guid_bytes(&guid.to_u128().to_be_bytes()));
            answer_place(&bytes).map(|r| r.0)
        };
        let listed = || {
            let keys = choices().into_iter().map(|choice| choice.key);
            keys.collect::<std::collections::BTreeSet<_>>()
        };
        leave_out(vec![SPEAKER, BLUETOOTH, MICROPHONE]);
        set_places(None, vec![place(500)]);
        assert_eq!(listed(), [format!("tray:explorer.exe:{eject:?}")].into());
        assert_eq!((ask(SPEAKER), ask(BLUETOOTH)), (None, None));
        assert_eq!(ask(eject), Some(500), "it's the first there is");
        // The microphone's still says that it's in use, for the dot.
        assert_eq!(microphone_user().as_deref(), Some("In use"));
        // Macbar's own Bluetooth is gone, so Windows' is back, before the other.
        leave_out(vec![SPEAKER, MICROPHONE]);
        set_places(None, vec![place(500), place(470)]);
        assert_eq!(listed().len(), 2);
        assert_eq!((ask(BLUETOOTH), ask(eject)), (Some(500), Some(470)));
        leave_out(Vec::new());
    }

    #[test]
    fn an_icons_key_is_its_apps_name_and_its_own_id() {
        // No window, no app; the id is still there.
        assert_eq!(key(HWND::default(), 7, None), "tray::7");
        let guid = GUID::from_u128(0xD27CDB6E_AE6D_11CF_96B8_444553540000);
        assert_eq!(
            key(HWND::default(), 7, Some(guid)),
            "tray::D27CDB6E-AE6D-11CF-96B8-444553540000"
        );
    }
}
