//! The order of the items at the menu bar's right, which the user changes by dragging them.
//! Each item has a key, and the order is a list of keys from right to left. Kept in
//! `%APPDATA%\Macbar\menubar.txt`, one key per line, with the apps' icons the user chose to
//! keep in the bar or to tuck behind the arrow.

use std::path::{Path, PathBuf};

/// The keys of the bar's own items that can be dragged, right to left as the bar has them
/// until told otherwise. The charges of Bluetooth devices come on top, see `add_own`.
const OWN: [&str; 13] = [
    "spotlight",
    "sound",
    "network",
    "battery",
    "menu_bar_focus",
    BLUETOOTH,
    "menu_bar_display",
    "menu_bar_mirroring",
    "menu_bar_timer",
    "language",
    "stats",
    "now_playing",
    TRAY_ARROW,
];
const BLUETOOTH: &str = "menu_bar_bluetooth";
pub const CHARGES: &str = "charges";
pub const TRAY_ARROW: &str = "tray_arrow";
/// The start of the key of an app's tray icon.
pub const TRAY: &str = "tray:";

/// The order the user gave the items, as it's kept. With no keys, the bar has its own order.
#[derive(Debug, Default, PartialEq)]
pub struct BarOrder {
    pub keys: Vec<String>,
    /// The apps' icons chosen to stay in the bar (true) or to go behind the arrow (false).
    pub chosen: Vec<(String, bool)>,
    /// The file was there but couldn't be read, so this list is empty and mustn't replace it.
    unreadable: bool,
}

impl BarOrder {
    pub fn load() -> Self {
        path().map_or_else(Self::default, |path| Self::read_from(&path))
    }

    fn read_from(path: &Path) -> Self {
        match crate::files::read(path) {
            crate::files::Read::Text(text) => Self {
                keys: parse(&text),
                chosen: parse_chosen(&text),
                unreadable: false,
            },
            crate::files::Read::Unreadable => Self {
                unreadable: true,
                ..Self::default()
            },
            crate::files::Read::Missing => Self::default(),
        }
    }

    pub fn save(&self) {
        if let Some(path) = path() {
            self.save_to(&path);
        }
    }

    /// Saves to `path`, unless the file there couldn't be read: that would lose what it holds.
    fn save_to(&self, path: &Path) {
        if self.unreadable {
            return;
        }
        let mut text =
            String::from("# Macbar's menu bar: its items at the right, right to left.\n");
        for key in &self.keys {
            text += &format!("{key}\n");
        }
        for (key, stays) in &self.chosen {
            text += &format!("{}{key}\n", if *stays { STAYS } else { TUCKED });
        }
        let _ = crate::files::write(path, &text);
    }
}

/// What the lines of chosen icons start with.
const STAYS: &str = "stays ";
const TUCKED: &str = "tucked ";
/// Explorer's own speaker and Bluetooth. They're there only once Macbar's are gone from the bar
/// and from Control Center (see `tray::doubles`), and wait behind the arrow then.
const EXPLORERS_SPEAKER: &str = "tray:explorer.exe:7820AE73-23E3-4229-82C1-E41CB67D5B9C";
const EXPLORERS_BLUETOOTH: &str = "tray:explorer.exe:6DA68F06-00F1-4E6E-8158-7F1FFD4F9DB9";

/// Whether the app's icon with this `key` stays in the bar, by what was `chosen`. One nothing
/// was chosen for does, unless the settings `tuck_all`.
pub fn stays(chosen: &[(String, bool)], key: &str, tuck_all: bool) -> bool {
    let choice = chosen.iter().find(|(k, _)| k == key);
    let tucked = tuck_all || [EXPLORERS_SPEAKER, EXPLORERS_BLUETOOTH].contains(&key);
    choice.map_or(!tucked, |&(_, stays)| stays)
}

/// `chosen` with the icon `key` to stay in the bar, or not. That it stays is left out where it
/// would anyway, so it still goes with the others once the settings `tuck_all`.
pub fn choose(chosen: &mut Vec<(String, bool)>, key: &str, stay: bool, tuck_all: bool) {
    chosen.retain(|(k, _)| k != key);
    if !stay || !stays(chosen, key, tuck_all) {
        chosen.push((key.to_owned(), stay));
    }
}

fn parse_chosen(text: &str) -> Vec<(String, bool)> {
    let mut chosen = Vec::new();
    for line in text.lines().map(str::trim) {
        // As if they were all tucked, so that none is left out.
        if let Some(key) = line.strip_prefix(STAYS) {
            choose(&mut chosen, key, true, true);
        } else if let Some(key) = line.strip_prefix(TUCKED) {
            choose(&mut chosen, key, false, true);
        }
    }
    chosen
}

fn path() -> Option<PathBuf> {
    // The tests keep off the user's own file.
    if cfg!(test) {
        return None;
    }
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("Macbar").join("menubar.txt"))
}

/// The keys in `text`, each once.
fn parse(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        let chosen = line.starts_with(STAYS) || line.starts_with(TUCKED);
        let key = !line.is_empty() && !line.starts_with('#') && !chosen;
        if key && place_of(&keys, line).is_none() {
            keys.push(line.to_owned());
        }
    }
    keys
}

fn place_of(order: &[String], key: &str) -> Option<usize> {
    order.iter().position(|k| k == key)
}

/// Adds those of `keys` that `order` doesn't have, each right after the one before it in
/// `keys`, or first if there's none before it.
fn complete(order: &mut Vec<String>, keys: &[&str]) {
    let mut next = 0;
    for &key in keys {
        let at = place_of(order, key).unwrap_or_else(|| {
            order.insert(next, key.to_owned());
            next
        });
        next = at + 1;
    }
}

/// Adds those of the bar's own items that `order` doesn't have.
fn add_own(order: &mut Vec<String>) {
    complete(order, &OWN);
    complete(order, &[BLUETOOTH, CHARGES]);
}

/// The user's `order` of the items with these `keys`, given as the bar has them by itself:
/// each one's place in `keys`, right to left. One that's new to `order` goes right after the
/// one before it in `keys`.
pub fn arrange(keys: &[&str], order: &[String]) -> Vec<usize> {
    let mut all = order.to_vec();
    complete(&mut all, keys);
    let mut places: Vec<usize> = (0..keys.len()).collect();
    places.sort_by_cached_key(|&i| place_of(&all, keys[i]));
    places
}

/// How many of the other items, given by their left and right edges, stay to the right of one
/// dragged to `x`: those whose middle the pointer hasn't passed.
pub fn place(others: impl Iterator<Item = (f32, f32)>, x: f32) -> usize {
    others
        .filter(|(left, right)| (left + right) / 2.0 > x)
        .count()
}

/// `order` after the item at place `from` of those showing, `shown` from right to left, was
/// dragged to place `to`. Items that aren't showing stay between the ones they were between,
/// but tray icons tucked behind the arrow go along with it.
pub fn moved(order: &[String], shown: &[&str], from: usize, to: usize) -> Vec<String> {
    let mut order = order.to_vec();
    complete(&mut order, shown);
    // The ones not showing get their places now, before one they follow is dragged away.
    add_own(&mut order);
    let key = shown[from];
    let start = place_of(&order, key).unwrap_or(0);
    let tucked = |k: &&String| k.starts_with(TRAY) && !shown.contains(&k.as_str());
    let with_it = match key {
        TRAY_ARROW => order[start + 1..].iter().take_while(tucked).count(),
        _ => 0,
    };
    let moving: Vec<String> = order.drain(start..=start + with_it).collect();
    let mut others = shown.iter().filter(|&&k| k != key);
    let at = to
        .checked_sub(1)
        .and_then(|before| place_of(&order, others.nth(before)?))
        .map_or(0, |before| before + 1);
    order.splice(at..at, moving);
    order
}

/// `keys` with those that are the same told apart, as the tray icons of an app that runs
/// twice are: the second one ends in `#2`.
pub fn distinct(keys: Vec<String>) -> Vec<String> {
    let numbered = |(i, key): (usize, &String)| match keys[..i].iter().filter(|k| *k == key).count()
    {
        0 => key.clone(),
        before => format!("{key}#{}", before + 1),
    };
    keys.iter().enumerate().map(numbered).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// What the bar shows, right to left, of `shown` in `order`.
    fn arranged<'a>(shown: &[&'a str], order: &[String]) -> Vec<&'a str> {
        let places = arrange(shown, order);
        places.into_iter().map(|i| shown[i]).collect()
    }

    #[test]
    fn with_no_order_of_the_users_the_bar_keeps_its_own() {
        assert_eq!(arrange(&["a", "b", "c"], &[]), [0, 1, 2]);
        assert!(arrange(&[], &[]).is_empty());
        assert!(arrange(&[], &keys(&["a"])).is_empty());
    }

    #[test]
    fn items_follow_the_users_order_and_missing_ones_leave_no_gap() {
        let order = keys(&["c", "gone", "a", "b"]);
        assert_eq!(arranged(&["a", "b", "c"], &order), ["c", "a", "b"]);
    }

    #[test]
    fn a_new_item_goes_right_after_the_one_before_it_or_first() {
        let order = keys(&["c", "a", "d"]);
        // b follows a, and e follows d, wherever those are now.
        assert_eq!(
            arranged(&["a", "b", "c", "d", "e"], &order),
            ["c", "a", "b", "d", "e"]
        );
        // Two new ones in a row stay together, and one with none before it comes first.
        assert_eq!(
            arranged(&["n", "a", "x", "y", "c"], &order),
            ["n", "c", "a", "x", "y"]
        );
    }

    #[test]
    fn a_dragged_item_ends_up_where_it_was_put() {
        let shown = ["sound", "battery", "language", "tray:a:1", "tray:b:1"];
        for from in 0..shown.len() {
            for to in 0..shown.len() {
                let mut wanted = shown.to_vec();
                let key = wanted.remove(from);
                wanted.insert(to, key);
                let order = moved(&[], &shown, from, to);
                assert_eq!(arranged(&shown, &order), wanted, "{from} to {to}");
                // And back again, from the order as it is now.
                let back = moved(&order, &wanted, to, from);
                assert_eq!(arranged(&shown, &back), shown, "{to} back to {from}");
            }
        }
    }

    #[test]
    fn items_that_are_not_showing_keep_their_places() {
        // The hidden ones stay behind when the one before them is dragged away.
        let order = keys(&["a", "hidden", "b", "c"]);
        let after = moved(&order, &["a", "b", "c"], 0, 2);
        let of_those: Vec<&String> = after.iter().filter(|k| order.contains(k)).collect();
        assert_eq!(of_those, ["hidden", "b", "c", "a"]);
        // The first time, what's playing isn't there yet; once it is, it comes where it
        // would have, not beside the language that was dragged off to the right.
        let order = moved(&[], &["sound", "battery", "language", "tray:a:1"], 2, 0);
        assert_eq!(
            arranged(
                &["sound", "battery", "language", "now_playing", "tray:a:1"],
                &order
            ),
            ["language", "sound", "battery", "now_playing", "tray:a:1"]
        );
    }

    #[test]
    fn the_charges_come_beside_bluetooth_once_it_shows() {
        // Without it they stand before the other extra items, and a drag leaves them there.
        let shown = ["battery", CHARGES, "menu_bar_focus", "language"];
        let order = moved(&[], &shown, 3, 0);
        assert_eq!(
            arranged(&shown, &order),
            ["language", "battery", CHARGES, "menu_bar_focus"]
        );
        let order = moved(&[], &["battery", BLUETOOTH, "language"], 2, 0);
        assert_eq!(
            arranged(&["battery", BLUETOOTH, CHARGES, "language"], &order),
            ["language", "battery", BLUETOOTH, CHARGES]
        );
    }

    #[test]
    fn tucked_tray_icons_go_with_the_arrow() {
        let open = ["sound", TRAY_ARROW, "tray:a:1", "tray:b:1"];
        // With them out, one is dragged past the other.
        let order = moved(&[], &open, 2, 3);
        assert_eq!(
            arranged(&open, &order),
            ["sound", TRAY_ARROW, "tray:b:1", "tray:a:1"]
        );
        // Tucked away, they follow the arrow, as they were.
        let order = moved(&order, &["sound", TRAY_ARROW], 1, 0);
        assert_eq!(
            arranged(&open, &order),
            [TRAY_ARROW, "tray:b:1", "tray:a:1", "sound"]
        );
        // While they're out the arrow is dragged on its own.
        let order = moved(&[], &open, 1, 3);
        assert_eq!(
            arranged(&open, &order),
            ["sound", "tray:a:1", "tray:b:1", TRAY_ARROW]
        );
    }

    #[test]
    fn a_dragged_item_changes_places_at_the_middle_of_its_neighbour_and_stays_there() {
        // Right to left: the widths of the others, and of the one being dragged.
        let (widths, dragged) = ([40.0, 200.0, 30.0], 24.0);
        // The others' edges, right to left from 500, with the dragged one at `at` among them.
        let edges = |at: usize| {
            let mut right = 500.0;
            let mut edges = Vec::new();
            for (i, width) in widths.into_iter().enumerate() {
                right -= if i == at { dragged } else { 0.0 };
                edges.push((right - width, right));
                right -= width;
            }
            edges
        };
        // At the far left; the last one's middle is at 245.
        assert_eq!(place(edges(3).into_iter(), 244.0), 3);
        assert_eq!(place(edges(3).into_iter(), 246.0), 2);
        assert_eq!(place(edges(3).into_iter(), 1000.0), 0);
        assert_eq!(place(edges(0).into_iter(), -50.0), 3);
        // Wherever the pointer is, one step settles it: it never swaps to and fro.
        for x in 150..550 {
            for start in 0..=widths.len() {
                let to = place(edges(start).into_iter(), x as f32);
                assert_eq!(place(edges(to).into_iter(), x as f32), to, "{start} at {x}");
            }
        }
    }

    #[test]
    fn icons_with_the_same_key_are_told_apart() {
        assert_eq!(
            distinct(keys(&["a", "b", "a", "a"])),
            ["a", "b", "a#2", "a#3"]
        );
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("macbar-bar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_order_reads_back_as_it_was_saved() {
        let dir = folder("order");
        let file = dir.join("menubar.txt");
        assert_eq!(BarOrder::read_from(&file), BarOrder::default());
        let order = BarOrder {
            chosen: vec![("tray:x.exe:1".to_owned(), false)],
            keys: keys(&["sound", "tray:my app.exe:1", "spotlight"]),
            unreadable: false,
        };
        order.save_to(&file);
        assert_eq!(BarOrder::read_from(&file), order);
        std::fs::remove_dir_all(dir).unwrap();
        // Blank lines and repeats, as from a file changed by hand.
        assert_eq!(parse("# x\n\na\r\n b \na\n"), ["a", "b"]);
        assert_eq!(parse("a\ntucked tray:x.exe:1\nstays b"), ["a"]);
    }

    #[test]
    fn icons_stay_unless_they_were_tucked_and_the_last_choice_counts() {
        let mut chosen = parse_chosen("tray:a.exe:1\ntucked tray:b.exe:2\nstays tray:b.exe:2");
        assert_eq!(chosen.len(), 1);
        let kept = |chosen: &[(String, bool)], key| stays(chosen, key, false);
        assert!(kept(&chosen, "tray:a.exe:1") && kept(&chosen, "tray:b.exe:2"));
        choose(&mut chosen, "tray:a.exe:1", false, false);
        assert!(!kept(&chosen, "tray:a.exe:1") && kept(&chosen, "tray:b.exe:2"));
        // Explorer's own are tucked, until the user wants them in the bar.
        for key in [EXPLORERS_SPEAKER, EXPLORERS_BLUETOOTH] {
            assert!(!kept(&chosen, key));
            choose(&mut chosen, key, true, false);
            assert!(kept(&chosen, key));
        }
    }

    #[test]
    fn an_old_file_that_names_icons_now_left_out_still_reads() {
        let text = format!(
            "sound\n{EXPLORERS_SPEAKER}\n{EXPLORERS_BLUETOOTH}\ntray:a.exe:1\nlanguage\n\
             stays {EXPLORERS_SPEAKER}\ntucked {EXPLORERS_BLUETOOTH}\n"
        );
        let (order, chosen) = (parse(&text), parse_chosen(&text));
        assert_eq!((order.len(), chosen.len()), (5, 2));
        // Those left out leave no gap, and a drag keeps their places for when they're back.
        let shown = ["sound", "language", "tray:a.exe:1"];
        let now = ["sound", "tray:a.exe:1", "language"];
        assert_eq!(arranged(&shown, &order), now);
        let after = moved(&order, &now, 2, 0);
        assert_eq!(
            arranged(&shown, &after),
            ["language", "sound", "tray:a.exe:1"]
        );
        assert!(after.iter().any(|key| key == EXPLORERS_BLUETOOTH));
    }

    #[test]
    fn a_choice_counts_whether_or_not_the_rest_are_tucked() {
        for tuck_all in [false, true] {
            for key in ["tray:a.exe:1", "tray:a.exe:1#2", EXPLORERS_SPEAKER] {
                let mut chosen = Vec::new();
                for stay in [false, true, true, false, false, true] {
                    choose(&mut chosen, key, stay, tuck_all);
                    assert_eq!(stays(&chosen, key, tuck_all), stay);
                    assert_eq!(stays(&chosen, "tray:b.exe:1", tuck_all), !tuck_all);
                    assert!(chosen.len() <= 1);
                }
            }
        }
        // Unchecked and checked again, an icon still goes with the rest once all are tucked;
        // checked then, it stays, and unchecked then, it's tucked without the rest too.
        let mut chosen = Vec::new();
        choose(&mut chosen, "a", false, false);
        choose(&mut chosen, "a", true, false);
        assert!(!stays(&chosen, "a", true));
        choose(&mut chosen, "a", true, true);
        assert!(stays(&chosen, "a", true) && stays(&chosen, "a", false));
        choose(&mut chosen, "a", false, true);
        assert!(!stays(&chosen, "a", true) && !stays(&chosen, "a", false));
    }

    #[test]
    fn choices_are_kept_without_an_order_and_through_a_damaged_file() {
        let dir = folder("choices");
        let file = dir.join("menubar.txt");
        let mut order = BarOrder::default();
        choose(&mut order.chosen, "tray:my app.exe:1#2", false, false);
        choose(&mut order.chosen, "tray:b.exe:1", true, true);
        order.save_to(&file);
        assert_eq!(BarOrder::read_from(&file), order);

        // Zeros, bytes that are no text, and a last line cut short: the whole lines count.
        let mut bytes = vec![0; 40];
        bytes.extend(b"\n\xff\xfe\x81\ntucked \nstays\nsound\ntucked tray:a.exe:1\r\n");
        bytes.extend(b"stays tray:b.exe:1\ntucked tray:c.ex");
        std::fs::write(&file, bytes).unwrap();
        let read = BarOrder::read_from(&file);
        assert!(!stays(&read.chosen, "tray:a.exe:1", false));
        assert!(stays(&read.chosen, "tray:b.exe:1", true));
        assert!(stays(&read.chosen, "tray:c.exe:1", false));
        let bar = ["spotlight", "sound", "tray:a.exe:1", "tray:b.exe:1"];
        let mut shown = arranged(&bar, &read.keys);
        shown.sort_unstable();
        assert_eq!(
            shown,
            ["sound", "spotlight", "tray:a.exe:1", "tray:b.exe:1"]
        );
        // What was read is what a save writes back.
        read.save_to(&file);
        assert_eq!(BarOrder::read_from(&file), read);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_order_that_could_not_be_read_does_not_save_over_the_file() {
        let dir = folder("unreadable");
        let file = dir.join("menubar.txt");
        // A folder in the file's place: it is there and can't be read.
        std::fs::create_dir(&file).unwrap();
        let mut order = BarOrder::read_from(&file);
        assert!(order.unreadable && order.keys.is_empty());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, "kept\n").unwrap();
        order.keys = keys(&["a"]);
        // A choice still counts until Macbar is closed.
        choose(&mut order.chosen, "tray:a.exe:1", false, false);
        assert!(!stays(&order.chosen, "tray:a.exe:1", false));
        order.save_to(&file);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
