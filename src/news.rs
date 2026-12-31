//! The card of notifications at the top of Notification Center: what `toasts` has read, by app,
//! the newest first. An app with several shows its newest, and the others on a click. The card
//! takes the room that the widgets leave, and what doesn't fit scrolls inside it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTimeAsFileTime};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};

use crate::render::{blit, blit_text, fill_rounded, tinted};
use crate::signs::Sign;
use crate::text;
use crate::toasts::{Reading, Toast};

/// Sizes in points. The card's name, and what's under it when there's nothing to show.
const HEAD: f32 = 42.0;
const HEAD_MID: f32 = 24.5;
const REFUSED: f32 = 70.0;
/// From the card's edge to what's on it, the icon, and where the words begin.
const PAD: f32 = 16.0;
pub const ICON: f32 = 32.0;
const WORDS: f32 = PAD + ICON + 10.0;
/// From a notification's edge to the middle of its first line, and from line to line.
const FIRST: f32 = 17.0;
const LINE: f32 = 16.5;
/// Under the last notification.
const FOOT: f32 = 6.0;
/// How far what the pointer is on is lit past the words, and the corners of that.
const LIT: f32 = 8.0;
/// The button that clears.
const CLEAR: f32 = 18.0;
/// What a turn of the wheel moves, and how much of the list fades at its ends.
const NOTCH: f32 = 60.0;
const FADES: f32 = 16.0;
/// The least of the card that has to be there, however little room the widgets leave.
pub const LEAST: f32 = 150.0;

/// What can be pressed on the card. A notification goes by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Opens Windows' settings, where Macbar may be let to read them.
    Allow,
    ClearAll,
    Open(u32),
    /// Clears it; with its app's others put away behind it, those too.
    Clear(u32),
    /// Shows its app's others, or puts them away.
    More(u32),
}

/// One notification's place in the list, in pixels from the list's top.
struct Row {
    toast: Arc<Toast>,
    top: f32,
    tall: f32,
    /// It shows its app's name and icon: the newest of the app's.
    first: bool,
    /// How many more its app has, and whether they show.
    more: Option<(usize, bool)>,
}

/// The card's state.
#[derive(Default)]
pub struct News {
    reading: Option<Reading>,
    /// The apps whose notifications all show.
    open: Vec<String>,
    scroll: f32,
    /// Clear All has been pressed once: it asks before it does it.
    sure: bool,
    /// Where each one's words go to a second line, once found.
    breaks: RefCell<HashMap<u32, Option<usize>>>,
}

/// The colours, sizes and places of one drawing.
struct Pen<'a> {
    canvas: &'a mut Pixmap,
    s: f32,
}

impl Pen<'_> {
    /// Writes `words` from `x` on, or up to it with `right`, their middle at `mid`, in at most
    /// `room`. Returns how wide they are.
    fn write(
        &mut self,
        words: &str,
        (size, bold): (f32, bool),
        (x, mid): (f32, f32),
        (room, right): (f32, bool),
        ink: Ink,
    ) -> f32 {
        let style = style(size, bold, self.s);
        let Some((glyphs, used)) = text::render(words, &style, room.max(1.0) as u32) else {
            return 0.0;
        };
        let used = used as f32;
        let x = if right { x - used } else { x };
        // Letters stand a little low in their picture.
        let y = mid - glyphs.height() as f32 / 2.0 - 0.7 * self.s;
        match ink {
            Ink::Plain(opacity) => blit_text(self.canvas, &glyphs, x, y, opacity),
            Ink::Active => {
                let c = crate::theme::active().to_color_u8();
                let glyphs = tinted(&glyphs, (c.red(), c.green(), c.blue()));
                blit(self.canvas, &glyphs, x, y, 1.0);
            }
        }
        used
    }
}

#[derive(Clone, Copy)]
enum Ink {
    /// The colour of text, this strong.
    Plain(f32),
    /// The colour of what can be pressed.
    Active,
}

fn style(size: f32, bold: bool, s: f32) -> text::Style {
    text::Style {
        size: size * s,
        bold,
    }
}

/// The room for a notification's words, in points.
fn room() -> f32 {
    crate::widgets::WIDE - WORDS - PAD
}

/// Where `body` goes on to a second line in `width` pixels: after the last word that fits, or
/// None if it all does or its first word is too long.
fn second_line(body: &str, width: f32, style: &text::Style) -> Option<usize> {
    if body.is_empty() || text::place(body, body.len(), style) <= width {
        return None;
    }
    let ends: Vec<usize> = body.match_indices(' ').map(|(at, _)| at).collect();
    let fit = ends.partition_point(|&at| text::place(body, at, style) <= width);
    Some(ends[fit.checked_sub(1)?] + 1)
}

impl News {
    /// Shows `reading` from now on. Returns whether that's anything new.
    pub fn show(&mut self, reading: Option<Reading>) {
        self.reading = reading;
        self.sure = false;
        let toasts = self.toasts();
        let here = |app: &String| toasts.iter().filter(|t| t.app == *app).count() > 1;
        let open: Vec<String> = self.open.iter().filter(|app| here(app)).cloned().collect();
        self.open = open;
    }

    fn toasts(&self) -> &[Arc<Toast>] {
        self.reading.as_ref().map_or(&[], |r| &r.toasts)
    }

    fn refused(&self) -> bool {
        self.reading.as_ref().is_some_and(|r| r.refused)
    }

    fn toast(&self, id: u32) -> Option<&Arc<Toast>> {
        self.toasts().iter().find(|t| t.id == id)
    }

    /// Where `toast`'s words break.
    fn line_break(&self, toast: &Toast, s: f32) -> Option<usize> {
        *self
            .breaks
            .borrow_mut()
            .entry(toast.id)
            .or_insert_with(|| second_line(&toast.body, room() * s, &style(12.0, false, s)))
    }

    /// The notifications that show, by app: apps by their newest, and each app's from its
    /// newest on.
    fn rows(&self, s: f32) -> Vec<Row> {
        let mut apps: Vec<(&str, Vec<&Arc<Toast>>)> = Vec::new();
        for toast in self.toasts() {
            match apps.iter_mut().find(|(app, _)| *app == toast.app) {
                Some((_, all)) => all.push(toast),
                None => apps.push((&toast.app, vec![toast])),
            }
        }
        let mut rows = Vec::new();
        let mut top = 0.0;
        for (app, all) in apps {
            let others = all.len() - 1;
            let open = self.open.iter().any(|a| a == app);
            let shown = if open { all.len() } else { 1 };
            for (i, toast) in all.into_iter().take(shown).enumerate() {
                let more = (i == 0 && others > 0).then_some((others, open));
                let body = match (toast.body.is_empty(), self.line_break(toast, s)) {
                    (true, _) => 0,
                    (_, None) => 1,
                    (_, Some(_)) => 2,
                };
                let title = usize::from(!toast.title.is_empty() || i > 0);
                let lines = usize::from(i == 0) + title + body + usize::from(more.is_some());
                let tall = 2.0 * FIRST + LINE * (lines.max(1) - 1) as f32;
                let tall = (tall * s).round();
                rows.push(Row {
                    toast: toast.clone(),
                    top,
                    tall,
                    first: i == 0,
                    more,
                });
                top += tall;
            }
        }
        rows
    }

    /// How tall the card would like to be, in pixels; nothing before the first reading.
    pub fn wants(&self, s: f32) -> f32 {
        if self.reading.is_none() {
            return 0.0;
        }
        if self.refused() {
            return (REFUSED * s).round();
        }
        match self.rows(s).last() {
            Some(last) => (HEAD * s).round() + last.top + last.tall + (FOOT * s).round(),
            None => (HEAD * s).round(),
        }
    }

    /// The furthest it scrolls on a card `tall` pixels high.
    fn furthest(&self, tall: f32, s: f32) -> f32 {
        (self.wants(s) - tall).max(0.0)
    }

    /// Scrolls by a turn of the wheel. Returns whether that moved anything.
    pub fn wheel(&mut self, delta: i32, tall: f32, s: f32) -> bool {
        let by = delta as f32 / 120.0 * NOTCH * s;
        let to = (self.scroll - by)
            .clamp(0.0, self.furthest(tall, s))
            .round();
        std::mem::replace(&mut self.scroll, to) != to
    }

    /// Everything that can be pressed, in order, in sight or not.
    pub fn stops(&self, s: f32) -> Vec<Part> {
        if self.refused() {
            return vec![Part::Allow];
        }
        let rows = self.rows(s);
        let mut stops = Vec::new();
        if !rows.is_empty() {
            stops.push(Part::ClearAll);
        }
        for row in rows {
            let id = row.toast.id;
            stops.push(Part::Open(id));
            if row.more.is_some() {
                stops.push(Part::More(id));
            }
        }
        stops
    }

    /// Scrolls so far that `part` is in sight on a card `tall` pixels high.
    pub fn reveal(&mut self, part: Part, tall: f32, s: f32) {
        let (Part::Open(id) | Part::More(id) | Part::Clear(id)) = part else {
            return;
        };
        let rows = self.rows(s);
        let Some(row) = rows.iter().find(|row| row.toast.id == id) else {
            return;
        };
        let (seen, ends) = (tall - (HEAD * s).round(), FADES * s);
        let least = row.top + row.tall + ends - seen;
        let most = row.top - if row.top > 0.0 { ends } else { 0.0 };
        self.scroll = self.scroll.max(least).min(most.max(0.0));
        self.scroll = self.scroll.clamp(0.0, self.furthest(tall, s)).round();
    }

    /// The pointer or the keyboard has left Clear All: it asks anew.
    pub fn left(&mut self) -> bool {
        std::mem::take(&mut self.sure)
    }

    /// Does what a click on `part` does here. Returns the notifications to clear.
    pub fn press(&mut self, part: Part) -> Vec<u32> {
        match part {
            Part::ClearAll if self.sure => self.toasts().iter().map(|t| t.id).collect(),
            Part::ClearAll => {
                self.sure = true;
                Vec::new()
            }
            Part::More(id) => {
                if let Some(app) = self.toast(id).map(|t| t.app.clone()) {
                    match self.open.iter().position(|a| *a == app) {
                        Some(at) => drop(self.open.remove(at)),
                        None => self.open.push(app),
                    }
                }
                Vec::new()
            }
            Part::Clear(id) => self.behind(id),
            Part::Open(_) | Part::Allow => Vec::new(),
        }
    }

    /// `id` and, if they're put away behind it, its app's others.
    fn behind(&self, id: u32) -> Vec<u32> {
        let Some(toast) = self.toast(id) else {
            return Vec::new();
        };
        if self.open.contains(&toast.app) {
            return vec![id];
        }
        let same = self.toasts().iter().filter(|t| t.app == toast.app);
        same.map(|t| t.id).collect()
    }

    /// The ID of the app that sent `id`.
    pub fn app(&self, id: u32) -> Option<String> {
        Some(self.toast(id)?.app.clone())
    }

    /// Draws the card's face at `area`, the glass or sheet under it already there. Returns
    /// what can be pressed and where, what's above another first.
    pub fn draw(
        &mut self,
        canvas: &mut Pixmap,
        area: [f32; 4],
        s: f32,
        (hovered, keyed): (Option<Part>, Option<Part>),
    ) -> Vec<(Part, [f32; 4])> {
        let [x, y, w, tall] = area;
        let mut targets = Vec::new();
        self.scroll = self.scroll.min(self.furthest(tall, s));
        let faint = crate::theme::faint();
        let end = x + w - PAD * s;
        let mut pen = Pen { canvas, s };
        let at = |part: Part| hovered == Some(part) || keyed == Some(part);

        let rows = self.rows(s);
        let empty = rows.is_empty() && !self.refused();
        let (words, bold) = match empty {
            true => ("No Notifications", false),
            false => ("Notifications", true),
        };
        let mid = if empty { HEAD / 2.0 } else { HEAD_MID };
        let ink = Ink::Plain(if empty { faint } else { 1.0 });
        let from = (x + PAD * s, y + mid * s);
        let size = if empty { 13.0 } else { 14.0 };
        pen.write(words, (size, bold), from, (w / 2.0, false), ink);
        if self.refused() {
            let words = "Windows doesn't let apps read them. Change…";
            let from = (x + PAD * s, y + 47.0 * s);
            let room = (w - 2.0 * PAD * s, false);
            pen.write(words, (12.0, false), from, room, Ink::Active);
            if keyed == Some(Part::Allow) {
                let r = crate::design::CARD_RADIUS * s;
                crate::design::focus_ring(pen.canvas, area.into(), r, s);
            }
            return vec![(Part::Allow, area)];
        }
        if empty {
            return targets;
        }

        // Clear All, which the first click only turns into the question.
        let words = match self.sure {
            true => format!("Clear {}?", self.toasts().len()),
            false => "Clear All".to_owned(),
        };
        let ink = match self.sure || at(Part::ClearAll) {
            true => Ink::Active,
            false => Ink::Plain(faint),
        };
        let from = (end, y + HEAD_MID * s);
        let used = pen.write(&words, (12.0, self.sure), from, (w / 2.0, true), ink);
        let button = [
            end - used - 9.0 * s,
            y + (HEAD_MID - 12.0) * s,
            used + 18.0 * s,
            24.0 * s,
        ];
        targets.push((Part::ClearAll, button));
        if keyed == Some(Part::ClearAll) {
            crate::design::focus_ring(pen.canvas, button.into(), 12.0 * s, s);
        }

        // The list, in a picture of its own, as it's cut off at the card's end.
        let head = (HEAD * s).round();
        let (wide, seen) = (w.round() as u32, (tall - head).max(1.0).round() as u32);
        let Some(mut list) = Pixmap::new(wide, seen) else {
            return targets;
        };
        let now = Now::read();
        let seen = seen as f32;
        for (i, row) in rows.iter().enumerate() {
            let top = row.top - self.scroll;
            if top + row.tall <= 0.0 || top >= seen {
                continue;
            }
            let id = row.toast.id;
            let ours = |part: Option<Part>| matches!(part, Some(Part::Open(n) | Part::Clear(n) | Part::More(n)) if n == id);
            let lit = ours(hovered);
            let mut pen = Pen {
                canvas: &mut list,
                s,
            };
            // Between two apps.
            if row.first && i > 0 {
                let line = s.max(1.0).round();
                let (from, to) = (WORDS * s, w - PAD * s);
                fill_rounded(
                    pen.canvas,
                    from,
                    top.round(),
                    to - from,
                    line,
                    0.0,
                    crate::theme::line(),
                );
            }
            let place = (
                LIT * s,
                top + 2.0 * s,
                w - 2.0 * LIT * s,
                row.tall - 3.0 * s,
            );
            let r = crate::design::ROW_RADIUS * s;
            if lit {
                let (x, y, w, h) = place;
                let fill = match hovered {
                    Some(Part::Open(_)) => crate::theme::hover(),
                    _ => crate::theme::ink(10),
                };
                fill_rounded(pen.canvas, x, y, w, h, r, fill);
            }
            if keyed == Some(Part::Open(id)) {
                crate::design::focus_ring(pen.canvas, place, r, s);
            }
            let mut found = self.draw_row(&mut pen, row, top, (hovered, keyed), &now);
            found.push((Part::Open(id), [0.0, top, w, row.tall]));
            // Only what's in sight can be pressed.
            for (part, [l, t, wide, h]) in found {
                let (from, to) = (t.max(0.0), (t + h).min(seen));
                if to > from {
                    targets.push((part, [x + l, y + head + from, wide, to - from]));
                }
            }
        }
        let furthest = self.furthest(tall, s);
        fade(&mut list, FADES * s, self.scroll, furthest - self.scroll);
        blit(canvas, &list, x, y + head, 1.0);
        if furthest > 0.0 {
            // How far down the list this is.
            let track = seen - 2.0 * FADES * s;
            let bar = (track * seen / (seen + furthest)).max(18.0 * s);
            let top = y + head + FADES * s + (track - bar) * self.scroll / furthest;
            let (thick, ink) = (3.0 * s, crate::theme::ink(70));
            let left = x + w - 6.0 * s;
            fill_rounded(canvas, left, top, thick, bar, thick / 2.0, ink);
        }
        targets
    }

    /// Draws one notification with its top at `top` in the list's picture. Returns its buttons.
    fn draw_row(
        &self,
        pen: &mut Pen,
        row: &Row,
        top: f32,
        (hovered, keyed): (Option<Part>, Option<Part>),
        now: &Now,
    ) -> Vec<(Part, [f32; 4])> {
        let s = pen.s;
        let toast = &row.toast;
        let id = toast.id;
        let left = WORDS * s;
        let end = (crate::widgets::WIDE - PAD) * s;
        let faint = Ink::Plain(crate::theme::faint());
        let mut buttons = Vec::new();
        let mut mid = top + FIRST * s;
        let on = |part: Option<Part>| matches!(part, Some(Part::Open(n) | Part::Clear(n) | Part::More(n)) if n == id);

        // At the end of the first line when it came, or with the pointer on it what clears it.
        let taken = if on(hovered) {
            let clears = self.behind(id).len();
            let held = hovered == Some(Part::Clear(id));
            let fill = match held {
                true => crate::theme::pressed(),
                false => crate::theme::group(),
            };
            let half = CLEAR * s / 2.0;
            let wide = if clears > 1 {
                let words = format!("Clear {clears}");
                let small = style(11.0, false, s);
                let wide = text::place(&words, words.len(), &small) + 16.0 * s;
                let from = end - wide;
                fill_rounded(pen.canvas, from, mid - half, wide, 2.0 * half, half, fill);
                let at = (from + 8.0 * s, mid);
                pen.write(&words, (11.0, false), at, (wide, false), Ink::Plain(1.0));
                wide
            } else {
                crate::render::circle(pen.canvas, end - half, mid, half, fill);
                let ink = crate::theme::ink(230);
                crate::signs::draw(pen.canvas, Sign::Close, end - half, mid, 11.0 * s, ink);
                2.0 * half
            };
            let reach = 5.0 * s;
            buttons.push((
                Part::Clear(id),
                [
                    end - wide - reach,
                    mid - half - reach,
                    wide + 2.0 * reach,
                    2.0 * (half + reach),
                ],
            ));
            wide
        } else {
            let when = now.when(toast.at);
            pen.write(&when, (11.0, false), (end, mid), (end - left, true), faint)
        };
        let first = end - taken - 8.0 * s - left;
        let whole = end - left;
        let mut line = Some(first);
        let mut next = |pen: &mut Pen, words: &str, font: (f32, bool), ink: Ink| {
            let room = line.take().unwrap_or(whole);
            pen.write(words, font, (left, mid), (room, false), ink);
            mid += LINE * s;
        };

        if row.first {
            let side = (ICON * s).round();
            let (x, y) = ((PAD - 1.0) * s, top + 9.0 * s);
            let icon = self.reading.as_ref().and_then(|r| r.icons.get(&toast.app));
            match icon {
                Some(Some(icon)) if icon.width() == side as u32 => {
                    blit(pen.canvas, icon, x, y, 1.0);
                }
                Some(Some(icon)) => {
                    crate::render::draw_scaled(pen.canvas, icon, x.round(), y.round(), side, 1.0);
                }
                _ => {
                    let ink = crate::theme::ink(28);
                    crate::app_tile::waiting(pen.canvas, x.round(), y.round(), side, ink);
                }
            }
            next(pen, &toast.name, (11.0, false), faint);
        }
        if !toast.title.is_empty() || !row.first {
            next(pen, &toast.title, (13.0, true), Ink::Plain(1.0));
        }
        if !toast.body.is_empty() {
            let body = (12.0, false);
            match self.line_break(toast, s) {
                Some(at) => {
                    next(pen, toast.body[..at].trim_end(), body, Ink::Plain(0.92));
                    next(pen, &toast.body[at..], body, Ink::Plain(0.92));
                }
                None => next(pen, &toast.body, body, Ink::Plain(0.92)),
            }
        }
        if let Some((others, open)) = row.more {
            let words = match open {
                true => "Show less".to_owned(),
                false => format!("{others} more"),
            };
            let font = (11.5, hovered == Some(Part::More(id)));
            let used = pen.write(&words, font, (left, mid), (whole, false), Ink::Active);
            let place = [left - 7.0 * s, mid - 10.0 * s, used + 14.0 * s, 20.0 * s];
            if keyed == Some(Part::More(id)) {
                crate::design::focus_ring(pen.canvas, place.into(), 10.0 * s, s);
            }
            buttons.push((Part::More(id), place));
        }
        buttons
    }
}

/// Fades the ends of `list` over `reach` pixels, where there's `above` more or `below`.
fn fade(list: &mut Pixmap, reach: f32, above: f32, below: f32) {
    let (wide, tall) = (list.width() as usize, list.height() as usize);
    let rows = list.data_mut().chunks_exact_mut(4 * wide);
    for (i, row) in rows.enumerate() {
        let from_top = (i as f32 + 0.5) / reach + (1.0 - above / reach).max(0.0);
        let from_end = (tall as f32 - i as f32 - 0.5) / reach + (1.0 - below / reach).max(0.0);
        let strong = from_top.min(from_end);
        if strong < 1.0 {
            let k = (strong.max(0.0) * 256.0) as u16;
            for byte in row {
                *byte = ((u16::from(*byte) * k) >> 8) as u8;
            }
        }
    }
}

/// The time now, as Windows counts it, here and in UTC.
struct Now {
    local: i64,
    utc: i64,
}

const SECOND: i64 = 10_000_000;
const DAY: i64 = 86_400 * SECOND;

fn count(time: FILETIME) -> i64 {
    i64::from(time.dwHighDateTime) << 32 | i64::from(time.dwLowDateTime)
}

impl Now {
    fn read() -> Self {
        #[cfg(test)]
        if let Some(now) = tests::NOW.get() {
            return Self {
                local: now,
                utc: now,
            };
        }
        let utc = count(unsafe { GetSystemTimeAsFileTime() });
        let mut local = FILETIME::default();
        let read = unsafe { SystemTimeToFileTime(&GetLocalTime(), &mut local) };
        Self {
            local: if read.is_ok() { count(local) } else { utc },
            utc,
        }
    }

    /// When something came that Windows says came at `at`, as short as can be.
    fn when(&self, at: i64) -> String {
        let gone = self.utc - at;
        let here = at + self.local - self.utc;
        let days = self.local.div_euclid(DAY) - here.div_euclid(DAY);
        if gone < 60 * SECOND {
            return "now".to_owned();
        }
        if gone < 3600 * SECOND {
            return format!("{}m", gone / (60 * SECOND));
        }
        if days <= 0 {
            return format!("{}h", gone / (3600 * SECOND));
        }
        if days == 1 {
            return "Yesterday".to_owned();
        }
        let time = FILETIME {
            dwLowDateTime: here as u32,
            dwHighDateTime: (here >> 32) as u32,
        };
        let mut day = SYSTEMTIME::default();
        if unsafe { FileTimeToSystemTime(&time, &mut day) }.is_err() {
            return String::new();
        }
        if days < 7 {
            const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            return DAYS[usize::from(day.wDayOfWeek) % 7].to_owned();
        }
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let month = MONTHS[usize::from(day.wMonth).clamp(1, 12) - 1];
        format!("{month} {}", day.wDay)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    thread_local! {
        /// The time it is, for a test.
        pub static NOW: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    }

    /// 3:00 PM on Wednesday, December 30, 2026.
    fn afternoon() -> i64 {
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 30,
            wHour: 15,
            ..Default::default()
        };
        let mut file = FILETIME::default();
        unsafe { SystemTimeToFileTime(&time, &mut file) }.unwrap();
        count(file)
    }

    /// A made-up list: a chat with four, a long mail, one without a second line, and more.
    pub fn some() -> Reading {
        let now = afternoon();
        NOW.set(Some(now));
        let minutes = |m: i64| now - m * 60 * SECOND;
        let one = |id, app: &str, title: &str, body: &str, at| {
            Arc::new(Toast {
                id,
                app: app.to_lowercase(),
                name: app.to_owned(),
                title: title.to_owned(),
                body: body.to_owned(),
                at,
            })
        };
        let long = "The slides for Thursday are in the shared folder now. Could you look at the \
                    last three before lunch and tell me what's missing?";
        let toasts = vec![
            one(
                9,
                "Messages",
                "Sam",
                "Are we still on for tonight?",
                minutes(0),
            ),
            one(8, "Outlook", "Dana Lee", long, minutes(12)),
            one(7, "Messages", "Sam", "I can bring the speaker", minutes(25)),
            one(6, "Messages", "Mia", "ok!", minutes(140)),
            one(5, "Claude", "Your task is done", "", minutes(200)),
            one(4, "Messages", "Mia", "running late", minutes(24 * 60)),
            one(
                3,
                "Microsoft Store",
                "",
                "Updates were installed",
                minutes(3 * 24 * 60),
            ),
            one(
                2,
                "Phone Link",
                "Two photos",
                "From your phone",
                minutes(12 * 24 * 60),
            ),
        ];
        Reading {
            toasts,
            ..Default::default()
        }
    }

    fn news() -> News {
        let mut news = News::default();
        news.show(Some(some()));
        news
    }

    fn painted(news: &mut News, tall: f32, s: f32) -> (Pixmap, Vec<(Part, [f32; 4])>) {
        let wide = crate::widgets::WIDE * s;
        let mut canvas = Pixmap::new(wide as u32, tall.ceil() as u32).unwrap();
        canvas.fill(tiny_skia::Color::BLACK);
        let area = [0.0, 0.0, wide.floor(), tall];
        let targets = news.draw(&mut canvas, area, s, (None, None));
        (canvas, targets)
    }

    #[test]
    fn each_app_shows_its_newest_and_the_others_on_a_click() {
        let mut news = news();
        let ids =
            |news: &News| -> Vec<u32> { news.rows(1.0).iter().map(|row| row.toast.id).collect() };
        assert_eq!(ids(&news), [9, 8, 5, 3, 2]);
        assert_eq!(news.rows(1.0)[0].more, Some((3, false)));
        let closed = news.wants(1.0);
        news.press(Part::More(9));
        assert_eq!(ids(&news), [9, 7, 6, 4, 8, 5, 3, 2]);
        assert!(news.wants(1.0) > closed);
        // Open, each is cleared by itself; put away, all of the app's go together.
        assert_eq!(news.press(Part::Clear(9)), [9]);
        news.press(Part::More(9));
        assert_eq!(news.press(Part::Clear(9)), [9, 7, 6, 4]);
        assert_eq!(news.press(Part::Clear(8)), [8]);
        assert_eq!(news.press(Part::Clear(77)), [0; 0]);
    }

    #[test]
    fn clear_all_asks_first() {
        let mut news = news();
        assert!(news.press(Part::ClearAll).is_empty());
        news.left();
        assert!(news.press(Part::ClearAll).is_empty(), "it asks again");
        assert_eq!(news.press(Part::ClearAll).len(), 8);
        news.show(Some(Reading::default()));
        assert!(news.stops(1.0).is_empty());
        assert_eq!(news.wants(1.0), HEAD);
    }

    #[test]
    fn it_scrolls_to_its_end_and_only_what_shows_is_pressed() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            let mut news = news();
            news.press(Part::More(9));
            let tall = 200.0 * s;
            let (_, targets) = painted(&mut news, tall, s);
            let seen = |targets: &[(Part, [f32; 4])], part| targets.iter().any(|t| t.0 == part);
            assert!(seen(&targets, Part::Open(9)) && !seen(&targets, Part::Open(2)));
            for (part, [_, t, _, h]) in &targets {
                assert!(*t >= 0.0 && t + h <= tall + 0.5, "{part:?} at {s}");
            }
            assert!(!news.wheel(120, tall, s), "it's at its top");
            while news.wheel(-120, tall, s) {}
            assert_eq!(news.scroll, news.furthest(tall, s).round());
            let (_, targets) = painted(&mut news, tall, s);
            assert!(seen(&targets, Part::Open(2)) && !seen(&targets, Part::Open(9)));
            // The keyboard brings each into sight, whole.
            for part in news.stops(s) {
                news.reveal(part, tall, s);
                let (_, targets) = painted(&mut news, tall, s);
                assert!(seen(&targets, part), "{part:?} at {s}");
            }
            // With fewer left it doesn't stay past the end.
            let few = Reading {
                toasts: some().toasts[..2].to_vec(),
                ..Default::default()
            };
            news.show(Some(few));
            painted(&mut news, tall, s);
            assert_eq!(news.scroll, news.furthest(tall, s));
        }
    }

    #[test]
    fn long_words_break_where_they_fit() {
        let style = style(12.0, false, 1.0);
        let body = &some().toasts[1].body;
        let at = second_line(body, room(), &style).unwrap();
        assert!(text::place(body, at - 1, &style) <= room());
        assert_eq!(&body[at - 1..at], " ");
        assert_eq!(second_line("short", room(), &style), None);
        assert_eq!(second_line(&"x".repeat(200), room(), &style), None);
        assert_eq!(second_line("", room(), &style), None);
    }

    #[test]
    fn times_are_short() {
        let now = afternoon();
        // Five hours behind UTC, as in Boston.
        let now = Now {
            local: now,
            utc: now + 5 * 3600 * SECOND,
        };
        let ago = |minutes: i64| now.when(now.utc - minutes * 60 * SECOND);
        assert_eq!(ago(0), "now");
        assert_eq!(ago(-5), "now");
        assert_eq!(ago(59), "59m");
        assert_eq!(ago(60), "1h");
        assert_eq!(ago(15 * 60), "15h");
        assert_eq!(ago(15 * 60 + 1), "Yesterday");
        assert_eq!(ago(2 * 24 * 60), "Mon");
        assert_eq!(ago(6 * 24 * 60), "Thu");
        assert_eq!(ago(7 * 24 * 60), "Dec 23");
    }

    #[test]
    fn refused_it_says_so_and_unread_it_isnt_there() {
        let mut news = News::default();
        assert_eq!(news.wants(1.0), 0.0);
        news.show(Some(Reading {
            refused: true,
            ..Default::default()
        }));
        assert_eq!(news.wants(1.0), REFUSED);
        assert_eq!(news.stops(1.0), [Part::Allow]);
        let (_, targets) = painted(&mut news, REFUSED, 1.0);
        assert_eq!(targets[0].0, Part::Allow);
    }
}
