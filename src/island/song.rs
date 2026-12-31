//! What the island shows for a song or a video.
//!
//! At rest its picture is at the left and bars that move at the right. As it starts the pill
//! widens for a few seconds and says what it is. Under the pointer there's more: how far along
//! it is, and the buttons its app offers.
//!
//! The bars move to nothing in particular: nobody listens to what plays. A timer moves them,
//! `BEAT_MS` apart, and only their own few pixels are drawn and shown again. It runs only
//! while something plays and the bars can be seen, never over a full-screen app, while the PC
//! is locked, its screen off or its battery saver on, nor with Windows' animations turned off.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tiny_skia::{PathBuilder, Pixmap};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows::Win32::System::SystemServices::{
    GUID_POWER_SAVING_STATUS, GUID_SESSION_DISPLAY_STATUS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE, SPI_GETCLIENTAREAANIMATION,
    SystemParametersInfoW, WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::{BOOL, GUID};

use super::{
    ART_INSET, Action, COVER, COVER_INSET, Content, GROWN, Island, Kind, LIFT, Pill, Rest, SECOND,
    SMALL_TEXT, Song, TALL, TEXT, TITLE_TEXT, WHITE, between, buttons, colour, draw_transport,
    round_line, triangle,
};
use crate::media::{self, Command, NowPlaying, Offers, Timeline};
use crate::render::{Canvas, blit, fill_rounded, paint, tinted};
use crate::text;

/// Looks for a click elsewhere while a click keeps the song open.
pub const KEPT_TIMER: usize = 8;
/// The island's timer, and how often it moves the bars: eight times a second, which is eight
/// ticks of Windows' clock apart.
pub const BEAT_TIMER: usize = 7;
const BEAT_MS: u32 = 125;
/// How often the time gone moves on while the bars stand still.
const SECOND_MS: u32 = 1000;
/// How long what has just started is said in full.
const SAYS: Duration = Duration::from_secs(3);
/// How wide the pill is while a song plays and while it's paused, and the least it says
/// anything but its picture in.
const PLAYS: f32 = 88.0;
const PAUSED: f32 = 78.0;
const LEAST: f32 = 58.0;
/// The widest it gets to say what started, and the least that's worth it.
const SAID_MOST: f32 = 320.0;
const SAID_LEAST: f32 = 110.0;
/// Where the words start then, and how much there is right of them.
const WORDS: f32 = ART_INSET + super::ART + 6.0;
const AFTER_WORDS: f32 = SOUND_INSET + SOUND_WIDE + 8.0;
/// The gap between the title and the artist.
const BETWEEN: f32 = 7.0;
/// How long the bars take to rise or fall as it's played or paused.
const SWELL_SECONDS: f32 = 0.3;
/// The bars: how many, how wide each is and the gap between them, and the highest they get.
const BARS: usize = 5;
const BAR: f32 = 2.0;
const BAR_GAP: f32 = 1.4;
const HIGHEST: f32 = 13.0;
const SOUND_WIDE: f32 = 18.0;
/// How far the bars stand from the pill's right end, at rest and grown, and how much bigger
/// they are grown.
const SOUND_INSET: f32 = 9.0;
const SOUND_INSET_GROWN: f32 = 22.0;
const SOUND_GROWS: f32 = 1.35;
/// How tall the pill grows with a progress line, and the middles of the line and the buttons.
const TALL_WITH_LINE: f32 = 138.0;
const LINE: f32 = 85.0;
const BUTTONS: f32 = 116.0;
/// How far apart the buttons are.
const BUTTON_STEP: f32 = 46.0;
/// How far from the pill's sides the times stand, and their size.
const SIDE: f32 = 19.0;
const TIME_TEXT: f32 = 11.0;
/// The line's thickness, and the radius of the knob on it.
const THICK: f32 = 5.0;
const KNOB: f32 = 5.5;
const KNOB_WIDE: f32 = 9.0;
/// Longer than this it's a broadcast without an end, and has no line.
const LONGEST: f64 = 24.0 * 3600.0;
/// How far a skip goes, in seconds.
const SKIP: f64 = 10.0;

/// Sites that give Windows only their name, or not even a picture, each with its colour.
const SITES: [(&str, (u8, u8, u8)); 28] = [
    ("Netflix", (229, 9, 20)),
    ("YouTube", (255, 0, 0)),
    ("YouTube Music", (255, 0, 51)),
    ("Spotify", (30, 215, 96)),
    ("SoundCloud", (255, 85, 0)),
    ("Twitch", (145, 70, 255)),
    ("Prime Video", (0, 120, 220)),
    ("Disney+", (17, 60, 207)),
    ("Hulu", (28, 231, 131)),
    ("HBO Max", (92, 60, 230)),
    ("Max", (0, 60, 240)),
    ("Apple Music", (250, 36, 60)),
    ("Apple TV", (90, 90, 96)),
    ("Crunchyroll", (244, 117, 33)),
    ("Paramount+", (0, 100, 255)),
    ("Peacock", (250, 200, 20)),
    ("Plex", (229, 160, 13)),
    ("Tubi", (120, 40, 230)),
    ("Vimeo", (26, 183, 234)),
    ("TikTok", (254, 44, 85)),
    ("Instagram", (225, 48, 108)),
    ("Facebook", (24, 119, 242)),
    ("Reddit", (255, 69, 0)),
    ("X", (90, 90, 96)),
    ("Pandora", (54, 104, 255)),
    ("Deezer", (162, 56, 255)),
    ("Tidal", (70, 80, 96)),
    ("Bandcamp", (29, 160, 195)),
];

/// Parts of the app IDs of browsers, in small letters. Firefox's is a number.
const BROWSERS: [&str; 10] = [
    "chrome",
    "msedge",
    "microsoftedge",
    "firefox",
    "308046b0af4a39cb",
    "brave",
    "opera",
    "vivaldi",
    "thebrowsercompany",
    "chromium",
];

type Site = (&'static str, (u8, u8, u8));

/// The site `now` plays on, if a browser plays it and says so: by a title that's only the site's
/// name or ends in it, as a page's does, or by an artist that's the site.
fn site(now: &NowPlaying) -> Option<Site> {
    let app = now.app.to_lowercase();
    if !BROWSERS.iter().any(|browser| app.contains(browser)) {
        return None;
    }
    let title = now.title.trim().to_lowercase();
    let artist = now.artist.trim().to_lowercase();
    let host = artist.trim_start_matches("www.");
    let host = host.split_once('.').map_or(host, |(name, _)| name);
    SITES.into_iter().find(|(name, _)| {
        let name = name.to_lowercase();
        let ends = title.strip_suffix(name.as_str()).is_some_and(|before| {
            let mark = before.trim_end().chars().next_back();
            before.is_empty()
                || before.ends_with(' ') && mark.is_some_and(|c| "-|\u{2013}\u{2014}".contains(c))
        });
        ends || host == name || !host.is_empty() && host == name.replace([' ', '+'], "")
    })
}

/// Whether the island has a sign of its own for `now`, and needs no icon of its app.
pub fn has_sign(now: &NowPlaying) -> bool {
    site(now).is_some()
}

/// A tile in the colour of `site` with its first letter, as big as a song's picture.
fn sign(site: Site) -> Option<Pixmap> {
    const SIDE: f32 = 128.0;
    const LETTER: f32 = 84.0;
    let (name, (r, g, b)) = site;
    let mut tile = Pixmap::new(SIDE as u32, SIDE as u32)?;
    // A little lighter at the top than at the bottom, as app icons are.
    for (y, row) in (tile.pixels_mut().chunks_exact_mut(SIDE as usize)).enumerate() {
        let light = 1.08 - 0.22 * y as f32 / SIDE;
        let shade = |c: u8| (f32::from(c) * light).round().min(255.0) as u8;
        row.fill(tiny_skia::ColorU8::from_rgba(shade(r), shade(g), shade(b), 255).premultiply());
    }
    let letter: String = name.chars().take(1).collect();
    let style = text::Style {
        size: LETTER,
        bold: true,
    };
    let (words, used) = crate::theme::in_look(true, || text::render(&letter, &style, SIDE as u32))?;
    // White, or black where white would be lost.
    let light = 0.3 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b);
    let ink = if light > 150.0 { 20 } else { 255 };
    let (x, y) = (
        (SIDE - used as f32) / 2.0,
        SIDE / 2.0 - words.height() as f32 * (0.5 + LIFT / 1.45),
    );
    blit(&mut tile, &tinted(&words, (ink, ink, ink)), x, y, 1.0);
    Some(tile)
}

/// What keeps the bars from moving, as Windows last said.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Calm {
    locked: bool,
    screen_off: bool,
    /// Windows has two of these: the battery saver, and since 2024 the energy saver.
    saver: [bool; 2],
    no_animations: bool,
}

impl Calm {
    /// Nobody can see the screen: nothing at all is to run.
    fn away(self) -> bool {
        self.locked || self.screen_off
    }

    /// The bars are to stand still.
    fn still(self) -> bool {
        self.away() || self.saver[0] || self.saver[1] || self.no_animations
    }
}

thread_local! {
    static CALM: Cell<Calm> = const { Cell::new(Calm {
        locked: false,
        screen_off: false,
        saver: [false; 2],
        no_animations: false,
    }) };
}

/// The setting Windows tells its energy saver by, 0 for off (GUID_ENERGY_SAVER_STATUS).
const ENERGY_SAVER: GUID = GUID::from_u128(0x550e8400_e29b_41d4_a716_446655440000);

windows::core::link!("wtsapi32.dll" "system" fn WTSRegisterSessionNotification(window: HWND, flags: u32) -> BOOL);

/// Has Windows tell `window`, the island's, when the screen goes off, the PC is locked or its
/// battery saver comes on. It says how each is now straight away, so nothing is asked again.
pub fn listen(window: HWND) {
    for setting in [
        GUID_SESSION_DISPLAY_STATUS,
        GUID_POWER_SAVING_STATUS,
        ENERGY_SAVER,
    ] {
        let window = HANDLE(window.0);
        let _ = unsafe {
            RegisterPowerSettingNotification(window, &setting, DEVICE_NOTIFY_WINDOW_HANDLE)
        };
    }
    // Only about the session this runs in.
    let _ = unsafe { WTSRegisterSessionNotification(window, 0) };
    let mut calm = CALM.get();
    calm.no_animations = !animations();
    CALM.set(calm);
}

/// Nothing is to move that doesn't have to: Windows' animations are off, the battery saver is
/// on, or nobody can see the screen.
pub fn still() -> bool {
    CALM.get().still()
}

/// Windows' own animations are on: Settings, Accessibility, Visual effects.
fn animations() -> bool {
    let mut on = BOOL(1);
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            Default::default(),
        )
    };
    on.as_bool()
}

/// Takes in a message to the island's window that says something about the screen, the lock, the
/// battery or the animations. Returns whether that changed anything.
pub fn hears(message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    let before = CALM.get();
    let mut calm = before;
    match message {
        WM_POWERBROADCAST if wparam.0 as u32 == PBT_POWERSETTINGCHANGE && lparam.0 != 0 => {
            let told = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
            // Each is a number of four bytes, whose first says enough.
            let on = told.Data[0] != 0;
            match told.PowerSetting {
                GUID_SESSION_DISPLAY_STATUS => calm.screen_off = !on,
                GUID_POWER_SAVING_STATUS => calm.saver[0] = on,
                ENERGY_SAVER => calm.saver[1] = on,
                _ => {}
            }
        }
        WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
            WTS_SESSION_LOCK => calm.locked = true,
            WTS_SESSION_UNLOCK => calm.locked = false,
            _ => {}
        },
        WM_SETTINGCHANGE => calm.no_animations = !animations(),
        _ => {}
    }
    CALM.set(calm);
    if before.away() && !calm.away() {
        media::look_again();
    }
    calm != before
}

/// What the island keeps for the song it shows.
pub(super) struct Play {
    /// Says how far along it is and what its app offers.
    source: fn() -> (Option<Timeline>, Offers),
    timeline: Option<Timeline>,
    offers: Offers,
    /// How far along the line it's being dragged, 0 to 1.
    dragging: Option<f32>,
    /// It plays, and how far the bars have risen for that, 0 to 1.
    playing: bool,
    swell: f32,
    /// How long the bars have moved, in seconds, and when they last did.
    beat: f32,
    beat_at: Option<Instant>,
    /// When what started began to be said, while it is, its title, and how wide the pill was
    /// for that.
    said_at: Option<Instant>,
    said_title: String,
    said: f32,
    /// The time gone that was last drawn.
    second: i64,
    /// The sign last drawn, by its site's name.
    sign: Option<(&'static str, Arc<Pixmap>)>,
    /// What the timer runs at.
    pace: Option<u32>,
}

impl Play {
    pub(super) fn new() -> Self {
        Self {
            source: media::progress,
            timeline: None,
            offers: Offers::default(),
            dragging: None,
            playing: false,
            swell: 0.0,
            beat: 0.0,
            beat_at: None,
            said_at: None,
            said_title: String::new(),
            said: 0.0,
            second: 0,
            sign: None,
            pace: None,
        }
    }

    /// How far the bars are to have risen.
    fn aim(&self) -> f32 {
        if self.playing { 1.0 } else { 0.0 }
    }

    pub(super) fn settled(&self) -> bool {
        self.swell == self.aim()
    }

    pub(super) fn land(&mut self) {
        self.swell = self.aim();
    }

    pub(super) fn step(&mut self, elapsed: f32) {
        let by = elapsed / SWELL_SECONDS;
        self.swell += (self.aim() - self.swell).clamp(-by, by);
        self.beat += if self.playing { elapsed } else { 0.0 };
        self.beat_at = None;
    }

    /// How far the bars have risen as it looks: slow at both ends.
    fn risen(&self) -> f32 {
        self.swell * self.swell * (3.0 - 2.0 * self.swell)
    }

    /// `now` with a picture whatever its app gives: its own, its site's sign or its app's icon.
    fn dressed(&mut self, mut now: NowPlaying) -> NowPlaying {
        if now.art.is_none() {
            now.art = match site(&now) {
                Some(site) => {
                    if self.sign.as_ref().is_none_or(|(name, _)| *name != site.0) {
                        self.sign = sign(site).map(|tile| (site.0, Arc::new(tile)));
                    }
                    self.sign.as_ref().map(|(_, tile)| tile.clone())
                }
                None => media::app_icon(&now.app),
            };
        }
        now
    }
}

/// How high bar `bar` stands `at` seconds in, as a share of the highest: a beat about twice a
/// second that falls away, over waves that never line up.
fn level(bar: usize, at: f32) -> f32 {
    const LIVELY: [f32; BARS] = [0.55, 0.9, 0.7, 1.0, 0.6];
    let i = bar as f32;
    let slow = (at * (4.3 + 0.9 * i) + 1.7 * i).sin();
    let quick = (at * (9.1 - 0.8 * i) + 2.9 * i).sin();
    let beat = (1.0 - (at * 1.9 + 0.06 * i).fract()).powi(2);
    let level = 0.4 + 0.27 * slow + 0.2 * quick + 0.42 * beat;
    (level * (0.4 + 0.6 * LIVELY[bar])).clamp(0.18, 1.0)
}

/// Where the bars stand, in pixels: the first one's left edge, how wide each is and the gap, on
/// whole pixels as they're too thin to blur, their middle and the highest they get.
#[derive(Clone, Copy, Debug)]
struct Sound {
    left: f32,
    wide: f32,
    gap: f32,
    middle: f32,
    high: f32,
}

impl Sound {
    /// Bars that end at `right`, `s` pixels to the unit.
    fn at(right: f32, middle: f32, s: f32) -> Self {
        let (wide, gap) = ((BAR * s).round().max(1.0), (BAR_GAP * s).round().max(1.0));
        let across = BARS as f32 * (wide + gap) - gap;
        Self {
            left: right.round() - across,
            wide,
            gap,
            middle,
            high: HIGHEST * s,
        }
    }

    /// The pixels the bars can be on.
    fn area(&self) -> RECT {
        let half = self.high / 2.0 + 1.0;
        RECT {
            left: self.left as i32,
            top: (self.middle - half).floor() as i32,
            right: (self.left + BARS as f32 * (self.wide + self.gap) - self.gap).ceil() as i32,
            bottom: (self.middle + half).ceil() as i32,
        }
    }

    /// Draws the bars in `tint`, risen as far as `risen`. Fallen they turn into a pause mark.
    fn draw(&self, canvas: &mut Pixmap, beat: f32, risen: f32, tint: (u8, u8, u8)) {
        let shown = (1.8 * risen).min(1.0);
        if shown > 0.0 {
            for bar in 0..BARS {
                let high = between(self.wide, self.high * level(bar, beat), risen).max(self.wide);
                let left = self.left + bar as f32 * (self.wide + self.gap);
                fill_bar(canvas, left, self.middle, self.wide, high, tint, shown);
            }
        }
        if shown < 1.0 {
            // Two thicker bars in the middle of where the others were, a little smaller as
            // they come and go.
            let size = self.high * between(0.72, 0.5, shown);
            let wide = (1.4 * self.wide).round();
            let across = 3.0 * wide;
            let left = self.left + ((BARS as f32 * (self.wide + self.gap) - across) / 2.0).round();
            for left in [left, left + 2.0 * wide] {
                let top = self.middle - size / 2.0;
                let ink = colour(tint, 0.8 * (1.0 - shown));
                fill_rounded(canvas, left, top, wide, size, 0.3 * wide, ink);
            }
        }
    }
}

/// Draws a bar with round ends, `wide` whole pixels from `left` on and `high` round `middle`.
/// A pixel at a time: it has a few dozen, and it's drawn many times a second.
fn fill_bar(
    canvas: &mut Pixmap,
    left: f32,
    middle: f32,
    wide: f32,
    high: f32,
    (r, g, b): (u8, u8, u8),
    opacity: f32,
) {
    let (across, down) = (canvas.width() as i32, canvas.height() as i32);
    let round = wide / 2.0;
    // From the middle to where an end's roundness starts.
    let straight = (high / 2.0 - round).max(0.0);
    let from = (middle - high / 2.0).floor() as i32;
    let to = (middle + high / 2.0).ceil() as i32;
    let ink = [r, g, b, 255].map(f32::from);
    let data = canvas.data_mut();
    for y in from.max(0)..to.min(down) {
        let past = ((y as f32 + 0.5 - middle).abs() - straight).max(0.0);
        for i in 0..wide as i32 {
            let x = left as i32 + i;
            if !(0..across).contains(&x) {
                continue;
            }
            let off = i as f32 + 0.5 - round;
            let covered = (round + 0.5 - off.hypot(past)).clamp(0.0, 1.0) * opacity;
            let at = (y * across + x) as usize * 4;
            for (under, ink) in data[at..at + 4].iter_mut().zip(ink) {
                let mixed = f32::from(*under) * (1.0 - covered) + ink * covered;
                *under = (mixed + 0.5) as u8;
            }
        }
    }
}

/// A circle that turns back, or on, by the seconds that stand in it.
fn draw_skip(canvas: &mut Pixmap, cx: f32, cy: f32, s: f32, back: bool) {
    let way = if back { -1.0 } else { 1.0 };
    let r = 8.4 * s;
    let mut path = PathBuilder::new();
    // From right of the top all the way round to the top, where its point is.
    const STEPS: usize = 40;
    for i in 0..=STEPS {
        let turn = (-38.0 + 308.0 * i as f32 / STEPS as f32).to_radians();
        let (x, y) = (cx + way * r * turn.cos(), cy + r * turn.sin());
        if i == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    if let Some(path) = path.finish() {
        canvas.stroke_shape(&path, &paint(WHITE), &round_line(1.7 * s));
    }
    let (from, tip) = (cx - way * 0.4 * s, cx + way * 4.8 * s);
    triangle(canvas, from, tip, cy - r, 3.4 * s, 0.7 * s, WHITE);
}

/// How much of `most` a title and an artist on one line get, that would like to be this wide.
/// A long title leaves the artist some room, but not so little that it says nothing.
fn share_out(title: f32, artist: f32, most: f32) -> (f32, f32) {
    if artist <= 0.0 {
        return (title.min(most), 0.0);
    }
    let left = artist.min(most - BETWEEN - title.min(0.6 * most));
    if left < artist && left < 28.0 {
        return (title.min(most), 0.0);
    }
    (title.min(most - BETWEEN - left), left)
}

impl Island {
    /// Reads afresh how far along the song is and what its app offers.
    pub fn look(&mut self) {
        let (timeline, offers) = (self.play.source)();
        let timeline = timeline.filter(|timeline| timeline.length < LONGEST);
        // Between two songs an app may say nothing for a moment: the open pill keeps its line
        // then, rather than change its shape under the pointer.
        if timeline.is_some() || !self.growing() {
            self.play.timeline = timeline;
        }
        self.play.offers = offers;
    }

    /// Takes in what's about to become the song: gives it a picture, and has it said in full if
    /// it's another than before, or the island `was_away`.
    pub(super) fn meet(&mut self, now: NowPlaying, was_away: bool) -> NowPlaying {
        let now = self.play.dressed(now);
        self.look();
        if now.playing && (was_away || now.title != self.play.said_title) {
            self.play.said_title.clone_from(&now.title);
            if !CALM.get().away() {
                self.play.said_at = Some(Instant::now());
            }
        }
        now
    }

    /// How wide the pill would like to be at rest for `song`, and the least it can do with.
    pub(super) fn song_wants(&self, song: &Song) -> (f32, f32) {
        let small = if song.now.playing { PLAYS } else { PAUSED };
        let (left, right) = self.room(&self.place);
        if !self.says() || 2.0 * left.min(right) < SAID_LEAST {
            return (small, LEAST);
        }
        let (title, artist) = self.words_wide(song);
        let words = title + if artist > 0.0 { BETWEEN + artist } else { 0.0 };
        let wide = (WORDS + words + AFTER_WORDS).clamp(small, SAID_MOST);
        (wide.ceil(), LEAST)
    }

    /// What has just started is being said.
    fn says(&self) -> bool {
        self.play.said_at.is_some_and(|at| at.elapsed() < SAYS)
    }

    /// A notice takes the song's place. Its title has been read by then: said again for what's
    /// left of its time, it would only twitch.
    pub(super) fn song_yields(&mut self) {
        if matches!(self.main, Some(Content::Song(_))) {
            self.play.said_at = None;
        }
    }

    /// The pill is about to show `main`: a song that began behind a notice says its title now.
    pub(super) fn song_follows(&mut self, main: Option<&Content>) {
        let follows =
            matches!(main, Some(Content::Song(_))) && matches!(self.main, Some(Content::Notice(_)));
        if follows && self.play.said_at.is_some() {
            self.play.said_at = Some(Instant::now());
        }
    }

    /// How wide the title and the artist are.
    fn words_wide(&self, song: &Song) -> (f32, f32) {
        let wide = |text: &str, size, bold| {
            let words = self.words(text, size, bold, 600.0);
            words.map_or(0.0, |words| words.1 / self.scale)
        };
        (
            wide(&song.now.title, TEXT, true),
            wide(&song.now.artist, SMALL_TEXT, false),
        )
    }

    /// The pill is about to show `main`, `rest` at rest: a song's bars rise or fall, and its
    /// picture fades over from the last one's.
    pub(super) fn song_comes(&mut self, main: &Content, rest: Rest) {
        let Content::Song(song) = main else {
            return;
        };
        self.play.playing = song.now.playing;
        if self.says() {
            self.play.said = rest.width;
        }
        let art = |song: &Song| song.now.art.as_ref().map(Arc::as_ptr);
        if let Some(Content::Song(old)) = &self.main
            && self.seen.at > 0.0
            && art(old) != art(song)
        {
            self.leaving = self.main.clone();
            self.turn = 0.0;
        }
    }

    /// One song's picture is fading into another's.
    pub(super) fn changes_song(&self) -> bool {
        matches!(
            (&self.leaving, &self.main),
            (Some(Content::Song(_)), Some(Content::Song(_)))
        )
    }

    /// The island has gone: nothing of the song is under way any more.
    pub(super) fn song_gone(&mut self) {
        (self.play.playing, self.play.swell) = (false, 0.0);
        (self.play.said_at, self.play.said) = (None, 0.0);
        self.play.dragging = None;
        self.keep_pace();
    }

    /// The pointer has left the song it was over: what started has been seen by then.
    pub(super) fn song_seen(&mut self) {
        if self.over == Some(Kind::Song) {
            (self.play.said_at, self.play.said) = (None, 0.0);
        }
    }

    /// The pill has come to rest: words that faded as it drew back are done with.
    pub(super) fn song_rests(&mut self) {
        if self.play.said_at.is_none() {
            self.play.said = 0.0;
        }
    }

    /// The app has only now said how far along the song is: the open pill has to make room for
    /// the line.
    pub(super) fn song_reshapes(&self) -> bool {
        self.growing()
            && matches!(self.main, Some(Content::Song(_)))
            && self.high != self.song_high()
    }

    /// How tall the pill grows for a song.
    pub(super) fn song_high(&self) -> f32 {
        if self.play.timeline.is_some() {
            TALL_WITH_LINE
        } else {
            GROWN.1
        }
    }

    /// The buttons of a song's pill once it has grown: skipping to another song where the app
    /// offers that, or else on and back in this one if it lets the place be set.
    pub(super) fn song_buttons(&self) -> Vec<(Action, f32, f32, f32)> {
        let Offers {
            previous,
            next,
            play_pause,
        } = self.play.offers;
        let seeks = self.play.timeline.is_some_and(|timeline| timeline.can_seek);
        let side = |command, offered: bool, by| {
            let skip = seeks.then_some(Action::Skip(by));
            offered.then_some(Action::Media(command)).or(skip)
        };
        let play = play_pause.then_some(Action::Media(Command::PlayPause));
        let row = [
            side(Command::Previous, previous, -SKIP),
            play,
            side(Command::Next, next, SKIP),
        ];
        if self.play.timeline.is_some() {
            let middle = self.grown / 2.0;
            let places = [middle - BUTTON_STEP, middle, middle + BUTTON_STEP];
            let row = row.into_iter().zip(places);
            row.filter_map(|(action, x)| Some((action?, x, BUTTONS, 17.0)))
                .collect()
        } else {
            // At the right, beside the words.
            let row: Vec<Action> = row.into_iter().flatten().collect();
            let places = buttons(Kind::Song, self.grown);
            let places = places.into_iter().skip(3 - row.len());
            (row.into_iter().zip(places))
                .map(|(action, (_, x, y, r))| (action, x, y, r))
                .collect()
        }
    }

    /// The room for the times left and right of the line, which starts and ends at these.
    fn line(&self) -> (f32, f32) {
        let hours = self.play.timeline.is_some_and(|t| t.length >= 3600.0);
        let time = if hours { 48.0 } else { 34.0 };
        (SIDE + time, self.grown - SIDE - time)
    }

    /// Whether a point of the grown pill is on the line of a song that can be sought in.
    pub(super) fn on_line(&self, across: f32, down: f32) -> bool {
        let (from, to) = self.line();
        self.play.timeline.is_some_and(|timeline| timeline.can_seek)
            && (from - 5.0..=to + 5.0).contains(&across)
            && (LINE - 9.0..=LINE + 9.0).contains(&down)
    }

    /// How far along the line the window's `x` is, 0 to 1.
    fn share_at(&self, x: i32) -> f32 {
        let (from, to) = self.line();
        let across = self.from_middle(x) + self.grown / 2.0;
        ((across - from) / (to - from)).clamp(0.0, 1.0)
    }

    /// Seconds into the song to show: where it's dragged to, or where it is.
    fn elapsed(&self) -> f64 {
        let Some(timeline) = self.play.timeline else {
            return 0.0;
        };
        match self.play.dragging {
            Some(share) => f64::from(share) * timeline.length,
            None => timeline.position_at(media::ticks()),
        }
    }

    pub(super) fn second_drawn(&mut self) {
        self.play.second = self.elapsed() as i64;
    }

    /// The song has been taken to another place, which the line is to show.
    pub fn sought(&mut self) {
        self.look();
        if !self.moving && self.visible {
            self.draw();
        }
    }

    /// The line is being dragged: the island keeps the pointer until it's let go.
    pub fn dragging(&self) -> bool {
        self.play.dragging.is_some()
    }

    /// Takes the line to the window's `x`.
    pub(super) fn drag(&mut self, x: i32) {
        let share = Some(self.share_at(x));
        if share != std::mem::replace(&mut self.play.dragging, share) && !self.moving {
            self.draw();
        }
    }

    /// Lets go of the line, if it's held, without going anywhere.
    pub fn drop_line(&mut self) {
        if self.play.dragging.take().is_some() {
            self.pressed = None;
            if !self.moving {
                self.draw();
            }
        }
    }

    /// Lets go of the line, if it's held: where to go to.
    pub(super) fn let_go(&mut self) -> Option<Action> {
        let share = self.play.dragging.take()?;
        self.pressed = None;
        let timeline = self.play.timeline?;
        Some(Action::Seek(f64::from(share) * timeline.length))
    }

    /// `action` as it's to be carried out: a skip goes to a place in the song.
    pub(super) fn meant(&self, action: Action) -> Action {
        match (action, self.play.timeline) {
            (Action::Skip(by), Some(timeline)) => {
                Action::Seek((self.elapsed() + by).clamp(0.0, timeline.length))
            }
            _ => action,
        }
    }

    /// Whether the bars can be seen where they are now.
    fn bars_show(&self) -> bool {
        self.visible
            && matches!(self.main, Some(Content::Song(_)))
            && if self.growing() {
                self.play.timeline.is_some()
            } else {
                self.rest.width > TALL
            }
    }

    /// How long until something of the song has to be drawn again; None while nothing has, and
    /// while the pill moves, as each frame draws it all.
    fn wait(&self) -> Option<u32> {
        let calm = CALM.get();
        if self.moving || !self.visible || calm.away() {
            return None;
        }
        let Some(Content::Song(song)) = &self.main else {
            return None;
        };
        if song.now.playing && self.bars_show() && !calm.still() {
            return Some(BEAT_MS);
        }
        let line = song.now.playing && self.growing() && self.play.timeline.is_some();
        let said =
            (self.play.said_at).map(|at| SAYS.saturating_sub(at.elapsed()).as_millis() as u32 + 1);
        [line.then_some(SECOND_MS), said]
            .into_iter()
            .flatten()
            .min()
    }

    /// Runs the timer while the song needs it, and only then.
    pub fn keep_pace(&mut self) {
        let wait = self.wait();
        if wait == std::mem::replace(&mut self.play.pace, wait) || self.hwnd.is_invalid() {
            return;
        }
        match wait {
            Some(ms) => crate::win::start_timer(self.hwnd, BEAT_TIMER, ms),
            None => crate::win::stop_timer(self.hwnd, BEAT_TIMER),
        }
    }

    /// The timer's turn: moves the bars and the time gone on, and draws the pill back once what
    /// started has been said. Returns whether the pill takes another size.
    pub fn tick(&mut self) -> bool {
        let said = self.play.said_at.is_some() && !self.says();
        if said {
            self.play.said_at = None;
            if self.visible && matches!(self.main, Some(Content::Song(_))) {
                self.arrange();
            }
        }
        if !self.moving && self.wait().is_some() {
            let now = Instant::now();
            let since = self.play.beat_at.replace(now);
            let since = since.map_or(BEAT_MS as f32 / 1000.0, |at| (now - at).as_secs_f32());
            self.play.beat += since.min(0.2);
            if self.growing() {
                self.look();
            }
            if self.growing() && self.elapsed() as i64 != self.play.second {
                self.draw();
            } else if self.bars_show() && !CALM.get().still() {
                self.draw_beat();
            }
        }
        self.keep_pace();
        said
    }

    /// Windows said something that `hears` took in: the timer stops, or runs again.
    pub fn calmed(&mut self) {
        if CALM.get().away() && self.play.said_at.take().is_some() && self.visible {
            self.arrange();
        }
        self.keep_pace();
    }

    /// Where the bars stand on the pill.
    fn sound(&self, pill: &Pill) -> Sound {
        let s = self.scale;
        let inset = between(SOUND_INSET, SOUND_INSET_GROWN, pill.growth) * s;
        let middle = between(TALL / 2.0, COVER_INSET + COVER / 2.0, pill.growth) * s;
        let size = between(1.0, SOUND_GROWS, pill.growth) * s;
        Sound::at(pill.left + pill.width - inset, middle, size)
    }

    /// Draws the next beat: the bars and nothing else, on the black they stand on.
    fn draw_beat(&mut self) {
        let Some(Content::Song(Song { tint, .. })) = self.main else {
            return;
        };
        // As `render` has the pill while it holds still.
        let s = self.scale;
        let pill = Pill {
            left: 0.0,
            width: 2.0 * (self.wide.at * s / 2.0).round(),
            height: (self.tall.at * s).round(),
            growth: if self.growing() { 1.0 } else { 0.0 },
        };
        let sound = self.sound(&pill);
        let area = sound.area();
        let (beat, risen) = (self.play.beat, self.play.risen());
        let Some((canvas, surface)) = &mut self.picture else {
            return;
        };
        let wide = canvas.width() as usize;
        let black = super::black().premultiply().to_color_u8();
        let rows = canvas.pixels_mut().chunks_exact_mut(wide);
        for row in rows.take(area.bottom as usize).skip(area.top as usize) {
            row[area.left as usize..area.right as usize].fill(black);
        }
        sound.draw(canvas, beat, risen, tint);
        surface.present_part(self.hwnd, canvas, area);
    }

    /// How much of a song's picture shows: a paused one's is dimmer at rest.
    pub(super) fn picture_share(&self, pill: &Pill) -> f32 {
        let dim = 1.0 - 0.45 * (1.0 - self.play.risen()) * (1.0 - pill.growth);
        dim * if self.changes_song() { self.turn } else { 1.0 }
    }

    /// How big the picture is of its place: a paused one's is a little smaller grown.
    pub(super) fn picture_size(&self, pill: &Pill) -> f32 {
        1.0 - 0.1 * (1.0 - self.play.risen()) * pill.growth
    }

    /// How much of the bars shows: they come once the pill is out of a circle, and give way to
    /// the buttons where there's no line for those to stand under.
    pub(super) fn sound_share(&self, pill: &Pill) -> f32 {
        let out = (pill.width / self.scale - TALL) / (PAUSED - TALL);
        let small = if self.rest.width > TALL { 1.0 } else { 0.0 };
        if self.play.timeline.is_some() {
            (2.0 * out - 1.0).min(small + pill.growth)
        } else {
            (2.0 * out - 1.0).min(small) * (1.0 - 2.5 * pill.growth)
        }
    }

    pub(super) fn paint_sound(&self, canvas: &mut Pixmap, song: &Song, pill: &Pill) {
        let sound = self.sound(pill);
        sound.draw(canvas, self.play.beat, self.play.risen(), song.tint);
    }

    /// The title and the artist of what has just started, on one line between the picture and
    /// the bars. They fade as the pill draws back over them.
    pub(super) fn paint_said(&self, canvas: &mut Pixmap, song: &Song, pill: &Pill) {
        let s = self.scale;
        let out = (pill.width / s - PLAYS) / (self.play.said - PLAYS);
        let share = 2.0 * out - 1.0;
        if self.play.said <= PLAYS || share <= 0.0 {
            return;
        }
        let share = share.min(1.0);
        let most = self.play.said - WORDS - AFTER_WORDS;
        let (title, artist) = self.words_wide(song);
        let (title, artist) = share_out(title, artist, most);
        let middle = TALL / 2.0 * s;
        let mut x = pill.left + WORDS * s;
        // A pixel more than it takes, so that nothing is cut short for a rounded one.
        if let Some(words) = self.words(&song.now.title, TEXT, true, title + 1.0) {
            self.write(canvas, &words, (x, middle), false, None, share);
            x += words.1 + BETWEEN * s;
        }
        if artist > 0.0
            && let Some(words) = self.words(&song.now.artist, SMALL_TEXT, false, artist + 1.0)
        {
            self.write(canvas, &words, (x, middle), false, None, SECOND * share);
        }
        // Not under the bars while the pill is narrower than the words.
        let end = (pill.left + pill.width - (SOUND_INSET + SOUND_WIDE + 6.0) * s).max(0.0) as usize;
        let wide = canvas.width() as usize;
        for row in canvas.pixels_mut().chunks_exact_mut(wide) {
            row[end.min(wide)..].fill(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
    }

    /// What's on the pill besides the picture and the bars once it has grown.
    pub(super) fn paint_song(&self, canvas: &mut Pixmap, song: &Song, pill: &Pill) {
        let s = self.scale;
        let row = self.song_buttons();
        let from = COVER_INSET + COVER + 12.0;
        let line = self.play.timeline;
        // Up to the bars, or to the first button.
        let to = match (line, row.first()) {
            (Some(_), _) => SOUND_INSET_GROWN + SOUND_GROWS * SOUND_WIDE + 10.0,
            (None, Some((_, x, _, r))) => self.grown - x + r + 4.0,
            (None, None) => 18.0,
        };
        let middle = match line {
            Some(_) => COVER_INSET + COVER / 2.0,
            None => pill.height / 2.0 / s,
        };
        let title = song.now.title.as_str();
        let lines = if song.now.artist.trim().is_empty() {
            [(title, TITLE_TEXT, true, middle, 1.0)].to_vec()
        } else {
            [
                (title, TITLE_TEXT, true, middle - 9.0, 1.0),
                (&song.now.artist, SMALL_TEXT, false, middle + 11.0, SECOND),
            ]
            .to_vec()
        };
        for (text, size, bold, y, opacity) in lines {
            if let Some(words) = self.words(text, size, bold, self.grown - from - to) {
                let at = (pill.left + from * s, y * s);
                self.write(canvas, &words, at, false, None, opacity);
            }
        }
        if let Some(timeline) = line {
            self.paint_line(canvas, pill, timeline, song.tint);
        }
        // Those beside the words keep to the pill's right end as it moves, those under the line
        // to its middle.
        let off = pill.width - self.grown * s;
        let off = if line.is_some() { off / 2.0 } else { off };
        for (action, x, y, r) in row {
            let y = if line.is_some() { y } else { middle };
            let (cx, cy) = (pill.left + x * s + off, y * s);
            let lit = match (self.pressed, self.hovered) {
                (Some(pressed), _) if pressed == action => 0.24,
                (_, Some(hovered)) if hovered == action => 0.17,
                _ if matches!(action, Action::Media(Command::PlayPause)) => 0.13,
                _ => 0.055,
            };
            super::live::button(canvas, (cx, cy), r * s, s, colour((255, 255, 255), lit));
            match action {
                Action::Media(command) => {
                    draw_transport(canvas, cx, cy, s, command, self.play.risen());
                }
                Action::Skip(by) => {
                    draw_skip(canvas, cx, cy, s, by < 0.0);
                    if let Some(words) = self.words("10", 8.0, true, 20.0) {
                        let at = (cx - words.1 / 2.0, cy + 0.4 * s);
                        self.write(canvas, &words, at, false, None, 1.0);
                    }
                }
                _ => {}
            }
        }
    }

    /// The line, with the time gone before it and the time left after it.
    fn paint_line(&self, canvas: &mut Pixmap, pill: &Pill, timeline: Timeline, tint: (u8, u8, u8)) {
        let s = self.scale;
        let (from, to) = self.line();
        let off = pill.left + (pill.width - self.grown * s) / 2.0;
        let held = self.play.dragging.is_some() || self.hovered == Some(Action::Line);
        let elapsed = self.elapsed();
        let share = (elapsed / timeline.length).clamp(0.0, 1.0) as f32;
        let (x, wide, thick) = (off + from * s, (to - from) * s, THICK * s);
        let place = (x, LINE * s - thick / 2.0, wide, thick);
        // In the song's own colour, a little lighter.
        let light = |c: u8| c + ((255 - c) as f32 * 0.25) as u8;
        let tint = colour((light(tint.0), light(tint.1), light(tint.2)), 1.0);
        let inks = (colour((255, 255, 255), 0.22), tint);
        crate::player::draw_bar(canvas, place, share, inks);
        // Only a song that can be sought in has something to take hold of.
        if timeline.can_seek {
            // A pill, as the sliders have; bigger while it's held.
            let grow = if held { 1.5 * s } else { 0.0 };
            let mut knob = |more: f32, ink| {
                let (w, h) = (2.0 * (KNOB_WIDE * s + more), 2.0 * (KNOB * s + more));
                let (x, y) = (x + wide * share - w / 2.0, LINE * s - h / 2.0);
                fill_rounded(canvas, x, y, w, h, h / 2.0, ink);
            };
            if held {
                knob(grow + 3.0 * s, colour((255, 255, 255), 0.19));
            }
            knob(grow, WHITE);
        }
        let (gone, left) = crate::player::times(elapsed, timeline.length);
        let sides = [(gone, SIDE, false), (left, self.grown - SIDE, true)];
        for (time, x, ends) in sides {
            if let Some(words) = self.words(&time, TIME_TEXT, false, 60.0) {
                let at = (off + x * s, LINE * s);
                self.write(canvas, &words, at, ends, None, SECOND);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::TOP;
    use super::super::tests::{at, click, film, free, island, minute, open, point, settle, song};
    use super::super::tests::{call, tell};
    use super::*;
    use tiny_skia::Color;

    /// Lets what has just started be said to its end, and draws the pill back.
    pub(in crate::island) fn said(island: &mut Island) {
        settle(island);
        island.play.said_at = Instant::now().checked_sub(SAYS);
        assert!(island.tick());
        settle(island);
    }

    const ALL: Offers = Offers {
        previous: true,
        next: true,
        play_pause: true,
    };
    /// What Chrome offers for Netflix.
    const NO_SKIPS: Offers = Offers {
        previous: false,
        next: false,
        play_pause: true,
    };

    thread_local! {
        static HEARD: Cell<(Option<Timeline>, Offers)> = const { Cell::new((None, ALL)) };
    }

    /// Has `island` find `timeline` and `offers` when it looks.
    fn hear(island: &mut Island, timeline: Option<Timeline>, offers: Offers) {
        HEARD.set((timeline, offers));
        island.play.source = || HEARD.get();
        island.look();
    }

    /// What Chrome says of a film on Netflix: its name, and nothing else but the place in it.
    fn netflix(playing: bool) -> NowPlaying {
        NowPlaying {
            title: "Netflix".to_owned(),
            artist: String::new(),
            app: "Chrome".to_owned(),
            playing,
            art: None,
        }
    }

    fn film_time(playing: bool) -> Option<Timeline> {
        Some(Timeline::reported(1462.0, 1499.0, playing, true))
    }

    /// An island with a song that has been playing for a while.
    fn playing(scale: f32, now: NowPlaying, timeline: Option<Timeline>, offers: Offers) -> Island {
        let mut island = island(scale);
        hear(&mut island, timeline, offers);
        island.set_song(Some(now));
        let room = 500.0 * scale;
        tell(&mut island, None, None, free(room, room));
        said(&mut island);
        island
    }

    /// Has Windows say how the screen, the lock, the battery and the animations are.
    fn calm(island: &mut Island, change: impl Fn(&mut Calm)) {
        let mut calm = Calm::default();
        change(&mut calm);
        CALM.set(calm);
        island.calmed();
    }

    fn pixels(island: &Island) -> Vec<u8> {
        island.picture.as_ref().unwrap().0.data().to_vec()
    }

    #[test]
    fn paused_from_an_open_panel_its_bars_come_to_rest() {
        let mut island = playing(1.0, song(true), None, NO_SKIPS);
        island.set_song(Some(song(false)));
        tell(&mut island, None, None, free(500.0, 500.0));
        assert!(!island.settled());
        // No frames are drawn while a panel is open.
        island.land();
        assert!(island.settled());
    }

    #[test]
    fn a_title_is_said_once_whether_a_notice_comes_after_it_or_before() {
        let charger = || super::super::notice::Notice::Battery {
            percent: 64,
            power: super::super::notice::Power::PluggedIn,
        };
        let place = free(500.0, 500.0);
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, place);
        assert!(island.says());
        island.show_notice(charger());
        tell(&mut island, None, None, place);
        island.drop_notice();
        tell(&mut island, None, None, place);
        assert_eq!(island.main.as_ref().map(Content::kind), Some(Kind::Song));
        assert!(!island.says(), "it was read by then");
        // One that starts behind a notice has all its time once that's gone.
        island.show_notice(charger());
        tell(&mut island, None, None, place);
        island.play.said_at = Instant::now().checked_sub(SAYS / 2);
        island.drop_notice();
        tell(&mut island, None, None, place);
        assert_eq!(island.main.as_ref().map(Content::kind), Some(Kind::Song));
        assert!(island.play.said_at.unwrap().elapsed() < SAYS / 4);
    }

    #[test]
    fn netflix_shows_though_its_site_gives_no_artist_and_no_picture() {
        let mut island = island(1.25);
        hear(&mut island, film_time(true), NO_SKIPS);
        island.set_song(Some(netflix(true)));
        assert!(island.has_song());
        // With the room this PC's bar has, and with hardly any.
        for room in [300.0, 60.0, 24.0] {
            tell(&mut island, None, None, free(room, room));
            settle(&mut island);
            assert!(island.visible && island.span().is_some(), "{room}");
        }
        let shown = &island.song.as_ref().unwrap();
        assert!(shown.now.art.is_some());
        let (r, g, b) = shown.tint;
        assert!(r == 255 && g < 120 && b < 120, "Netflix's red");
        // Its sign is made once, not with each report.
        let art =
            |island: &Island| Arc::as_ptr(island.song.as_ref().unwrap().now.art.as_ref().unwrap());
        let before = art(&island);
        island.set_song(Some(netflix(false)));
        assert_eq!(art(&island), before);
    }

    #[test]
    fn a_site_is_known_by_the_title_or_the_artist_in_a_browser_only() {
        let known = |app: &str, title: &str, artist: &str| {
            let now = NowPlaying {
                title: title.to_owned(),
                artist: artist.to_owned(),
                app: app.to_owned(),
                playing: true,
                art: None,
            };
            site(&now).map(|(name, _)| name)
        };
        assert_eq!(known("Chrome", "Netflix", ""), Some("Netflix"));
        assert_eq!(known("MSEdge", " netflix ", ""), Some("Netflix"));
        assert_eq!(known("Chrome", "Cats - YouTube", ""), Some("YouTube"));
        assert_eq!(
            known("Chrome", "Mix - YouTube Music", ""),
            Some("YouTube Music")
        );
        assert_eq!(
            known("308046B0AF4A39CB", "Dune", "www.primevideo.com"),
            Some("Prime Video")
        );
        assert_eq!(known("Chrome", "Dune", "disneyplus.com"), None);
        // A song called Netflix, or a title that only ends in the same letters.
        assert_eq!(known("Spotify.exe", "Netflix", "Someone"), None);
        assert_eq!(known("Chrome", "Climax", ""), None);
        assert_eq!(known("Chrome", "To the Max", ""), None);
        assert_eq!(known("Chrome", "Some video", "Some channel"), None);
        for site in SITES {
            assert!(sign(site).is_some(), "{}", site.0);
        }
    }

    #[test]
    fn what_starts_is_said_for_a_few_seconds_and_then_the_pill_draws_back() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        let wide = island.rest.width;
        assert!(wide > 150.0, "{wide}");
        assert!(!island.tick(), "not yet");
        assert_eq!(island.rest.width, wide);
        said(&mut island);
        assert_eq!((island.rest.width, island.wide.at), (PLAYS, PLAYS));
        // The same song reported again, or paused and played, is not said again.
        for playing in [true, false, true] {
            island.set_song(Some(song(playing)));
            tell(&mut island, None, None, open());
            settle(&mut island);
            assert!(island.rest.width <= PLAYS);
        }
        // The next one is.
        let next = NowPlaying {
            title: "Wait".to_owned(),
            ..song(true)
        };
        island.set_song(Some(next));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert!(island.rest.width > PLAYS + 20.0);
        // Seen under the pointer, it's not said once more after.
        point(&mut island, 0.0, 12.0);
        island.leave();
        settle(&mut island);
        assert_eq!(island.rest.width, PLAYS);
    }

    #[test]
    fn what_started_out_of_sight_long_ago_is_not_said_when_the_bar_comes_back() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, film());
        settle(&mut island);
        assert!(!island.visible);
        island.play.said_at = Instant::now().checked_sub(SAYS);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(island.rest.width, PLAYS);
    }

    #[test]
    fn what_starts_is_said_only_where_the_bar_has_room() {
        for room in 0..300 {
            let mut island = island(1.25);
            island.set_song(Some(song(true)));
            let room = room as f32;
            tell(&mut island, None, None, free(400.0, room));
            let Some((left, right)) = island.span() else {
                assert!(room < 26.0);
                continue;
            };
            assert!(right <= 800.0 + room && left >= 400.0, "{room}");
        }
        // The artist gives way to the title, and goes when nothing is left of it.
        let shares = |title, artist, most| {
            let (title, artist) = share_out(title, artist, most);
            (title.round(), artist.round())
        };
        assert_eq!(shares(90.0, 40.0, 200.0), (90.0, 40.0));
        assert_eq!(shares(90.0, 0.0, 200.0), (90.0, 0.0));
        assert_eq!(shares(300.0, 100.0, 200.0), (120.0, 73.0));
        assert_eq!(shares(180.0, 20.0, 200.0), (173.0, 20.0));
        assert_eq!(shares(300.0, 100.0, 60.0), (60.0, 0.0));
    }

    #[test]
    fn pausing_and_playing_moves_the_pill_a_little_and_changes_its_sign() {
        let mut island = playing(1.0, song(true), None, ALL);
        assert_eq!(island.play.swell, 1.0);
        island.set_song(Some(song(false)));
        tell(&mut island, None, None, open());
        assert!(!island.settled());
        let mut last = 1.0;
        while !island.settled() {
            island.step(1.0 / 60.0);
            assert!(island.play.swell <= last, "the bars only fall");
            last = island.play.swell;
        }
        assert_eq!((island.rest.width, island.play.swell), (PAUSED, 0.0));
        let paused = pixels(&island);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!((island.rest.width, island.play.swell), (PLAYS, 1.0));
        assert!(pixels(&island) != paused);
        // It ends: the pill shrinks away, and nothing of the song is left.
        island.set_song(None);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert!(!island.visible && island.play.swell == 0.0 && island.play.pace.is_none());
    }

    #[test]
    fn the_bars_move_only_while_something_plays_and_can_be_seen() {
        let mut island = playing(1.0, song(true), film_time(true), ALL);
        assert_eq!(island.play.pace, Some(BEAT_MS));
        assert!(1000 / BEAT_MS < 12, "not twelve times a second");
        // Paused, nothing at all runs.
        island.set_song(Some(song(false)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(island.play.pace, None);
        let still = pixels(&island);
        assert!(!island.tick() && pixels(&island) == still);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(island.play.pace, Some(BEAT_MS));
        // Over a full-screen app the island is gone, and so is its timer.
        tell(&mut island, None, None, film());
        settle(&mut island);
        assert_eq!((island.visible, island.play.pace), (false, None));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(island.play.pace, Some(BEAT_MS));
        // Nor while the screen is off or the PC locked, on the battery saver, or with
        // Windows' animations turned off.
        let reasons: [fn(&mut Calm); 5] = [
            |calm| calm.locked = true,
            |calm| calm.screen_off = true,
            |calm| calm.saver[0] = true,
            |calm| calm.saver[1] = true,
            |calm| calm.no_animations = true,
        ];
        for reason in reasons {
            calm(&mut island, reason);
            assert_eq!(island.play.pace, None);
            let still = pixels(&island);
            assert!(!island.tick() && pixels(&island) == still);
            calm(&mut island, |_| {});
            assert_eq!(island.play.pace, Some(BEAT_MS));
        }
        // In the bubble beside a timer there's only its picture.
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert_eq!(island.play.pace, None);
        // And with a circle's room there are no bars.
        tell(&mut island, None, None, free(500.0, 20.0));
        settle(&mut island);
        assert_eq!((island.rest.width, island.play.pace), (TALL, None));
    }

    #[test]
    fn nothing_moves_while_nobody_can_see_the_screen() {
        let mut island = playing(1.0, song(true), None, ALL);
        calm(&mut island, |calm| calm.locked = true);
        let next = NowPlaying {
            title: "Wait".to_owned(),
            ..song(true)
        };
        island.set_song(Some(next));
        tell(&mut island, None, None, open());
        assert!(settle(&mut island) <= 1, "there at once");
        assert_eq!((island.rest.width, island.play.pace), (PLAYS, None));
        // Locked while a song is being said, it's back to its small form after.
        calm(&mut island, |_| {});
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert!(island.rest.width > PLAYS);
        calm(&mut island, |calm| calm.screen_off = true);
        assert!(settle(&mut island) <= 1);
        assert_eq!((island.rest.width, island.play.pace), (PLAYS, None));
        calm(&mut island, |_| {});
    }

    #[test]
    fn with_windows_animations_off_or_on_the_battery_saver_it_is_there_in_one_frame() {
        let reasons: [fn(&mut Calm); 3] = [
            |calm| calm.no_animations = true,
            |calm| calm.saver[0] = true,
            |calm| calm.saver[1] = true,
        ];
        for reason in reasons {
            let mut island = playing(1.25, song(true), film_time(true), ALL);
            calm(&mut island, reason);
            let at_once = |island: &mut Island| {
                assert!(settle(island) <= 1);
                assert_eq!(island.play.swell, island.play.aim());
                assert_ne!(island.play.pace, Some(BEAT_MS));
            };
            // Under the pointer, over to the next song, paused, and gone again.
            let (x, y) = at(&island, 0.0, 12.0);
            island.point_at(x, y);
            island.stay();
            at_once(&mut island);
            assert_eq!(island.tall.at, TALL_WITH_LINE);
            let next = NowPlaying {
                title: "Wait".to_owned(),
                ..song(true)
            };
            island.set_song(Some(next));
            tell(&mut island, None, None, open());
            at_once(&mut island);
            island.set_song(Some(song(false)));
            tell(&mut island, None, None, open());
            at_once(&mut island);
            island.leave();
            at_once(&mut island);
            assert_eq!((island.tall.at, island.play.pace), (TALL, None));
            // The volume's line is at its level, and a timer brings the bubble.
            for percent in [40, 90] {
                island.show_notice(super::super::notice::tests::volume(percent));
                tell(&mut island, None, minute(), open());
                at_once(&mut island);
            }
            island.set_song(None);
            island.drop_notice();
            tell(&mut island, None, None, open());
            at_once(&mut island);
            assert!(!island.visible && island.play.pace.is_none());
            calm(&mut island, |_| {});
        }
    }

    #[test]
    fn windows_says_when_the_screen_goes_off_and_the_pc_is_locked() {
        let power = |setting: GUID, value: u8| {
            let told = POWERBROADCAST_SETTING {
                PowerSetting: setting,
                DataLength: 4,
                Data: [value],
            };
            let at = LPARAM(&raw const told as isize);
            hears(
                WM_POWERBROADCAST,
                WPARAM(PBT_POWERSETTINGCHANGE as usize),
                at,
            )
        };
        let unseen = || CALM.get().away();
        let session = |what: u32| hears(WM_WTSSESSION_CHANGE, WPARAM(what as usize), LPARAM(0));
        assert!(!power(GUID_SESSION_DISPLAY_STATUS, 1), "it was on");
        assert!(power(GUID_SESSION_DISPLAY_STATUS, 0) && unseen());
        // Dimmed, it can still be seen.
        assert!(power(GUID_SESSION_DISPLAY_STATUS, 2) && !unseen());
        assert!(power(GUID_POWER_SAVING_STATUS, 1) && CALM.get().still() && !unseen());
        assert!(power(GUID_POWER_SAVING_STATUS, 0) && !CALM.get().still());
        assert!(power(ENERGY_SAVER, 2) && CALM.get().still());
        assert!(power(ENERGY_SAVER, 0) && !CALM.get().still());
        assert!(session(WTS_SESSION_LOCK) && unseen());
        assert!(!session(WTS_SESSION_LOCK));
        assert!(session(WTS_SESSION_UNLOCK) && !unseen());
        assert!(
            !hears(WM_POWERBROADCAST, WPARAM(4), LPARAM(0)),
            "going to sleep"
        );
    }

    #[test]
    fn a_beat_changes_the_bars_and_nothing_else() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for grown in [false, true] {
                let mut island = playing(scale, song(true), film_time(false), ALL);
                if grown {
                    point(&mut island, 0.0, 12.0);
                    assert_eq!(island.tall.at, TALL_WITH_LINE);
                }
                let wide = island.picture.as_ref().unwrap().0.width() as i32;
                let pill = Pill {
                    left: 0.0,
                    width: wide as f32,
                    height: 0.0,
                    growth: if grown { 1.0 } else { 0.0 },
                };
                let area = island.sound(&pill).area();
                let before = pixels(&island);
                let mut moved = 0;
                for _ in 0..24 {
                    let last = pixels(&island);
                    // As if the last beat was long enough ago.
                    island.play.beat_at = None;
                    island.tick();
                    let now = pixels(&island);
                    moved += usize::from(now != last);
                    for (i, (a, b)) in now.chunks(4).zip(before.chunks(4)).enumerate() {
                        let (x, y) = (i as i32 % wide, i as i32 / wide);
                        let bars = (area.left..area.right).contains(&x)
                            && (area.top..area.bottom).contains(&y);
                        assert!(bars || a == b, "{x}, {y} at {scale}");
                        // The pill stays black and whole under them.
                        assert!(!bars || a[3] == 255);
                    }
                }
                assert!(moved >= 20, "{moved} of 24");
                // What a beat drew is what the whole pill drawn anew looks like.
                let beat = pixels(&island);
                island.draw();
                let drawn = pixels(&island);
                let most = drawn.iter().zip(&beat).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(most <= Some(2), "{most:?} at {scale} {grown}");
            }
        }
    }

    #[test]
    fn the_glow_never_reaches_the_bars() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for wide in [super::super::GROWN_LEAST, 315.0, super::super::GROWN.0] {
                let mut island = playing(scale, song(true), film_time(true), ALL);
                // A screen that leaves the pill just this much, and a song of the brightest colour.
                let whole = ((wide + 2.0 * super::super::CLEAR) * scale).round() as i32;
                let mut place = open();
                place.monitor.right = place.monitor.left + whole;
                island.song.as_mut().unwrap().tint = (255, 255, 255);
                tell(&mut island, None, None, place);
                settle(&mut island);
                point(&mut island, 0.0, 12.0);
                assert!((island.grown - wide).abs() < 1.0, "{} {wide}", island.grown);
                // Without the bars there's nothing but the black they stand on.
                let mut drawn = island.render().unwrap().0;
                let across = drawn.width();
                let pill = Pill {
                    left: 0.0,
                    width: across as f32,
                    height: 0.0,
                    growth: 1.0,
                };
                let area = island.sound(&pill).area();
                let black = super::super::black().premultiply().to_color_u8();
                // The columns just left of the bars take on more of the glow than those do.
                let left = area.left as u32 - 1;
                for y in area.top as u32..area.bottom as u32 {
                    let pixel = drawn.pixels_mut()[(y * across + left) as usize];
                    assert_eq!(pixel, black, "{left}, {y} at {scale}, {wide} wide");
                }
            }
        }
    }

    #[test]
    fn the_bars_look_alive() {
        let levels: Vec<[f32; BARS]> = (0..600)
            .map(|i| std::array::from_fn(|bar| level(bar, i as f32 / 12.0)))
            .collect();
        for bar in 0..BARS {
            let of = |i: usize| levels[i][bar];
            let least = (0..600).map(of).fold(1.0, f32::min);
            let most = (0..600).map(of).fold(0.0, f32::max);
            assert!(least >= 0.18 && most <= 1.0 && most - least > 0.4, "{bar}");
            // Its neighbour does something else.
            let apart: f32 = (0..600)
                .map(|i| (of(i) - levels[i][(bar + 1) % BARS]).abs())
                .sum();
            assert!(apart / 600.0 > 0.05, "{bar}");
        }
    }

    #[test]
    fn only_the_buttons_the_app_offers_are_there() {
        let actions = |timeline: Option<Timeline>, offers| {
            let mut island = playing(1.0, song(true), timeline, offers);
            point(&mut island, 0.0, 12.0);
            let row = island.song_buttons();
            for (i, a) in row.iter().enumerate() {
                assert!(a.1 - a.3 >= 0.0 && a.1 + a.3 <= island.grown);
                assert!(a.2 + a.3 <= island.high);
                for b in &row[i + 1..] {
                    assert!((a.1 - b.1).hypot(a.2 - b.2) >= a.3 + b.3);
                }
            }
            row.into_iter().map(|(a, ..)| a).collect::<Vec<_>>()
        };
        use Action::{Media, Skip};
        use Command::{Next, PlayPause, Previous};
        let time = film_time(true);
        assert_eq!(
            actions(time, ALL),
            [Media(Previous), Media(PlayPause), Media(Next)]
        );
        // Netflix: no other song to go to, but on and back in this one.
        assert_eq!(
            actions(time, NO_SKIPS),
            [Skip(-10.0), Media(PlayPause), Skip(10.0)]
        );
        // A video with one after it but none before.
        let one_side = Offers {
            next: true,
            ..NO_SKIPS
        };
        assert_eq!(
            actions(time, one_side),
            [Skip(-10.0), Media(PlayPause), Media(Next)]
        );
        // One that can't be sought in, and one that doesn't say how far along it is.
        let fixed = Some(Timeline::reported(5.0, 90.0, true, false));
        assert_eq!(actions(fixed, NO_SKIPS), [Media(PlayPause)]);
        assert_eq!(actions(None, NO_SKIPS), [Media(PlayPause)]);
        let none = Offers {
            play_pause: false,
            ..NO_SKIPS
        };
        assert!(actions(None, none).is_empty());
        // A broadcast without an end has no line.
        let mut live = playing(1.0, song(true), None, ALL);
        hear(
            &mut live,
            Some(Timeline::reported(5.0, 1e9, true, true)),
            ALL,
        );
        assert!(live.play.timeline.is_none());
    }

    #[test]
    fn grown_it_shows_how_far_along_it_is_and_goes_where_the_line_is_clicked() {
        for scale in [1.0, 1.25, 2.0] {
            let mut island = playing(scale, netflix(true), film_time(true), NO_SKIPS);
            point(&mut island, 0.0, 12.0);
            assert_eq!((island.wide.at, island.tall.at), (GROWN.0, TALL_WITH_LINE));
            let (from, to) = island.line();
            let x = |share: f32| from + share * (to - from) - island.grown / 2.0;
            let (start, half, end) = (x(0.0), x(0.5), x(1.0));
            let sought = |action: Option<Action>| match action {
                Some(Action::Seek(seconds)) => seconds,
                other => panic!("{other:?}"),
            };
            let near = |a: f64, b: f64| (a - b).abs() < 6.0;
            assert!(near(sought(click(&mut island, half, LINE)), 749.5));
            assert!(near(sought(click(&mut island, start, LINE + 5.0)), 0.0));
            // Dragged past its end, over the pill's edge, it stays at the end.
            let (px, py) = at(&island, half, LINE);
            island.press(px, py);
            assert!(island.dragging());
            let (px, py) = at(&island, end + 300.0, LINE + 200.0);
            island.point_at(px, py);
            assert_eq!(island.play.dragging, Some(1.0));
            // The pointer has gone off the island, which stays grown until the line is let go.
            island.leave();
            assert!(island.growing() && island.dragging());
            assert!(near(sought(island.release(px, py)), 1499.0));
            assert!(!island.dragging());
            // Held when something else takes the pointer, it goes nowhere.
            let (px, py) = at(&island, half, LINE);
            island.press(px, py);
            island.drop_line();
            assert_eq!(island.release(px, py), None);
            // Ten seconds on and back, never past either end.
            let row = island.song_buttons();
            let press = |island: &mut Island, i: usize| {
                let (_, x, y, _): (Action, f32, f32, f32) = row[i];
                sought(click(island, x - island.grown / 2.0, y))
            };
            assert!(near(press(&mut island, 0), 1452.0) && near(press(&mut island, 2), 1472.0));
            let near_end = Some(Timeline::reported(1495.0, 1499.0, true, true));
            hear(&mut island, near_end, NO_SKIPS);
            assert_eq!(press(&mut island, 2), 1499.0);
        }
        // One that can't be sought in has a line all the same, which a click does nothing to.
        let fixed = Some(Timeline::reported(5.0, 90.0, true, false));
        let mut island = playing(1.0, song(true), fixed, ALL);
        point(&mut island, 0.0, 12.0);
        assert_eq!(click(&mut island, 0.0, LINE), Some(Action::Player));
    }

    #[test]
    fn the_time_gone_moves_on_while_the_pill_is_open() {
        let mut island = playing(1.0, netflix(true), film_time(true), NO_SKIPS);
        point(&mut island, 0.0, 12.0);
        let before = pixels(&island);
        let later = Some(Timeline::reported(1470.0, 1499.0, true, true));
        HEARD.set((later, NO_SKIPS));
        island.tick();
        assert_eq!(island.play.second, 1470);
        let wide = island.picture.as_ref().unwrap().0.width() as usize;
        let row = |pixels: &[u8]| pixels[LINE as usize * wide * 4..][..wide * 4].to_vec();
        assert!(row(&before) != row(&pixels(&island)));
        // With the bars standing still it's looked at once a second, and paused not at all.
        calm(&mut island, |calm| calm.no_animations = true);
        assert_eq!(island.play.pace, Some(SECOND_MS));
        island.set_song(Some(netflix(false)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(island.play.pace, None);
        calm(&mut island, |_| {});
        assert_eq!(island.play.pace, None);
    }

    #[test]
    fn a_line_that_comes_late_makes_room_for_itself_and_one_that_goes_leaves_it() {
        let mut island = playing(1.0, song(true), None, ALL);
        point(&mut island, 0.0, 12.0);
        assert_eq!(island.tall.at, GROWN.1);
        // The buttons take the bars' place then: nothing runs until the app says more.
        assert_eq!(island.play.pace, None);
        HEARD.set((film_time(true), ALL));
        island.set_song(island.song.clone().map(|song| song.now));
        tell(&mut island, None, None, open());
        while !island.settled() {
            assert_eq!(
                island.growth(),
                1.0,
                "what's on it stays while it gets taller"
            );
            island.step(1.0 / 60.0);
        }
        assert_eq!(island.tall.at, TALL_WITH_LINE);
        // The volume takes its place, not as tall, and gives it back: whole all the while.
        for notice in [true, false] {
            if notice {
                island.show_notice(super::super::notice::tests::volume(40));
            } else {
                island.drop_notice();
            }
            tell(&mut island, None, None, open());
            assert!(!island.settled());
            while !island.settled() {
                assert_eq!(island.growth(), 1.0);
                island.step(1.0 / 60.0);
            }
        }
        assert_eq!(island.tall.at, TALL_WITH_LINE);
        // Between two songs there's none for a moment, which changes nothing.
        HEARD.set((None, ALL));
        assert!(!island.tick());
        assert!(island.settled() && island.play.timeline.is_some());
        island.leave();
        settle(&mut island);
        point(&mut island, 0.0, 12.0);
        assert_eq!(island.tall.at, GROWN.1);
    }

    #[test]
    fn what_waits_for_the_user_comes_before_what_starts() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, Some(call("Slack", false)), None, open());
        settle(&mut island);
        assert_eq!(island.main.as_ref().unwrap().kind(), Kind::Call);
        assert_eq!(island.play.pace, None, "its bars aren't there to be seen");
    }

    /// Draws the island beside the design's.
    #[test]
    #[ignore = "writes target/coast/island-*.png"]
    fn preview_design() {
        crate::theme::set_dark(false);
        let s = crate::reference::scale();
        let art = crate::reference::part("island-light", (606, 21, 68, 68));
        let playing = NowPlaying {
            title: "Afterglow".to_owned(),
            artist: "Pacific Avenue".to_owned(),
            art: art.map(Arc::new),
            ..song(true)
        };
        use super::super::{Icon, Task, notice};
        use std::rc::Rc;
        let show = |name: &str, reference: &str, island: Island| {
            if let Some((picture, x, y)) = island.landed() {
                let at = (x as i32, y as i32);
                crate::reference::compare(name, reference, &picture, at, &[]);
            }
        };
        let mut small = island(s);
        small.set_song(Some(playing.clone()));
        tell(&mut small, None, None, open());
        settle(&mut small);
        said(&mut small);
        show("island-music", "desk", small);
        let mut grown = island(s);
        let line = Timeline::reported(86.0, 243.0, true, true);
        hear(&mut grown, Some(line), ALL);
        grown.set_song(Some(playing));
        tell(&mut grown, None, None, open());
        settle(&mut grown);
        said(&mut grown);
        point(&mut grown, 0.0, 12.0);
        show("island-grown", "island", grown);
        let mut timer = island(s);
        let left = Some(("12:08".to_owned(), false));
        tell(&mut timer, None, left, open());
        show("island-timer", "islandtimer", timer);
        let mut copy = island(s);
        let icon = crate::reference::part("islandcopy-light", (746, 7, 21, 21));
        copy.set_task(Some(Task {
            name: "File Pilot".to_owned(),
            icon: Some(Rc::new(Icon {
                small: icon,
                large: None,
            })),
            done: 75,
            state: crate::badges::State::Normal,
        }));
        tell(&mut copy, None, None, open());
        show("island-copy", "islandcopy", copy);
        let mut loud = island(s);
        loud.show_notice(notice::Notice::Volume(crate::volume::Level {
            percent: 42,
            muted: false,
        }));
        tell(&mut loud, None, None, open());
        show("island-volume", "islandvolume", loud);
    }

    /// Draws what the open island says of a timer, a copy, the volume, the power and a device.
    #[test]
    #[ignore = "writes target/coast/live.png"]
    fn preview_live() {
        use super::super::{Icon, Task, notice};
        use std::rc::Rc;
        let s = 2.0;
        let mut sheet = Pixmap::new(1440, 1140).unwrap();
        sheet.fill(Color::from_rgba8(196, 200, 204, 255));
        let mut at = 0;
        let mut put = |mut island: Island| {
            settle(&mut island);
            point(&mut island, 0.0, 12.0);
            let (picture, ..) = island.landed().unwrap();
            let (column, row) = (at % 2, at / 2);
            crate::render::blit(
                &mut sheet,
                &picture,
                20.0 + 710.0 * column as f32,
                20.0 + 296.0 * row as f32,
                1.0,
            );
            at += 1;
        };
        for (time, paused) in [("7:24", false), ("1:02:03", true)] {
            let mut timer = island(s);
            let first = if paused { "1:30:00" } else { "12:00" };
            tell(&mut timer, None, Some((first.to_owned(), false)), open());
            let whole = timer.timed;
            tell(&mut timer, None, Some((time.to_owned(), paused)), open());
            // As if the time between had gone by.
            timer.timed = whole;
            put(timer);
        }
        let mut copy = island(s);
        copy.set_task(Some(Task {
            name: "File Explorer".to_owned(),
            icon: Some(Rc::new(Icon {
                small: crate::apps_view::dock_icon(96),
                large: None,
            })),
            done: 62,
            state: crate::badges::State::Normal,
        }));
        tell(&mut copy, None, None, open());
        put(copy);
        let art = crate::reference::part("island-light", (606, 21, 68, 68));
        let playing = NowPlaying {
            title: "Afterglow".to_owned(),
            artist: "Pacific Avenue".to_owned(),
            art: art.map(Arc::new),
            ..super::super::tests::song(true)
        };
        let mut tune = island(s);
        let line = Timeline::reported(86.0, 243.0, true, true);
        hear(&mut tune, Some(line), ALL);
        tune.set_song(Some(playing));
        tell(&mut tune, None, None, open());
        put(tune);
        let battery = |percent, power| notice::Notice::Battery { percent, power };
        for notice in [
            notice::Notice::Volume(crate::volume::Level {
                percent: 42,
                muted: false,
            }),
            battery(64, notice::Power::PluggedIn),
            battery(18, notice::Power::Low),
            notice::Notice::Connected {
                name: "AirPods Pro".to_owned(),
                kind: crate::devices::Kind::Headphones,
                charge: Some(82),
            },
        ] {
            let mut told = island(s);
            told.show_notice(notice);
            tell(&mut told, None, None, open());
            put(told);
        }
        std::fs::create_dir_all("target/coast").unwrap();
        sheet.save_png("target/coast/live.png").unwrap();
    }

    /// Draws every form a song has, over a dark menu bar and a light one.
    #[test]
    #[ignore = "writes island-song.png"]
    fn preview_song() {
        let s = 2.0;
        let long = NowPlaying {
            title: "The Night Will Always Win (Live)".to_owned(),
            artist: "Manchester Orchestra".to_owned(),
            ..song(true)
        };
        let time = |playing| Some(Timeline::reported(78.0, 244.0, playing, true));
        // Stands in for the icon that the app's ID gives.
        let mut icon = Pixmap::new(128, 128).unwrap();
        icon.fill(Color::from_rgba8(240, 240, 242, 255));
        crate::render::circle(&mut icon, 64.0, 64.0, 34.0, colour((52, 120, 246), 1.0));
        let app = NowPlaying {
            title: "Lecture 12: Surface integrals".to_owned(),
            artist: "Panopto".to_owned(),
            art: Some(Arc::new(icon)),
            ..netflix(true)
        };
        type Form = (&'static str, NowPlaying, Option<Timeline>, Offers, u8);
        const SAID: u8 = 0;
        const SMALL: u8 = 1;
        const OPEN: u8 = 2;
        let forms: [Form; 14] = [
            ("Song, small", song(true), time(true), ALL, SMALL),
            (
                "Netflix, small",
                netflix(true),
                film_time(true),
                NO_SKIPS,
                SMALL,
            ),
            ("Song, paused", song(false), time(false), ALL, SMALL),
            (
                "Netflix, paused",
                netflix(false),
                film_time(false),
                NO_SKIPS,
                SMALL,
            ),
            ("Song, just started", song(true), time(true), ALL, SAID),
            (
                "Netflix, just started",
                netflix(true),
                film_time(true),
                NO_SKIPS,
                SAID,
            ),
            ("Long title, just started", long, time(true), ALL, SAID),
            (
                "App without a picture",
                app.clone(),
                time(true),
                NO_SKIPS,
                SAID,
            ),
            ("Song, pointer on it", song(true), time(true), ALL, OPEN),
            (
                "Netflix, pointer on it",
                netflix(true),
                film_time(true),
                NO_SKIPS,
                OPEN,
            ),
            (
                "Song, paused, pointer on it",
                song(false),
                time(false),
                ALL,
                OPEN,
            ),
            (
                "Netflix, paused, pointer on it",
                netflix(false),
                film_time(false),
                NO_SKIPS,
                OPEN,
            ),
            ("App that doesn't say how far", app, None, NO_SKIPS, OPEN),
            (
                "The same, with next and previous",
                song(true),
                None,
                ALL,
                OPEN,
            ),
        ];
        let (wide, high) = (380.0 * s, 182.0 * s);
        let mut sheet = Pixmap::new(4 * wide as u32, 4 * high as u32).unwrap();
        for (i, (name, now, timeline, offers, form)) in forms.into_iter().enumerate() {
            let (column, row) = ((i % 4) as f32, (i / 4) as f32);
            let (x, y) = (column * wide, row * high);
            let dark = i % 2 == 0;
            let (wall, bar) = if dark {
                ((52, 62, 92), (22, 22, 26))
            } else {
                ((150, 178, 214), (246, 246, 248))
            };
            fill_rounded(&mut sheet, x, y, wide, high, 0.0, colour(wall, 1.0));
            fill_rounded(&mut sheet, x, y, wide, 28.0 * s, 0.0, colour(bar, 0.94));
            let mut island = island(s);
            hear(&mut island, timeline, offers);
            island.set_song(Some(NowPlaying {
                playing: true,
                ..now.clone()
            }));
            island.set_song(Some(now));
            tell(&mut island, None, None, free(900.0, 900.0));
            settle(&mut island);
            if form != SAID {
                said(&mut island);
            }
            if form == OPEN {
                point(&mut island, 0.0, 12.0);
            }
            island.play.beat = 2.65;
            let (picture, middle) = island.render().unwrap();
            let left = x + wide / 2.0 - middle as f32;
            blit(&mut sheet, &picture, left, y + TOP * s, 1.0);
            let style = text::Style {
                size: 12.0 * s,
                bold: false,
            };
            let ink = if dark { 255 } else { 20 };
            if let Some((words, used)) = text::render(name, &style, wide as u32) {
                let at = (x + (wide - used as f32) / 2.0, y + 154.0 * s);
                blit(
                    &mut sheet,
                    &tinted(&words, (ink, ink, ink)),
                    at.0,
                    at.1,
                    0.8,
                );
            }
        }
        sheet.save_png("island-song.png").unwrap();
    }

    /// Draws every third frame of a song that starts, is said, draws back, is paused, plays,
    /// grows and gives way to the next.
    #[test]
    #[ignore = "writes island-song-moves.png"]
    fn preview_song_moves() {
        let s = 1.25;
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
            frames.extend(island.render());
        };
        let mut island = island(s);
        let time = Some(Timeline::reported(78.0, 244.0, true, true));
        hear(&mut island, time, ALL);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, free(900.0, 900.0));
        film(&mut island);
        island.play.said_at = Instant::now().checked_sub(SAYS);
        island.tick();
        film(&mut island);
        for playing in [false, true] {
            island.set_song(Some(song(playing)));
            tell(&mut island, None, None, free(900.0, 900.0));
            film(&mut island);
        }
        let (x, y) = at(&island, 0.0, 12.0);
        island.point_at(x, y);
        film(&mut island);
        island.set_song(Some(netflix(true)));
        tell(&mut island, None, None, free(900.0, 900.0));
        film(&mut island);
        island.leave();
        film(&mut island);
        let (wide, high) = ((370.0_f32 * s).floor(), (150.0_f32 * s).floor());
        let columns = 7;
        let rows = frames.len().div_ceil(columns);
        let mut sheet =
            Pixmap::new(columns as u32 * wide as u32, rows as u32 * high as u32).unwrap();
        sheet.fill(Color::from_rgba8(150, 178, 214, 255));
        for (i, (picture, middle)) in frames.iter().enumerate() {
            let x = (i % columns) as f32 * wide + wide / 2.0 - *middle as f32;
            blit(
                &mut sheet,
                picture,
                x,
                (i / columns) as f32 * high + 4.0,
                1.0,
            );
        }
        sheet.save_png("island-song-moves.png").unwrap();
    }

    /// Runs the small bars by their own timer for a while as the app does, in a window on a
    /// desktop that isn't shown, and says how much of the processor that took.
    #[test]
    #[ignore = "measures the moving bars for twelve seconds, on a desktop nobody sees"]
    fn what_the_bars_cost() {
        use windows::Win32::Foundation::LRESULT;
        use windows::Win32::System::Threading::{CreateEventW, GetCurrentThread};
        use windows::Win32::UI::WindowsAndMessaging::{
            DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects,
            PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage, WM_TIMER, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };
        use windows::core::{PCWSTR, w};
        windows::core::link!("user32.dll" "system" fn CreateDesktopW(name: PCWSTR, device: *const u8, mode: *const u8, flags: u32, access: u32, security: *const u8) -> *mut u8);
        windows::core::link!("user32.dll" "system" fn SetThreadDesktop(desktop: *mut u8) -> BOOL);
        windows::core::link!("kernel32.dll" "system" fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> BOOL);
        thread_local! {
            static SHOWN: std::cell::RefCell<Option<Island>> =
                const { std::cell::RefCell::new(None) };
            static BEATS: Cell<u32> = const { Cell::new(0) };
        }
        unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if message == WM_TIMER && w.0 == BEAT_TIMER {
                SHOWN.with_borrow_mut(|island| island.as_mut().unwrap().tick());
                BEATS.set(BEATS.get() + 1);
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, message, w, l) }
        }
        fn cycles() -> u64 {
            let mut cycles = 0;
            assert!(unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) }.as_bool());
            cycles
        }
        let run = || {
            const ALL_RIGHTS: u32 = 0x1000_0000;
            let (none, name) = (std::ptr::null(), w!("macbar-cost"));
            let desktop = unsafe { CreateDesktopW(name, none, none, 0, ALL_RIGHTS, none) };
            assert!(!desktop.is_null() && unsafe { SetThreadDesktop(desktop) }.as_bool());
            // How many cycles a second of work has.
            let (from, at) = (cycles(), Instant::now());
            while at.elapsed() < Duration::from_millis(300) {
                std::hint::spin_loop();
            }
            let second = (cycles() - from) as f64 / at.elapsed().as_secs_f64();
            let micros = |cycles: u64, times: u32| cycles as f64 / second / f64::from(times) * 1e6;

            crate::win::register(crate::win::class(w!("MacbarIslandCost"), proc));
            let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = crate::win::popup(style, w!("MacbarIslandCost"), w!("")).unwrap();
            let mut island = Island::new(hwnd, 1.25);
            island.set_on(true);
            hear(&mut island, film_time(true), NO_SKIPS);
            island.set_song(Some(song(true)));
            tell(&mut island, None, None, free(500.0, 500.0));
            said(&mut island);
            assert_eq!(island.play.pace, Some(BEAT_MS));
            // Windows takes a part of the window's picture.
            let (canvas, surface) = island.picture.as_ref().unwrap();
            let part = RECT {
                left: 4,
                top: 4,
                right: 20,
                bottom: 20,
            };
            assert!(surface.present_part(hwnd, canvas, part));

            const TIMES: u32 = 2000;
            let from = cycles();
            for _ in 0..TIMES {
                island.draw_beat();
            }
            let beat = micros(cycles() - from, TIMES);
            let from = cycles();
            for _ in 0..TIMES {
                island.draw();
            }
            let whole = micros(cycles() - from, TIMES);
            println!("cost: without a rest, a beat {beat:.0} us, the whole pill {whole:.0} us");

            // The bar that's asked for its room after each message.
            let mut bar = crate::menubar::MenuBar::new(HWND::default(), 1.25);
            bar.place(&RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1200,
            });
            let events =
                [(); 5].map(|()| unsafe { CreateEventW(None, false, false, None) }.unwrap());
            SHOWN.set(Some(island));
            let mut msg = MSG::default();
            let (from, at) = (cycles(), Instant::now());
            // As `run_message_loop` in main.rs.
            while at.elapsed() < Duration::from_secs(12) {
                unsafe {
                    MsgWaitForMultipleObjects(Some(&events), false, u32::MAX, QS_ALLINPUT);
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                SHOWN.with_borrow_mut(|island| {
                    let island = island.as_mut().unwrap();
                    let (place, playing, timer) = island.told().unwrap();
                    std::hint::black_box((place, bar.middle_room(playing, timer)));
                    island.keep_pace();
                });
            }
            let (used, took) = (cycles() - from, at.elapsed().as_secs_f64());
            let beats = BEATS.get();
            let (rate, share) = (f64::from(beats) / took, used as f64 / second / took * 100.0);
            let each = micros(used, beats);
            println!("cost: {rate:.1} beats a second, {each:.0} us each with the app's loop");
            println!("cost: {share:.3} % of one core");
            assert!(share < 0.3 && rate <= 12.0);
            SHOWN.set(None);
            let _ = unsafe { DestroyWindow(hwnd) };
        };
        std::thread::spawn(run).join().unwrap();
    }
}
