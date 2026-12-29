//! The whole menu bar at once: filled as main.rs fills it, painted off screen in states it's
//! really in, on screens of many sizes, and checked for what no part of it can see alone. Each
//! bar is painted once (`BARS`); the tests only read what came of it.
//!
//! "Drawn" here means that the bar has a place for it that takes clicks, found through
//! `MenuBar::hit`. That what's painted stays within its place is `menubar.rs`'s own to test.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use tiny_skia::{Color, Pixmap};
use windows::Win32::Foundation::{HWND, RECT};

use crate::bar_order::{self, BarOrder};
use crate::devices::Kind as Device;
use crate::island::notice::tests::volume as volume_notice;
use crate::island::{Island, Place};
use crate::media::NowPlaying;
use crate::menubar::{ClockFormat, ExtraLook, Item, MenuBar, MenuBars, Parts, clock_text};
use crate::privacy::InUse;
use crate::settings::{Extra, Feature, Settings, Shown};
use crate::stats::Usage;
use crate::status::{Battery, Network, Status, Volume};

// ---------------------------------------------------------------------------------------------
// What this takes for granted about the rest of Macbar. When that changes, change it here.
// ---------------------------------------------------------------------------------------------

/// Windows' own icons as `tray.rs` keys them: the program, then the id Windows gives the icon.
/// The first two are in SndVolSSO.dll, the third in bthprops.cpl, the last in stobject.dll.
const WINDOWS_SPEAKER: &str = "tray:explorer.exe:7820AE73-23E3-4229-82C1-E41CB67D5B9C";
const WINDOWS_MICROPHONE: &str = "tray:explorer.exe:7820AE82-23E3-4229-82C1-E41CB67D5B9C";
const WINDOWS_BLUETOOTH: &str = "tray:explorer.exe:6DA68F06-00F1-4E6E-8158-7F1FFD4F9DB9";
const WINDOWS_BATTERY: &str = "tray:explorer.exe:7820AE75-23E3-4229-82C1-E41CB67D5B9C";

/// Each thing that has more than one way into the bar, with the keys it can be drawn by.
const THINGS: [(&str, &[&str]); 6] = [
    ("sound", &["sound", WINDOWS_SPEAKER]),
    ("Bluetooth", &["menu_bar_bluetooth", WINDOWS_BLUETOOTH]),
    ("the microphone", &["microphone", WINDOWS_MICROPHONE]),
    ("the battery", &["battery", WINDOWS_BATTERY]),
    ("what's playing", &["now_playing", "island:now_playing"]),
    ("the timer", &["menu_bar_timer", "island:timer"]),
];

/// The icons the bar is given out of `sent`, all that Windows and the apps have, as
/// `refresh_tray` in main.rs gives them: all but Windows' own that Macbar doubles.
fn icons_given(mut sent: Vec<String>, state: &State) -> Vec<String> {
    let dot = !state.privacy.microphone.is_empty();
    let doubles = crate::tray::doubles(&state.settings, dot);
    let doubles = doubles
        .iter()
        .map(|guid| format!("tray:explorer.exe:{guid:?}"));
    let doubles = doubles.collect::<BTreeSet<_>>();
    sent.retain(|key| !doubles.contains(key));
    sent
}

/// Whether the right-click list has a check mark by the app's icon `key`, as
/// `choose_bar_items` in main.rs puts them.
fn list_checks(_settings: &Settings, bars: &MenuBars, key: &str) -> bool {
    bars.stays(key)
}

/// Whether the icon `key` goes behind the arrow, by the settings and what was chosen.
fn tucked(_settings: &Settings, bars: &MenuBars, key: &str) -> bool {
    !bars.stays(key)
}

/// Unchecks the app's icon `key` in the right-click list, without keeping that in the file.
fn uncheck(order: &mut BarOrder, key: &str) {
    bar_order::choose(&mut order.chosen, key, false, false);
}

/// A click on the arrow, as `menubar_click` in main.rs has it.
fn click_arrow(bars: &mut MenuBars) {
    bars.toggle_tray();
}

/// The parts of the bar the settings ask for, as `apply_settings` in main.rs has them.
fn parts(s: &Settings) -> Parts {
    Parts {
        status: s.has(Feature::MenuBarStatus),
        volume: s.has(Feature::MenuBarVolume),
        network: s.has(Feature::MenuBarNetwork),
        battery: s.has(Feature::MenuBarBattery),
        battery_percent: s.has(Feature::MenuBarBatteryPercent),
        wifi: s.has(Feature::WifiMenu),
        tray: s.has(Feature::MenuBarTray),
        tray_arrow: s.has(Feature::MenuBarTrayArrow),
        date: s.has(Feature::MenuBarDate),
        clock: ClockFormat {
            weekday: s.has(Feature::ClockWeekday),
            seconds: s.has(Feature::ClockSeconds),
            hour24: s.has(Feature::Clock24Hour),
        },
        now_playing: s.has(Feature::NowPlaying),
        visualizer: s.has(Feature::MusicVisualizer),
        stats: s.has(Feature::MenuBarStats),
        control_center: s.has(Feature::ControlCenter),
        spotlight: s.has(Feature::MenuBarSpotlight),
        language: s.has(Feature::MenuBarLanguage),
        background: s.has(Feature::MenuBarBackground),
    }
}

/// What the bar's extra items show, as `show_extras` in main.rs puts them.
fn extras(state: &State) -> Vec<ExtraLook> {
    let look = |extra: Extra| {
        let (active, on, text) = match extra {
            Extra::Bluetooth => (state.bluetooth?, state.bluetooth?, None),
            Extra::Display | Extra::Mirroring => (false, true, None),
            Extra::Focus => (state.focus, state.focus, None),
            Extra::Timer => (state.timer.is_some(), true, state.timer.map(str::to_owned)),
        };
        let shows = state.settings.extras[extra as usize].shows(active);
        (shows || extra == Extra::Timer && active).then_some(ExtraLook { extra, on, text })
    };
    [
        Extra::Bluetooth,
        Extra::Display,
        Extra::Mirroring,
        Extra::Focus,
        Extra::Timer,
    ]
    .into_iter()
    .filter_map(look)
    .collect()
}

/// Has the island show the song and the timer where the bar has room for it, as `island_sync`
/// in main.rs does. An app that waits for the user is left out: that's meant to cover items.
fn sync_island(bar: &mut MenuBar, island: &mut Island, state: &State) -> Vec<String> {
    let on = state.settings.has(Feature::DynamicIsland) && state.settings.has(Feature::ShowMenuBar);
    island.set_on(on);
    let timer = (state.timer.filter(|_| on)).map(|left| (left.to_owned(), false));
    let (mut playing, timing) = (island.has_song(), timer.is_some());
    let place = |bar: &MenuBar, playing| Place {
        monitor: bar.monitor(),
        room: bar.showing().then(|| bar.middle_room(playing, timing)),
    };
    let mut at = place(bar, playing);
    if let Some((left, _)) = timer.as_ref().filter(|_| playing)
        && !island.takes_both(left, &at)
    {
        playing = false;
        at = place(bar, playing);
    }
    if state.notice {
        island.show_notice(volume_notice(40));
    }
    island.tell(None, timer, playing, at);
    bar.set_island(playing, timing, island.span());
    let shown = [
        (playing, "island:now_playing"),
        (timing, "island:timer"),
        (state.notice && on, "island:notice"),
    ];
    let shown = shown
        .iter()
        .filter(|(on, _)| *on && island.span().is_some());
    shown.map(|(_, key)| (*key).to_owned()).collect()
}

/// Everything the bar can draw, with `icons` apps' icons. One that's new in `Item` goes here
/// too, which `keys_of` reminds of.
fn every_item(icons: usize) -> Vec<Item> {
    let mut items = vec![
        Item::System,
        Item::App,
        Item::Battery,
        Item::Wifi,
        Item::Network,
        Item::Sound,
        Item::TrayArrow,
        Item::Clock,
        Item::NowPlaying,
        Item::Privacy,
        Item::ControlCenter,
        Item::Stats,
        Item::Spotlight,
        Item::Language,
    ];
    items.extend(Device::ALL.map(Item::Charge));
    items.extend(Extra::ALL.map(Item::Extra));
    items.extend((0..icons).map(Item::Tray));
    items
}

/// The keys of what `item` shows, as in the user's order where it's in that.
fn keys_of(item: Item, icons: &[String], privacy: &InUse) -> Vec<String> {
    let key = match item {
        Item::System => "system",
        Item::App => "app",
        Item::Battery => "battery",
        Item::Wifi => "wifi",
        Item::Network => "network",
        Item::Sound => "sound",
        Item::TrayArrow => bar_order::TRAY_ARROW,
        Item::Clock => "clock",
        Item::NowPlaying => "now_playing",
        Item::ControlCenter => "control_center",
        Item::Stats => "stats",
        Item::Spotlight => "spotlight",
        Item::Language => "language",
        Item::Extra(extra) => extra.key(),
        Item::Charge(kind) => return vec![format!("{}:{kind:?}", bar_order::CHARGES)],
        Item::Tray(index) => return vec![icons[index].clone()],
        // One item for the two dots.
        Item::Privacy => {
            let dots = [
                (&privacy.microphone, "microphone"),
                (&privacy.camera, "camera"),
            ];
            let on = dots.iter().filter(|(apps, _)| !apps.is_empty());
            return on.map(|(_, key)| (*key).to_owned()).collect();
        }
    };
    vec![key.to_owned()]
}

/// What a row of the right-click list (`BAR_ITEMS` in main.rs) stands for.
struct Row {
    /// The keys it's drawn by, any of them. None for one with no item of its own.
    keys: &'static [&'static str],
    /// There's something for it to show in this state.
    has_something: bool,
    /// It's left out where the bar is too full.
    gives_way: bool,
}

fn row(feature: Feature, state: &State) -> Row {
    let (keys, has_something): (&[&str], bool) = match feature {
        Feature::NowPlaying => (
            &["now_playing", "island:now_playing"],
            state.playing.is_some(),
        ),
        Feature::MenuBarStats => (&["stats"], true),
        Feature::MenuBarLanguage => (&["language"], true),
        Feature::MenuBarDeviceBattery => (&["charges"], !state.charges.is_empty()),
        Feature::MenuBarBattery => (&["battery"], state.status.battery.is_some()),
        Feature::MenuBarNetwork => (&["wifi", "network"], true),
        Feature::MenuBarVolume => (&["sound"], state.status.volume.is_some()),
        Feature::MenuBarSpotlight => (&["spotlight"], true),
        Feature::ControlCenter => (&["control_center"], true),
        // The island has nothing to show without a song or a timer, nor room at times, and
        // the date is a part of the clock.
        Feature::DynamicIsland => (&["island:now_playing", "island:timer"], false),
        Feature::MenuBarDate => (&[], false),
        other => panic!("{other:?} is new in the right-click list: say here what it draws"),
    };
    Row {
        keys,
        has_something,
        gives_way: matches!(feature, Feature::NowPlaying | Feature::MenuBarStats),
    }
}

/// What must be found in the bar or in Control Center: its name, its switch for the bar, and
/// its key among the controls. A key Control Center doesn't know counts as not there.
const HAS_A_PLACE: [(&str, Feature, &str); 4] = [
    ("Sound", Feature::MenuBarVolume, "sound"),
    ("Search", Feature::MenuBarSpotlight, "search"),
    ("Keyboard Language", Feature::MenuBarLanguage, "language"),
    ("Battery", Feature::MenuBarBattery, "battery"),
];

/// What a settings file from before anything moved to Control Center says of these. Left as
/// it is for good: this is what's on the disks of those who have Macbar.
const FILE_FROM_BEFORE: &str = "menu_bar_status = 1\n\
    menu_bar_volume = 1\n\
    menu_bar_battery = 1\n\
    menu_bar_language = 1\n\
    menu_bar_control_center = 1\n\
    menu_bar_spotlight = 1\n\
    control_center = wifi, now_playing, bluetooth, nearby_sharing, task_view, \
    screen_mirroring, dark_mode, screenshot, do_not_disturb, display, sound\n";

/// The room at the bar's ends and around each app's icon, and the most that something which
/// gives way takes, in points. `EDGE`, the icon and the spacing are menubar.rs's.
const EDGE: f32 = 8.0;
const SPACING: f32 = 16.0;
const ICON_ROOM: f32 = 32.0;
const WIDEST: f32 = 360.0;

// ---------------------------------------------------------------------------------------------
// The states, and the screens they're painted on.
// ---------------------------------------------------------------------------------------------

/// What there is to show, and how it's set to.
#[derive(Clone)]
struct State {
    name: &'static str,
    settings: Settings,
    app: &'static str,
    status: Status,
    /// Something plays, or is paused.
    playing: Option<bool>,
    /// The time left on a running timer.
    timer: Option<&'static str>,
    /// A volume key was just pressed.
    notice: bool,
    /// Bluetooth is on or off; None without it.
    bluetooth: Option<bool>,
    focus: bool,
    charges: Vec<(Device, u8)>,
    privacy: InUse,
    /// Windows' own icons, which come before the apps'.
    windows: Vec<&'static str>,
    /// The apps whose icons were unchecked in the right-click list, by their place in `APPS`.
    unchecked: Vec<usize>,
    /// The order the user dragged the items into, right to left.
    order: Vec<&'static str>,
    /// The arrow was clicked.
    open: bool,
    /// Keys that have to be drawn where there's room for all, with every app's icon there, or
    /// the state isn't what it says.
    shows: Vec<&'static str>,
}

/// Apps with an icon each, by its key.
const APPS: [&str; 15] = [
    "tray:onedrive.exe:501",
    "tray:claude.exe:3",
    "tray:slack.exe:1",
    "tray:discord.exe:1",
    "tray:steam.exe:101",
    "tray:dropbox.exe:4097",
    "tray:nvidia app.exe:1",
    "tray:docker desktop.exe:1",
    "tray:teams.exe:7",
    "tray:zoom.exe:1024",
    "tray:logioptionsplus_agent.exe:1",
    "tray:1password.exe:2",
    "tray:powertoys.exe:1",
    "tray:everything.exe:1",
    "tray:spotify.exe:1",
];

/// A laptop with Macbar as it's installed.
fn laptop(name: &'static str) -> State {
    State {
        name,
        settings: Settings::default(),
        app: "Chrome",
        status: Status {
            network: Network::WiFi(80),
            wifi: Some(Some(80)),
            wired: false,
            volume: Some(Volume {
                level: 0.4,
                muted: false,
            }),
            headphones: false,
            battery: Some(Battery {
                percent: 64,
                charging: false,
            }),
        },
        playing: None,
        timer: None,
        notice: false,
        bluetooth: Some(true),
        focus: false,
        charges: Vec::new(),
        privacy: InUse::default(),
        windows: vec![WINDOWS_SPEAKER],
        unchecked: Vec::new(),
        order: Vec::new(),
        open: false,
        shows: vec!["clock", "wifi", "battery", "control_center"],
    }
}

/// `settings` with `features` on or off.
fn set(settings: &mut Settings, features: &[Feature], on: bool) {
    for &feature in features {
        settings.features.set(feature, on);
    }
}

/// Every item of the bar's own that has a switch.
const OWN_ITEMS: [Feature; 11] = [
    Feature::NowPlaying,
    Feature::MenuBarStats,
    Feature::MenuBarLanguage,
    Feature::MenuBarDeviceBattery,
    Feature::MenuBarBattery,
    Feature::MenuBarNetwork,
    Feature::MenuBarVolume,
    Feature::MenuBarSpotlight,
    Feature::ControlCenter,
    Feature::MenuBarDate,
    Feature::DynamicIsland,
];

fn states() -> Vec<State> {
    let mut states = vec![laptop("as installed")];
    let mut add = |name, change: &dyn Fn(&mut State)| {
        let mut state = laptop(name);
        change(&mut state);
        states.push(state);
    };
    add("an app with a long name", &|s| {
        s.app = "Microsoft Visual Studio 2026 Preview";
    });
    add("none of Windows' own icons", &|s| {
        s.windows = Vec::new();
    });
    add("music on the island", &|s| {
        s.playing = Some(true);
        s.shows = vec!["island:now_playing"];
    });
    add("music and a timer", &|s| {
        (s.playing, s.timer) = (Some(true), Some("12:34"));
        s.shows = vec!["island:now_playing", "island:timer"];
    });
    add("music and a timer without the island", &|s| {
        (s.playing, s.timer) = (Some(true), Some("1:02:03"));
        set(&mut s.settings, &[Feature::DynamicIsland], false);
        s.shows = vec!["now_playing", "menu_bar_timer"];
    });
    add("the volume in the island", &|s| {
        s.notice = true;
        s.shows = vec!["island:notice", "clock"];
    });
    add("the volume over music and a timer", &|s| {
        (s.playing, s.timer, s.notice) = (Some(true), Some("12:34"), true);
        s.shows = vec!["island:notice", "island:now_playing", "island:timer"];
    });
    add("the volume beside a paused song in the bar", &|s| {
        (s.playing, s.notice) = (Some(false), true);
        s.shows = vec!["island:notice", "now_playing"];
    });
    add("a call, with the microphone and camera in use", &|s| {
        s.app = "Microsoft Teams";
        s.privacy.microphone = vec!["Teams".to_owned()];
        s.privacy.camera = vec!["Teams".to_owned()];
        s.windows = vec![WINDOWS_SPEAKER, WINDOWS_MICROPHONE];
        s.shows = vec!["microphone", "camera"];
    });
    add("Bluetooth in the bar, with devices", &|s| {
        s.settings.extras[Extra::Bluetooth as usize] = Shown::Always;
        s.charges = vec![(Device::Mouse, 80), (Device::Headphones, 35)];
        s.status.headphones = true;
        s.windows = vec![WINDOWS_SPEAKER, WINDOWS_BLUETOOTH];
        s.shows = vec!["menu_bar_bluetooth", "charges:Mouse"];
    });
    add("some icons unchecked", &|s| {
        s.unchecked = vec![0, 2, 9];
        s.shows = vec![bar_order::TRAY_ARROW];
    });
    add("some icons unchecked, and the arrow open", &|s| {
        (s.unchecked, s.open) = (vec![0, 2, 9], true);
        s.shows = vec![bar_order::TRAY_ARROW, APPS[0]];
    });
    add("every icon behind the arrow", &|s| {
        set(&mut s.settings, &[Feature::MenuBarTrayArrow], true);
        s.shows = vec![bar_order::TRAY_ARROW];
    });
    add("every icon behind the arrow, and it's open", &|s| {
        set(&mut s.settings, &[Feature::MenuBarTrayArrow], true);
        // Beside the island, as those that come out may take its room.
        (s.open, s.playing) = (true, Some(true));
        s.shows = vec![bar_order::TRAY_ARROW, APPS[0]];
    });
    add("no app icons in the bar", &|s| {
        set(&mut s.settings, &[Feature::MenuBarTray], false);
    });
    add("an order of the user's", &|s| {
        s.playing = Some(true);
        s.unchecked = vec![1];
        set(&mut s.settings, &OWN_ITEMS, true);
        s.order = vec![
            "tray:slack.exe:1",
            "battery",
            bar_order::TRAY_ARROW,
            "tray:claude.exe:3",
            "language",
            "sound",
            "tray:onedrive.exe:501",
            "spotlight",
        ];
        s.shows = vec!["sound", "language", "spotlight", "stats"];
    });
    add("a desktop with a cable", &|s| {
        s.app = "Visual Studio Code";
        s.status.network = Network::Wired;
        (s.status.wifi, s.status.wired, s.status.battery) = (None, true, None);
        s.bluetooth = None;
        s.shows = vec!["network"];
    });
    add("sound, network and battery off by the old switch", &|s| {
        set(&mut s.settings, &[Feature::MenuBarStatus], false);
        s.shows = Vec::new();
    });
    add("nothing but the clock", &|s| {
        set(&mut s.settings, &OWN_ITEMS, false);
        s.playing = Some(true);
        s.shows = vec!["clock"];
    });
    add("everything", &|s| {
        s.app = "Adobe Photoshop 2026";
        set(&mut s.settings, &OWN_ITEMS, true);
        set(&mut s.settings, &[Feature::ClockSeconds], true);
        s.settings.extras = [Shown::Always; 5];
        s.status.wired = true;
        (s.playing, s.timer, s.focus) = (Some(true), Some("4:59"), true);
        s.charges = [Device::Mouse, Device::Keyboard, Device::Headphones]
            .map(|d| (d, 82))
            .to_vec();
        s.privacy.microphone = vec!["Zoom".to_owned()];
        s.windows = vec![WINDOWS_SPEAKER, WINDOWS_BLUETOOTH, WINDOWS_MICROPHONE];
        s.unchecked = vec![0];
        s.shows = vec!["sound", "stats", "language", "spotlight", "network", "wifi"];
    });
    states
}

const WIDTHS: [i32; 6] = [1280, 1440, 1920, 2560, 3440, 3840];
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
const ICONS: [usize; 4] = [0, 3, 8, 15];

/// A bar as it was painted, in plain values.
struct Painted {
    state: State,
    width: i32,
    scale: f32,
    apps: usize,
    dark: bool,
    /// The keys of the icons the bar was given, and of those that go behind the arrow.
    given: Vec<String>,
    tucked: Vec<String>,
    /// The right-click list's apps, each with whether it's checked.
    checked: Vec<(String, bool)>,
    /// The stretches of the bar that answer to the pointer, left to right.
    hits: Vec<(Item, f32, f32)>,
    /// Each item's own left and right edge, as its menu would open at.
    items: Vec<(Item, f32, f32)>,
    /// The keys of everything drawn, in the bar and on the island.
    drawn: Vec<String>,
    /// Where the island stands.
    island: Option<(f32, f32)>,
    /// What's behind the closed arrow and came out as it was clicked until nothing more did.
    /// Only tried in dark.
    brought_out: Option<Vec<String>>,
}

impl Painted {
    fn screen(&self) -> String {
        let look = if self.dark { "dark" } else { "light" };
        let percent = self.scale * 100.0;
        format!(
            "{} px at {percent} %, {} app icons, {look}",
            self.width, self.apps
        )
    }

    /// Whether anything with one of `keys` is drawn; "charges" is any of the charges.
    fn draws(&self, keys: &[&str]) -> bool {
        let base = |key: &str| -> String {
            match key.split_once(':') {
                Some((bar_order::CHARGES, _)) => bar_order::CHARGES.to_owned(),
                _ => key.to_owned(),
            }
        };
        let mut drawn = self.drawn.iter();
        drawn.any(|key| keys.contains(&key.as_str()) || keys.contains(&base(key).as_str()))
    }

    /// The room left in the bar's right half, in points, counting the apps' icons or not.
    fn free(&self, icons_too: bool) -> f32 {
        let counts = |item: &Item| match item {
            Item::System | Item::App => false,
            Item::Tray(_) | Item::TrayArrow => icons_too,
            _ => true,
        };
        let items = self.items.iter().filter(|(item, ..)| counts(item));
        // The song's capsule takes clicks without the room around it.
        let around = |item: &Item| match item {
            Item::NowPlaying => SPACING * self.scale,
            _ => 0.0,
        };
        let taken: f32 = items
            .map(|(item, left, right)| right - left + around(item))
            .sum();
        (self.width as f32 / 2.0 - taken) / self.scale - EDGE
    }
}

/// The bar and its island as `state` has them, `width` pixels wide, and the keys of the icons it
/// was given.
fn fill(state: &State, width: i32, scale: f32, apps: usize) -> (MenuBars, Island, Vec<String>) {
    let mut order = BarOrder::default();
    order.keys = state.order.iter().map(|key| (*key).to_owned()).collect();
    for &app in &state.unchecked {
        uncheck(&mut order, APPS[app]);
    }
    // No window: painting is all that comes of it, and nothing is kept.
    let mut bars = MenuBars::new(MenuBar::new(HWND::default(), scale), order);
    let mut island = Island::new(HWND::default(), scale);
    let sent = state.windows.iter().chain(&APPS[..apps]);
    let sent = sent.map(|key| (*key).to_owned()).collect();
    let given = bar_order::distinct(icons_given(sent, state));

    let song = state.playing.map(|playing| NowPlaying {
        title: "Midnight City".to_owned(),
        artist: "M83".to_owned(),
        app: String::new(),
        playing,
        art: None,
    });
    island.set_on(state.settings.has(Feature::DynamicIsland));
    island.set_song(song.clone());

    let bar = bars.main_mut();
    let size = bar.tray_icon_size();
    let mut picture = Pixmap::new(size, size).unwrap();
    picture.fill(Color::from_rgba8(40, 120, 220, 255));
    let icon = |key: &String| (picture.clone(), String::new(), key.clone());
    bar.set_tray(given.iter().map(icon).collect());
    bar.set_parts(parts(&state.settings));
    bar.set_app_name(state.app);
    bar.set_status(state.status);
    bar.set_language("EN");
    bar.set_extras(extras(state));
    let charges = state.settings.has(Feature::MenuBarDeviceBattery);
    bar.set_charges(if charges {
        state.charges.clone()
    } else {
        Vec::new()
    });
    bar.set_privacy(state.privacy.clone());
    bar.set_now_playing(song);
    bar.set_usage(state.settings.has(Feature::MenuBarStats).then_some(Usage {
        cpu: 37,
        used: 11 << 30,
        total: 32 << 30,
        down: 3 << 20,
        up: 200 << 10,
    }));
    if state.open {
        click_arrow(&mut bars);
    }
    let bar = bars.main_mut();
    bar.place(&RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: width * 9 / 16,
    });
    // The island follows what the bar has room for, and the bar what the island shows.
    sync_island(bar, &mut island, state);
    (bars, island, given)
}

fn paint(state: &State, width: i32, scale: f32, apps: usize, dark: bool) -> Painted {
    let (mut bars, mut island, given) = fill(state, width, scale, apps);
    let on_island = sync_island(bars.main_mut(), &mut island, state);

    let bar = bars.main();
    let mut hits: Vec<(Item, f32, f32)> = Vec::new();
    for x in 0..width {
        let Some(item) = bar.hit(x) else { continue };
        match hits.last_mut() {
            Some((last, _, right)) if *last == item && *right == x as f32 => *right += 1.0,
            _ => hits.push((item, x as f32, x as f32 + 1.0)),
        }
    }
    let island = island.span();
    let edges = |item: Item| {
        let (left, right) = (bar.menu_point(item).x, bar.menu_point_right(item).x);
        (left as f32, right as f32)
    };
    // An item that isn't there answers with nothing, or with the place of what its menu opens
    // under instead: the island, or another item. One that's there but out of reach, past the
    // bar's end or under another item, has a place of its own.
    let hit = |item: Item| hits.iter().any(|(hit, ..)| *hit == item);
    let mut others: Vec<(f32, f32)> = hits.iter().map(|&(item, ..)| edges(item)).collect();
    others.push((0.0, 0.0));
    others.extend(island.map(|(left, right)| (left.round(), right.round())));
    let items: Vec<_> = (every_item(given.len()).into_iter())
        .map(|item| (item, edges(item)))
        .filter(|(item, place)| hit(*item) || !others.contains(place))
        .map(|(item, (left, right))| (item, left, right))
        .collect();
    // Each as often as it's found, and one that's under another item still once.
    let times = |item: Item| hits.iter().filter(|(hit, ..)| *hit == item).count().max(1);
    let mut drawn: Vec<String> = (items.iter())
        .flat_map(|&(item, ..)| std::iter::repeat_n(item, times(item)))
        .flat_map(|item| keys_of(item, &given, &state.privacy))
        .collect();
    drawn.extend(on_island);
    let mut behind = given.clone();
    behind.retain(|key| tucked(&state.settings, &bars, key));
    let brought_out = (dark && !state.open).then(|| {
        let mut all = Vec::new();
        for _ in 0..=given.len() {
            click_arrow(&mut bars);
            let bar = bars.main();
            let out = (0..width).filter_map(|x| match bar.hit(x) {
                Some(Item::Tray(index)) => Some(given[index].clone()),
                _ => None,
            });
            // Those without room come out as well, some of them alone.
            all.extend(out.filter(|key| behind.contains(key)));
        }
        all
    });
    Painted {
        width,
        scale,
        apps,
        dark,
        tucked: behind,
        brought_out,
        checked: (given.iter())
            .map(|key| (key.clone(), list_checks(&state.settings, &bars, key)))
            .collect(),
        given,
        hits,
        items,
        drawn,
        island,
        state: state.clone(),
    }
}

/// Every state on every screen, with every number of icons, dark and then light.
static BARS: LazyLock<Vec<Painted>> = LazyLock::new(|| {
    let states = states();
    let on_every_screen = |state: &State| {
        let mut bars = Vec::new();
        for width in WIDTHS {
            for scale in SCALES {
                for apps in ICONS {
                    // Both at one reading of the clock, whose figures differ in width.
                    let parts = parts(&state.settings);
                    let time = || clock_text(parts.date, parts.clock);
                    bars.extend(loop {
                        let before = time();
                        let looks = [true, false].map(|dark| {
                            crate::theme::in_look(dark, || paint(state, width, scale, apps, dark))
                        });
                        if time() == before {
                            break looks;
                        }
                    });
                }
            }
        }
        bars
    };
    let paint_all =
        |states: &[State]| -> Vec<Painted> { states.iter().flat_map(on_every_screen).collect() };
    let paint_all = &paint_all;
    std::thread::scope(|scope| {
        let quarter = states.len().div_ceil(4);
        let working: Vec<_> = (states.chunks(quarter))
            .map(|states| scope.spawn(move || paint_all(states)))
            .collect();
        let painted = working.into_iter().map(|work| work.join().unwrap());
        painted.flatten().collect()
    })
});

/// Fails with everything `wrong` says of any bar, each once: in which state, on how many of its
/// bars, and on which screens, each with the fewest app icons it takes there: "1280@150%/3" is
/// 1280 pixels wide at 150 %, from 3 icons on.
///
/// Those with next to no room are left out: there the right side runs into the left and what's on
/// top takes the clicks. No screen is that small in points unless it's set to look it.
fn no_bar(wrong: impl Fn(&Painted) -> Vec<String>) {
    type Places = (usize, BTreeMap<(i32, i32), usize>);
    let mut found: BTreeMap<String, Places> = BTreeMap::new();
    let roomy = |bar: &&Painted| bar.width as f32 >= 1000.0 * bar.scale;
    for bar in BARS.iter().filter(roomy) {
        for what in wrong(bar) {
            let what = format!("[{}] {what}", bar.state.name);
            let (count, screens) = found.entry(what).or_default();
            *count += 1;
            let screen = (bar.width, (bar.scale * 100.0) as i32);
            let fewest = screens.entry(screen).or_insert(bar.apps);
            *fewest = bar.apps.min(*fewest);
        }
    }
    let of = WIDTHS.len() * SCALES.len() * ICONS.len() * 2;
    let line = |(what, (count, screens)): (&String, &Places)| {
        let screen =
            |(&(px, percent), apps): (&(i32, i32), &usize)| format!("{px}@{percent}%/{apps}");
        let screens = if *count == of {
            "every one".to_owned()
        } else {
            screens.iter().map(screen).collect::<Vec<_>>().join(" ")
        };
        format!("{what}: {count} of {of} bars; {screens}")
    };
    let lines: Vec<String> = found.iter().map(line).collect();
    assert!(lines.is_empty(), "\n{}\n", lines.join("\n"));
}

// ---------------------------------------------------------------------------------------------
// The checks.
// ---------------------------------------------------------------------------------------------

/// What's there more than once among `keys`, all that's drawn: the same key twice, or a thing
/// under two of the keys it goes by. An app that runs twice has two icons, told apart by `#2`.
fn doubles(keys: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        if keys[..i].contains(key) {
            found.push(format!("{key} is there twice"));
        }
    }
    for (thing, ways) in THINGS {
        let own = |key: &&String| ways.contains(&key.split('#').next().unwrap_or_default());
        let mut shown: Vec<&str> = keys.iter().filter(own).map(String::as_str).collect();
        shown.sort_unstable();
        shown.dedup();
        if shown.len() > 1 {
            found.push(format!("{thing} is there as {}", shown.join(" and ")));
        }
    }
    found
}

#[test]
fn each_state_shows_what_it_is_about() {
    no_bar(|bar| {
        let roomy = bar.width == 3840 && bar.scale == 1.0 && bar.apps == APPS.len();
        let missing = bar.state.shows.iter().filter(|key| !bar.draws(&[key]));
        missing
            .filter(|_| roomy)
            .map(|key| format!("{key} isn't there"))
            .collect()
    });
}

#[test]
fn doubles_are_found_by_every_key_a_thing_goes_by() {
    let keys = |keys: &[&str]| keys.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
    let clean = ["sound", "battery", "island:timer", "tray:a.exe:1", "wifi"];
    assert!(doubles(&keys(&clean)).is_empty());
    assert!(doubles(&keys(&["tray:a.exe:1", "tray:a.exe:1#2"])).is_empty());
    assert_eq!(doubles(&keys(&["clock", "clock"])).len(), 1);
    for (thing, ways) in THINGS {
        assert_eq!(doubles(&keys(ways)).len(), 1, "{thing}");
        assert!(doubles(&keys(&ways[..1])).is_empty(), "{thing}");
    }
    let again = format!("{WINDOWS_SPEAKER}#2");
    assert_eq!(doubles(&keys(&["sound", &again])).len(), 1);
}

#[test]
fn nothing_is_in_the_bar_twice() {
    no_bar(|bar| doubles(&bar.drawn));
}

#[test]
fn every_item_has_a_place_of_its_own_in_the_bar() {
    no_bar(|bar| {
        let (mut wrong, mut covered) = (Vec::new(), Vec::new());
        for (i, &(item, left, right)) in bar.items.iter().enumerate() {
            if left < 0.0 || right > bar.width as f32 || right <= left {
                covered.push(item);
                wrong.push("items at the right reach out of the bar".to_owned());
            }
            for &(other, other_left, other_right) in &bar.items[i + 1..] {
                // The edges are rounded here, and a pixel is no overlap.
                if left.max(other_left) + 1.0 < right.min(other_right) {
                    covered.extend([item, other]);
                    // One line for the left side, whatever runs into it.
                    wrong.push(match item {
                        Item::System => "items at the right run over the system menu".to_owned(),
                        Item::App => "items at the right run into the app's name".to_owned(),
                        _ => format!("{item:?} and {other:?} overlap"),
                    });
                }
            }
        }
        for &(item, left, right) in bar.items.iter().filter(|i| !covered.contains(&i.0)) {
            // A click anywhere on it is a click on it.
            let hits = bar.hits.iter().filter(|(hit, ..)| *hit == item);
            let answers: f32 = hits.map(|(_, left, right)| right - left).sum();
            if (answers - (right - left)).abs() > 2.0 {
                wrong.push(format!("not all of {item:?} takes clicks"));
            }
        }
        let known = |hit: &Item| bar.items.iter().any(|(item, ..)| item == hit);
        let unknown = bar.hits.iter().filter(|(hit, ..)| !known(hit));
        wrong.extend(unknown.map(|(hit, ..)| format!("{hit:?} takes clicks out of its place")));
        wrong.sort();
        wrong.dedup();
        wrong
    });
}

#[test]
fn the_right_click_list_says_what_is_in_the_bar() {
    no_bar(|bar| {
        let (state, mut wrong) = (&bar.state, Vec::new());
        for (feature, name) in crate::BAR_ITEMS {
            let row = row(feature, state);
            let checked = crate::in_bar(&state.settings, feature);
            let drawn = bar.draws(row.keys);
            let crowded = row.gives_way && bar.free(false) < WIDEST;
            if drawn && !checked {
                wrong.push(format!("{name} is unchecked in the list but in the bar"));
            } else if checked && row.has_something && !drawn && !crowded {
                wrong.push(format!("{name} is checked in the list but not in the bar"));
            }
        }
        // The list has the apps only while the bar has them.
        let listed = state.settings.has(Feature::MenuBarTray);
        // One name for them all, or there'd be a line for each app.
        let app = |key: &str| {
            if key.starts_with("tray:explorer.exe") {
                "an icon of Windows'"
            } else {
                "an app"
            }
        };
        for (key, checked) in &bar.checked {
            let drawn = bar.drawn.contains(key);
            let app = app(key);
            if !listed && drawn {
                wrong.push(format!("{app} is in the bar with the apps' icons off"));
            } else if drawn && !checked && !state.open {
                wrong.push(format!("{app} is unchecked in the list but in the bar"));
            } else if listed && *checked && !drawn && bar.free(true) > ICON_ROOM + 1.0 {
                wrong.push(format!("{app} is checked in the list but not in the bar"));
            }
        }
        wrong.sort();
        wrong.dedup();
        wrong
    });
}

#[test]
fn the_arrow_is_there_exactly_when_something_is_behind_it() {
    no_bar(|bar| {
        let on = bar.state.settings.has(Feature::MenuBarTray);
        // Behind it is what was put there, out for now or not, and may be what has no room.
        let missing = |key: &&String| !bar.drawn.contains(key);
        let kept = bar.given.iter().filter(|key| !bar.tucked.contains(key));
        let no_room = kept.filter(missing).count() > 0;
        let arrow = bar.draws(&[bar_order::TRAY_ARROW]);
        let mut wrong = Vec::new();
        if arrow && !(on && (!bar.tucked.is_empty() || no_room)) {
            wrong.push("there's an arrow with nothing behind it".to_owned());
        }
        if on && !arrow && !bar.tucked.is_empty() {
            wrong.push("icons are tucked away with no arrow to bring them out".to_owned());
        }
        if on && !arrow && no_room {
            wrong.push("icons without room are gone, with no arrow to bring them out".to_owned());
        }
        if let Some(out) = bar.brought_out.as_ref().filter(|_| on && arrow)
            && bar.tucked.iter().any(|key| !out.contains(key))
        {
            wrong.push("the arrow doesn't bring out all that's behind it".to_owned());
        }
        wrong
    });
}

#[test]
fn nothing_is_drawn_under_the_island() {
    no_bar(|bar| {
        let Some((left, right)) = bar.island else {
            return Vec::new();
        };
        let mut wrong = Vec::new();
        if left < 0.0 || right > bar.width as f32 {
            wrong.push("the island reaches out of the bar".to_owned());
        }
        for &(item, item_left, item_right) in &bar.items {
            if item_left.max(left) + 1.0 < item_right.min(right) {
                wrong.push(format!("{item:?} is under the island"));
            }
        }
        wrong
    });
}

/// Draws the volume in the bars of small screens and big ones, over nothing else, over music
/// and a timer, and where the bar is full.
#[test]
#[ignore = "writes notice-bars.png"]
fn preview_the_volume_in_the_bar() {
    let screens = [(1280, 1.0, 3), (1280, 1.0, 15), (1280, 1.25, 8)];
    let screens = [screens, [(1920, 1.5, 3), (1920, 1.5, 15), (1920, 2.0, 8)]].concat();
    let states: Vec<State> = (states().into_iter())
        .filter(|state| state.notice || state.name == "music and a timer")
        .collect();
    let row = 64;
    let mut sheet = Pixmap::new(1920, row * (screens.len() * states.len()) as u32).unwrap();
    sheet.fill(Color::from_rgba8(110, 112, 118, 255));
    let mut top = 0.0;
    for (width, scale, apps) in screens {
        for state in &states {
            crate::theme::in_look(true, || {
                let (mut bars, mut island, _) = fill(state, width, scale, apps);
                sync_island(bars.main_mut(), &mut island, state);
                let bar = bars.main_mut().picture();
                let wall = Color::from_rgba8(38, 40, 52, 255);
                let (w, h) = (bar.width() as f32, bar.height() as f32);
                crate::render::fill_rounded(&mut sheet, 0.0, top, w, h, 0.0, wall);
                crate::render::blit(&mut sheet, &bar, 0.0, top, 1.0);
                if let Some((island, x, y)) = island.landed() {
                    crate::render::blit(&mut sheet, &island, x, top + y, 1.0);
                }
            });
            top += row as f32;
        }
    }
    sheet.save_png("notice-bars.png").unwrap();
}

#[test]
fn light_and_dark_have_everything_in_the_same_place() {
    for pair in BARS.chunks_exact(2) {
        let [dark, light] = pair else { unreachable!() };
        assert!(dark.dark && !light.dark);
        let at = format!("{}, {}", dark.state.name, dark.screen());
        assert_eq!(dark.items, light.items, "{at}");
        assert_eq!(dark.drawn, light.drawn, "{at}");
        assert_eq!(dark.island, light.island, "{at}");
    }
}

#[test]
fn what_leaves_the_bar_is_in_control_center() {
    let new = ("a new install", Settings::default());
    let old = ("a file from before", Settings::parse(FILE_FROM_BEFORE));
    for (who, settings) in [new, old] {
        let center = settings.has(Feature::ControlCenter);
        let controls = settings.controls;
        for (name, feature, key) in HAS_A_PLACE {
            // Sound and the battery have a switch over their own.
            let over = match feature {
                Feature::MenuBarVolume | Feature::MenuBarBattery => {
                    settings.has(Feature::MenuBarStatus)
                }
                _ => true,
            };
            let in_bar = over && settings.has(feature);
            let in_center = center && controls.shown().iter().any(|kind| kind.key() == key);
            assert!(in_bar || in_center, "{name} is nowhere for {who}");
        }
    }
}

#[test]
fn an_item_checked_in_the_list_comes_alone() {
    // An old file has them all off by one switch, which none of the list's rows shows.
    let mut s = Settings::parse("menu_bar_status = 0\nmenu_bar_volume = 1\nmenu_bar_battery = 1\n");
    let shown = |s: &Settings| {
        let items = crate::STATUS_ITEMS
            .iter()
            .filter(|&&item| crate::in_bar(s, item));
        items.copied().collect::<Vec<_>>()
    };
    assert!(shown(&s).is_empty());
    crate::put_in_bar(&mut s, Feature::MenuBarBattery, true);
    assert_eq!(shown(&s), [Feature::MenuBarBattery]);
    crate::put_in_bar(&mut s, Feature::MenuBarVolume, true);
    crate::put_in_bar(&mut s, Feature::MenuBarBattery, false);
    assert_eq!(shown(&s), [Feature::MenuBarVolume]);
}
