//! Loads many apps' icons in a short-lived copy of Macbar (`macbar.exe --icons <sizes>`), so
//! the memory Windows' shell keeps for them is given back when it ends. Asked for an icon
//! bigger than 48 pixels, the shell keeps a 256-pixel copy of each in a cache of the process
//! that asked, for as long as that process lives: for every app in Apps, some 30 MB.
//!
//! The helper reads one address per line (see [`Address`]), then answers each in turn, once for
//! each size: its line's number, width and height (little-endian u32s), then the picture's
//! pixels, premultiplied RGBA. A width of 0 means it has no icon.

use std::io::{BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};

use tiny_skia::{IntSize, Pixmap};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromIDList, SHCreateItemFromParsingName};
use windows::core::HSTRING;

const FLAG: &str = "--icons";
/// No console window for the helper.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The most pixels across an answer can claim, so a broken one can't ask for gigabytes.
const LARGEST: u32 = 1024;

/// Which icon is wanted: the shell's name for the item, or its ID list as a taskbar pin has it,
/// and whether on a tile, as apps have, or as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Address(String);

/// How a line starts whose icon is wanted as it is, and one with an ID list, in hexadecimal.
const PLAIN: &str = "=";
const LIST: &str = "::pidl:";

impl Address {
    pub fn name(name: &str) -> Self {
        Self(name.to_owned())
    }

    pub fn id_list(bytes: &[u8]) -> Self {
        Self(bytes.iter().fold(LIST.to_owned(), |mut text, byte| {
            text += &format!("{byte:02x}");
            text
        }))
    }

    /// The same without a tile.
    pub fn plain(self) -> Self {
        Self(PLAIN.to_owned() + &self.0)
    }

    /// The bytes of the ID list in `text`; None if it isn't one that ends as it has to.
    fn bytes(text: &str) -> Option<Vec<u8>> {
        let digits = text.strip_prefix(LIST)?;
        let pair = |i: usize| u8::from_str_radix(digits.get(i..i + 2)?, 16).ok();
        let bytes = (0..digits.len()).step_by(2).map(pair);
        let bytes = bytes.collect::<Option<Vec<u8>>>()?;
        // Without its closing zeros Windows would read on past its end.
        bytes.ends_with(&[0, 0]).then_some(bytes)
    }

    fn item(text: &str) -> Option<IShellItem> {
        if let Some(bytes) = Self::bytes(text) {
            return unsafe { SHCreateItemFromIDList(bytes.as_ptr().cast::<ITEMIDLIST>()) }.ok();
        }
        // An empty name would mean the desktop.
        if text.is_empty() || text.starts_with(LIST) {
            return None;
        }
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(text), None) }.ok()
    }
}

/// The icon sizes this copy of Macbar was started to load, if it's a helper.
pub fn requested() -> Option<Vec<u32>> {
    let mut arguments = std::env::args().skip_while(|a| a != FLAG);
    arguments.next()?;
    let sizes = arguments.next()?;
    sizes.split(',').map(|size| size.parse().ok()).collect()
}

/// The helper's work: the icon of every address on standard input, at each of `sizes`.
pub fn run(sizes: &[u32]) {
    // Some icons come from shell extensions that only work in a single-threaded apartment.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return;
    }
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for (i, line) in input.lines().enumerate() {
        let (plain, address) = match line.strip_prefix(PLAIN) {
            Some(address) => (true, address),
            None => (false, line),
        };
        let item = Address::item(address);
        for icon in pictures(item.as_ref(), sizes, plain) {
            let (w, h) = icon.as_ref().map_or((0, 0), |p| (p.width(), p.height()));
            let mut answer = Vec::with_capacity(12);
            for n in [i as u32, w, h] {
                answer.extend_from_slice(&n.to_le_bytes());
            }
            let sent = out
                .write_all(&answer)
                .and_then(|()| out.write_all(icon.as_ref().map_or(&[][..], |p| p.data())))
                .and_then(|()| out.flush());
            if sent.is_err() {
                return;
            }
        }
    }
}

/// The icon of `item` at each of `sizes`: on a tile, or as it is if it's to be `plain` or no
/// tile can be made of it. All of them alike.
pub fn pictures(item: Option<&IShellItem>, sizes: &[u32], plain: bool) -> Vec<Option<Pixmap>> {
    let Some(item) = item else {
        return sizes.iter().map(|_| None).collect();
    };
    if !plain {
        let tiles = crate::app_tile::load(item, sizes);
        if tiles.iter().all(Option::is_some) {
            return tiles;
        }
    }
    let load = |&size: &u32| crate::icons::load(item, size);
    sizes.iter().map(load).collect()
}

/// A helper at work on a list of names, its answers read as they come.
pub struct Loader {
    child: Child,
    answers: BufReader<ChildStdout>,
}

/// Starts a helper loading the icons at `addresses`, each at all of `sizes`. None if it can't
/// start.
pub fn spawn(sizes: &[u32], addresses: &[Address]) -> Option<Loader> {
    let exe = std::env::current_exe().ok()?;
    let sizes: Vec<String> = sizes.iter().map(u32::to_string).collect();
    let mut child = Command::new(exe)
        .arg(FLAG)
        .arg(sizes.join(","))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let list: Vec<&str> = addresses.iter().map(|a| a.0.as_str()).collect();
    let list = list.join("\n");
    // From a thread of its own, so a long list can't fill the pipe while nobody reads.
    std::thread::spawn(move || {
        let _ = input.write_all(list.as_bytes());
    });
    let answers = BufReader::new(child.stdout.take()?);
    Some(Loader { child, answers })
}

/// The one icon at `address`, `size` pixels big, waiting for it.
pub fn one(size: u32, address: Address) -> Option<Pixmap> {
    spawn(&[size], &[address])?.next()?.1
}

impl Loader {
    /// The next answer: which address it's for, by its place in the list, and its icon if it
    /// has one; each comes once for every size, in their order. None once the helper is done, or
    /// if it stopped.
    pub fn next(&mut self) -> Option<(usize, Option<Pixmap>)> {
        let mut head = [0u8; 12];
        self.answers.read_exact(&mut head).ok()?;
        let n = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap_or_default());
        let (index, w, h) = (n(0) as usize, n(4), n(8));
        if w == 0 || h == 0 {
            return Some((index, None));
        }
        if w > LARGEST || h > LARGEST {
            return None;
        }
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        self.answers.read_exact(&mut pixels).ok()?;
        Some((index, Pixmap::from_vec(pixels, IntSize::from_wh(w, h)?)))
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // Done or not, it goes, and is waited for so it leaves nothing behind.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_list_goes_to_the_helper_and_back_whole() {
        let list = [20, 0, 31, 80, 0xAB, 0xFF, 0, 0];
        let address = Address::id_list(&list);
        assert_eq!(Address::bytes(&address.0).unwrap(), list);
        // Cut short, it would have Windows read past its end.
        assert_eq!(Address::bytes(&address.0[..address.0.len() - 2]), None);
        assert_eq!(Address::bytes(&address.0[..address.0.len() - 1]), None);
        assert_eq!(Address::bytes("::pidl:zz00"), None);
        assert_eq!(Address::bytes(r"C:\Windows\notepad.exe"), None);
        assert_eq!(Address::bytes("::pidl:αβ"), None);
    }

    #[test]
    fn a_plain_icon_says_so_in_its_line() {
        let folder = Address::name(r"C:\Users").plain();
        assert_eq!(folder.0.strip_prefix(PLAIN), Some(r"C:\Users"));
        assert!(Address::item("").is_none() && Address::item("::pidl:00").is_none());
    }
}
