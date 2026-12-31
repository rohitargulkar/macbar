//! Liquid Glass as Apple draws it: a clear piece that is thick at its edge, where it bends what's
//! behind it as a lens does, each colour a little differently, and whose rim catches the light.
//! Pieces near each other melt into one. For now only tests draw with it.

use tiny_skia::{Pixmap, PremultipliedColorU8};

/// A rounded piece: left, top, width, height and its corners' radius, in pixels.
pub type Piece = (f32, f32, f32, f32, f32);

/// How a glass is.
#[derive(Clone, Copy)]
pub struct Liquid {
    /// How far inside the edge it is curved, in points.
    pub bevel: f32,
    /// How far it bends there, as a share of that.
    pub bend: f32,
    /// How much apart the colours are bent.
    pub rainbow: f32,
    /// How blurred what's in its middle is, in points.
    pub blur: f32,
    /// Its own colour and how much of it there is.
    pub tint: ([f32; 3], f32),
    /// How bright the rim is.
    pub light: f32,
    /// How far apart pieces still melt together, in points.
    pub melt: f32,
}

/// How far `p` is outside `piece`; inside is below zero.
fn distance((x, y): (f32, f32), (left, top, w, h, r): Piece) -> f32 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let dx = (x - left - w / 2.0).abs() - (w / 2.0 - r);
    let dy = (y - top - h / 2.0).abs() - (h / 2.0 - r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// The same for all of `pieces`, joined smoothly where they are nearer than `melt`.
fn field(at: (f32, f32), pieces: &[Piece], melt: f32) -> f32 {
    pieces.iter().fold(f32::MAX, |near, &piece| {
        let d = distance(at, piece);
        if near == f32::MAX || melt <= 0.0 {
            return near.min(d);
        }
        let h = (melt - (near - d).abs()).max(0.0) / melt;
        near.min(d) - h * h * melt / 4.0
    })
}

/// Lays the glass of `pieces` over what's on `canvas`, on a screen of scale `s`.
pub fn lay(canvas: &mut Pixmap, pieces: &[Piece], glass: &Liquid, s: f32) {
    let (wide, tall) = (canvas.width() as i32, canvas.height() as i32);
    let melt = glass.melt * s;
    let edge = |f: fn(f32, f32) -> f32, of: &dyn Fn(&Piece) -> f32| {
        pieces.iter().map(of).reduce(f).unwrap_or(0.0)
    };
    let (left, top) = (edge(f32::min, &|p| p.0), edge(f32::min, &|p| p.1));
    let right = edge(f32::max, &|p| p.0 + p.2);
    let bottom = edge(f32::max, &|p| p.1 + p.3);
    let reach = (40.0 * s) as i32;
    let xs = (left as i32 - reach).max(0)..(right as i32 + reach).min(wide);
    let ys = (top as i32 - reach).max(0)..(bottom as i32 + reach).min(tall);
    // What's behind, before the shadow falls on it.
    let clear = colours(canvas);
    // A shadow first: the glass stands off what's behind.
    for y in ys.clone() {
        for x in xs.clone() {
            let d = field((x as f32 + 0.5, y as f32 + 0.5 - 7.0 * s), pieces, melt) / s;
            if d < 26.0 {
                let dark = 0.2 * (1.0 - (d.max(0.0) / 26.0)).powi(3);
                let i = (y * wide + x) as usize;
                let p = canvas.pixels()[i];
                let keep = |c: u8| (f32::from(c) * (1.0 - dark)) as u8;
                canvas.pixels_mut()[i] = PremultipliedColorU8::from_rgba(
                    keep(p.red()),
                    keep(p.green()),
                    keep(p.blue()),
                    255,
                )
                .unwrap();
            }
        }
    }
    let under = colours(canvas);
    let soft = blurred(&clear, wide as usize, (glass.blur * s).round() as usize);
    let size = (wide as usize, tall as usize);
    for y in ys {
        for x in xs.clone() {
            let at = (x as f32 + 0.5, y as f32 + 0.5);
            let d = field(at, pieces, melt);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            // The way out, from how the distance grows round here.
            let step = 1.0;
            let nx =
                field((at.0 + step, at.1), pieces, melt) - field((at.0 - step, at.1), pieces, melt);
            let ny =
                field((at.0, at.1 + step), pieces, melt) - field((at.0, at.1 - step), pieces, melt);
            let long = nx.hypot(ny).max(1e-4);
            let (nx, ny) = (nx / long, ny / long);
            let depth = -d;
            // The bevel is a quarter of a circle: steep at the rim, level where it ends.
            let bevel = glass.bevel * s;
            let t = (depth / bevel).clamp(0.0, 1.0);
            let steep = (1.0 - t).powf(2.6);
            let bend = steep * glass.bend * bevel;
            // Clear at the rim and as blurred as it is further in.
            let mut own = [0.0; 3];
            for (c, value) in own.iter_mut().enumerate() {
                let by = bend * (1.0 + (c as f32 - 1.0) * glass.rainbow);
                let from = (at.0 - nx * by, at.1 - ny * by);
                let (sharp, dim) = (sample(&clear, size, from, c), sample(&soft, size, from, c));
                let mix = (t * 1.6).min(1.0);
                *value = sharp + (dim - sharp) * mix;
            }
            // Its colour, less of it at the rim.
            let (tint, share) = glass.tint;
            let share = share * (0.45 + 0.55 * t);
            for (value, tint) in own.iter_mut().zip(tint) {
                *value += (tint - *value) * share;
            }
            // Light from the upper left, that comes out again at the lower right.
            let facing = -(nx * 0.5 + ny * 0.866);
            let caught = facing.max(0.0).powf(1.6) + 0.75 * (-facing).max(0.0).powf(2.4);
            let line = (1.0 - ((depth - 0.8 * s) / (1.1 * s)).abs()).clamp(0.0, 1.0);
            let glow = (1.0 - depth / (0.55 * bevel)).clamp(0.0, 1.0).powi(2);
            let lit = glass.light * (line * (0.22 + 0.78 * caught) + 0.2 * glow * caught);
            // A thin darker line inside the rim gives it thickness.
            let shade = (1.0 - ((depth - 2.6 * s) / (1.6 * s)).abs()).clamp(0.0, 1.0);
            let shade = 0.16 * shade * (1.0 - caught.min(1.0));
            for value in &mut own {
                *value *= 1.0 - shade;
                *value += (255.0 - *value) * lit.min(1.0);
            }
            let i = (y * wide + x) as usize;
            let was = [under[i * 3], under[i * 3 + 1], under[i * 3 + 2]];
            let mixed: [u8; 3] = std::array::from_fn(|c| {
                (was[c] + (own[c] - was[c]) * cover).clamp(0.0, 255.0) as u8
            });
            canvas.pixels_mut()[i] =
                PremultipliedColorU8::from_rgba(mixed[0], mixed[1], mixed[2], 255).unwrap();
        }
    }
}

fn colours(canvas: &Pixmap) -> Vec<f32> {
    let pixels = canvas.pixels().iter();
    pixels
        .flat_map(|p| [p.red(), p.green(), p.blue()].map(f32::from))
        .collect()
}

fn sample(from: &[f32], (wide, tall): (usize, usize), (x, y): (f32, f32), c: usize) -> f32 {
    let (x, y) = (
        (x - 0.5).clamp(0.0, wide as f32 - 1.001),
        (y - 0.5).clamp(0.0, tall as f32 - 1.001),
    );
    let (x0, y0) = (x as usize, y as usize);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (x1, y1) = ((x0 + 1).min(wide - 1), (y0 + 1).min(tall - 1));
    let at = |x: usize, y: usize| from[(y * wide + x) * 3 + c];
    let (a, b) = (
        at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx,
        at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx,
    );
    a * (1.0 - fy) + b * fy
}

/// Three even blurs of `reach` pixels to each side, close to a round one.
fn blurred(from: &[f32], wide: usize, reach: usize) -> Vec<f32> {
    let tall = from.len() / 3 / wide;
    let mut now = from.to_vec();
    if reach == 0 {
        return now;
    }
    for _ in 0..3 {
        for along in [true, false] {
            let (lines, long) = if along { (tall, wide) } else { (wide, tall) };
            let at = |line: usize, i: usize| {
                3 * if along {
                    line * wide + i
                } else {
                    i * wide + line
                }
            };
            let mut next = vec![0.0; now.len()];
            for line in 0..lines {
                for c in 0..3 {
                    let get = |i: isize| now[at(line, i.clamp(0, long as isize - 1) as usize) + c];
                    let mut sum: f32 = (-(reach as isize)..=reach as isize).map(get).sum();
                    for i in 0..long as isize {
                        next[at(line, i as usize) + c] = sum / (2 * reach + 1) as f32;
                        sum += get(i + reach as isize + 1) - get(i - reach as isize);
                    }
                }
            }
            now = next;
        }
    }
    now
}

/// Panels full of words: more blurred, and with enough of its own colour to read on.
pub fn panel(dark: bool) -> Liquid {
    let tint = match dark {
        true => ([22.0, 25.0, 33.0], 0.6),
        false => ([246.0, 248.0, 252.0], 0.58),
    };
    Liquid {
        bevel: 20.0,
        bend: 1.1,
        blur: 13.0,
        tint,
        light: if dark { 0.85 } else { 1.0 },
        melt: 0.0,
        ..CLEAR
    }
}

/// The Dock and other glass with only icons on it: clear.
pub const CLEAR: Liquid = Liquid {
    bevel: 16.0,
    bend: 0.95,
    rainbow: 0.07,
    blur: 2.0,
    tint: ([255.0, 255.0, 255.0], 0.1),
    light: 1.0,
    melt: 26.0,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of Apple's own picture, over a grid and over his wallpaper.
    #[test]
    #[ignore = "writes target/coast/liquid.png"]
    fn preview_liquid() {
        let folder = std::env::var("MACBAR_REFERENCE").unwrap();
        let mut wall = Pixmap::load_png(format!("{folder}/desk-dark.png")).unwrap();
        for x in (60..1600).step_by(110) {
            crate::render::fill_rounded(
                &mut wall,
                x as f32,
                0.0,
                1.0,
                420.0,
                0.0,
                tiny_skia::Color::from_rgba8(255, 255, 255, 60),
            );
        }
        for y in (40..420).step_by(110) {
            crate::render::fill_rounded(
                &mut wall,
                0.0,
                y as f32,
                1600.0,
                1.0,
                0.0,
                tiny_skia::Color::from_rgba8(255, 255, 255, 60),
            );
        }
        let big = Liquid {
            bevel: 46.0,
            melt: 90.0,
            blur: 0.0,
            tint: ([255.0; 3], 0.05),
            ..CLEAR
        };
        lay(
            &mut wall,
            &[
                (180.0, 110.0, 230.0, 230.0, 115.0),
                (440.0, 110.0, 420.0, 230.0, 115.0),
            ],
            &big,
            1.25,
        );
        let small = Liquid {
            bevel: 22.0,
            ..CLEAR
        };
        lay(
            &mut wall,
            &[
                (980.0, 130.0, 70.0, 70.0, 35.0),
                (1066.0, 130.0, 330.0, 70.0, 35.0),
            ],
            &small,
            1.25,
        );
        lay(
            &mut wall,
            &[(980.0, 250.0, 416.0, 90.0, 30.0)],
            &small,
            1.25,
        );
        std::fs::create_dir_all("target/coast").unwrap();
        let part = tiny_skia::IntRect::from_xywh(100, 40, 1400, 370).unwrap();
        wall.clone_rect(part)
            .unwrap()
            .save_png("target/coast/liquid.png")
            .unwrap();
    }

    /// What one drawing of the Dock's and of Control Center's glass takes.
    #[test]
    #[ignore = "prints times"]
    fn time_liquid() {
        let folder = std::env::var("MACBAR_REFERENCE").unwrap();
        let wall = Pixmap::load_png(format!("{folder}/desk-dark.png")).unwrap();
        for (name, w, h, r, glass) in [
            ("Dock", 1060.0, 72.0, 26.0, CLEAR),
            ("Control Center", 440.0, 672.0, 40.0, panel(true)),
        ] {
            let part = tiny_skia::IntRect::from_xywh(0, 0, w as u32 + 100, h as u32 + 100);
            let part = wall.clone_rect(part.unwrap()).unwrap();
            let mut times: Vec<f32> = (0..15)
                .map(|_| {
                    let mut canvas = part.clone();
                    let start = std::time::Instant::now();
                    lay(&mut canvas, &[(50.0, 50.0, w, h, r)], &glass, 1.25);
                    start.elapsed().as_secs_f32() * 1000.0
                })
                .collect();
            times.sort_by(f32::total_cmp);
            println!("{name}: {:.1} ms", times[7]);
        }
    }
}
