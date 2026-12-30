//! Clipboard history for Spotlight (Ctrl+4, as Cmd+4 on macOS Tahoe): the text, pictures and
//! files copied lately, newest first. Kept in memory only, so it's gone when Macbar quits, and
//! never anything an app marks as private: password managers flag what they copy so clipboard
//! history and cloud clipboard leave it alone, and so does this. Pictures are kept packed, and
//! the oldest go when they take up too much.

use std::cell::Cell;
use std::sync::{Arc, Mutex, MutexGuard};

use tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Shell::HDROP;
use windows::core::w;

/// How many copies are kept.
pub const MAX: usize = 50;
/// How many bytes the pictures among them may take in all, packed.
const PICTURES_MOST: usize = 6 << 20;
/// Longer text is cut to this many characters.
const LONGEST: usize = 10_000;
/// A picture with more pixels than this, a 4K screen's, isn't kept: packing a photo takes a
/// second and 200 MB.
const MOST_PIXELS: usize = 9_000_000;
/// How long a picture waits before it's packed. Apps often tell of one copy several times.
const SETTLED: std::time::Duration = std::time::Duration::from_millis(120);
/// The longest side of a picture's small copy, for the list.
const SMALL: u32 = 72;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

/// Something copied.
#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Text(Arc<str>),
    Picture(Arc<Picture>),
    /// The paths of files and folders.
    Files(Arc<Vec<String>>),
}

pub struct Picture {
    /// Packed as a PNG.
    png: Vec<u8>,
    width: u32,
    height: u32,
    /// A small copy, for the list.
    pub small: Pixmap,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        (self.width, self.height) == (other.width, other.height) && self.png == other.png
    }
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Picture {} x {}", self.width, self.height)
    }
}

impl Clip {
    /// What the list calls it: a text's first line that says something, or the files' names.
    pub fn title(&self) -> String {
        match self {
            Clip::Text(text) => {
                let first = text.lines().find(|line| !line.trim().is_empty());
                first.unwrap_or("").trim().chars().take(200).collect()
            }
            Clip::Picture(_) => "Picture".to_owned(),
            Clip::Files(paths) => {
                let names: Vec<&str> = paths.iter().map(|path| name_of(path)).take(9).collect();
                names.join(", ")
            }
        }
    }

    /// The word beside that: how much there is of it.
    pub fn detail(&self) -> String {
        match self {
            Clip::Text(text) => match text.lines().count() {
                0 | 1 => String::new(),
                lines => format!("{lines} lines"),
            },
            Clip::Picture(p) => format!("{} × {}", p.width, p.height),
            Clip::Files(paths) if paths.len() == 1 => "File".to_owned(),
            Clip::Files(paths) => format!("{} files", paths.len()),
        }
    }

    fn has(&self, query: &str) -> bool {
        match self {
            Clip::Text(text) => text.to_lowercase().contains(query),
            Clip::Files(paths) => paths
                .iter()
                .any(|path| name_of(path).to_lowercase().contains(query)),
            Clip::Picture(_) => ["picture", "image", "photo", "screenshot"]
                .iter()
                .any(|word| word.starts_with(query)),
        }
    }

    /// How many bytes it takes up for being a picture.
    fn weight(&self) -> usize {
        match self {
            Clip::Picture(picture) => picture.png.len() + picture.small.data().len(),
            _ => 0,
        }
    }
}

fn name_of(path: &str) -> &str {
    let name = path.trim_end_matches('\\').rsplit('\\').next();
    name.filter(|name| !name.is_empty()).unwrap_or(path)
}

static HISTORY: Mutex<Vec<Clip>> = Mutex::new(Vec::new());

thread_local! {
    static LISTENING: Cell<Option<HWND>> = const { Cell::new(None) };
    /// The clipboard's own count of its changes when Macbar last filled it, so that isn't
    /// taken for a new copy.
    static OWN: Cell<u32> = const { Cell::new(0) };
}

fn all() -> MutexGuard<'static, Vec<Clip>> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts or stops noting what's copied, `hwnd` getting `WM_CLIPBOARDUPDATE` for each copy.
/// Stopping forgets the history.
pub fn set_on(hwnd: HWND, on: bool) {
    match (on, LISTENING.get()) {
        (true, None) => {
            if unsafe { AddClipboardFormatListener(hwnd) }.is_ok() {
                LISTENING.set(Some(hwnd));
            }
        }
        (false, Some(listening)) => {
            unsafe {
                let _ = RemoveClipboardFormatListener(listening);
            }
            LISTENING.set(None);
            *all() = Vec::new();
        }
        _ => {}
    }
}

/// Puts `text` on the clipboard, for the user to paste. Whether it got there.
pub fn set_text(hwnd: HWND, text: &str) -> bool {
    fill(hwnd, &[(CF_UNICODETEXT, text_bytes(text))])
}

/// Puts `clip` on the clipboard again, and first in the history. Whether it got there.
pub fn put(hwnd: HWND, clip: &Clip) -> bool {
    let formats = match clip {
        Clip::Text(text) => vec![(CF_UNICODETEXT, text_bytes(text))],
        Clip::Files(paths) => vec![(CF_HDROP, files_bytes(paths))],
        Clip::Picture(picture) => {
            let Ok(pixels) = Pixmap::decode_png(&picture.png) else {
                return false;
            };
            // Apps that know what's see-through take the second.
            let png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
            vec![(CF_DIB, dib_bytes(&pixels)), (png, picture.png.clone())]
        }
    };
    let placed = fill(hwnd, &formats);
    if placed {
        OWN.set(unsafe { GetClipboardSequenceNumber() });
        add(clip.clone());
    }
    placed
}

/// Empties the clipboard and puts `formats` there, each a format's number and its bytes.
/// Whether the first got there.
fn fill(hwnd: HWND, formats: &[(u32, Vec<u8>)]) -> bool {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let place = |(format, bytes): &(u32, Vec<u8>)| {
            let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
                return false;
            };
            let target = GlobalLock(memory).cast::<u8>();
            if target.is_null() || *format == 0 {
                return false;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(*format, Some(HANDLE(memory.0))).is_ok()
        };
        let placed: Vec<bool> = formats.iter().map(place).collect();
        let _ = CloseClipboard();
        placed.first() == Some(&true)
    }
}

fn text_bytes(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain(Some(0));
    units.flat_map(u16::to_le_bytes).collect()
}

/// `paths` as Windows' DROPFILES has them: where they start, a point and two switches, the
/// second for UTF-16, then each path with a zero after it and one more at the end.
fn files_bytes(paths: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for n in [20u32, 0, 0, 0, 1] {
        bytes.extend(n.to_le_bytes());
    }
    for path in paths {
        bytes.extend(text_bytes(path));
    }
    bytes.extend([0, 0]);
    bytes
}

/// `picture` as a device-independent bitmap: a header, then its rows from the last up, each
/// pixel blue, green, red and nothing, over white where it's see-through.
fn dib_bytes(picture: &Pixmap) -> Vec<u8> {
    let (width, height) = (picture.width(), picture.height());
    let mut bytes = Vec::with_capacity(40 + picture.data().len());
    for n in [40, width, height, 1 | 32 << 16, 0, width * height * 4] {
        bytes.extend(n.to_le_bytes());
    }
    bytes.extend([0; 16]);
    for row in picture.data().chunks_exact(width as usize * 4).rev() {
        for px in row.chunks_exact(4) {
            let clear = 255 - px[3];
            bytes.extend([px[2] + clear, px[1] + clear, px[0] + clear, 0]);
        }
    }
    bytes
}

/// The picture in the device-independent bitmap `bytes`; None for a kind that's hardly ever
/// copied, with few colours or packed.
fn picture_of(bytes: &[u8]) -> Option<Pixmap> {
    let n = |at: usize| {
        let four = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(four))
    };
    let (header, width, height) = (n(0)? as usize, n(4)? as i32, n(8)? as i32);
    let depth = n(12)? >> 16;
    let (packing, colours) = (n(16)?, n(32)? as usize);
    let (wide, tall) = (usize::try_from(width).ok()?, height.unsigned_abs() as usize);
    if header < 40 || wide == 0 || tall == 0 || wide.checked_mul(tall)? > MOST_PIXELS {
        return None;
    }
    // Three masks say where the colours are; only the usual places are read.
    let masks = match (packing, header) {
        (0, _) => 0,
        (3, 40) if [n(40)?, n(44)?, n(48)?] == [0xFF_0000, 0xFF00, 0xFF] => 12,
        (3, _) if [n(40)?, n(44)?, n(48)?] == [0xFF_0000, 0xFF00, 0xFF] => 0,
        _ => return None,
    };
    let each = match depth {
        32 => 4,
        24 => 3,
        _ => return None,
    };
    // Rows are filled up to four bytes.
    let row = (wide * each).next_multiple_of(4);
    let start = header.checked_add(masks + colours.checked_mul(4)?)?;
    let rows = bytes.get(start..start.checked_add(row * tall)?)?;
    let mut data = Vec::with_capacity(wide * tall * 4);
    for y in 0..tall {
        // Upside down, unless the height is given as below nothing.
        let y = if height > 0 { tall - 1 - y } else { y };
        for px in rows[y * row..][..wide * each].chunks_exact(each) {
            // How see-through it is isn't to be relied on here.
            data.extend([px[2], px[1], px[0], 255]);
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(wide as u32, tall as u32)?)
}

/// `pixels` packed, unless `png` is it already, with its small copy.
fn pack(pixels: &Pixmap, png: Option<Vec<u8>>) -> Option<Picture> {
    let (width, height) = (pixels.width(), pixels.height());
    let shrink = (SMALL as f32 / width.max(height) as f32).min(1.0);
    let side = |long: u32| ((long as f32 * shrink).round() as u32).max(1);
    let small = crate::render::shrink(pixels, side(width), side(height))?;
    Some(Picture {
        png: match png {
            Some(png) => png,
            None => pixels.encode_png().ok()?,
        },
        width,
        height,
        small,
    })
}

/// `pixels` as if copied, for pictures of the list.
#[cfg(test)]
pub fn picture(pixels: &Pixmap) -> Clip {
    Clip::Picture(Arc::new(pack(pixels, None).unwrap()))
}

/// Whether the history is being kept.
pub fn on() -> bool {
    LISTENING.get().is_some()
}

/// The copies, newest first.
pub fn history() -> Vec<Clip> {
    all().clone()
}

/// Forgets the copies that `goes` is true of.
pub fn forget(goes: impl Fn(&Clip) -> bool) {
    all().retain(|clip| !goes(clip));
}

/// Whether what was read as the clipboard's change `number` is still on it after a moment.
/// Waits, so not for the main thread.
fn settled(number: u32) -> bool {
    std::thread::sleep(SETTLED);
    number == unsafe { GetClipboardSequenceNumber() }
}

/// Something was copied: notes it unless it's private.
pub fn changed(hwnd: HWND) {
    if !on() || unsafe { GetClipboardSequenceNumber() } == OWN.get() {
        return;
    }
    let number = unsafe { GetClipboardSequenceNumber() };
    match read(hwnd) {
        Some(Read::Whole(clip)) => add(clip),
        // Packing a big picture takes a tenth of a second or more.
        Some(Read::Bitmap(bytes)) => {
            std::thread::spawn(move || {
                if !settled(number) {
                    return;
                }
                let picture = picture_of(&bytes);
                drop(bytes);
                if let Some(picture) = picture.and_then(|p| pack(&p, None)) {
                    add(Clip::Picture(Arc::new(picture)));
                }
            });
        }
        Some(Read::Png(png)) => {
            std::thread::spawn(move || {
                // A small file can hold a huge picture: its size is looked at first.
                let side = |at: usize| {
                    let four = png.get(at..at + 4)?.try_into().ok()?;
                    Some(u32::from_be_bytes(four) as usize)
                };
                let pixels = side(16).zip(side(20));
                let small = pixels.is_some_and(|(w, h)| w.saturating_mul(h) <= MOST_PIXELS);
                if !small || !settled(number) {
                    return;
                }
                let pixels = Pixmap::decode_png(&png).ok();
                if let Some(picture) = pixels.and_then(|p| pack(&p, Some(png))) {
                    add(Clip::Picture(Arc::new(picture)));
                }
            });
        }
        None => {}
    }
}

fn add(clip: Clip) {
    let mut history = all();
    add_to(&mut history, clip);
}

fn add_to(history: &mut Vec<Clip>, clip: Clip) {
    history.retain(|other| *other != clip);
    history.insert(0, clip);
    history.truncate(MAX);
    // The newest stays, however big it is.
    let mut weight = 0;
    let mut first = true;
    history.retain(|clip| {
        weight += clip.weight();
        std::mem::take(&mut first) || clip.weight() == 0 || weight <= PICTURES_MOST
    });
}

/// What the clipboard has.
enum Read {
    Whole(Clip),
    /// The bytes of a device-independent bitmap, and of a PNG.
    Bitmap(Vec<u8>),
    Png(Vec<u8>),
}

/// The bytes of the clipboard's `format`, no more than `most`. Call it with the clipboard open.
unsafe fn bytes_of(format: u32, most: usize) -> Option<Vec<u8>> {
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(memory).cast::<u8>();
        if start.is_null() {
            return None;
        }
        let size = GlobalSize(memory);
        let bytes = (size <= most).then(|| std::slice::from_raw_parts(start, size).to_vec());
        let _ = GlobalUnlock(memory);
        bytes
    }
}

/// What was copied, unless an app asked for it to stay out of history.
fn read(hwnd: HWND) -> Option<Read> {
    unsafe {
        let exclude = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        let ignore = RegisterClipboardFormatW(w!("Clipboard Viewer Ignore"));
        let can_include = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        let png = RegisterClipboardFormatW(w!("PNG"));
        let has = |format: u32| format != 0 && IsClipboardFormatAvailable(format).is_ok();
        if has(exclude) || has(ignore) {
            return None;
        }
        if ![CF_HDROP, CF_UNICODETEXT, png, CF_DIB].into_iter().any(has) {
            return None;
        }
        // Another app may hold the clipboard for a moment; this copy is then missed.
        OpenClipboard(Some(hwnd)).ok()?;
        let allowed = !has(can_include)
            || bytes_of(can_include, 64)
                .is_none_or(|bytes| bytes.len() < 4 || bytes[..4].iter().any(|&byte| byte != 0));
        let found = allowed.then(|| {
            if has(CF_HDROP) {
                return files().map(|paths| Read::Whole(Clip::Files(Arc::new(paths))));
            }
            // A table copied from Excel is text and a picture of it: the text is what's meant.
            if has(CF_UNICODETEXT) {
                let bytes = bytes_of(CF_UNICODETEXT, usize::MAX)?;
                let text = text_of(&bytes)?;
                return Some(Read::Whole(Clip::Text(text.into())));
            }
            if has(png)
                && let Some(bytes) = bytes_of(png, PICTURES_MOST)
            {
                return Some(Read::Png(bytes));
            }
            bytes_of(CF_DIB, MOST_PIXELS * 4 + 1024).map(Read::Bitmap)
        });
        let _ = CloseClipboard();
        found.flatten()
    }
}

/// The text in `bytes`, UTF-16 up to a zero; None if there's nothing to read in it.
fn text_of(bytes: &[u8]) -> Option<String> {
    let units = bytes
        .chunks_exact(2)
        .map(|two| u16::from_le_bytes([two[0], two[1]]))
        .take_while(|&unit| unit != 0);
    // Each character is one unit or two.
    let units: Vec<u16> = units.take(2 * LONGEST).collect();
    let text: String = String::from_utf16_lossy(&units)
        .chars()
        .take(LONGEST)
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

/// The paths of the files copied. Call it with the clipboard open.
unsafe fn files() -> Option<Vec<String>> {
    let drop = HDROP(unsafe { GetClipboardData(CF_HDROP) }.ok()?.0);
    let paths = crate::drop::paths(drop);
    (!paths.is_empty()).then_some(paths)
}

/// The copies that go with `query`, any case, newest first.
pub fn find(history: &[Clip], query: &str) -> Vec<Clip> {
    let query = query.trim().to_lowercase();
    history
        .iter()
        .filter(|clip| query.is_empty() || clip.has(&query))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Color;

    fn text(text: &str) -> Clip {
        Clip::Text(text.into())
    }

    fn picture(width: u32, height: u32, shade: u8) -> Clip {
        let mut pixels = Pixmap::new(width, height).unwrap();
        pixels.fill(Color::from_rgba8(shade, 100, 30, 255));
        super::picture(&pixels)
    }

    #[test]
    fn newest_comes_first_and_repeats_move_up() {
        let mut history = Vec::new();
        for clip in [text("one"), text("two"), text("one")] {
            add_to(&mut history, clip);
        }
        assert_eq!(history, [text("one"), text("two")]);
        for i in 0..MAX + 5 {
            add_to(&mut history, text(&i.to_string()));
        }
        assert_eq!(history.len(), MAX);
    }

    #[test]
    fn the_oldest_pictures_go_when_they_take_too_much() {
        let heavy = |shade: u8| {
            let Clip::Picture(light) = picture(40, 40, shade) else {
                unreachable!()
            };
            let mut png = light.png.clone();
            png.resize(5 << 19, shade);
            Clip::Picture(Arc::new(Picture {
                png,
                width: 40,
                height: 40,
                small: light.small.clone(),
            }))
        };
        let mut history = Vec::new();
        for clip in [heavy(1), text("a"), heavy(2), heavy(3), text("b")] {
            add_to(&mut history, clip);
        }
        // Two fit; the words between them stay.
        assert_eq!(history, [text("b"), heavy(3), heavy(2), text("a")]);
        // One that's too much alone is kept while it's the newest.
        let mut history = vec![text("a")];
        let mut vast = heavy(9);
        if let Clip::Picture(vast) = &mut vast {
            Arc::get_mut(vast).unwrap().png.resize(30 << 20, 0);
        }
        add_to(&mut history, vast.clone());
        assert_eq!(history.len(), 2);
        add_to(&mut history, text("b"));
        assert_eq!(history, [text("b"), text("a")]);
    }

    #[test]
    fn finding_ignores_case_and_an_empty_query_lists_all() {
        let files = Clip::Files(Arc::new(vec![r"C:\Users\me\Report.PDF".to_owned()]));
        let history = vec![text("Hello World"), text("other"), picture(4, 4, 1), files];
        assert_eq!(find(&history, "world"), [text("Hello World")]);
        assert_eq!(find(&history, "  ").len(), 4);
        assert_eq!(find(&history, "report"), history[3..]);
        assert_eq!(find(&history, "pict"), history[2..3]);
        // The folder it's in isn't its name.
        assert!(find(&history, "users").is_empty());
    }

    #[test]
    fn a_line_says_what_each_is() {
        let says = |clip: Clip| (clip.title(), clip.detail());
        let is = |title: &str, detail: &str| (title.to_owned(), detail.to_owned());
        assert_eq!(says(text("\n  first \nmore")), is("first", "3 lines"));
        assert_eq!(says(text("only")), is("only", ""));
        assert_eq!(says(picture(30, 20, 1)), is("Picture", "30 × 20"));
        let files = |paths: &[&str]| {
            let paths = paths.iter().map(|p| p.to_string()).collect();
            says(Clip::Files(Arc::new(paths)))
        };
        assert_eq!(files(&[r"C:\a\notes.txt"]), is("notes.txt", "File"));
        let two = files(&[r"C:\a\b.txt", r"C:\folder\"]);
        assert_eq!(two, is("b.txt, folder", "2 files"));
    }

    #[test]
    fn a_picture_goes_to_the_clipboard_and_comes_back_the_same() {
        let mut pixels = Pixmap::new(5, 3).unwrap();
        for (i, px) in pixels.data_mut().chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[i as u8 * 10, 200 - i as u8, 7, 255]);
        }
        let dib = dib_bytes(&pixels);
        assert!(picture_of(&dib).unwrap() == pixels);
        // As other apps have it: from the top down, or three bytes a pixel in filled-up rows.
        let mut down = dib[..40].to_vec();
        down[8..12].copy_from_slice(&(-3i32).to_le_bytes());
        for row in dib[40..].chunks_exact(20).rev() {
            down.extend(row);
        }
        assert!(picture_of(&down).unwrap() == pixels);
        let mut three = dib[..40].to_vec();
        three[14] = 24;
        for row in dib[40..].chunks_exact(20) {
            for px in row.chunks_exact(4) {
                three.extend(&px[..3]);
            }
            three.push(0);
        }
        assert!(picture_of(&three).unwrap() == pixels);
        // With masks after the header.
        let mut masked = dib[..40].to_vec();
        masked[16] = 3;
        for mask in [0xFF_0000u32, 0xFF00, 0xFF] {
            masked.extend(mask.to_le_bytes());
        }
        masked.extend(&dib[40..]);
        assert!(picture_of(&masked).unwrap() == pixels);
        // Cut short, or claiming to be bigger than it is, it's no picture.
        for cut in 0..dib.len() {
            assert!(picture_of(&dib[..cut]).is_none());
        }
        let mut wild = dib.clone();
        wild[4..12].fill(0x7F);
        assert!(picture_of(&wild).is_none());
        let mut many = dib.clone();
        many[32..36].fill(0xFF);
        assert!(picture_of(&many).is_none());
    }

    #[test]
    fn a_big_picture_has_a_small_copy_of_its_shape() {
        let Clip::Picture(big) = picture(720, 360, 50) else {
            unreachable!()
        };
        assert_eq!((big.small.width(), big.small.height()), (72, 36));
        let Clip::Picture(thin) = picture(2, 700, 50) else {
            unreachable!()
        };
        assert_eq!((thin.small.width(), thin.small.height()), (1, 72));
    }

    #[test]
    fn files_and_text_are_laid_out_as_windows_reads_them() {
        let bytes = files_bytes(&[r"C:\a.txt".to_owned(), r"C:\ü".to_owned()]);
        assert_eq!(bytes[..4], 20u32.to_le_bytes());
        let units: Vec<u16> = bytes[20..]
            .chunks_exact(2)
            .map(|two| u16::from_le_bytes([two[0], two[1]]))
            .collect();
        assert_eq!(String::from_utf16_lossy(&units), "C:\\a.txt\0C:\\ü\0\0");
        assert_eq!(text_of(&text_bytes("hé 🙂")).as_deref(), Some("hé 🙂"));
        assert_eq!(text_of(&text_bytes("  \n")), None);
        // Nothing past the zero is read, and an odd byte at the end is left.
        let mut more = text_bytes("a");
        more.extend([66, 0, 67]);
        assert_eq!(text_of(&more).as_deref(), Some("a"));
    }
}
