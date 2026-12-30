//! The sizes Macbar's menus and panels share, in points, and the controls they have in common,
//! so that everything looks made by one hand. After macOS, whose text styles are 10 to 22.

use tiny_skia::{Color, Pixmap, Stroke};

use crate::render::{Canvas, fill_rounded, paint, rounded_rect};

/// The corners of the large panels, of the groups of rows on them, of their buttons and of
/// the marked row of a list; of cards and small panels; and of menus and dialogs, and the
/// marked item in a menu.
pub const PANEL_RADIUS: f32 = 27.0;
pub const GROUP_RADIUS: f32 = 17.0;
pub const BUTTON_RADIUS: f32 = 15.0;
pub const ROW_RADIUS: f32 = 11.0;
pub const CARD_RADIUS: f32 = 21.0;
pub const MENU_RADIUS: f32 = 15.0;
pub const ITEM_RADIUS: f32 = 9.0;

/// Between a panel's edge and what's on it, and between its groups.
pub const INSET: f32 = 12.0;
pub const GAP: f32 = 8.0;

/// The text of a search field, of most things, of what stands under them, and of notes.
pub const FIELD_TEXT: f32 = 22.0;
pub const BODY_TEXT: f32 = 13.0;
pub const LABEL_TEXT: f32 = 12.0;
pub const NOTE_TEXT: f32 = 11.0;

/// Shared metrics for the smaller windows, including their hit areas.
pub const DIALOG_TITLE: f32 = 16.0;
pub const ACTION_HEIGHT: f32 = 32.0;
pub const ACTION_RADIUS: f32 = 11.0;

/// A switch, and the room round the knob in it.
pub const SWITCH: (f32, f32) = (36.0, 20.0);
const SWITCH_INSET: f32 = 2.0;
/// A slider's track, and its round knob.
const TRACK: f32 = 6.0;
pub const KNOB: f32 = 16.0;

/// A switch with its left edge at `left`, centred on `mid`, at screen scale `s`.
pub fn switch(canvas: &mut Pixmap, left: f32, mid: f32, s: f32, on: bool) {
    let (w, h) = (SWITCH.0 * s, SWITCH.1 * s);
    let track = if on {
        crate::theme::accent_switch(255)
    } else {
        crate::theme::ink(60)
    };
    fill_rounded(canvas, left, mid - h / 2.0, w, h, h / 2.0, track);
    let inset = SWITCH_INSET * s;
    let r = h / 2.0 - inset;
    let x = left + if on { w - inset - r } else { inset + r };
    knob(canvas, x, mid, r, s);
}

/// A white knob at `(cx, cy)`, with a fine edge and a little shadow under it.
fn knob(canvas: &mut Pixmap, cx: f32, cy: f32, r: f32, s: f32) {
    let shade = |alpha| Color::from_rgba8(0, 0, 0, alpha);
    for (grow, down, alpha) in [(1.6, 1.4, 12), (0.9, 0.9, 20), (0.5, 0.0, 26)] {
        crate::render::circle(canvas, cx, cy + down * s, r + grow * s, shade(alpha));
    }
    crate::render::circle(canvas, cx, cy, r, Color::WHITE);
}

/// The value at `x` along a slider from `left`, `w` wide: its knob's middle follows the pointer,
/// and never leaves the track.
pub fn slider_at(x: f32, left: f32, w: f32, s: f32) -> f32 {
    let knob = KNOB * s;
    ((x - left - knob / 2.0) / (w - knob).max(1.0)).clamp(0.0, 1.0)
}

/// A slider from `left`, `w` wide and centred on `mid`: a thin track filled as far as `value`,
/// from 0 to 1, up to its knob.
pub fn slider(canvas: &mut Pixmap, (left, w, mid): (f32, f32, f32), s: f32, value: f32) {
    // Whole pixels, so its edges stay sharp.
    let h = (TRACK * s).round();
    let top = (mid - h / 2.0).round();
    fill_rounded(canvas, left, top, w, h, h / 2.0, crate::theme::track());
    let at = KNOB / 2.0 * s + value * (w - KNOB * s);
    let colour = crate::theme::pick(Color::WHITE, crate::theme::accent_switch(255));
    fill_rounded(canvas, left, top, at, h, h / 2.0, colour);
    knob(canvas, left + at, top + h / 2.0, KNOB / 2.0 * s, s);
}

/// Round what the keyboard is on: a line with a little room between it and the rectangle at
/// `(x, y)`, whose corners are `r`.
pub fn focus_ring(canvas: &mut Pixmap, (x, y, w, h): (f32, f32, f32, f32), r: f32, s: f32) {
    let (gap, width) = (1.0 * s, 2.0 * s);
    let out = gap + width / 2.0;
    if let Some(ring) = rounded_rect(x - out, y - out, w + 2.0 * out, h + 2.0 * out, r + out) {
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        canvas.stroke_shape(&ring, &paint(crate::theme::focus()), &stroke);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sliders_knob_is_where_the_pointer_took_it_and_stays_on_the_track() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            let (left, w) = (14.0 * s, 300.0 * s);
            assert_eq!(slider_at(left - 50.0, left, w, s), 0.0);
            assert_eq!(slider_at(left + w + 50.0, left, w, s), 1.0);
            let x = left + 100.0 * s;
            let value = slider_at(x, left, w, s);
            let knob = left + KNOB / 2.0 * s + value * (w - KNOB * s);
            assert!((knob - x).abs() < 0.01);
        }
    }
}
