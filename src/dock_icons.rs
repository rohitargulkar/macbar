//! The Dock's icons that come from Windows' shell. The helper makes them (see `icon_helper`),
//! in the background once the Dock is there, and a file keeps them for the next start (see
//! `icon_store`): so the shell's own large pictures never stay in the Dock's memory, which
//! would grow by a quarter of a megabyte with every app that's ever opened.

use std::sync::Mutex;
use std::time::Duration;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::icon_helper::{self, Address};
use crate::icon_store::{self, Icons};

/// The file's name, and how old it may get before every icon is looked at again: apps change
/// theirs now and then.
const NAME: &str = "dock";
const OLD: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// An icon that's wanted: the key it goes by, and where it's from.
#[derive(Clone)]
pub struct Wanted {
    pub key: String,
    pub address: Address,
}

/// An icon at the Dock's two sizes; None if the shell has none, or the helper didn't get to it.
pub type Pair = Option<[Pixmap; 2]>;

/// The icons made since they were last taken.
static COME: Mutex<Vec<(String, Pair)>> = Mutex::new(Vec::new());

/// The icons kept from last time, if they're `sizes` big.
pub fn kept(sizes: [u32; 2]) -> Icons {
    icon_store::read(NAME, &sizes)
}

/// Whether those are old enough for a new look at every icon.
pub fn are_old() -> bool {
    icon_store::age(NAME).is_some_and(|age| age > OLD)
}

/// Keeps `icons` for the next start.
pub fn keep<'a>(sizes: [u32; 2], icons: impl IntoIterator<Item = (&'a str, [&'a Pixmap; 2])>) {
    let icons = icons.into_iter().map(|(key, pair)| (key, pair.to_vec()));
    icon_store::write(NAME, &sizes, icons);
}

/// Makes the icons `wanted`, waiting for them.
pub fn load(sizes: [u32; 2], wanted: &[Wanted]) -> Vec<Pair> {
    let mut found: Vec<Vec<Option<Pixmap>>> = wanted.iter().map(|_| Vec::new()).collect();
    let addresses: Vec<Address> = wanted.iter().map(|w| w.address.clone()).collect();
    if let Some(mut loader) = icon_helper::spawn(&sizes, &addresses) {
        while let Some((i, icon)) = loader.next() {
            let Some(pictures) = found.get_mut(i) else {
                break;
            };
            pictures.push(icon);
        }
    }
    found.into_iter().map(pair).collect()
}

/// Both sizes of one icon, if the helper gave both.
fn pair(pictures: Vec<Option<Pixmap>>) -> Pair {
    let [small, large] = <[Option<Pixmap>; 2]>::try_from(pictures).ok()?;
    Some([small?, large?])
}

/// Makes the icons `wanted` on a thread of its own, and posts `message` to `notify` once they
/// can be taken. That always comes, with or without icons.
pub fn ask(sizes: [u32; 2], wanted: Vec<Wanted>, notify: HWND, message: u32) {
    let notify = notify.0 as isize;
    std::thread::spawn(move || {
        let made = load(sizes, &wanted);
        let made = wanted.into_iter().map(|w| w.key).zip(made);
        COME.lock().unwrap_or_else(|e| e.into_inner()).extend(made);
        unsafe {
            let _ = PostMessageW(Some(HWND(notify as _)), message, WPARAM(0), LPARAM(0));
        }
    });
}

/// The icons that have come since, each with its key.
pub fn take() -> Vec<(String, Pair)> {
    std::mem::take(&mut *COME.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_counts_only_with_both_its_sizes() {
        let picture = |size| Pixmap::new(size, size);
        assert!(pair(vec![picture(5), picture(9)]).is_some());
        assert!(pair(vec![picture(5), None]).is_none());
        assert!(pair(vec![picture(5)]).is_none());
        assert!(pair(Vec::new()).is_none());
    }
}
