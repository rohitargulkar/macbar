//! The sizes Macbar's menus and panels share, in points, and the controls they have in common,
//! so that everything looks made by one hand. After macOS, whose text styles are 10 to 22.

use tiny_skia::{
    Color, GradientStop, LinearGradient, Path, Pixmap, Point, Shader, SpreadMode, Stroke, Transform,
};

use crate::render::{Canvas, fill_rounded, paint, rounded_rect};

/// The corners of the large panels, of the groups of rows on them, of their buttons and of
/// the marked row of a list; of cards and small panels; and of menus and dialogs, and the
/// marked item in a menu.
pub const PANEL_RADIUS: f32 = 32.0;
pub const GROUP_RADIUS: f32 = 20.0;
pub const BUTTON_RADIUS: f32 = 20.0;
pub const ROW_RADIUS: f32 = 14.0;
pub const CARD_RADIUS: f32 = 24.0;
pub const MENU_RADIUS: f32 = 18.0;
pub const ITEM_RADIUS: f32 = 12.0;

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
pub const ACTION_RADIUS: f32 = 16.0;

/// A switch, and the room round the knob in it.
pub const SWITCH: (f32, f32) = (44.0, 22.0);
const SWITCH_INSET: f32 = 2.0;
/// A slider's track, and how wide and tall its knob is: a pill, as a switch's.
const TRACK: f32 = 6.0;
pub const KNOB: f32 = 26.0;

const KNOB_TALL: f32 = 17.0;
/// How wide a switch's knob is of the switch.
const SWITCH_KNOB: f32 = 0.6;

/// How bright the edge of a sheet of glass is from its top left corner to its bottom right one,
/// as (how far along, in dark, in light): the light falls on it from above, and comes out again
/// at the far corner.
pub const EDGE: [(f32, u8, u8); 5] = [
    (0.0, 165, 255),
    (0.22, 74, 200),
    (0.5, 30, 120),
    (0.78, 48, 150),
    (1.0, 118, 235),
];
/// The light on the face of a sheet, from its top down.
pub const SHEEN: [(f32, u8, u8); 3] = [(0.0, 24, 74), (0.42, 5, 14), (1.0, 0, 0)];

/// White along `stops`, each at `share` of its strength.
fn light(stops: &[(f32, u8, u8)], from: Point, to: Point, share: f32) -> Option<Shader<'static>> {
    let stops = stops
        .iter()
        .map(|&(at, dark, light)| {
            let alpha = f32::from(crate::theme::pick(dark, light)) * share;
            let white = Color::from_rgba8(255, 255, 255, alpha.min(255.0) as u8);
            GradientStop::new(at, white)
        })
        .collect();
    LinearGradient::new(from, to, stops, SpreadMode::Pad, Transform::identity())
}

/// The edge of `shape`, which fills the rectangle at `(x, y)`, catching the light as glass does,
/// `share` as much as a panel's.
pub fn lit_edge(
    canvas: &mut Pixmap,
    shape: &Path,
    (x, y, w, h): (f32, f32, f32, f32),
    s: f32,
    share: f32,
) {
    let (from, to) = (Point::from_xy(x, y), Point::from_xy(x + w, y + h));
    if let Some(shader) = light(&EDGE, from, to, share) {
        let paint = tiny_skia::Paint {
            shader,
            ..tiny_skia::Paint::default()
        };
        let stroke = Stroke {
            width: s.max(1.0),
            ..Stroke::default()
        };
        canvas.stroke_shape(shape, &paint, &stroke);
    }
}

/// The light on the upper part of `shape`, `share` as much as on a panel.
pub fn sheen(canvas: &mut Pixmap, shape: &Path, (y, h): (f32, f32), share: f32) {
    let (from, to) = (Point::from_xy(0.0, y), Point::from_xy(0.0, y + h));
    if let Some(shader) = light(&SHEEN, from, to, share) {
        let paint = tiny_skia::Paint {
            shader,
            ..tiny_skia::Paint::default()
        };
        canvas.fill_shape(shape, &paint);
    }
}

/// A piece of glass on a panel, such as a button or a group of rows: `fill`, with a little light
/// on it and round its edge. `r` is its corners', in pixels.
pub fn piece(canvas: &mut Pixmap, (x, y, w, h): (f32, f32, f32, f32), r: f32, s: f32, fill: Color) {
    if let Some(shape) = rounded_rect(x, y, w, h, r) {
        canvas.fill_shape(&shape, &paint(fill));
        sheen(canvas, &shape, (y, h), 0.6);
    }
    let half = s.max(1.0) / 2.0;
    let inside = (x + half, y + half, w - 2.0 * half, h - 2.0 * half);
    if let Some(edge) = rounded_rect(inside.0, inside.1, inside.2, inside.3, r - half) {
        lit_edge(canvas, &edge, inside, s, 0.3);
    }
}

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
    let (wide, tall) = (w * SWITCH_KNOB, h - 2.0 * inset);
    let x = left + if on { w - inset - wide } else { inset } + wide / 2.0;
    knob(canvas, (x, mid), (wide, tall), s);
}

/// A white pill with its middle at `(cx, cy)`, with a fine edge and a little shadow under it.
fn knob(canvas: &mut Pixmap, (cx, cy): (f32, f32), (w, h): (f32, f32), s: f32) {
    let mut pill = |grow: f32, down: f32, colour| {
        let (w, h) = (w + 2.0 * grow * s, h + 2.0 * grow * s);
        let (x, y) = (cx - w / 2.0, cy + down * s - h / 2.0);
        fill_rounded(canvas, x, y, w, h, h / 2.0, colour);
    };
    for (grow, down, alpha) in [(2.2, 2.0, 9), (1.3, 1.2, 16), (0.5, 0.2, 26)] {
        pill(grow, down, Color::from_rgba8(0, 0, 0, alpha));
    }
    pill(0.0, 0.0, Color::WHITE);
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
    let size = (KNOB * s, KNOB_TALL * s);
    knob(canvas, (left + at, top + h / 2.0), size, s);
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
