//! Liquid Glass as Apple draws it: a clear piece that is thick at its edge, where it bends what's
//! behind it as a lens does, each colour a little differently, and whose rim catches the light.
//! Panels have a rim of it round Windows' live blur (`rim`), drawn once from a still picture of
//! what they open over, so that it costs nothing afterwards. Whole pieces that melt into one are
//! only in tests' pictures so far (`lay`).

use tiny_skia::{Pixmap, PremultipliedColorU8};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{BitBlt, GetDC, ReleaseDC, SRCCOPY};

/// A rounded piece: left, top, width, height and its corners' radius, in pixels.
#[cfg(test)]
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
#[cfg(test)]
fn distance((x, y): (f32, f32), (left, top, w, h, r): Piece) -> f32 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let dx = (x - left - w / 2.0).abs() - (w / 2.0 - r);
    let dy = (y - top - h / 2.0).abs() - (h / 2.0 - r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// The same for all of `pieces`, joined smoothly where they are nearer than `melt`.
#[cfg(test)]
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
#[cfg(test)]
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

/// What was on the screen behind a panel as it opened.
pub struct Behind {
    /// Where on the screen it was taken from.
    area: RECT,
    picture: Pixmap,
}

impl Behind {
    /// Takes `area` of the screen, before the panel itself is there.
    pub fn take(area: RECT) -> Option<Self> {
        let (wide, tall) = (area.right - area.left, area.bottom - area.top);
        let surface = crate::surface::Surface::new(wide as u32, tall as u32)?;
        let copied = unsafe {
            let screen = GetDC(None);
            let (x, y) = (area.left, area.top);
            let copied = BitBlt(surface.dc(), 0, 0, wide, tall, Some(screen), x, y, SRCCOPY);
            ReleaseDC(None, screen);
            copied
        };
        copied.ok()?;
        let mut picture = Pixmap::new(wide as u32, tall as u32)?;
        for (to, from) in
            (picture.data_mut().chunks_exact_mut(4)).zip(surface.bytes().chunks_exact(4))
        {
            to.copy_from_slice(&[from[2], from[1], from[0], 255]);
        }
        Some(Self { area, picture })
    }

    #[cfg(test)]
    pub fn of(picture: Pixmap, at: POINT) -> Self {
        let area = RECT {
            left: at.x,
            top: at.y,
            right: at.x + picture.width() as i32,
            bottom: at.y + picture.height() as i32,
        };
        Self { area, picture }
    }

    /// Whether all of `area` is in it.
    pub fn holds(&self, area: RECT) -> bool {
        (area.left >= self.area.left && area.top >= self.area.top)
            && (area.right <= self.area.right && area.bottom <= self.area.bottom)
    }

    /// The darkest and the brightest it is in `area`, 0 to 1, each over a patch as big as a word:
    /// what words on the glass have to be read over.
    pub fn light(&self, area: RECT) -> (f32, f32) {
        const PATCH: usize = 32;
        let wide = self.picture.width() as usize;
        let clamp = |v: i32, most: u32| v.clamp(0, most as i32) as usize;
        let xs = clamp(area.left - self.area.left, self.picture.width())
            ..clamp(area.right - self.area.left, self.picture.width());
        let ys = clamp(area.top - self.area.top, self.picture.height())
            ..clamp(area.bottom - self.area.top, self.picture.height());
        let pixels = self.picture.pixels();
        let (mut least, mut most) = (1.0f32, 0.0f32);
        for top in ys.clone().step_by(PATCH) {
            for left in xs.clone().step_by(PATCH) {
                let (mut sum, mut count) = (0.0, 0.0);
                for y in (top..(top + PATCH).min(ys.end)).step_by(4) {
                    for x in (left..(left + PATCH).min(xs.end)).step_by(4) {
                        let p = pixels[y * wide + x];
                        let of = |c: u8, share: f32| f32::from(c) * share / 255.0;
                        sum += of(p.red(), 0.213) + of(p.green(), 0.715) + of(p.blue(), 0.072);
                        count += 1.0;
                    }
                }
                let mean = sum / count;
                (least, most) = (least.min(mean), most.max(mean));
            }
        }
        (least.min(most), most)
    }

    fn sample(&self, x: f32, y: f32, c: usize) -> f32 {
        let (wide, tall) = (
            self.picture.width() as usize,
            self.picture.height() as usize,
        );
        let x = (x - 0.5 - self.area.left as f32).clamp(0.0, wide as f32 - 1.001);
        let y = (y - 0.5 - self.area.top as f32).clamp(0.0, tall as f32 - 1.001);
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let data = self.picture.data();
        let at = |x: usize, y: usize| f32::from(data[(y * wide + x) * 4 + c]);
        let (x1, y1) = ((x0 + 1).min(wide - 1), (y0 + 1).min(tall - 1));
        let above = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
        let below = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
        above * (1.0 - fy) + below * fy
    }
}

/// How bent and lit the glass is `depth` pixels inside its edge, where the way out is `(nx, ny)`:
/// how far to look inwards, how far it is through the bevel, the light and the shade.
pub fn at_depth(depth: f32, (nx, ny): (f32, f32), glass: &Liquid, s: f32) -> (f32, f32, f32, f32) {
    let bevel = glass.bevel * s;
    let t = (depth / bevel).clamp(0.0, 1.0);
    let bend = (1.0 - t).powf(2.6) * glass.bend * bevel;
    // Light from the upper left, that comes out again at the lower right.
    let facing = -(nx * 0.5 + ny * 0.866);
    let caught = facing.max(0.0).powf(1.6) + 0.75 * (-facing).max(0.0).powf(2.4);
    let line = (1.0 - ((depth - 0.8 * s) / (1.1 * s)).abs()).clamp(0.0, 1.0);
    let glow = (1.0 - depth / (0.55 * bevel)).clamp(0.0, 1.0).powi(2);
    let lit = glass.light * (line * (0.22 + 0.78 * caught) + 0.2 * glow * caught);
    // A thin darker line inside the rim gives it thickness.
    let shade = (1.0 - ((depth - 2.6 * s) / (1.6 * s)).abs()).clamp(0.0, 1.0);
    (
        bend,
        t,
        lit.min(1.0),
        0.16 * shade * (1.0 - caught.min(1.0)),
    )
}

/// The rim of the glass at `bar` on a canvas of `size` whose top left is at `origin` on the
/// screen, bending what's `behind`. The middle is left empty: the live blur shows there.
pub fn rim(
    behind: Option<&Behind>,
    origin: POINT,
    size: (u32, u32),
    bar: &crate::glass::Bar,
    glass: &Liquid,
    s: f32,
) -> Option<Pixmap> {
    let mut canvas = Pixmap::new(size.0, size.1)?;
    let (hw, hh) = (bar.width / 2.0, bar.height / 2.0);
    let (cx, cy) = (bar.left + hw, bar.top + hh);
    let r = bar.radius.min(hw).min(hh);
    let bevel = glass.bevel * s;
    let wide = size.0 as usize;
    let xs = bar.left.floor().max(0.0) as usize..((bar.left + bar.width).ceil() as usize).min(wide);
    let ys = bar.top.floor().max(0.0) as usize
        ..((bar.top + bar.height).ceil() as usize).min(size.1 as usize);
    let pixels = canvas.pixels_mut();
    let (tint, share) = glass.tint;
    for y in ys {
        let py = y as f32 + 0.5;
        let dy = (py - cy).abs() - (hh - r);
        // Within the bevel of the top or bottom, or only of the sides.
        let whole = hh - (py - cy).abs() < bevel.max(r);
        let mut x = xs.start;
        while x < xs.end {
            let px = x as f32 + 0.5;
            if !whole && hw - (px - cx).abs() > bevel {
                // On to the other side: there's nothing in between.
                x = (cx + hw - bevel).floor().max(x as f32 + 1.0) as usize;
                continue;
            }
            let dx = (px - cx).abs() - (hw - r);
            let out = dx.max(0.0).hypot(dy.max(0.0));
            let depth = r - out - dx.max(dy).min(0.0);
            let cover = (0.5 + depth).clamp(0.0, 1.0);
            let i = y * wide + x;
            x += 1;
            if cover <= 0.0 || depth > bevel {
                continue;
            }
            let (sx, sy) = ((px - cx).signum(), (py - cy).signum());
            let n = match (dx > 0.0, dy > 0.0) {
                (true, true) => (dx / out.max(1e-3) * sx, dy / out.max(1e-3) * sy),
                _ if dx > dy => (sx, 0.0),
                _ => (0.0, sy),
            };
            let (bend, t, lit, shade) = at_depth(depth, n, glass, s);
            let mut colour = [255.0; 3];
            let mut body = 0.0;
            if let Some(behind) = behind {
                // It goes over into the blur where the bevel ends.
                body = 1.0 - t * t * (3.0 - 2.0 * t);
                let share = share * (0.45 + 0.55 * t);
                for (c, value) in colour.iter_mut().enumerate() {
                    let by = bend * (1.0 + (c as f32 - 1.0) * glass.rainbow);
                    let (x, y) = (px - n.0 * by, py - n.1 * by);
                    let seen = behind.sample(origin.x as f32 + x, origin.y as f32 + y, c);
                    *value = (seen + (tint[c] - seen) * share) * (1.0 - shade);
                }
            }
            let alpha = body + (1.0 - body) * lit;
            let put = |c: f32| ((c * body * (1.0 - lit) + 255.0 * lit) * cover).round() as u8;
            let a = (alpha * cover * 255.0).round() as u8;
            let own = colour.map(|c| put(c).min(a));
            if let Some(pixel) = PremultipliedColorU8::from_rgba(own[0], own[1], own[2], a) {
                pixels[i] = pixel;
            }
        }
    }
    Some(canvas)
}

#[cfg(test)]
fn colours(canvas: &Pixmap) -> Vec<f32> {
    let pixels = canvas.pixels().iter();
    pixels
        .flat_map(|p| [p.red(), p.green(), p.blue()].map(f32::from))
        .collect()
}

#[cfg(test)]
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
#[cfg(test)]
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

/// The Dock's edge, with as much of its colour as the rest of it has.
pub fn dock([r, g, b, a]: [u8; 4]) -> Liquid {
    Liquid {
        tint: ([r, g, b].map(f32::from), f32::from(a) / 255.0),
        ..CLEAR
    }
}

/// Panels full of words: more blurred, and with enough of its own colour to read on.
pub fn panel(dark: bool, [r, g, b, a]: [u8; 4]) -> Liquid {
    let tint = ([r, g, b].map(f32::from), f32::from(a) / 255.0);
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

    #[test]
    fn the_rim_bends_its_edge_and_leaves_the_middle_to_the_blur() {
        // Black at the left, white at the right.
        let mut picture = Pixmap::new(300, 200).unwrap();
        for (i, p) in picture.pixels_mut().iter_mut().enumerate() {
            let v = (i % 300 * 255 / 299) as u8;
            *p = PremultipliedColorU8::from_rgba(v, v, v, 255).unwrap();
        }
        let behind = Behind::of(picture, POINT { x: 10, y: 20 });
        let bar = crate::glass::Bar {
            left: 0.0,
            top: 0.0,
            width: 240.0,
            height: 150.0,
            radius: 32.0,
        };
        let at = POINT { x: 40, y: 40 };
        let glass = panel(true, [0, 0, 0, 0]);
        let rim = rim(Some(&behind), at, (240, 150), &bar, &glass, 1.0).unwrap();
        let pixel = |x: usize, y: usize| rim.pixels()[y * 240 + x];
        assert_eq!(pixel(120, 75).alpha(), 0, "the live blur shows there");
        assert_eq!(pixel(0, 0).alpha(), 0, "outside its corner");
        assert_eq!(pixel(4, 75).alpha() > 200, true);
        // The left edge shows what lies further in, which is brighter here; the right one darker.
        let straight = |x: i32| ((at.x + x - 10) * 255 / 299) as u8;
        assert!(pixel(5, 75).green() > straight(5) + 4);
        assert!(pixel(234, 75).green() < straight(234) - 4);
        // Without a picture only the light is left.
        let bare = super::rim(None, at, (240, 150), &bar, &glass, 1.0).unwrap();
        assert!(bare.pixels()[75 * 240 + 12].alpha() < 40);
        assert!(!behind.holds(RECT {
            left: 0,
            top: 30,
            right: 50,
            bottom: 60
        }));
        let area = RECT {
            left: 10,
            top: 20,
            right: 310,
            bottom: 220,
        };
        let (least, most) = behind.light(area);
        assert!(least < 0.1 && most > 0.9, "{least} {most}");
    }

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
            (
                "Control Center",
                440.0,
                672.0,
                40.0,
                panel(true, [24, 26, 33, 150]),
            ),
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
            let behind = Behind::of(part.clone(), POINT { x: 0, y: 0 });
            let bar = crate::glass::Bar {
                left: 50.0,
                top: 50.0,
                width: w,
                height: h,
                radius: r,
            };
            let size = (part.width(), part.height());
            let at = POINT { x: 0, y: 0 };
            let mut times: Vec<f32> = (0..25)
                .map(|_| {
                    let start = std::time::Instant::now();
                    std::hint::black_box(rim(Some(&behind), at, size, &bar, &glass, 1.25));
                    start.elapsed().as_secs_f32() * 1000.0
                })
                .collect();
            times.sort_by(f32::total_cmp);
            println!("{name}, only its rim: {:.1} ms", times[12]);
            let start = std::time::Instant::now();
            std::hint::black_box(behind.light(behind.area));
            println!(
                "{name}, how bright: {:.2} ms",
                start.elapsed().as_secs_f32() * 1000.0
            );
        }
    }
}
