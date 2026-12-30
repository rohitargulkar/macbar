//! The Dynamic Island: a black pill in the middle of the menu bar, as at the top of an iPhone.
//! It shows what waits for the user, a running timer and what's playing, the most important
//! first, with the next one in a small round bubble beside it. Under the pointer it grows and
//! shows more, with buttons.
//!
//! It has a window of its own, only as big as what's drawn, so clicks beside it go to what's
//! under it. While it holds still nothing is drawn but the bars of a song that plays (see
//! `song`), and with nothing to show the window is hidden and its picture let go of.

#[path = "notice.rs"]
pub mod notice;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use tiny_skia::{
    BlendMode, Color, LineCap, LineJoin, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};

use crate::media::{Command, NowPlaying};
use crate::render::{Canvas, Icon, blit, circle, fill_rounded, paint, rounded_picture};
use crate::signs::Sign;
use crate::surface::Surface;
use crate::text;

mod live;
pub mod song;
pub use song::{BEAT_TIMER, KEPT_TIMER, has_sign, hears, listen};

/// How tall the pill is at rest, and how far it hangs from the top of the screen.
const TALL: f32 = 24.0;
const TOP: f32 = 2.0;
/// Its size grown under the pointer, and its corners then.
const GROWN: (f32, f32) = (340.0, 84.0);
const GROWN_RADIUS: f32 = 28.0;
/// It doesn't grow where the bar leaves it less room than this across.
#[cfg(test)]
const GROWN_LEAST: f32 = 290.0;
/// The room between the pill and the bubble beside it, and what it keeps from the bar's items.
const GAP: f32 = 5.0;
const CLEAR: f32 = 4.0;
/// A picture in the pill at rest: its side, its corners and its distance from the edge.
const ART: f32 = 16.0;
const ART_RADIUS: f32 = 5.0;
const ART_INSET: f32 = 4.0;
/// The same grown, for a song's picture. Its corners share their middle with the pill's.
const COVER: f32 = 56.0;
const COVER_INSET: f32 = 14.0;
/// And for an app's icon.
const APP: f32 = 46.0;
const APP_INSET: f32 = 19.0;
/// The timer's sign at rest, and how far what's in a pill keeps from its ends.
const CLOCK: f32 = 16.0;
const ENDS: f32 = 10.0;
const TEXT: f32 = 13.0;
const SMALL_TEXT: f32 = 12.0;
/// A song's name, once grown.
const TITLE_TEXT: f32 = 15.0;
/// How wide a pill with only a sign and a figure is.
const FIGURE: f32 = 106.0;
/// How high a grown timer is, and where its buttons and its time stand.
const TIMER_HIGH: f32 = 112.0;
/// How far a colour reaches in the grown pill's glass, and how far from the pill's right end a
/// song's stops at the latest: its bars are drawn on black by themselves.
const GLOW: f32 = 215.0;
const GLOW_CLEAR: f32 = 48.0;
const TIMER_ROW: f32 = 76.0;
/// How faint the second line is.
const SECOND: f32 = 0.73;
/// How far the pill overshoots at most, as a share of its size: the picture has room for it.
const OVERSHOOT: f32 = 0.02;
/// The pointer has to stay this long for the pill to grow, so that it doesn't as it only
/// passes; and it shrinks only this long after the pointer has left. Each has a timer.
pub const HOVER_TIMER: usize = 9;
pub const HOVER_MS: u32 = 160;
pub const LEAVE_TIMER: usize = 10;
pub const LEAVE_MS: u32 = 240;
/// How far above the middle of its line the middle of a capital or a digit is drawn, as a share
/// of the text's size: text is centred by those, not by the line.
const LIFT: f32 = 0.065;
/// How long the content takes to change to another's.
const TURN_SECONDS: f32 = 0.25;
/// How long a paused song stays before the menu bar has it back.
pub const LINGER: Duration = Duration::from_secs(8);

/// The radius of the ring that says how much of a task is done, at rest.
const RING: f32 = 6.0;

const WHITE: Color = Color::WHITE;
const ORANGE: (u8, u8, u8) = (255, 182, 93);
/// The same where there's a lot of it.
const DEEP: (u8, u8, u8) = (255, 159, 54);
const BLUE: (u8, u8, u8) = (116, 185, 255);

/// What the island can show, most important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Call,
    Notice,
    Timer,
    Song,
    Task,
}

/// Something an app is busy with that says how much is done, as a download or a copy.
#[derive(Clone)]
pub struct Task {
    /// The app's name.
    pub name: String,
    pub icon: Option<Rc<Icon>>,
    /// How much is done, in hundredths.
    pub done: u8,
    pub state: crate::badges::State,
}

impl PartialEq for Task {
    fn eq(&self, other: &Self) -> bool {
        let icon = |task: &Task| task.icon.as_ref().map(Rc::as_ptr);
        self.name == other.name
            && self.done == other.done
            && self.state == other.state
            && icon(self) == icon(other)
    }
}

/// Something that waits for the user.
#[derive(Clone)]
pub struct Call {
    /// The app's name.
    pub name: String,
    /// It's Windows asking for permission or a password.
    pub prompt: bool,
    pub icon: Option<Rc<Icon>>,
}

/// What's playing, and the colour of its sound mark, out of its picture.
#[derive(Clone)]
struct Song {
    now: NowPlaying,
    tint: (u8, u8, u8),
}

#[derive(Clone)]
enum Content {
    Call(Call),
    Notice(notice::Notice),
    Timer { left: String, paused: bool },
    Song(Song),
    Task(Task),
}

impl PartialEq for Content {
    /// Pictures are compared by whether they're the same one, not pixel by pixel.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Content::Call(a), Content::Call(b)) => {
                let icons = (
                    a.icon.as_ref().map(Rc::as_ptr),
                    b.icon.as_ref().map(Rc::as_ptr),
                );
                a.name == b.name && a.prompt == b.prompt && icons.0 == icons.1
            }
            (Content::Notice(a), Content::Notice(b)) => a == b,
            (
                Content::Timer { left, paused },
                Content::Timer {
                    left: other_left,
                    paused: other_paused,
                },
            ) => left == other_left && paused == other_paused,
            (Content::Task(a), Content::Task(b)) => a == b,
            (Content::Song(a), Content::Song(b)) => {
                let art = |song: &Song| song.now.art.as_ref().map(std::sync::Arc::as_ptr);
                a.now.title == b.now.title
                    && a.now.artist == b.now.artist
                    && a.now.playing == b.now.playing
                    && art(a) == art(b)
            }
            _ => false,
        }
    }
}

impl Content {
    fn kind(&self) -> Kind {
        match self {
            Content::Call(_) => Kind::Call,
            Content::Notice(_) => Kind::Notice,
            Content::Timer { .. } => Kind::Timer,
            Content::Song(_) => Kind::Song,
            Content::Task(_) => Kind::Task,
        }
    }

    /// Whether the bubble looks the same for `other`: a timer's has no time in it.
    fn same_bubble(&self, other: &Content) -> bool {
        match (self, other) {
            (Content::Timer { paused: a, .. }, Content::Timer { paused: b, .. }) => a == b,
            _ => self == other,
        }
    }
}

/// What's said at rest about something that waits for the user.
fn call_text(call: &Call) -> String {
    if call.prompt {
        "Windows needs your permission".to_owned()
    } else {
        format!("{} needs you", call.name)
    }
}

/// What a click on the island asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Bring what waits for the user to the front.
    Show,
    /// Bring the app with the task to the front.
    ShowTask,
    /// What a notice is about.
    Open(notice::Opens),
    /// What the menu bar's timer item opens.
    TimerMenu,
    /// Pauses the timer, or carries it on.
    PauseTimer,
    CancelTimer,
    /// Keeps what's playing open once the pointer has left, or puts it away again.
    Player,
    Media(Command),
    /// So many seconds on in the song, or back.
    Skip(f64),
    /// The line that shows how far along the song is.
    Line,
    /// To this many seconds into the song.
    Seek(f64),
}

/// Where the island is to be.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub monitor: RECT,
    /// The room the menu bar has free left and right of its middle, in pixels. None while the
    /// bar is away, as for a full-screen app: then only a permission prompt shows.
    pub room: Option<(f32, f32)>,
}

/// The pill at rest: how wide, and whether there's room for the bubble beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rest {
    width: f32,
    bubble: bool,
}

/// The size of the pill at rest for content that would like to be `natural` wide and needs
/// `least` to say anything, with `room` left and right of the middle. With less than that only
/// its picture is left, in a circle, and with no room for that nothing shows.
fn rest(natural: f32, least: f32, beside: bool, room: (f32, f32)) -> Option<Rest> {
    let across = |left: f32, right: f32| 2.0 * left.min(right);
    if beside {
        let most = across(room.0, room.1 - GAP - TALL);
        if most >= least {
            return Some(Rest {
                width: natural.min(most),
                bubble: true,
            });
        }
    }
    let most = across(room.0, room.1);
    let width = if most >= least {
        natural.min(most)
    } else if most >= TALL {
        TALL
    } else {
        return None;
    };
    Some(Rest {
        width,
        bubble: false,
    })
}

/// How wide the pill grows on a screen with `half` its width either side of the middle. It's
/// over the menu bar's items then, as it's only for as long as the pointer is on it.
fn grown_width(half: f32) -> f32 {
    GROWN.0.min(2.0 * half)
}

/// What the pill shows out of `news`, and what goes beside it: the first two, unless the
/// pointer is over another.
fn pick(news: &[Content], over: Option<Kind>) -> (Option<&Content>, Option<&Content>) {
    let main = news
        .iter()
        .find(|content| Some(content.kind()) == over)
        .or(news.first());
    let beside = news
        .iter()
        .find(|content| main.is_some_and(|main| main.kind() != content.kind()));
    (main, beside)
}

/// The colour a picture has most of, light enough to read on black: a song's sound mark is
/// drawn in it, as on an iPhone. Greys come out white.
fn tint(art: Option<&Pixmap>) -> (u8, u8, u8) {
    let Some(art) = art else {
        return (255, 255, 255);
    };
    let mut sum = [0.0f32; 3];
    // Every fourth pixel each way says enough.
    let width = art.width() as usize;
    for (i, pixel) in art.pixels().iter().enumerate() {
        if i % width % 4 != 0 || i / width % 4 != 0 {
            continue;
        }
        let rgb = [pixel.red(), pixel.green(), pixel.blue()].map(f32::from);
        let most = rgb[0].max(rgb[1]).max(rgb[2]);
        let least = rgb[0].min(rgb[1]).min(rgb[2]);
        // The livelier the colour, the more it counts.
        let weight = most - least + 1.0;
        for (sum, value) in sum.iter_mut().zip(rgb) {
            *sum += value * weight;
        }
    }
    let most = sum[0].max(sum[1]).max(sum[2]);
    if most <= 0.0 {
        return (255, 255, 255);
    }
    // As bright as it goes, and a fifth of the way to white.
    let [r, g, b] = sum.map(|value| (255.0 * (0.2 + 0.8 * value / most)).round() as u8);
    (r, g, b)
}

/// A number drawn towards its target as by a spring: growing, it goes a little past it and
/// comes back; shrinking, it stops right there. A new target carries on at the speed it has.
struct Spring {
    at: f32,
    target: f32,
    speed: f32,
    loose: bool,
    /// Nearer than this and slower than ten times it a second, it's there.
    grain: f32,
}

impl Spring {
    fn new(at: f32, grain: f32) -> Self {
        Self {
            at,
            target: at,
            speed: 0.0,
            loose: false,
            grain,
        }
    }

    fn aim(&mut self, target: f32) {
        if target != self.target {
            self.loose = target > self.at;
            self.target = target;
            // No faster than it can stop in what's left of the way: turned to something near
            // while it was going far, it would shoot past.
            let most = self.pull().0 * (target - self.at);
            self.speed = if most > 0.0 {
                self.speed.min(most)
            } else {
                self.speed.max(most)
            };
        }
    }

    /// How quick it is, and how much it's held back: just enough for it not to go past its
    /// target when 1.
    fn pull(&self) -> (f32, f32) {
        if self.loose {
            (21.0, 0.83)
        } else {
            (23.0, 1.0)
        }
    }

    fn settled(&self) -> bool {
        self.at == self.target && self.speed == 0.0
    }

    /// Goes straight to its target.
    fn land(&mut self) {
        self.at = self.target;
        self.speed = 0.0;
    }

    fn step(&mut self, elapsed: f32) {
        let (pull, hold) = self.pull();
        let steps = (elapsed / 0.004).ceil().max(1.0);
        let dt = elapsed / steps;
        for _ in 0..steps as u32 {
            let push = pull * pull * (self.target - self.at) - 2.0 * hold * pull * self.speed;
            self.speed += push * dt;
            self.at += self.speed * dt;
        }
        if (self.target - self.at).abs() < self.grain && self.speed.abs() < 10.0 * self.grain {
            self.land();
        }
    }
}

/// Text as drawn: what was asked for, and the picture with the width the text takes.
struct Words {
    text: String,
    size: f32,
    bold: bool,
    most: u32,
    drawn: Rc<(Pixmap, f32)>,
}

pub struct Island {
    hwnd: HWND,
    scale: f32,
    /// Turned on in the settings.
    on: bool,
    /// What's playing, or paused, as last heard.
    song: Option<Song>,
    /// When it was paused, if the island saw that.
    paused_at: Option<Instant>,
    /// What has just happened.
    notices: notice::Notices,
    /// What there is to tell, most important first.
    news: Vec<Content>,
    /// How long the timer is, while there's one.
    timed: Option<live::Timed>,
    place: Place,
    /// What the pill shows, what's in the bubble beside it, and what the pill showed before,
    /// while that fades away.
    main: Option<Content>,
    beside: Option<Content>,
    leaving: Option<Content>,
    /// How far the pill has changed from one to the other, 0 to 1.
    turn: f32,
    /// The size at rest of what the pill shows, and how wide and how tall it grows.
    rest: Rest,
    grown: f32,
    high: f32,
    /// How tall it is when all that's on it grown shows. What's open and gets taller keeps the
    /// height it had, or it would fade and come back on the way.
    full: f32,
    play: song::Play,
    wide: Spring,
    tall: Spring,
    /// How far the island has come into sight, and the bubble has come out.
    seen: Spring,
    bubble: Spring,
    /// The biggest the pill gets in the move under way.
    most: (f32, f32),
    moving: bool,
    /// The pointer is on the island, and what it's over, which is what has grown.
    inside: bool,
    /// Where the pointer is in the window, and that it has been there for a moment.
    pointer: (i32, i32),
    stays: bool,
    over: Option<Kind>,
    /// What was open when the volume took its place, which comes back after it.
    before: Option<Kind>,
    /// A click keeps what's playing open, wherever the pointer goes.
    kept: bool,
    /// What an app is busy with.
    task: Option<Task>,
    /// A click was carried out: it stays small until the pointer has left.
    quiet: bool,
    /// The button under the pointer, and the one that's pressed.
    hovered: Option<Action>,
    pressed: Option<Action>,
    picture: Option<(Pixmap, Surface)>,
    /// How far the middle of the screen is from the picture's left edge.
    middle: i32,
    visible: bool,
    /// The texts of the move under way, so each is drawn once and not for every frame.
    words: RefCell<Vec<Words>>,
}

impl Island {
    pub fn new(hwnd: HWND, scale: f32) -> Self {
        Self {
            hwnd,
            scale,
            on: false,
            song: None,
            paused_at: None,
            notices: notice::Notices::new(),
            news: Vec::new(),
            timed: None,
            place: Place::default(),
            main: None,
            beside: None,
            leaving: None,
            turn: 1.0,
            rest: Rest {
                width: TALL,
                bubble: false,
            },
            grown: GROWN.0,
            high: GROWN.1,
            full: GROWN.1,
            play: song::Play::new(),
            wide: Spring::new(TALL, 0.25),
            tall: Spring::new(TALL, 0.25),
            seen: Spring::new(0.0, 0.01),
            bubble: Spring::new(0.0, 0.01),
            most: (TALL, TALL),
            moving: false,
            inside: false,
            pointer: (0, 0),
            stays: false,
            over: None,
            before: None,
            quiet: false,
            kept: false,
            task: None,
            hovered: None,
            pressed: None,
            picture: None,
            middle: 0,
            visible: false,
            words: RefCell::new(Vec::new()),
        }
    }

    pub fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    /// What an app is busy with, shown the next time it's told anything.
    pub fn set_task(&mut self, task: Option<Task>) {
        self.task = task;
    }

    /// Where it was last told to be, with whether it has a song and a timer to show; None while
    /// it has nothing to show.
    pub fn told(&self) -> Option<(Place, bool, bool)> {
        let has = |kind| self.news.iter().any(|content| content.kind() == kind);
        // Out of the way of a film it has kept nothing, but is to come back after it.
        let waits = self.place.room.is_none() && self.on;
        (waits || !self.news.is_empty()).then(|| (self.place, has(Kind::Song), has(Kind::Timer)))
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Nothing moves, so it needs no frames.
    pub fn settled(&self) -> bool {
        !self.moving
    }

    /// What's playing changed. Returns whether it has just been paused: `LINGER` later it has
    /// to be looked at again.
    pub fn set_song(&mut self, now: Option<NowPlaying>) -> bool {
        let was_away = !self.has_song();
        let now = now.map(|now| self.meet(now, was_away));
        let was_playing = self.song.as_ref().is_some_and(|song| song.now.playing);
        let playing = now.as_ref().is_some_and(|now| now.playing);
        let paused = was_playing && now.is_some() && !playing;
        if paused {
            self.paused_at = Some(Instant::now());
        } else if playing || now.is_none() {
            self.paused_at = None;
        }
        self.song = now.map(|now| Song {
            tint: tint(now.art.as_deref()),
            now,
        });
        paused
    }

    /// Whether there's a song to show: one that plays, or was paused a moment ago. It isn't
    /// taken from under the pointer.
    pub fn has_song(&self) -> bool {
        let open = [self.over, self.before].contains(&Some(Kind::Song));
        let lingers = |at: Instant| at.elapsed() < LINGER || open;
        self.on
            && (self.song.as_ref())
                .is_some_and(|song| song.now.playing || self.paused_at.is_some_and(lingers))
    }

    /// Shows a click on play or pause at once; the app says so itself a moment later.
    pub fn toggle_song(&mut self) -> bool {
        let Some(mut now) = self.song.as_ref().map(|song| song.now.clone()) else {
            return false;
        };
        now.playing = !now.playing;
        self.set_song(Some(now))
    }

    /// Whether a timer with `time` left has room at `place` with the song in a bubble beside
    /// it. By a digit's width at most, as it's asked several times a second.
    pub fn takes_both(&self, time: &str, place: &Place) -> bool {
        let least = (TALL - CLOCK) / 2.0 + CLOCK + 15.0 + 8.0 * time.len() as f32;
        rest(least, least, true, self.room(place)).is_some_and(|rest| rest.bubble)
    }

    /// What there is to tell now: what waits for the user, the timer's time left with whether
    /// it's paused, and with `song` what's playing. Nothing is drawn unless something changed.
    pub fn tell(
        &mut self,
        call: Option<Call>,
        timer: Option<(String, bool)>,
        song: bool,
        place: Place,
    ) {
        // Over a film the timer runs on though it isn't among the news.
        self.timed = (timer.as_ref())
            .and_then(|(left, _)| live::seconds(left))
            .map(|left| live::Timed::seen(self.timed, left, Instant::now()));
        let song = self.song.clone().filter(|_| song);
        let notice = self.notices.showing().filter(|_| self.on).cloned();
        let news = call
            .map(Content::Call)
            .into_iter()
            .chain(notice.map(Content::Notice))
            .chain(timer.map(|(left, paused)| Content::Timer { left, paused }))
            .chain(song.map(Content::Song))
            .chain(self.task.clone().filter(|_| self.on).map(Content::Task))
            // Over a film only what can't wait.
            .filter(|content| {
                place.room.is_some() || matches!(content, Content::Call(call) if call.prompt)
            })
            .collect::<Vec<_>>();
        if news == self.news && place == self.place && !self.song_reshapes() {
            return;
        }
        let elsewhere = place.monitor != self.place.monitor;
        self.news = news;
        self.place = place;
        let changed = self.arrange();
        if !self.moving {
            if self.visible && (changed || elsewhere) {
                self.draw();
            } else {
                // Measuring keeps what it drew, which only drawing lets go of: without room for
                // the island, every song's title would stay.
                self.words.borrow_mut().clear();
            }
        }
    }

    /// Half the width of the screen at `place`, in units.
    fn half(&self, place: &Place) -> f32 {
        (place.monitor.right - place.monitor.left) as f32 / 2.0 / self.scale - CLEAR
    }

    /// The room left and right of the middle at `place`, in units.
    fn room(&self, place: &Place) -> (f32, f32) {
        let whole = (place.monitor.right - place.monitor.left) as f32 / 2.0;
        let (left, right) = place.room.unwrap_or((whole, whole));
        let units = |room: f32| (room / self.scale - CLEAR).max(0.0);
        (units(left), units(right))
    }

    /// How wide `content` would like to be at rest, and the least it can say anything in.
    fn wants(&self, content: &Content) -> (f32, f32) {
        let long = |text: &str, bold| {
            let words = self.words(text, TEXT, bold, 600.0);
            words.map_or(0.0, |words| words.1 / self.scale)
        };
        match content {
            Content::Call(call) => {
                let around = ART_INSET + ART + 6.0 + 11.0;
                let text = long(&call_text(call), true);
                (around + text, around + text.min(56.0))
            }
            Content::Timer { left, .. } => {
                // The same width whatever the digits, so it doesn't twitch every second.
                let digits: String = (left.chars())
                    .map(|c| if c.is_ascii_digit() { '0' } else { c })
                    .collect();
                let text = long(&digits, true);
                let around = 2.0 * ENDS + CLOCK + 6.0;
                ((around + text).max(FIGURE), around + text)
            }
            Content::Notice(notice) => self.notice_wants(notice),
            Content::Song(song) => self.song_wants(song),
            Content::Task(_) => {
                let least = ART_INSET + ART + 8.0 + 2.0 * RING + ENDS;
                (FIGURE, least)
            }
        }
    }

    /// Takes on what the news, the room and the pointer ask for, and sets the pill moving
    /// there. Returns whether what it shows looks any different.
    fn arrange(&mut self) -> bool {
        // What was under the pointer is gone: it's over what takes its place, or what the
        // volume had taken the place of.
        let told = |over: Option<Kind>| self.news.iter().any(|c| Some(c.kind()) == over);
        if self.over.is_some() && !told(self.over) {
            let before = self.before.take().filter(|&kind| told(Some(kind)));
            self.over = before.or(self.news.first().map(Content::kind));
            // Nobody asked for any other to stay open.
            if before.is_none() && std::mem::take(&mut self.kept) && !self.inside {
                self.over = None;
            }
        }
        let room = self.room(&self.place);
        let half = self.half(&self.place);
        let (main, beside) = pick(&self.news, self.over);
        let (main, beside) = (main.cloned(), beside.cloned());
        self.song_follows(main.as_ref());
        let rest = main.as_ref().and_then(|main| {
            let (natural, least) = self.wants(main);
            // What waits for the user is said in full, over the bar's items if need be.
            let calls = matches!(main, Content::Call(_));
            let room = if calls { (half, half) } else { room };
            rest(natural, least, beside.is_some(), room)
        });
        let (Some(main), Some(rest)) = (main, rest) else {
            // Shrinks away as it is.
            self.close();
            self.wide.aim(TALL);
            self.tall.aim(TALL);
            self.bubble.aim(0.0);
            self.seen.aim(0.0);
            self.set_off();
            return false;
        };
        let changed = self.main.as_ref() != Some(&main)
            || match (&self.beside, &beside) {
                (Some(old), Some(new)) => !old.same_bubble(new),
                (old, new) => old.is_some() != new.is_some(),
            };
        if self.turns_to(&main) {
            self.leaving = self.main.take().filter(|_| self.seen.at > 0.0);
            self.turn = if self.leaving.is_some() { 0.0 } else { 1.0 };
            self.hovered = None;
            self.pressed = None;
        }
        self.song_comes(&main, rest);
        let high = match main {
            Content::Song(_) => self.song_high(),
            Content::Timer { .. } => TIMER_HIGH,
            _ => GROWN.1,
        };
        self.main = Some(main);
        // The bubble keeps its picture while it goes in.
        if beside.is_some() {
            self.beside = beside;
        }
        self.rest = rest;
        let grown = (self.over.is_some() && !self.quiet).then(|| grown_width(half));
        self.grown = grown.unwrap_or(self.grown);
        if grown.is_some() {
            self.high = high;
            self.full = if self.tall.at > TALL {
                self.full.min(high)
            } else {
                high
            };
        }
        self.wide.aim(grown.unwrap_or(rest.width));
        self.tall.aim(if grown.is_some() { high } else { TALL });
        let bubble = rest.bubble && grown.is_none();
        self.bubble.aim(if bubble { 1.0 } else { 0.0 });
        self.seen.aim(1.0);
        self.set_off();
        changed
    }

    /// Starts moving if anything isn't where it's to be, or stops once everything is.
    fn set_off(&mut self) {
        // One move that turns into another keeps the room it had.
        let before = if self.moving { self.most } else { (0.0, 0.0) };
        let there = [&self.wide, &self.tall, &self.seen, &self.bubble]
            .iter()
            .all(|spring| spring.settled());
        self.moving = !there || self.turn < 1.0 || !self.notices.settled() || !self.play.settled();
        self.most = (
            before.0.max(self.wide.at).max(self.wide.target),
            before.1.max(self.tall.at).max(self.tall.target),
        );
        self.keep_pace();
    }

    /// Nothing is open any more, nor comes back.
    fn close(&mut self) {
        (self.over, self.before) = (None, None);
    }

    /// The pill has grown, or is growing.
    fn growing(&self) -> bool {
        self.tall.target > TALL
    }

    /// Draws the next frame of a move, `elapsed` seconds after the last one.
    pub fn step(&mut self, elapsed: f32) {
        if !self.moving {
            return;
        }
        // A frame that came late moves it no further than a few would.
        let elapsed = elapsed.min(0.05);
        for spring in [
            &mut self.wide,
            &mut self.tall,
            &mut self.seen,
            &mut self.bubble,
        ] {
            spring.step(elapsed);
        }
        self.notices.step(elapsed);
        self.play.step(elapsed);
        self.turn = (self.turn + elapsed / TURN_SECONDS).min(1.0);
        // Nobody can see the screen, or nothing is to move: it's there at once.
        if song::still() {
            self.arrive();
        }
        if self.turn == 1.0 {
            self.leaving = None;
        }
        self.set_off();
        if !self.moving {
            self.full = self.high;
        }
        if !self.moving && self.seen.at <= 0.0 {
            self.hide();
        } else {
            self.draw();
        }
    }

    /// Takes the window off the screen and lets go of everything drawn.
    fn hide(&mut self) {
        if std::mem::replace(&mut self.visible, false) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.picture = None;
        self.words.borrow_mut().clear();
        (self.main, self.beside, self.leaving) = (None, None, None);
        (self.inside, self.quiet) = (false, false);
        self.close();
        (self.hovered, self.pressed) = (None, None);
        self.kept = false;
        self.song_gone();
    }

    /// Where the island stands in the bar at rest, the bubble included, in pixels from the
    /// screen's left edge. None while it shows nothing.
    pub fn span(&self) -> Option<(f32, f32)> {
        if self.seen.target == 0.0 {
            return None;
        }
        let middle = ((self.place.monitor.right - self.place.monitor.left) / 2) as f32;
        let half = self.rest.width / 2.0 * self.scale;
        let past = if self.rest.bubble { GAP + TALL } else { 0.0 };
        Some((middle - half, middle + half + past * self.scale))
    }

    /// The pointer is at `x`, `y` in the window. Returns whether it has just come.
    pub fn point_at(&mut self, x: i32, y: i32) -> bool {
        let came = !std::mem::replace(&mut self.inside, true);
        if self.dragging() {
            self.drag(x);
            return came;
        }
        self.pointer = (x, y);
        if came {
            self.stays = false;
            self.look();
        }
        if self.stays && !self.quiet && self.over.is_none() && self.seen.target > 0.0 {
            self.over = self.content_at(x).map(Content::kind);
            self.before = None;
            if self.arrange() && !self.moving {
                self.draw();
            }
        }
        let hovered = self.action_at(x, y).filter(|action| is_button(*action));
        if hovered != self.hovered {
            self.hovered = hovered;
            if !self.moving {
                self.draw();
            }
        }
        came
    }

    /// The pointer has been on it for a moment: it grows.
    pub fn stay(&mut self) {
        if self.inside {
            self.stays = true;
            let (x, y) = self.pointer;
            self.point_at(x, y);
        }
    }

    /// Whether it's grown for the pointer.
    pub fn open(&self) -> bool {
        self.over.is_some()
    }

    /// The pointer has left: the pill shrinks back.
    pub fn leave(&mut self) {
        if self.dragging() {
            return;
        }
        self.notices.let_go();
        self.song_seen();
        (self.inside, self.quiet) = (false, false);
        if !self.kept {
            self.close();
        }
        let lit = self.hovered.take().is_some() || self.pressed.take().is_some();
        if self.visible {
            self.arrange();
            // Kept open it doesn't move, but the button the pointer was on goes out.
            if lit && !self.moving {
                self.draw();
            }
        }
    }

    /// A click on what's playing: it stays open once the pointer has left, or shrinks if it
    /// was kept open already. Returns whether it's kept open now.
    pub fn keep_open(&mut self) -> bool {
        if self.kept {
            self.shrink(false);
            // The pointer is still on it.
            self.inside = true;
        } else {
            self.kept = true;
            self.quiet = false;
            self.over = Some(Kind::Song);
            self.arrange();
        }
        self.kept
    }

    /// Whether a click keeps it open.
    pub fn kept(&self) -> bool {
        self.kept
    }

    /// A click somewhere else: it shrinks, unless the pointer is back on it.
    pub fn let_close(&mut self) {
        if std::mem::take(&mut self.kept) && !self.inside {
            self.close();
            self.arrange();
        }
    }

    /// The left button went down at `x`, `y`.
    pub fn press(&mut self, x: i32, y: i32) {
        self.pressed = self.action_at(x, y);
        if self.pressed == Some(Action::Line) {
            self.drag(x);
        } else if !self.moving {
            self.draw();
        }
    }

    /// The left button came up at `x`, `y`: what that asks for, if it went down on the same.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Action> {
        let sought = self.let_go();
        let pressed = self.pressed.take();
        if (pressed.is_some() || sought.is_some()) && !self.moving {
            self.draw();
        }
        let pressed = pressed.filter(|pressed| self.action_at(x, y) == Some(*pressed));
        sought.or(pressed.map(|action| self.meant(action)))
    }

    /// Shrinks back and stays small until the pointer has left. `at_once` for something about
    /// to open that keeps the island from moving meanwhile.
    pub fn shrink(&mut self, at_once: bool) {
        self.quiet = true;
        self.kept = false;
        self.close();
        self.hovered = None;
        // What opens may take the pointer: its leaving is asked for afresh when it's back.
        self.inside = false;
        self.arrange();
        if at_once {
            self.land();
        }
    }

    /// How far right of the screen's middle the window's `x` is, in units.
    fn from_middle(&self, x: i32) -> f32 {
        (x - self.middle) as f32 / self.scale
    }

    /// Where the bubble starts, right of the middle.
    fn bubble_left(&self) -> f32 {
        self.wide.at / 2.0 + GAP / 2.0
    }

    /// What's at the window's `x` while the pill is small: its content, or the bubble's.
    fn content_at(&self, x: i32) -> Option<&Content> {
        let on_bubble = self.rest.bubble && self.from_middle(x) >= self.bubble_left();
        (if on_bubble { &self.beside } else { &self.main }).as_ref()
    }

    /// What a click at `x`, `y` in the window asks for: the button there, or what the pill or
    /// the bubble as a whole does.
    fn action_at(&self, x: i32, y: i32) -> Option<Action> {
        let grown = self.growing();
        let content = if grown {
            self.main.as_ref()
        } else {
            self.content_at(x)
        }?;
        let kind = content.kind();
        // The buttons are where they'll be once it has grown, not where they pass on the way.
        if grown {
            let across = self.from_middle(x) + self.grown / 2.0;
            let down = y as f32 / self.scale;
            let buttons = match kind {
                Kind::Song => self.song_buttons(),
                _ => buttons(kind, self.grown),
            };
            let button = buttons
                .into_iter()
                .find(|(_, cx, cy, r)| (across - cx).hypot(down - cy) <= *r);
            if let Some((action, ..)) = button {
                return Some(action);
            }
            if kind == Kind::Song && self.on_line(across, down) {
                return Some(Action::Line);
            }
        }
        match kind {
            Kind::Call => Some(Action::Show),
            Kind::Notice => match content {
                Content::Notice(notice) => Some(notice.action()),
                _ => None,
            },
            Kind::Timer => Some(Action::TimerMenu),
            Kind::Song => Some(Action::Player),
            Kind::Task => Some(Action::ShowTask),
        }
    }

    /// `text` drawn in white, no wider than `most` units, with the pixels it takes.
    fn words(&self, text: &str, size: f32, bold: bool, most: f32) -> Option<Rc<(Pixmap, f32)>> {
        let most = (most * self.scale).round().max(0.0) as u32;
        let mut kept = self.words.borrow_mut();
        let same =
            |w: &&Words| w.text == text && w.size == size && w.bold == bold && w.most == most;
        if let Some(words) = kept.iter().find(same) {
            return Some(words.drawn.clone());
        }
        let style = text::Style {
            size: size * self.scale,
            bold,
        };
        // The island is black whatever Macbar's look, so its text is always shaped for that.
        let drawn = crate::theme::in_look(true, || text::render(text, &style, most))?;
        let drawn = Rc::new((drawn.0, drawn.1 as f32));
        kept.push(Words {
            text: text.to_owned(),
            size,
            bold,
            most,
            drawn: drawn.clone(),
        });
        Some(drawn)
    }

    /// Draws the island as it is now and shows it.
    fn draw(&mut self) {
        let Some((canvas, middle)) = self.render() else {
            return;
        };
        let size = (canvas.width(), canvas.height());
        let surface = match self.picture.take() {
            Some((_, surface)) if surface.size() == size => Some(surface),
            _ => Surface::new(size.0, size.1),
        };
        let Some(surface) = surface else {
            return;
        };
        self.middle = middle;
        let monitor = self.place.monitor;
        let at = POINT {
            x: monitor.left + (monitor.right - monitor.left) / 2 - middle,
            y: monitor.top + (TOP * self.scale).round() as i32,
        };
        let opacity = (self.seen.at.clamp(0.0, 1.0) * 255.0).round() as u8;
        surface.present_faded(self.hwnd, &canvas, at, opacity);
        self.picture = Some((canvas, surface));
        if !std::mem::replace(&mut self.visible, true) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        if !self.moving {
            self.words.borrow_mut().clear();
            self.song_rests();
        }
        self.second_drawn();
    }

    /// The island's picture, and how far the screen's middle is from its left edge. Moving, it
    /// has room for the whole move, so the window keeps its size; at rest it's just the island.
    fn render(&self) -> Option<(Pixmap, i32)> {
        let main = self.main.as_ref()?;
        let s = self.scale;
        let (mut w, mut h) = (self.wide.at * s, self.tall.at * s);
        let beside = self.bubble.at > 0.0 || self.bubble.target > 0.0;
        let past = if beside { (GAP + TALL) * s } else { 0.0 };
        let (half, high) = if self.moving {
            let room = |size: f32| size * s * (1.0 + OVERSHOOT);
            (
                (room(self.most.0) / 2.0).ceil() + 1.0,
                room(self.most.1).ceil() + 1.0,
            )
        } else {
            // On whole pixels, so its edges are sharp.
            w = 2.0 * (w / 2.0).round();
            h = h.round();
            (w / 2.0, h)
        };
        let across = 2.0 * half + (past * (1.0 + OVERSHOOT)).ceil();
        let mut canvas = Pixmap::new(across as u32, high as u32)?;
        // The pointer keeps hold of the pill while it grows over where the bubble was.
        if self.moving && self.growing() {
            let (w, h) = (self.grown * s, self.high * s);
            let faint = Color::from_rgba8(0, 0, 0, 1);
            fill_rounded(
                &mut canvas,
                half - w / 2.0,
                0.0,
                w,
                h,
                GROWN_RADIUS * s,
                faint,
            );
        }
        let growth = self.growth();
        let pill = Pill {
            left: half - w / 2.0,
            width: w,
            height: h,
            growth,
        };
        let radius = between(TALL / 2.0, GROWN_RADIUS, growth) * s;
        fill_rounded(&mut canvas, pill.left, 0.0, w, h, radius, black());
        if growth > 0.0
            && let Some(((x, y), ink)) = self.glows(main)
        {
            let x = if x < 0.0 {
                pill.left + w + x * s
            } else {
                pill.left + x * s
            };
            let reach = match main {
                Content::Song(_) => GLOW.min(self.grown - GLOW_CLEAR - COVER_INSET - COVER / 2.0),
                _ => GLOW,
            };
            live::glow(&mut canvas, (x, y * s), reach * s, ink, 0.32 * growth);
        }
        // From one song to the next only the picture fades, over the last one's.
        let next_song = self.changes_song();
        if let Some(leaving) = &self.leaving {
            if next_song {
                self.paint_picture(&mut canvas, leaving, &pill);
            } else {
                self.paint(&mut canvas, leaving, &pill, 1.0 - 2.5 * self.turn);
            }
        }
        let opacity = if self.leaving.is_some() && !next_song {
            (self.turn - 0.3) / 0.7
        } else {
            1.0
        };
        self.paint(&mut canvas, main, &pill, opacity);
        let lit = between(0.42, 0.8, growth);
        live::rim(&mut canvas, (pill.left, 0.0, w, h), radius, s, lit);
        if let Some(beside) = self.beside.as_ref().filter(|_| self.bubble.at > 0.0) {
            self.paint_bubble(&mut canvas, beside, pill.left + w + GAP * s);
        }
        Some((canvas, half as i32))
    }

    /// Where the grown pill's glass takes on a colour of `content`, in units from its left end,
    /// or its right one where that's less than nothing, and which.
    fn glows(&self, content: &Content) -> Option<((f32, f32), (u8, u8, u8))> {
        let picture = |inset: f32, side: f32| (inset + side / 2.0, inset + side / 2.0);
        Some(match content {
            Content::Song(song) => (picture(COVER_INSET, COVER), song.tint),
            Content::Timer { paused: true, .. } => return None,
            Content::Timer { .. } => ((-70.0, TIMER_ROW + 8.0), DEEP),
            Content::Task(_) | Content::Call(_) => (picture(APP_INSET, APP), BLUE),
            Content::Notice(notice) => ((44.0, GROWN.1 / 2.0), notice.glows()?),
        })
    }

    /// How far the pill has grown, 0 to 1.
    fn growth(&self) -> f32 {
        ((self.tall.at - TALL) / (self.full - TALL)).clamp(0.0, 1.0)
    }

    /// The round bubble with `content`'s picture, its left edge at `x` when it's all out.
    fn paint_bubble(&self, canvas: &mut Pixmap, content: &Content, x: f32) {
        let side = (TALL * self.scale).round();
        let Some(mut bubble) = Pixmap::new(side as u32, side as u32) else {
            return;
        };
        let middle = side / 2.0;
        circle(&mut bubble, middle, middle, middle, black());
        let pill = Pill {
            left: 0.0,
            width: side,
            height: side,
            growth: 0.0,
        };
        match content {
            // Its ring goes round it, which says more than the app's icon.
            Content::Task(task) => {
                let r = middle - 3.2 * self.scale;
                draw_ring(&mut bubble, (middle, middle), r, 2.4 * self.scale, task);
                if let Some(icon) = task.icon.as_deref() {
                    let side = (1.15 * r).round();
                    if let Some(icon) = fitting(icon, side)
                        .and_then(|icon| crate::render::shrink(icon, side as u32, side as u32))
                    {
                        let at = middle - side / 2.0;
                        blit(&mut bubble, &icon, at, at, 1.0);
                    }
                }
            }
            _ => self.paint_picture(&mut bubble, content, &pill),
        }
        // It comes out of the pill's end, growing as it goes.
        let out = self.bubble.at.clamp(0.0, 1.0 + OVERSHOOT);
        let (left, top) = (x - (1.0 - out) * side, middle * (1.0 - out));
        // From behind the pill.
        let paint = PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            blend_mode: BlendMode::DestinationOver,
            ..PixmapPaint::default()
        };
        let place = if self.moving {
            Transform::from_scale(out, out).post_translate(left, top)
        } else {
            Transform::from_translate(left.round(), 0.0)
        };
        canvas.draw_pixmap(0, 0, bubble.as_ref(), &paint, place, None);
    }

    /// Draws `content` on the pill, as a whole `opacity` see-through: its picture, which moves
    /// from its place at rest to the one when grown, and what's beside it in each.
    fn paint(&self, canvas: &mut Pixmap, content: &Content, pill: &Pill, opacity: f32) {
        // Coming out of a circle, or going back into one, there's only room for the picture.
        let out = (pill.width / self.scale - TALL) / (self.rest.width - TALL).max(1.0);
        // A song's bars are a part of their own, which moves to its place when grown.
        let (picture, out, sound) = match content {
            Content::Song(_) => (self.picture_share(pill), 1.0, self.sound_share(pill)),
            _ => (1.0, out, 0.0),
        };
        let parts: [(f32, &dyn Fn(&mut Pixmap)); 4] = [
            (picture, &|layer| self.paint_picture(layer, content, pill)),
            ((1.0 - 2.5 * pill.growth).min(2.0 * out - 1.0), &|layer| {
                self.paint_rest(layer, content, pill)
            }),
            (sound, &|layer| {
                if let Content::Song(song) = content {
                    self.paint_sound(layer, song, pill);
                }
            }),
            ((pill.growth - 0.6) / 0.4, &|layer| {
                self.paint_grown(layer, content, pill)
            }),
        ];
        for (share, part) in parts {
            let opacity = opacity.clamp(0.0, 1.0) * share.clamp(0.0, 1.0);
            if opacity <= 0.0 {
                continue;
            }
            let Some(mut layer) = Pixmap::new(canvas.width(), canvas.height()) else {
                return;
            };
            part(&mut layer);
            // Only where the pill is: nothing hangs over its edge while it moves.
            let paint = PixmapPaint {
                opacity,
                blend_mode: BlendMode::SourceAtop,
                ..PixmapPaint::default()
            };
            canvas.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
        }
    }

    /// The song's picture, the app's icon or the timer's clock.
    fn paint_picture(&self, canvas: &mut Pixmap, content: &Content, pill: &Pill) {
        let (s, growth) = (self.scale, pill.growth);
        let place = |side: f32, inset: f32| {
            let side = between(ART, side, growth) * s;
            let inset = between(ART_INSET, inset, growth) * s;
            (pill.left + inset, inset, side)
        };
        match content {
            Content::Song(song) => {
                let (x, y, whole) = place(COVER, COVER_INSET);
                let size = self.picture_size(pill);
                let (side, off) = (whole * size, whole * (1.0 - size) / 2.0);
                let (x, y) = (x + off, y + off);
                let radius = between(ART_RADIUS, GROWN_RADIUS - COVER_INSET, growth) * s * size;
                match &song.now.art {
                    Some(art) => rounded_picture(canvas, art, x, y, side, radius),
                    None => {
                        let grey = Color::from_rgba8(58, 58, 60, 255);
                        fill_rounded(canvas, x, y, side, side, radius, grey);
                        draw_note(canvas, x + side / 2.0, y + side / 2.0, side / 16.0);
                    }
                }
            }
            Content::Call(call) => {
                let (x, y, side) = place(APP, APP_INSET);
                match call.icon.as_deref().and_then(|icon| fitting(icon, side)) {
                    Some(icon) => {
                        let side = side.round() as u32;
                        if let Some(icon) = crate::render::shrink(icon, side, side) {
                            blit(canvas, &icon, x, y, 1.0);
                        }
                    }
                    None => draw_lock(canvas, x + side / 2.0, y + side / 2.0, side / 16.0),
                }
            }
            Content::Task(task) => {
                let (x, y, side) = place(APP, APP_INSET);
                let icon = task.icon.as_deref().and_then(|icon| fitting(icon, side));
                let side = side.round() as u32;
                if let Some(icon) = icon.and_then(|i| crate::render::shrink(i, side, side)) {
                    blit(canvas, &icon, x, y, 1.0);
                }
            }
            Content::Notice(notice) => self.paint_notice_sign(canvas, notice, pill),
            // It has none when grown: the time itself is big enough.
            Content::Timer { paused, .. } => {
                let mut ink = colour(ORANGE, if *paused { 0.55 } else { 1.0 });
                ink.apply_opacity((1.0 - 2.5 * growth).clamp(0.0, 1.0));
                let middle = TALL / 2.0;
                // In the middle of a circle, and with room round it in a wider pill.
                let out = ((pill.width / s - TALL) / 24.0).clamp(0.0, 1.0);
                let x = pill.left + between(middle, ENDS + CLOCK / 2.0, out) * s;
                crate::signs::draw(canvas, Sign::Timer, x, middle * s, CLOCK * s, ink);
            }
        }
    }

    /// Draws `words` centred on the line through `y`, in white or `ink`, from `x` on, or up to
    /// it with `ends`.
    fn write(
        &self,
        canvas: &mut Pixmap,
        words: &(Pixmap, f32),
        (x, y): (f32, f32),
        ends: bool,
        ink: Option<(u8, u8, u8)>,
        opacity: f32,
    ) {
        let x = if ends { x - words.1 } else { x };
        // A line is 1.45 times as tall as its text's size (see `text::render`).
        let y = y - words.0.height() as f32 * (0.5 + LIFT / 1.45);
        match ink {
            Some(ink) => blit(canvas, &crate::render::tinted(&words.0, ink), x, y, opacity),
            None => blit(canvas, &words.0, x, y, opacity),
        }
    }

    /// What's beside the picture at rest.
    fn paint_rest(&self, canvas: &mut Pixmap, content: &Content, pill: &Pill) {
        // Only the picture has room in a circle.
        if self.rest.width <= TALL {
            return;
        }
        let s = self.scale;
        let middle = TALL / 2.0 * s;
        let right = pill.left + pill.width;
        match content {
            Content::Call(call) => {
                let from = ART_INSET + ART + 6.0;
                let most = self.rest.width - from - 10.0;
                if let Some(words) = self.words(&call_text(call), TEXT, true, most) {
                    let at = (pill.left + from * s, middle);
                    self.write(canvas, &words, at, false, None, 1.0);
                }
            }
            Content::Timer { left, paused } => {
                if let Some(words) = self.words(left, SMALL_TEXT, true, 120.0) {
                    let at = (right - ENDS * s, middle);
                    let opacity = if *paused { 0.55 } else { 1.0 };
                    self.write(canvas, &words, at, true, Some(ORANGE), opacity);
                }
            }
            Content::Notice(notice) => self.paint_notice_rest(canvas, notice, pill),
            Content::Song(song) => self.paint_said(canvas, song, pill),
            Content::Task(task) => {
                let at = (right - (RING + ENDS) * s, middle);
                draw_ring(canvas, at, RING * s, 2.0 * s, task);
                // In the middle between its picture and the ring, where there's room for it.
                let share = format!("{}%", task.done);
                let words = self.words(&share, SMALL_TEXT, true, 60.0);
                if let Some(words) = words.filter(|_| self.rest.width >= FIGURE - 1.0) {
                    let from = pill.left + (ART_INSET + ART) * s;
                    let to = right - (2.0 * RING + ENDS) * s;
                    let at = ((from + to - words.1) / 2.0, middle);
                    self.write(canvas, &words, at, false, None, 1.0);
                }
            }
        }
    }

    /// What's beside the picture once the pill has grown.
    fn paint_grown(&self, canvas: &mut Pixmap, content: &Content, pill: &Pill) {
        if let Content::Song(song) = content {
            return self.paint_song(canvas, song, pill);
        }
        let s = self.scale;
        // Everything keeps to the middle of the pill's height as it moves.
        let middle = pill.height / 2.0 / s;
        let row = match content {
            Content::Timer { .. } => TIMER_ROW,
            _ => middle,
        };
        // The right-hand things keep to the pill's right end as it moves.
        let right = pill.left + pill.width;
        let two_lines = |canvas: &mut Pixmap, from: f32, to: f32, first: &str, second: &str| {
            let most = self.grown - from - to;
            let lines = if second.is_empty() {
                vec![(first, TEXT, true, middle, 1.0)]
            } else {
                vec![
                    (first, TEXT, true, middle - 9.0, 1.0),
                    (second, SMALL_TEXT, false, middle + 9.0, SECOND),
                ]
            };
            for (text, size, bold, y, opacity) in lines {
                if let Some(words) = self.words(text, size, bold, most) {
                    let at = (pill.left + from * s, y * s);
                    self.write(canvas, &words, at, false, None, opacity);
                }
            }
        };
        for (action, cx, _, r) in buttons(content.kind(), self.grown) {
            let cx = pill.left + cx * s;
            let (cy, r) = (row * s, r * s);
            let lit = match (self.pressed, self.hovered) {
                (Some(pressed), _) if pressed == action => 0.24,
                (_, Some(hovered)) if hovered == action => 0.14,
                _ => 0.0,
            };
            match (action, content) {
                (Action::PauseTimer, Content::Timer { paused, .. }) => {
                    live::button(canvas, (cx, cy), r, s, colour(ORANGE, 0.28 + lit));
                    let ink = colour(ORANGE, 1.0);
                    if *paused {
                        triangle(canvas, cx - 5.0 * s, cx + 8.0 * s, cy, 7.5 * s, s, ink);
                    } else {
                        draw_pause(canvas, cx, cy, 1.1 * s, ink);
                    }
                }
                (Action::CancelTimer, _) => {
                    live::button(canvas, (cx, cy), r, s, colour((255, 255, 255), 0.16 + lit));
                    draw_cross(canvas, cx, cy, s);
                }
                _ => {}
            }
        }
        match content {
            Content::Notice(notice) => self.paint_notice_grown(canvas, notice, pill),
            Content::Song(_) => {}
            Content::Task(task) => {
                use crate::badges::State;
                let (does, inks) = match task.state {
                    State::Paused => (" · Paused", ((255, 170, 0), (255, 214, 10))),
                    State::Failed => (" · Stopped", ((200, 40, 60), (255, 69, 58))),
                    _ => ("", ((64, 200, 224), (120, 226, 255))),
                };
                let line = (middle - 14.0) * s;
                let figure = self.words(&format!("{}%", task.done), 20.0, true, 80.0);
                let mut most = self.grown - 78.0 - 24.0;
                if let Some(figure) = figure {
                    most -= figure.1 / s + 10.0;
                    let at = (right - 24.0 * s, line);
                    self.write(canvas, &figure, at, true, Some(inks.1), 1.0);
                }
                let name = format!("{}{does}", task.name);
                if let Some(name) = self.words(&name, TITLE_TEXT, true, most) {
                    let at = (pill.left + 78.0 * s, line);
                    self.write(canvas, &name, at, false, None, 1.0);
                }
                let across = (pill.left + 80.0 * s, right - 26.0 * s);
                let share = f32::from(task.done.min(100)) / 100.0;
                live::way(canvas, across, (middle + 14.0) * s, s, share, inks);
            }
            Content::Call(call) => {
                let (name, wants) = if call.prompt {
                    ("Windows", "Needs your permission")
                } else {
                    (call.name.as_str(), "Needs you")
                };
                let button = 64.0;
                two_lines(canvas, 78.0, button + 32.0, name, wants);
                let (x, y) = (right - (18.0 + button) * s, (middle - 15.0) * s);
                fill_rounded(
                    canvas,
                    x,
                    y,
                    button * s,
                    30.0 * s,
                    15.0 * s,
                    colour(BLUE, 1.0),
                );
                if let Some(words) = self.words("Show", TEXT, true, button) {
                    let x = x + (button * s - words.1) / 2.0;
                    self.write(canvas, &words, (x, middle * s), false, None, 1.0);
                }
            }
            Content::Timer { left, paused } => {
                let opacity = if *paused { 0.72 } else { 1.0 };
                let gone = (live::seconds(left).zip(self.timed)).map_or(1.0, |(left, timed)| {
                    left as f32 / timed.longest.max(1) as f32
                });
                let across = (pill.left + 24.0 * s, right - 24.0 * s);
                let ink = if *paused { (150, 118, 80) } else { DEEP };
                live::gauge(canvas, across, (31.0 * s, 22.0), s, gone, ink);
                let Some(time) = self.words(left, 38.0, false, 200.0) else {
                    return;
                };
                let end = right - 23.0 * s;
                let at = (end, row * s);
                self.write(canvas, &time, at, true, Some(DEEP), opacity);
                // Between the buttons and the time, on the line that stands on.
                let what = if *paused { "Paused" } else { "Timer" };
                let room = (end - time.1 - pill.left) / s - 118.0;
                if let Some(name) = self.words(what, TEXT, true, 80.0)
                    && name.1 / s <= room
                {
                    let at = (end - time.1 - 9.0 * s, (row + 9.0) * s);
                    self.write(canvas, &name, at, true, Some(DEEP), 0.8 * opacity);
                }
            }
        }
    }
}

/// The pill as it's drawn in one frame, in pixels, and how far it has grown, 0 to 1.
struct Pill {
    left: f32,
    width: f32,
    height: f32,
    growth: f32,
}

/// The buttons of the pill grown to `width`: what each does, its middle and its radius. A
/// song's are where those its app offers go (see `song_buttons`).
fn buttons(kind: Kind, width: f32) -> Vec<(Action, f32, f32, f32)> {
    let middle = GROWN.1 / 2.0;
    match kind {
        // The whole pill is one button.
        Kind::Call | Kind::Notice | Kind::Task => Vec::new(),
        Kind::Timer => vec![
            (Action::PauseTimer, 42.0, TIMER_ROW, 21.0),
            (Action::CancelTimer, 92.0, TIMER_ROW, 21.0),
        ],
        Kind::Song => [Command::Previous, Command::PlayPause, Command::Next]
            .into_iter()
            .enumerate()
            .map(|(i, command)| {
                let from_right = 31.0 + 35.0 * (2 - i) as f32;
                (Action::Media(command), width - from_right, middle, 17.0)
            })
            .collect(),
    }
}

/// Whether `action` has a button of its own that lights up under the pointer.
fn is_button(action: Action) -> bool {
    !matches!(
        action,
        Action::Show | Action::ShowTask | Action::Open(_) | Action::TimerMenu | Action::Player
    )
}

/// How much of `task` is done, as a ring `wide` across its line that fills from the top.
fn draw_ring(canvas: &mut Pixmap, (cx, cy): (f32, f32), r: f32, wide: f32, task: &Task) {
    use crate::badges::State;
    let ink = match task.state {
        State::Paused => (255, 214, 10),
        State::Failed => (255, 69, 58),
        _ => BLUE,
    };
    let share = f32::from(task.done.min(100)) / 100.0;
    for (share, ink) in [(1.0, colour(ink, 0.32)), (share, colour(ink, 1.0))] {
        let mut path = PathBuilder::new();
        crate::render::arc(&mut path, cx, cy, r, 90.0, 90.0 - 360.0 * share, 48);
        let Some(path) = path.finish() else { continue };
        let pen = Stroke {
            width: wide,
            line_cap: tiny_skia::LineCap::Round,
            ..Stroke::default()
        };
        canvas.stroke_shape(&path, &crate::render::paint(ink), &pen);
    }
}

/// The pill itself.
fn black() -> Color {
    Color::from_rgba8(7, 7, 9, 255)
}

/// `share` of the way from `from` to `to`.
fn between(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

fn colour((r, g, b): (u8, u8, u8), alpha: f32) -> Color {
    Color::from_rgba8(r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The smaller of an icon's pictures that's still as big as `side`, or the biggest there is.
fn fitting(icon: &Icon, side: f32) -> Option<&Pixmap> {
    let small = icon.small.as_ref();
    small
        .filter(|small| small.width() as f32 >= side.round())
        .or(icon.large.as_ref())
        .or(small)
}

fn round_line(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

/// A triangle from its flat side at `back` to its point at `tip`, `half` high each way, with
/// its corners a little round.
fn triangle(canvas: &mut Pixmap, back: f32, tip: f32, cy: f32, half: f32, s: f32, ink: Color) {
    let soft = 1.0 * s;
    let way = (tip - back).signum();
    let mut path = PathBuilder::new();
    path.move_to(back + way * soft, cy - half + 1.6 * soft);
    path.line_to(tip - way * 1.8 * soft, cy);
    path.line_to(back + way * soft, cy + half - 1.6 * soft);
    path.close();
    if let Some(path) = path.finish() {
        canvas.fill_shape(&path, &paint(ink));
        canvas.stroke_shape(&path, &paint(ink), &round_line(2.0 * soft));
    }
}

fn draw_pause(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, ink: Color) {
    let (w, h) = (4.4 * s, 16.0 * s);
    for left in [cx - 6.4 * s, cx + 2.0 * s] {
        fill_rounded(canvas, left, cy - h / 2.0, w, h, 1.4 * s, ink);
    }
}

/// Previous, play or pause, and next. `playing` goes from 0 to 1, and the mark for play turns
/// into the one for pause with it.
fn draw_transport(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, command: Command, playing: f32) {
    match command {
        Command::PlayPause => {
            // One has gone before the other comes, smaller as it goes.
            let share = (2.0 * playing - 1.0).abs();
            let (ink, s) = (colour((255, 255, 255), share), s * between(0.6, 1.0, share));
            if playing > 0.5 {
                draw_pause(canvas, cx, cy, 1.1 * s, ink);
            } else {
                triangle(canvas, cx - 6.0 * s, cx + 9.0 * s, cy, 8.6 * s, s, ink);
            }
        }
        Command::Next | Command::Previous => {
            let way = if command == Command::Next { 1.0 } else { -1.0 };
            for start in [-9.5, 0.0] {
                let back = cx + way * start * s;
                triangle(
                    canvas,
                    back,
                    back + way * 9.5 * s,
                    cy,
                    5.8 * s,
                    0.8 * s,
                    WHITE,
                );
            }
        }
    }
}

fn draw_cross(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32) {
    let mut path = PathBuilder::new();
    let reach = 6.0 * s;
    path.move_to(cx - reach, cy - reach);
    path.line_to(cx + reach, cy + reach);
    path.move_to(cx + reach, cy - reach);
    path.line_to(cx - reach, cy + reach);
    if let Some(path) = path.finish() {
        canvas.stroke_shape(&path, &paint(WHITE), &round_line(2.6 * s));
    }
}

/// A pair of notes, for a song without a picture, 16 across at `s` 1.
fn draw_note(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32) {
    let ink = colour((226, 226, 230), 1.0);
    for x in [-2.9, 2.5] {
        circle(canvas, cx + x * s, cy + 3.1 * s, 1.6 * s, ink);
    }
    let mut path = PathBuilder::new();
    path.move_to(cx - 1.8 * s, cy + 3.1 * s);
    path.line_to(cx - 1.8 * s, cy - 3.2 * s);
    path.line_to(cx + 3.6 * s, cy - 4.2 * s);
    path.line_to(cx + 3.6 * s, cy + 3.1 * s);
    if let Some(path) = path.finish() {
        canvas.stroke_shape(&path, &paint(ink), &round_line(1.1 * s));
    }
}

/// A padlock, for a prompt whose icon can't be had, 16 across at `s` 1.
fn draw_lock(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32) {
    fill_rounded(
        canvas,
        cx - 4.8 * s,
        cy - 1.0 * s,
        9.6 * s,
        7.4 * s,
        1.8 * s,
        WHITE,
    );
    let mut path = PathBuilder::new();
    path.move_to(cx - 2.9 * s, cy - 1.0 * s);
    path.line_to(cx - 2.9 * s, cy - 3.2 * s);
    path.cubic_to(
        cx - 2.9 * s,
        cy - 7.1 * s,
        cx + 2.9 * s,
        cy - 7.1 * s,
        cx + 2.9 * s,
        cy - 3.2 * s,
    );
    path.line_to(cx + 2.9 * s, cy - 1.0 * s);
    if let Some(path) = path.finish() {
        canvas.stroke_shape(&path, &paint(WHITE), &round_line(1.5 * s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SCREEN: RECT = RECT {
        left: 0,
        top: 0,
        right: 1600,
        bottom: 900,
    };

    pub(super) fn free(left: f32, right: f32) -> Place {
        Place {
            monitor: SCREEN,
            room: Some((left, right)),
        }
    }

    pub(super) fn open() -> Place {
        free(500.0, 500.0)
    }

    pub(super) fn film() -> Place {
        Place {
            monitor: SCREEN,
            room: None,
        }
    }

    /// A made-up record sleeve.
    fn cover() -> Pixmap {
        let mut art = Pixmap::new(128, 128).unwrap();
        art.fill(Color::from_rgba8(38, 22, 74, 255));
        circle(
            &mut art,
            40.0,
            96.0,
            62.0,
            Color::from_rgba8(232, 62, 112, 255),
        );
        circle(
            &mut art,
            92.0,
            44.0,
            34.0,
            Color::from_rgba8(255, 168, 76, 255),
        );
        art
    }

    pub(super) fn song(playing: bool) -> NowPlaying {
        NowPlaying {
            title: "Midnight City".to_owned(),
            artist: "M83".to_owned(),
            app: String::new(),
            playing,
            art: Some(Arc::new(cover())),
        }
    }

    pub(super) fn call(name: &str, prompt: bool) -> Call {
        Call {
            name: name.to_owned(),
            prompt,
            icon: None,
        }
    }

    pub(super) fn minute() -> Option<(String, bool)> {
        Some(("1:00".to_owned(), false))
    }

    pub(super) fn island(scale: f32) -> Island {
        let mut island = Island::new(HWND::default(), scale);
        island.set_on(true);
        island
    }

    /// Tells `island` as the Dock does.
    pub(super) fn tell(
        island: &mut Island,
        call: Option<Call>,
        timer: Option<(String, bool)>,
        place: Place,
    ) {
        let song = island.has_song();
        island.tell(call, timer, song, place);
    }

    /// Steps `island` until it's still, and says how many frames that took.
    pub(super) fn settle(island: &mut Island) -> usize {
        for frame in 0..200 {
            if island.settled() {
                return frame;
            }
            island.step(1.0 / 60.0);
        }
        panic!("it never comes to rest");
    }

    pub(super) fn shown(island: &Island) -> (Option<Kind>, Option<Kind>) {
        if !island.visible {
            return (None, None);
        }
        let beside = island.beside.as_ref().filter(|_| island.bubble.at > 0.0);
        (
            island.main.as_ref().map(Content::kind),
            beside.map(Content::kind),
        )
    }

    /// The window's point `x` units right of the middle and `y` down.
    pub(super) fn at(island: &Island, x: f32, y: f32) -> (i32, i32) {
        let x = island.middle as f32 + x * island.scale;
        (x.round() as i32, (y * island.scale).round() as i32)
    }

    pub(super) fn point(island: &mut Island, x: f32, y: f32) {
        let (x, y) = at(island, x, y);
        island.point_at(x, y);
        island.stay();
        settle(island);
    }

    pub(super) fn click(island: &mut Island, x: f32, y: f32) -> Option<Action> {
        let (x, y) = at(island, x, y);
        island.press(x, y);
        island.release(x, y)
    }

    #[test]
    fn with_nothing_to_show_it_asks_for_no_frames_and_keeps_no_picture() {
        let mut island = island(1.0);
        tell(&mut island, None, None, open());
        assert!(island.settled());
        assert!(!island.visible && island.picture.is_none());
        assert_eq!(island.span(), None);
        // Shown and gone again, everything drawn is let go of.
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert!(island.visible && island.picture.is_some());
        tell(&mut island, None, None, open());
        assert!(!island.settled());
        settle(&mut island);
        assert!(!island.visible && island.picture.is_none());
        assert!(island.main.is_none() && island.words.borrow().is_empty());
        assert!(island.told().is_none(), "nothing to keep clear of the bar");
    }

    #[test]
    fn songs_that_come_without_room_for_the_island_leave_no_words() {
        let mut island = island(1.0);
        for title in ["One", "Two", "Three"] {
            let mut now = song(true);
            now.title = title.to_owned();
            island.set_song(Some(now));
            tell(&mut island, None, None, free(0.0, 0.0));
            assert!(!island.visible);
            assert!(island.words.borrow().is_empty());
        }
    }

    #[test]
    fn the_most_important_shows_first_and_the_next_beside_it() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Song), None));
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Timer), Some(Kind::Song)));
        tell(&mut island, Some(call("Slack", false)), minute(), open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Call), Some(Kind::Timer)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Song), None));
    }

    #[test]
    fn a_paused_song_stays_a_moment_and_one_that_was_never_heard_playing_not_at_all() {
        let mut island = island(1.0);
        assert!(!island.set_song(Some(song(false))));
        assert!(!island.has_song());
        assert!(!island.set_song(Some(song(true))));
        assert!(island.has_song());
        assert!(island.set_song(Some(song(false))), "just paused");
        assert!(island.has_song());
        island.paused_at = Instant::now().checked_sub(LINGER);
        assert!(!island.has_song());
        // Not from under the pointer.
        island.over = Some(Kind::Song);
        assert!(island.has_song());
        island.set_song(None);
        assert!(!island.has_song());
    }

    #[test]
    fn over_a_film_only_a_permission_prompt_shows() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, Some(call("Slack", false)), minute(), film());
        settle(&mut island);
        assert_eq!(shown(&island), (None, None));
        assert!(island.told().is_some(), "it comes back after the film");
        tell(&mut island, Some(call("", true)), minute(), film());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Call), None));
    }

    #[test]
    fn it_never_reaches_the_bars_items() {
        // Wide enough, cut short, only the picture, and nothing.
        assert_eq!(
            rest(200.0, 90.0, false, (300.0, 300.0)).unwrap().width,
            200.0
        );
        assert_eq!(
            rest(200.0, 90.0, false, (300.0, 60.0)).unwrap().width,
            120.0
        );
        assert_eq!(rest(200.0, 90.0, false, (30.0, 300.0)).unwrap().width, TALL);
        assert_eq!(rest(200.0, 90.0, false, (300.0, 8.0)), None);
        // The bubble goes before the pill gives up its text.
        let tight = rest(120.0, 110.0, true, (300.0, 70.0)).unwrap();
        assert!(!tight.bubble && tight.width == 120.0);
        assert!(rest(120.0, 110.0, true, (300.0, 90.0)).unwrap().bubble);
        // However little there is, what stands there stays inside it.
        for scale in [1.0, 1.5, 2.0] {
            for room in (0..200).step_by(9) {
                let room = room as f32 * scale;
                let mut island = island(scale);
                island.set_song(Some(song(true)));
                tell(&mut island, None, minute(), free(400.0 * scale, room));
                if let Some((left, right)) = island.span() {
                    assert!(right <= 800.0 + room, "{right} at {room}");
                    assert!(left >= 800.0 - 400.0 * scale);
                }
                settle(&mut island);
                assert!(island.span().is_some() == island.visible);
            }
        }
    }

    #[test]
    fn what_waits_for_the_user_is_said_in_full_whatever_is_in_the_bar() {
        let mut island = island(1.0);
        let waits = || Some(call("Windows PowerShell", false));
        tell(&mut island, waits(), None, free(400.0, 400.0));
        let wide = island.rest.width;
        tell(&mut island, waits(), None, free(400.0, 40.0));
        assert!(wide > 150.0 && island.rest.width == wide);
    }

    #[test]
    fn it_grows_over_the_bars_items() {
        assert_eq!(grown_width(400.0), GROWN.0);
        assert_eq!(grown_width(150.0), 300.0);
        let mut island = island(1.0);
        tell(&mut island, None, minute(), free(500.0, 100.0));
        settle(&mut island);
        point(&mut island, 0.0, 10.0);
        assert_eq!((island.wide.at, island.tall.at), (GROWN.0, TIMER_HIGH));
        // At rest it's back between them.
        island.leave();
        settle(&mut island);
        assert_eq!(island.tall.at, TALL);
        assert!(island.span().unwrap().1 <= 900.0);
    }

    #[test]
    fn it_grows_under_the_pointer_and_shrinks_when_it_leaves() {
        for scale in [1.0, 1.5, 2.0] {
            let mut island = island(scale);
            island.set_song(Some(song(true)));
            tell(&mut island, None, None, free(500.0 * scale, 500.0 * scale));
            song::tests::said(&mut island);
            let small = island.picture.as_ref().unwrap().0.width() as f32;
            assert_eq!(
                island.picture.as_ref().unwrap().0.height() as f32,
                TALL * scale
            );
            let (x, y) = at(&island, 0.0, 12.0);
            assert!(island.point_at(x, y), "it has just come");
            assert!(!island.point_at(x, y));
            assert!(island.settled() && !island.open(), "it waits a moment");
            island.stay();
            assert!(!island.settled());
            // A little past its size on the way, and never out of its picture.
            let mut most: f32 = 0.0;
            while !island.settled() {
                island.step(1.0 / 60.0);
                most = most.max(island.wide.at);
                let (picture, _) = island.picture.as_ref().unwrap();
                assert!(island.wide.at * scale <= picture.width() as f32);
                assert!(island.tall.at * scale <= picture.height() as f32);
            }
            assert!(most > GROWN.0 && most < GROWN.0 * (1.0 + OVERSHOOT));
            let (picture, _) = island.picture.as_ref().unwrap();
            assert_eq!(picture.width() as f32, GROWN.0 * scale);
            assert_eq!(picture.height() as f32, GROWN.1 * scale);
            island.leave();
            let mut least = f32::MAX;
            while !island.settled() {
                island.step(1.0 / 60.0);
                least = least.min(island.wide.at);
            }
            assert!(least >= island.rest.width - 0.5, "no bounce going back");
            assert_eq!(island.picture.as_ref().unwrap().0.width() as f32, small);
        }
    }

    #[test]
    fn turned_to_something_near_it_does_not_shoot_past() {
        let sizes = [24.0, 78.0, 88.0, 106.0, 150.0, 250.0, 320.0, 340.0];
        let (mut worst, mut slowest) = (0.0f32, 0);
        for from in sizes {
            for far in sizes {
                for then in sizes {
                    for frames in 1..25 {
                        let mut wide = Spring::new(from, 0.25);
                        wide.aim(far);
                        (0..frames).for_each(|_| wide.step(1.0 / 60.0));
                        let at = wide.at;
                        wide.aim(then);
                        let mut n = 0;
                        while !wide.settled() {
                            wide.step(1.0 / 60.0);
                            let past = (wide.at - then) * (then - at).signum();
                            worst = worst.max(past / then);
                            n += 1;
                            assert!(n < 60, "it never comes to rest");
                        }
                        slowest = slowest.max(n);
                    }
                }
            }
        }
        println!("at most {:.1} % past, {slowest} frames", 100.0 * worst);
        assert!(worst < OVERSHOOT, "{worst}");
    }

    #[test]
    fn a_pointer_that_comes_and_goes_quickly_never_makes_it_jump() {
        for frames in 1..20 {
            let mut island = island(1.25);
            island.set_song(Some(song(true)));
            tell(&mut island, None, None, free(600.0, 600.0));
            song::tests::said(&mut island);
            let mut last = (island.wide.at, island.tall.at);
            for round in 0..6 {
                if round % 2 == 0 {
                    let (x, y) = at(&island, 0.0, 12.0);
                    island.point_at(x, y);
                    island.stay();
                } else {
                    island.leave();
                }
                for _ in 0..frames {
                    island.step(1.0 / 60.0);
                    let now = (island.wide.at, island.tall.at);
                    // The most it goes in a frame on its way from the one to the other.
                    assert!((now.0 - last.0).abs() < 42.0 && (now.1 - last.1).abs() < 11.0);
                    last = now;
                }
            }
            island.leave();
            assert!(settle(&mut island) < 40);
        }
    }

    #[test]
    fn a_move_that_turns_round_stays_in_its_picture_and_keeps_its_window() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        for frames in 1..12 {
            let (x, y) = at(&island, 0.0, 12.0);
            island.point_at(x, y);
            for _ in 0..frames {
                island.step(1.0 / 60.0);
            }
            let size = |island: &Island| {
                let picture = &island.picture.as_ref().unwrap().0;
                (picture.width(), picture.height())
            };
            let whole = size(&island);
            island.leave();
            while !island.settled() {
                island.step(1.0 / 60.0);
                if !island.settled() {
                    assert_eq!(size(&island), whole);
                }
                assert!(island.wide.at.round() <= size(&island).0 as f32);
                assert!(island.tall.at.round() <= size(&island).1 as f32);
            }
        }
    }

    #[test]
    fn the_song_is_left_to_the_bar_when_only_the_timer_has_room() {
        let island = island(1.5);
        let room = |right: f32| free(600.0, right);
        assert!(island.takes_both("1:00:00", &room(200.0)));
        assert!(!island.takes_both("1:00:00", &room(90.0)));
        // Whenever it says so there is a bubble.
        for right in 0..300 {
            let mut island = self::island(1.5);
            let place = room(right as f32);
            if !island.takes_both("12:34", &place) {
                continue;
            }
            island.set_song(Some(song(true)));
            tell(&mut island, None, Some(("12:34".to_owned(), false)), place);
            assert!(island.rest.bubble, "{right}");
        }
    }

    #[test]
    fn a_move_takes_about_a_quarter_of_a_second() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        let (x, y) = at(&island, 0.0, 12.0);
        island.point_at(x, y);
        island.stay();
        let mut arrived = None;
        let mut frames = 0;
        while !island.settled() {
            island.step(1.0 / 60.0);
            frames += 1;
            if island.wide.at >= GROWN.0 {
                arrived.get_or_insert(frames);
            }
        }
        assert!((10..=18).contains(&arrived.unwrap()), "{arrived:?}");
        assert!(frames <= 34, "{frames}");
    }

    #[test]
    fn the_buttons_are_where_they_are_drawn() {
        let mut island = island(2.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, free(1000.0, 1000.0));
        settle(&mut island);
        point(&mut island, 0.0, 12.0);
        for (action, x, y, _) in island.song_buttons() {
            let x = x - GROWN.0 / 2.0;
            point(&mut island, x, y);
            assert_eq!(island.hovered, Some(action));
            assert_eq!(click(&mut island, x, y), Some(action));
        }
        assert_eq!(click(&mut island, -100.0, 40.0), Some(Action::Player));
        // Pressed on one and let go on another, nothing happens.
        let next = island.song_buttons()[2];
        let (x, y) = at(&island, next.1 - GROWN.0 / 2.0, next.2);
        island.press(x, y);
        let (x, y) = at(&island, -100.0, 40.0);
        assert_eq!(island.release(x, y), None);
        // No two buttons of a pill share a point.
        for kind in [Kind::Song, Kind::Timer] {
            let all = buttons(kind, GROWN_LEAST);
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    assert!((a.1 - b.1).hypot(a.2 - b.2) >= a.3 + b.3);
                }
            }
        }
    }

    #[test]
    fn a_click_on_the_small_song_grows_it_and_does_no_more() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        let (x, y) = at(&island, 0.0, 12.0);
        // As a tap on a touch screen comes: all at once.
        island.point_at(x, y);
        assert_eq!(click(&mut island, 0.0, 12.0), Some(Action::Player));
        assert!(island.keep_open());
        settle(&mut island);
        assert_eq!(island.tall.at, GROWN.1);
    }

    #[test]
    fn a_click_keeps_the_song_open_and_the_next_one_puts_it_away() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        point(&mut island, 0.0, 12.0);
        // The same picture as under the pointer: nothing else opens.
        let before = island.picture.as_ref().unwrap().0.data().to_vec();
        assert!(island.keep_open() && island.kept());
        settle(&mut island);
        assert_eq!(island.picture.as_ref().unwrap().0.data(), before);
        island.leave();
        settle(&mut island);
        assert_eq!(island.tall.at, GROWN.1, "it stays without the pointer");
        // A click elsewhere.
        island.let_close();
        settle(&mut island);
        assert_eq!((island.tall.at, island.kept()), (TALL, false));
        // And one on it: small until the pointer has left.
        point(&mut island, 0.0, 12.0);
        assert!(island.keep_open());
        assert!(!island.keep_open());
        settle(&mut island);
        assert_eq!(island.tall.at, TALL);
        // Kept open, it goes when the song does, and what comes after it is small.
        island.leave();
        point(&mut island, 0.0, 12.0);
        assert!(island.keep_open());
        island.leave();
        island.set_song(None);
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert_eq!((island.tall.at, island.kept()), (TALL, false));
        assert_eq!(shown(&island).0, Some(Kind::Timer));
    }

    #[test]
    fn a_download_shows_how_far_it_is_beside_the_song_or_alone() {
        let task = |done| {
            Some(Task {
                name: "Google Chrome".into(),
                icon: None,
                done,
                state: crate::badges::State::Normal,
            })
        };
        let mut island = island(1.0);
        island.set_task(task(40));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Task), None));
        let small = island.picture.as_ref().unwrap().0.clone();
        // Further on, only the ring is another.
        island.set_task(task(41));
        tell(&mut island, None, None, open());
        assert!(island.settled());
        assert_ne!(island.picture.as_ref().unwrap().0.data(), small.data());
        point(&mut island, 0.0, 12.0);
        assert_eq!(click(&mut island, 0.0, 40.0), Some(Action::ShowTask));
        island.leave();
        settle(&mut island);
        // A song has the pill, and the download the bubble.
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Song), Some(Kind::Task)));
        island.set_song(None);
        island.set_task(None);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(shown(&island), (None, None));
    }

    #[test]
    fn the_bubble_grows_to_what_it_shows() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        let bubble = island.rest.width / 2.0 + GAP + TALL / 2.0;
        point(&mut island, bubble, 12.0);
        assert_eq!(island.main.as_ref().unwrap().kind(), Kind::Song);
        assert_eq!(island.tall.at, GROWN.1);
        assert_eq!(shown(&island).1, None, "no bubble beside a grown pill");
        island.leave();
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Timer), Some(Kind::Song)));
    }

    #[test]
    fn a_click_opens_what_the_pointer_would_the_bubble_too() {
        let small = || {
            let mut island = island(1.25);
            island.set_song(Some(song(true)));
            tell(&mut island, None, minute(), free(600.0, 600.0));
            settle(&mut island);
            island
        };
        let mut hovered = small();
        let bubble = hovered.rest.width / 2.0 + GAP + TALL / 2.0;
        point(&mut hovered, bubble, 12.0);
        // Before the pointer has been there long enough for it to grow.
        let mut clicked = small();
        let (x, y) = at(&clicked, bubble, 12.0);
        clicked.point_at(x, y);
        assert_eq!(click(&mut clicked, bubble, 12.0), Some(Action::Player));
        assert!(clicked.keep_open());
        settle(&mut clicked);
        let picture = |island: &Island| island.picture.as_ref().unwrap().0.data().to_vec();
        assert!(picture(&hovered) == picture(&clicked));
        // The pill itself still opens the timer's menu.
        assert_eq!(click(&mut small(), 0.0, 12.0), Some(Action::TimerMenu));
        // Clicked while it's still growing, it goes on to the same.
        let mut growing = small();
        let (x, y) = at(&growing, bubble, 12.0);
        growing.point_at(x, y);
        growing.stay();
        (0..5).for_each(|_| growing.step(1.0 / 60.0));
        let before = growing.wide.at;
        assert_eq!(click(&mut growing, bubble, 12.0), Some(Action::Player));
        assert!(growing.keep_open() && growing.wide.at == before);
        settle(&mut growing);
        assert!(picture(&growing) == picture(&hovered));
    }

    #[test]
    fn after_a_click_it_stays_small_until_the_pointer_has_left() {
        let mut island = island(1.0);
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        point(&mut island, 0.0, 12.0);
        assert_eq!(click(&mut island, 0.0, 70.0), Some(Action::TimerMenu));
        island.shrink(true);
        assert!(island.settled(), "small before the menu opens");
        assert_eq!(island.tall.at, TALL);
        point(&mut island, 0.0, 12.0);
        assert_eq!(island.tall.at, TALL);
        island.leave();
        point(&mut island, 0.0, 12.0);
        assert_eq!(island.tall.at, TIMER_HIGH);
    }

    #[test]
    fn a_running_timer_draws_once_a_second_without_moving() {
        let mut island = island(1.0);
        tell(&mut island, None, Some(("4:59".to_owned(), false)), open());
        settle(&mut island);
        let before = island.picture.as_ref().unwrap().0.data().to_vec();
        // The four looks a second that say the same draw nothing.
        island.picture.as_mut().unwrap().0.fill(Color::TRANSPARENT);
        tell(&mut island, None, Some(("4:59".to_owned(), false)), open());
        let same = &island.picture.as_ref().unwrap().0;
        assert!(same.data().iter().all(|&byte| byte == 0));
        tell(&mut island, None, Some(("4:58".to_owned(), false)), open());
        assert!(island.settled(), "new digits don't move the pill");
        let after = island.picture.as_ref().unwrap().0.data();
        assert_eq!(after.len(), before.len());
        assert!(after != before);
        // Beside something else its time isn't shown, so nothing is drawn at all.
        let waits = Some(call("", true));
        tell(
            &mut island,
            waits.clone(),
            Some(("4:57".to_owned(), false)),
            open(),
        );
        settle(&mut island);
        island.picture.as_mut().unwrap().0.fill(Color::TRANSPARENT);
        tell(&mut island, waits, Some(("4:56".to_owned(), false)), open());
        let same = &island.picture.as_ref().unwrap().0;
        assert!(same.data().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn turned_off_it_goes_and_stays_away() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        island.set_on(false);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert!(island.told().is_none() && !island.visible);
        // Nor does anything that comes later bring it back.
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        assert!(island.settled() && !island.visible);
    }

    #[test]
    fn beside_the_pill_and_round_its_corners_clicks_go_through() {
        let mut island = island(2.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, minute(), free(1000.0, 1000.0));
        settle(&mut island);
        let (picture, _) = island.picture.as_ref().unwrap();
        let alpha = |x: u32, y: u32| picture.pixel(x, y).unwrap().alpha();
        assert_eq!(alpha(0, 0), 0);
        let gap = ((island.rest.width + GAP / 2.0) * 2.0) as u32;
        assert_eq!(alpha(gap, 24), 0, "between the pill and the bubble");
        assert_eq!(alpha(20, 24), 255);
    }

    #[test]
    fn a_songs_sound_mark_takes_its_pictures_colour() {
        let (r, g, b) = tint(Some(&cover()));
        assert!(r > g && r > b && r == 255);
        assert_eq!(tint(None), (255, 255, 255));
        let mut grey = Pixmap::new(16, 16).unwrap();
        grey.fill(Color::from_rgba8(90, 90, 90, 255));
        assert_eq!(tint(Some(&grey)), (255, 255, 255));
    }

    /// Draws each state at rest and grown, over a dark menu bar and a light one.
    #[test]
    #[ignore = "writes island-<state>.png"]
    fn preview_states() {
        let icon = |colour: Color, mark: Color| {
            let mut small = Pixmap::new(96, 96).unwrap();
            fill_rounded(&mut small, 0.0, 0.0, 96.0, 96.0, 22.0, colour);
            circle(&mut small, 48.0, 48.0, 26.0, mark);
            Some(Rc::new(Icon {
                small: Some(small),
                large: None,
            }))
        };
        let purple = Color::from_rgba8(94, 92, 230, 255);
        let app = Call {
            icon: icon(purple, Color::WHITE),
            ..call("Slack", false)
        };
        let blue = Color::from_rgba8(10, 132, 255, 255);
        let yellow = Color::from_rgba8(255, 214, 10, 255);
        let prompt = Call {
            icon: icon(blue, yellow),
            ..call("Windows", true)
        };
        let long = NowPlaying {
            title: "The Night Will Always Win (Live at the Roundhouse)".to_owned(),
            artist: "Manchester Orchestra".to_owned(),
            ..song(true)
        };
        let bare = NowPlaying {
            art: None,
            ..song(false)
        };
        let paused = || Some(("12:04".to_owned(), true));
        type State = (
            &'static str,
            Option<NowPlaying>,
            Option<Call>,
            Option<(String, bool)>,
        );
        let states: [State; 10] = [
            ("download", None, None, None),
            ("download-and-music", Some(song(true)), None, None),
            ("playing", Some(song(true)), None, None),
            ("playing-long-title", Some(long), None, None),
            ("paused-no-picture", Some(bare), None, None),
            ("timer", None, None, Some(("4:59".to_owned(), false))),
            ("timer-paused", None, None, paused()),
            ("app-needs-you", None, Some(app), None),
            ("permission", None, Some(prompt), None),
            ("timer-and-music", Some(song(true)), None, minute()),
        ];
        for (s, size) in [(1.0, "-at-100"), (2.0, "")] {
            for (name, now, call, timer) in states.clone() {
                let (width, height) = ((460.0 * s) as u32, (260.0 * s) as u32);
                let mut sheet = Pixmap::new(width, height).unwrap();
                for (row, dark) in [true, false].into_iter().enumerate() {
                    let top = row as f32 * 130.0 * s;
                    let (wall, bar) = if dark {
                        ((52, 62, 92), [22, 22, 26, 238])
                    } else {
                        ((150, 178, 214), [246, 246, 248, 240])
                    };
                    let w = width as f32;
                    fill_rounded(&mut sheet, 0.0, top, w, 130.0 * s, 0.0, colour(wall, 1.0));
                    let bar = Color::from_rgba8(bar[0], bar[1], bar[2], bar[3]);
                    fill_rounded(&mut sheet, 0.0, top, w, 28.0 * s, 0.0, bar);
                    // At rest at the left, grown at the right of the row's middle.
                    for (grown, middle) in [(false, 44.0), (true, 285.0)] {
                        let mut island = island(s);
                        island.set_song(now.clone().map(|now| NowPlaying {
                            playing: true,
                            ..now
                        }));
                        island.set_song(now.clone());
                        island.set_task(name.starts_with("download").then(|| Task {
                            name: "Google Chrome".to_owned(),
                            icon: icon(yellow, blue),
                            done: 43,
                            state: crate::badges::State::Normal,
                        }));
                        tell(&mut island, call.clone(), timer.clone(), free(900.0, 900.0));
                        settle(&mut island);
                        if !grown && island.rest.width > 110.0 {
                            // Too wide to stand beside the grown one.
                            let half = island.rest.width / 2.0 * s;
                            let (picture, middle) = island.render().unwrap();
                            let x = 16.0 * s + half - middle as f32;
                            blit(&mut sheet, &picture, x, top + 100.0 * s, 1.0);
                            continue;
                        }
                        if grown {
                            point(&mut island, 0.0, 12.0);
                        }
                        let (picture, from) = island.render().unwrap();
                        let x = middle * s - from as f32;
                        blit(&mut sheet, &picture, x, top + TOP * s, 1.0);
                    }
                }
                sheet.save_png(format!("island-{name}{size}.png")).unwrap();
            }
        }
    }

    /// Draws every third frame of a song's pill growing and shrinking, and of a timer that
    /// gives way to a permission prompt.
    #[test]
    #[ignore = "writes island-moves.png"]
    fn preview_moves() {
        let s = 1.5;
        let mut frames: Vec<(Pixmap, i32)> = Vec::new();
        let mut film = |island: &mut Island| {
            let mut n = 0;
            while !island.settled() {
                island.step(1.0 / 60.0);
                if n % 3 == 0 {
                    frames.extend(island.render());
                }
                n += 1;
            }
        };
        let mut island = island(s);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, free(900.0, 900.0));
        film(&mut island);
        let (x, y) = at(&island, 0.0, 12.0);
        island.point_at(x, y);
        film(&mut island);
        island.leave();
        film(&mut island);
        tell(&mut island, None, minute(), free(900.0, 900.0));
        film(&mut island);
        tell(
            &mut island,
            Some(call("", true)),
            minute(),
            free(900.0, 900.0),
        );
        film(&mut island);
        let (wide, high) = (380.0 * s, 94.0 * s);
        let columns = 5;
        let rows = frames.len().div_ceil(columns);
        let size = (wide as u32 * columns as u32, high as u32 * rows as u32);
        let mut sheet = Pixmap::new(size.0, size.1).unwrap();
        sheet.fill(Color::from_rgba8(150, 178, 214, 255));
        for (i, (picture, middle)) in frames.iter().enumerate() {
            let (column, row) = ((i % columns) as f32, (i / columns) as f32);
            let x = column * wide.floor() + wide / 2.0 - *middle as f32;
            blit(&mut sheet, picture, x, row * high.floor() + 4.0, 1.0);
        }
        sheet.save_png("island-moves.png").unwrap();
    }
}
