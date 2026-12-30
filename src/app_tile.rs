//! App icons as macOS shows them: every one a rounded square of the same shape and size. An
//! icon that already fills a square is cut to that shape; any other stands on a light tile of
//! it, or a dark one when it would be lost on a light one.

use windows::Win32::UI::Shell::IShellItem;

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, IntRect, LinearGradient, Mask, Paint,
    PathBuilder, Pixmap, PixmapPaint, Point, SpreadMode, Stroke, Transform,
};

/// The size icons are asked for before they're cut, as a share of the largest they're drawn.
const FINER: u32 = 2;
/// The tile's side as a share of the icon's place, as in the icon grid of macOS, which keeps a
/// margin for the shadow.
const BODY: f32 = 0.9;
/// How much of the tile an icon that stands on it takes up.
const CONTENT: f32 = 0.74;

/// The outline macOS gives icons, inside the square at `(x, y)`: rounder towards the corners
/// than a rounded rectangle, with no point where the curve starts.
fn outline(x: f32, y: f32, side: f32) -> Option<tiny_skia::Path> {
    const POINTS: usize = 160;
    const POWER: f32 = 5.0;
    let half = side / 2.0;
    let mut path = PathBuilder::new();
    for i in 0..POINTS {
        let (sin, cos) = (i as f32 / POINTS as f32 * std::f32::consts::TAU).sin_cos();
        let place = |v: f32| v.signum() * v.abs().powf(2.0 / POWER) * half + half;
        let (px, py) = (x + place(cos), y + place(sin));
        if i == 0 {
            path.move_to(px, py);
        } else {
            path.line_to(px, py);
        }
    }
    path.close();
    path.finish()
}

/// What of an icon's picture there is to see: the square round it, whether that's filled as a
/// tile is, and how bright it is.
struct Seen {
    square: (f32, f32, f32),
    filled: bool,
    light: f32,
    /// The colour along its edges, for the corners a rounder icon leaves open.
    edge: [u8; 3],
}

fn look(picture: &Pixmap) -> Option<Seen> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let pixels = picture.pixels();
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    let (mut weight, mut light) = (0.0f32, 0.0f32);
    for y in 0..height {
        for x in 0..width {
            let pixel = pixels[y * width + x];
            // Fainter than this it's a shadow.
            if pixel.alpha() < 90 {
                continue;
            }
            (left, right) = (left.min(x), right.max(x + 1));
            (top, bottom) = (top.min(y), bottom.max(y + 1));
            let own = pixel.demultiply();
            weight += 1.0;
            light += 0.2126 * f32::from(own.red())
                + 0.7152 * f32::from(own.green())
                + 0.0722 * f32::from(own.blue());
        }
    }
    if weight < 4.0 {
        return None;
    }
    let (w, h) = ((right - left) as f32, (bottom - top) as f32);
    let side = w.max(h);
    let square = (
        (left + right) as f32 / 2.0 - side / 2.0,
        (top + bottom) as f32 / 2.0 - side / 2.0,
        side,
    );
    // How much of the tile's shape the icon covers.
    let (mut inside, mut covered) = (0u32, 0u32);
    for y in top..bottom {
        for x in left..right {
            let across = |at: usize, from: f32| {
                (((at as f32 + 0.5 - from) / side - 0.5).abs() * 2.0).powi(5)
            };
            if across(x, square.0) + across(y, square.1) <= 1.0 {
                inside += 1;
                covered += u32::from(pixels[y * width + x].alpha() > 200);
            }
        }
    }
    let filled = w.min(h) / side >= 0.92 && covered as f32 >= inside as f32 * 0.94;
    let mut sum = [0u32; 3];
    let (mid_x, mid_y) = ((left + right) / 2, (top + bottom) / 2);
    // Only a filled one's edge is used, and only it reaches in this far on every side.
    let inset = if filled { (side * 0.06) as usize } else { 0 };
    let sides = [
        (left + inset, mid_y),
        (right - 1 - inset, mid_y),
        (mid_x, top + inset),
        (mid_x, bottom - 1 - inset),
    ];
    for (x, y) in sides {
        let own = pixels[y * width + x].demultiply();
        for (sum, part) in sum.iter_mut().zip([own.red(), own.green(), own.blue()]) {
            *sum += u32::from(part);
        }
    }
    Some(Seen {
        square,
        filled,
        light: light / weight,
        edge: sum.map(|part| (part / 4) as u8),
    })
}

/// The icon of the app `item` as a tile for each of `sizes`, from one look at the icon.
pub fn load(item: &IShellItem, sizes: &[u32]) -> Vec<Option<Pixmap>> {
    let most = sizes.iter().copied().max().unwrap_or(1);
    // Some icons aren't to be had at every size.
    let picture = [(most * FINER).max(96), 256, most]
        .into_iter()
        .find_map(|size| crate::icons::load(item, size));
    let tile = |&size: &u32| picture.as_ref().and_then(|picture| tile(picture, size));
    sizes.iter().map(tile).collect()
}

/// The icon of the app `item` as a tile `size` big, or as it is if no tile can be made of it.
pub fn or_plain(item: &IShellItem, size: u32) -> Option<Pixmap> {
    let mut tiles = load(item, &[size]);
    tiles
        .pop()
        .flatten()
        .or_else(|| crate::icons::load(item, size))
}

/// Stands in for an icon that's still on its way, in the place `size` big at `(x, y)`: its
/// tile's shape in `ink`, so nothing moves when it comes.
pub fn waiting(canvas: &mut Pixmap, x: f32, y: f32, size: f32, ink: Color) {
    let inset = size * (1.0 - BODY) / 2.0;
    if let Some(shape) = outline(x + inset, y + inset, size * BODY) {
        let paint = crate::render::paint(ink);
        canvas.fill_path(
            &shape,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// A tile with nothing on it yet, over its shadow.
pub struct Blank {
    pub canvas: Pixmap,
    /// Its left and top in the canvas, and its side.
    pub at: f32,
    pub side: f32,
    shape: tiny_skia::Path,
}

/// The tile for a place `size` big, shaded from `upper` down to `lower`.
pub fn blank(size: u32, upper: Color, lower: Color) -> Option<Blank> {
    let mut canvas = Pixmap::new(size, size)?;
    let whole = size as f32;
    let side = (whole * BODY).round();
    let at = ((whole - side) / 2.0).floor();
    let shape = outline(at, at, side)?;
    let id = Transform::identity();
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };

    // The shadow, soft and close.
    for (grow, down, alpha) in [(0.045, 0.03, 14), (0.02, 0.022, 26), (0.0, 0.014, 34)] {
        let grow = whole * grow;
        if let Some(shadow) = outline(at - grow / 2.0, at + whole * down - grow / 2.0, side + grow)
        {
            paint.set_color_rgba8(0, 0, 0, alpha);
            canvas.fill_path(&shadow, &paint, FillRule::Winding, id, None);
        }
    }

    paint.shader = LinearGradient::new(
        Point::from_xy(0.0, at),
        Point::from_xy(0.0, at + side),
        vec![GradientStop::new(0.0, upper), GradientStop::new(1.0, lower)],
        SpreadMode::Pad,
        id,
    )?;
    canvas.fill_path(&shape, &paint, FillRule::Winding, id, None);
    Some(Blank {
        canvas,
        at,
        side,
        shape,
    })
}

/// A light tile's colours from top to bottom, and a dark one's.
pub fn light() -> (Color, Color) {
    (
        Color::from_rgba8(255, 255, 255, 255),
        Color::from_rgba8(232, 232, 237, 255),
    )
}

pub fn dark() -> (Color, Color) {
    (
        Color::from_rgba8(74, 74, 80, 255),
        Color::from_rgba8(40, 40, 44, 255),
    )
}

/// `picture`, an app's icon at any size, as a tile for a place `size` big. None if there's
/// nothing in it to see.
pub fn tile(picture: &Pixmap, size: u32) -> Option<Pixmap> {
    let seen = look(picture)?;
    let (upper, lower) = if seen.filled {
        let [r, g, b] = seen.edge;
        let edge = Color::from_rgba8(r, g, b, 255);
        (edge, edge)
    } else if seen.light > 215.0 {
        dark()
    } else {
        light()
    };
    let mut blank = blank(size, upper, lower)?;
    let (at, side) = (blank.at, blank.side);
    let id = Transform::identity();

    // The icon, from only the part there is to see, made smaller in one smooth step.
    let part = cut(picture, seen.square)?;
    let share = if seen.filled { 1.0 } else { CONTENT };
    let wide = (side * share).round().max(1.0);
    let icon = crate::icons::resized(&part, wide as u32)?;
    let place = (at + (side - wide) / 2.0).round() as i32;
    let mut mask = Mask::new(size, size)?;
    mask.fill_path(&blank.shape, FillRule::Winding, true, id);
    let as_is = PixmapPaint {
        quality: FilterQuality::Nearest,
        ..PixmapPaint::default()
    };
    let canvas = &mut blank.canvas;
    canvas.draw_pixmap(place, place, icon.as_ref(), &as_is, id, Some(&mask));
    finish(blank)
}

/// The tile once what stands on it is drawn: light caught along its top edge, and a hairline
/// that keeps a pale tile off pale glass.
pub fn finish(blank: Blank) -> Option<Pixmap> {
    let Blank {
        mut canvas,
        at,
        side,
        ..
    } = blank;
    let id = Transform::identity();
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    let line = (canvas.width() as f32 / 64.0).max(1.0);
    let rim = outline(at + line / 2.0, at + line / 2.0, side - line)?;
    paint.shader = LinearGradient::new(
        Point::from_xy(0.0, at),
        Point::from_xy(0.0, at + side),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, 120)),
            GradientStop::new(0.35, Color::from_rgba8(255, 255, 255, 18)),
            GradientStop::new(1.0, Color::from_rgba8(0, 0, 0, 26)),
        ],
        SpreadMode::Pad,
        id,
    )?;
    let stroke = Stroke {
        width: line,
        ..Stroke::default()
    };
    canvas.stroke_path(&rim, &paint, &stroke, id, None);
    Some(canvas)
}

/// The square of `picture` at `(x, y)`, `side` wide, clear where it reaches past it.
fn cut(picture: &Pixmap, (x, y, side): (f32, f32, f32)) -> Option<Pixmap> {
    let (x, y) = (x.floor() as i32, y.floor() as i32);
    let side = side.ceil().max(1.0) as u32;
    // Past an edge, `clone_rect` would give what's left, which is no longer square.
    let inside = x >= 0
        && y >= 0
        && x as u32 + side <= picture.width()
        && y as u32 + side <= picture.height();
    if inside {
        let whole = IntRect::from_xywh(x, y, side, side);
        if let Some(part) = whole.and_then(|area| picture.clone_rect(area)) {
            return Some(part);
        }
    }
    let mut part = Pixmap::new(side, side)?;
    let as_is = PixmapPaint::default();
    part.draw_pixmap(
        -x,
        -y,
        picture.as_ref(),
        &as_is,
        Transform::identity(),
        None,
    );
    Some(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(side: u32, draw: impl Fn(&mut Pixmap, &mut Paint)) -> Pixmap {
        let mut canvas = Pixmap::new(side, side).unwrap();
        let mut paint = Paint::default();
        draw(&mut canvas, &mut paint);
        canvas
    }

    fn disc(side: u32, radius: f32, (r, g, b): (u8, u8, u8)) -> Pixmap {
        picture(side, |canvas, paint| {
            let middle = side as f32 / 2.0;
            let path = PathBuilder::from_circle(middle, middle, radius).unwrap();
            paint.set_color_rgba8(r, g, b, 255);
            canvas.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
        })
    }

    #[test]
    fn a_square_icon_becomes_the_tile_and_a_round_one_stands_on_it() {
        let mut square = Pixmap::new(128, 128).unwrap();
        square.fill(Color::from_rgba8(200, 60, 20, 255));
        let whole = tile(&square, 64).unwrap();
        // Coloured from edge to edge, with its corners cut.
        assert!(whole.pixel(8, 32).unwrap().red() > 180);
        assert!(whole.pixel(8, 32).unwrap().green() < 90);
        assert!(whole.pixel(4, 4).unwrap().alpha() < 90);
        let round = tile(&disc(128, 60.0, (0, 90, 200)), 64).unwrap();
        assert!(
            round.pixel(8, 32).unwrap().red() > 220,
            "a light tile beside it"
        );
        assert!(round.pixel(32, 32).unwrap().blue() > 180);
    }

    #[test]
    fn a_white_symbol_gets_a_dark_tile_and_nothing_gets_none() {
        let white = tile(&disc(128, 40.0, (255, 255, 255)), 64).unwrap();
        assert!(white.pixel(8, 32).unwrap().red() < 90);
        assert!(tile(&Pixmap::new(64, 64).unwrap(), 64).is_none());
    }

    #[test]
    fn thin_and_tiny_icons_anywhere_in_their_picture_do_no_harm() {
        for (w, h) in [(48, 2), (2, 48), (96, 1), (1, 96), (3, 3), (96, 40)] {
            for (x, y) in [
                (0, 0),
                (96 - w, 96 - h),
                ((96 - w) / 2, 96 - h),
                (0, (96 - h) / 2),
            ] {
                let thin = picture(96, |canvas, paint| {
                    paint.set_color_rgba8(20, 90, 200, 255);
                    let area = tiny_skia::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32);
                    canvas.fill_rect(area.unwrap(), paint, Transform::identity(), None);
                });
                let _ = (tile(&thin, 88), tile(&thin, 24));
            }
        }
    }

    #[test]
    fn a_small_icon_in_a_large_picture_fills_its_tile_all_the_same() {
        let small = tile(&disc(256, 24.0, (0, 90, 200)), 64).unwrap();
        let large = tile(&disc(256, 120.0, (0, 90, 200)), 64).unwrap();
        for at in [16, 32, 48] {
            let (a, b) = (small.pixel(at, 32).unwrap(), large.pixel(at, 32).unwrap());
            assert!(a.blue().abs_diff(b.blue()) < 40, "at {at}");
        }
    }

    #[test]
    fn a_wide_icon_at_the_edge_of_its_picture_gets_a_tile_too() {
        // As File Explorer's folder: as wide as its picture, and not as tall.
        for (width, height, top) in [(176, 156, 13), (96, 80, 2), (256, 201, 40), (177, 151, 13)] {
            let folder = picture(width, |canvas, paint| {
                paint.set_color_rgba8(250, 200, 60, 255);
                let (w, h) = (width as f32, height as f32);
                let area = tiny_skia::Rect::from_xywh(0.0, top as f32, w, h).unwrap();
                canvas.fill_rect(area, paint, Transform::identity(), None);
            });
            assert!(tile(&folder, 88).is_some(), "{width} by {height}");
            assert!(tile(&folder, 50).is_some(), "{width} by {height}");
        }
    }

    #[test]
    fn a_wide_icon_low_in_its_picture_gets_a_tile_too() {
        // As File Explorer's folder: the square round it reaches past the picture's end.
        let folder = picture(128, |canvas, paint| {
            let path = PathBuilder::from_rect(
                tiny_skia::Rect::from_xywh(0.0, 20.0, 127.0, 108.0).unwrap(),
            );
            paint.set_color_rgba8(250, 200, 60, 255);
            canvas.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
        });
        let tile = tile(&folder, 64).unwrap();
        assert!(
            tile.pixel(8, 32).unwrap().blue() > 220,
            "the light tile beside it"
        );
        assert!(tile.pixel(32, 32).unwrap().blue() < 120, "the folder on it");
    }

    #[test]
    #[ignore = "writes the tiles of this PC's apps to target/tiles.png"]
    fn preview_tiles() {
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
        }
        let apps = crate::apps::pinned();
        let mut sheet = Pixmap::new(110 * apps.len().max(1) as u32, 230).unwrap();
        sheet.fill(Color::from_rgba8(150, 180, 190, 255));
        let as_is = PixmapPaint::default();
        for (i, app) in apps.iter().enumerate() {
            let Some(item) = app.shell_item() else {
                continue;
            };
            let x = 110 * i as i32 + 11;
            if let Some(plain) = crate::icons::load(&item, 88) {
                sheet.draw_pixmap(x, 12, plain.as_ref(), &as_is, Transform::identity(), None);
            }
            let start = std::time::Instant::now();
            let tiled = load(&item, &[88]).pop().flatten();
            println!("{}: {} ms", app.name, start.elapsed().as_millis());
            if let Some(tiled) = tiled {
                sheet.draw_pixmap(x, 126, tiled.as_ref(), &as_is, Transform::identity(), None);
            }
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/target/tiles.png");
        sheet.save_png(path).unwrap();
    }
}
