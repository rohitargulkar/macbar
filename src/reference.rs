//! For tests' pictures only: a panel as it looks on the desktop of the design it's made after,
//! beside the design's own picture of it. The pictures come from the folder that
//! `MACBAR_REFERENCE` names; without it the panel stands on a plain colour.

use tiny_skia::{Color, FillRule, Mask, Pixmap, Transform};

use crate::glass::Bar;

/// The scale of the screen drawn: 1.25 as Rohit's, or what `MACBAR_REFERENCE_SCALE` says. The
/// design's pictures in `MACBAR_REFERENCE` have to be at the same.
pub fn scale() -> f32 {
    let asked = std::env::var("MACBAR_REFERENCE_SCALE").ok();
    asked.and_then(|scale| scale.parse().ok()).unwrap_or(1.25)
}

/// `px`, measured at 125 %, on the screen drawn.
pub fn at(px: i32) -> i32 {
    (px as f32 * scale() / 1.25).round() as i32
}

/// Shows `panel`, whose window's top left is at `(x, y)` on the screen, over the desktop with
/// its glass at each of `sheets`, and saves the part of the screen round it to
/// `target/coast/<name>-<look>.png`, with the design's picture `reference` at the left. At
/// another scale than 125 % the name has that too.
pub fn compare(
    name: &str,
    reference: &str,
    panel: &Pixmap,
    (x, y): (i32, i32),
    sheets: &[(Bar, crate::glass::Look)],
) {
    let look = if crate::theme::dark() {
        "dark"
    } else {
        "light"
    };
    let folder = std::env::var("MACBAR_REFERENCE").unwrap_or_default();
    let read = |name: &str| Pixmap::load_png(format!("{folder}/{name}-{look}.png")).ok();
    let mut screen = read("desk").unwrap_or_else(|| {
        let mut plain = Pixmap::new(at(1600) as u32, at(1000) as u32).unwrap();
        plain.fill(Color::from_rgba8(96, 132, 160, 255));
        plain
    });
    for (bar, look) in sheets {
        glass(&mut screen, (x, y), bar, *look);
    }
    screen.draw_pixmap(
        x,
        y,
        panel.as_ref(),
        &Default::default(),
        Transform::identity(),
        None,
    );
    // The part round the panel, a little more than its window.
    let from = (x.max(0) as u32, y.max(0) as u32);
    let (right, bottom) = (x + panel.width() as i32, y + panel.height() as i32);
    let area = tiny_skia::IntRect::from_ltrb(
        from.0 as i32,
        from.1 as i32,
        right.min(screen.width() as i32),
        bottom.min(screen.height() as i32),
    )
    .unwrap();
    let ours = screen.clone_rect(area).unwrap();
    let mut sheet = Pixmap::new(2 * ours.width() + 12, ours.height()).unwrap();
    sheet.fill(Color::WHITE);
    let mut put = |picture: &Pixmap, x: i32| {
        sheet.draw_pixmap(
            x,
            0,
            picture.as_ref(),
            &Default::default(),
            Transform::identity(),
            None,
        );
    };
    if let Some(theirs) = read(reference).and_then(|picture| picture.clone_rect(area)) {
        put(&theirs, 0);
    }
    put(&ours, ours.width() as i32 + 12);
    std::fs::create_dir_all("target/coast").unwrap();
    let percent = match (scale() * 100.0) as i32 {
        125 => String::new(),
        percent => format!("-{percent}"),
    };
    sheet
        .save_png(format!("target/coast/{name}-{look}{percent}.png"))
        .unwrap();
}

/// The part `(x, y, width, height)`, measured at 125 %, of the design's picture `name`.
pub fn part(name: &str, (x, y, w, h): (i32, i32, u32, u32)) -> Option<Pixmap> {
    let folder = std::env::var("MACBAR_PARTS").or_else(|_| std::env::var("MACBAR_REFERENCE"));
    let folder = folder.ok()?;
    let picture = Pixmap::load_png(format!("{folder}/{name}.png")).ok()?;
    let (w, h) = (at(w as i32) as u32, at(h as i32) as u32);
    picture.clone_rect(tiny_skia::IntRect::from_xywh(at(x), at(y), w, h)?)
}

/// Draws on `screen` what Windows does for a panel's glass: a shadow, what's behind blurred with
/// its colours lifted, the tint and the edge.
fn glass(screen: &mut Pixmap, (x, y): (i32, i32), bar: &Bar, look: crate::glass::Look) {
    let (left, top) = (x as f32 + bar.left, y as f32 + bar.top);
    let (w, h, r) = (bar.width, bar.height, bar.radius);
    let at = windows::Win32::Foundation::POINT { x: 0, y: 0 };
    let behind = crate::liquid::Behind::of(screen.clone(), at);
    let blurred = blur(screen, look.saturation);
    let shadow = crate::render::Shadow {
        steps: 14,
        spread: 2.6,
        drop: 13.0,
        alpha: 5,
    };
    crate::render::shadow(screen, left, top, w, h, r, shadow);
    let shape = crate::render::rounded_rect(left, top, w, h, r).unwrap();
    let mut mask = Mask::new(screen.width(), screen.height()).unwrap();
    mask.fill_path(&shape, FillRule::Winding, true, Transform::identity());
    let all = Default::default();
    screen.draw_pixmap(
        0,
        0,
        blurred.as_ref(),
        &all,
        Transform::identity(),
        Some(&mask),
    );
    let dark = crate::theme::dark();
    let mut own = crate::theme::pick(look.tint.0, look.tint.1);
    let area = windows::Win32::Foundation::RECT {
        left: left as i32,
        top: top as i32,
        right: (left + w) as i32,
        bottom: (top + h) as i32,
    };
    if look.liquid {
        own = crate::glass::enough(own, dark, behind.light(area));
    }
    let tint = Color::from_rgba8(own[0], own[1], own[2], own[3]);
    crate::render::fill_rounded(screen, left, top, w, h, r, tint);
    if look.rim {
        let place = Bar {
            left,
            top,
            width: w,
            height: h,
            radius: r,
        };
        let size = (screen.width(), screen.height());
        let liquid = match look.liquid {
            true => crate::liquid::panel(dark, own),
            false => crate::liquid::dock(own),
        };
        crate::design::sheen(screen, &shape, (top, h), 1.0);
        let rim = crate::liquid::rim(Some(&behind), at, size, &place, &liquid, scale()).unwrap();
        crate::render::blit(screen, &rim, 0.0, 0.0, 1.0);
    }
}

/// `picture` blurred as CSS's `blur(25px)` does, its colours `saturation` times as strong.
fn blur(picture: &Pixmap, saturation: f32) -> Pixmap {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let reach = (24.8 * scale()).round() as usize;
    let mut from: Vec<[f32; 3]> = picture
        .data()
        .chunks_exact(4)
        .map(|px| [px[0], px[1], px[2]].map(f32::from))
        .collect();
    // Three passes of an even blur come close to a round one.
    for _ in 0..3 {
        for along in [true, false] {
            let (lines, long) = if along { (h, w) } else { (w, h) };
            let at = |line: usize, i: usize| if along { line * w + i } else { i * w + line };
            let mut to = vec![[0.0; 3]; from.len()];
            for line in 0..lines {
                let mut sum = [0.0; 3];
                let clamp = |i: isize| i.clamp(0, long as isize - 1) as usize;
                for i in -(reach as isize)..=reach as isize {
                    let px = from[at(line, clamp(i))];
                    (0..3).for_each(|c| sum[c] += px[c]);
                }
                for i in 0..long {
                    to[at(line, i)] = sum.map(|v| v / (2 * reach + 1) as f32);
                    let come = from[at(line, clamp(i as isize + reach as isize + 1))];
                    let gone = from[at(line, clamp(i as isize - reach as isize))];
                    (0..3).for_each(|c| sum[c] += come[c] - gone[c]);
                }
            }
            from = to;
        }
    }
    let mut out = picture.clone();
    for (px, [r, g, b]) in out.data_mut().chunks_exact_mut(4).zip(from) {
        let grey = 0.213 * r + 0.715 * g + 0.072 * b;
        for (to, v) in px.iter_mut().zip([r, g, b]) {
            *to = (grey + (v - grey) * saturation).clamp(0.0, 255.0) as u8;
        }
    }
    out
}
