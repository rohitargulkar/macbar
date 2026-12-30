//! The status symbols the menu bar and Control Center share, drawn as macOS draws its own.
//! `s` is the screen's scale, and each is sized for a menu bar at 100%.

use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Mask, Paint, PathBuilder, Pixmap, PixmapPaint,
    Rect, Stroke, Transform,
};

use crate::devices::Kind;
use crate::render::{circle, rounded_rect};

fn paint(ink: Color) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(ink);
    paint
}

fn fill(canvas: &mut Pixmap, path: PathBuilder, ink: Color) {
    if let Some(path) = path.finish() {
        canvas.fill_path(
            &path,
            &paint(ink),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke(canvas: &mut Pixmap, path: PathBuilder, ink: Color, width: f32) {
    let line = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if let Some(path) = path.finish() {
        canvas.stroke_path(&path, &paint(ink), &line, Transform::identity(), None);
    }
}

/// How thick the symbols' lines are at 100%: as the letters of the menu bar's text beside them,
/// and a little over so they still show on a screen at 100%. Every line here is this thick but
/// Wi-Fi's bands, which are solid shapes; and every symbol about 14 tall, wide ones less.
const LINE: f32 = 1.4;

/// How wide each symbol draws at 100%, which the menu bar spaces them by.
pub const WIFI: f32 = 17.0;
pub const WIRED: f32 = 18.5;
pub const SPEAKER: f32 = 17.1;
pub const SWITCHES: f32 = 15.0;
pub const CHEVRON: f32 = 7.0;
pub const MAGNIFIER: f32 = 14.0;
pub const HEADPHONES: f32 = 14.4;
pub const MOUSE: f32 = 10.0;
pub const DISPLAY: f32 = 16.0;
pub const TIMER: f32 = 14.0;
pub const BATTERY: f32 = 27.5;

/// Macbar's mark: the anchor of its icon, `size` pixels square around `(cx, cy)`.
pub fn anchor(canvas: &mut Pixmap, cx: f32, cy: f32, size: f32, ink: Color) {
    // Drawn on a grid of 16 by 16.
    let k = size / 16.0;
    let at = Transform::from_scale(k, k).post_translate(cx - 8.0 * k, cy - 8.0 * k);
    let paint = paint(ink);
    let line = |canvas: &mut Pixmap, path: PathBuilder, width: f32| {
        let round = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        if let Some(path) = path.finish() {
            canvas.stroke_path(&path, &paint, &round, at, None);
        }
    };
    // The ring, the shank and the crossbar.
    let mut ring = PathBuilder::new();
    ring.push_circle(8.0, 2.7, 1.8);
    line(canvas, ring, 1.4);
    let mut shank = PathBuilder::new();
    shank.move_to(8.0, 4.8);
    shank.line_to(8.0, 14.2);
    line(canvas, shank, 2.0);
    let mut crossbar = PathBuilder::new();
    crossbar.move_to(5.0, 7.0);
    crossbar.line_to(11.0, 7.0);
    line(canvas, crossbar, 1.6);
    let mut arms = PathBuilder::new();
    arms.move_to(2.6, 10.0);
    arms.cubic_to(2.9, 12.7, 5.3, 14.3, 8.0, 14.3);
    arms.cubic_to(10.7, 14.3, 13.1, 12.7, 13.4, 10.0);
    line(canvas, arms, 1.8);
    // A barb at the end of each arm, filled and then outlined to round its corners.
    for (tip, side) in [(2.6, -1.0), (13.4, 1.0)] {
        let mut barb = PathBuilder::new();
        barb.move_to(tip, 8.2);
        barb.line_to(tip + side * 1.7, 11.0);
        barb.line_to(tip - side * 1.9, 11.0);
        barb.close();
        line(canvas, barb.clone(), 0.8);
        if let Some(barb) = barb.finish() {
            canvas.fill_path(&barb, &paint, FillRule::Winding, at, None);
        }
    }
}

/// A thin arrowhead around `(cx, cy)`, pointing left or right.
pub fn chevron(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color, left: bool) {
    let side = if left { -1.0 } else { 1.0 };
    let mut arrow = PathBuilder::new();
    arrow.move_to(cx - side * 2.75 * s, cy - 5.0 * s);
    arrow.line_to(cx + side * 2.75 * s, cy);
    arrow.line_to(cx - side * 2.75 * s, cy + 5.0 * s);
    stroke(canvas, arrow, ink, LINE * s);
}

/// A magnifying glass, Spotlight's mark, ring and handle together centred on `(cx, cy)`.
pub fn magnifier(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (x, y, r) = (cx - 1.4 * s, cy - 1.4 * s, 4.9 * s);
    let mut glass = PathBuilder::new();
    glass.push_circle(x, y, r);
    let edge = r * std::f32::consts::FRAC_1_SQRT_2;
    glass.move_to(x + edge, y + edge);
    glass.line_to(x + 7.7 * s, y + 7.7 * s);
    stroke(canvas, glass, ink, LINE * s);
}

/// Wi-Fi as a solid fan: a wedge and two thick arcs above it, `bars` of the three lit from the
/// bottom up and the rest dim. 17.5 wide and 12.5 tall around `(cx, cy)`.
pub fn wifi(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, bars: usize, lit: Color, dim: Color) {
    let apex = cy + 6.25 * s;
    let shade = |part: usize| if part < bars { lit } else { dim };

    let mut wedge = PathBuilder::new();
    wedge.move_to(cx, apex);
    for i in 0..=12 {
        let angle = (47.0 + 86.0 * i as f32 / 12.0f32).to_radians();
        let r = 4.2 * s;
        wedge.line_to(cx + r * angle.cos(), apex - r * angle.sin());
    }
    wedge.close();
    fill(canvas, wedge, shade(0));

    for (part, radius) in [(1, 7.1), (2, 11.2)] {
        let mut arc = PathBuilder::new();
        crate::render::arc(&mut arc, cx, apex, radius * s, 49.0, 131.0, 24);
        stroke(canvas, arc, shade(part), 2.4 * s);
    }
}

/// A cable, as macOS marks Ethernet: three dots between two chevrons.
pub fn wired(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let mut chevrons = PathBuilder::new();
    for side in [-1.0, 1.0] {
        chevrons.move_to(cx + side * 5.0 * s, cy - 4.5 * s);
        chevrons.line_to(cx + side * 8.5 * s, cy);
        chevrons.line_to(cx + side * 5.0 * s, cy + 4.5 * s);
    }
    stroke(canvas, chevrons, ink, LINE * s);
    for dx in [-2.9, 0.0, 2.9] {
        circle(canvas, cx + dx * s, cy, 1.1 * s, ink);
    }
}

/// A speaker with its left edge at `left`: 8.5 wide on its own, 17.1 with three waves, and
/// 13.3 struck through when `muted`.
pub fn speaker(
    canvas: &mut Pixmap,
    left: f32,
    cy: f32,
    s: f32,
    ink: Color,
    waves: usize,
    muted: bool,
) {
    let mut body = PathBuilder::new();
    body.move_to(left + 0.5 * s, cy - 2.5 * s);
    body.line_to(left + 3.4 * s, cy - 2.5 * s);
    body.line_to(left + 8.0 * s, cy - 5.3 * s);
    body.line_to(left + 8.0 * s, cy + 5.3 * s);
    body.line_to(left + 3.4 * s, cy + 2.5 * s);
    body.line_to(left + 0.5 * s, cy + 2.5 * s);
    body.close();
    if muted {
        let wide = 13.3 * s;
        let Some((mut picture, x, y)) = scratch(wide, 14.0 * s, left + wide / 2.0, cy) else {
            return;
        };
        if let Some(body) = body.finish() {
            let at = Transform::from_translate(-x, -y);
            let round = Stroke {
                width: s,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            picture.fill_path(&body, &paint(ink), FillRule::Winding, at, None);
            picture.stroke_path(&body, &paint(ink), &round, at, None);
        }
        let mut slash = PathBuilder::new();
        slash.move_to(left + 0.7 * s - x, cy - 6.3 * s - y);
        slash.line_to(left + 12.6 * s - x, cy + 6.3 * s - y);
        strike(&mut picture, slash, ink, s);
        place(canvas, &picture, x, y);
        return;
    }
    // Filled, then edged, which rounds its corners.
    fill(canvas, body.clone(), ink);
    stroke(canvas, body, ink, 1.0 * s);
    for radius in [3.2, 5.8, 8.4].into_iter().take(waves) {
        let mut arc = PathBuilder::new();
        crate::render::arc(&mut arc, left + 8.0 * s, cy, radius * s, -47.0, 47.0, 20);
        stroke(canvas, arc, ink, LINE * s);
    }
}

/// How wide the sign of a Bluetooth device draws at 100%.
pub fn device_width(kind: Kind) -> f32 {
    match kind {
        Kind::Mouse => MOUSE,
        Kind::Keyboard => 17.4,
        Kind::Headphones => HEADPHONES,
        Kind::Speaker => 10.5,
        Kind::Controller => 18.0,
        Kind::Phone => 9.0,
        Kind::Other => 16.4,
    }
}

/// The sign of a Bluetooth device, by what it is, centred on `(cx, cy)`.
pub fn device(canvas: &mut Pixmap, kind: Kind, cx: f32, cy: f32, s: f32, ink: Color) {
    match kind {
        Kind::Mouse => mouse(canvas, cx, cy, s, ink),
        Kind::Keyboard => keyboard(canvas, cx, cy, s, ink),
        Kind::Headphones => headphones(canvas, cx, cy, s, ink, false),
        Kind::Speaker => loudspeaker(canvas, cx, cy, s, ink),
        Kind::Controller => controller(canvas, cx, cy, s, ink),
        Kind::Phone => phone(canvas, cx, cy, s, ink),
        Kind::Other => wireless(canvas, cx, cy, s, ink),
    }
}

fn shape(picture: &mut Pixmap, path: Option<tiny_skia::Path>, ink: &Paint) {
    if let Some(path) = path {
        picture.fill_path(&path, ink, FillRule::Winding, Transform::identity(), None);
    }
}

/// Paint that takes away what's drawn, to cut a sign's details out of its body.
fn eraser(ink: Color) -> Paint<'static> {
    let mut clear = paint(ink);
    clear.blend_mode = BlendMode::Clear;
    clear
}

/// A line through a sign that's off, with a gap cut on either side of it so it stands out
/// from what it crosses.
fn strike(picture: &mut Pixmap, slash: PathBuilder, ink: Color, s: f32) {
    if let Some(gap) = slash.clone().finish() {
        let wide = Stroke {
            width: (LINE + 2.0) * s,
            ..Stroke::default()
        };
        picture.stroke_path(&gap, &eraser(ink), &wide, Transform::identity(), None);
    }
    stroke(picture, slash, ink, LINE * s);
}

/// A keyboard: two rows of keys and a space bar cut out of its body.
fn keyboard(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (device_width(Kind::Keyboard) * s, 12.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    let (left, top) = (cx - x - w / 2.0, cy - y - h / 2.0);
    let ink_paint = paint(ink);
    shape(
        &mut picture,
        rounded_rect(left, top, w, h, 2.2 * s),
        &ink_paint,
    );
    let clear = eraser(ink);
    let keys = (0..4)
        .flat_map(|i| [2.2, 5.0].map(|row| (2.2 + 3.6 * i as f32, row, 2.2)))
        .chain([(5.0, 8.0, 7.4)]);
    for (kx, ky, wide) in keys {
        let key = rounded_rect(left + kx * s, top + ky * s, wide * s, 1.8 * s, 0.4 * s);
        shape(&mut picture, key, &clear);
    }
    place(canvas, &picture, x, y);
}

/// A speaker box: a tweeter over a woofer.
fn loudspeaker(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (device_width(Kind::Speaker) * s, 14.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    let (mid, top) = (cx - x, cy - y - h / 2.0);
    let ink_paint = paint(ink);
    let body = rounded_rect(mid - w / 2.0, top, w, h, 2.2 * s);
    shape(&mut picture, body, &ink_paint);
    let clear = eraser(ink);
    shape(
        &mut picture,
        PathBuilder::from_circle(mid, top + 3.5 * s, 1.5 * s),
        &clear,
    );
    shape(
        &mut picture,
        PathBuilder::from_circle(mid, top + 9.2 * s, 3.1 * s),
        &clear,
    );
    shape(
        &mut picture,
        PathBuilder::from_circle(mid, top + 9.2 * s, 1.3 * s),
        &ink_paint,
    );
    place(canvas, &picture, x, y);
}

/// A gamepad, with its cross at the left and two buttons at the right.
fn controller(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (device_width(Kind::Controller) * s, 12.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    let (left, top) = (cx - x - w / 2.0, cy - y - h / 2.0);
    // Its body starts half a pixel down.
    let at = |x: f32, y: f32| (left + x * s, top + (y - 0.25) * s);
    let mut body = PathBuilder::new();
    let (mx, my) = at(5.0, 0.5);
    body.move_to(mx, my);
    let (lx, ly) = at(13.0, 0.5);
    body.line_to(lx, ly);
    for [a, b, c] in [
        [(16.0, 0.5), (17.2, 3.0), (17.8, 8.0)],
        [(18.2, 11.2), (16.8, 12.0), (15.5, 12.0)],
        [(14.0, 12.0), (13.0, 9.0), (11.5, 9.0)],
    ] {
        cubic(&mut body, at(a.0, a.1), at(b.0, b.1), at(c.0, c.1));
    }
    let (lx, ly) = at(6.5, 9.0);
    body.line_to(lx, ly);
    for [a, b, c] in [
        [(5.0, 9.0), (4.0, 12.0), (2.5, 12.0)],
        [(1.2, 12.0), (-0.2, 11.2), (0.2, 8.0)],
        [(0.8, 3.0), (2.0, 0.5), (5.0, 0.5)],
    ] {
        cubic(&mut body, at(a.0, a.1), at(b.0, b.1), at(c.0, c.1));
    }
    body.close();
    shape(&mut picture, body.finish(), &paint(ink));
    let clear = eraser(ink);
    for (bx, by, wide, high) in [(3.0, 4.1, 4.4, 1.4), (4.5, 2.6, 1.4, 4.4)] {
        let (bx, by) = at(bx, by);
        if let Some(arm) = Rect::from_xywh(bx, by, wide * s, high * s) {
            picture.fill_rect(arm, &clear, Transform::identity(), None);
        }
    }
    for (bx, by) in [(11.9, 5.8), (14.1, 3.8)] {
        let (bx, by) = at(bx, by);
        shape(
            &mut picture,
            PathBuilder::from_circle(bx, by, 1.1 * s),
            &clear,
        );
    }
    place(canvas, &picture, x, y);
}

fn cubic(path: &mut PathBuilder, a: (f32, f32), b: (f32, f32), to: (f32, f32)) {
    path.cubic_to(a.0, a.1, b.0, b.1, to.0, to.1);
}

/// A phone, its screen cut out and the island at its top kept.
fn phone(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (device_width(Kind::Phone) * s, 14.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    let (left, top) = (cx - x - w / 2.0, cy - y - h / 2.0);
    let ink_paint = paint(ink);
    shape(
        &mut picture,
        rounded_rect(left, top, w, h, 2.4 * s),
        &ink_paint,
    );
    let edge = LINE * s;
    let screen = rounded_rect(
        left + edge,
        top + edge,
        w - 2.0 * edge,
        h - 2.0 * edge,
        1.2 * s,
    );
    shape(&mut picture, screen, &eraser(ink));
    let island = rounded_rect(left + 3.0 * s, top + 2.2 * s, 3.0 * s, 1.2 * s, 0.6 * s);
    shape(&mut picture, island, &ink_paint);
    place(canvas, &picture, x, y);
}

/// A dot sending out waves both ways, for a device of no kind above.
fn wireless(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (device_width(Kind::Other) * s, 13.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    let (cx, cy) = (cx - x, cy - y);
    shape(
        &mut picture,
        PathBuilder::from_circle(cx, cy, 2.0 * s),
        &paint(ink),
    );
    for radius in [4.6, 7.5] {
        for from in [-45.0, 135.0] {
            let mut wave = PathBuilder::new();
            crate::render::arc(&mut wave, cx, cy, radius * s, from, from + 90.0, 12);
            stroke(&mut picture, wave, ink, LINE * s);
        }
    }
    place(canvas, &picture, x, y);
}

/// A mouse seen from above, its two buttons cut off from the body, centred on `(cx, cy)`.
pub fn mouse(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (MOUSE * s, 14.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    let (left, top) = (cx - x - w / 2.0, cy - y - h / 2.0);
    let Some(body) = rounded_rect(left, top, w, h, w / 2.0) else {
        return;
    };
    picture.fill_path(
        &body,
        &paint(ink),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    let mut clear = paint(ink);
    clear.blend_mode = BlendMode::Clear;
    let (gap, buttons) = (1.2 * s, h * 0.42);
    for (x, y, w, h) in [
        (left, top + buttons, w, gap),
        (left + (w - gap) / 2.0, top, gap, buttons),
    ] {
        if let Some(cut) = tiny_skia::Rect::from_xywh(x, y, w, h) {
            picture.fill_rect(cut, &clear, Transform::identity(), None);
        }
    }
    place(canvas, &picture, x, y);
}

/// Headphones, a band over two ear cups, centred on `(cx, cy)`, and struck through when
/// `muted`.
pub fn headphones(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color, muted: bool) {
    let (w, h) = (HEADPHONES * s, 14.0 * s);
    let Some((mut picture, x, y)) = scratch(w, h, cx, cy) else {
        return;
    };
    // The band reaches further up than the cups do down.
    let (cx, cy) = (cx - x, cy + 0.35 * s - y);
    let line = LINE * s;
    let mut band = PathBuilder::new();
    let (radius, middle) = ((w - line) / 2.0, cy);
    crate::render::arc(&mut band, cx, middle, radius, 0.0, 180.0, 24);
    stroke(&mut picture, band, ink, line);
    for left in [cx - w / 2.0, cx + w / 2.0 - 4.0 * s] {
        if let Some(cup) = rounded_rect(left, cy - 0.5 * s, 4.0 * s, 7.0 * s, 1.8 * s) {
            picture.fill_path(
                &cup,
                &paint(ink),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
    if muted {
        let mut slash = PathBuilder::new();
        slash.move_to(cx - 6.0 * s, cy - 6.5 * s);
        slash.line_to(cx + 6.0 * s, cy + 6.5 * s);
        strike(&mut picture, slash, ink, s);
    }
    place(canvas, &picture, x, y);
}

/// A screen on its stand, centred on `(cx, cy)`.
pub fn display(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let line = LINE * s;
    let (w, h) = (DISPLAY * s - line, 9.6 * s);
    if let Some(screen) = rounded_rect(cx - w / 2.0, cy - 6.2 * s, w, h, 2.0 * s) {
        let pen = Stroke {
            width: line,
            ..Stroke::default()
        };
        canvas.stroke_path(&screen, &paint(ink), &pen, Transform::identity(), None);
    }
    let mut stand = PathBuilder::new();
    stand.move_to(cx, cy + 3.4 * s);
    stand.line_to(cx, cy + 5.8 * s);
    stand.move_to(cx - 3.5 * s, cy + 6.0 * s);
    stand.line_to(cx + 3.5 * s, cy + 6.0 * s);
    stroke(canvas, stand, ink, line);
}

/// A phone before a laptop, both in outline, `size` pixels square: for Phone Link.
pub fn phone_link(size: f32, ink: Color) -> Option<Pixmap> {
    let mut picture = Pixmap::new(size as u32, size as u32)?;
    // Drawn on a grid of 16.
    let s = size / 16.0;
    let pen = Stroke {
        width: 1.3 * s,
        line_cap: LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };
    let id = Transform::identity();
    if let Some(screen) = rounded_rect(1.8 * s, 2.8 * s, 11.4 * s, 7.8 * s, 1.4 * s) {
        picture.stroke_path(&screen, &paint(ink), &pen, id, None);
    }
    let mut foot = PathBuilder::new();
    foot.move_to(0.9 * s, 13.0 * s);
    foot.line_to(8.0 * s, 13.0 * s);
    stroke(&mut picture, foot, ink, 1.3 * s);
    // A gap round the phone, so the two stay apart.
    let gap = rounded_rect(8.4 * s, 4.6 * s, 7.6 * s, 11.4 * s, 2.4 * s);
    shape(&mut picture, gap, &eraser(ink));
    if let Some(phone) = rounded_rect(9.9 * s, 6.1 * s, 4.7 * s, 8.3 * s, 1.3 * s) {
        picture.stroke_path(&phone, &paint(ink), &pen, id, None);
    }
    Some(picture)
}

/// A clock face with its hand at a quarter past the top, for the timer.
pub fn timer(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let line = LINE * s;
    let mut face = PathBuilder::new();
    face.push_circle(cx, cy, TIMER * s / 2.0 - line / 2.0);
    stroke(canvas, face, ink, line);
    let mut hand = PathBuilder::new();
    hand.move_to(cx, cy - 3.6 * s);
    hand.line_to(cx, cy);
    hand.line_to(cx + 2.8 * s, cy);
    stroke(canvas, hand, ink, line);
}

/// A scratch picture `width` by `height` for a symbol with a hole in it, so that cutting the
/// hole takes nothing from what's under the symbol, and where it goes to centre on
/// `(cx, cy)`.
fn scratch(width: f32, height: f32, cx: f32, cy: f32) -> Option<(Pixmap, f32, f32)> {
    let picture = Pixmap::new(width.ceil() as u32 + 2, height.ceil() as u32 + 2)?;
    let x = (cx - picture.width() as f32 / 2.0).round();
    let y = (cy - picture.height() as f32 / 2.0).round();
    Some((picture, x, y))
}

fn place(canvas: &mut Pixmap, picture: &Pixmap, x: f32, y: f32) {
    crate::render::blit(canvas, picture, x, y, 1.0);
}

/// Control Center's two switches: the top one off, an outline with its knob on the left, and
/// the bottom one on, solid with its knob cut out on the right.
pub fn switches(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h, gap) = (15.0 * s, 6.4 * s, 1.2 * s);
    let Some((mut picture, x, y)) = scratch(w, 2.0 * h + gap, cx, cy) else {
        return;
    };
    let left = cx - x - w / 2.0;
    let top = cy - y - h - gap / 2.0;
    let line = LINE * s;
    if let Some(ring) = rounded_rect(
        left + line / 2.0,
        top + line / 2.0,
        w - line,
        h - line,
        (h - line) / 2.0,
    ) {
        let width = Stroke {
            width: line,
            ..Stroke::default()
        };
        picture.stroke_path(&ring, &paint(ink), &width, Transform::identity(), None);
    }
    circle(&mut picture, left + h / 2.0, top + h / 2.0, 1.6 * s, ink);

    let low = top + h + gap;
    if let Some(pill) = rounded_rect(left, low, w, h, h / 2.0) {
        picture.fill_path(
            &pill,
            &paint(ink),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    if let Some(hole) = PathBuilder::from_circle(left + w - h / 2.0, low + h / 2.0, 1.9 * s) {
        let mut clear = paint(ink);
        clear.blend_mode = BlendMode::Clear;
        picture.fill_path(
            &hole,
            &clear,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    place(canvas, &picture, x, y);
}

/// The battery as macOS shows its percentage: a solid pill lit as far as `level`, from 0 to 1,
/// and dim beyond, with the number cut out of it. `number` is a mask of the text and how wide
/// the text is within it. The pill's left edge is at `left`.
pub fn battery(
    canvas: &mut Pixmap,
    left: f32,
    s: f32,
    level: f32,
    (lit, dim): (Color, Color),
    (number, used): (&Pixmap, f32),
) {
    let (body, h) = (25.0 * s, 12.0 * s);
    let w = BATTERY * s;
    let middle = canvas.height() as f32 / 2.0;
    let Some((mut picture, x, y)) = scratch(w, h, left + w / 2.0, middle) else {
        return;
    };
    let (start, top) = (left - x, middle - y - h / 2.0);
    let Some(shape) = rounded_rect(start, top, body, h, 4.0 * s) else {
        return;
    };
    picture.fill_path(
        &shape,
        &paint(dim),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    // The same shape again, showing only as far as the charge reaches.
    let charged = Rect::from_xywh(start, top, body * level.clamp(0.1, 1.0), h);
    if let (Some(charged), Some(mut mask)) = (charged, Mask::new(picture.width(), picture.height()))
    {
        let area = PathBuilder::from_rect(charged);
        mask.fill_path(&area, FillRule::Winding, true, Transform::identity());
        picture.fill_path(
            &shape,
            &paint(lit),
            FillRule::Winding,
            Transform::identity(),
            Some(&mask),
        );
    }
    if let Some(nub) = rounded_rect(
        start + body + s,
        top + h / 2.0 - 2.0 * s,
        1.5 * s,
        4.0 * s,
        0.7 * s,
    ) {
        let ink = if level >= 1.0 { lit } else { dim };
        picture.fill_path(
            &nub,
            &paint(ink),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let text_x = (left + (body - used) / 2.0).round() - x;
    let text_y = ((canvas.height() as f32 - number.height() as f32) / 2.0).floor() - y;
    picture.draw_pixmap(
        text_x as i32,
        text_y as i32,
        number.as_ref(),
        &PixmapPaint {
            blend_mode: BlendMode::DestinationOut,
            ..PixmapPaint::default()
        },
        Transform::identity(),
        None,
    );
    place(canvas, &picture, x, y);
}

/// How wide the language's box is: 21, or wider for a code of three letters or more.
pub fn input_box_width(used: f32, s: f32) -> f32 {
    (used + 5.0 * s).max(21.0 * s)
}

/// The keyboard language as macOS shows it: `letter`, a mask of the text, cut out of a solid
/// rounded box whose left edge is at `left`. `used` is how wide the letter is within its mask.
pub fn input_box(canvas: &mut Pixmap, left: f32, s: f32, ink: Color, letter: &Pixmap, used: f32) {
    let (w, h) = (input_box_width(used, s), 14.0 * s);
    let middle = canvas.height() as f32 / 2.0;
    let Some((mut picture, x, y)) = scratch(w, h, left + w / 2.0, middle) else {
        return;
    };
    if let Some(shape) = rounded_rect(left - x, middle - y - h / 2.0, w, h, 4.0 * s) {
        picture.fill_path(
            &shape,
            &paint(ink),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    // Where the menu bar's other words sit, so the letter lines up with the clock.
    let text_x = (left + (w - used) / 2.0).round() - x;
    let text_y = ((canvas.height() as f32 - letter.height() as f32) / 2.0).floor() - y;
    picture.draw_pixmap(
        text_x as i32,
        text_y as i32,
        letter.as_ref(),
        &PixmapPaint {
            blend_mode: BlendMode::DestinationOut,
            ..PixmapPaint::default()
        },
        Transform::identity(),
        None,
    );
    place(canvas, &picture, x, y);
}

#[cfg(test)]
mod tests {
    use super::*;

    type Draw = Box<dyn Fn(&mut Pixmap, f32, f32, f32, Color)>;

    /// Every sign the menu bar has, by name, each drawn around a middle.
    fn signs() -> Vec<(&'static str, Draw)> {
        let mut signs: Vec<(&'static str, Draw)> = vec![
            ("magnifier", Box::new(magnifier)),
            ("switches", Box::new(switches)),
            (
                "speaker",
                Box::new(|c, x, y, s, ink| speaker(c, x - SPEAKER * s / 2.0, y, s, ink, 3, false)),
            ),
            (
                "muted",
                Box::new(|c, x, y, s, ink| speaker(c, x - 7.0 * s, y, s, ink, 0, true)),
            ),
            (
                "headphones",
                Box::new(|c, x, y, s, ink| headphones(c, x, y, s, ink, false)),
            ),
            (
                "headphones muted",
                Box::new(|c, x, y, s, ink| headphones(c, x, y, s, ink, true)),
            ),
            (
                "wifi",
                Box::new(|c, x, y, s, ink| wifi(c, x, y, s, 3, ink, ink)),
            ),
            ("wired", Box::new(wired)),
            (
                "chevron",
                Box::new(|c, x, y, s, ink| chevron(c, x, y, s, ink, true)),
            ),
            ("display", Box::new(display)),
            ("timer", Box::new(timer)),
            (
                "moon",
                Box::new(|c, x, y, s, ink| crate::control::draw_moon(c, x, y, 1.03 * s, ink)),
            ),
            (
                "bluetooth",
                Box::new(|c, x, y, s, ink| crate::control::draw_bluetooth(c, x, y, 0.83 * s, ink)),
            ),
            (
                "mirroring",
                Box::new(|c, x, y, s, ink| crate::control::draw_mirroring(c, x, y, 0.92 * s, ink)),
            ),
        ];
        for (name, kind) in [
            ("mouse", Kind::Mouse),
            ("keyboard", Kind::Keyboard),
            ("loudspeaker", Kind::Speaker),
            ("controller", Kind::Controller),
            ("phone", Kind::Phone),
            ("other", Kind::Other),
        ] {
            signs.push((
                name,
                Box::new(move |c, x, y, s, ink| device(c, kind, x, y, s, ink)),
            ));
        }
        signs
    }

    /// What of `picture` is drawn on: left, top, right and bottom.
    fn drawn(picture: &Pixmap) -> (u32, u32, u32, u32) {
        let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
        for (i, pixel) in picture.pixels().iter().enumerate() {
            if pixel.alpha() > 100 {
                let (x, y) = (i as u32 % picture.width(), i as u32 / picture.width());
                (left, right) = (left.min(x), right.max(x + 1));
                (top, bottom) = (top.min(y), bottom.max(y + 1));
            }
        }
        (left, top, right, bottom)
    }

    #[test]
    fn signs_are_as_tall_as_each_other_and_stand_on_the_bars_middle() {
        // Drawn eight times as large, to measure to an eighth of a pixel.
        for (name, draw) in signs() {
            let mut canvas = Pixmap::new(256, 256).unwrap();
            draw(&mut canvas, 128.0, 128.0, 8.0, Color::WHITE);
            let (left, top, right, bottom) = drawn(&canvas);
            let (wide, tall) = ((right - left) as f32 / 8.0, (bottom - top) as f32 / 8.0);
            let off = (top + bottom) as f32 / 16.0 - 16.0;
            assert!((10.0..=14.5).contains(&tall), "{name} is {tall} tall");
            assert!(off.abs() < 0.2, "{name} is {off} below the middle");
            // The menu bar leaves each as much room as it draws.
            let room = match name {
                "magnifier" => MAGNIFIER,
                "switches" => SWITCHES,
                "speaker" => SPEAKER,
                "headphones" => HEADPHONES,
                "wifi" => WIFI,
                "wired" => WIRED,
                "chevron" => CHEVRON,
                "display" => DISPLAY,
                "timer" => TIMER,
                _ => continue,
            };
            assert!((wide - room).abs() <= 0.25, "{name} is {wide} wide");
        }
    }

    /// Draws every sign beside the menu bar's text, at 100%, 150% and 200%.
    #[test]
    #[ignore = "writes glyphs.png"]
    fn preview_signs() {
        let mut sheet = Pixmap::new(1360, 180).unwrap();
        sheet.fill(crate::theme::rgba([28, 28, 34, 255], [240, 240, 242, 255]));
        let mut top = 4.0;
        for s in [1.0, 1.5, 2.0] {
            let mid = top + 14.0 * s;
            let mut x = 20.0 * s;
            let style = crate::text::Style {
                size: 13.0 * s,
                bold: false,
            };
            let (text, used) = crate::text::render("Fri 4 Dec 23:45", &style, 400).unwrap();
            let y = (mid - text.height() as f32 / 2.0).floor();
            crate::render::blit_text(&mut sheet, &text, x, y, 1.0);
            x += used as f32 + 24.0 * s;
            for (_, draw) in signs() {
                draw(&mut sheet, x, mid, s, crate::theme::ink(235));
                x += 27.0 * s;
            }
            top += 28.0 * s + 6.0;
        }
        sheet.save_png("glyphs.png").unwrap();
    }
}
