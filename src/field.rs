//! The search field Spotlight, Apps and Settings share: what's typed and pasted, the caret,
//! which the arrows, Home, End and a click move, selecting with Shift, Ctrl+A and copying,
//! taking back with Ctrl+Z, and drawing it all. With Ctrl the keys go by words, as in any text field of Windows'.

use std::cell::RefCell;
use std::ops::Range;

use tiny_skia::{IntRect, Pixmap, Rect, Transform};
use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RIGHT, VK_SHIFT,
};

/// Ctrl+V, Ctrl+C and Ctrl+X, as they arrive in WM_CHAR.
pub const PASTE: u16 = 0x16;
const COPY: u16 = 0x03;
const CUT: u16 = 0x18;
/// Ctrl+Z.
const UNDO: u16 = 0x1A;
/// How many changes Ctrl+Z can take back.
const STEPS: usize = 40;
/// The most that's pasted, in letters: nobody searches for more, and a whole book would hold
/// every keystroke up.
const PASTED: usize = 1000;
const CF_UNICODETEXT: u32 = 13;

pub struct Field {
    pub query: String,
    pub caret_on: bool,
    /// Where the caret is, as a byte of the query, always between two letters.
    caret: usize,
    /// Where the selection was started, if there's one: it runs from here to the caret.
    anchor: Option<usize>,
    /// Half of a character typed as two UTF-16 units, waiting for the other half.
    high_surrogate: Option<u16>,
    /// The query and the caret before each change, for Ctrl+Z.
    before: Vec<(String, usize)>,
    /// What the last change did, while nothing came between: letters typed or deleted one
    /// after another are taken back together.
    run: Option<Run>,
    /// The query's picture, kept for drawing again while nothing changes, with what it shows.
    glyphs: RefCell<Option<(Shown, Glyphs)>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Run {
    Typing,
    Deleting,
}

/// What a picture of the query shows: the text, its size and the look it's for.
type Shown = (String, u32, bool);
/// Rendered text and the width it takes.
type Glyphs = Option<(Pixmap, u32)>;

/// What a key did to the field.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    /// The query changed: search again.
    Text,
    /// Only how it looks changed: draw again.
    Look,
    None,
}

/// Where a field is drawn and how, in pixels.
pub struct Place {
    /// The text's left edge.
    pub x: f32,
    /// The field's middle, top to bottom.
    pub mid: f32,
    /// The widest the text shows; a longer query shows the part with the caret.
    pub room: f32,
    /// The text's size.
    pub size: f32,
    pub caret_height: f32,
    /// The caret's place while empty, from `x`.
    pub empty_caret: f32,
    /// The placeholder's opacity.
    pub faint: f32,
    pub scale: f32,
}

impl Default for Field {
    fn default() -> Self {
        Self {
            query: String::new(),
            caret_on: true,
            caret: 0,
            anchor: None,
            high_surrogate: None,
            before: Vec::new(),
            run: None,
            glyphs: RefCell::new(None),
        }
    }
}

impl Field {
    /// Starts with `query` typed.
    pub fn with(query: &str) -> Self {
        Self {
            query: query.to_owned(),
            caret: query.len(),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.query.is_empty()
    }

    /// What's selected; None if nothing is.
    fn selection(&self) -> Option<Range<usize>> {
        let anchor = self.anchor?;
        let range = anchor.min(self.caret)..anchor.max(self.caret);
        (!range.is_empty()).then_some(range)
    }

    /// Whether typing replaces the whole query, as after reopening Spotlight.
    pub fn all_selected(&self) -> bool {
        self.selection() == Some(0..self.query.len())
    }

    /// Lets go of the selection, the caret staying where it is.
    pub fn deselect(&mut self) {
        self.anchor = None;
    }

    /// What's typed, unless it's all selected and so about to be replaced.
    pub fn kept(&self) -> &str {
        if self.all_selected() { "" } else { &self.query }
    }

    /// Keeps the query as it is before it changes, unless the change is one more of a `run`.
    fn remember(&mut self, run: Option<Run>) {
        let goes_on = run.is_some() && self.run == run;
        self.run = run;
        if goes_on {
            return;
        }
        if self.before.len() == STEPS {
            self.before.remove(0);
        }
        self.before.push((self.query.clone(), self.caret));
    }

    /// Takes the last change back.
    fn undo(&mut self) -> Change {
        self.run = None;
        while let Some((query, caret)) = self.before.pop() {
            // One that changed nothing isn't worth a press.
            if query != self.query {
                (self.query, self.caret, self.anchor) = (query, caret, None);
                self.caret_on = true;
                return Change::Text;
            }
        }
        Change::None
    }

    /// Takes out what's selected. Returns whether anything was.
    fn take_selection(&mut self) -> bool {
        let selection = self.selection();
        self.anchor = None;
        let Some(selection) = selection else {
            return false;
        };
        self.caret = selection.start;
        self.query.replace_range(selection, "");
        true
    }

    /// Puts `text` in at the caret, in place of what's selected.
    pub fn type_text(&mut self, text: &str) {
        self.take_selection();
        self.query.insert_str(self.caret, text);
        self.caret += text.len();
        self.caret_on = true;
    }

    /// The place a letter, or with `word` a word, from the caret.
    fn beside(&self, right: bool, word: bool) -> usize {
        if right {
            let rest = &self.query[self.caret..];
            let by = if word {
                // Past the word, and the space after it.
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let space = rest[end..].find(|c: char| !c.is_whitespace());
                space.map_or(rest.len(), |space| end + space)
            } else {
                rest.chars().next().map_or(0, char::len_utf8)
            };
            return self.caret + by;
        }
        let before = &self.query[..self.caret];
        if word {
            let end = before.trim_end().len();
            let start = before[..end].rfind(char::is_whitespace);
            return start.map_or(0, |i| {
                i + before[i..].chars().next().map_or(1, char::len_utf8)
            });
        }
        let last = before.chars().next_back().map_or(0, char::len_utf8);
        self.caret - last
    }

    /// Deletes what's selected, or the letter or word on one side of the caret. Returns whether
    /// there was anything.
    fn delete(&mut self, right: bool, word: bool) -> bool {
        self.caret_on = true;
        self.remember(Some(Run::Deleting).filter(|_| self.selection().is_none()));
        if self.take_selection() {
            return true;
        }
        let other = self.beside(right, word);
        let range = other.min(self.caret)..other.max(self.caret);
        let some = !range.is_empty();
        self.caret = range.start;
        self.query.replace_range(range, "");
        some
    }

    /// Moves the caret to `to`, taking the selection along with `select`.
    fn go(&mut self, to: usize, select: bool) {
        if select {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = to;
        self.caret_on = true;
        self.run = None;
    }

    /// Empties the field, as Esc does first; false if it was empty already.
    pub fn clear(&mut self) -> bool {
        if !self.query.is_empty() {
            self.remember(None);
        }
        (self.caret, self.anchor) = (0, None);
        !std::mem::take(&mut self.query).is_empty()
    }

    /// Selects it all, so typing replaces it; nothing to select while it's empty.
    pub fn select_all(&mut self) {
        self.anchor = (!self.query.is_empty()).then_some(0);
        self.caret = self.query.len();
        self.run = None;
    }

    /// Handles a WM_KEYDOWN that moves the caret or deletes after it; None if `key` does
    /// neither.
    pub fn key(&mut self, key: u16) -> Option<Change> {
        let held = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
        self.press(key, held(VK_SHIFT.0), held(VK_CONTROL.0))
    }

    fn press(&mut self, key: u16, shift: bool, ctrl: bool) -> Option<Change> {
        match key {
            k if k == VK_LEFT.0 || k == VK_RIGHT.0 => {
                let right = k == VK_RIGHT.0;
                // Without Shift, a selection is left at the end the key points to.
                let to = match self.selection().filter(|_| !shift && !ctrl) {
                    Some(selection) if right => selection.end,
                    Some(selection) => selection.start,
                    None => self.beside(right, ctrl),
                };
                self.go(to, shift);
            }
            k if k == VK_HOME.0 => self.go(0, shift),
            k if k == VK_END.0 => self.go(self.query.len(), shift),
            k if k == VK_DELETE.0 => {
                return Some(match self.delete(true, ctrl) {
                    true => Change::Text,
                    false => Change::None,
                });
            }
            _ => return None,
        }
        Some(Change::Look)
    }

    /// What Ctrl+C or Ctrl+X, arriving as `unit`, puts on the clipboard; a cut is taken out
    /// too, and then the query has changed.
    pub fn copied(&mut self, unit: u16) -> Option<(String, Change)> {
        if !matches!(unit, COPY | CUT) {
            return None;
        }
        let text = self.query[self.selection()?].to_owned();
        if unit == CUT {
            self.remember(None);
        }
        let cut = unit == CUT && self.take_selection();
        Some((text, if cut { Change::Text } else { Change::None }))
    }

    /// Handles a WM_CHAR. `pasted` is the clipboard's text, read beforehand when `unit` is
    /// [`PASTE`].
    pub fn char(&mut self, unit: u16, pasted: Option<String>) -> Change {
        match unit {
            // Backspace, and Ctrl+Backspace for a word.
            0x08 | 0x7F => {
                if !self.delete(false, unit == 0x7F) {
                    return Change::None;
                }
            }
            UNDO => return self.undo(),
            // Ctrl+A
            0x01 => {
                self.select_all();
                return Change::Look;
            }
            PASTE => match pasted {
                Some(text) if !text.is_empty() => {
                    self.remember(None);
                    self.type_text(&text);
                }
                _ => return Change::None,
            },
            // Return, Esc and Tab are keys; other control characters do nothing.
            0..0x20 => return Change::None,
            0xD800..0xDC00 => {
                self.high_surrogate = Some(unit);
                return Change::None;
            }
            _ => {
                let units = match self.high_surrogate.take() {
                    Some(high) => vec![high, unit],
                    None => vec![unit],
                };
                self.remember(Some(Run::Typing));
                self.type_text(&String::from_utf16_lossy(&units));
            }
        }
        Change::Text
    }

    /// Puts the caret where the pointer is, `x` in pixels along the field at `at`, taking the
    /// selection along with `select`.
    pub fn point_at(&mut self, x: f32, at: &Place, select: bool) {
        let x = x - at.x + self.view(at).0;
        let ends = self.query.char_indices().map(|(i, _)| i);
        let places: Vec<usize> = ends.chain([self.query.len()]).collect();
        // Halved until found: each look lays the whole text out, too slow to do for every letter.
        let after = places
            .partition_point(|&i| self.width_to(i, at) < x)
            .min(places.len() - 1);
        let (left, right) = (places[after.saturating_sub(1)], places[after]);
        let off = |i: usize| (self.width_to(i, at) - x).abs();
        let nearest = if off(left) <= off(right) { left } else { right };
        self.go(nearest, select);
    }

    /// How far the caret's place `i` is into the text, in pixels.
    fn width_to(&self, i: usize, at: &Place) -> f32 {
        let style = crate::text::Style {
            size: at.size,
            bold: false,
        };
        crate::text::place(&self.query, i, &style)
    }

    /// How much of the text is out of view at the left, so that the caret is in it, and where
    /// the caret is in the text.
    fn view(&self, at: &Place) -> (f32, f32) {
        let caret = self.width_to(self.caret, at);
        ((caret - at.room).max(0.0).ceil(), caret)
    }

    /// The query's picture at its full width.
    fn query_glyphs(&self, at: &Place) -> Glyphs {
        let key = (self.query.clone(), at.size.to_bits(), crate::theme::dark());
        let mut kept = self.glyphs.borrow_mut();
        if let Some((shown, glyphs)) = kept.as_ref()
            && *shown == key
        {
            return glyphs.clone();
        }
        let style = crate::text::Style {
            size: at.size,
            bold: false,
        };
        // Pasted text can be of any length; past this nobody reads it.
        let wide = self.width_to(self.query.len(), at).ceil().min(8000.0);
        let glyphs = crate::text::render(&self.query, &style, wide as u32 + 1);
        *kept = Some((key, glyphs.clone()));
        glyphs
    }

    /// Draws the query, or `placeholder` while it's empty, then the caret, with what's selected
    /// marked in the accent.
    pub fn draw(&self, canvas: &mut Pixmap, placeholder: Option<&(Pixmap, u32)>, at: &Place) {
        let (id, s) = (Transform::identity(), at.scale);
        let empty = self.query.is_empty();
        let query = if empty { None } else { self.query_glyphs(at) };
        let (hidden, caret) = if empty { (0.0, 0.0) } else { self.view(at) };
        if let Some(selection) = self.selection() {
            let edge = |i: usize| (self.width_to(i, at) - hidden).clamp(0.0, at.room);
            let (from, to) = (edge(selection.start), edge(selection.end));
            let mark = Rect::from_xywh(
                at.x + from - 1.0 * s,
                at.mid - at.caret_height / 2.0 - 2.0 * s,
                (to - from + 2.0 * s).max(1.0),
                at.caret_height + 4.0 * s,
            );
            if let Some(mark) = mark {
                let paint = crate::render::paint(crate::theme::highlight(150));
                canvas.fill_rect(mark, &paint, id, None);
            }
        }
        if let Some((glyphs, used)) = if empty { placeholder } else { query.as_ref() } {
            let visible = (*used as f32 - hidden).min(at.room).max(1.0);
            let top = (at.mid - glyphs.height() as f32 / 2.0).round();
            let crop = IntRect::from_xywh(hidden as i32, 0, visible.ceil() as u32, glyphs.height());
            if let Some(part) = crop.and_then(|r| glyphs.clone_rect(r)) {
                let opacity = if empty { at.faint } else { 1.0 };
                crate::render::blit_text(canvas, &part, at.x.floor(), top, opacity);
            }
        }
        let end = at.x
            + if empty {
                at.empty_caret
            } else {
                caret - hidden
            };
        // Right after the last letter there's a little room before it.
        let gap = if self.caret == self.query.len() {
            s
        } else {
            0.0
        };
        if self.caret_on
            && self.selection().is_none()
            && let Some(caret) = Rect::from_xywh(
                end + gap,
                at.mid - at.caret_height / 2.0,
                (1.5 * s).max(1.0),
                at.caret_height,
            )
        {
            let paint = crate::render::paint(crate::theme::focus());
            canvas.fill_rect(caret, &paint, id, None);
        }
    }
}

/// What's pasted into a field of `text`: its first line that says something.
fn first_line(text: &str) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or("").trim().chars().take(PASTED);
    // A tab, as between two cells of a table, is a space here.
    line.map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The clipboard's text, its first line only, for pasting into a field. Read it with nothing
/// borrowed.
pub fn clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|data| {
            let memory = HGLOBAL(data.0);
            let start = GlobalLock(memory).cast::<u16>();
            if start.is_null() {
                return None;
            }
            // Up to the zero at its end, which an app can have forgotten.
            let most = GlobalSize(memory) / 2;
            let mut len = 0;
            while len < most && *start.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(start, len));
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text.map(|text| first_line(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_deleting_and_replacing_a_selection() {
        let mut field = Field::default();
        for unit in "visual studio".encode_utf16() {
            assert_eq!(field.char(unit, None), Change::Text);
        }
        assert_eq!(field.char(0x7F, None), Change::Text);
        assert_eq!(field.query, "visual ");
        assert_eq!(field.char(0x08, None), Change::Text);
        assert_eq!(field.query, "visual");
        assert_eq!(field.char(0x01, None), Change::Look);
        assert_eq!(field.kept(), "");
        assert_eq!(field.char(PASTE, Some("code".into())), Change::Text);
        assert_eq!(field.query, "code");
        // An emoji arrives in two halves.
        let halves: Vec<u16> = "🙂".encode_utf16().collect();
        assert_eq!(field.char(halves[0], None), Change::None);
        assert_eq!(field.char(halves[1], None), Change::Text);
        assert_eq!(field.query, "code🙂");
        assert!(field.clear());
        assert!(!field.clear());
    }

    /// The query with the caret as a bar, and what's selected in brackets.
    fn seen(field: &Field) -> String {
        let mut text = field.query.clone();
        match field.selection() {
            Some(range) => {
                text.insert(range.end, ']');
                text.insert(range.start, '[');
            }
            None => text.insert(field.caret, '|'),
        }
        text
    }

    #[test]
    fn the_caret_goes_by_letters_and_words_and_typing_goes_in_there() {
        let (left, right, home, end) = (VK_LEFT.0, VK_RIGHT.0, VK_HOME.0, VK_END.0);
        let mut field = Field::with("big naïve 🙂 dog");
        let mut press = |key: u16, shift: bool, ctrl: bool| {
            assert_eq!(field.press(key, shift, ctrl), Some(Change::Look));
            seen(&field)
        };
        assert_eq!(press(left, false, false), "big naïve 🙂 do|g");
        assert_eq!(press(left, false, true), "big naïve 🙂 |dog");
        assert_eq!(press(left, false, false), "big naïve 🙂| dog");
        assert_eq!(press(left, false, false), "big naïve |🙂 dog");
        assert_eq!(press(left, false, true), "big |naïve 🙂 dog");
        assert_eq!(press(right, false, false), "big n|aïve 🙂 dog");
        assert_eq!(press(right, false, true), "big naïve |🙂 dog");
        assert_eq!(press(home, false, false), "|big naïve 🙂 dog");
        assert_eq!(press(left, false, false), "|big naïve 🙂 dog");
        assert_eq!(press(end, false, false), "big naïve 🙂 dog|");
        assert_eq!(press(right, false, true), "big naïve 🙂 dog|");
        // Selecting, and leaving the selection by either end.
        assert_eq!(press(left, true, true), "big naïve 🙂 [dog]");
        assert_eq!(press(left, true, false), "big naïve 🙂[ dog]");
        assert_eq!(press(right, false, false), "big naïve 🙂 dog|");
        assert_eq!(press(home, true, false), "[big naïve 🙂 dog]");
        assert_eq!(press(left, false, false), "|big naïve 🙂 dog");
        assert_eq!(press(right, false, true), "big |naïve 🙂 dog");
        field.type_text("old ");
        assert_eq!(seen(&field), "big old |naïve 🙂 dog");
        assert_eq!(field.press(VK_DELETE.0, false, true), Some(Change::Text));
        assert_eq!(seen(&field), "big old |🙂 dog");
        assert_eq!(field.char(0x7F, None), Change::Text);
        assert_eq!(seen(&field), "big |🙂 dog");
        assert_eq!(field.press(VK_DELETE.0, false, false), Some(Change::Text));
        assert_eq!(seen(&field), "big | dog");
        assert_eq!(field.press(0x41, false, false), None);
    }

    #[test]
    fn a_selection_is_copied_cut_and_typed_over() {
        let mut field = Field::with("one two");
        assert_eq!(field.copied(COPY), None);
        field.press(VK_LEFT.0, true, true);
        assert_eq!(field.copied(COPY), Some(("two".into(), Change::None)));
        assert!(!field.all_selected());
        assert_eq!(field.copied(CUT), Some(("two".into(), Change::Text)));
        assert_eq!(seen(&field), "one |");
        field.select_all();
        assert!(field.all_selected());
        field.type_text("x");
        assert_eq!(seen(&field), "x|");
        // Deleting at the very end changes nothing.
        assert_eq!(field.press(VK_DELETE.0, false, false), Some(Change::None));
    }

    #[test]
    fn changes_are_taken_back_one_after_another() {
        let mut field = Field::default();
        let type_in = |field: &mut Field, text: &str| {
            for unit in text.encode_utf16() {
                field.char(unit, None);
            }
        };
        assert_eq!(field.char(UNDO, None), Change::None);
        type_in(&mut field, "chrome tabs");
        // A word deleted, then letters: both are one step.
        field.char(0x7F, None);
        field.char(0x08, None);
        field.char(0x08, None);
        assert_eq!(seen(&field), "chrom|");
        field.press(VK_HOME.0, false, false);
        type_in(&mut field, "my ");
        assert_eq!(seen(&field), "my |chrom");
        assert_eq!(field.char(UNDO, None), Change::Text);
        assert_eq!(seen(&field), "|chrom");
        field.char(UNDO, None);
        assert_eq!(seen(&field), "chrome tabs|");
        // Typing over all of it, cutting, pasting and emptying come back too.
        field.select_all();
        type_in(&mut field, "x");
        field.char(UNDO, None);
        assert_eq!(seen(&field), "chrome tabs|");
        field.select_all();
        field.copied(CUT);
        field.char(PASTE, Some("edge".into()));
        field.clear();
        for was in ["edge|", "|", "chrome tabs|"] {
            assert_eq!(field.char(UNDO, None), Change::Text);
            assert_eq!(seen(&field), was);
        }
        // Copying and a Backspace with nothing to delete change nothing, and aren't steps.
        field.select_all();
        field.copied(COPY);
        field.press(VK_HOME.0, false, false);
        assert_eq!(field.char(0x08, None), Change::None);
        field.char(UNDO, None);
        assert_eq!(
            (seen(&field), field.char(UNDO, None)),
            ("|".to_owned(), Change::None)
        );
        // No more is kept than that.
        for _ in 0..3 * STEPS {
            field.char(PASTE, Some("a".into()));
        }
        assert_eq!(field.before.len(), STEPS);
    }

    #[test]
    fn the_first_line_that_says_something_is_pasted() {
        for (text, line) in [
            ("chrome", "chrome"),
            ("\r\n  report.pdf \r\nmore", "report.pdf"),
            ("a\tb\r\n", "a b"),
            (" \n\n", ""),
            ("", ""),
        ] {
            assert_eq!(first_line(text), line, "{text:?}");
        }
        assert_eq!(first_line(&"x".repeat(1 << 20)).len(), PASTED);
        // With nothing to paste, what's selected stays.
        let mut field = Field::with("kept");
        field.select_all();
        assert_eq!(field.char(PASTE, Some(String::new())), Change::None);
        assert_eq!(field.query, "kept");
    }

    #[test]
    fn a_click_puts_the_caret_between_the_nearest_letters() {
        let at = Place {
            x: 50.0,
            mid: 20.0,
            room: 200.0,
            size: 22.0,
            caret_height: 24.0,
            empty_caret: 0.0,
            faint: 0.5,
            scale: 1.0,
        };
        let mut field = Field::with("spotlight");
        for i in 0..=9 {
            let x = at.x + field.width_to(i, &at);
            field.point_at(x + 1.0, &at, false);
            assert_eq!(field.caret, i);
        }
        field.point_at(0.0, &at, false);
        assert_eq!(field.caret, 0);
        // A text longer than its room: the caret stays in view, wherever it goes.
        let mut long = Field::with(&"many words ".repeat(12));
        for key in [VK_END.0, VK_LEFT.0, VK_HOME.0, VK_RIGHT.0] {
            long.press(key, false, true);
            let (hidden, caret) = long.view(&at);
            assert!((0.0..=at.room).contains(&(caret - hidden)));
        }
        let mut canvas = Pixmap::new(300, 40).unwrap();
        long.draw(&mut canvas, None, &at);
        assert!(canvas.pixels().iter().any(|p| p.alpha() > 0));
    }
}
