//! Which controls Control Center shows and in what order, as Edit Controls arranges them.
//! The controls fill a grid four round buttons wide, each in the first place it fits.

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

/// Every control, in the order they're offered for adding.
pub const ALL: [Kind; 17] = [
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
    Kind::QuickSettings,
];

/// How many columns the grid has.
pub const COLUMNS: usize = 4;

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

    /// How many columns and rows of the grid it takes; a display's slider takes one row for
    /// each screen.
    pub fn span(self) -> (usize, usize) {
        match self {
            Kind::Wifi
            | Kind::Bluetooth
            | Kind::Nearby
            | Kind::Focus
            | Kind::Battery
            | Kind::System => (2, 1),
            Kind::Music => (2, 2),
            Kind::Display | Kind::Sound => (COLUMNS, 1),
            _ => (1, 1),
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

/// Everything but Windows' Quick Settings, laid out as macOS Tahoe's. The controls a PC may
/// have nothing for come last, so without them there's no hole among the others.
pub fn default_controls() -> Controls {
    Controls::of(&ALL[..ALL.len() - 1])
}

/// Where each of `spans` (columns, rows) goes in the grid, as (column, row): in turn, the
/// first place from the top left that is free.
pub fn pack(spans: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut taken: Vec<[bool; COLUMNS]> = Vec::new();
    spans
        .iter()
        .map(|&(wide, tall)| {
            let free = |taken: &[[bool; COLUMNS]], column: usize, row: usize| {
                (row..row + tall).all(|r| {
                    taken
                        .get(r)
                        .is_none_or(|cells| !cells[column..column + wide].contains(&true))
                })
            };
            let (column, row) = (0..)
                .flat_map(|row| (0..=COLUMNS - wide).map(move |column| (column, row)))
                .find(|&(column, row)| free(&taken, column, row))
                .unwrap_or_default();
            if taken.len() < row + tall {
                taken.resize(row + tall, [false; COLUMNS]);
            }
            for cells in &mut taken[row..row + tall] {
                cells[column..column + wide].fill(true);
            }
            (column, row)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_packs_as_macos_has_it() {
        let shown = default_controls();
        // Without the sliders, which have rows to themselves.
        let spans: Vec<_> = shown.shown()[..9].iter().map(|k| k.span()).collect();
        assert_eq!(
            pack(&spans),
            [
                (0, 0),
                (2, 0),
                (0, 1),
                (0, 2),
                (2, 2),
                (3, 2),
                (0, 3),
                (1, 3),
                (2, 3)
            ]
        );
        assert_eq!(shown.hidden(), [Kind::QuickSettings]);
        // All of it, with one screen's slider: the battery and the computer share a row, and
        // the round buttons are last.
        let spans: Vec<_> = shown.shown().iter().map(|k| k.span()).collect();
        let places = pack(&spans);
        let last = [(0, 4), (0, 5), (0, 6), (2, 6), (0, 7), (1, 7), (2, 7)];
        assert_eq!(places[9..], last);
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
                Kind::Battery,
                Kind::System,
                Kind::Timer,
                Kind::Search,
                Kind::Language,
                Kind::QuickSettings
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
