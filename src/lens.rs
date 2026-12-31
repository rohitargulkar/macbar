//! The glass of the Dock and the menu bar, which stay up all day: over a wallpaper that holds
//! still they're drawn once from a blurred picture of it, so that Windows has nothing to blur
//! anew. The picture is read from the desktop's own window. While a window is over them
//! they're solid, as with glass off, and while the wallpaper moves the plain glass shows
//! instead (see `glass`).

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use tiny_skia::{Pixmap, PremultipliedColorU8};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GdiFlush, GetMonitorInfoW, HDC, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    PostMessageW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, w};

use crate::glass::Bar;

/// How a piece of glass shows what's behind it.
#[derive(Clone, Copy, PartialEq)]
pub struct Style {
    /// The tint over the picture, as red, green, blue and alpha, in dark and in light.
    tint: ([u8; 4], [u8; 4]),
    /// How far the picture is blurred first, in pixels.
    blur: usize,
    /// A fine edge all round.
    rim: bool,
    /// Words stand on it: where what's behind is too near their colour, it's tinted more.
    words: bool,
}

pub const DOCK: Style = Style {
    tint: crate::glass::DOCK.tint,
    blur: 16,
    rim: true,
    words: false,
};

/// The menu bar has no edge but its lower one.
pub const MENU_BAR: Style = Style {
    tint: crate::glass::MENU_BAR.tint,
    blur: 16,
    rim: false,
    words: true,
};

/// How much of the picture is kept round what's drawn, for the blur at its edges.
pub const MARGIN: i32 = 40;
/// How long between looks at a wallpaper that holds still. Each look reads the whole desktop,
/// so they're rare: Windows says when the wallpaper changes (see `recheck`).
const STILL: Duration = Duration::from_secs(60);
/// How soon a wallpaper that changed is looked at again, and the longest that wait grows to
/// while it keeps changing.
const CONFIRM: Duration = Duration::from_millis(300);
const MOVING: Duration = Duration::from_secs(4);
/// How soon after another window comes to the front the wallpaper is looked at once more, as a
/// moving wallpaper may take that long to start again.
const AFTER_FOCUS: Duration = Duration::from_millis(700);

/// Whether there's glass to draw.
pub fn on() -> bool {
    crate::glass::on()
}

/// A piece of what's behind the glass, softened and tinted as the glass shows it.
pub struct Picture {
    /// Where on the screen it was taken from.
    area: RECT,
    dark: bool,
    /// Whether it was tinted as Tinted glass.
    tinted: bool,
    /// How many screen pixels each of `pixels` stands for, each way: a picture that's blurred
    /// heavily is kept at half size.
    shrink: usize,
    pixels: Vec<[u8; 3]>,
    /// The same before it was softened, for the edge that bends it. Empty without one.
    sharp: Vec<[u8; 3]>,
    /// How bright what it was taken of is, 0 to 255, inside the margin, before any tint.
    light: f32,
}

/// The bent edge of a Dock: how the glass is there, and what it's drawn from.
struct Bent<'a> {
    picture: &'a Picture,
    origin: POINT,
    glass: crate::liquid::Liquid,
    scale: f32,
}

impl Bent<'_> {
    /// The colour at `(px, py)` on the canvas, `depth` inside the edge whose way out is `n`:
    /// what's `soft` there goes over into what the edge bends.
    fn colour(&self, soft: [f32; 3], (px, py): (f32, f32), n: (f32, f32), at: Depth) -> [f32; 3] {
        let (bend, t, lit, shade) = at;
        let picture = self.picture;
        let (wide, tall, shrink) = (picture.width(), picture.height(), picture.shrink as f32);
        let body = 1.0 - t * t * (3.0 - 2.0 * t);
        let (tint, share) = self.glass.tint;
        let share = share * (0.45 + 0.55 * t);
        std::array::from_fn(|c| {
            let by = bend * (1.0 + (c as f32 - 1.0) * self.glass.rainbow);
            let place = |at: f32, from: i32, most: usize| {
                (((at - from as f32) / shrink).max(0.0) as usize).min(most - 1)
            };
            let x = place(
                self.origin.x as f32 + px - n.0 * by,
                picture.area.left,
                wide,
            );
            let y = place(self.origin.y as f32 + py - n.1 * by, picture.area.top, tall);
            let seen = f32::from(picture.sharp[y * wide + x][c]);
            let bent = (seen + (tint[c] - seen) * share) * (1.0 - shade);
            let own = soft[c] + (bent - soft[c]) * body;
            own + (255.0 - own) * lit
        })
    }
}

/// How bent and lit the glass is somewhere (see `liquid::at_depth`).
type Depth = (f32, f32, f32, f32);

impl Picture {
    fn width(&self) -> usize {
        ((self.area.right - self.area.left) as usize).div_ceil(self.shrink)
    }

    fn height(&self) -> usize {
        ((self.area.bottom - self.area.top) as usize).div_ceil(self.shrink)
    }

    /// The colours along the screen's row `y`: `column` gives a pixel's place in it.
    fn row(&self, y: i32) -> &[[u8; 3]] {
        let width = self.width();
        let row = ((y - self.area.top).max(0) as usize >> self.shrink.trailing_zeros())
            .min(self.height() - 1);
        &self.pixels[row * width..][..width]
    }

    /// Whether `bar`, on a canvas at `origin` on the screen, is within what was taken.
    fn holds(&self, origin: POINT, bar: &Bar) -> bool {
        let (left, top) = (origin.x as f32 + bar.left, origin.y as f32 + bar.top);
        // Not asked of the bottom: the Dock slides off the screen as it hides.
        // Nor all of it of the top: the menu bar slides in from above the screen.
        left >= self.area.left as f32
            && top + bar.height >= self.area.top as f32
            && left + bar.width <= self.area.right as f32
            && top <= self.area.bottom as f32
    }

    /// Taken for the other of light and dark, or of Clear and Tinted, so it's no longer
    /// painted.
    pub fn outdated(&self) -> bool {
        self.dark != crate::theme::dark() || self.tinted != crate::glass::tinted()
    }

    /// The same picture of the same place, allowing for a little noise.
    fn same(&self, other: &Picture) -> bool {
        if self.area != other.area || self.dark != other.dark || self.tinted != other.tinted {
            return false;
        }
        let changed = self
            .pixels
            .iter()
            .zip(&other.pixels)
            .filter(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum::<u32>() > 6)
            .count();
        changed * 1000 <= self.pixels.len()
    }
}

/// A look at the wallpaper that a `Lens` asks for.
struct Look {
    area: RECT,
    style: Style,
    dark: bool,
    answer: Sender<Option<Picture>>,
}

/// The looks asked for at once: one read of the desktop serves them all.
struct Request {
    looks: Vec<Look>,
    /// The window to tell once they're answered, and with what message.
    notify: usize,
    message: u32,
}

/// The thread that reads the wallpaper, as a read takes a few frames' time. One serves every
/// lens, so only one picture of the whole desktop is held at a time.
fn reader() -> &'static Sender<Request> {
    static READER: OnceLock<Sender<Request>> = OnceLock::new();
    READER.get_or_init(|| {
        let (requests, asked) = channel::<Request>();
        std::thread::spawn(move || {
            while let Ok(request) = asked.recv() {
                let wanted: Vec<_> = request
                    .looks
                    .iter()
                    .map(|look| (look.area, look.style, look.dark))
                    .collect();
                let mut told = false;
                for (look, picture) in request.looks.into_iter().zip(read(&wanted)) {
                    told |= look.answer.send(picture).is_ok();
                }
                if told {
                    let notify = HWND(request.notify as *mut _);
                    unsafe {
                        let _ = PostMessageW(Some(notify), request.message, WPARAM(0), LPARAM(0));
                    }
                }
            }
        });
        requests
    })
}

/// What a `Lens` would have read at a tick of its timer, and whether it's time.
#[derive(Clone, Copy)]
pub struct Tick {
    area: RECT,
    dark: bool,
    due: bool,
}

/// Has the wallpaper read for the bars at `lenses`, if it's time for any of them: the others
/// come along, as the read is the cost and each piece of it next to nothing. That also keeps
/// their times together. `message` is posted to `notify` once it has.
pub fn ask<'a>(lenses: impl IntoIterator<Item = (&'a mut Lens, Tick)>, notify: HWND, message: u32) {
    let looks = due_together(lenses);
    if !looks.is_empty() {
        let _ = reader().send(Request {
            looks,
            notify: notify.0 as usize,
            message,
        });
    }
}

/// The looks to take now: of every bar that can be looked behind, once one of them is due.
fn due_together<'a>(lenses: impl IntoIterator<Item = (&'a mut Lens, Tick)>) -> Vec<Look> {
    let mut free: Vec<_> = lenses
        .into_iter()
        .filter(|(lens, _)| !lens.covered && lens.answers.is_none())
        .collect();
    if !free.iter().any(|(_, tick)| tick.due) {
        return Vec::new();
    }
    free.iter_mut()
        .map(|(lens, tick)| {
            let (answer, answers) = channel();
            lens.answers = Some(answers);
            Look {
                area: tick.area,
                style: lens.style,
                dark: tick.dark,
                answer,
            }
        })
        .collect()
}

/// Glass over the wallpaper, for the Dock or the menu bar: what it has read, and when to look
/// again.
pub struct Lens {
    style: Style,
    answers: Option<Receiver<Option<Picture>>>,
    /// The last look at the wallpaper, and whether the one before matched it.
    last: Option<Picture>,
    still: bool,
    /// A window is over the glass, where the wallpaper isn't what's behind: an app's, or one of
    /// Macbar's moving under the Dock.
    covered: bool,
    /// An app's window lies over the glass.
    window_over: bool,
    front: isize,
    check_again: bool,
    wait: Duration,
    next: Option<Instant>,
}

impl Lens {
    pub fn new(style: Style) -> Self {
        Self {
            style,
            answers: None,
            last: None,
            still: false,
            covered: false,
            window_over: false,
            front: 0,
            check_again: false,
            wait: Duration::ZERO,
            next: None,
        }
    }

    /// Called a few times a second while windows move, and now and then: notices windows over `bar` on the
    /// screen, and whether it's time to have the wallpaper behind the window at `window` read,
    /// which `ask` then does. Returns whether it needs drawing again, and that.
    pub fn watch(&mut self, window: RECT, bar: RECT, busy: bool) -> (bool, Tick) {
        let redraw = self.look(bar, busy);
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        let now = Instant::now();
        if front != self.front {
            self.front = front;
            self.check_again = true;
            self.next = Some(now);
        }
        // With room round it for the blur.
        let area = RECT {
            left: window.left - MARGIN,
            top: window.top - MARGIN,
            right: window.right + MARGIN,
            bottom: window.bottom + MARGIN,
        };
        let dark = crate::theme::dark();
        let moved = self
            .last
            .as_ref()
            .is_some_and(|last| last.area != area || last.dark != dark || last.outdated());
        let due = moved || self.next.is_none_or(|next| now >= next);
        (redraw, Tick { area, dark, due })
    }

    /// When the wallpaper is to be read next. None while it needn't be, or already is.
    pub fn due_at(&self) -> Option<Instant> {
        let free = !self.covered && self.answers.is_none();
        free.then(|| self.next.unwrap_or_else(Instant::now))
    }

    /// Notices whether a window lies over `bar` on the screen, or `busy` says one of Macbar's
    /// is moving under it. Returns whether that changed.
    pub fn look(&mut self, bar: RECT, busy: bool) -> bool {
        self.note(window_over(bar), busy)
    }

    fn note(&mut self, window_over: bool, busy: bool) -> bool {
        let covered = busy || window_over;
        let was = (self.covered, self.window_over);
        (self.covered, self.window_over) = (covered, window_over);
        was != (covered, window_over)
    }

    /// How bright the wallpaper behind the bar is, 0 to 255, while it holds still.
    pub fn light(&self) -> Option<f32> {
        let picture = self.last.as_ref()?;
        (self.still && !self.covered).then_some(picture.light)
    }

    /// An app's window is over the bar, which then draws its own solid background rather
    /// than glass.
    pub fn solid(&self) -> bool {
        on() && self.window_over
    }

    /// Takes what was read, if it has been. Returns whether it needs drawing again.
    pub fn receive(&mut self) -> bool {
        let Some(answer) = self.answers.as_ref().and_then(|a| a.try_recv().ok()) else {
            return false;
        };
        self.answers = None;
        self.take(answer, Instant::now())
    }

    fn take(&mut self, picture: Option<Picture>, now: Instant) -> bool {
        let was = self.still;
        let same = matches!((&self.last, &picture), (Some(a), Some(b)) if a.same(b));
        // The Dock grew or moved: another piece of a wallpaper that was holding still, shown
        // at once and looked at again soon.
        let moved = was
            && matches!((&self.last, &picture),
                (Some(a), Some(b)) if a.area != b.area && a.dark == b.dark);
        self.wait = match (&picture, same) {
            (None, _) => STILL,
            (Some(_), true) if std::mem::take(&mut self.check_again) => AFTER_FOCUS,
            (Some(_), true) => STILL,
            (Some(_), false) if was || self.last.is_none() => CONFIRM,
            (Some(_), false) => (self.wait.max(CONFIRM) * 2).min(MOVING),
        };
        self.still = same || moved;
        self.last = picture;
        if moved {
            self.wait = CONFIRM;
        }
        self.next = Some(now + self.wait);
        // A wallpaper that holds still looks the same as it did, so there's nothing to draw.
        was != self.still || moved
    }

    /// The wallpaper changed: it's looked at again at the next `watch`.
    pub fn recheck(&mut self) {
        self.next = None;
        // And once more soon after, in case Windows hasn't drawn the new one yet.
        self.check_again = true;
    }

    /// Lets go of the wallpaper.
    pub fn stop(&mut self) {
        *self = Self::new(self.style);
    }

    /// Draws the glass behind what's already on `canvas`, whose top left is at `origin` on the
    /// screen. Does nothing when the plain glass should show.
    pub fn paint(&self, canvas: &mut Pixmap, origin: POINT, bar: &Bar) {
        if on()
            && let Some(picture) = &self.last
            && self.still
            && !self.covered
        {
            paint(canvas, picture, origin, bar, self.style);
        }
    }
}

/// Reads the wallpaper in each `area` of the screen from the desktop's window, which has it
/// whatever lies over it. All of them come from one read.
fn read(wanted: &[(RECT, Style, bool)]) -> Vec<Option<Picture>> {
    let desktop = unsafe {
        FindWindowW(w!("Progman"), None).ok().and_then(|desktop| {
            let mut place = RECT::default();
            GetWindowRect(desktop, &mut place).ok()?;
            Some((desktop, place))
        })
    };
    let pictures = desktop.and_then(|(desktop, place)| {
        // PW_RENDERFULLCONTENT: also what's drawn by the graphics card, as live wallpapers are.
        let draw = |dc| unsafe { PrintWindow(desktop, dc, PRINT_WINDOW_FLAGS(2)).as_bool() };
        shoot(place, draw, |all| {
            wanted
                .iter()
                .map(|&(area, style, dark)| crop(all, place, area, style, dark))
                .collect()
        })
    });
    pictures.unwrap_or_else(|| wanted.iter().map(|_| None).collect())
}

/// Has `draw` fill a bitmap that stands for `place` on the screen, and hands its pixels to
/// `keep`.
fn shoot<T>(
    place: RECT,
    draw: impl FnOnce(HDC) -> bool,
    keep: impl FnOnce(&[[u8; 4]]) -> T,
) -> Option<T> {
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, bitmap.into());
        let drawn = draw(dc);
        let _ = GdiFlush();
        let kept = (drawn && !bits.is_null()).then(|| {
            let pixels = (width * height) as usize;
            keep(std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), pixels))
        });
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        kept
    }
}

/// The wallpaper's average colour in `area` of the screen.
pub fn wallpaper_colour(area: RECT) -> Option<(u8, u8, u8)> {
    let desktop = unsafe { FindWindowW(w!("Progman"), None) }.ok()?;
    let mut place = RECT::default();
    unsafe { GetWindowRect(desktop, &mut place) }.ok()?;
    let draw = |dc| unsafe { PrintWindow(desktop, dc, PRINT_WINDOW_FLAGS(2)).as_bool() };
    shoot(place, draw, |all| {
        let width = (place.right - place.left) as usize;
        let mut sum = [0u64; 3];
        let mut count = 0;
        // Every eighth pixel each way says enough.
        for y in (area.top.max(place.top)..area.bottom.min(place.bottom)).step_by(8) {
            for x in (area.left.max(place.left)..area.right.min(place.right)).step_by(8) {
                let at = (y - place.top) as usize * width + (x - place.left) as usize;
                let [b, g, r, _] = all[at];
                for (sum, c) in sum.iter_mut().zip([r, g, b]) {
                    *sum += u64::from(c);
                }
                count += 1;
            }
        }
        let [r, g, b] = sum.map(|c| (c / count.max(1)) as u8);
        (count > 0).then_some((r, g, b))
    })
    .flatten()
}

/// Keeps `area` of `all`, the pixels of `place` on the screen, softened.
fn crop(all: &[[u8; 4]], place: RECT, area: RECT, style: Style, dark: bool) -> Option<Picture> {
    if area.right <= area.left || area.bottom <= area.top {
        return None;
    }
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    // What the edge looks out to stops at the screen's own edge: past it, the desktop holds
    // other screens' wallpapers, or nothing.
    let mut screen = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromRect(&area, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut screen);
    }
    let screen = screen.rcMonitor;
    let mut pixels = Vec::new();
    for y in area.top..area.bottom {
        let y = y.clamp(screen.top, screen.bottom - 1);
        let y = (y - place.top).clamp(0, height - 1);
        for x in area.left..area.right {
            let x = x.clamp(screen.left, screen.right - 1);
            let x = (x - place.left).clamp(0, width - 1);
            let [b, g, r, _] = all[(y * width + x) as usize];
            pixels.push([r, g, b]);
        }
    }
    let light = light_inside(&pixels, area);
    let mut picture = Picture {
        area,
        dark,
        tinted: crate::glass::tinted(),
        shrink: 1,
        pixels,
        sharp: Vec::new(),
        light,
    };
    if style.blur >= 4 {
        halve(&mut picture);
    }
    if style.rim {
        picture.sharp = picture.pixels.clone();
    }
    soften(&mut picture, style);
    Some(picture)
}

/// How bright the pixels of `area` are on average inside the margin, 0 to 255.
fn light_inside(pixels: &[[u8; 3]], area: RECT) -> f32 {
    let width = (area.right - area.left) as usize;
    let height = (area.bottom - area.top) as usize;
    let inside = |length: usize| {
        let margin = (MARGIN as usize).min(length.saturating_sub(1) / 2);
        (margin..length - margin).step_by(3)
    };
    let (mut sum, mut count) = (0.0, 0.0);
    for y in inside(height) {
        for x in inside(width) {
            let [r, g, b] = pixels[y * width + x].map(f32::from);
            sum += 0.213 * r + 0.715 * g + 0.072 * b;
            count += 1.0;
        }
    }
    sum / f32::max(count, 1.0)
}

/// Keeps one pixel for each square of four, their average.
fn halve(picture: &mut Picture) {
    let (w, h) = (picture.width(), picture.height());
    let mut pixels = Vec::with_capacity(w.div_ceil(2) * h.div_ceil(2));
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let (right, below) = ((x + 1).min(w - 1), (y + 1).min(h - 1));
            let four = [
                picture.pixels[y * w + x],
                picture.pixels[y * w + right],
                picture.pixels[below * w + x],
                picture.pixels[below * w + right],
            ];
            pixels.push(std::array::from_fn(|k| {
                ((four.iter().map(|p| u16::from(p[k])).sum::<u16>() + 2) / 4) as u8
            }));
        }
    }
    picture.pixels = pixels;
    picture.shrink *= 2;
}

/// One pass of a box blur `radius` wide each way, along the rows or down the columns.
fn blur_pass(
    from: &[[u8; 3]],
    to: &mut [[u8; 3]],
    width: usize,
    height: usize,
    radius: usize,
    along: bool,
) {
    let (lines, length, step, next) = if along {
        (height, width, 1, width)
    } else {
        (width, height, width, 1)
    };
    let count = (2 * radius + 1) as u32;
    let reach = radius as isize;
    for line in 0..lines {
        let start = line * next;
        let at = |i: isize| from[start + (i.clamp(0, length as isize - 1) as usize) * step];
        let mut sum = [0u32; 3];
        for i in -reach..=reach {
            let pixel = at(i);
            for k in 0..3 {
                sum[k] += u32::from(pixel[k]);
            }
        }
        for i in 0..length as isize {
            to[start + i as usize * step] =
                std::array::from_fn(|k| ((sum[k] + count / 2) / count) as u8);
            let (enters, leaves) = (at(i + reach + 1), at(i - reach));
            for k in 0..3 {
                sum[k] = sum[k] + u32::from(enters[k]) - u32::from(leaves[k]);
            }
        }
    }
}

/// A blur, then the colours lifted and tinted: a clearer version of the plain glass.
fn soften(picture: &mut Picture, style: Style) {
    let (w, h) = (picture.width(), picture.height());
    let mut other = picture.pixels.clone();
    let radius = style.blur.div_ceil(picture.shrink);
    for _ in 0..3 {
        blur_pass(&picture.pixels, &mut other, w, h, radius, true);
        blur_pass(&other, &mut picture.pixels, w, h, radius, false);
    }
    let colour = if picture.dark {
        style.tint.0
    } else {
        style.tint.1
    };
    let [r, g, b, a] = crate::glass::tint(colour, picture.tinted);
    let (tint, share) = ([r, g, b].map(f32::from), f32::from(a) / 255.0);
    for pixel in &mut picture.pixels {
        let colour = pixel.map(f32::from);
        let grey = 0.213 * colour[0] + 0.715 * colour[1] + 0.072 * colour[2];
        // White words over something bright, or dark ones over something dark.
        let glare = if picture.dark {
            grey - 120.0
        } else {
            135.0 - grey
        };
        let more = if style.words {
            glare.max(0.0) / 135.0 * 0.5
        } else {
            0.0
        };
        let share = (share + more).min(0.8);
        *pixel = std::array::from_fn(|k| {
            let lifted = (grey + (colour[k] - grey) * 1.3).clamp(0.0, 255.0);
            (lifted + (tint[k] - lifted) * share) as u8
        });
    }
}

/// The glass: the picture cut to the bar's shape, with its edge.
fn paint(canvas: &mut Pixmap, picture: &Picture, origin: POINT, bar: &Bar, style: Style) {
    if picture.outdated() || !picture.holds(origin, bar) {
        return;
    }
    let (on_dark, on_light) = (70u8, 191u8);
    let rim = match (style.rim, picture.dark) {
        (false, _) => 0.0,
        (true, true) => f32::from(on_dark) / 255.0,
        (true, false) => f32::from(on_light) / 255.0,
    };
    let (hw, hh) = (bar.width / 2.0, bar.height / 2.0);
    let (cx, cy) = (bar.left + hw, bar.top + hh);
    let radius = bar.radius.min(hw).min(hh);
    let columns = canvas.width() as usize;
    let bent = (style.rim && !picture.sharp.is_empty()).then(|| Bent {
        picture,
        origin,
        glass: crate::liquid::dock(match picture.dark {
            true => style.tint.0,
            false => style.tint.1,
        }),
        scale: crate::glass::scale(),
    });
    // How far in the edge has a say.
    let reach = bent.as_ref().map_or(2.0, |b| b.glass.bevel * b.scale);
    let xs =
        (bar.left.floor().max(0.0) as usize)..((bar.left + bar.width).ceil() as usize).min(columns);
    let ys = (bar.top.floor().max(0.0) as usize)
        ..((bar.top + bar.height).ceil() as usize).min(canvas.height() as usize);
    let pixels = canvas.pixels_mut();
    // A picture's shrink is a power of two.
    let shift = picture.shrink.trailing_zeros();
    for y in ys {
        let py = y as f32 + 0.5;
        let row = picture.row(origin.y + y as i32);
        // How far past the straight part of the sides this row is, among the round corners.
        let dy = (py - cy).abs() - (hh - radius);
        let edge = (py - cy).abs() > hh - reach;
        let clear = reach + if dy > 0.0 { radius } else { 0.0 };
        // Along the straight part of the top and the bottom it's the same all the way.
        let (up, down) = (hh - (py - cy).abs(), (0.0, (py - cy).signum()));
        let along = (bent.as_ref().filter(|_| edge))
            .map(|b| crate::liquid::at_depth(up, down, &b.glass, b.scale));
        for x in xs.clone() {
            let px = x as f32 + 0.5;
            let column = (origin.x + x as i32 - picture.area.left).max(0) as usize >> shift;
            let colour = row[column.min(row.len() - 1)];
            let under = pixels[y * columns + x];
            // Inside there's nothing to work out: most of a bar.
            if !edge && (px - cx).abs() < hw - clear {
                let room = 255 - u32::from(under.alpha());
                let add =
                    |was: u8, new: u8| (u32::from(was) + (u32::from(new) * room + 127) / 255) as u8;
                if let Some(pixel) = PremultipliedColorU8::from_rgba(
                    add(under.red(), colour[0]),
                    add(under.green(), colour[1]),
                    add(under.blue(), colour[2]),
                    255,
                ) {
                    pixels[y * columns + x] = pixel;
                }
                continue;
            }
            // How far outside the rounded shape this pixel is; inside is below zero.
            let dx = (px - cx).abs() - (hw - radius);
            let outside = dx.max(0.0).hypot(dy.max(0.0));
            let distance = outside + dx.max(dy).min(0.0) - radius;
            let cover = (0.5 - distance).clamp(0.0, 1.0);
            if cover <= 0.0 || under.alpha() == 255 {
                continue;
            }
            // A line as wide as a pixel along the edge.
            let colour = match &bent {
                Some(bent) => {
                    let soft = colour.map(f32::from);
                    let (n, at) = match along {
                        Some(along) if dx <= 0.0 && dx < dy && cover >= 1.0 => (down, along),
                        _ => {
                            let side = (px - cx).signum();
                            let n = match (dx > 0.0, dy > 0.0) {
                                (true, true) => (dx / outside * side, dy / outside * down.1),
                                _ if dx > dy => (side, 0.0),
                                _ => down,
                            };
                            let (glass, s) = (&bent.glass, bent.scale);
                            (n, crate::liquid::at_depth(-distance, n, glass, s))
                        }
                    };
                    bent.colour(soft, (px, py), n, at)
                }
                None => {
                    let light = rim * (1.5 + distance).clamp(0.0, 1.0);
                    colour.map(|c| f32::from(c) + (255.0 - f32::from(c)) * light)
                }
            };
            pixels[y * columns + x] = behind_pixel(under, colour, cover);
        }
    }
}

/// `colour` behind what's in `under` already, over `cover` of the pixel: the icons, words and
/// lines stay on top.
fn behind_pixel(under: PremultipliedColorU8, colour: [f32; 3], cover: f32) -> PremultipliedColorU8 {
    let room = 1.0 - f32::from(under.alpha()) / 255.0;
    // Half up, as rounding does, without a call for each.
    let alpha = (f32::from(under.alpha()) + 255.0 * cover * room + 0.5) as u8;
    let add = |was: u8, new: f32| ((f32::from(was) + new * cover * room + 0.5) as u8).min(alpha);
    PremultipliedColorU8::from_rgba(
        add(under.red(), colour[0]),
        add(under.green(), colour[1]),
        add(under.blue(), colour[2]),
        alpha,
    )
    .unwrap_or(under)
}

/// Whether an app's window lies over `bar` on the screen.
fn window_over(bar: RECT) -> bool {
    struct Search {
        bar: RECT,
        over: bool,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let through =
            unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0 != 0;
        if through
            || !crate::running::is_taskbar_window(hwnd)
            || crate::running::is_minimized(hwnd)
            || (crate::running::is_own(hwnd)
                // Macbar's own windows that are used as apps are.
                && !matches!(
                    crate::running::class_name(hwnd).as_str(),
                    "MacbarSettings" | "MacbarQuickLook"
                ))
        {
            return true.into();
        }
        // The window as it looks, without the unseen border it's resized by.
        let mut area = RECT::default();
        let framed = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut area).cast(),
                size_of::<RECT>() as u32,
            )
        };
        if framed.is_err() && unsafe { GetWindowRect(hwnd, &mut area) }.is_err() {
            return true.into();
        }
        let bar = search.bar;
        search.over = area.left < bar.right
            && area.right > bar.left
            && area.top < bar.bottom
            && area.bottom > bar.top;
        // One over the bar settles it.
        (!search.over).into()
    }
    let mut search = Search { bar, over: false };
    unsafe {
        // An error here only says the search was stopped.
        let _ = EnumWindows(Some(each), LPARAM((&raw mut search) as isize));
    }
    search.over
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_covered_glass_waits_for_nothing() {
        let mut lens = Lens::new(DOCK);
        assert!(lens.due_at().is_some_and(|at| at <= Instant::now()));
        let later = Instant::now() + STILL;
        lens.next = Some(later);
        assert_eq!(lens.due_at(), Some(later));
        lens.note(true, false);
        assert_eq!(lens.due_at(), None);
    }

    #[test]
    fn only_a_window_over_the_bar_makes_it_solid() {
        let mut lens = Lens::new(DOCK);
        lens.note(false, true);
        assert!(
            lens.covered && !lens.window_over,
            "a minimizing window keeps the glass"
        );
        assert!(
            lens.note(true, false),
            "a window arriving needs drawing again"
        );
        assert!(lens.window_over);
        assert!(lens.note(false, false));
        assert!(!lens.covered && !lens.window_over);
    }

    #[test]
    #[ignore = "timing, not a check: run with --nocapture"]
    fn time_the_glass() {
        let time = |name: &str, width: u32, height: u32, bar: Bar, style: Style| {
            let mut picture = gradient(rect(-40, -40, width as i32 + 40, height as i32 + 40));
            if style.rim {
                picture.sharp = picture.pixels.clone();
            }
            let mut canvas = Pixmap::new(width, height).unwrap();
            let start = Instant::now();
            for _ in 0..200 {
                canvas.fill(tiny_skia::Color::TRANSPARENT);
                paint(&mut canvas, &picture, POINT::default(), &bar, style);
            }
            let each = start.elapsed().as_secs_f64() * 1000.0 / 200.0;
            println!("{name}: {each:.2} ms a frame");
        };
        let dock = Bar {
            left: 60.0,
            top: 30.0,
            width: 914.0,
            height: 84.0,
            radius: 26.0,
        };
        time("dock", 1034, 118, dock, DOCK);
        let top = Bar {
            left: -40.0,
            top: -40.0,
            width: 2000.0,
            height: 75.0,
            radius: 0.0,
        };
        time("menu bar", 1920, 35, top, MENU_BAR);
    }

    #[test]
    fn a_menu_bar_partway_through_its_slide_still_has_its_glass() {
        let mut canvas = Pixmap::new(200, 28).unwrap();
        let picture = gradient(rect(-40, -40, 240, 68));
        let bar = Bar {
            left: -40.0,
            top: -40.0,
            width: 280.0,
            height: 68.0,
            radius: 0.0,
        };
        let origin = POINT { x: 0, y: -14 };
        paint(&mut canvas, &picture, origin, &bar, MENU_BAR);
        assert_eq!(canvas.pixel(100, 20).unwrap().alpha(), 255);
    }

    #[test]
    fn one_bar_being_due_takes_the_others_along() {
        let tick = |due| Tick {
            area: rect(0, 0, 8, 8),
            dark: true,
            due,
        };
        let (mut dock, mut menu) = (Lens::new(DOCK), Lens::new(MENU_BAR));
        let neither = due_together([(&mut dock, tick(false)), (&mut menu, tick(false))]);
        assert!(neither.is_empty());
        let both = due_together([(&mut dock, tick(true)), (&mut menu, tick(false))]);
        assert_eq!(both.len(), 2);
        // Neither is asked again while its answer is on the way.
        assert!(due_together([(&mut dock, tick(true)), (&mut menu, tick(true))]).is_empty());
        // One with a window over it is left out, and can't bring the other.
        dock.stop();
        menu.stop();
        dock.note(true, false);
        assert!(due_together([(&mut dock, tick(true)), (&mut menu, tick(false))]).is_empty());
        let one = due_together([(&mut dock, tick(true)), (&mut menu, tick(true))]);
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn brightness_leaves_the_margin_out() {
        let area = rect(0, 0, 100, 100);
        let pixels: Vec<_> = (0..100 * 100)
            .map(|i| {
                let inside = (40..60).contains(&(i % 100)) && (40..60).contains(&(i / 100));
                if inside { [200; 3] } else { [0; 3] }
            })
            .collect();
        assert!((light_inside(&pixels, area) - 200.0).abs() < 1.0);
    }

    /// A picture whose red grows to the right and green downwards.
    fn gradient(area: RECT) -> Picture {
        let pixels = (area.top..area.bottom)
            .flat_map(|y| (area.left..area.right).map(move |x| [x as u8, y as u8, 0]))
            .collect();
        Picture {
            area,
            dark: crate::theme::dark(),
            tinted: false,
            shrink: 1,
            pixels,
            sharp: Vec::new(),
            light: 0.0,
        }
    }

    const BAR: Bar = Bar {
        left: 40.0,
        top: 40.0,
        width: 160.0,
        height: 56.0,
        radius: 18.0,
    };

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn the_glass_shows_whats_behind_it_and_has_a_fine_edge() {
        let mut canvas = Pixmap::new(240, 100).unwrap();
        let picture = gradient(rect(0, 0, 250, 136));
        paint(&mut canvas, &picture, POINT::default(), &BAR, DOCK);
        let at = |x: u32, y: u32| canvas.pixel(x, y).unwrap();
        for (x, y) in [(120, 70), (43, 70), (196, 70), (120, 43)] {
            assert!(at(x, y).red().abs_diff(x as u8) <= 1, "{x}, {y}");
            assert!(at(x, y).green().abs_diff(y as u8) <= 1, "{x}, {y}");
        }
        // The outermost pixel is lit, and nothing is outside or off the round corners.
        assert!(at(40, 70).red() > 80 && at(120, 40).green() > 80);
        for (x, y) in [(20, 68), (39, 70), (41, 41)] {
            assert_eq!(at(x, y).alpha(), 0, "{x}, {y}");
        }
    }

    #[test]
    fn a_half_size_picture_stands_where_the_screen_was() {
        let mut picture = gradient(rect(0, 0, 250, 136));
        halve(&mut picture);
        assert_eq!((picture.width(), picture.height()), (125, 68));
        assert!(picture.row(70)[60][0].abs_diff(120) <= 1);
        let mut canvas = Pixmap::new(240, 100).unwrap();
        paint(&mut canvas, &picture, POINT::default(), &BAR, DOCK);
        let middle = canvas.pixel(120, 70).unwrap();
        assert!(middle.red().abs_diff(120) <= 2 && middle.green().abs_diff(70) <= 2);
    }

    #[test]
    fn what_is_on_the_canvas_stays_on_top() {
        let mut canvas = Pixmap::new(240, 100).unwrap();
        canvas.pixels_mut()[70 * 240 + 120] =
            PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        let picture = gradient(rect(0, 0, 250, 250));
        paint(&mut canvas, &picture, POINT::default(), &BAR, DOCK);
        assert_eq!(canvas.pixel(120, 70).unwrap().blue(), 255);
    }

    #[test]
    fn a_blur_keeps_a_flat_colour_and_spreads_a_dot() {
        let mut from = vec![[100u8; 3]; 49];
        let mut to = from.clone();
        blur_pass(&from, &mut to, 7, 7, 2, true);
        assert_eq!(to, from);
        from[24] = [255; 3];
        blur_pass(&from, &mut to, 7, 7, 1, false);
        assert_eq!(to[24], to[17]);
        assert!(to[17][0] > 100 && to[10][0] == 100);
    }

    #[test]
    fn a_wallpaper_is_shown_once_two_looks_agree_and_not_while_it_moves() {
        let area = rect(0, 0, 8, 8);
        let now = Instant::now();
        let mut lens = Lens::new(DOCK);
        assert!(!lens.take(Some(gradient(area)), now));
        assert_eq!(lens.wait, CONFIRM);
        assert!(lens.take(Some(gradient(area)), now));
        assert!(lens.still);
        assert_eq!(lens.wait, STILL);
        // It changes: looked at again soon, then less and less often while it keeps changing.
        let other = |shade: u8| {
            let mut picture = gradient(area);
            picture.pixels.fill([shade; 3]);
            Some(picture)
        };
        assert!(lens.take(other(50), now));
        assert!(!lens.still);
        assert_eq!(lens.wait, CONFIRM);
        lens.take(other(100), now);
        assert_eq!(lens.wait, CONFIRM * 2);
        for shade in [150, 200, 250, 20] {
            lens.take(other(shade), now);
        }
        assert_eq!(lens.wait, MOVING);
    }
}
