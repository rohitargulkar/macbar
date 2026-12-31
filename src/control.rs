//! Control Center, as on macOS: one sheet of glass under the menu bar, its controls in groups.
//! Wi-Fi, Bluetooth, Nearby Sharing and Do Not Disturb first, a round switch and a name that
//! leads on for each; then a slider for each display and for the sound; what's playing; the
//! buttons, a sign over its name; and last the battery and how busy the computer is. Edit, the
//! last of the buttons, adds, removes and moves them (see `control_layout`). The pointer or the
//! keyboard work it: Tab and the arrows go from one to the next. `show` runs until the panel is
//! put away (a click elsewhere, Esc, or another app coming to the front).
//!
//! The radios, the monitors' brightness, the battery and the sound outputs can be slow to read
//! and set, so that happens on other threads, which post `WM_READ` to the panel when they have
//! an answer.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tiny_skia::{BlendMode, Color, LineCap, Paint, PathBuilder, Pixmap, Stroke};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, HWND_BROADCAST, PBT_APMPOWERSTATUSCHANGE, PostMessageW,
    SMTO_ABORTIFHUNG, SWP_SHOWWINDOW, SendMessageTimeoutW, SetForegroundWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_POWERBROADCAST, WM_RBUTTONDOWN, WM_SETTINGCHANGE, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::control_layout::{self, Controls, Group, Kind, default_controls};
use crate::focus::State as FocusState;
use crate::media::{self, NowPlaying};
use crate::render::Canvas;
use crate::render::rounded_rect;
use crate::render::{blit, circle, fill_rounded, paint};
use crate::signs::Sign;
use crate::sound::{self, Output};
use crate::stats::{Sampler, Usage};
use crate::status::{self, Battery, Network, Power, Volume};
use crate::surface::Surface;
use crate::text;

/// What the menu bar already knows when the panel opens.
pub struct Info {
    pub network: Network,
    /// The Wi-Fi network the computer is on.
    pub wifi_name: Option<String>,
    /// None on a computer without a battery.
    pub battery: Option<Battery>,
    /// The language the app in front types in, where there's another to switch to.
    pub language: Option<String>,
    /// The controls to show, in order.
    pub controls: Controls,
}

/// A radio's switch: None when the computer has no such radio.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Radios {
    wifi: Option<bool>,
    bluetooth: Option<bool>,
}

/// A monitor whose brightness can be set, as its slider shows it.
#[derive(Clone, Debug, PartialEq)]
struct Display {
    /// Its place among all the physical monitors, as `with_monitors` lists them.
    index: usize,
    /// "Display" when it's the only one; otherwise where it sits, as "Left Display".
    name: String,
    /// From 0 to 1.
    level: f32,
}

/// The outputs sound can play on, as read when their list is opened or something in it chosen.
struct Sounds {
    outputs: Vec<Output>,
    /// The volume of the one sound plays on now.
    volume: Option<Volume>,
    /// Windows wouldn't do what was chosen.
    refused: bool,
}

/// What the other threads found out, waiting for the panel to take it.
#[derive(Default)]
struct Readings {
    radios: Option<Radios>,
    /// The monitors whose brightness can be set; empty when none can.
    brightness: Option<Vec<Display>>,
    /// The battery, or that there is none.
    power: Option<Option<Power>>,
    sounds: Option<Sounds>,
}

static READINGS: Mutex<Readings> = Mutex::new(Readings {
    radios: None,
    brightness: None,
    power: None,
    sounds: None,
});

/// Posted to the panel when `READINGS` has something new.
const WM_READ: u32 = WM_APP + 1;
/// Reads the volume and what's playing again, in case they changed elsewhere.
const REFRESH_TIMER: usize = 1;
const REFRESH_MS: u32 = 1000;
/// The second look at the processor, soon after the first, which gives its first figure.
const SAMPLE_TIMER: usize = 2;
const SAMPLE_MS: u32 = 350;

/// Something in the panel the pointer can land on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    /// The round switch, and the rest of the row (which opens its settings, or its menu).
    WifiSwitch,
    WifiRow,
    BluetoothSwitch,
    BluetoothRow,
    NearbySharing,
    TaskView,
    ScreenMirroring,
    DarkMode,
    QuickSettings,
    Screenshot,
    FocusSwitch,
    FocusRow,
    /// The brightness slider of the display at this place in `State::displays`.
    Brightness(usize),
    Volume,
    /// The speaker before the volume's slider, and the button after it that lists the outputs.
    Mute,
    Outputs,
    Battery,
    /// How busy the computer is, a line of its page, and the button there that opens the
    /// program that says more.
    System,
    Fact(Fact),
    Monitor,
    Timer,
    Search,
    Language,
    Previous,
    PlayPause,
    Next,
    /// The button under the panel that starts editing.
    Edit,
    /// The buttons that end it, and put the controls back as they came.
    Done,
    Reset,
    /// The way back from Nearby Sharing's choices, a choice (as in `State::sharing`), and
    /// its settings page.
    Back,
    Share(u32),
    SharingSettings,
    /// The output at this place in `State::outputs`, whether the one in use is headphones, and
    /// the settings page. Their list has the same way back.
    Output(usize),
    Headphones,
    SoundSettings,
    /// A control's remove badge, and the button that adds a removed one back.
    Remove(Kind),
    Add(Kind),
}

/// What the computer's page says.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fact {
    Processor,
    Memory,
    Download,
    Upload,
}

const FACTS: [Fact; 4] = [Fact::Processor, Fact::Memory, Fact::Download, Fact::Upload];

impl Fact {
    fn name(self) -> &'static str {
        match self {
            Fact::Processor => "Processor",
            Fact::Memory => "Memory",
            Fact::Download => "Download",
            Fact::Upload => "Upload",
        }
    }

    fn figure(self, usage: &Usage) -> String {
        use crate::stats::{size_text, speed_text};
        match self {
            Fact::Processor => format!("{}%", usage.cpu),
            Fact::Memory => format!("{} of {}", size_text(usage.used), size_text(usage.total)),
            Fact::Download => speed_text(usage.down),
            Fact::Upload => speed_text(usage.up),
        }
    }
}

/// What the pointer does to a target.
#[derive(Clone, Copy, PartialEq)]
enum Touch {
    None,
    Over,
    Down,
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

/// What to do once the panel is put away.
#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    Open(PCWSTR),
    WinKey(u8),
    Screenshot,
    BluetoothMenu,
    Search,
    Language,
    Timer,
    Monitor,
}

struct State {
    hwnd: HWND,
    /// The screen's scale, or less where the panel wouldn't fit below the menu bar.
    scale: f32,
    /// The screen's scale.
    full_scale: f32,
    /// What the button went down on: it's clicked only if let go there too.
    pressed: Option<Target>,
    surface: Option<Surface>,
    position: POINT,
    size: (i32, i32),
    targets: Vec<(Target, RECT)>,
    /// What lights up of each target under the pointer or the keyboard.
    marks: Vec<Mark>,
    /// The cards that groups of rows stand on, and the lines between their rows.
    cards: Vec<Mark>,
    lines: Vec<[f32; 4]>,
    hovered: Option<Target>,
    /// What the keyboard is on, once it's been used.
    keyed: Option<Target>,
    /// The slider being dragged.
    dragging: Option<Target>,
    info: Info,
    /// Do Not Disturb; None until read, or where Windows won't say.
    focus: Option<crate::focus::State>,
    /// None until read.
    radios: Option<Radios>,
    /// Windows is in its dark mode.
    windows_dark: bool,
    /// Who Nearby Sharing takes files from: 0 off, 1 the user's own devices, 2 everyone.
    sharing: u32,
    /// Where each control shown is, in the window.
    placed: Vec<(Kind, [f32; 4])>,
    /// The controls are being added, removed and moved.
    editing: bool,
    /// Nearby Sharing's choices are showing in the controls' place.
    sharing_open: bool,
    /// The control being dragged to another place.
    moving: Option<Kind>,
    /// The control it last changed places with, until the pointer is off it: without this
    /// they would swap back and forth.
    swapped: Option<Kind>,
    /// The monitors whose brightness can be set, left to right; empty until read, and when
    /// none can.
    displays: Vec<Display>,
    volume: Option<Volume>,
    /// The outputs sound can play on; empty until their list is asked for.
    outputs: Vec<Output>,
    /// Their list was asked for, and opens once they're read.
    outputs_asked: bool,
    /// Their list is showing in the controls' place.
    outputs_open: bool,
    /// One was chosen and Windows is switching to it, and it wouldn't switch to the last.
    switching: bool,
    refused: bool,
    /// The place in the window of the line that says so.
    note: Option<[f32; 4]>,
    /// How busy the computer is, looked at only while the panel shows; None until the second
    /// look, as the first has nothing to compare with.
    sampler: Sampler,
    usage: Option<Usage>,
    /// The computer's page is showing in the controls' place.
    system_open: bool,
    /// None on a computer without a battery. Until it's read, what the menu bar knew of it.
    power: Option<Power>,
    now: Option<NowPlaying>,
    anchor: POINT,
    done: bool,
    after: Option<After>,
    /// The sheet of glass under it all.
    sheet: crate::glass::Glass,
    coming: crate::fade::Coming,
}

/// A rounded place in the window: a card, or what lights up of a target. Its corners from the
/// top left round to the bottom left.
#[derive(Clone, Copy)]
struct Mark {
    /// None for a card.
    target: Option<Target>,
    area: [f32; 4],
    corners: [f32; 4],
}

/// What the panel found of the computer that rarely changes, for the next time it opens: it
/// comes with everything in its place, and corrects what has changed since.
#[derive(Default)]
struct Found {
    radios: Option<Radios>,
    displays: Vec<Display>,
    outputs: Vec<Output>,
}
thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static FOUND: RefCell<Found> = const {
        RefCell::new(Found {
            radios: None,
            displays: Vec::new(),
            outputs: Vec::new(),
        })
    };
}

/// The panel, and the room inside its edge and between its groups.
const PANEL_W: f32 = 352.0;
const PAD: f32 = crate::design::INSET;
const GAP: f32 = crate::design::GAP;
const FULL: f32 = PANEL_W - 2.0 * PAD;
/// How tall a row is of the connections, the sliders, what's playing and the figures.
const LINK_H: f32 = 58.0;
const SLIDER_H: f32 = 70.0;
const MUSIC_H: f32 = 64.0;
const FACTS_H: f32 = 36.0;
/// The buttons: four to a row.
const TILE_H: f32 = 60.0;
const TILE_GAP: f32 = 6.0;
const TILE_W: f32 = (FULL - 3.0 * TILE_GAP) / 4.0;
/// A round switch, and how far it answers.
const DISC: f32 = 34.0;
const REACH: f32 = 38.0;
/// From a group's edge to a slider and its words.
const SLIDER_IN: f32 = 14.0;
/// The room round the panel for its shadow.
const MARGIN: f32 = 20.0;
/// How far the panel stays from the screen's right edge, and from the menu bar.
const EDGE: f32 = 10.0;
const BELOW: f32 = 8.0;

/// How the panel was left.
#[derive(Clone, Copy, PartialEq)]
pub enum Left {
    /// Put away, with nothing else to come.
    Closed,
    /// Something of Windows' was opened from it, which has the keyboard now.
    Opened,
    /// By the screenshot button: the caller takes the screenshot, once nothing of the panel or
    /// its menu bar highlight is left to be in the picture.
    Screenshot,
    /// By the Bluetooth row: the caller opens the Bluetooth menu in the panel's place.
    Bluetooth,
    /// By the magnifying glass, and by the keyboard language: the caller opens Spotlight, or
    /// the input menu.
    Search,
    Language,
    /// By the timer's button: the caller opens its menu.
    Timer,
}

/// The height of the buttons of editing.
const CHIP_H: f32 = 30.0;
/// A remove badge's radius.
const BADGE: f32 = 10.0;
/// A row of a list in the controls' place, as Nearby Sharing's choices, the row over it that
/// goes back, and the line that says what went wrong.
const ROW_H: f32 = 43.0;
const HEAD_H: f32 = 36.0;
const NOTE_H: f32 = 24.0;
/// Nearby Sharing's choices, by the number Windows keeps for each.
const SHARING: [&str; 3] = ["Off", "My devices only", "Everyone nearby"];
/// How far the keyboard moves a slider at a time.
const STEP: f32 = 0.05;

/// Shows the panel until it's put away, and says how it was left and which controls it has
/// then. As on macOS, it hangs at
/// the right end of the menu bar whichever item opened it: `anchor` says which screen's, and
/// where the bar ends.
pub fn show(anchor: POINT, info: Info) -> (Left, Controls) {
    let mut controls = info.controls;
    if STATE.with_borrow(|s| s.is_some()) {
        return (Left::Closed, controls);
    }
    let mut info = info;
    info.controls = control_layout::grouped(controls);
    let opened_with = info.controls;
    register_class();
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let Ok(hwnd) = crate::win::popup(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        w!("MacbarControlCenter"),
        w!("Control Center"),
    ) else {
        return (Left::Closed, controls);
    };
    if let Ok(mut readings) = READINGS.lock() {
        *readings = Readings::default();
    }
    let power = info.battery.map(|battery| Power {
        battery,
        plugged_in: None,
        seconds_left: None,
    });
    let found = FOUND.take();
    let mut state = State {
        hwnd,
        scale,
        full_scale: scale,
        pressed: None,
        surface: None,
        position: POINT::default(),
        size: (0, 0),
        targets: Vec::new(),
        marks: Vec::new(),
        cards: Vec::new(),
        lines: Vec::new(),
        hovered: None,
        keyed: None,
        dragging: None,
        info,
        radios: found.radios,
        windows_dark: crate::theme::windows_dark(),
        sharing: nearby_sharing(),
        focus: focus_seen(),
        placed: Vec::new(),
        editing: false,
        sharing_open: false,
        moving: None,
        swapped: None,
        displays: found.displays,
        volume: status::volume(),
        outputs: found.outputs,
        outputs_asked: false,
        outputs_open: false,
        switching: false,
        refused: false,
        note: None,
        sampler: Sampler::default(),
        usage: None,
        system_open: false,
        power,
        now: media::now_playing(),
        anchor,
        done: false,
        after: None,
        sheet: crate::glass::Glass::new(crate::glass::PANEL),
        coming: Default::default(),
    };
    state.lay_out();
    if state.info.controls.shown().contains(&Kind::System) {
        state.sampler.read_quickly();
        crate::win::start_timer(hwnd, SAMPLE_TIMER, SAMPLE_MS);
    }
    state.coming.start(hwnd);
    state.draw();
    crate::win::raise(hwnd, SWP_SHOWWINDOW);
    state.sheet.restack(hwnd);
    STATE.with_borrow_mut(|s| *s = Some(state));
    read_radios(hwnd);
    read_brightness(hwnd);
    read_power(hwnd);
    // For the name of what sound plays on.
    change_sound(hwnd, || true);
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        // Every click comes here, so one outside the panel puts it away.
        SetCapture(hwnd);
        crate::win::start_timer(hwnd, REFRESH_TIMER, REFRESH_MS);
    }
    loop {
        if STATE.with_borrow(|s| s.as_ref().is_none_or(|s| s.done)) {
            break;
        }
        if !crate::win::pump() {
            break;
        }
    }
    // Take the state away first: destroying the window sends it messages.
    let state = STATE.with_borrow_mut(|s| s.take());
    let after = state.and_then(|mut s| {
        // An order that was only shown by today's groups isn't saved so.
        if s.info.controls != opened_with {
            controls = s.info.controls;
        }
        FOUND.set(Found {
            radios: s.radios,
            displays: std::mem::take(&mut s.displays),
            outputs: std::mem::take(&mut s.outputs),
        });
        // A screenshot is taken at once, and nothing of the panel is to be in it.
        if s.after != Some(After::Screenshot) {
            let from = s.coming.opacity();
            crate::fade::away(s.surface, s.position, vec![s.sheet], from);
        }
        s.after
    });
    unsafe {
        let _ = ReleaseCapture();
        let _ = DestroyWindow(hwnd);
    }
    match after {
        Some(After::Open(target)) => crate::shell::open(target),
        Some(After::WinKey(key)) => crate::shell::press_win_key(key),
        Some(After::Screenshot) => return (Left::Screenshot, controls),
        Some(After::BluetoothMenu) => return (Left::Bluetooth, controls),
        Some(After::Search) => return (Left::Search, controls),
        Some(After::Language) => return (Left::Language, controls),
        Some(After::Timer) => return (Left::Timer, controls),
        Some(After::Monitor) => match own_monitor() {
            Some(program) => crate::shell::open(PCWSTR(HSTRING::from(&*program).as_ptr())),
            None => crate::shell::open(w!("taskmgr.exe")),
        },
        None => return (Left::Closed, controls),
    }
    (Left::Opened, controls)
}

/// Activity, Rohit's own task manager, as the Start menu has it.
fn own_monitor() -> Option<std::path::PathBuf> {
    let programs = r"Microsoft\Windows\Start Menu\Programs\Activity.lnk";
    let link = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join(programs);
    link.is_file().then_some(link)
}

fn rect(left: f32, top: f32, width: f32, height: f32) -> RECT {
    RECT {
        left: left.round() as i32,
        top: top.round() as i32,
        right: (left + width).round() as i32,
        bottom: (top + height).round() as i32,
    }
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

impl State {
    fn px(&self, v: f32) -> f32 {
        v * self.scale
    }

    /// Whether there is anything to show for `kind` on this computer.
    fn has(&self, kind: Kind) -> bool {
        match kind {
            Kind::Display => !self.displays.is_empty(),
            Kind::Sound => self.volume.is_some(),
            Kind::Battery => self.power.is_some(),
            Kind::Language => self.info.language.is_some(),
            // Until the radios are read it's taken to be there.
            Kind::Bluetooth => self.radios.is_none_or(|r| r.bluetooth.is_some()),
            _ => true,
        }
    }

    /// Works out where every tile goes and where the window sits. Called again when the
    /// panel gains or loses a tile.
    fn lay_out(&mut self) {
        self.scale = self.full_scale;
        self.arrange();
        // Too tall for the screen, as on a small one while editing: everything smaller.
        let room = (crate::shell::screen_at(self.anchor).monitor.bottom - self.anchor.y) as f32;
        let tall = self.size.1 as f32 - 2.0 * self.px(MARGIN) + 2.0 * self.px(BELOW);
        if tall > room && room > 0.0 {
            self.scale *= room / tall;
            self.arrange();
        }
        // What the keyboard was on may be gone.
        if self.keyed.is_some_and(|keyed| self.area(keyed).is_none()) {
            self.keyed = None;
        }
    }

    /// A place on the panel, from its top left corner in points, in the window: its edges on
    /// whole pixels, so that neighbours meet and lines are sharp.
    fn place(&self, x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
        let at = |v: f32| ((MARGIN + v) * self.scale).round();
        let (left, top) = (at(x), at(y));
        [left, top, at(x + w) - left, at(y + h) - top]
    }

    /// Adds a target that answers in `area`, places as `place` takes them, and lights up there
    /// with corners of `radius`.
    fn add(&mut self, target: Target, [x, y, w, h]: [f32; 4], radius: f32) {
        self.add_within(target, [x, y, w, h], [x, y, w, h], radius);
    }

    /// Adds a target that answers in `area` but lights up only in `mark`.
    fn add_within(&mut self, target: Target, area: [f32; 4], mark: [f32; 4], radius: f32) {
        let [x, y, w, h] = self.place(area[0], area[1], area[2], area[3]);
        self.targets.push((target, rect(x, y, w, h)));
        self.marks.push(Mark {
            target: Some(target),
            area: self.place(mark[0], mark[1], mark[2], mark[3]),
            corners: [self.px(radius); 4],
        });
    }

    /// Adds a card, `tall` points high at `y`.
    fn add_card(&mut self, y: f32, tall: f32) {
        self.cards.push(Mark {
            target: None,
            area: self.place(PAD, y, FULL, tall),
            corners: [self.px(crate::design::GROUP_RADIUS); 4],
        });
    }

    /// Adds a line as thin as the screen has them, at `y` across or, `tall`, at `x` down.
    fn add_line(&mut self, x: f32, y: f32, long: f32, tall: bool) {
        let [x, y, w, h] = match tall {
            true => self.place(x, y, 0.0, long),
            false => self.place(x, y, long, 0.0),
        };
        self.lines.push([x, y, w.max(1.0), h.max(1.0)]);
    }

    /// The controls in the groups they're shown in: neighbours that go together are in one.
    /// The button that starts editing, None here, is among the last of the buttons.
    fn groups(&self) -> Vec<(Group, Vec<Option<Kind>>)> {
        let mut groups: Vec<(Group, Vec<Option<Kind>>)> = Vec::new();
        for &kind in self.info.controls.shown() {
            if !self.has(kind) {
                continue;
            }
            match groups.last_mut() {
                Some((group, kinds)) if *group == kind.group() => kinds.push(Some(kind)),
                _ => groups.push((kind.group(), vec![Some(kind)])),
            }
        }
        if !self.editing {
            let buttons = |(group, _): &&mut (Group, _)| *group == Group::Buttons;
            match groups.iter_mut().rev().find(buttons) {
                Some((_, kinds)) => kinds.push(None),
                None => groups.push((Group::Buttons, vec![None])),
            }
        }
        groups
    }

    /// Lays everything out at the present scale.
    fn arrange(&mut self) {
        self.targets.clear();
        self.marks.clear();
        self.cards.clear();
        self.lines.clear();
        self.placed.clear();
        self.note = None;
        let bottom = if self.sharing_open {
            let choices = (0..SHARING.len() as u32).map(Target::Share);
            self.lay_out_list(choices.collect(), vec![Target::SharingSettings])
        } else if self.outputs_open {
            let outputs = (0..self.outputs.len()).map(Target::Output);
            // The user says themself whether some are headphones.
            let told = self.told().map(|_| Target::Headphones);
            let more = told.into_iter().chain([Target::SoundSettings]);
            self.lay_out_list(outputs.collect(), more.collect())
        } else if self.system_open {
            self.lay_out_list(FACTS.map(Target::Fact).into(), vec![Target::Monitor])
        } else {
            self.lay_out_groups()
        };
        self.fit_window(bottom);
    }

    /// The controls in their groups, and what editing offers. Returns where they end.
    fn lay_out_groups(&mut self) -> f32 {
        let mut y = PAD;
        for (group, kinds) in self.groups() {
            y += GAP
                + match group {
                    Group::Links => self.lay_out_links(y, &kinds),
                    Group::Sliders => self.lay_out_sliders(y, &kinds),
                    Group::Music => self.lay_out_music(y),
                    Group::Buttons => self.lay_out_buttons(y, &kinds),
                    Group::Facts => self.lay_out_facts(y, &kinds),
                };
        }
        if !self.editing {
            return y - GAP;
        }
        // A little past the badge, so it's easy to press.
        let (disc, reach) = (self.px(BADGE), self.px(BADGE + 3.0));
        for (kind, [x, y, ..]) in self.placed.clone() {
            let (cx, cy) = (x + self.px(BADGE - 3.0), y + self.px(BADGE - 3.0));
            let area = rect(cx - reach, cy - reach, 2.0 * reach, 2.0 * reach);
            self.targets.push((Target::Remove(kind), area));
            // For the ring of the keyboard.
            self.marks.push(Mark {
                target: Some(Target::Remove(kind)),
                area: [cx - disc, cy - disc, 2.0 * disc, 2.0 * disc],
                corners: [disc; 4],
            });
        }
        let half = (FULL - GAP) / 2.0;
        let hidden = self.info.controls.hidden();
        let add = hidden.into_iter().filter(|&kind| self.has(kind));
        let mut chips: Vec<Target> = add.map(Target::Add).collect();
        // The last two have a row of their own.
        if chips.len() % 2 == 1 {
            chips.push(Target::Edit);
        }
        chips.extend([Target::Reset, Target::Done]);
        for (i, chip) in chips.into_iter().enumerate() {
            let x = PAD + (i % 2) as f32 * (half + GAP);
            let top = y + (i / 2) as f32 * (CHIP_H + GAP);
            if chip != Target::Edit {
                self.add(chip, [x, top, half, CHIP_H], CHIP_H / 2.0);
            }
            if chip == Target::Done {
                y = top + CHIP_H;
            }
        }
        y
    }

    fn lay_out_links(&mut self, top: f32, kinds: &[Option<Kind>]) -> f32 {
        let rows = kinds.len().div_ceil(2);
        let tall = rows as f32 * LINK_H;
        self.add_card(top, tall);
        for (i, &kind) in kinds.iter().flatten().enumerate() {
            let y = top + (i / 2) as f32 * LINK_H;
            // The last of an odd number has its row to itself.
            let alone = i % 2 == 0 && i + 1 == kinds.len();
            let half = FULL / 2.0;
            let x = PAD + (i % 2) as f32 * half;
            let w = if alone { FULL } else { half };
            if i % 2 == 0 && i > 0 {
                self.add_line(PAD, y, FULL, false);
            }
            if i % 2 == 1 {
                self.add_line(x, y, LINK_H, true);
            }
            let (switch, row) = match kind {
                Kind::Wifi => (Target::WifiSwitch, Target::WifiRow),
                Kind::Bluetooth => (Target::BluetoothSwitch, Target::BluetoothRow),
                Kind::Focus => (Target::FocusSwitch, Target::FocusRow),
                // Its disc isn't a switch: both lead to the choices there are.
                _ => (Target::NearbySharing, Target::NearbySharing),
            };
            if switch != row {
                let past = (REACH - DISC) / 2.0;
                let (left, high) = (x + 10.0, y + (LINK_H - DISC) / 2.0);
                let disc = [left, high, DISC, DISC];
                let area = [left - past, high - past, REACH, REACH];
                self.add_within(switch, area, disc, DISC / 2.0);
            }
            let words = [x + 50.0, y + 9.0, w - 57.0, 40.0];
            self.add_within(row, [x, y, w, LINK_H], words, 7.0);
            self.placed.push((kind, self.place(x, y, w, LINK_H)));
        }
        tall
    }

    fn lay_out_sliders(&mut self, top: f32, kinds: &[Option<Kind>]) -> f32 {
        let mut y = top;
        let card = self.cards.len();
        for &kind in kinds.iter().flatten() {
            let from = y;
            let sliders: Vec<Target> = match kind {
                Kind::Sound => vec![Target::Volume],
                _ => (0..self.displays.len()).map(Target::Brightness).collect(),
            };
            for slider in sliders {
                let left = PAD + SLIDER_IN;
                let long = FULL - 2.0 * SLIDER_IN;
                if y > top {
                    self.add_line(left, y, long, false);
                }
                if slider == Target::Volume {
                    self.add(Target::Mute, [left - 1.0, y + 10.0, 26.0, 25.0], 7.0);
                    let words = self.words_wide(self.output_name(), 11.5, false);
                    let from = left + 31.0 + self.words_wide("Sound", 13.0, true) + 7.0;
                    // As far as the figure at the end.
                    let wide = (words + 26.0).min(left + long - 52.0 - from);
                    self.add(Target::Outputs, [from, y + 10.0, wide, 25.0], 7.0);
                }
                self.add(slider, [left, y + 34.5, long, 26.0], 9.0);
                y += SLIDER_H;
            }
            let area = self.place(PAD, from, FULL, y - from);
            self.placed.push((kind, area));
        }
        self.add_card(top, y - top);
        // Under the lines on it.
        self.cards[card..].rotate_right(1);
        y - top
    }

    fn lay_out_music(&mut self, top: f32) -> f32 {
        self.add_card(top, MUSIC_H);
        self.placed
            .push((Kind::Music, self.place(PAD, top, FULL, MUSIC_H)));
        // Its buttons answer only while something is playing.
        if self.now.is_some() {
            let buttons = [Target::Previous, Target::PlayPause, Target::Next];
            for (i, target) in buttons.into_iter().enumerate() {
                let x = PAD + FULL - 10.0 - (3 - i) as f32 * 32.0;
                self.add(target, [x, top + 16.0, 32.0, 32.0], 16.0);
            }
        }
        MUSIC_H
    }

    fn lay_out_buttons(&mut self, top: f32, kinds: &[Option<Kind>]) -> f32 {
        for (i, &kind) in kinds.iter().enumerate() {
            let x = PAD + (i % 4) as f32 * (TILE_W + TILE_GAP);
            let y = top + (i / 4) as f32 * (TILE_H + TILE_GAP);
            let target = kind.map_or(Target::Edit, button_of);
            let radius = crate::design::BUTTON_RADIUS;
            self.add(target, [x, y, TILE_W, TILE_H], radius);
            if let Some(kind) = kind {
                self.placed.push((kind, self.place(x, y, TILE_W, TILE_H)));
            }
        }
        let rows = kinds.len().div_ceil(4) as f32;
        rows * (TILE_H + TILE_GAP) - TILE_GAP
    }

    fn lay_out_facts(&mut self, top: f32, kinds: &[Option<Kind>]) -> f32 {
        // The first at the left end, the other at the right, where the computer's figures
        // stay without the battery too.
        let first_left = kinds != [Some(Kind::System)];
        for (i, &kind) in kinds.iter().flatten().enumerate() {
            let (target, wide) = match kind {
                Kind::Battery => (Target::Battery, FULL - SYSTEM_W - 16.0),
                _ => (Target::System, SYSTEM_W),
            };
            let x = match i == 0 && first_left {
                true => PAD + 5.0,
                false => PAD + FULL - 5.0 - wide,
            };
            self.add(target, [x, top + 1.0, wide, 34.0], 7.0);
            self.placed.push((kind, self.place(x, top, wide, FACTS_H)));
        }
        FACTS_H
    }

    /// Whether the user has said that the output in use is headphones; None where that's not
    /// theirs to say (see `sound`).
    fn told(&self) -> Option<bool> {
        self.outputs.iter().find(|output| output.current)?.told
    }

    /// What sound plays on, as far as it's known.
    fn output_name(&self) -> &str {
        let current = self.outputs.iter().find(|output| output.current);
        current.map_or("Output", |output| &output.name)
    }

    /// How wide `words` are at `size` points, in points.
    fn words_wide(&self, words: &str, size: f32, bold: bool) -> f32 {
        let style = text::Style {
            size: size * self.scale,
            bold,
        };
        text::place(words, words.len(), &style) / self.scale
    }

    /// A list in the controls' place: the way back, `rows` on one card and `more` on another.
    /// Returns where it ends.
    fn lay_out_list(&mut self, rows: Vec<Target>, more: Vec<Target>) -> f32 {
        self.add(Target::Back, [PAD + 4.0, PAD + 4.0, 28.0, 28.0], 7.0);
        let mut y = PAD + HEAD_H + GAP;
        for (i, rows) in [rows, more].into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            if i == 1 && self.refused && self.outputs_open {
                self.note = Some(self.place(PAD, y - GAP, FULL, NOTE_H + GAP));
                y += NOTE_H;
            }
            self.add_card(y, rows.len() as f32 * ROW_H);
            let (last, r) = (rows.len() - 1, self.px(crate::design::GROUP_RADIUS));
            for (n, target) in rows.into_iter().enumerate() {
                self.add(target, [PAD, y, FULL, ROW_H], 0.0);
                // The ends of the card are as round as it is.
                if let Some(mark) = self.marks.last_mut() {
                    let (top, bottom) = (n == 0, n == last);
                    let round = |end: bool| if end { r } else { 0.0 };
                    mark.corners = [round(top), round(top), round(bottom), round(bottom)];
                }
                y += ROW_H;
            }
            y += GAP;
        }
        y - GAP
    }

    /// Sizes the window to what ends at `bottom`, and places it.
    fn fit_window(&mut self, bottom: f32) {
        let m = self.px(MARGIN).round();
        let [.., width, height] = self.place(0.0, 0.0, PANEL_W, bottom + PAD);
        self.size = ((width + 2.0 * m) as i32, (height + 2.0 * m) as i32);

        let screen = crate::shell::screen_at(self.anchor).monitor;
        let left = screen.right - self.size.0 + (m - self.px(EDGE).round()) as i32;
        self.position = POINT {
            x: left.max(screen.left - m as i32),
            y: self.anchor.y + (self.px(BELOW).round() - m) as i32,
        };
        let size_changed = self
            .surface
            .as_ref()
            .is_none_or(|s| s.size() != (self.size.0 as u32, self.size.1 as u32));
        if size_changed {
            self.surface = Surface::new(self.size.0 as u32, self.size.1 as u32);
        }
    }

    /// The control under `(x, y)`.
    fn control_at(&self, x: i32, y: i32) -> Option<Kind> {
        let (x, y) = (x as f32, y as f32);
        self.placed
            .iter()
            .find(|(_, [left, top, w, h])| x >= *left && x < left + w && y >= *top && y < top + h)
            .map(|(kind, _)| *kind)
    }

    /// Takes hold of the control under `(x, y)`, to move it.
    fn start_moving(&mut self, x: i32, y: i32) {
        self.moving = self.control_at(x, y);
        self.swapped = None;
        if self.moving.is_some() {
            self.draw();
        }
    }

    /// Moves the held control to the place under `(x, y)`; below them all, to the end.
    fn move_over(&mut self, x: i32, y: i32) {
        let Some(moving) = self.moving else { return };
        let before = self.info.controls;
        match self.control_at(x, y) {
            Some(over) if over == moving => self.swapped = None,
            Some(over) if self.swapped != Some(over) => {
                self.info.controls.move_to(moving, over);
                self.swapped = Some(over);
            }
            Some(_) => {}
            None => {
                let bottom = self
                    .placed
                    .iter()
                    .map(|(_, a)| a[1] + a[3])
                    .fold(0.0, f32::max);
                if y as f32 >= bottom {
                    self.info.controls.move_to_end(moving);
                }
            }
        }
        if self.info.controls != before {
            self.lay_out();
            self.draw();
        }
    }

    /// Has the keyboard, if it's in use, go on at `target` of what's about to show: the way
    /// back from a page, and once that's gone the control that opened it.
    fn lead_keys(&mut self, target: Target) {
        self.keyed = self.keyed.map(|_| target);
    }

    /// Shows Nearby Sharing's choices, or goes back to the controls.
    fn show_sharing(&mut self, open: bool) {
        self.sharing_open = open;
        self.hovered = None;
        self.lead_keys(if open {
            Target::Back
        } else {
            Target::NearbySharing
        });
        self.lay_out();
        self.draw();
    }

    /// Shows the outputs sound can play on, or goes back to the controls.
    fn show_outputs(&mut self, open: bool) {
        if open {
            (self.outputs_open, self.hovered) = (true, None);
            self.lead_keys(Target::Back);
        } else {
            self.leave_outputs();
        }
        self.outputs_asked = false;
        self.lay_out();
        self.draw();
    }

    /// Shows the computer's page, or goes back to the controls.
    fn show_system(&mut self, open: bool) {
        self.system_open = open;
        self.hovered = None;
        self.lead_keys(if open { Target::Back } else { Target::System });
        if open {
            // The network's first look, for the next one to compare with.
            self.sampler.read();
        }
        self.lay_out();
        self.draw();
    }

    /// Looks at the computer again; the network too while its page is open.
    fn sample(&mut self) {
        let usage = if self.system_open {
            self.sampler.read()
        } else if self.info.controls.shown().contains(&Kind::System) {
            self.sampler.read_quickly()
        } else {
            return;
        };
        if self.usage != Some(usage) {
            self.usage = Some(usage);
            self.draw();
        }
    }

    /// Takes the outputs as they've been read. Their list opens if it was asked for and
    /// nothing else has been opened since, and goes once Windows has switched to the one
    /// chosen; if it wouldn't, the list stays and says so. Whoever calls this lays out and
    /// draws the panel.
    fn take_sounds(&mut self, sounds: Sounds) {
        self.outputs = sounds.outputs;
        if self.dragging != Some(Target::Volume) {
            self.volume = sounds.volume;
        }
        self.refused = sounds.refused;
        if std::mem::take(&mut self.outputs_asked)
            && !self.editing
            && !self.sharing_open
            && !self.system_open
        {
            self.outputs_open = true;
            self.hovered = None;
            self.lead_keys(Target::Back);
        }
        if std::mem::take(&mut self.switching) && !sounds.refused {
            self.leave_outputs();
        }
    }

    /// Goes back from the outputs to the controls, and to the button that listed them.
    fn leave_outputs(&mut self) {
        (self.outputs_open, self.refused, self.hovered) = (false, false, None);
        self.lead_keys(Target::Outputs);
    }

    /// Starts or ends editing.
    fn set_editing(&mut self, editing: bool) {
        self.editing = editing;
        self.moving = None;
        self.hovered = None;
        self.lead_keys(if editing { Target::Done } else { Target::Edit });
        self.lay_out();
        self.draw();
    }

    fn area(&self, target: Target) -> Option<RECT> {
        self.targets
            .iter()
            .find(|(t, _)| *t == target)
            .map(|(_, r)| *r)
    }

    /// The target under `(x, y)`: a switch before its row, a button before its tile.
    fn target_at(&self, x: i32, y: i32) -> Option<Target> {
        self.targets
            .iter()
            .filter(|(t, _)| !self.editing || t.edits())
            .find(|(_, r)| contains(r, x, y))
            .map(|(t, _)| *t)
            // The computer's figures are only read.
            .filter(|t| !matches!(t, Target::Fact(_)))
    }

    /// What the pointer does to `target`.
    fn touch(&self, target: Target) -> Touch {
        match self.hovered == Some(target) {
            false => Touch::None,
            true if self.pressed == Some(target) => Touch::Down,
            true => Touch::Over,
        }
    }

    /// Whether `(x, y)` is on the panel at all.
    fn on_panel(&self, x: i32, y: i32) -> bool {
        let m = self.px(MARGIN).round() as i32;
        x >= m && x < self.size.0 - m && y >= m && y < self.size.1 - m
    }

    /// The slider value at `x` across `slider`, from 0 to 1.
    fn slider_value(&self, slider: Target, x: i32) -> Option<f32> {
        let area = self.area(slider)?;
        let (left, w) = (area.left as f32, (area.right - area.left) as f32);
        Some(crate::design::slider_at(x as f32, left, w, self.scale))
    }

    /// Moves `slider` to `x` and sets what it controls.
    fn slide(&mut self, slider: Target, x: i32) {
        if let Some(value) = self.slider_value(slider, x) {
            self.set_slider(slider, value);
        }
    }

    /// Sets what `slider` controls to `value`, from 0 to 1.
    fn set_slider(&mut self, slider: Target, value: f32) {
        match slider {
            Target::Brightness(i) => {
                let Some(display) = self.displays.get_mut(i) else {
                    return;
                };
                display.level = value;
                set_brightness(display.index, value);
            }
            Target::Volume => {
                self.volume = Some(Volume {
                    level: value,
                    muted: value <= 0.0,
                });
                status::set_volume(value);
            }
            _ => return,
        }
        self.draw();
    }

    /// A click let go on `target`.
    fn click(&mut self, target: Target) {
        // The radios are read as the panel opens: a switch clicked before they're known has
        // nothing to switch, and isn't a sign that there is no radio.
        if self.radios.is_none() && matches!(target, Target::WifiSwitch | Target::BluetoothSwitch) {
            return;
        }
        let radios = self.radios.unwrap_or_default();
        match target {
            Target::WifiSwitch => match radios.wifi {
                Some(on) => {
                    self.radios = Some(Radios {
                        wifi: Some(!on),
                        ..radios
                    });
                    set_radio(self.hwnd, RadioKind::WiFi, !on);
                }
                None => self.close_then(After::Open(w!("ms-settings:network"))),
            },
            Target::WifiRow => self.close_then(After::Open(if radios.wifi.is_some() {
                w!("ms-settings:network-wifi")
            } else {
                w!("ms-settings:network")
            })),
            Target::BluetoothSwitch => match radios.bluetooth {
                Some(on) => {
                    self.radios = Some(Radios {
                        bluetooth: Some(!on),
                        ..radios
                    });
                    set_radio(self.hwnd, RadioKind::Bluetooth, !on);
                }
                None => self.close_then(After::Open(w!("ms-settings:bluetooth"))),
            },
            Target::FocusSwitch => match self.focus {
                Some(state @ (FocusState::Off | FocusState::On)) => {
                    let on = state == FocusState::Off;
                    crate::devices::set_focus(on);
                    self.focus = Some(if on { FocusState::On } else { FocusState::Off });
                }
                // Held by a rule, or Windows won't say: its own switch is in the
                // notification centre.
                _ => self.close_then(After::WinKey(b'N')),
            },
            Target::FocusRow => self.close_then(After::Open(w!("ms-settings:notifications"))),
            Target::QuickSettings => self.close_then(After::WinKey(b'A')),
            Target::Screenshot => self.close_then(After::Screenshot),
            Target::BluetoothRow => self.close_then(After::BluetoothMenu),
            Target::NearbySharing => return self.show_sharing(true),
            Target::Back if self.outputs_open => return self.show_outputs(false),
            Target::Back if self.system_open => return self.show_system(false),
            Target::Back => return self.show_sharing(false),
            Target::Share(who) => {
                set_nearby_sharing(who);
                self.sharing = nearby_sharing();
                return self.show_sharing(false);
            }
            Target::SharingSettings => self.close_then(After::Open(w!("ms-settings:crossdevice"))),
            Target::Mute => {
                if let Some(volume) = &mut self.volume {
                    volume.muted = !volume.muted;
                    set_muted(volume.muted);
                }
            }
            Target::Outputs => {
                self.outputs_asked = true;
                change_sound(self.hwnd, || true);
            }
            Target::Output(i) => {
                match self.outputs.get(i).cloned() {
                    // The list goes once Windows says it has switched.
                    Some(output) if !output.current => {
                        (self.switching, self.refused) = (true, false);
                        change_sound(self.hwnd, move || sound::set_default(&output));
                    }
                    _ => return self.show_outputs(false),
                }
            }
            Target::Headphones => {
                let current = self.outputs.iter().find(|output| output.current);
                if let Some(output) = current.cloned()
                    && let Some(marked) = output.told
                {
                    change_sound(self.hwnd, move || {
                        sound::mark_headphones(&output, !marked);
                        true
                    });
                }
            }
            Target::SoundSettings => self.close_then(After::Open(w!("ms-settings:sound"))),
            Target::Battery => self.close_then(After::Open(w!("ms-settings:powersleep"))),
            Target::System => return self.show_system(true),
            Target::Fact(_) => {}
            Target::Monitor => self.close_then(After::Monitor),
            Target::Timer => self.close_then(After::Timer),
            Target::Search => self.close_then(After::Search),
            Target::Language => self.close_then(After::Language),
            // Win+Tab.
            Target::TaskView => self.close_then(After::WinKey(0x09)),
            // Windows' own Cast panel.
            Target::ScreenMirroring => self.close_then(After::WinKey(b'K')),
            Target::DarkMode => {
                self.windows_dark = !self.windows_dark;
                set_windows_dark(self.hwnd, self.windows_dark);
            }
            Target::PlayPause => {
                media::send(media::Command::PlayPause);
                if let Some(now) = &mut self.now {
                    now.playing = !now.playing;
                }
            }
            Target::Next => media::send(media::Command::Next),
            Target::Previous => media::send(media::Command::Previous),
            Target::Brightness(_) | Target::Volume => {}
            Target::Edit => return self.set_editing(true),
            Target::Done => return self.set_editing(false),
            Target::Reset => {
                self.info.controls = default_controls();
                self.lay_out();
            }
            Target::Remove(kind) => {
                self.info.controls.remove(kind);
                self.lay_out();
            }
            Target::Add(kind) => {
                // Among those it belongs with.
                let order = Controls::of(&control_layout::ALL);
                self.info.controls.add_as_in(kind, &order);
                self.lay_out();
            }
        }
        self.draw();
    }

    fn close_then(&mut self, after: After) {
        self.after = Some(after);
        self.done = true;
    }

    /// What the keyboard goes to, in order: all that answers now.
    fn stops(&self) -> Vec<Target> {
        let mut stops: Vec<Target> = Vec::new();
        for &(target, _) in &self.targets {
            let answers = !matches!(target, Target::Fact(_)) && (!self.editing || target.edits());
            if answers && !stops.contains(&target) {
                stops.push(target);
            }
        }
        stops
    }

    /// Does what the keyboard is on, `target`. A control taken out or put back leaves it on
    /// the next of the same kind, not at the start again.
    fn press_key(&mut self, target: Target) {
        let alike = |state: &Self| -> Vec<Target> {
            let kind = std::mem::discriminant(&target);
            let mut stops = state.stops();
            stops.retain(|stop| std::mem::discriminant(stop) == kind);
            stops
        };
        let at = alike(self).iter().position(|&stop| stop == target);
        self.click(target);
        if self.editing && self.keyed.is_none() {
            let left = alike(self);
            let next = left.get(at.unwrap_or_default()).or(left.last());
            self.keyed = Some(next.copied().unwrap_or(Target::Done));
            self.draw();
        }
    }

    /// Has the keyboard's next target after the one it's on, or the one before that.
    fn step(&mut self, on: bool) {
        let stops = self.stops();
        if stops.is_empty() {
            return;
        }
        let n = stops.len();
        let at = self.keyed.and_then(|k| stops.iter().position(|&t| t == k));
        let next = match (at, on) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.keyed = Some(stops[next]);
        self.draw();
    }

    /// Does what `key` asks of the panel. Returns whether that's anything.
    fn key(&mut self, key: u16, shift: bool) -> bool {
        let value = match self.keyed {
            Some(Target::Volume) => self.volume.map(|v| if v.muted { 0.0 } else { v.level }),
            Some(Target::Brightness(i)) => self.displays.get(i).map(|d| d.level),
            _ => None,
        };
        match (key, self.keyed) {
            (k, _) if k == VK_TAB.0 => self.step(!shift),
            (k, Some(slider)) if (k == VK_LEFT.0 || k == VK_RIGHT.0) && value.is_some() => {
                let by = if k == VK_RIGHT.0 { STEP } else { -STEP };
                let value = (value.unwrap_or_default() + by).clamp(0.0, 1.0);
                self.set_slider(slider, value);
            }
            (k, _) if k == VK_DOWN.0 || k == VK_RIGHT.0 => self.step(true),
            (k, _) if k == VK_UP.0 || k == VK_LEFT.0 => self.step(false),
            (k, Some(target)) if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                self.press_key(target);
            }
            _ => return false,
        }
        true
    }

    /// Takes what the other threads found out.
    fn take_readings(&mut self) {
        let Ok(mut readings) = READINGS.lock() else {
            return;
        };
        if let Some(radios) = readings.radios.take() {
            self.radios = Some(radios);
        }
        if let Some(displays) = readings.brightness.take()
            && !matches!(self.dragging, Some(Target::Brightness(_)))
        {
            self.displays = displays;
        }
        if let Some(power) = readings.power.take() {
            self.power = power;
        }
        let sounds = readings.sounds.take();
        drop(readings);
        if let Some(sounds) = sounds {
            self.take_sounds(sounds);
        }
        self.windows_dark = crate::theme::windows_dark();
        self.sharing = nearby_sharing();
        self.lay_out();
        self.draw();
    }

    /// Reads the volume and what's playing again.
    fn refresh(&mut self) {
        let volume = if self.dragging == Some(Target::Volume) {
            self.volume
        } else {
            status::volume()
        };
        // It can be switched elsewhere while the panel is open.
        let focus = focus_seen();
        if focus != self.focus {
            self.focus = focus;
            self.draw();
        }
        let now = media::now_playing();
        if (volume, &now) != (self.volume, &self.now) {
            let tiles_changed =
                volume.is_some() != self.volume.is_some() || now.is_some() != self.now.is_some();
            (self.volume, self.now) = (volume, now);
            if tiles_changed {
                self.lay_out();
            }
            self.draw();
        }
    }

    fn draw(&mut self) {
        let Some(surface) = &self.surface else { return };
        if let Some(canvas) = self.render() {
            surface.present_faded(self.hwnd, &canvas, self.position, self.coming.alpha());
            let size = (canvas.width(), canvas.height());
            let [left, top, width, height] = self.sheet_area();
            let bar = crate::glass::Bar {
                left,
                top,
                width,
                height,
                radius: self.px(crate::design::PANEL_RADIUS),
            };
            self.sheet.sync_panel(self.hwnd, self.position, size, bar);
            self.sheet.fade(self.coming.opacity());
        }
    }

    /// The panel in its window.
    fn sheet_area(&self) -> [f32; 4] {
        let m = self.px(MARGIN).round();
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        [m, m, w - 2.0 * m, h - 2.0 * m]
    }

    fn render(&self) -> Option<Pixmap> {
        let mut canvas = Pixmap::new(self.size.0 as u32, self.size.1 as u32)?;
        let c = &mut canvas;
        let s = self.scale;

        // The sheet: over glass, which draws its shadow, background and edge, only kept
        // clickable.
        let [x, y, w, h] = self.sheet_area();
        let radius = crate::design::PANEL_RADIUS * s;
        if crate::glass::on() {
            fill_rounded(c, x, y, w, h, radius, Color::from_rgba8(0, 0, 0, 1));
        } else {
            let look = crate::render::Shadow {
                steps: 8,
                spread: 2.0 * s,
                drop: 4.0 * s,
                alpha: 9,
            };
            crate::render::shadow(c, x, y, w, h, radius, look);
            fill_rounded(c, x, y, w, h, radius, crate::theme::sheet());
            if let Some(edge) = rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, radius) {
                let line = crate::theme::line();
                c.stroke_shape(&edge, &paint(line), &self::line(1.0));
            }
        }

        // The cards, and the buttons, which are one each.
        for mark in &self.cards {
            glass_mark(c, mark, s, crate::theme::group());
        }
        for mark in &self.marks {
            let target = mark.target.unwrap_or(Target::Back);
            match target {
                Target::Done => glass_mark(c, mark, s, crate::theme::accent(255)),
                _ if is_button(target) => glass_mark(c, mark, s, crate::theme::group()),
                // The switches light up themselves, and a slider has its knob.
                _ if is_switch(target) || is_slider(target) => continue,
                _ => {}
            }
            match self.touch(target) {
                Touch::None => {}
                Touch::Over => fill_mark(c, mark, crate::theme::hover()),
                Touch::Down => fill_mark(c, mark, crate::theme::pressed()),
            }
        }
        for &[x, y, w, h] in &self.lines {
            fill_rounded(c, x, y, w, h, 0.0, crate::theme::line());
        }
        // The one held to be moved.
        let held = self
            .placed
            .iter()
            .find(|(kind, _)| self.moving == Some(*kind));
        if let Some(&(_, [x, y, w, h])) = held {
            fill_rounded(c, x, y, w, h, 12.0 * s, crate::theme::pressed());
        }

        for &(kind, area) in &self.placed {
            match kind.group() {
                Group::Links => self.draw_link(c, kind, area),
                Group::Sliders => {}
                Group::Music => self.draw_music(c, area),
                Group::Buttons => self.draw_button(c, button_of(kind), area),
                Group::Facts if kind == Kind::Battery => self.draw_battery(c, area),
                Group::Facts => self.draw_system(c, area),
            }
        }
        if let Some(mark) = self.marks.iter().find(|m| m.target == Some(Target::Edit)) {
            self.draw_button(c, Target::Edit, mark.area);
        }
        self.draw_sliders(c);
        self.draw_editing(c);
        self.draw_list(c);

        if let Some(keyed) = self.keyed
            && let Some(mark) = self.marks.iter().find(|m| m.target == Some(keyed))
        {
            let [x, y, w, h] = mark.area;
            // A row fills its card from side to side: the ring stays inside. On whole pixels
            // it can be a little less wide than that.
            let whole = w > self.px(FULL) - 2.0;
            let (x, y, w, h, r) = match mark.corners[0] == mark.corners[2] && !whole {
                true => (x, y, w, h, mark.corners[0]),
                false => {
                    let by = 4.0 * s;
                    (x + by, y + by, w - 2.0 * by, h - 2.0 * by, 11.0 * s)
                }
            };
            crate::design::focus_ring(c, (x, y, w, h), r, s);
        }
        Some(canvas)
    }

    /// A connection: its round switch, its name over its state, and the way on.
    fn draw_link(&self, canvas: &mut Pixmap, kind: Kind, [x, y, w, h]: [f32; 4]) {
        let s = self.scale;
        let (sign, name, state, on, switch) = match kind {
            Kind::Wifi => {
                let (name, on, state) = self.network();
                let wired = name == "Network";
                let sign = if wired { Sign::Wired } else { Sign::Wifi };
                (sign, name, state, on, Target::WifiSwitch)
            }
            Kind::Bluetooth => {
                let on = self.radios.map(|r| r.bluetooth == Some(true));
                let state = match on {
                    // Not read yet, which only the first time shows.
                    None => "…",
                    Some(true) => "On",
                    Some(false) => "Off",
                };
                let on = on == Some(true);
                let switch = Target::BluetoothSwitch;
                (Sign::Bluetooth, "Bluetooth", state.to_owned(), on, switch)
            }
            Kind::Focus => {
                let on = matches!(self.focus, Some(FocusState::On | FocusState::Held));
                let state = if on { "On" } else { "Off" };
                let switch = Target::FocusSwitch;
                (Sign::Moon, "Do Not Disturb", state.to_owned(), on, switch)
            }
            _ => {
                let state = match self.sharing {
                    0 => "Off",
                    1 => "My devices",
                    _ => "Everyone",
                };
                let (on, switch) = (self.sharing != 0, Target::NearbySharing);
                (Sign::Nearby, "Nearby", state.to_owned(), on, switch)
            }
        };
        let mid = y + h / 2.0;
        let (cx, r) = (x + (10.0 + DISC / 2.0) * s, DISC / 2.0 * s);
        // Nearby's disc lights up with its row.
        let touch = match switch {
            Target::NearbySharing => Touch::None,
            switch => self.touch(switch),
        };
        let (fill, ink) = match (on, touch) {
            (true, Touch::None) => (crate::theme::accent(255), Color::WHITE),
            (true, Touch::Over) => (crate::theme::accent_hover(255), Color::WHITE),
            (true, Touch::Down) => (crate::theme::accent_pressed(255), Color::WHITE),
            (false, Touch::None) => (crate::theme::hover(), crate::theme::ink(255)),
            (false, _) => (crate::theme::pressed(), crate::theme::ink(255)),
        };
        circle(canvas, cx, mid, r, fill);
        crate::signs::draw(canvas, sign, cx, mid, 18.0 * s, ink);
        let end = x + w - 17.5 * s;
        let ink = crate::theme::ink(255);
        crate::signs::draw(canvas, Sign::Right, end, mid, 12.0 * s, ink);
        let left = x + 54.0 * s;
        let room = end - 6.0 * s - left;
        // The longest name is a little smaller, so that it fits.
        let size = if kind == Kind::Focus { 12.0 } else { 12.5 };
        self.words(canvas, name, (size, true), left, mid - 7.9 * s, room, 1.0);
        let faint = crate::theme::faint();
        self.words(
            canvas,
            &state,
            (11.5, false),
            left,
            mid + 8.6 * s,
            room,
            faint,
        );
    }

    /// The name of the connection, whether it's on, and what it's connected to.
    fn network(&self) -> (&'static str, bool, String) {
        if let Some(on) = self.radios.and_then(|r| r.wifi) {
            let state = match (on, &self.info.wifi_name) {
                (false, _) => "Off".to_owned(),
                (true, Some(name)) if !name.is_empty() => name.clone(),
                (true, _) => "On".to_owned(),
            };
            return ("Wi-Fi", on, state);
        }
        // No Wi-Fi radio, or not read yet: the connection as the menu bar shows it.
        match self.info.network {
            Network::WiFi(_) => {
                let name = self.info.wifi_name.clone();
                ("Wi-Fi", true, name.unwrap_or_else(|| "On".to_owned()))
            }
            Network::Wired => ("Network", true, "Ethernet".to_owned()),
            Network::Offline => ("Network", false, "Not connected".to_owned()),
        }
    }

    /// A button: its sign over its name.
    fn draw_button(&self, canvas: &mut Pixmap, target: Target, [x, y, w, _]: [f32; 4]) {
        let s = self.scale;
        let (sign, name) = match target {
            Target::TaskView => (Sign::Task, "Task View"),
            Target::ScreenMirroring => (Sign::Mirror, "Mirror"),
            // What it switches to.
            Target::DarkMode if self.windows_dark => (Sign::Dark, "Light Mode"),
            Target::DarkMode => (Sign::Dark, "Dark Mode"),
            Target::Screenshot => (Sign::Screenshot, "Screenshot"),
            Target::Timer => (Sign::Timer, "Timer"),
            Target::Search => (Sign::Search, "Spotlight"),
            Target::Language => (
                Sign::Keyboard,
                self.info.language.as_deref().unwrap_or_default(),
            ),
            Target::QuickSettings => (Sign::Sliders, "Windows"),
            _ => (Sign::Edit, "Edit"),
        };
        let cx = x + w / 2.0;
        let ink = crate::theme::ink(255);
        crate::signs::draw(canvas, sign, cx, y + 20.0 * s, 21.0 * s, ink);
        let style = text::Style {
            size: 11.5 * s,
            bold: true,
        };
        let room = (w - 6.0 * s) as u32;
        if let Some((image, used)) = text::render(name, &style, room) {
            let (left, top) = (cx - used as f32 / 2.0, y + 43.0 * s);
            let top = top - image.height() as f32 / 2.0;
            crate::render::blit_text(canvas, &image, left, top, 1.0);
        }
    }

    /// What's playing: its picture, its name and the buttons, which are faint and do nothing
    /// while nothing is.
    fn draw_music(&self, canvas: &mut Pixmap, [x, y, w, h]: [f32; 4]) {
        let s = self.scale;
        let (left, side) = ((x + 12.0 * s).round(), (44.0 * s).round());
        let (top, mid) = ((y + (h - side) / 2.0).round(), y + h / 2.0);
        let round = 0.22 * side;
        let art = self.now.as_ref().and_then(|now| now.art.as_ref());
        match art {
            Some(art) => crate::render::rounded_picture(canvas, art, left, top, side, round),
            None => {
                fill_rounded(canvas, left, top, side, side, round, crate::theme::hover());
                let (cx, cy) = (left + side / 2.0, top + side / 2.0);
                let ink = crate::theme::ink(120);
                crate::signs::draw(canvas, Sign::Note, cx, cy, 20.0 * s, ink);
            }
        }
        let text_x = x + 66.0 * s;
        let room = x + w - (10.0 + 96.0 + 8.0) * s - text_x;
        let faint = crate::theme::faint();
        match &self.now {
            Some(now) if !now.artist.is_empty() => {
                let (title, artist) = (now.title.as_str(), now.artist.as_str());
                self.words(
                    canvas,
                    title,
                    (13.0, true),
                    text_x,
                    mid - 8.8 * s,
                    room,
                    1.0,
                );
                self.words(
                    canvas,
                    artist,
                    (12.0, false),
                    text_x,
                    mid + 9.2 * s,
                    room,
                    faint,
                );
            }
            Some(now) => self.words(canvas, &now.title, (13.0, true), text_x, mid, room, 1.0),
            None => self.words(
                canvas,
                "Not Playing",
                (13.0, true),
                text_x,
                mid,
                room,
                faint,
            ),
        }
        let playing = self.now.as_ref().is_some_and(|now| now.playing);
        let ink = crate::theme::ink(if self.now.is_some() { 255 } else { 100 });
        let play = if playing { Sign::Pause } else { Sign::Play };
        if self.now.is_some() && matches!(self.touch(Target::PlayPause), Touch::None) {
            crate::render::circle(
                canvas,
                x + w - 58.0 * s,
                mid,
                15.0 * s,
                crate::theme::hover(),
            );
        }
        for (i, sign) in [Sign::Previous, play, Sign::Next].into_iter().enumerate() {
            let cx = x + w - (10.0 + 80.0 - i as f32 * 32.0) * s;
            crate::signs::draw(canvas, sign, cx, mid, 17.0 * s, ink);
        }
    }

    /// The sliders: each with its sign, its name and how far it's up over it.
    fn draw_sliders(&self, canvas: &mut Pixmap) {
        let s = self.scale;
        let displays = self.displays.iter().enumerate();
        let displays = displays.map(|(i, d)| (Target::Brightness(i), d.name.as_str(), d.level));
        let sound = self.volume.map(|v| {
            let level = if v.muted { 0.0 } else { v.level };
            (Target::Volume, "Sound", level)
        });
        let ink = crate::theme::ink(255);
        let faint = crate::theme::faint();
        for (slider, name, value) in displays.chain(sound) {
            let Some(area) = self.area(slider) else {
                continue;
            };
            let (left, right) = (area.left as f32, area.right as f32);
            let head = area.top as f32 - 12.0 * s;
            let mut end = right;
            let muted = slider == Target::Volume && self.volume.is_some_and(|v| v.muted);
            let figure = if muted {
                "Muted".to_owned()
            } else {
                format!("{}%", (value * 100.0).round())
            };
            if let Some((image, used)) = self.picture(&figure, 12.0, false, 60.0 * s) {
                end = right - used as f32;
                let top = head - image.height() as f32 / 2.0;
                crate::render::blit_text(canvas, &image, end.round(), top, faint);
            }
            let mut name_x = left + 25.0 * s;
            if slider == Target::Volume {
                name_x = left + 31.0 * s;
                let sign = if muted { Sign::Mute } else { Sign::Sound };
                crate::signs::draw(canvas, sign, left + 12.0 * s, head, 18.0 * s, ink);
                if let Some(list) = self.area(Target::Outputs) {
                    let end = list.right as f32 - 9.0 * s;
                    let from = list.left as f32 + 3.0 * s;
                    let mut faded = ink;
                    faded.apply_opacity(faint);
                    crate::signs::draw(canvas, Sign::Right, end, head, 12.0 * s, faded);
                    let room = end - 6.0 * s - from;
                    let output = self.output_name();
                    self.words(canvas, output, (11.5, false), from, head, room, faint);
                }
            } else {
                crate::signs::draw(canvas, Sign::Sun, left + 9.0 * s, head, 18.0 * s, ink);
            }
            self.words(canvas, name, (13.0, true), name_x, head, end - name_x, 1.0);
            let mid = (area.top + area.bottom) as f32 / 2.0;
            crate::design::slider(canvas, (left, right - left, mid), s, value);
        }
    }

    /// The battery: its charge, and in the room beside it what it's doing.
    fn draw_battery(&self, canvas: &mut Pixmap, [x, y, w, h]: [f32; 4]) {
        let Some(power) = &self.power else { return };
        let s = self.scale;
        let mid = y + h / 2.0;
        let end = x + w;
        // Clear of its remove badge.
        let x = x + if self.editing { 14.0 * s } else { 0.0 };
        crate::menubar::draw_battery(canvas, x + 6.0 * s, mid, 1.05 * s, power.battery);
        let left = x + 38.0 * s;
        let figure = format!("{}%", power.battery.percent);
        let Some((image, used)) = self.picture(&figure, 12.0, false, w) else {
            return;
        };
        let top = mid - image.height() as f32 / 2.0;
        crate::render::blit_text(canvas, &image, left, top, 1.0);
        let Some(doing) = power_state(power) else {
            return;
        };
        let from = left + used as f32 + 7.0 * s;
        let room = end - from;
        if self.words_wide(&doing, 11.5, false) * s <= room {
            let faint = crate::theme::faint();
            self.words(canvas, &doing, (11.5, false), from, mid, room, faint);
        }
    }

    /// How busy the computer is: its processor, and how much of its memory.
    fn draw_system(&self, canvas: &mut Pixmap, [x, y, w, h]: [f32; 4]) {
        let s = self.scale;
        let mid = y + h / 2.0;
        // A digit less leaves its room, so nothing moves.
        let share = |n: u8| format!("{}{n}%", if n < 10 { "\u{2007}" } else { "" });
        let words = match &self.usage {
            Some(usage) => format!(
                "CPU {}   Memory {}",
                share(usage.cpu),
                share(usage.memory())
            ),
            None => "CPU –   Memory –".to_owned(),
        };
        let ink = crate::theme::ink(255);
        crate::signs::draw(canvas, Sign::Right, x + w - 12.0 * s, mid, 12.0 * s, ink);
        let right = x + w - 24.0 * s;
        let Some((image, used)) = self.picture(&words, 12.0, false, w) else {
            return;
        };
        let left = (right - used as f32).round();
        crate::render::blit_text(canvas, &image, left, mid - image.height() as f32 / 2.0, 1.0);
        // Its remove badge stands there.
        if self.editing {
            return;
        }
        let share = self.usage.map_or(0.0, |usage| f32::from(usage.cpu) / 100.0);
        draw_gauge(canvas, left - 14.5 * s, mid, 17.0 * s, ink, share);
    }

    /// The list in the controls' place. Nearby Sharing's choices: a way back, the three with a
    /// tick on the one in force, and its settings. The sound outputs and the computer's figures
    /// likewise.
    fn draw_list(&self, canvas: &mut Pixmap) {
        let title = match (self.sharing_open, self.outputs_open, self.system_open) {
            (true, ..) => "Nearby Sharing",
            (_, true, _) => "Sound Output",
            (_, _, true) => "System",
            _ => return,
        };
        let s = self.scale;
        let ink = crate::theme::ink(255);
        for &(target, area) in &self.targets {
            let (left, right) = (area.left as f32, area.right as f32);
            let (cx, cy) = centre(&area);
            let row = |canvas: &mut Pixmap, sign: Option<Sign>, words: &str, ticked: bool| {
                let mut x = left + 14.0 * s;
                if let Some(sign) = sign {
                    crate::signs::draw(canvas, sign, left + 21.0 * s, cy, 18.0 * s, ink);
                    x = left + 38.0 * s;
                }
                let room = right - 38.0 * s - x;
                self.words(canvas, words, (13.0, false), x, cy, room, 1.0);
                if ticked {
                    crate::signs::draw(canvas, Sign::Check, right - 20.0 * s, cy, 16.0 * s, ink);
                }
            };
            match target {
                Target::Back => {
                    crate::signs::draw(canvas, Sign::Left, cx, cy, 18.0 * s, ink);
                    let x = right + 10.0 * s;
                    self.words(canvas, title, (13.0, true), x, cy, 200.0 * s, 1.0);
                }
                Target::Output(i) => {
                    if let Some(output) = self.outputs.get(i) {
                        let sign = match output.kind {
                            sound::Kind::Headphones => Sign::Headphones,
                            sound::Kind::Display => Sign::Screen,
                            sound::Kind::Speakers => Sign::Sound,
                        };
                        row(canvas, Some(sign), &output.name, output.current);
                    }
                }
                Target::Headphones => {
                    let ticked = self.told() == Some(true);
                    row(canvas, None, "These Are Headphones", ticked);
                }
                Target::SoundSettings => row(canvas, None, "Sound Settings…", false),
                Target::Fact(fact) => {
                    row(canvas, None, fact.name(), false);
                    let figure = match &self.usage {
                        Some(usage) => fact.figure(usage),
                        None => "–".to_owned(),
                    };
                    if let Some((image, used)) = self.picture(&figure, 13.0, false, right - left) {
                        let x = (right - 14.0 * s - used as f32).round();
                        let y = cy - image.height() as f32 / 2.0;
                        crate::render::blit_text(canvas, &image, x, y, crate::theme::faint());
                    }
                }
                Target::Monitor if own_monitor().is_some() => {
                    row(canvas, None, "Open Activity…", false);
                }
                Target::Monitor => row(canvas, None, "Open Task Manager…", false),
                Target::Share(who) => {
                    row(canvas, None, SHARING[who as usize], who == self.sharing);
                }
                Target::SharingSettings => row(canvas, None, "Nearby Sharing Settings…", false),
                _ => {}
            }
        }
        if let Some([x, y, w, h]) = self.note {
            let words = "Windows didn't switch to it. Sound Settings may.";
            let (x, w) = (x + 14.0 * s, w - 28.0 * s);
            let faint = crate::theme::faint();
            self.words(canvas, words, (12.0, false), x, y + h / 2.0, w, faint);
        }
    }

    /// What editing offers under the controls, and a remove badge on each of them.
    fn draw_editing(&self, canvas: &mut Pixmap) {
        let s = self.scale;
        for &(target, area) in &self.targets {
            let words = match target {
                Target::Done => "Done".to_owned(),
                Target::Reset => "Reset".to_owned(),
                Target::Add(kind) => format!("+  {}", kind.name()),
                _ => continue,
            };
            let room = (area.right - area.left) as f32;
            if let Some((image, used)) = self.picture(&words, 12.0, true, room) {
                let (cx, cy) = centre(&area);
                let (left, top) = (cx - used as f32 / 2.0, cy - image.height() as f32 / 2.0);
                let on_accent = target == Target::Done;
                crate::render::blit_text_on(canvas, &image, left.round(), top, 1.0, on_accent);
            }
        }
        for &(target, area) in &self.targets {
            if !matches!(target, Target::Remove(_)) {
                continue;
            }
            let (cx, cy) = centre(&area);
            let grey = if self.hovered == Some(target) {
                Color::WHITE
            } else {
                Color::from_rgba8(236, 236, 240, 255)
            };
            // A dark rim, which it needs over a white switch or in light.
            circle(
                canvas,
                cx,
                cy,
                (BADGE + 0.75) * s,
                Color::from_rgba8(0, 0, 0, 56),
            );
            circle(canvas, cx, cy, BADGE * s, grey);
            let mut minus = PathBuilder::new();
            minus.move_to(cx - 4.5 * s, cy);
            minus.line_to(cx + 4.5 * s, cy);
            stroke_with(canvas, minus, Color::from_rgba8(28, 28, 30, 255), 1.8 * s);
        }
    }

    /// `words` at `size` points in at most `room` pixels.
    fn picture(&self, words: &str, size: f32, bold: bool, room: f32) -> text::Rendered {
        if words.is_empty() || room < 1.0 {
            return None;
        }
        let size = size * self.scale;
        text::render(words, &text::Style { size, bold }, room as u32)
    }

    /// Writes `words` of a size and boldness from `x`, their middle at `mid`.
    #[allow(clippy::too_many_arguments)]
    fn words(
        &self,
        canvas: &mut Pixmap,
        words: &str,
        (size, bold): (f32, bool),
        x: f32,
        mid: f32,
        room: f32,
        opacity: f32,
    ) {
        if let Some((image, _)) = self.picture(words, size, bold, room) {
            // Letters stand a little low in their picture.
            let y = mid - image.height() as f32 / 2.0 - 0.7 * self.scale;
            crate::render::blit_text(canvas, &image, x, y, opacity);
        }
    }
}

/// How wide the computer's figures are, at the end of their row.
const SYSTEM_W: f32 = 190.0;

/// What the button of `kind` does.
fn button_of(kind: Kind) -> Target {
    match kind {
        Kind::Mirroring => Target::ScreenMirroring,
        Kind::DarkMode => Target::DarkMode,
        Kind::Screenshot => Target::Screenshot,
        Kind::Timer => Target::Timer,
        Kind::Search => Target::Search,
        Kind::Language => Target::Language,
        Kind::QuickSettings => Target::QuickSettings,
        _ => Target::TaskView,
    }
}

/// Whether `target` is a button with a card of its own.
fn is_button(target: Target) -> bool {
    matches!(
        target,
        Target::TaskView
            | Target::ScreenMirroring
            | Target::DarkMode
            | Target::Screenshot
            | Target::Timer
            | Target::Search
            | Target::Language
            | Target::QuickSettings
            | Target::Edit
            | Target::Reset
            | Target::Add(_)
    )
}

fn is_switch(target: Target) -> bool {
    matches!(
        target,
        Target::WifiSwitch | Target::BluetoothSwitch | Target::FocusSwitch
    )
}

fn is_slider(target: Target) -> bool {
    matches!(target, Target::Brightness(_) | Target::Volume)
}

/// `mark` as a piece of glass of its own.
fn glass_mark(canvas: &mut Pixmap, mark: &Mark, s: f32, colour: Color) {
    let [x, y, w, h] = mark.area;
    crate::design::piece(canvas, (x, y, w, h), mark.corners[0], s, colour);
}

fn fill_mark(canvas: &mut Pixmap, mark: &Mark, colour: Color) {
    if let Some(shape) = crate::render::cornered_rect(mark.area, mark.corners) {
        canvas.fill_shape(&shape, &paint(colour));
    }
}

fn centre(r: &RECT) -> (f32, f32) {
    (
        (r.left + r.right) as f32 / 2.0,
        (r.top + r.bottom) as f32 / 2.0,
    )
}

fn line(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    }
}

fn stroke_with(canvas: &mut Pixmap, path: PathBuilder, colour: Color, width: f32) {
    if let Some(path) = path.finish() {
        canvas.stroke_shape(&path, &paint(colour), &line(width));
    }
}

fn fill_with(canvas: &mut Pixmap, path: PathBuilder, colour: Color) {
    if let Some(path) = path.finish() {
        canvas.fill_shape(&path, &paint(colour));
    }
}

/// What the battery is doing, in a few words; None while that isn't known.
fn power_state(power: &Power) -> Option<String> {
    let plugged_in = power.plugged_in == Some(true);
    Some(match power.seconds_left {
        _ if power.battery.charging => "Charging".to_owned(),
        _ if plugged_in && power.battery.percent >= 100 => "Charged".to_owned(),
        _ if plugged_in => "Not Charging".to_owned(),
        Some(seconds) if seconds < 3600 => format!("{} min left", seconds / 60),
        Some(seconds) => format!("{}:{:02} left", seconds / 3600, seconds / 60 % 60),
        None => return None,
    })
}

/// A dial `size` pixels wide, its hand turned as far as `share`, from 0 to 1.
fn draw_gauge(canvas: &mut Pixmap, cx: f32, cy: f32, size: f32, ink: Color, share: f32) {
    crate::signs::draw(canvas, Sign::Dial, cx, cy, size, ink);
    let k = size / 24.0;
    // From low at the left over the top to low at the right.
    let angle = (165.0 - 150.0 * share.clamp(0.0, 1.0)).to_radians();
    let mut hand = PathBuilder::new();
    let y = cy + 2.0 * k;
    hand.move_to(cx, y);
    hand.line_to(cx + angle.cos() * 7.4 * k, y - angle.sin() * 7.4 * k);
    stroke_with(canvas, hand, ink, 1.9 * k);
}

/// A screen in front of another, for mirroring to one.
pub fn draw_mirroring(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let mut behind = PathBuilder::new();
    let (left, top, right, bottom) = (cx - 8.0 * s, cy - 7.0 * s, cx + 4.0 * s, cy + 2.5 * s);
    let r = 1.5 * s;
    behind.move_to(cx - 5.0 * s, bottom);
    behind.line_to(left + r, bottom);
    behind.quad_to(left, bottom, left, bottom - r);
    behind.line_to(left, top + r);
    behind.quad_to(left, top, left + r, top);
    behind.line_to(right - r, top);
    behind.quad_to(right, top, right, top + r);
    behind.line_to(right, cy - 3.0 * s);
    stroke_with(canvas, behind, ink, 1.5 * s);
    if let Some(front) = rounded_rect(cx - 5.0 * s, cy - 3.0 * s, 13.0 * s, 10.0 * s, 1.5 * s) {
        canvas.stroke_shape(&front, &paint(ink), &line(1.5 * s));
    }
}

/// The Bluetooth rune.
pub fn draw_bluetooth(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (a, b) = (4.0 * s, 8.0 * s);
    let mut path = PathBuilder::new();
    path.move_to(cx - a, cy - a);
    path.line_to(cx + a, cy + a);
    path.line_to(cx, cy + b);
    path.line_to(cx, cy - b);
    path.line_to(cx + a, cy - a);
    path.line_to(cx - a, cy + a);
    stroke_with(canvas, path, ink, 1.6 * s);
}

/// A crescent moon: a disc with a bite cleared out of it. Drawn on its own first, so the bite
/// takes nothing from the button under it, which glass shows through.
pub fn draw_moon(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let side = (18.0 * s).ceil() as u32;
    let Some(mut moon) = Pixmap::new(side, side) else {
        return;
    };
    let half = side as f32 / 2.0;
    let (x, y) = ((cx - half).floor(), (cy - half).floor());
    let (cx, cy) = (cx - x, cy - y);
    circle(&mut moon, cx, cy, 6.5 * s, ink);
    if let Some(bite) = PathBuilder::from_circle(cx + 3.5 * s, cy - 3.0 * s, 5.2 * s) {
        let clear = Paint {
            blend_mode: BlendMode::Clear,
            ..Paint::default()
        };
        moon.fill_shape(&bite, &clear);
    }
    blit(canvas, &moon, x, y, 1.0);
}

/// Previous and next as two triangles; play as one; pause as two bars. All have round corners.
#[allow(clippy::too_many_arguments)]
pub fn draw_media_button(
    canvas: &mut Pixmap,
    cx: f32,
    cy: f32,
    s: f32,
    command: media::Command,
    playing: bool,
    ink: Color,
) {
    let mut path = PathBuilder::new();
    let h = 6.0 * s;
    let triangle = |path: &mut PathBuilder, tip: f32, back: f32| {
        // Each corner starts and ends this far along its sides.
        let long = (tip - back).hypot(h);
        let (dx, dy, up) = ((tip - back) / long * 1.7 * s, h / long * 1.7 * s, 1.4 * s);
        path.move_to(back, cy - h + up);
        path.quad_to(back, cy - h, back + dx, cy - h + dy);
        path.line_to(tip - dx, cy - dy);
        path.quad_to(tip, cy, tip - dx, cy + dy);
        path.line_to(back + dx, cy + h - dy);
        path.quad_to(back, cy + h, back, cy + h - up);
        path.close();
    };
    match command {
        media::Command::PlayPause if playing => {
            for left in [cx - 5.0 * s, cx + 1.5 * s] {
                if let Some(bar) = rounded_rect(left, cy - 7.0 * s, 3.5 * s, 14.0 * s, 1.0 * s) {
                    path.push_path(&bar);
                }
            }
        }
        media::Command::PlayPause => triangle(&mut path, cx + 7.0 * s, cx - 5.0 * s),
        media::Command::Next => {
            triangle(&mut path, cx + 1.0 * s, cx - 8.0 * s);
            triangle(&mut path, cx + 9.0 * s, cx);
        }
        media::Command::Previous => {
            triangle(&mut path, cx - 1.0 * s, cx + 8.0 * s);
            triangle(&mut path, cx - 9.0 * s, cx);
        }
    }
    fill_with(canvas, path, ink);
}

/// Hands `READINGS` to the panel at `hwnd`.
fn post_readings(hwnd: usize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_READ, WPARAM(0), LPARAM(0));
    }
}

/// The computer's Wi-Fi and Bluetooth radios, and whether each is on.
fn radios() -> Radios {
    let mut found = Radios::default();
    let Ok(list) = Radio::GetRadiosAsync().and_then(|op| op.join()) else {
        return found;
    };
    for i in 0..list.Size().unwrap_or(0) {
        let Ok(radio) = list.GetAt(i) else { continue };
        let on = radio.State().is_ok_and(|state| state == RadioState::On);
        match radio.Kind() {
            Ok(RadioKind::WiFi) => found.wifi = Some(found.wifi.unwrap_or(false) || on),
            Ok(RadioKind::Bluetooth) => {
                found.bluetooth = Some(found.bluetooth.unwrap_or(false) || on)
            }
            _ => {}
        }
    }
    found
}

/// Reads the radios on another thread and tells the panel at `hwnd`.
fn read_radios(hwnd: HWND) {
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let found = radios();
        if let Ok(mut readings) = READINGS.lock() {
            readings.radios = Some(found);
        }
        post_readings(hwnd);
    });
}

/// Reads the battery on another thread and tells the panel at `hwnd`.
fn read_power(hwnd: HWND) {
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let found = status::power();
        if let Ok(mut readings) = READINGS.lock() {
            readings.power = Some(found);
        }
        post_readings(hwnd);
    });
}

/// Mutes the speaker or lets it sound again.
fn set_muted(muted: bool) {
    if let Some(speaker) = status::speaker() {
        let _ = unsafe { speaker.SetMute(muted, &status::PANELS) };
    }
}

/// Has `change` do something to the sound outputs, on another thread, then reads them again for
/// the panel at `hwnd`. `change` returns whether Windows did it.
fn change_sound(hwnd: HWND, change: impl FnOnce() -> bool + Send + 'static) {
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let refused = !change();
        let found = Sounds {
            outputs: sound::outputs(),
            volume: status::volume(),
            refused,
        };
        if let Ok(mut readings) = READINGS.lock() {
            readings.sounds = Some(found);
        }
        post_readings(hwnd);
    });
}

/// Whether the Wi-Fi radio is on; None on a computer without one.
pub fn wifi_on() -> Option<bool> {
    // Windows answers on a thread of the multithreaded kind. It isn't waited on for long: a
    // stuck radio service mustn't hold up the menu bar.
    let (answer, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _ = answer.send(radios().wifi);
    });
    answered
        .recv_timeout(std::time::Duration::from_millis(700))
        .ok()
        .flatten()
}

/// Turns the Wi-Fi radio on or off, without waiting for it.
pub fn set_wifi(on: bool) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        switch_radios(RadioKind::WiFi, on);
    });
}

/// What was last read of Do Not Disturb, asking for it to be read again.
fn focus_seen() -> Option<FocusState> {
    let wanted = crate::devices::Wanted {
        focus: true,
        ..Default::default()
    };
    crate::devices::refresh(wanted, HWND::default(), 0);
    crate::devices::seen().focus
}

/// Turns Bluetooth on or off, without waiting for it.
pub fn set_bluetooth(on: bool) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        switch_radios(RadioKind::Bluetooth, on);
        // So the menu bar doesn't go on showing how it was.
        let wanted = crate::devices::Wanted {
            bluetooth: true,
            ..Default::default()
        };
        crate::devices::refresh(wanted, HWND::default(), 0);
    });
}

/// Turns every radio of `kind` on or off.
fn switch_radios(kind: RadioKind, on: bool) {
    let _ = Radio::RequestAccessAsync().and_then(|op| op.join());
    if let Ok(list) = Radio::GetRadiosAsync().and_then(|op| op.join()) {
        let state = if on { RadioState::On } else { RadioState::Off };
        for i in 0..list.Size().unwrap_or(0) {
            let Ok(radio) = list.GetAt(i) else { continue };
            if radio.Kind().is_ok_and(|k| k == kind) {
                let _ = radio.SetStateAsync(state).and_then(|op| op.join());
            }
        }
    }
}

/// Turns every radio of `kind` on or off, then reads them all again for the panel at `hwnd`.
fn set_radio(hwnd: HWND, kind: RadioKind, on: bool) {
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        switch_radios(kind, on);
        if kind == RadioKind::Bluetooth {
            // For the Bluetooth menu, which the row opens.
            let wanted = crate::devices::Wanted {
                bluetooth: true,
                ..Default::default()
            };
            crate::devices::refresh(wanted, HWND::default(), 0);
        }
        let found = radios();
        if let Ok(mut readings) = READINGS.lock() {
            readings.radios = Some(found);
        }
        post_readings(hwnd);
    });
}

/// Who Nearby Sharing takes files from, as Settings → System → Nearby sharing has it.
fn nearby_sharing() -> u32 {
    let mut who = 0u32;
    let mut size = size_of::<u32>() as u32;
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\CDP"),
            w!("NearShareChannelUserAuthzPolicy"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut who).cast()),
            Some(&mut size),
        )
    };
    who
}

/// Sets who Nearby Sharing takes files from, numbered as `nearby_sharing` reads it, writing
/// what Settings does: the choice, and while it's on two copies of it, which switching it
/// off leaves as they were.
fn set_nearby_sharing(who: u32) {
    let cdp = w!(r"Software\Microsoft\Windows\CurrentVersion\CDP");
    let page = w!(r"Software\Microsoft\Windows\CurrentVersion\CDP\SettingsPage");
    let choice = w!("NearShareChannelUserAuthzPolicy");
    let mut writes = vec![(cdp, choice)];
    if who != 0 {
        writes.push((cdp, w!("CdpSessionUserAuthzPolicy")));
        writes.push((page, choice));
    }
    for (key, name) in writes {
        let _ = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                name,
                REG_DWORD.0,
                Some((&raw const who).cast()),
                size_of::<u32>() as u32,
            )
        };
    }
}

/// Puts Windows, apps and taskbar alike, in its dark mode or its light one, as Settings →
/// Personalization → Colors does, then tells the panel at `hwnd`.
pub fn set_windows_dark(hwnd: HWND, dark: bool) {
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let light = u32::from(!dark);
        for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            let _ = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                    name,
                    REG_DWORD.0,
                    Some((&raw const light).cast()),
                    size_of::<u32>() as u32,
                )
            };
        }
        // Everything looks again, Macbar too; the panel is told once they all have.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("ImmersiveColorSet").as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                None,
            );
        }
        post_readings(hwnd);
    });
}

/// A physical monitor, with the screen it shows and whether that's the main one.
struct Monitor {
    physical: PHYSICAL_MONITOR,
    screen: RECT,
    main: bool,
    /// Windows' name for that screen, as `\\.\DISPLAY1`.
    device: [u16; 32],
}

/// Every physical monitor attached, for `f` to use; they're let go afterwards.
fn with_monitors<R>(f: impl FnOnce(&[Monitor]) -> R) -> R {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        list: LPARAM,
    ) -> windows::core::BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) };
        list.push(monitor);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut handles as *mut _ as isize),
        );
    }
    let mut monitors = Vec::new();
    for handle in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // Its size says that there's room for the device's name too.
        let _ = unsafe { GetMonitorInfoW(handle, (&raw mut info).cast::<MONITORINFO>()) };
        let mut count = 0;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(handle, &mut count) }.is_err()
            || count == 0
        {
            continue;
        }
        let mut found = vec![PHYSICAL_MONITOR::default(); count as usize];
        if unsafe { GetPhysicalMonitorsFromHMONITOR(handle, &mut found) }.is_ok() {
            monitors.extend(found.into_iter().map(|physical| Monitor {
                physical,
                screen: info.monitorInfo.rcMonitor,
                // MONITORINFOF_PRIMARY
                main: info.monitorInfo.dwFlags & 1 != 0,
                device: info.szDevice,
            }));
        }
    }
    let result = f(&monitors);
    let physical: Vec<PHYSICAL_MONITOR> = monitors.iter().map(|m| m.physical).collect();
    if !physical.is_empty() {
        let _ = unsafe { DestroyPhysicalMonitors(&physical) };
    }
    result
}

/// A monitor's brightness range and where it is now, if it answers.
fn brightness_of(monitor: &Monitor) -> Option<(u32, u32, u32)> {
    let (mut low, mut now, mut high) = (0, 0, 0);
    let answered = unsafe {
        GetMonitorBrightness(
            monitor.physical.hPhysicalMonitor,
            &mut low,
            &mut now,
            &mut high,
        )
    } != 0;
    (answered && high > low).then_some((low, now, high))
}

/// Names for displays on `screens` (each one's screen, and whether it's the main one): just
/// "Display" for one; otherwise the main one is "Main Display" and the rest are named for
/// where they sit beside it, numbered if two would share a name.
fn display_names(screens: &[(RECT, bool)]) -> Vec<String> {
    if screens.len() == 1 {
        return vec!["Display".to_owned()];
    }
    let centre = |r: &RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let main = screens
        .iter()
        .find(|(_, main)| *main)
        .map_or((0, 0), |(r, _)| centre(r));
    let names: Vec<&str> = screens
        .iter()
        .map(|(r, is_main)| {
            let (x, y) = centre(r);
            let (dx, dy) = (x - main.0, y - main.1);
            match () {
                _ if *is_main => "Main Display",
                _ if dx.abs() >= dy.abs() && dx < 0 => "Left Display",
                _ if dx.abs() >= dy.abs() => "Right Display",
                _ if dy < 0 => "Upper Display",
                _ => "Lower Display",
            }
        })
        .collect();
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            if names.iter().filter(|n| *n == name).count() == 1 {
                name.to_string()
            } else {
                let nth = names[..=i].iter().filter(|n| *n == name).count();
                format!("{name} {nth}")
            }
        })
        .collect()
}

/// Every screen whose brightness can be set, left to right. Monitors answer over their
/// cable (DDC/CI), which takes a moment, and some don't answer at all; a laptop's own screen
/// is asked through Windows (see `backlight`).
fn displays() -> Vec<Display> {
    let found: Vec<(usize, RECT, bool, f32)> = with_monitors(|monitors| {
        // The screen whose built-in panel is listed, so it isn't listed twice.
        let mut built_in = None;
        monitors
            .iter()
            .enumerate()
            .filter_map(|(index, monitor)| {
                let level = match brightness_of(monitor) {
                    Some((low, now, high)) => now.saturating_sub(low) as f32 / (high - low) as f32,
                    None if built_in != Some(monitor.device) => {
                        let level = crate::backlight::level(&monitor.device)?;
                        built_in = Some(monitor.device);
                        level
                    }
                    None => return None,
                };
                Some((index, monitor.screen, monitor.main, level.clamp(0.0, 1.0)))
            })
            .collect()
    });
    let screens: Vec<(RECT, bool)> = found.iter().map(|f| (f.1, f.2)).collect();
    let mut displays: Vec<(i32, Display)> = found
        .iter()
        .zip(display_names(&screens))
        .map(|(&(index, screen, _, level), name)| (screen.left, Display { index, name, level }))
        .collect();
    displays.sort_by_key(|(left, display)| (*left, display.index));
    displays.into_iter().map(|(_, display)| display).collect()
}

/// Reads the brightness on another thread and tells the panel at `hwnd`.
fn read_brightness(hwnd: HWND) {
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let found = displays();
        if let Ok(mut readings) = READINGS.lock() {
            readings.brightness = Some(found);
        }
        post_readings(hwnd);
    });
}

/// Each monitor whose brightness can be set, left to right: its index for `set_brightness`,
/// its name and its level from 0 to 1. Monitors are slow to answer, so the wait is bounded.
pub fn brightness() -> Vec<(usize, String, f32)> {
    let (answer, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = answer.send(displays());
    });
    answered
        .recv_timeout(std::time::Duration::from_millis(1500))
        .unwrap_or_default()
        .into_iter()
        .map(|d| (d.index, d.name, d.level))
        .collect()
}

/// The brightness waiting to be set for each monitor (by its index), and whether a thread
/// is setting it.
static WANTED_BRIGHTNESS: Mutex<Vec<(usize, f32)>> = Mutex::new(Vec::new());
static SETTING_BRIGHTNESS: AtomicBool = AtomicBool::new(false);

/// Sets the monitor at `index` to `value`, from 0 to 1. Setting takes a while, so a slider
/// dragged quickly only sends the latest value once the last one is done.
pub fn set_brightness(index: usize, value: f32) {
    if let Ok(mut wanted) = WANTED_BRIGHTNESS.lock() {
        wanted.retain(|(i, _)| *i != index);
        wanted.push((index, value));
    }
    if SETTING_BRIGHTNESS.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        loop {
            let next = WANTED_BRIGHTNESS
                .lock()
                .map(|mut w| std::mem::take(&mut *w))
                .unwrap_or_default();
            if next.is_empty() {
                SETTING_BRIGHTNESS.store(false, Ordering::Release);
                // A value may have come in just before the flag went down.
                let more = WANTED_BRIGHTNESS.lock().is_ok_and(|w| !w.is_empty());
                if more && !SETTING_BRIGHTNESS.swap(true, Ordering::AcqRel) {
                    continue;
                }
                return;
            }
            with_monitors(|monitors| {
                for (index, value) in next {
                    let Some(monitor) = monitors.get(index) else {
                        continue;
                    };
                    if let Some((low, _, high)) = brightness_of(monitor) {
                        let level = low + ((high - low) as f32 * value).round() as u32;
                        unsafe { SetMonitorBrightness(monitor.physical.hPhysicalMonitor, level) };
                    } else {
                        crate::backlight::set(&monitor.device, value);
                    }
                }
            });
        }
    });
}

/// Runs `f` on the panel's state, if it's showing; never while it's already borrowed.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn control_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let point = || crate::win::point(lparam);
    match message {
        WM_MOUSEMOVE => {
            let (x, y) = point();
            with(|s| {
                if let Some(slider) = s.dragging {
                    s.slide(slider, x);
                    return;
                }
                if s.moving.is_some() {
                    s.move_over(x, y);
                    return;
                }
                let hovered = s.target_at(x, y);
                if hovered != s.hovered {
                    s.hovered = hovered;
                    s.draw();
                }
            });
            LRESULT(0)
        }
        // A press off the panel puts it away; on a slider it starts a drag.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (x, y) = point();
            with(|s| {
                if !s.on_panel(x, y) {
                    if message == WM_LBUTTONDOWN {
                        crate::win::pressed_outside(crate::win::cursor());
                    }
                    s.done = true;
                    return;
                }
                if message == WM_LBUTTONDOWN {
                    s.keyed = None;
                    s.pressed = s.target_at(x, y);
                    if s.pressed.is_some() {
                        s.hovered = s.pressed;
                        s.draw();
                    }
                }
                if s.editing {
                    if message == WM_LBUTTONDOWN && s.target_at(x, y).is_none() {
                        s.start_moving(x, y);
                    }
                    return;
                }
                if message == WM_LBUTTONDOWN
                    && let Some(slider @ (Target::Brightness(_) | Target::Volume)) =
                        s.target_at(x, y)
                {
                    s.dragging = Some(slider);
                    s.slide(slider, x);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point();
            with(|s| {
                let pressed = s.pressed.take();
                if s.dragging.take().is_some() {
                    return;
                }
                if s.moving.take().is_some() {
                    s.draw();
                    return;
                }
                match s.target_at(x, y) {
                    Some(target) if pressed == Some(target) => s.click(target),
                    _ if pressed.is_some() => s.draw(),
                    _ => {}
                }
            });
            LRESULT(0)
        }
        WM_READ => {
            with(|s| s.take_readings());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REFRESH_TIMER => {
            with(|s| {
                s.refresh();
                s.sample();
            });
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == SAMPLE_TIMER => {
            crate::win::stop_timer(hwnd, SAMPLE_TIMER);
            with(|s| s.sample());
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == crate::fade::TIMER => {
            with(|s| {
                let glass = [&s.sheet];
                s.coming.step(hwnd, s.surface.as_ref(), s.position, glass);
            });
            LRESULT(0)
        }
        // The adapter went in or out, or the charge moved. Windows says so itself, so nothing
        // has to look for it.
        WM_POWERBROADCAST => {
            if wparam.0 as u32 == PBT_APMPOWERSTATUSCHANGE {
                read_power(hwnd);
            }
            LRESULT(1)
        }
        WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => {
            with(|s| {
                if s.sharing_open {
                    s.show_sharing(false);
                } else if s.outputs_open {
                    s.show_outputs(false);
                } else if s.system_open {
                    s.show_system(false);
                } else if s.editing {
                    s.set_editing(false);
                } else {
                    s.done = true;
                }
            });
            LRESULT(0)
        }
        // A key held down presses once, or it would turn a switch on and off.
        WM_KEYDOWN
            if lparam.0 & (1 << 30) != 0
                && [VK_RETURN.0, VK_SPACE.0].contains(&(wparam.0 as u16)) =>
        {
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
            if with(|s| s.key(wparam.0 as u16, shift)) != Some(true) {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            with(|s| s.done = true);
            LRESULT(0)
        }
        // Something else took the mouse (a menu, a switch of apps): put the panel away.
        WM_CAPTURECHANGED if lparam.0 as isize != hwnd.0 as isize => {
            with(|s| s.done = true);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn register_class() {
    crate::win::register(crate::win::class(w!("MacbarControlCenter"), control_proc));
}

/// Saves `pictures` in rows of `across` on one sheet, `target/coast/<name>-<look>.png`.
#[cfg(test)]
pub fn save_sheet(name: &str, pictures: &[Pixmap], across: usize) {
    const GAP: u32 = 12;
    let rows = || pictures.chunks(across);
    let wide = |row: &[Pixmap]| row.iter().map(|p| p.width() + GAP).sum::<u32>();
    let tall = |row: &[Pixmap]| row.iter().map(|p| p.height() + GAP).max().unwrap();
    let mut sheet = Pixmap::new(rows().map(wide).max().unwrap(), rows().map(tall).sum()).unwrap();
    sheet.fill(Color::WHITE);
    let mut y = 0;
    for row in rows() {
        let mut x = 0;
        for picture in row {
            blit(&mut sheet, picture, x as f32, y as f32, 1.0);
            x += picture.width() + GAP;
        }
        y += tall(row);
    }
    let look = crate::theme::pick("dark", "light");
    std::fs::create_dir_all("target/coast").unwrap();
    let file = format!("target/coast/{name}-{look}.png");
    sheet.save_png(file).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(
        percent: u8,
        charging: bool,
        plugged_in: Option<bool>,
        seconds_left: Option<u32>,
    ) -> Power {
        Power {
            battery: Battery { percent, charging },
            plugged_in,
            seconds_left,
        }
    }

    /// Speakers that sound plays on, headphones, and a monitor's.
    fn outputs() -> Sounds {
        Sounds {
            outputs: vec![
                Output::example("Speakers", sound::Kind::Speakers, Some(false), true),
                Output::example("AirPods Pro", sound::Kind::Headphones, None, false),
                Output::example("DELL U2723QE", sound::Kind::Display, Some(false), false),
            ],
            volume: Some(Volume {
                level: 0.6,
                muted: false,
            }),
            refused: false,
        }
    }

    fn panel(levels: &[f32], now: Option<NowPlaying>) -> State {
        let screens: Vec<(RECT, bool)> = (0..levels.len())
            .map(|i| {
                let left = i as i32 * 1920;
                (
                    RECT {
                        left,
                        top: 0,
                        right: left + 1920,
                        bottom: 1080,
                    },
                    i == 0,
                )
            })
            .collect();
        let mut state = State {
            hwnd: HWND::default(),
            scale: 1.0,
            full_scale: 1.0,
            pressed: None,
            surface: None,
            position: POINT::default(),
            size: (0, 0),
            targets: Vec::new(),
            marks: Vec::new(),
            cards: Vec::new(),
            lines: Vec::new(),
            keyed: None,
            switching: false,
            refused: false,
            note: None,
            hovered: None,
            dragging: None,
            focus: Some(FocusState::On),
            info: Info {
                network: Network::Wired,
                wifi_name: None,
                battery: None,
                language: Some("EN".to_owned()),
                controls: default_controls(),
            },
            windows_dark: true,
            sharing: 0,
            placed: Vec::new(),
            editing: false,
            sharing_open: false,
            moving: None,
            swapped: None,
            radios: Some(Radios {
                wifi: None,
                bluetooth: Some(true),
            }),
            displays: levels
                .iter()
                .zip(display_names(&screens))
                .enumerate()
                .map(|(index, (&level, name))| Display { index, name, level })
                .collect(),
            volume: Some(Volume {
                level: 0.4,
                muted: false,
            }),
            outputs: Vec::new(),
            outputs_asked: false,
            outputs_open: false,
            sampler: Sampler::default(),
            usage: Some(Usage {
                cpu: 7,
                used: 14_400_000_000,
                total: 33_000_000_000,
                down: 1_300_000,
                up: 24_000,
            }),
            system_open: false,
            power: Some(power(62, false, Some(false), Some(2 * 3600 + 5 * 60))),
            now,
            anchor: POINT { x: 1900, y: 28 },
            done: false,
            after: None,
            sheet: crate::glass::Glass::new(crate::glass::PANEL),
            coming: Default::default(),
        };
        state.lay_out();
        state
    }

    #[test]
    fn the_computers_page_opens_and_its_figures_are_only_read() {
        let mut state = panel(&[0.5], None);
        state.click(Target::System);
        assert!(state.system_open && !state.done);
        let (x, y) = middle(&state, Target::Fact(Fact::Memory));
        assert_eq!(state.target_at(x, y), None);
        assert!(state.area(Target::Volume).is_none());
        state.click(Target::Back);
        assert!(!state.system_open && state.area(Target::Volume).is_some());
        state.click(Target::System);
        state.click(Target::Monitor);
        assert!(state.done && state.after == Some(After::Monitor));
    }

    #[test]
    fn the_timers_button_leaves_the_panel_for_its_menu() {
        let mut state = panel(&[0.5], None);
        state.click(Target::Timer);
        assert!(state.done && state.after == Some(After::Timer));
    }

    #[test]
    fn a_target_is_pressed_only_while_the_pointer_is_on_it() {
        let mut state = panel(&[0.5], None);
        assert!(state.touch(Target::Search) == Touch::None);
        state.hovered = Some(Target::Search);
        assert!(state.touch(Target::Search) == Touch::Over);
        state.pressed = Some(Target::Search);
        assert!(state.touch(Target::Search) == Touch::Down);
        state.hovered = None;
        assert!(state.touch(Target::Search) == Touch::None);
    }

    #[test]
    fn tiles_come_and_go_with_what_the_computer_has() {
        let bare = panel(&[], None);
        assert!(bare.area(Target::Brightness(0)).is_none());
        assert!(bare.area(Target::PlayPause).is_none());
        assert!(bare.area(Target::Volume).is_some());
        let full = panel(
            &[0.5],
            Some(NowPlaying {
                title: "Song".into(),
                artist: "Band".into(),
                app: String::new(),
                playing: true,
                art: None,
            }),
        );
        assert!(full.area(Target::Brightness(0)).is_some());
        assert!(full.area(Target::Brightness(1)).is_none());
        let two = panel(&[0.5, 0.2], None);
        assert!(two.area(Target::Brightness(1)).is_some());
        assert!(full.area(Target::PlayPause).is_some());
        assert!(full.size.1 > bare.size.1, "more tiles make a taller panel");
    }

    #[test]
    fn the_groups_are_where_the_design_has_them() {
        let mut state = panel(&[0.7], None);
        state.power = Some(power(82, false, Some(false), None));
        for scale in [1.0, 1.25, 1.5, 2.0] {
            state.full_scale = scale;
            state.anchor.y = -1000;
            state.lay_out();
            let at = |v: f32| (v * scale).round() as i32;
            let m = at(MARGIN);
            assert_eq!(
                state.size,
                (at(352.0) + 2 * m, at(538.0) + 2 * m),
                "{scale}"
            );
            let area = |target| state.area(target).unwrap();
            let edge = |r: RECT| (r.left, r.top, r.right, r.bottom);
            let place = |x: f32, y: f32, w: f32, h: f32| {
                let at = |v: f32| ((MARGIN + v) * scale).round() as i32;
                (at(x), at(y), at(x + w), at(y + h))
            };
            assert_eq!(edge(area(Target::WifiRow)), place(12.0, 12.0, 164.0, 58.0));
            assert_eq!(
                edge(area(Target::FocusRow)),
                place(176.0, 70.0, 164.0, 58.0)
            );
            assert_eq!(
                edge(area(Target::Brightness(0))),
                place(26.0, 170.5, 300.0, 26.0)
            );
            assert_eq!(edge(area(Target::Volume)), place(26.0, 240.5, 300.0, 26.0));
            assert_eq!(edge(area(Target::TaskView)), place(12.0, 356.0, 77.5, 60.0));
            assert_eq!(edge(area(Target::Edit)), place(262.5, 422.0, 77.5, 60.0));
            assert_eq!(area(Target::Battery).top, area(Target::System).top);
        }
    }

    #[test]
    fn nothing_on_the_panel_overlaps() {
        let song = NowPlaying {
            title: "Song".into(),
            artist: "Band".into(),
            app: String::new(),
            playing: true,
            art: None,
        };
        for (levels, editing) in [(&[0.5][..], false), (&[0.5, 0.2], false), (&[], false)] {
            let mut state = panel(levels, Some(song.clone()));
            state.power = Some(power(100, true, Some(true), None));
            state.outputs = outputs().outputs;
            state.outputs[0].name = "A very long name of a device that never ends".to_owned();
            state.set_editing(editing);
            for (i, (a, r)) in state.targets.iter().enumerate() {
                assert!(r.right > r.left && r.bottom > r.top, "{a:?}");
                for (b, q) in &state.targets[i + 1..] {
                    let apart = r.right <= q.left
                        || q.right <= r.left
                        || r.bottom <= q.top
                        || q.bottom <= r.top;
                    // A switch stands on its row.
                    assert!(apart || is_switch(*a), "{a:?} and {b:?}");
                }
            }
        }
    }

    #[test]
    fn neighbours_that_go_together_share_a_group() {
        let mut state = panel(&[0.5], None);
        let groups = |state: &State| -> Vec<(Group, usize)> {
            let groups = state.groups().into_iter();
            groups.map(|(group, kinds)| (group, kinds.len())).collect()
        };
        // Edit is the eighth button.
        assert_eq!(
            groups(&state),
            [
                (Group::Links, 4),
                (Group::Sliders, 2),
                (Group::Music, 1),
                (Group::Buttons, 8),
                (Group::Facts, 2)
            ]
        );
        // An order of the user's own is kept.
        state.info.controls = Controls::parse("wifi, now_playing, bluetooth, timer, sound");
        assert_eq!(
            groups(&state),
            [
                (Group::Links, 1),
                (Group::Music, 1),
                (Group::Links, 1),
                (Group::Buttons, 2),
                (Group::Sliders, 1)
            ]
        );
        state.lay_out();
        // Alone in its row, it has all of it.
        let wifi = state.area(Target::WifiRow).unwrap();
        assert_eq!((wifi.right - wifi.left) as f32, FULL);
    }

    #[test]
    fn the_keyboard_goes_from_one_to_the_next_and_works_them() {
        let mut state = panel(&[0.5], None);
        assert!(state.key(VK_TAB.0, false));
        assert_eq!(state.keyed, Some(Target::WifiSwitch));
        state.key(VK_TAB.0, false);
        assert_eq!(state.keyed, Some(Target::WifiRow));
        state.key(VK_TAB.0, true);
        state.key(VK_TAB.0, true);
        assert_eq!(state.keyed, Some(Target::System), "round to the last");
        // Into a page and back.
        state.key(VK_RETURN.0, false);
        assert!(state.system_open);
        state.keyed = None;
        state.key(VK_DOWN.0, false);
        assert_eq!(state.keyed, Some(Target::Back));
        state.key(VK_DOWN.0, false);
        assert_eq!(state.keyed, Some(Target::Monitor), "figures are only read");
        state.show_system(false);
        assert_eq!(state.keyed, Some(Target::System), "back on what opened it");
        assert!(!state.key(b'A'.into(), false));
        // Nearby's disc and its name are one stop.
        let mut stops = Vec::new();
        for _ in 0..state.targets.len() {
            state.key(VK_DOWN.0, false);
            stops.push(state.keyed.unwrap());
        }
        let nearby = stops.iter().filter(|&&t| t == Target::NearbySharing);
        assert_eq!(nearby.count(), 1);
    }

    #[test]
    fn a_page_opened_with_the_keyboard_gives_it_back() {
        let mut state = panel(&[0.5], None);
        for (opener, back) in [
            (Target::NearbySharing, Target::Back),
            (Target::System, Target::Back),
            (Target::Edit, Target::Done),
        ] {
            state.keyed = Some(opener);
            state.key(VK_RETURN.0, false);
            assert_eq!(state.keyed, Some(back), "{opener:?}");
            state.key(VK_RETURN.0, false);
            assert_eq!(state.keyed, Some(opener));
        }
        // The outputs come once they're read.
        state.keyed = Some(Target::Outputs);
        state.outputs_asked = true;
        state.take_sounds(outputs());
        state.lay_out();
        assert_eq!(state.keyed, Some(Target::Back));
        state.show_outputs(false);
        assert_eq!(state.keyed, Some(Target::Outputs));
        // With the pointer nothing is marked.
        state.keyed = None;
        state.show_system(true);
        state.show_system(false);
        assert_eq!(state.keyed, None);
    }

    #[test]
    fn taking_controls_out_with_the_keyboard_goes_on_to_the_next() {
        let mut state = panel(&[0.5], None);
        state.set_editing(true);
        state.key(VK_TAB.0, false);
        assert_eq!(state.keyed, Some(Target::Remove(Kind::Wifi)));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Remove(Kind::Bluetooth)));
        // The last of them, then the one before it.
        state.keyed = Some(Target::Remove(Kind::System));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Remove(Kind::Battery)));
        // Put back, it goes on to what else can be; never to a badge, which would take it out.
        state.keyed = Some(Target::Add(Kind::Wifi));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Add(Kind::QuickSettings)));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Add(Kind::System)));
        state.key(VK_SPACE.0, false);
        assert_eq!(state.keyed, Some(Target::Done));
        assert_eq!(state.info.controls, Controls::of(&control_layout::ALL));
    }

    /// The panel in every state that changes where things go, by name.
    fn states() -> Vec<(&'static str, State)> {
        let song = NowPlaying {
            title: "Song".into(),
            artist: "Band".into(),
            app: String::new(),
            playing: true,
            art: None,
        };
        let with = |levels: &[f32], change: fn(&mut State)| {
            let mut state = panel(levels, Some(song.clone()));
            state.outputs = outputs().outputs;
            change(&mut state);
            state.lay_out();
            state
        };
        let one = &[0.5][..];
        vec![
            ("plain", with(one, |_| ())),
            ("four displays", with(&[0.1, 0.2, 0.3, 0.4], |_| ())),
            (
                "little there is",
                with(&[], |s| {
                    (s.power, s.info.language, s.now, s.volume) = (None, None, None, None);
                    s.radios = Some(Radios::default());
                }),
            ),
            (
                "twelve outputs",
                with(one, |s| {
                    s.outputs = many_outputs();
                    (s.outputs_open, s.refused) = (true, true);
                }),
            ),
            ("sharing", with(one, |s| s.sharing_open = true)),
            ("system", with(one, |s| s.system_open = true)),
            (
                "editing every control",
                with(one, |s| {
                    s.info.controls = Controls::of(&control_layout::ALL);
                    s.editing = true;
                }),
            ),
            (
                "editing one control",
                with(one, |s| {
                    s.info.controls = Controls::parse("sound");
                    s.editing = true;
                }),
            ),
            (
                "editing none",
                with(one, |s| {
                    s.info.controls = Controls::parse("");
                    s.editing = true;
                }),
            ),
        ]
    }

    fn many_outputs() -> Vec<Output> {
        let long = "Speakers (Realtek(R) High Definition Audio with Dolby Atmos)";
        (0..12)
            .map(|i| {
                let name = match i {
                    0 => long.to_owned(),
                    _ => format!("USB Audio Device {i}"),
                };
                Output::example(&name, sound::Kind::Speakers, Some(false), i == 0)
            })
            .collect()
    }

    /// Screens by their scale and their height in pixels: 1366 × 768, 1280 × 800 and 1920 × 1080.
    const SCREENS: [(f32, i32); 4] = [(1.0, 768), (1.25, 800), (1.5, 1080), (2.0, 1080)];

    /// Lays the panel out as on a screen `tall` pixels high at `scale`; returns where that
    /// screen starts and ends.
    fn on_screen(state: &mut State, (scale, tall): (f32, i32)) -> (i32, i32) {
        let bottom = crate::shell::screen_at(state.anchor).monitor.bottom;
        state.full_scale = scale;
        state.anchor.y = bottom - tall + (28.0 * scale).round() as i32;
        state.lay_out();
        (bottom - tall, bottom)
    }

    #[test]
    fn everything_stays_on_a_short_screen_and_answers_where_it_is_drawn() {
        for screen in SCREENS {
            for (name, mut state) in states() {
                let (_, bottom) = on_screen(&mut state, screen);
                let what = format!("{name} on {screen:?}");
                let m = state.px(MARGIN).round() as i32;
                assert!(state.position.y + m >= state.anchor.y, "{what}");
                assert!(state.position.y + state.size.1 - m <= bottom, "{what}");
                let stops = state.stops();
                for &target in &stops {
                    let area = state.area(target).unwrap();
                    assert!(
                        state.on_panel(area.left, area.top)
                            && state.on_panel(area.right - 1, area.bottom - 1),
                        "{target:?}, {what}"
                    );
                    let (x, y) = middle(&state, target);
                    assert_eq!(state.target_at(x, y), Some(target), "{what}");
                }
                // The keyboard comes past all of them, and each has its ring.
                for &target in &stops {
                    state.key(VK_TAB.0, false);
                    assert_eq!(state.keyed, Some(target), "{what}");
                    assert!(state.marks.iter().any(|m| m.target == Some(target)));
                }
                state.key(VK_TAB.0, false);
                assert_eq!(state.keyed, stops.first().copied(), "{what}");
            }
        }
    }

    #[test]
    fn a_computer_without_bluetooth_shows_none() {
        let mut state = panel(&[0.5], None);
        // Not read yet: it's taken to be there.
        state.radios = None;
        state.lay_out();
        assert!(state.area(Target::BluetoothRow).is_some());
        state.radios = Some(Radios::default());
        state.lay_out();
        assert!(state.area(Target::BluetoothRow).is_none());
        // Its connection shows without a Wi-Fi radio.
        assert!(state.area(Target::WifiRow).is_some());
        state.set_editing(true);
        state.info.controls.remove(Kind::Bluetooth);
        state.lay_out();
        assert!(state.area(Target::Add(Kind::Bluetooth)).is_none());
    }

    #[test]
    fn quick_settings_joins_the_other_buttons() {
        let mut state = panel(&[0.5], None);
        state.click(Target::Edit);
        state.click(Target::Add(Kind::QuickSettings));
        state.click(Target::Done);
        let groups: Vec<Group> = state.groups().iter().map(|(group, _)| *group).collect();
        assert_eq!(groups.iter().filter(|&&g| g == Group::Buttons).count(), 1);
        assert_eq!(groups.last(), Some(&Group::Facts));
    }

    /// How far two colours stand apart, as WCAG has it (1 to 21).
    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let light = |colour: [f32; 3]| {
            let [r, g, b] = colour.map(|c| match c <= 0.04045 {
                true => c / 12.92,
                false => ((c + 0.055) / 1.055).powf(2.4),
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn words_read_on_the_sheet_and_on_its_cards() {
        use crate::theme;
        let over = |under: [f32; 3], colour: Color, share: f32| {
            let a = colour.alpha() * share;
            let own = [colour.red(), colour.green(), colour.blue()];
            [0, 1, 2].map(|i| own[i] * a + under[i] * (1.0 - a))
        };
        for dark in [false, true] {
            theme::in_look(dark, || {
                let tint = crate::glass::PANEL.tint;
                // Without glass, and with it over something black or white.
                // Its own colour goes by how bright that is.
                let glass = |light: f32| {
                    let own = theme::pick(tint.0, tint.1);
                    let [r, g, b, a] = crate::glass::enough(own, dark, (light, light));
                    over([light; 3], Color::from_rgba8(r, g, b, a), 1.0)
                };
                let all = (0..=20).map(|i| glass(i as f32 / 20.0));
                for sheet in all.chain([over([0.0; 3], theme::sheet(), 1.0)]) {
                    let card = over(sheet, theme::group(), 1.0);
                    let lit = over(card, theme::hover(), 1.0);
                    let pressed = over(card, theme::pressed(), 1.0);
                    for (on, name) in [(sheet, "sheet"), (card, "card"), (lit, "lit")] {
                        let main = contrast(over(on, theme::ink(255), 1.0), on);
                        let faint = contrast(over(on, theme::ink(255), theme::faint()), on);
                        println!("dark {dark} {sheet:?} {name}: {main:.1} {faint:.1}");
                        assert!(main >= 4.5 && faint >= 4.5, "{name}, dark {dark}: {faint}");
                    }
                    let main = contrast(over(pressed, theme::ink(255), 1.0), pressed);
                    assert!(main >= 4.5, "pressed, dark {dark}: {main}");
                }
            });
        }
    }

    #[test]
    fn an_order_from_before_the_groups_is_shown_by_them_and_not_saved() {
        let before = "wifi, now_playing, bluetooth, nearby_sharing, task_view, screen_mirroring, \
                      dark_mode, screenshot, do_not_disturb, display, sound";
        let mut state = panel(&[0.5], None);
        state.info.controls = control_layout::grouped(Controls::parse(before));
        assert_eq!(state.groups()[0].0, Group::Links);
        assert_eq!(state.groups()[0].1.len(), 4);
    }

    #[test]
    fn quick_settings_takes_the_screenshot_buttons_place() {
        let mut state = panel(&[], None);
        let screenshot = state.area(Target::Screenshot).unwrap();
        assert!(state.area(Target::QuickSettings).is_none());
        state
            .info
            .controls
            .replace(Kind::Screenshot, Kind::QuickSettings);
        state.lay_out();
        assert_eq!(state.area(Target::QuickSettings), Some(screenshot));
        assert!(state.area(Target::Screenshot).is_none());
    }

    fn middle(state: &State, target: Target) -> (i32, i32) {
        let (x, y) = centre(&state.area(target).unwrap());
        (x as i32, y as i32)
    }

    #[test]
    fn editing_removes_and_adds_controls() {
        let mut state = panel(&[0.5], None);
        assert!(state.area(Target::Done).is_none());
        let (x, y) = middle(&state, Target::Edit);
        assert_eq!(state.target_at(x, y), Some(Target::Edit));
        state.click(Target::Edit);
        // The controls don't answer while editing; their badges do.
        let (x, y) = middle(&state, Target::TaskView);
        assert_eq!(state.target_at(x, y), None);
        assert_eq!(state.control_at(x, y), Some(Kind::TaskView));
        assert!(state.area(Target::Add(Kind::QuickSettings)).is_some());
        assert!(state.area(Target::Add(Kind::Music)).is_none());
        let (x, y) = middle(&state, Target::Remove(Kind::Music));
        assert_eq!(state.target_at(x, y), Some(Target::Remove(Kind::Music)));
        state.click(Target::Remove(Kind::Music));
        assert!(state.placed.iter().all(|p| p.0 != Kind::Music));
        assert!(state.area(Target::Add(Kind::Music)).is_some());
        state.click(Target::Add(Kind::Music));
        assert!(state.placed.iter().any(|p| p.0 == Kind::Music));
        state.click(Target::Reset);
        assert_eq!(state.info.controls, default_controls());
        state.click(Target::Done);
        assert!(state.area(Target::Done).is_none() && state.area(Target::Edit).is_some());
    }

    #[test]
    fn a_radio_switch_clicked_before_the_radios_are_read_does_nothing() {
        let mut state = panel(&[0.5], None);
        state.radios = None;
        for target in [Target::WifiSwitch, Target::BluetoothSwitch] {
            state.click(target);
            assert!(!state.done && state.after.is_none(), "{target:?}");
            assert!(state.radios.is_none());
        }
        // Read, with no Wi-Fi radio on the computer: the switch takes to its settings.
        state.radios = Some(Radios {
            wifi: None,
            bluetooth: Some(true),
        });
        state.click(Target::WifiSwitch);
        // The words themselves: equal ones aren't always kept in one place.
        let Some(After::Open(page)) = state.after else {
            panic!("{:?}", state.after);
        };
        assert_eq!(unsafe { page.to_string() }.unwrap(), "ms-settings:network");
    }

    #[test]
    fn the_bluetooth_row_leaves_the_panel_for_its_menu() {
        let mut state = panel(&[0.5], None);
        state.click(Target::BluetoothRow);
        assert!(state.done && state.after == Some(After::BluetoothMenu));
    }

    #[test]
    fn nearby_sharing_opens_its_choices_and_goes_back() {
        let mut state = panel(&[0.5], None);
        let bare = state.size;
        state.click(Target::NearbySharing);
        assert!(state.area(Target::WifiRow).is_none());
        assert!(state.area(Target::Volume).is_none() && state.placed.is_empty());
        assert_eq!(state.cards.len(), 2);
        for who in 0..3 {
            let (x, y) = middle(&state, Target::Share(who));
            assert_eq!(state.target_at(x, y), Some(Target::Share(who)));
        }
        assert!(state.area(Target::SharingSettings).is_some());
        assert_eq!(state.size.0, bare.0);
        state.click(Target::Back);
        assert!(state.area(Target::WifiRow).is_some());
        assert_eq!(state.size, bare);
    }

    #[test]
    fn what_the_computer_lacks_is_neither_shown_nor_offered() {
        let mut state = panel(&[0.5], None);
        let at = |state: &State, target| state.area(target).unwrap();
        state.power = Some(power(50, false, None, None));
        state.lay_out();
        let (battery, system) = (at(&state, Target::Battery), at(&state, Target::System));
        assert!(battery.right < system.left && battery.top == system.top);
        assert!(at(&state, Target::Edit).bottom < battery.top);
        // No battery and one keyboard: neither shows, nor is offered for adding.
        (state.power, state.info.language) = (None, None);
        state.lay_out();
        assert!(state.area(Target::Battery).is_none() && state.area(Target::Language).is_none());
        // The computer's figures stay at the right end.
        assert_eq!(at(&state, Target::System).left, system.left);
        // What's left moves up: Edit is the seventh button, under the third.
        assert_eq!(
            at(&state, Target::Edit).left,
            at(&state, Target::DarkMode).left
        );
        state.click(Target::Edit);
        assert!(state.area(Target::Remove(Kind::Search)).is_some());
        for kind in [Kind::Battery, Kind::Language] {
            assert!(state.area(Target::Remove(kind)).is_none());
            state.info.controls.remove(kind);
            state.lay_out();
            assert!(state.area(Target::Add(kind)).is_none());
        }
    }

    #[test]
    fn the_new_buttons_are_removed_added_and_moved_like_the_rest() {
        let mut state = panel(&[0.5], None);
        state.click(Target::Edit);
        for kind in [Kind::Battery, Kind::Search, Kind::Language, Kind::Sound] {
            state.click(Target::Remove(kind));
            assert!(state.placed.iter().all(|&(shown, _)| shown != kind));
            state.click(Target::Add(kind));
            // Back where it was.
            assert_eq!(state.info.controls, default_controls(), "{kind:?}");
            assert!(state.placed.iter().any(|&(shown, _)| shown == kind));
        }
        let (from, to) = (
            middle(&state, Target::Search),
            middle(&state, Target::DarkMode),
        );
        state.start_moving(from.0, from.1);
        assert_eq!(state.moving, Some(Kind::Search));
        state.move_over(to.0, to.1);
        assert_eq!(middle(&state, Target::Search), to);
    }

    #[test]
    fn spotlight_and_the_input_menu_open_once_the_panel_is_away() {
        for (target, after) in [
            (Target::Search, After::Search),
            (Target::Language, After::Language),
        ] {
            let mut state = panel(&[0.5], None);
            state.click(target);
            assert!(state.done);
            assert_eq!(state.after, Some(after));
        }
    }

    #[test]
    fn the_speaker_the_output_and_the_volume_each_answer() {
        let mut state = panel(&[0.5], None);
        state.take_sounds(outputs());
        state.lay_out();
        for target in [Target::Mute, Target::Outputs, Target::Volume] {
            let (x, y) = middle(&state, target);
            assert_eq!(state.target_at(x, y), Some(target));
        }
        let [mute, volume, list] =
            [Target::Mute, Target::Volume, Target::Outputs].map(|t| state.area(t).unwrap());
        assert!(mute.right < list.left && list.bottom <= volume.top);
        assert_eq!(state.output_name(), "Speakers");
        // A long name leaves the figure at the end its room.
        state.outputs[0].name = "A very long name of a device that never ends".to_owned();
        state.lay_out();
        let list = state.area(Target::Outputs).unwrap();
        assert!(list.right <= volume.right - 38);
    }

    #[test]
    fn the_outputs_open_once_read_and_go_back() {
        let mut state = panel(&[0.5], None);
        let bare = state.size;
        // Read without the list having been asked for, as after a choice: it stays shut.
        state.take_sounds(outputs());
        assert!(!state.outputs_open);
        assert_eq!(state.volume.unwrap().level, 0.6);
        // Asked for, but Edit Controls was opened before they came.
        (state.outputs_asked, state.editing) = (true, true);
        state.take_sounds(outputs());
        assert!(!state.outputs_open && !state.outputs_asked);
        (state.outputs_asked, state.editing) = (true, false);
        state.take_sounds(outputs());
        state.lay_out();
        assert!(state.outputs_open && state.area(Target::Volume).is_none());
        for target in [
            Target::Output(0),
            Target::Output(2),
            Target::Headphones,
            Target::SoundSettings,
        ] {
            let (x, y) = middle(&state, target);
            assert_eq!(state.target_at(x, y), Some(target));
        }
        assert!(state.area(Target::Output(3)).is_none());
        // What isn't an output has a card of its own.
        let [last, other] = [Target::Output(2), Target::Headphones].map(|t| state.area(t).unwrap());
        assert_eq!((other.top - last.bottom) as f32, GAP);
        state.click(Target::Back);
        assert!(state.area(Target::Volume).is_some());
        assert_eq!(state.size, bare);
    }

    #[test]
    fn what_windows_knows_to_be_headphones_is_not_asked_about() {
        let mut state = panel(&[], None);
        state.outputs = outputs().outputs;
        (state.outputs[0].current, state.outputs[1].current) = (false, true);
        state.show_outputs(true);
        assert!(state.area(Target::Headphones).is_none());
        assert!(state.area(Target::SoundSettings).is_some());
    }

    #[test]
    fn the_list_goes_once_windows_has_switched_and_says_so_if_it_wouldnt() {
        let mut state = panel(&[], None);
        state.outputs = outputs().outputs;
        state.show_outputs(true);
        (state.switching, state.keyed) = (true, Some(Target::Output(1)));
        // The switch was refused: the list stays, with the tick where it was.
        state.take_sounds(Sounds {
            refused: true,
            ..outputs()
        });
        state.lay_out();
        assert!(state.outputs_open && state.refused && state.note.is_some());
        assert!(state.outputs[0].current && !state.done);
        // It worked: back to the controls, and to the button that listed them.
        state.switching = true;
        state.take_sounds(outputs());
        state.lay_out();
        assert!(!state.outputs_open && state.note.is_none());
        assert_eq!(state.keyed, Some(Target::Outputs));
        // The one in use already only goes back.
        state.show_outputs(true);
        state.click(Target::Output(0));
        assert!(!state.outputs_open && !state.switching);
    }

    #[test]
    fn the_battery_says_what_it_is_doing() {
        let says = |percent, charging, plugged_in, seconds| {
            power_state(&power(percent, charging, plugged_in, seconds)).unwrap()
        };
        assert_eq!(says(62, false, Some(false), Some(7500)), "2:05 left");
        assert_eq!(says(9, false, Some(false), Some(45 * 60)), "45 min left");
        assert_eq!(says(62, true, Some(true), Some(7500)), "Charging");
        assert_eq!(says(100, false, Some(true), None), "Charged");
        assert_eq!(says(80, false, Some(true), None), "Not Charging");
        let unknown = |plugged_in| power_state(&power(62, false, plugged_in, None));
        assert_eq!(unknown(Some(false)), None);
        // As the menu bar knows it, before the rest is read.
        assert_eq!(unknown(None), None);
    }

    #[test]
    fn a_dragged_control_takes_the_place_it_is_over() {
        let mut state = panel(&[], None);
        state.click(Target::Edit);
        let from = middle(&state, Target::DarkMode);
        let to = middle(&state, Target::TaskView);
        state.start_moving(from.0, from.1);
        assert_eq!(state.moving, Some(Kind::DarkMode));
        state.move_over(to.0, to.1);
        let at = |state: &State, kind| {
            let shown = state.info.controls.shown();
            shown.iter().position(|&k| k == kind).unwrap()
        };
        assert!(at(&state, Kind::DarkMode) < at(&state, Kind::TaskView));
        // Staying there doesn't swap them back.
        let settled = state.info.controls;
        state.move_over(to.0, to.1);
        state.move_over(to.0 + 1, to.1);
        assert_eq!(state.info.controls, settled);
        state.move_over(to.0, 10_000);
        assert_eq!(state.info.controls.shown().last(), Some(&Kind::DarkMode));
    }

    #[test]
    fn a_panel_too_tall_for_the_screen_is_drawn_smaller() {
        let mut state = panel(&[0.5], None);
        let bottom = crate::shell::screen_at(state.anchor).monitor.bottom;
        state.anchor.y = bottom - 380;
        state.click(Target::Edit);
        assert!(state.scale < 1.0);
        let done = state.area(Target::Done).unwrap();
        assert!(state.position.y + done.bottom <= bottom);
        // Room again, and it's its own size again.
        state.anchor.y = 28;
        state.lay_out();
        assert_eq!(state.scale, 1.0);
    }

    #[test]
    fn a_panel_with_every_control_removed_still_offers_them_back() {
        let mut state = panel(&[0.5], None);
        state.info.controls = Controls::parse("");
        state.lay_out();
        assert!(state.area(Target::Edit).is_some());
        state.click(Target::Edit);
        assert!(state.area(Target::Add(Kind::Sound)).is_some());
        assert!(state.area(Target::Done).is_some());
    }

    #[test]
    fn a_switch_is_found_before_its_row_and_sliders_run_end_to_end() {
        let state = panel(&[0.5], None);
        let switch = state.area(Target::WifiSwitch).unwrap();
        let (cx, cy) = centre(&switch);
        assert_eq!(
            state.target_at(cx as i32, cy as i32),
            Some(Target::WifiSwitch)
        );
        let row = state.area(Target::WifiRow).unwrap();
        assert_eq!(
            state.target_at(row.right - 5, cy as i32),
            Some(Target::WifiRow)
        );
        // Do Not Disturb's moon switches it; the rest of its button opens the settings.
        let moon = state.area(Target::FocusSwitch).unwrap();
        let (cx, cy) = centre(&moon);
        assert_eq!(
            state.target_at(cx as i32, cy as i32),
            Some(Target::FocusSwitch)
        );
        let row = state.area(Target::FocusRow).unwrap();
        assert_eq!(
            state.target_at(row.right - 5, cy as i32),
            Some(Target::FocusRow)
        );
        let slider = state.area(Target::Volume).unwrap();
        assert_eq!(
            state.slider_value(Target::Volume, slider.left - 50),
            Some(0.0)
        );
        assert_eq!(
            state.slider_value(Target::Volume, slider.right + 50),
            Some(1.0)
        );
    }

    /// The panel as the design shows it: the same names and figures.
    fn as_designed(scale: f32) -> State {
        let art = crate::reference::part("cc-light", (1178, 415, 54, 54));
        let song = NowPlaying {
            title: "Afterglow".into(),
            artist: "Pacific Avenue".into(),
            app: String::new(),
            playing: true,
            art: art.map(std::sync::Arc::new),
        };
        let mut state = panel(&[0.72], Some(song));
        state.radios = Some(Radios {
            wifi: Some(true),
            bluetooth: Some(true),
        });
        state.info.wifi_name = Some("Home".to_owned());
        state.info.language = Some("English".to_owned());
        state.focus = Some(FocusState::Off);
        state.power = Some(power(82, false, None, None));
        state.volume = Some(Volume {
            level: 0.42,
            muted: false,
        });
        state.usage = Some(Usage {
            cpu: 12,
            used: 54,
            total: 100,
            ..Default::default()
        });
        state.outputs = vec![
            Output::example("Headphones", sound::Kind::Headphones, None, true),
            Output::example("Speakers", sound::Kind::Speakers, None, false),
            Output::example("Studio Display", sound::Kind::Display, None, false),
        ];
        state.windows_dark = crate::theme::dark();
        state.full_scale = scale;
        // Under the bar of a screen as wide as the design's.
        state.anchor.y = -1000;
        state.lay_out();
        state
    }

    /// Draws the panel beside the design's, in both looks: as it opens, the outputs, and what
    /// the design doesn't show.
    #[test]
    #[ignore = "writes target/coast/control-*.png"]
    fn preview() {
        crate::glass::set_on(true);
        let show = |name: &str, reference: &str, state: &State| {
            let [left, top, width, height] = state.sheet_area();
            let bar = crate::glass::Bar {
                left,
                top,
                width,
                height,
                radius: state.px(crate::design::PANEL_RADIUS),
            };
            let at = (
                crate::reference::at(1600) - state.size.0
                    + (state.px(MARGIN - EDGE)).round() as i32,
                (state.px(28.0 + BELOW - MARGIN)).round() as i32,
            );
            let picture = state.render().unwrap();
            let sheets = [(bar, crate::glass::PANEL)];
            crate::reference::compare(name, reference, &picture, at, &sheets);
        };
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            show("control", "cc", &as_designed(crate::reference::scale()));
            let mut list = as_designed(crate::reference::scale());
            list.show_outputs(true);
            list.hovered = Some(Target::Output(1));
            show("control-outputs", "outputs", &list);
            list.refused = true;
            list.keyed = Some(Target::SoundSettings);
            list.lay_out();
            show("control-refused", "", &list);
            let mut editing = as_designed(crate::reference::scale());
            editing.set_editing(true);
            editing.click(Target::Remove(Kind::Mirroring));
            editing.click(Target::Remove(Kind::Nearby));
            show("control-editing", "", &editing);
            let mut idle = as_designed(crate::reference::scale());
            idle.now = None;
            idle.volume = idle.volume.map(|v| Volume { muted: true, ..v });
            idle.focus = Some(FocusState::On);
            idle.power = Some(power(18, false, Some(false), Some(7500)));
            idle.usage = idle.usage.map(|u| Usage { cpu: 4, ..u });
            idle.hovered = Some(Target::WifiRow);
            idle.keyed = Some(Target::Volume);
            idle.lay_out();
            show("control-idle", "", &idle);
            let mut system = as_designed(crate::reference::scale());
            system.show_system(true);
            show("control-system", "", &system);
        }
    }

    /// Draws the states the design doesn't show, without glass: beside the design's own at
    /// first, then on short screens, with long names, with little there, while editing, and
    /// with the keyboard on one thing after another.
    #[test]
    #[ignore = "writes target/coast/cc-*.png"]
    fn preview_states() {
        crate::glass::set_on(false);
        // As it hangs at the right end of such a screen, under the menu bar.
        let hung = |state: &mut State, screen: (f32, i32)| {
            let (top, _) = on_screen(state, screen);
            let bar = 28.0 * screen.0;
            let mut shot = Pixmap::new((392.0 * screen.0) as u32, screen.1 as u32).unwrap();
            shot.fill(Color::from_rgba8(96, 132, 160, 255));
            let wide = shot.width() as f32;
            fill_rounded(&mut shot, 0.0, 0.0, wide, bar, 0.0, crate::theme::sheet());
            let past = state.px(MARGIN).round() - state.px(EDGE).round();
            let at = (
                wide - state.size.0 as f32 + past,
                (state.position.y - top) as f32,
            );
            blit(&mut shot, &state.render().unwrap(), at.0, at.1, 1.0);
            shot
        };
        // Only the panel, on a screen high enough.
        let alone = |state: &mut State| {
            on_screen(state, (1.25, 2400));
            let picture = state.render().unwrap();
            let mut shot = Pixmap::new(picture.width(), picture.height()).unwrap();
            shot.fill(Color::from_rgba8(96, 132, 160, 255));
            blit(&mut shot, &picture, 0.0, 0.0, 1.0);
            shot
        };
        let long = |state: &mut State| {
            state.outputs = many_outputs();
            state.outputs.truncate(3);
            state.info.wifi_name = Some("The Quick Brown Fox Jumps Over 5G".to_owned());
            state.info.language = Some("Norwegian Bokmål".to_owned());
            state.power = Some(power(100, false, Some(true), None));
            state.usage = state.usage.map(|u| Usage {
                cpu: 100,
                used: 100,
                ..u
            });
            if let Some(now) = &mut state.now {
                now.title = "The Unabridged History of Everything That Happened, Part Two".into();
                now.artist = "An Orchestra With a Name That Goes On and On, Live in Oslo".into();
            }
        };
        for dark in [false, true] {
            crate::theme::set_dark(dark);
            let new = || as_designed(1.25);

            let mut state = as_designed(crate::reference::scale());
            state.lay_out();
            let at = (
                crate::reference::at(1600) - state.size.0
                    + (state.px(MARGIN - EDGE)).round() as i32,
                (state.px(28.0 + BELOW - MARGIN)).round() as i32,
            );
            let picture = state.render().unwrap();
            crate::reference::compare("cc-solid", "cc-solid", &picture, at, &[]);

            for screen in SCREENS {
                let mut all = new();
                all.info.controls = Controls::of(&control_layout::ALL);
                all.set_editing(true);
                let mut list = new();
                list.outputs = many_outputs();
                list.show_outputs(true);
                let mut system = new();
                system.show_system(true);
                let shots =
                    [&mut new(), &mut all, &mut list, &mut system].map(|state| hung(state, screen));
                let name = format!("cc-short-{}-{}", screen.1, (screen.0 * 100.0) as i32);
                save_sheet(&name, &shots, 4);
            }

            let mut plain = new();
            long(&mut plain);
            let mut list = new();
            long(&mut list);
            list.show_outputs(true);
            (list.refused, list.keyed) = (true, Some(Target::Output(0)));
            let mut editing = new();
            long(&mut editing);
            editing.info.controls = Controls::of(&control_layout::ALL);
            editing.set_editing(true);
            let shots = [&mut plain, &mut list, &mut editing].map(alone);
            save_sheet("cc-long", &shots, 3);

            let mut bare = new();
            (bare.power, bare.now, bare.info.language) = (None, None, None);
            (bare.displays, bare.usage) = (Vec::new(), None);
            bare.radios = Some(Radios::default());
            bare.info.network = Network::Offline;
            let mut many = new();
            many.displays = panel(&[0.0, 0.35, 0.8, 1.0], None).displays;
            many.volume = None;
            many.info.network = Network::Wired;
            many.radios = Some(Radios {
                wifi: None,
                bluetooth: Some(false),
            });
            let mut added = new();
            added.info.controls = Controls::of(&control_layout::ALL);
            save_sheet(
                "cc-lacks",
                &[&mut bare, &mut many, &mut added].map(alone),
                3,
            );

            let mut one = new();
            one.info.controls = Controls::parse("sound");
            let mut one_editing = new();
            one_editing.info.controls = Controls::parse("sound");
            one_editing.set_editing(true);
            let mut none = new();
            none.info.controls = Controls::parse("");
            none.set_editing(true);
            save_sheet(
                "cc-few",
                &[&mut one, &mut one_editing, &mut none].map(alone),
                3,
            );

            let keyed = |state: &mut State, target| {
                state.keyed = Some(target);
                alone(state)
            };
            let mut shots: Vec<Pixmap> = [
                Target::WifiSwitch,
                Target::FocusRow,
                Target::Mute,
                Target::Outputs,
                Target::PlayPause,
                Target::Edit,
                Target::Battery,
                Target::System,
            ]
            .map(|target| keyed(&mut new(), target))
            .into();
            for target in [
                Target::Remove(Kind::Focus),
                Target::Remove(Kind::Search),
                Target::Add(Kind::QuickSettings),
                Target::Done,
            ] {
                let mut state = new();
                state.set_editing(true);
                shots.push(keyed(&mut state, target));
            }
            for target in [
                Target::Back,
                Target::Output(0),
                Target::Output(1),
                Target::SoundSettings,
            ] {
                let mut state = new();
                state.show_outputs(true);
                shots.push(keyed(&mut state, target));
            }
            save_sheet("cc-keys", &shots, 4);
        }
    }

    /// Reads this computer's radios and brightness, to see what the panel would find.
    #[test]
    #[ignore = "reads this PC's hardware"]
    fn read_this_pc() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        println!("radios: {:?}", radios());
        println!("displays: {:?}", displays());
    }

    fn screen(left: i32, top: i32) -> RECT {
        RECT {
            left,
            top,
            right: left + 1920,
            bottom: top + 1080,
        }
    }

    #[test]
    fn displays_are_named_for_where_they_sit() {
        assert_eq!(display_names(&[(screen(0, 0), true)]), ["Display"]);
        assert_eq!(
            display_names(&[(screen(0, 0), true), (screen(-1920, 0), false)]),
            ["Main Display", "Left Display"]
        );
        assert_eq!(
            display_names(&[
                (screen(0, 0), true),
                (screen(1920, 0), false),
                (screen(3840, 0), false),
                (screen(0, -1080), false),
            ]),
            [
                "Main Display",
                "Right Display 1",
                "Right Display 2",
                "Upper Display"
            ]
        );
    }
}
