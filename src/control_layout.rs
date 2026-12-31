//! Which controls Control Center shows and in what order, as Edit Controls arranges them, and
//! which of them share a group: neighbours of one group stand together on one card.

use crate::arrangement::{Arrangement, Item};

/// Something Control Center can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Music,
    Bluetooth,
    Nearby,
    TaskView,
    Mirroring,
    DarkMode,
    Screenshot,
    Focus,
    Display,
    Sound,
    Battery,
    System,
    Timer,
    Search,
    Language,
    QuickSettings,
}

/// Every control, in the order they're offered for adding: connections, sliders, what's
/// playing, the buttons, and how the computer is.
pub const ALL: [Kind; 17] = [
    Kind::Wifi,
    Kind::Bluetooth,
    Kind::Nearby,
    Kind::Focus,
    Kind::Display,
    Kind::Sound,
    Kind::Music,
    Kind::TaskView,
    Kind::Mirroring,
    Kind::DarkMode,
    Kind::Screenshot,
    Kind::Timer,
    Kind::Search,
    Kind::Language,
    Kind::QuickSettings,
    Kind::Battery,
    Kind::System,
];

/// The order they came in before they had groups, which settings files still have.
const BEFORE: [Kind; 16] = [
    Kind::Wifi,
    Kind::Music,
    Kind::Bluetooth,
    Kind::Nearby,
    Kind::TaskView,
    Kind::Mirroring,
    Kind::DarkMode,
    Kind::Screenshot,
    Kind::Focus,
    Kind::Display,
    Kind::Sound,
    Kind::Battery,
    Kind::System,
    Kind::Timer,
    Kind::Search,
    Kind::Language,
];

/// Controls that stand together, and how they look there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// A symbol, a name, its state and a switch, one to a row.
    Links,
    /// A slider a row.
    Sliders,
    Music,
    /// A sign over a name, four to a row.
    Buttons,
    /// Figures along the bottom.
    Facts,
}

impl Kind {
    /// Its name in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Wifi => "wifi",
            Kind::Music => "now_playing",
            Kind::Bluetooth => "bluetooth",
            Kind::Nearby => "nearby_sharing",
            Kind::TaskView => "task_view",
            Kind::Mirroring => "screen_mirroring",
            Kind::DarkMode => "dark_mode",
            Kind::Screenshot => "screenshot",
            Kind::Focus => "do_not_disturb",
            Kind::Display => "display",
            Kind::Sound => "sound",
            Kind::Battery => "battery",
            Kind::System => "system",
            Kind::Timer => "timer",
            Kind::Search => "search",
            Kind::Language => "language",
            Kind::QuickSettings => "quick_settings",
        }
    }

    /// Its name where it's offered for adding.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Wifi => "Wi-Fi",
            Kind::Music => "Now Playing",
            Kind::Bluetooth => "Bluetooth",
            Kind::Nearby => "Nearby",
            Kind::TaskView => "Task View",
            Kind::Mirroring => "Mirroring",
            Kind::DarkMode => "Dark Mode",
            Kind::Screenshot => "Screenshot",
            Kind::Focus => "Do Not Disturb",
            Kind::Display => "Display",
            Kind::Sound => "Sound",
            Kind::Battery => "Battery",
            Kind::System => "System",
            Kind::Timer => "Timer",
            Kind::Search => "Spotlight",
            Kind::Language => "Text Input",
            Kind::QuickSettings => "Quick Settings",
        }
    }

    pub fn group(self) -> Group {
        match self {
            Kind::Wifi | Kind::Bluetooth | Kind::Nearby | Kind::Focus => Group::Links,
            Kind::Display | Kind::Sound => Group::Sliders,
            Kind::Music => Group::Music,
            Kind::Battery | Kind::System => Group::Facts,
            _ => Group::Buttons,
        }
    }
}

impl Item for Kind {
    const ALL: &'static [Self] = &ALL;

    fn key(self) -> &'static str {
        self.key()
    }
}

/// The controls shown, in order.
pub type Controls = Arrangement<Kind, { ALL.len() }>;

/// Everything there is.
pub fn default_controls() -> Controls {
    Controls::of(&ALL)
}

/// `controls` as they're to be shown: those that still have the order they came in before
/// there were groups go by today's, and an order of the user's own stays as it is. Of just a
/// few there's no telling, so they stay too. All there were then are all there are now.
pub fn grouped(controls: Controls) -> Controls {
    const TELLING: usize = 8;
    let shown = controls.shown();
    let mut order = BEFORE.iter();
    let untouched = shown.iter().all(|kind| order.any(|other| other == kind));
    if !untouched || shown.len() < TELLING {
        return controls;
    }
    if shown.len() == BEFORE.len() {
        return default_controls();
    }
    let today: Vec<Kind> = ALL.into_iter().filter(|k| shown.contains(k)).collect();
    Controls::of(&today)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_nobody_chose_goes_by_the_groups() {
        assert_eq!(grouped(Controls::of(&BEFORE)), default_controls());
        // One taken out changes nothing about that.
        let mut fewer = Controls::of(&BEFORE);
        fewer.remove(Kind::Timer);
        let shown = grouped(fewer);
        assert!(!shown.shown().contains(&Kind::Timer));
        assert_eq!(shown.shown()[..2], [Kind::Wifi, Kind::Bluetooth]);
    }

    #[test]
    fn an_order_of_the_users_own_stays() {
        let mut own = Controls::of(&BEFORE);
        own.move_to(Kind::Music, Kind::Sound);
        assert_eq!(grouped(own), own);
        assert_eq!(grouped(default_controls()), default_controls());
        for few in ["", "now_playing, bluetooth", "sound, wifi"] {
            let few = Controls::parse(few);
            assert_eq!(grouped(few), few);
        }
    }

    #[test]
    fn a_list_saved_before_there_were_more_controls_still_reads() {
        let old = "wifi, now_playing, bluetooth, nearby_sharing, task_view, screen_mirroring, \
                   dark_mode, screenshot, do_not_disturb, display, sound";
        let shown = Controls::parse(old);
        assert_eq!(shown.to_text(), old);
        assert_eq!(
            shown.hidden(),
            [
                Kind::Timer,
                Kind::Search,
                Kind::Language,
                Kind::QuickSettings,
                Kind::Battery,
                Kind::System
            ]
        );
        let new = "search, sound, battery, language";
        assert_eq!(Controls::parse(new).to_text(), new);
    }

    #[test]
    fn controls_are_removed_added_and_moved() {
        let mut shown = Controls::parse("wifi, sound, dark_mode");
        shown.remove(Kind::Sound);
        assert_eq!(shown.shown(), [Kind::Wifi, Kind::DarkMode]);
        shown.add(Kind::Sound);
        shown.add(Kind::Sound);
        assert_eq!(shown.shown(), [Kind::Wifi, Kind::DarkMode, Kind::Sound]);
        shown.move_to(Kind::Sound, Kind::Wifi);
        assert_eq!(shown.shown(), [Kind::Sound, Kind::Wifi, Kind::DarkMode]);
        shown.move_to(Kind::Sound, Kind::DarkMode);
        assert_eq!(shown.shown(), [Kind::Wifi, Kind::DarkMode, Kind::Sound]);
        shown.move_to_end(Kind::Wifi);
        assert_eq!(shown.shown(), [Kind::DarkMode, Kind::Sound, Kind::Wifi]);
        shown.replace(Kind::Sound, Kind::Focus);
        assert_eq!(shown.shown(), [Kind::DarkMode, Kind::Focus, Kind::Wifi]);
    }

    #[test]
    fn the_saved_list_reads_back_and_skips_what_it_does_not_know() {
        let mut shown = default_controls();
        shown.remove(Kind::Music);
        assert_eq!(Controls::parse(&shown.to_text()), shown);
        assert_eq!(Controls::parse("wifi, teapot, wifi").shown(), [Kind::Wifi]);
        assert!(Controls::parse("").shown().is_empty());
    }
}
