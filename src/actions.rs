//! What Spotlight can do and not only find: "sleep", "dark mode", "volume 40" or
//! "timer 12 min". Here is only what's meant by the words; `run_action` in `main` does it.

/// Something Spotlight can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Sleep,
    Lock,
    Restart,
    ShutDown,
    LogOut,
    DarkMode,
    DoNotDisturb,
    EmptyBin,
    Mute,
    Screenshot,
    ScreenshotPart,
    /// The volume, from 0 to 100.
    Volume(u8),
    /// A timer of so many seconds.
    Timer(u32),
    CancelTimer,
    /// What plays, in Spotify or any other app.
    PlayPause,
    NextSong,
    PreviousSong,
}

/// Those that need nothing more said, with the words each is found by; the first of them is
/// what it's called.
const PLAIN: [(Action, &[&str]); 15] = [
    (Action::Sleep, &["Sleep"]),
    (Action::Lock, &["Lock Screen", "Lock"]),
    (Action::Restart, &["Restart…", "Reboot"]),
    (
        Action::ShutDown,
        &["Shut Down…", "Shutdown", "Power Off", "Turn Off"],
    ),
    (
        Action::LogOut,
        &["Log Out…", "Logout", "Log Off", "Sign Out"],
    ),
    (
        Action::DarkMode,
        &["Switch Dark Mode", "Dark Mode", "Light Mode"],
    ),
    (
        Action::DoNotDisturb,
        &["Switch Do Not Disturb", "Do Not Disturb", "DND"],
    ),
    // The bin alone is more likely to be opened.
    (
        Action::EmptyBin,
        &["Empty Recycle Bin…", "Empty Bin", "Empty Trash"],
    ),
    (Action::Mute, &["Mute or Unmute", "Mute", "Unmute"]),
    (Action::Screenshot, &["Take a Screenshot", "Screenshot"]),
    (
        Action::ScreenshotPart,
        &["Screenshot of a Part", "Snip", "Capture Part"],
    ),
    (Action::CancelTimer, &["Cancel Timer", "Stop Timer"]),
    (
        Action::PlayPause,
        &[
            "Play or Pause",
            "Play",
            "Pause",
            "Resume",
            "Pause Music",
            "Play Music",
        ],
    ),
    (
        Action::NextSong,
        &["Next Song", "Skip Song", "Next Track", "Skip"],
    ),
    (
        Action::PreviousSong,
        &["Previous Song", "Previous Track", "Last Song"],
    ),
];

/// What's to be looked for in Spotify: "spotify lofi" is lofi.
pub fn spotify(query: &str) -> Option<&str> {
    let (first, rest) = query.trim().split_once(char::is_whitespace)?;
    let rest = rest.trim();
    (first.eq_ignore_ascii_case("spotify") && !rest.is_empty()).then_some(rest)
}

impl Action {
    /// What it says in the list.
    pub fn title(self) -> String {
        match self {
            Action::Volume(level) => format!("Set volume to {level}%"),
            Action::Timer(seconds) => {
                let length = length(seconds);
                let one = length
                    .split_once(' ')
                    .filter(|(_, unit)| !unit.contains(' '));
                match one {
                    Some((n, unit)) => {
                        format!("Start a {n}-{} timer", unit.trim_end_matches('s'))
                    }
                    None => format!("Start a timer of {length}"),
                }
            }
            plain => PLAIN
                .iter()
                .find(|(action, _)| *action == plain)
                .map_or_else(String::new, |(_, names)| names[0].to_owned()),
        }
    }
}

impl Action {
    /// What stands under it: what it's about, or what comes first.
    pub fn note(self) -> &'static str {
        match self {
            Action::Sleep => "Right away",
            Action::Lock => "Right away",
            Action::Restart => "Confirm before restarting",
            Action::ShutDown => "Confirm before shutting down",
            Action::LogOut => "Confirm before logging out",
            Action::EmptyBin => "Confirm before emptying",
            Action::DarkMode => "Appearance",
            Action::DoNotDisturb => "Notifications",
            Action::Mute | Action::Volume(_) => "Sound",
            Action::Screenshot => "The whole screen",
            Action::ScreenshotPart => "Drag over the part to take",
            Action::Timer(_) | Action::CancelTimer => "Timer",
            Action::PlayPause | Action::NextSong | Action::PreviousSong => "What's playing",
        }
    }

    /// What Return does with it, in a word.
    pub fn verb(self) -> &'static str {
        match self {
            Action::Sleep => "Sleep",
            Action::Lock => "Lock",
            // These ask first.
            Action::Restart | Action::ShutDown | Action::LogOut | Action::EmptyBin => "Review",
            Action::DarkMode | Action::DoNotDisturb | Action::Mute => "Switch",
            Action::Volume(_) => "Set",
            Action::Screenshot | Action::ScreenshotPart => "Take",
            Action::Timer(_) => "Start",
            Action::CancelTimer => "Cancel",
            Action::PlayPause => "Switch",
            Action::NextSong | Action::PreviousSong => "Skip",
        }
    }
}

/// So many seconds in words: "12 minutes", "1 hour 30 minutes".
fn length(seconds: u32) -> String {
    let parts = [
        (seconds / 3600, "hour"),
        (seconds / 60 % 60, "minute"),
        (seconds % 60, "second"),
    ];
    let words = parts.iter().filter(|(n, _)| *n > 0).map(|(n, unit)| {
        let plural = if *n == 1 { "" } else { "s" };
        format!("{n} {unit}{plural}")
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The actions `query` may mean, the likeliest first, and whether the first is meant for sure:
/// it was said in full, or with a number.
pub fn find(query: &str) -> (Vec<Action>, bool) {
    let query = query.trim().to_lowercase();
    // "empty the bin", and two spaces where there should be one.
    let words = query.split_whitespace().filter(|word| *word != "the");
    let query = words.collect::<Vec<_>>().join(" ");
    if let Some(action) = timer(&query).or_else(|| volume(&query)) {
        return (vec![action], true);
    }
    // Fewer letters would list actions with nearly everything that's typed.
    if query.chars().count() < 3 {
        return (Vec::new(), false);
    }
    let plain = |name: &str| name.trim_end_matches('…').to_lowercase();
    let mut found: Vec<(u8, Action)> = PLAIN
        .iter()
        .filter_map(|&(action, names)| {
            let rank = names.iter().filter_map(|name| rank(&plain(name), &query));
            Some((rank.min()?, action))
        })
        // "timer" is on the way to starting one, not to losing the one that runs.
        .filter(|found| *found != (2, Action::CancelTimer))
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    let sure = found.first().is_some_and(|(rank, _)| *rank == 0);
    (found.into_iter().map(|(_, action)| action).collect(), sure)
}

/// How well `name` goes with `query`: 0 if that's all of it, 1 if it starts with it, 2 if a
/// later word does.
fn rank(name: &str, query: &str) -> Option<u8> {
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    let later = name.match_indices(' ').any(|(i, _)| {
        let rest = &name[i + 1..];
        rest.starts_with(query)
    });
    later.then_some(2)
}

/// The volume in "volume 40", "vol 40%", "sound 40" or "set volume to 40".
fn volume(query: &str) -> Option<Action> {
    let query = query.strip_prefix("set ").unwrap_or(query);
    let mut words = query.split_whitespace();
    if !matches!(words.next()?, "volume" | "vol" | "sound") {
        return None;
    }
    let mut level = words.next()?;
    if level == "to" {
        level = words.next()?;
    }
    let level: u32 = level.strip_suffix('%').unwrap_or(level).parse().ok()?;
    let ends = matches!(words.next(), None | Some("%")) && words.next().is_none();
    (ends && level <= 100).then_some(Action::Volume(level as u8))
}

/// The length in "timer 12 min", "12 minute timer", "timer 1h 30m" or "set a timer for 90 sec";
/// a number alone is minutes.
fn timer(query: &str) -> Option<Action> {
    // Numbers apart from the letters after them: "1h30m" is "1 h 30 m".
    let mut apart = String::with_capacity(query.len() + 8);
    let mut last = ' ';
    for c in query.chars() {
        let digit = |c: char| c.is_ascii_digit() || c == '.';
        if digit(c) != digit(last) && last != ' ' && c != ' ' {
            apart.push(' ');
        }
        apart.push(c);
        last = c;
    }
    let mut named = false;
    let mut waiting: Option<f64> = None;
    let mut seconds = 0.0;
    let mut numbers = 0;
    for word in apart.split([' ', '-']).filter(|word| !word.is_empty()) {
        if let Ok(number) = word.parse::<f64>() {
            // Two numbers in a row aren't a length.
            if waiting.replace(number).is_some() {
                return None;
            }
            numbers += 1;
            continue;
        }
        let unit = match word {
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            "timer" => {
                named = true;
                continue;
            }
            "set" | "start" | "a" | "an" | "for" | "of" | "and" => continue,
            _ => return None,
        };
        seconds += waiting.take()? * unit;
    }
    if let Some(minutes) = waiting {
        // "timer 1 hour 30" is half an hour more.
        seconds += minutes * 60.0;
    }
    let whole = seconds.round();
    (named && numbers > 0 && (1.0..=86_400.0).contains(&whole))
        .then_some(Action::Timer(whole as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timers_length_is_read_however_its_said() {
        let of = |query: &str| match find(query).0[..] {
            [Action::Timer(seconds)] => Some(seconds),
            _ => None,
        };
        for (query, seconds) in [
            ("timer 12 min", 720),
            ("timer 12", 720),
            ("Timer 12min", 720),
            ("12 minute timer", 720),
            ("12-minute timer", 720),
            ("timer 1h30m", 5400),
            ("timer 1 hour 30", 5400),
            ("set a timer for 90 seconds", 90),
            ("timer 1.5 hours", 5400),
            ("timer 24h", 86_400),
        ] {
            assert_eq!(of(query), Some(seconds), "{query}");
        }
        for query in [
            "timer",
            "timer 0",
            "timer 25h",
            "timer 5 6",
            "timer min",
            "12 min",
            "timer 5 apples",
            "egg timer 5",
        ] {
            assert_eq!(of(query), None, "{query}");
        }
    }

    #[test]
    fn a_timers_length_is_said_in_words() {
        assert_eq!(Action::Timer(720).title(), "Start a 12-minute timer");
        assert_eq!(Action::Timer(3600).title(), "Start a 1-hour timer");
        assert_eq!(
            Action::Timer(5400).title(),
            "Start a timer of 1 hour 30 minutes"
        );
        assert_eq!(length(3661), "1 hour 1 minute 1 second");
        assert_eq!(length(5400), "1 hour 30 minutes");
    }

    #[test]
    fn the_volume_is_a_number_from_0_to_100() {
        for query in [
            "volume 40",
            "vol 40%",
            "Volume to 40 %",
            "sound 40",
            "set the volume to 40",
        ] {
            assert_eq!(find(query), (vec![Action::Volume(40)], true), "{query}");
        }
        for query in [
            "volume",
            "set volume",
            "volume 140",
            "volume -3",
            "volume 40 loud",
            "volume x",
        ] {
            assert!(!matches!(find(query).0[..], [Action::Volume(_)]), "{query}");
        }
    }

    #[test]
    fn what_plays_is_steered_and_spotify_searched() {
        assert_eq!(find("pause"), (vec![Action::PlayPause], true));
        assert_eq!(find("next song"), (vec![Action::NextSong], true));
        assert_eq!(find("previous track").0[0], Action::PreviousSong);
        assert_eq!(spotify("Spotify lofi beats "), Some("lofi beats"));
        assert_eq!((spotify("spotify"), spotify("spotify ")), (None, None));
        assert_eq!(spotify("spotifylofi x"), None);
    }

    #[test]
    fn plain_actions_are_found_by_any_of_their_names() {
        let first = |query: &str| find(query).0.first().copied();
        assert_eq!(find("sleep"), (vec![Action::Sleep], true));
        assert_eq!(first("dark"), Some(Action::DarkMode));
        assert_eq!(first("reboot"), Some(Action::Restart));
        assert_eq!(first("empty"), Some(Action::EmptyBin));
        assert_eq!(first("dnd"), Some(Action::DoNotDisturb));
        assert_eq!(first("disturb"), Some(Action::DoNotDisturb));
        assert_eq!(first("lock"), Some(Action::Lock));
        // Not sure yet, so an app of that name can come first.
        assert!(!find("shut").1 && !find("dark").1 && find("shut down").1);
        for query in ["empty the bin", "Empty bin", "empty  the recycle bin"] {
            assert_eq!(find(query), (vec![Action::EmptyBin], true), "{query}");
        }
        assert_eq!(find("timer"), (Vec::new(), false));
        assert_eq!(first("cancel"), Some(Action::CancelTimer));
        assert_eq!(first("stop the timer"), Some(Action::CancelTimer));
        for query in ["sl", "", "chrome", "leep"] {
            assert_eq!(first(query), None, "{query}");
        }
    }

    #[test]
    fn what_cant_be_taken_back_says_it_asks_first() {
        for (action, _) in PLAIN {
            let asks = matches!(
                action,
                Action::Restart | Action::ShutDown | Action::LogOut | Action::EmptyBin
            );
            assert_eq!(action.verb() == "Review", asks, "{action:?}");
            assert_eq!(action.note().starts_with("Confirm before"), asks);
            assert_eq!(action.title().ends_with('…'), asks);
        }
    }

    #[test]
    fn every_plain_action_has_a_name_of_its_own() {
        let mut titles: Vec<String> = PLAIN.iter().map(|(action, _)| action.title()).collect();
        assert!(titles.iter().all(|title| !title.is_empty()));
        titles.sort();
        titles.dedup();
        assert_eq!(titles.len(), PLAIN.len());
    }
}
