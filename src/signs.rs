//! The line icons of Control Center, Spotlight and the menus, all from one hand: each is a
//! path as SVG writes it, on a square 24 wide, drawn with round ends as thick at any size as
//! its neighbours'.

use tiny_skia::{Color, LineCap, LineJoin, Path, PathBuilder, Pixmap, Stroke, Transform};

/// What an icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sign {
    Anchor,
    Bin,
    Bluetooth,
    Calculator,
    Check,
    Clock,
    Close,
    Code,
    Convert,
    Dark,
    Edit,
    Enter,
    File,
    Film,
    Folder,
    Headphones,
    Keyboard,
    Left,
    Lines,
    Lock,
    Mirror,
    Moon,
    Mute,
    Nearby,
    /// A globe.
    Language,
    /// A bar of memory, and a processor.
    Memory,
    Next,
    Note,
    Pause,
    Person,
    Picture,
    Play,
    Power,
    Previous,
    Processor,
    Restart,
    Right,
    Screen,
    Screenshot,
    Search,
    Sliders,
    Sound,
    /// Its parts: the speaker, the near wave and the far one.
    SoundBody,
    SoundNear,
    SoundFar,
    Sun,
    Task,
    Timer,
    Wifi,
    /// Its parts: the dot with the lowest arc, the one over that, and the highest.
    WifiLow,
    WifiMiddle,
    WifiHigh,
    Wired,
}

impl Sign {
    fn path(self) -> &'static str {
        match self {
            Sign::Anchor => {
                "M12 8v13M5 11h14M2 15q2 6 10 6t10-6M2 15l4 1m16-1-4 1M15 5a3 3 0 1 1-6 0 3 3 0 0 1 6 0"
            }
            Sign::Bin => "M4 6h16M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7",
            Sign::Bluetooth => "M5 6l14 12-7 4V2l7 5L5 18",
            Sign::Calculator => {
                "M5 2h14v20H5ZM8.5 6h7v3h-7ZM8.5 13.5h.1m3.3 0h.1m3.3 0h.1M8.5 17.5h.1m3.3 0h.1m3.3 0h.1"
            }
            Sign::Check => "M4 12l5 5L20 6",
            Sign::Clock => "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 6v6l4 2",
            Sign::Close => "M6 6l12 12M18 6 6 18",
            Sign::Code => "M8 8l-5 4 5 4m8-8 5 4-5 4m-3-11-2 14",
            Sign::Convert => "M3 7h17m-5-5 5 5-5 5M21 17H4m5-5-5 5 5 5",
            Sign::Dark => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 3v18M15 5v14M18 6v12",
            Sign::Edit => "M3 21l1-5L17 3l4 4L8 20ZM14 6l4 4",
            Sign::Enter => "M20 5v9H4m5-5-5 5 5 5",
            Sign::File => "M5 2h9l5 5v15H5ZM14 2v6h5M9 12h6m-6 4h5",
            Sign::Film => "M2 5h20v14H2ZM10 9l5 3-5 3Z",
            Sign::Folder => "M2 6q0-2 2-2h5l2 3h9q2 0 2 2v9q0 2-2 2H4q-2 0-2-2ZM2 10h20",
            Sign::Headphones => {
                "M3 15v-3a9 9 0 0 1 18 0v3M3 14h4v7H5q-2 0-2-2ZM21 14h-4v7h2q2 0 2-2Z"
            }
            Sign::Keyboard => {
                "M2 5h20v14H2ZM6 9h.1m4 0h.1m4 0h.1m4 0h.1M6 12h.1m4 0h.1m4 0h.1m4 0h.1M8 15h8"
            }
            Sign::Language => {
                "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM2 12h20M12 2q-9 10 0 20 9-10 0-20"
            }
            Sign::Memory => "M2 6h20v11H2ZM6 10v3m4-3v3m4-3v3m4-3v3M6 17v2m6-2v2m6-2v2",
            Sign::Processor => {
                "M5 5h14v14H5ZM9 9h6v6H9ZM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3"
            }
            Sign::SoundBody => "M3 9h4l5-5v16l-5-5H3Z",
            Sign::SoundNear => "M16 8q4 4 0 8",
            Sign::SoundFar => "M19 5q6 7 0 14",
            Sign::Left => "M15 6l-6 6 6 6",
            Sign::Lines => "M4 6h16M4 12h16M4 18h10",
            Sign::Lock => "M5 11h14v10H5ZM8 11V7a4 4 0 0 1 8 0v4",
            Sign::Mirror => "M4 16H2V4h15v3M7 10h15v10H7Z",
            Sign::Moon => "M21 14A9.5 9.5 0 0 1 10 3 9.5 9.5 0 1 0 21 14Z",
            Sign::Mute => "M3 9h4l5-5v16l-5-5H3ZM16 9l6 6m0-6-6 6",
            Sign::Nearby => {
                "M8 16a6 6 0 1 1 8 0M5 19a10 10 0 1 1 14 0M12 14l-4 7h8ZM13 11a1 1 0 1 1-2 0 1 1 0 1 1 2 0"
            }
            Sign::Next => "M5 5l12 7-12 7ZM19 5v14",
            Sign::Note => {
                "M9 18V5l11-2v13M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0M20 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0"
            }
            Sign::Pause => "M8 5v14m8-14v14",
            Sign::Person => "M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0M4 21q0-7 8-7t8 7",
            Sign::Picture => {
                "M3 4h18v16H3ZM3 16l5-5 5 5 3-3 5 5M17 8.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 0 1 3 0"
            }
            Sign::Play => "M7 4v16l13-8Z",
            Sign::Power => "M12 2v9M6 5a9 9 0 1 0 12 0",
            Sign::Previous => "M19 5 7 12l12 7ZM5 5v14",
            Sign::Restart => "M20 12a8 8 0 1 1-2.6-5.9M18 2v5h-5",
            Sign::Right => "M9 6l6 6-6 6",
            Sign::Screen => "M3 5h18v12H3ZM8 21h8m-4-4v4",
            Sign::Screenshot => "M8 3H3v5m13-5h5v5M3 16v5h5m13-5v5h-5M7 8h10v8H7Z",
            Sign::Search => "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0ZM15 15l6 6",
            Sign::Sliders => {
                "M3 7h4m5 0h9M3 17h10m5 0h3M12 7a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0M18 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0"
            }
            Sign::Sound => "M3 9h4l5-5v16l-5-5H3ZM16 8q4 4 0 8M19 5q6 7 0 14",
            Sign::Sun => {
                "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1"
            }
            Sign::Task => "M3 4h18v5H3ZM3 13h7v7H3ZM14 13h7v7h-7Z",
            Sign::Timer => "M20 14a8 8 0 1 1-16 0 8 8 0 1 1 16 0ZM10 2h4M12 14l3-4M18 8l2-2",
            Sign::Wifi => "M2 8q10-9 20 0M5 12q7-6 14 0M8 16q4-4 8 0M12 20h.1",
            Sign::WifiLow => "M8 16q4-4 8 0M12 20h.1",
            Sign::WifiMiddle => "M5 12q7-6 14 0",
            Sign::WifiHigh => "M2 8q10-9 20 0",
            Sign::Wired => "M9 3h6v5H9ZM3 16h6v5H3ZM15 16h6v5h-6ZM12 8v4M6 16v-4h12v4",
        }
    }
}

/// Draws `sign` in `ink`, `size` pixels wide with its middle at `(cx, cy)`.
pub fn draw(canvas: &mut Pixmap, sign: Sign, cx: f32, cy: f32, size: f32, ink: Color) {
    let Some(path) = parse(sign.path()) else {
        return;
    };
    let k = size / 24.0;
    let at = Transform::from_row(k, 0.0, 0.0, k, cx - size / 2.0, cy - size / 2.0);
    let paint = crate::render::paint(ink);
    let stroke = Stroke {
        width: match sign {
            Sign::Pause => 3.0,
            _ => 1.8,
        },
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    canvas.stroke_path(&path, &paint, &stroke, at, None);
}

/// The path SVG writes as `text`, of the commands the signs use. None if there's one it doesn't
/// know, or a number is missing.
fn parse(text: &str) -> Option<Path> {
    let mut rest = text;
    let mut path = PathBuilder::new();
    let mut command = ' ';
    // Where it is, where this piece began, and the last bend's handle, for `t`.
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let mut start = (0.0, 0.0);
    let mut handle = None;
    loop {
        rest = rest.trim_start_matches([' ', ',']);
        let Some(next) = rest.chars().next() else {
            break;
        };
        if next.is_ascii_alphabetic() {
            command = next;
            rest = &rest[1..];
        } else if command == 'M' || command == 'm' {
            // More points after the first are lines.
            command = if command == 'M' { 'L' } else { 'l' };
        }
        let own = command.is_ascii_lowercase();
        let (ox, oy) = if own { (x, y) } else { (0.0, 0.0) };
        let mut number = || {
            let (value, left) = number(rest)?;
            rest = left;
            Some(value)
        };
        let mut bend = None;
        match command.to_ascii_lowercase() {
            'm' => {
                (x, y) = (ox + number()?, oy + number()?);
                start = (x, y);
                path.move_to(x, y);
            }
            'l' => {
                (x, y) = (ox + number()?, oy + number()?);
                path.line_to(x, y);
            }
            'h' => {
                x = ox + number()?;
                path.line_to(x, y);
            }
            'v' => {
                y = oy + number()?;
                path.line_to(x, y);
            }
            'q' => {
                let (hx, hy) = (ox + number()?, oy + number()?);
                (x, y) = (ox + number()?, oy + number()?);
                path.quad_to(hx, hy, x, y);
                bend = Some((hx, hy));
            }
            // Bends on as the last one did.
            't' => {
                let (hx, hy) = handle.map_or((x, y), |(hx, hy)| (2.0 * x - hx, 2.0 * y - hy));
                (x, y) = (ox + number()?, oy + number()?);
                path.quad_to(hx, hy, x, y);
                bend = Some((hx, hy));
            }
            'a' => {
                let (r, _, _) = (number()?, number()?, number()?);
                let (large, sweep) = (number()? != 0.0, number()? != 0.0);
                let to = (ox + number()?, oy + number()?);
                arc(&mut path, (x, y), to, r, large, sweep);
                (x, y) = to;
            }
            'z' => {
                path.close();
                (x, y) = start;
            }
            _ => return None,
        }
        handle = bend;
    }
    path.finish()
}

/// The number `text` starts with, and what follows it: "-5.5.5" is -5.5 and then .5.
fn number(text: &str) -> Option<(f32, &str)> {
    let text = text.trim_start_matches([' ', ',']);
    let mut point = false;
    let end = text
        .char_indices()
        .find(|&(i, c)| match c {
            '-' => i > 0,
            '.' => std::mem::replace(&mut point, true),
            c => !c.is_ascii_digit(),
        })
        .map_or(text.len(), |(i, _)| i);
    Some((text[..end].parse().ok()?, &text[end..]))
}

/// Part of a circle of radius `r` between two points: the long way round if `large`, clockwise
/// if `sweep`.
fn arc(path: &mut PathBuilder, from: (f32, f32), to: (f32, f32), r: f32, large: bool, sweep: bool) {
    let (dx, dy) = ((to.0 - from.0) / 2.0, (to.1 - from.1) / 2.0);
    let half = dx.hypot(dy);
    if half == 0.0 {
        return;
    }
    // A circle too small to reach is as large as it takes.
    let r = r.max(half);
    let out = (r * r - half * half).max(0.0).sqrt() / half;
    let side = if large == sweep { -1.0 } else { 1.0 };
    let (cx, cy) = (
        (from.0 + to.0) / 2.0 - side * out * dy,
        (from.1 + to.1) / 2.0 + side * out * dx,
    );
    let begin = (from.1 - cy).atan2(from.0 - cx);
    let end = (to.1 - cy).atan2(to.0 - cx);
    let round = std::f32::consts::TAU;
    let turn = match sweep {
        true => (end - begin).rem_euclid(round),
        false => -(begin - end).rem_euclid(round),
    };
    // A quarter at most in one curve.
    let steps = (turn.abs() / (round / 4.0)).ceil().max(1.0);
    let step = turn / steps;
    let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
    let mut angle = begin;
    for _ in 0..steps as u32 {
        let (sin, cos) = angle.sin_cos();
        let (sin_to, cos_to) = (angle + step).sin_cos();
        path.cubic_to(
            cx + r * cos - k * sin,
            cy + r * sin + k * cos,
            cx + r * cos_to + k * sin_to,
            cy + r * sin_to - k * cos_to,
            cx + r * cos_to,
            cy + r * sin_to,
        );
        angle += step;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sign; 53] = [
        Sign::Language,
        Sign::Memory,
        Sign::Processor,
        Sign::SoundBody,
        Sign::SoundNear,
        Sign::SoundFar,
        Sign::WifiLow,
        Sign::WifiMiddle,
        Sign::WifiHigh,
        Sign::Calculator,
        Sign::Code,
        Sign::Film,
        Sign::Picture,
        Sign::Anchor,
        Sign::Bin,
        Sign::Bluetooth,
        Sign::Check,
        Sign::Clock,
        Sign::Close,
        Sign::Convert,
        Sign::Dark,
        Sign::Edit,
        Sign::Enter,
        Sign::File,
        Sign::Folder,
        Sign::Headphones,
        Sign::Keyboard,
        Sign::Left,
        Sign::Lines,
        Sign::Lock,
        Sign::Mirror,
        Sign::Moon,
        Sign::Mute,
        Sign::Nearby,
        Sign::Next,
        Sign::Note,
        Sign::Pause,
        Sign::Person,
        Sign::Play,
        Sign::Power,
        Sign::Previous,
        Sign::Restart,
        Sign::Right,
        Sign::Screen,
        Sign::Screenshot,
        Sign::Search,
        Sign::Sliders,
        Sign::Sound,
        Sign::Sun,
        Sign::Task,
        Sign::Timer,
        Sign::Wifi,
        Sign::Wired,
    ];

    #[test]
    fn every_sign_is_read_and_stays_in_its_square() {
        for sign in ALL {
            let path = parse(sign.path()).unwrap_or_else(|| panic!("{sign:?}"));
            let b = path.compute_tight_bounds().unwrap();
            let inside =
                b.left() >= 0.8 && b.top() >= 0.8 && b.right() <= 23.1 && b.bottom() <= 23.1;
            assert!(inside, "{sign:?}: {b:?}");
        }
    }

    #[test]
    fn numbers_run_together_as_svg_lets_them() {
        assert_eq!(number("-5.5.5-1"), Some((-5.5, ".5-1")));
        assert_eq!(number(" 12h3"), Some((12.0, "h3")));
        assert_eq!(number("h3"), None);
    }

    #[test]
    fn arcs_go_round_the_right_way() {
        // The left half of a circle, from the top down.
        let half = parse("M12 3a9 9 0 0 0 0 18").unwrap().bounds();
        assert!(
            (half.left() - 3.0).abs() < 0.1 && half.right() < 12.1,
            "{half:?}"
        );
        // Two halves make a whole one.
        let whole = parse("M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0").unwrap();
        let b = whole.bounds();
        for (edge, at) in [
            (b.left(), 3.0),
            (b.top(), 3.0),
            (b.right(), 21.0),
            (b.bottom(), 21.0),
        ] {
            assert!((edge - at).abs() < 0.1, "{b:?}");
        }
    }

    #[test]
    #[ignore = "writes target/signs.png"]
    fn preview_signs() {
        let (side, across) = (72.0, 14);
        let rows = ALL.len().div_ceil(across);
        let mut sheet = Pixmap::new(across as u32 * 72, rows as u32 * 72).unwrap();
        sheet.fill(Color::from_rgba8(244, 246, 250, 255));
        let ink = Color::from_rgba8(23, 25, 30, 255);
        for (i, sign) in ALL.into_iter().enumerate() {
            let at = |n: usize| (n as f32 + 0.5) * side;
            draw(&mut sheet, sign, at(i % across), at(i / across), 46.0, ink);
        }
        sheet.save_png("target/signs.png").unwrap();
    }
}
