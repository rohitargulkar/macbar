//! What the open island draws of something under way, after Apple's Live Activities: a gauge of
//! ticks for what runs down or up, and a way with a mark that travels along it. Still pictures,
//! drawn with the rest of the pill as its figures change, so they cost nothing in between.

use std::time::Instant;

use tiny_skia::{
    BlendMode, Color, GradientStop, LinearGradient, Paint, Pixmap, Point, RadialGradient, Rect,
    SpreadMode, Transform,
};

use super::colour;
use crate::render::{Canvas, circle, fill_rounded, rounded_rect};

type Ink = (u8, u8, u8);

/// A tick's thickness and the room to the next one, in units.
const TICK: f32 = 4.0;
const APART: f32 = 3.6;

/// Seconds in a time left as "4:59" or "1:02:03".
pub(super) fn seconds(left: &str) -> Option<u32> {
    left.split(':')
        .try_fold(0, |sum, part| Some(sum * 60 + part.parse::<u32>().ok()?))
}

/// How long the timer is, as far as can be told from the times it had left.
#[derive(Clone, Copy)]
pub(super) struct Timed {
    pub(super) longest: u32,
    left: u32,
    at: Instant,
}

impl Timed {
    /// `known`, now that the timer has `left` seconds to go. One that has more than before, or
    /// has lost more than the time that went by, is another timer, as long as it has left.
    pub(super) fn seen(known: Option<Self>, left: u32, at: Instant) -> Self {
        let longest = known
            .filter(|known| {
                let went_by = at.saturating_duration_since(known.at).as_secs() as u32;
                // Started seconds count whole, on both sides.
                left <= known.left && known.left - left <= went_by.saturating_add(2)
            })
            .map_or(left, |known| known.longest);
        Self { longest, left, at }
    }
}

/// Ticks from `from` to `to`, `tall` high round `cy`, lit in `ink` as far as `share`: dimmer at
/// the start and brightest at the end that moves.
pub(super) fn gauge(
    canvas: &mut Pixmap,
    (from, to): (f32, f32),
    (cy, tall): (f32, f32),
    s: f32,
    share: f32,
    ink: Ink,
) {
    let room = (to - from) / s;
    let count = ((room + APART) / (TICK + APART)).floor().max(1.0) as usize;
    // Spread to the very ends.
    let step = match count {
        1 => 0.0,
        _ => (room - TICK) / (count - 1) as f32,
    };
    let share = share.clamp(0.0, 1.0);
    let lit = share * count as f32;
    for i in 0..count {
        let x = from + i as f32 * step * s;
        // The tick that's passing is lit in part.
        let on = (lit - i as f32).clamp(0.0, 1.0);
        let near = if lit > 0.0 {
            (i as f32 + 1.0) / lit.max(1.0)
        } else {
            0.0
        };
        let glow = 0.42 + 0.58 * near.min(1.0);
        // As tall at the middle of the gauge as at its ends: only the light tells.
        let (w, h) = (TICK * s, tall * s);
        let y = cy - h / 2.0;
        fill_rounded(canvas, x, y, w, h, w / 2.0, colour((255, 255, 255), 0.17));
        if on > 0.0 {
            fill_rounded(canvas, x, y, w, h, w / 2.0, colour(ink, glow * on));
        }
    }
}

/// A way from `from` to `to` along `cy`, gone as far as `share`, from `start` to `ink` in
/// colour, with a bright mark where it has got to.
pub(super) fn way(
    canvas: &mut Pixmap,
    (from, to): (f32, f32),
    cy: f32,
    s: f32,
    share: f32,
    (start, ink): (Ink, Ink),
) {
    let thick = 8.0 * s;
    let (y, wide) = (cy - thick / 2.0, to - from);
    fill_rounded(canvas, from, y, wide, thick, thick / 2.0, colour(ink, 0.26));
    let gone = (wide * share.clamp(0.0, 1.0)).max(thick);
    let whole = |ink| colour(ink, 1.0);
    let shader = LinearGradient::new(
        Point::from_xy(from, 0.0),
        Point::from_xy(from + gone, 0.0),
        vec![
            GradientStop::new(0.0, whole(start)),
            GradientStop::new(1.0, whole(ink)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    );
    if let (Some(shader), Some(line)) = (shader, rounded_rect(from, y, gone, thick, thick / 2.0)) {
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        canvas.fill_shape(&line, &paint);
    }
    let x = from + gone - thick / 2.0;
    for (r, alpha) in [(11.0, 0.14), (8.6, 0.3)] {
        circle(canvas, x, cy, r * s, colour(ink, alpha));
    }
    circle(canvas, x, cy, 5.6 * s, Color::WHITE);
}

/// Light of colour `ink` in the glass round `(cx, cy)`, gone `reach` away. Only what's drawn on
/// `canvas` already takes it on.
pub(super) fn glow(canvas: &mut Pixmap, (cx, cy): (f32, f32), reach: f32, ink: Ink, strength: f32) {
    let middle = Point::from_xy(cx, cy);
    let stops = [(0.0, 1.0), (0.35, 0.55), (0.7, 0.15), (1.0, 0.0)]
        .map(|(at, share)| GradientStop::new(at, colour(ink, strength * share)))
        .to_vec();
    let to = Transform::identity();
    let shader = RadialGradient::new(middle, 0.0, middle, reach, stops, SpreadMode::Pad, to);
    let whole = Rect::from_xywh(0.0, 0.0, canvas.width() as f32, canvas.height() as f32);
    if let (Some(shader), Some(whole)) = (shader, whole) {
        let paint = Paint {
            shader,
            blend_mode: BlendMode::SourceAtop,
            ..Paint::default()
        };
        canvas.fill_rect(whole, &paint, to, None);
    }
}

/// The edge of the glass at `(x, y)` with corners of `r`, lit `share` as much as a panel's.
pub(super) fn rim(
    canvas: &mut Pixmap,
    (x, y, w, h): (f32, f32, f32, f32),
    r: f32,
    s: f32,
    share: f32,
) {
    let half = s.max(1.0) / 2.0;
    let (x, y, w, h) = (x + half, y + half, w - 2.0 * half, h - 2.0 * half);
    if let Some(edge) = rounded_rect(x, y, w, h, r - half) {
        // The island is black in the light look too.
        crate::theme::in_look(true, || {
            crate::design::lit_edge(canvas, &edge, (x, y, w, h), s, share);
        });
    }
}

/// A round button of glass, `fill` and an edge that catches the light.
pub(super) fn button(canvas: &mut Pixmap, (cx, cy): (f32, f32), r: f32, s: f32, fill: Color) {
    circle(canvas, cx, cy, r, fill);
    rim(canvas, (cx - r, cy - r, 2.0 * r, 2.0 * r), r, s, 0.5);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_left_is_read_back() {
        assert_eq!(seconds("0:07"), Some(7));
        assert_eq!(seconds("12:08"), Some(728));
        assert_eq!(seconds("1:02:03"), Some(3723));
        assert_eq!(seconds("Done"), None);
    }

    #[test]
    fn a_timer_started_in_place_of_another_has_a_length_of_its_own() {
        let start = Instant::now();
        let at = |seconds| start + std::time::Duration::from_secs(seconds);
        let timer = Timed::seen(None, 600, start);
        // It runs, is paused for long, and runs on while nobody looks, as over a film.
        let timer = Timed::seen(Some(timer), 599, at(1));
        let timer = Timed::seen(Some(timer), 599, at(500));
        let timer = Timed::seen(Some(timer), 300, at(799));
        assert_eq!(timer.longest, 600);
        assert_eq!(Timed::seen(Some(timer), 60, at(800)).longest, 60);
        assert_eq!(Timed::seen(Some(timer), 480, at(800)).longest, 480);
    }

    #[test]
    fn a_gauge_is_lit_as_far_as_it_is_full() {
        let lit = |share: f32| {
            let mut canvas = Pixmap::new(300, 30).unwrap();
            gauge(
                &mut canvas,
                (0.0, 300.0),
                (15.0, 20.0),
                1.0,
                share,
                (255, 0, 0),
            );
            let row = &canvas.pixels()[15 * 300..16 * 300];
            row.iter().filter(|p| p.red() > p.green() + 60).count()
        };
        assert_eq!(lit(0.0), 0);
        let (half, full) = (lit(0.5), lit(1.0));
        assert!(
            (full as f32 / half as f32 - 2.0).abs() < 0.15,
            "{half} {full}"
        );
    }
}
