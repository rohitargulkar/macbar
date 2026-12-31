//! The sizes Macbar's menus and panels share, in points, and the controls they have in common,
//! so that everything looks made by one hand. After macOS, whose text styles are 10 to 22.

use tiny_skia::{
    Color, GradientStop, LinearGradient, Path, Pixmap, Point, SpreadMode, Stroke, Transform,
};

use crate::render::{Canvas, fill_rounded, paint, rounded_rect};

/// The corners of the large panels, of the groups of rows on them, of their buttons and of
/// the marked row of a list; of cards and small panels; and of menus and dialogs, and the
/// marked item in a menu.
pub const PANEL_RADIUS: f32 = 27.0;
pub const GROUP_RADIUS: f32 = 14.0;
pub const BUTTON_RADIUS: f32 = 14.0;
pub const ROW_RADIUS: f32 = 10.0;
pub const CARD_RADIUS: f32 = 22.0;
pub const MENU_RADIUS: f32 = 17.0;
pub const ITEM_RADIUS: f32 = 11.0;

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
pub const SWITCH: (f32, f32) = (32.0, 19.0);
const SWITCH_INSET: f32 = 2.5;
/// How wide a switch's knob is, and while it's held.
const SWITCH_KNOB: f32 = 14.0;
const SWITCH_HELD: f32 = 17.0;
/// How thick a slider's track is, and how big its knob.
const TRACK: f32 = 5.0;
pub const KNOB: f32 = 14.0;

/// The light on a sheet of glass, which falls on it from the top left: white, as (how far
/// along, in dark, in light).
pub const WASH: [(f32, u8, u8); 3] = [(0.0, 31, 79), (0.55, 0, 0), (1.0, 9, 9)];
/// The fine line inside a sheet's upper edge and its lower one, in dark and in light: how
/// strong, and how thick in points.
pub const UPPER_EDGE: ((u8, u8), f32) = ((115, 237), 0.75);
pub const LOWER_EDGE: ((u8, u8), f32) = ((54, 54), 0.5);

/// Where `WASH` begins and ends on a sheet `w` by `h`, from its top left: along a line that
/// leans as CSS's 152 degrees do, as long as it takes to reach the corners.
pub fn wash_line(w: f32, h: f32) -> ((f32, f32), (f32, f32)) {
    let (sin, cos) = 152f32.to_radians().sin_cos();
    let (x, y) = (sin, -cos);
    let half = (w * x + h * y) / 2.0;
    let (cx, cy) = (w / 2.0, h / 2.0);
    (
        (cx - half * x, cy - half * y),
        (cx + half * x, cy + half * y),
    )
}

/// How strong an edge is as a line a whole pixel thick, at scale `s`, in dark or in light.
pub fn edge_light(((on_dark, on_light), thick): ((u8, u8), f32), s: f32, dark: bool) -> u8 {
    let strong = f32::from(if dark { on_dark } else { on_light });
    (strong * (thick * s).min(1.0)).round() as u8
}

fn gradient(stops: Vec<(f32, f32)>, from: Point, to: Point) -> Option<tiny_skia::Paint<'static>> {
    let stops = stops
        .into_iter()
        .map(|(at, alpha)| {
            let white = Color::from_rgba8(255, 255, 255, alpha.clamp(0.0, 255.0) as u8);
            GradientStop::new(at, white)
        })
        .collect();
    Some(tiny_skia::Paint {
        shader: LinearGradient::new(from, to, stops, SpreadMode::Pad, Transform::identity())?,
        ..tiny_skia::Paint::default()
    })
}

/// The edge of `shape`, which fills the rectangle at `(x, y)`: a fine line of light along its
/// top that fades round its corners, and a fainter one along its bottom, `share` as strong as a
/// panel's.
pub fn lit_edge(
    canvas: &mut Pixmap,
    shape: &Path,
    (_, y, w, h): (f32, f32, f32, f32),
    s: f32,
    share: f32,
) {
    let dark = crate::theme::dark();
    let round = (PANEL_RADIUS * s).min(w / 2.0).min(h / 2.0) / h.max(1.0);
    let stops = vec![
        (0.0, f32::from(edge_light(UPPER_EDGE, s, dark)) * share),
        (round, 0.0),
        (1.0 - round, 0.0),
        (1.0, f32::from(edge_light(LOWER_EDGE, s, dark)) * share),
    ];
    let (from, to) = (Point::from_xy(0.0, y), Point::from_xy(0.0, y + h));
    if let Some(paint) = gradient(stops, from, to) {
        let stroke = Stroke {
            width: (UPPER_EDGE.1 * s).max(1.0),
            ..Stroke::default()
        };
        canvas.stroke_shape(shape, &paint, &stroke);
    }
}

/// The light on the face of `shape`, which fills the rectangle at `(x, y)`.
#[cfg(test)]
pub fn wash(canvas: &mut Pixmap, shape: &Path, (x, y, w, h): (f32, f32, f32, f32)) {
    let (from, to) = wash_line(w, h);
    let at = |(px, py): (f32, f32)| Point::from_xy(x + px, y + py);
    let stops = WASH
        .iter()
        .map(|&(along, dark, light)| (along, f32::from(crate::theme::pick(dark, light))))
        .collect();
    if let Some(paint) = gradient(stops, at(from), at(to)) {
        canvas.fill_shape(shape, &paint);
    }
}

/// A flat piece of a panel, such as a button: `fill`, with corners of `r` pixels and no edge
/// of its own.
pub fn piece(canvas: &mut Pixmap, (x, y, w, h): (f32, f32, f32, f32), r: f32, fill: Color) {
    if let Some(shape) = rounded_rect(x, y, w, h, r) {
        canvas.fill_shape(&shape, &paint(fill));
    }
}

/// A switch with its left edge at `left`, centred on `mid`, at screen scale `s`.
pub fn switch(canvas: &mut Pixmap, left: f32, mid: f32, s: f32, on: bool) {
    switch_held(canvas, (left, mid), s, on, false);
}

/// The same, its knob wider while it's `held`.
pub fn switch_held(canvas: &mut Pixmap, (left, mid): (f32, f32), s: f32, on: bool, held: bool) {
    let (w, h) = (SWITCH.0 * s, SWITCH.1 * s);
    let track = if on {
        crate::theme::active()
    } else {
        crate::theme::off()
    };
    fill_rounded(canvas, left, mid - h / 2.0, w, h, h / 2.0, track);
    let inset = SWITCH_INSET * s;
    let (wide, tall) = (
        if held { SWITCH_HELD } else { SWITCH_KNOB } * s,
        h - 2.0 * inset,
    );
    let x = left + if on { w - inset - wide } else { inset } + wide / 2.0;
    let colour = if on {
        crate::theme::on_active()
    } else {
        Color::WHITE
    };
    knob(canvas, (x, mid), (wide, tall), s, colour);
}

/// A pill of `colour` with its middle at `(cx, cy)`, with a little shadow under it.
fn knob(canvas: &mut Pixmap, (cx, cy): (f32, f32), (w, h): (f32, f32), s: f32, colour: Color) {
    let mut pill = |grow: f32, down: f32, colour| {
        let (w, h) = (w + 2.0 * grow * s, h + 2.0 * grow * s);
        let (x, y) = (cx - w / 2.0, cy + down * s - h / 2.0);
        fill_rounded(canvas, x, y, w, h, h / 2.0, colour);
    };
    for (grow, down, alpha) in [(1.6, 1.2, 9), (0.9, 0.9, 17), (0.3, 0.4, 24)] {
        pill(grow, down, Color::from_rgba8(0, 0, 0, alpha));
    }
    pill(0.0, 0.0, colour);
}

/// The value at `x` along a slider from `left`, `w` wide: its knob's middle follows the pointer,
/// and never leaves the track.
pub fn slider_at(x: f32, left: f32, w: f32, s: f32) -> f32 {
    let knob = KNOB * s;
    ((x - left - knob / 2.0) / (w - knob).max(1.0)).clamp(0.0, 1.0)
}

/// A slider from `left`, `w` wide and centred on `mid`: a thin track filled as far as `value`,
/// from 0 to 1, up to its knob.
pub fn slider(canvas: &mut Pixmap, place: (f32, f32, f32), s: f32, value: f32) {
    slider_with(canvas, place, s, value, KNOB);
}

/// The same with its knob `size` points across: a little more under the pointer, and less while
/// it's held.
pub fn slider_with(
    canvas: &mut Pixmap,
    (left, w, mid): (f32, f32, f32),
    s: f32,
    value: f32,
    size: f32,
) {
    // Whole pixels, so its edges stay sharp.
    let h = (TRACK * s).round();
    let top = (mid - h / 2.0).round();
    fill_rounded(canvas, left, top, w, h, h / 2.0, crate::theme::track());
    let at = KNOB / 2.0 * s + value * (w - KNOB * s);
    fill_rounded(canvas, left, top, at, h, h / 2.0, crate::theme::active());
    let round = (size * s, size * s);
    knob(canvas, (left + at, top + h / 2.0), round, s, Color::WHITE);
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
