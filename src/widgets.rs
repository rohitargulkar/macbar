//! Notification Center's widgets: the system (processor and memory), storage, the month's
//! calendar, the time and a note, each on a card of its own. Everything is read from this PC;
//! the note is a text file beside the settings. `s` is the screen's scale.

use std::io::Read;
use std::path::PathBuf;

use tiny_skia::{Color, Pixmap};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::{HSTRING, PCWSTR};

use crate::arrangement::{Arrangement, Item};
use crate::render::{blit_text, blit_text_on, fill_rounded};
use crate::signs::Sign;
use crate::text;

/// How wide a card that has a row to itself is, in points, and one of two in a row.
pub const WIDE: f32 = 338.0;
pub const HALF: f32 = 163.0;
/// From a card's edge to what's on it.
const PAD: f32 = 16.0;

/// Today in the calendar, and something nearly full.
const RED: (u8, u8, u8) = (214, 53, 51);
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// A widget Notification Center can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    System,
    Storage,
    Calendar,
    Clock,
    Notes,
}

impl Widget {
    /// Its name where it's offered for adding.
    pub fn name(self) -> &'static str {
        match self {
            Widget::System => "System",
            Widget::Storage => "Storage",
            Widget::Calendar => "Calendar",
            Widget::Clock => "Clock",
            Widget::Notes => "Notes",
        }
    }

    /// Whether two of them share a row.
    pub fn is_small(self) -> bool {
        matches!(self, Widget::System | Widget::Storage)
    }

    /// How tall its card is, in points, in a month whose days take `weeks` rows and with
    /// `lines` of the note to show.
    pub fn height(self, weeks: u16, lines: usize) -> f32 {
        match self {
            Widget::System | Widget::Storage => 136.0,
            Widget::Calendar => 86.0 + 29.0 * f32::from(weeks),
            Widget::Clock => 68.0,
            Widget::Notes => 76.0 + LINE * lines.max(1) as f32,
        }
    }
}

/// How many lines of the note a card `tall` points high has room for.
pub fn lines_in(tall: f32) -> usize {
    let bare = Widget::Notes.height(0, 1) - LINE;
    ((tall - bare) / LINE + 0.1).max(1.0) as usize
}

impl Item for Widget {
    const ALL: &'static [Self] = &[
        Widget::System,
        Widget::Storage,
        Widget::Calendar,
        Widget::Clock,
        Widget::Notes,
    ];

    fn key(self) -> &'static str {
        match self {
            Widget::System => "system",
            Widget::Storage => "storage",
            Widget::Calendar => "calendar",
            Widget::Clock => "clock",
            Widget::Notes => "notes",
        }
    }
}

/// The widgets shown, in order.
pub type Widgets = Arrangement<Widget, 5>;

/// The system and storage above, the calendar and clock below; Edit Widgets offers Notes.
pub fn default_widgets() -> Widgets {
    Widgets::of(&Widget::ALL[..4])
}

/// How much of the note's file is read, how many of its lines the widget has room for, and how
/// far apart they are.
const NOTE_BYTES: u64 = 4096;
const NOTE_LINES: usize = 6;
const LINE: f32 = 18.0;

/// The note's file, beside the settings.
pub fn note_path() -> Option<PathBuf> {
    Some(crate::settings::path()?.with_file_name("notes.txt"))
}

/// The lines of the note that the widget shows; none while there is no note.
pub fn read_note() -> Vec<String> {
    let mut bytes = Vec::new();
    let file = note_path().and_then(|path| std::fs::File::open(path).ok());
    if let Some(file) = file {
        let _ = file.take(NOTE_BYTES).read_to_end(&mut bytes);
    }
    note_lines(&bytes)
}

/// Reads `bytes` as Notepad saves them, UTF-8 or with a mark UTF-16, from the first line that
/// says something.
fn note_lines(bytes: &[u8]) -> Vec<String> {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|p| unit([p[0], p[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| {
            line.replace(|c: char| c.is_control(), " ")
                .trim_end()
                .to_owned()
        })
        .skip_while(String::is_empty)
        .take(NOTE_LINES)
        .collect();
    // Empty ones at the end would only make the card taller.
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The note's first lines.
pub fn notes(canvas: &mut Pixmap, x: f32, y: f32, s: f32, lines: &[String]) {
    write(
        canvas,
        s,
        "Notes",
        (14.0, true),
        (x + PAD * s, y + 24.5 * s),
        None,
        1.0,
    );
    let (left, room) = (x + PAD * s, (WIDE - 2.0 * PAD) * s);
    let first = y + 55.6 * s;
    crate::signs::draw(
        canvas,
        Sign::Edit,
        x + (WIDE - PAD - 8.0) * s,
        y + 24.5 * s,
        16.0 * s,
        crate::theme::ink(180),
    );
    if lines.is_empty() {
        let words = "Click to write a note";
        let faint = crate::theme::faint();
        write(
            canvas,
            s,
            words,
            (13.0, false),
            (left, first),
            Some(room),
            faint,
        );
    }
    for (i, line) in lines.iter().enumerate() {
        let at = (left, first + LINE * i as f32 * s);
        write(canvas, s, line, (13.0, false), at, Some(room), 1.0);
    }
}

/// How long the processor has been idle and how long it has run at all, since Windows started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CpuTimes {
    idle: u64,
    total: u64,
}

/// The processor's times now.
pub fn cpu_times() -> Option<CpuTimes> {
    let (mut idle, mut kernel, mut user) = Default::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let whole = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    // Windows counts idle time as part of the kernel's.
    Some(CpuTimes {
        idle: whole(idle),
        total: whole(kernel) + whole(user),
    })
}

/// How busy the processor was from `earlier` to `later`, from 0 to 1.
pub fn busy(earlier: CpuTimes, later: CpuTimes) -> Option<f32> {
    let total = later.total.checked_sub(earlier.total).filter(|&t| t > 0)?;
    let idle = later.idle.saturating_sub(earlier.idle).min(total);
    Some((total - idle) as f32 / total as f32)
}

/// What the System and Storage widgets show. Each is None while it isn't known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// How busy the processor is, from 0 to 1.
    pub cpu: Option<f32>,
    /// Memory in use and in all, in bytes.
    pub memory: Option<(u64, u64)>,
    /// The system drive's free space and size, in bytes.
    pub disk: Option<(u64, u64)>,
}

impl Stats {
    /// Reads memory and the system drive again; the processor needs two looks, so it's set by
    /// whoever takes them.
    pub fn read(&mut self) {
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        self.memory = unsafe { GlobalMemoryStatusEx(&mut memory) }.ok().map(|()| {
            (
                memory.ullTotalPhys - memory.ullAvailPhys,
                memory.ullTotalPhys,
            )
        });
        // Only the drive Windows is on: asking others can wake a sleeping disk or hang on a
        // network share.
        let root = HSTRING::from(format!("{}\\", system_drive()));
        let (mut free, mut size) = (0u64, 0u64);
        self.disk = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root.as_ptr()),
                Some(&mut free),
                Some(&mut size),
                None,
            )
        }
        .ok()
        .map(|()| (free, size));
    }
}

fn system_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned())
}

#[cfg(test)]
thread_local! {
    /// The weekday tests have the week start on, whatever the region.
    pub static WEEK_START: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

/// The weekday the week starts on in the user's region: 0 is Sunday.
pub fn week_start() -> u16 {
    #[cfg(test)]
    if let Some(start) = WEEK_START.get() {
        return start;
    }
    let mut buffer = [0u16; 4];
    let len = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(&mut buffer)) };
    // Windows counts from Monday as 0.
    match buffer.first() {
        Some(&digit) if len > 0 && (b'0'..=b'6').contains(&(digit as u8)) => {
            (digit - u16::from(b'0') + 1) % 7
        }
        _ => 0,
    }
}

/// The column and row of day `day` in a month grid starting on `start`, for a month whose 1st
/// falls on weekday `first` (0 Sunday for both).
pub fn slot(day: u16, first: u16, start: u16) -> (u16, u16) {
    let at = (first + 7 - start) % 7 + day - 1;
    (at % 7, at / 7)
}

/// How many rows the days of a month take that's `days` long and starts on weekday `first`.
pub fn weeks(days: u16, first: u16) -> u16 {
    slot(days, first, week_start()).1 + 1
}

/// Writes `words` of a size, in points at the screen's scale, and boldness from `x` on, their
/// middle at `mid`, in at most `room`. Returns where they end.
fn write(
    canvas: &mut Pixmap,
    s: f32,
    words: &str,
    (size, bold): (f32, bool),
    (x, mid): (f32, f32),
    room: Option<f32>,
    opacity: f32,
) -> f32 {
    let style = text::Style {
        size: size * s,
        bold,
    };
    let room = room.map_or(canvas.width(), |room| room.max(1.0) as u32);
    let Some((glyphs, used)) = text::render(words, &style, room) else {
        return x;
    };
    // Letters stand a little low in their picture.
    let y = mid - glyphs.height() as f32 / 2.0 - 0.7 * s;
    blit_text(canvas, &glyphs, x, y, opacity);
    x + used as f32
}

/// A small card: its name, a large figure with what it's of, how full that is, and a note.
fn figure(
    canvas: &mut Pixmap,
    (x, y, w): (f32, f32, f32),
    s: f32,
    (name, figure, unit): (&str, &str, &str),
    share: Option<f32>,
    note: &str,
) {
    let (left, room) = (x + PAD * s, w - 2.0 * PAD * s);
    // Measure the unit first. Leave space for it even on multi-terabyte drives.
    let unit_style = text::Style {
        size: crate::design::LABEL_TEXT * s,
        bold: true,
    };
    let label_width = text::place(unit, unit.len(), &unit_style);
    let figure_room = room - label_width - 6.0 * s;
    let faint = crate::theme::faint();
    write(
        canvas,
        s,
        name,
        (14.0, true),
        (left, y + 24.5 * s),
        None,
        1.0,
    );
    let end = write(
        canvas,
        s,
        figure,
        (26.0, true),
        (left, y + 64.0 * s),
        Some(figure_room),
        1.0,
    );
    write(
        canvas,
        s,
        unit,
        (12.0, true),
        (end + 5.0 * s, y + 69.0 * s),
        None,
        1.0,
    );
    let (top, tall) = ((y + 89.0 * s).round(), (6.0 * s).round());
    fill_rounded(
        canvas,
        left,
        top,
        room,
        tall,
        tall / 2.0,
        crate::theme::track(),
    );
    if let Some(share) = share.filter(|v| *v > 0.0) {
        // Nearly full, it says so by its colour.
        let colour = match share > 0.9 {
            true => Color::from_rgba8(RED.0, RED.1, RED.2, 255),
            false => crate::theme::focus(),
        };
        let full = (room * share.clamp(0.0, 1.0)).max(tall);
        fill_rounded(canvas, left, top, full, tall, tall / 2.0, colour);
    }
    let at = (left, y + 111.0 * s);
    write(canvas, s, note, (12.0, false), at, Some(room), faint);
}

/// How busy the processor is, and how much of the memory is in use.
pub fn system(canvas: &mut Pixmap, (x, y, w): (f32, f32, f32), s: f32, stats: &Stats) {
    let cpu = stats
        .cpu
        .map_or("–".to_owned(), |v| format!("{:.0}%", v * 100.0));
    let memory = stats.memory.filter(|&(_, all)| all > 0);
    let note = memory.map_or("– memory".to_owned(), |(used, all)| {
        let share = used as f64 / all as f64 * 100.0;
        format!("{share:.0}% of {:.0} GB memory", all as f64 / GB)
    });
    figure(
        canvas,
        (x, y, w),
        s,
        ("System", &cpu, "CPU"),
        stats.cpu,
        &note,
    );
}

/// What's free on the system's drive, and how full it is.
pub fn storage(canvas: &mut Pixmap, (x, y, w): (f32, f32, f32), s: f32, stats: &Stats) {
    let disk = stats.disk.filter(|&(_, size)| size > 0);
    let used = disk.map(|(free, size)| 1.0 - free as f32 / size as f32);
    let (free, unit) = match disk {
        Some((free, _)) if free as f64 >= 1024.0 * GB => {
            (format!("{:.1}", free as f64 / (1024.0 * GB)), "TB free")
        }
        Some((free, _)) if free > 0 && (free as f64) < GB => ("<1".to_owned(), "GB free"),
        Some((free, _)) => (format!("{:.0}", free as f64 / GB), "GB free"),
        None => ("–".to_owned(), "GB free"),
    };
    let note = disk.map_or("Reading…".to_owned(), |(_, size)| {
        format!("{:.0} GB capacity", size as f64 / GB)
    });
    figure(canvas, (x, y, w), s, ("Storage", &free, unit), used, &note);
}

/// Today's month under its name `month`: the weekdays from the region's first, the days, and
/// today marked. `first` is the weekday of the 1st, 0 Sunday.
pub fn calendar(
    canvas: &mut Pixmap,
    (x, y): (f32, f32),
    s: f32,
    month: &str,
    (days, first, today): (u16, u16, u16),
) {
    write(
        canvas,
        s,
        month,
        (14.0, true),
        (x + PAD * s, y + 24.5 * s),
        None,
        1.0,
    );
    let start = week_start();
    let mut cell = |column: u16, down: f32, words: &str, size: f32, marked: bool, opacity: f32| {
        let cx = x + (36.6 + 44.14 * f32::from(column)) * s;
        let cy = y + down * s;
        if marked {
            let (w, h) = (29.0 * s, 26.0 * s);
            let red = Color::from_rgba8(RED.0, RED.1, RED.2, 255);
            fill_rounded(canvas, cx - w / 2.0, cy - h / 2.0, w, h, h / 2.0, red);
        }
        let style = text::Style {
            size: size * s,
            bold: marked,
        };
        if let Some((glyphs, used)) = text::render(words, &style, 60) {
            let (left, top) = (cx - used as f32 / 2.0, cy - glyphs.height() as f32 / 2.0);
            let top = top - 0.5 * s;
            blit_text_on(canvas, &glyphs, left, top, opacity, marked);
        }
    };
    let letters = ["S", "M", "T", "W", "T", "F", "S"];
    for column in 0..7u16 {
        let letter = letters[((start + column) % 7) as usize];
        cell(column, 57.2, letter, 12.0, false, crate::theme::faint());
    }
    for day in 1..=days {
        let (column, row) = slot(day, first, start);
        let down = 86.2 + 29.0 * f32::from(row);
        cell(column, down, &day.to_string(), 13.0, day == today, 1.0);
    }
}

/// The time over the day, beside a clock.
pub fn clock(canvas: &mut Pixmap, x: f32, y: f32, s: f32, time: &str, day: &str) {
    let ink = crate::theme::ink(255);
    crate::signs::draw(
        canvas,
        Sign::Clock,
        x + 31.0 * s,
        y + 34.0 * s,
        30.0 * s,
        ink,
    );
    let left = x + 56.0 * s;
    write(
        canvas,
        s,
        time,
        (14.0, true),
        (left, y + 25.1 * s),
        None,
        1.0,
    );
    let faint = crate::theme::faint();
    write(
        canvas,
        s,
        day,
        (12.0, false),
        (left, y + 44.0 * s),
        None,
        faint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_starts_on_the_regions_first_weekday() {
        // December 2026 starts on a Tuesday (2).
        assert_eq!(slot(1, 2, 0), (2, 0));
        assert_eq!(slot(1, 2, 1), (1, 0));
        assert_eq!(slot(7, 2, 1), (0, 1));
        // A 31-day month starting on the last column needs a sixth row.
        assert_eq!(slot(31, 0, 1), (1, 5));
    }

    #[test]
    fn a_note_reads_however_notepad_saved_it() {
        let plain = note_lines(b"\n\nShopping\n\nmilk\teggs  \n");
        assert_eq!(plain, ["Shopping", "", "milk eggs"]);
        assert_eq!(note_lines(b"\xEF\xBB\xBFHi"), ["Hi"]);
        assert_eq!(note_lines(b"\xFF\xFEH\0i\0"), ["Hi"]);
        assert!(note_lines(b"").is_empty());
        assert_eq!(note_lines("a\n".repeat(20).as_bytes()).len(), NOTE_LINES);
        assert_eq!(note_lines(b"milk\n\n\n\n"), ["milk"]);
    }

    #[test]
    fn a_calendar_is_as_tall_as_its_month() {
        for (weeks, tall) in [(5, 231.0), (6, 260.0)] {
            assert_eq!(Widget::Calendar.height(weeks, 0), tall);
        }
        assert!((4..=6).contains(&weeks(31, 5)));
        // A note grows with its lines, and has room for the hint while it's empty.
        assert_eq!(Widget::Notes.height(5, 0), Widget::Notes.height(5, 1));
        assert!(Widget::Notes.height(5, 6) > Widget::Notes.height(5, 1));
        for lines in 1..=NOTE_LINES {
            assert_eq!(lines_in(Widget::Notes.height(5, lines)), lines);
        }
    }

    #[test]
    fn busy_is_the_share_of_time_not_idle() {
        let at = |idle, total| CpuTimes { idle, total };
        assert_eq!(busy(at(10, 100), at(35, 200)), Some(0.75));
        assert_eq!(busy(at(10, 100), at(10, 100)), None);
    }
}
