//! The sizes Macbar's menus and panels share, in points, and the controls they have in common,
//! so that everything looks made by one hand. After macOS, whose text styles are 10 to 22.

use tiny_skia::{Color, Pixmap};

use crate::render::fill_rounded;

/// The corners of the large panels and Control Center's tiles, of cards and small panels, and
/// of menus and dialogs.
pub const PANEL_RADIUS: f32 = 27.0;
pub const CARD_RADIUS: f32 = 18.0;
pub const MENU_RADIUS: f32 = 13.0;

/// The text of a search field, of most things, of what stands under them, and of notes.
pub const FIELD_TEXT: f32 = 22.0;
pub const BODY_TEXT: f32 = 13.0;
pub const LABEL_TEXT: f32 = 12.0;
pub const NOTE_TEXT: f32 = 11.0;

/// A switch, and the knob in it.
pub const SWITCH: (f32, f32) = (36.0, 18.0);
const SWITCH_KNOB: (f32, f32) = (20.0, 14.0);
/// A slider's track, and its knob.
const TRACK: f32 = 6.0;
const KNOB: (f32, f32) = (22.0, 14.0);

/// A switch with its left edge at `left`, centred on `mid`, at screen scale `s`.
pub fn switch(canvas: &mut Pixmap, left: f32, mid: f32, s: f32, on: bool) {
    let (w, h) = (SWITCH.0 * s, SWITCH.1 * s);
    let track = if on {
        crate::theme::accent_switch(255)
    } else {
        crate::theme::ink(60)
    };
    fill_rounded(canvas, left, mid - h / 2.0, w, h, h / 2.0, track);
    let (kw, kh) = (SWITCH_KNOB.0 * s, SWITCH_KNOB.1 * s);
    let inset = (h - kh) / 2.0;
    let x = left + if on { w - inset - kw } else { inset };
    let shade = Color::from_rgba8(0, 0, 0, 50);
    let y = mid - kh / 2.0;
    let round = kh / 2.0;
    fill_rounded(canvas, x - 0.5 * s, y + 0.5 * s, kw + s, kh, round, shade);
    fill_rounded(canvas, x, y, kw, kh, round, Color::WHITE);
}

/// A slider from `left`, `w` wide and centred on `mid`: a thin track filled as far as `value`,
/// from 0 to 1, with a knob, a capsule as macOS's, while it's `held`.
pub fn slider(
    canvas: &mut Pixmap,
    (left, w, mid): (f32, f32, f32),
    s: f32,
    value: f32,
    held: bool,
) {
    // Whole pixels, so its edges stay sharp.
    let h = (TRACK * s).round();
    let top = (mid - h / 2.0).round();
    // Fainter in light, where the accent stands out less from grey.
    let track = crate::theme::ink(crate::theme::pick(50, 34));
    fill_rounded(canvas, left, top, w, h, h / 2.0, track);
    if value > 0.0 {
        let filled = (value * w).max(h);
        let colour = crate::theme::pick(Color::WHITE, crate::theme::accent_switch(255));
        fill_rounded(canvas, left, top, filled, h, h / 2.0, colour);
    }
    if held {
        let (wide, tall) = (KNOB.0 * s, KNOB.1 * s);
        let (x, y) = (left + value * w - wide / 2.0, top + (h - tall) / 2.0);
        let rim = Color::from_rgba8(0, 0, 0, 50);
        let o = 0.75 * s;
        let (rw, rh) = (wide + 2.0 * o, tall + 2.0 * o);
        fill_rounded(canvas, x - o, y - o, rw, rh, wide, rim);
        fill_rounded(canvas, x, y, wide, tall, wide, Color::WHITE);
    }
}
