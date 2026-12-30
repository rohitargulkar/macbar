//! The line icons of Control Center, Spotlight and the menus, all from one hand: each is a
//! path as SVG writes it, on a square 24 wide, drawn with round ends as thick at any size as
//! its neighbours'.

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Path, PathBuilder, Pixmap, Stroke, Transform};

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
    /// A dial without its hand.
    Dial,
    Edit,
    Enter,
    File,
    Film,
    Folder,
    Gauge,
    Headphones,
    Keyboard,
    Left,
    Lines,
    Lock,
    Mirror,
    Moon,
    Mute,
    Nearby,
    Next,
    Note,
    Pause,
    Person,
    Picture,
    Play,
    Power,
    Previous,
    Restart,
    Right,
    Screen,
    Screenshot,
    Search,
    Sliders,
    Sound,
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
            Sign::Bluetooth => "M6 7l12 10-6 5V2l6 5L6 17",
            Sign::Calculator => {
                "M5 2h14v20H5ZM8.5 6h7v3h-7ZM8.5 13.5h.1m3.3 0h.1m3.3 0h.1M8.5 17.5h.1m3.3 0h.1m3.3 0h.1"
            }
            Sign::Check => "M4 12l5 5L20 6",
            Sign::Clock => "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 6v6l4 2",
            Sign::Close => "M6 6l12 12M18 6 6 18",
            Sign::Code => "M8 8l-5 4 5 4m8-8 5 4-5 4m-3-11-2 14",
            Sign::Convert => "M3 7h17m-5-5 5 5-5 5M21 17H4m5-5-5 5 5 5",
            Sign::Dark => "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 3v18",
            Sign::Dial => "M4 18a10 10 0 1 1 16 0Z",
            Sign::Edit => "M3 21l1-5L17 3l4 4L8 20ZM14 6l4 4",
            Sign::Enter => "M20 5v9H4m5-5-5 5 5 5",
            Sign::File => "M5 2h9l5 5v15H5ZM14 2v6h5M9 12h6m-6 4h5",
            Sign::Film => "M2 5h20v14H2ZM10 9l5 3-5 3Z",
            Sign::Folder => "M2 6q0-2 2-2h5l2 3h9q2 0 2 2v9q0 2-2 2H4q-2 0-2-2ZM2 10h20",
            Sign::Gauge => "M4 18a10 10 0 1 1 16 0ZM12 14l5-6",
            Sign::Headphones => {
                "M3 16v-4a9 9 0 0 1 18 0v4M3 14q0-2 2-2h2v9H5q-2 0-2-2zM21 14q0-2-2-2h-2v9h2q2 0 2-2z"
            }
            Sign::Keyboard => {
                "M2 5h20v14H2ZM6 9h.1m4 0h.1m4 0h.1m4 0h.1M6 12h.1m4 0h.1m4 0h.1m4 0h.1M8 15h8"
            }
            Sign::Left => "M15 5l-7 7 7 7",
            Sign::Lines => "M4 6h16M4 12h16M4 18h10",
            Sign::Lock => "M5 11h14v10H5ZM8 11V7a4 4 0 0 1 8 0v4",
            Sign::Mirror => "M2 9h14v11H2ZM7 6V4h15v11h-3",
            Sign::Moon => "M20.5 14A9 9 0 0 1 10 3a9.2 9.2 0 1 0 10.5 11Z",
            Sign::Mute => "M3 9h4l5-5v16l-5-5H3zM16 9l6 6m0-6-6 6",
            Sign::Nearby => "M5 18a10 10 0 1 1 14 0M8 15a6 6 0 1 1 8 0M12 10h.01M9 21l3-5 3 5Z",
            Sign::Next => "M13 12 3 5v14zM22 12 12 5v14Z",
            Sign::Note => {
                "M9 18V5l11-2v13M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0M20 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0"
            }
            Sign::Pause => "M5 4h5v16H5zm9 0h5v16h-5z",
            Sign::Person => "M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0M4 21q0-7 8-7t8 7",
            Sign::Picture => {
                "M3 4h18v16H3ZM3 16l5-5 5 5 3-3 5 5M17 8.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 0 1 3 0"
            }
            Sign::Play => "M6 4Q6 2 8 3L21 11Q22 12 21 13L8 21Q6 22 6 20Z",
            Sign::Power => "M12 2v9M6 5a9 9 0 1 0 12 0",
            Sign::Previous => "M11 12l10-7v14zM2 12l10-7v14Z",
            Sign::Restart => "M20 12a8 8 0 1 1-2.6-5.9M18 2v5h-5",
            Sign::Right => "M9 5l7 7-7 7",
            Sign::Screen => "M3 5h18v12H3ZM8 21h8m-4-4v4",
            Sign::Screenshot => "M8 3H3v5m13-5h5v5M3 16v5h5m13-5v5h-5M12 8v8m-4-4h8",
            Sign::Search => "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0m-2 5 6 6",
            Sign::Sliders => {
                "M6 3.5h12a3.3 3.3 0 0 1 0 6.6H6a3.3 3.3 0 0 1 0-6.6M6 14h12a3.3 3.3 0 0 1 0 6.6H6A3.3 3.3 0 0 1 6 14 M6.4 6.8h.5m10.3 10.5h.5"
            }
            Sign::Sound => "M3 9h4l5-5v16l-5-5H3zM16 9q3 3 0 6m3-9q6 6 0 12",
            Sign::Sun => {
                "M16.5 12a4.5 4.5 0 1 1-9 0 4.5 4.5 0 0 1 9 0M12 1v3m0 16v3M1 12h3m16 0h3M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2"
            }
            Sign::Task => "M2 5h12v10H2Zm16 4h4v10H8v-1",
            Sign::Timer => "M20 14a8 8 0 1 1-16 0 8 8 0 0 1 16 0M10 2h4m-2 4V2m6 6 2-2m-8 8 3-4",
            Sign::Wifi => "M2 8Q12-1 22 8M5.5 12Q12 6 18.5 12M9 16q3-3 6 0M12 19h.1",
            Sign::WifiLow => "M9 16q3-3 6 0M12 19h.1",
            Sign::WifiMiddle => "M5.5 12Q12 6 18.5 12",
            Sign::WifiHigh => "M2 8Q12-1 22 8",
            Sign::Wired => "M9 3h6v5H9ZM3 16h6v5H3ZM15 16h6v5h-6ZM12 8v4M6 16v-4h12v4",
        }
    }

    /// Drawn whole and not in outline.
    fn solid(self) -> bool {
        matches!(self, Sign::Play | Sign::Pause | Sign::Previous | Sign::Next)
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
    if sign.solid() {
        canvas.fill_path(&path, &paint, FillRule::Winding, at, None);
    }
    if sign == Sign::Dark
        && let Some(half) = parse("M12 3a9 9 0 0 0 0 18Z")
    {
        canvas.fill_path(&half, &paint, FillRule::Winding, at, None);
    }
    let stroke = Stroke {
        width: match sign {
            _ if sign.solid() => 1.0,
            Sign::Wifi | Sign::WifiLow | Sign::WifiMiddle | Sign::WifiHigh => 2.6,
            _ => 1.9,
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

    const ALL: [Sign; 49] = [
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
        Sign::Dial,
        Sign::Edit,
        Sign::Enter,
        Sign::File,
        Sign::Folder,
        Sign::Gauge,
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
