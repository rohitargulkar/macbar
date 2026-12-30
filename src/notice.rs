//! Short notices in the island: the volume as its keys change it, the charger going in or out, a
//! battery running low, a Bluetooth device that connects and Do Not Disturb. Each comes in,
//! stays a moment, and what was there before comes back. A part of `island.rs`, which moves the
//! pill; this says which notice shows for how long, and draws it.

use std::time::{Duration, Instant};

use tiny_skia::{Color, PathBuilder, Pixmap};

use super::{
    Action, Content, GROWN, Island, Kind, Pill, SECOND, SMALL_TEXT, Spring, TALL, TEXT, TITLE_TEXT,
    between, colour, rest, round_line,
};
use crate::devices;
use crate::render::{Canvas, fill_rounded, paint};
use crate::status::{self, Battery};
use crate::volume::Level;

/// How long the volume stays after the last press, and the others, which have more to read.
const VOLUME_STAYS: Duration = Duration::from_millis(1500);
const STAYS: Duration = Duration::from_millis(2500);
/// How much longer one stays for the pointer on it, once, so there's time to click it.
const WAITS: Duration = Duration::from_secs(2);
/// The charges at which a battery is said to run low, in percent.
const LOW: [u8; 2] = [20, 10];

/// At rest, in units: where a sign's middle is, where what's beside it starts, how far the text
/// keeps from the pill's end, and the room for "100%", which is kept whatever the number so the
/// line beside it doesn't twitch.
const SIGN: f32 = 17.5;
const FROM: f32 = 35.0;
const END: f32 = 10.0;
const PERCENT: f32 = 30.0;
/// A device's name isn't cut shorter than this for its charge, nor shown any shorter.
const NAME_LEAST: f32 = 44.0;
/// The volume's pill, its line's thickness, and the least a line is worth drawing in.
const VOLUME_WIDE: f32 = 150.0;
const LINE: f32 = 4.0;
const LINE_LEAST: f32 = 18.0;
/// The other pills that say only a word or a number.
const WIDE: f32 = super::FIGURE;
/// The most a device's name asks for.
const NAME: f32 = 170.0;
/// Grown, where a sign's middle is, how much bigger it is, and where the rest starts and ends.
const GROWN_SIGN: f32 = 44.0;
const GROWN_SIZE: f32 = 2.0;
const GROWN_FROM: f32 = 82.0;
const GROWN_END: f32 = 24.0;
/// In a circle, where there's no room beside the sign, the charge or volume goes round it.
const RING: f32 = 10.3;
const RING_LINE: f32 = 2.0;
const IN_RING: f32 = 0.56;
const IN_CIRCLE: f32 = 0.8;

const GREEN: (u8, u8, u8) = (90, 210, 110);
const RED: (u8, u8, u8) = (255, 85, 75);
const INDIGO: (u8, u8, u8) = (134, 131, 255);
const GREY: (u8, u8, u8) = (152, 152, 157);
const PLAIN: (u8, u8, u8) = (255, 255, 255);

/// Something that has just happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The volume is another, by its keys or another program.
    Volume(Level),
    /// The power adapter went in or out, or the battery is running low.
    Battery { percent: u8, power: Power },
    /// A Bluetooth device has connected.
    Connected {
        name: String,
        kind: devices::Kind,
        charge: Option<u8>,
    },
    /// Do Not Disturb was switched on or off.
    Focus(bool),
}

/// What happened to the power.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    PluggedIn,
    Unplugged,
    Low,
}

/// What a click on a notice opens: the sound menu, or a page of Windows' settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    Sound,
    Battery,
    Bluetooth,
    Focus,
}

impl Notice {
    pub fn connected(device: devices::Device) -> Self {
        Notice::Connected {
            name: device.name,
            kind: device.kind,
            charge: device.battery,
        }
    }

    fn is_volume(&self) -> bool {
        matches!(self, Notice::Volume(_))
    }

    fn stays(&self) -> Duration {
        if self.is_volume() {
            VOLUME_STAYS
        } else {
            STAYS
        }
    }

    pub(super) fn opens(&self) -> Opens {
        match self {
            Notice::Volume(_) => Opens::Sound,
            Notice::Battery { .. } => Opens::Battery,
            Notice::Connected { .. } => Opens::Bluetooth,
            Notice::Focus(_) => Opens::Focus,
        }
    }

    /// Whether `other` says the same thing with another value, which the pill takes on where it
    /// is; anything else fades in over it.
    pub(super) fn goes_on_as(&self, other: &Notice) -> bool {
        match (self, other) {
            (Notice::Connected { name, .. }, Notice::Connected { name: other, .. }) => {
                name == other
            }
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// The colour the glass takes on from it.
    pub(super) fn glows(&self) -> Option<(u8, u8, u8)> {
        match self {
            Notice::Battery { power, .. } => Some(match power {
                Power::PluggedIn => GREEN,
                Power::Low => RED,
                Power::Unplugged => return None,
            }),
            Notice::Focus(true) => Some(INDIGO),
            _ => None,
        }
    }

    /// How full it says something is, 0 to 1, and the colour of that.
    fn fill(&self, volume: f32) -> Option<(f32, (u8, u8, u8))> {
        match self {
            Notice::Volume(level) => Some((volume, if level.muted { GREY } else { PLAIN })),
            Notice::Battery { percent, power } => {
                Some((f32::from(*percent) / 100.0, power.colour(*percent)))
            }
            _ => None,
        }
    }
}

impl Power {
    /// As the menu bar's battery: green while plugged in, red when nearly empty.
    fn colour(self, percent: u8) -> (u8, u8, u8) {
        match self {
            Power::PluggedIn => GREEN,
            _ if percent <= LOW[0] => RED,
            _ => PLAIN,
        }
    }
}

/// Which notice shows, and until when.
pub struct Notices {
    now: Option<(Notice, Instant)>,
    /// One that came while the volume was showing, which isn't interrupted.
    next: Option<Notice>,
    /// It has stayed longer because the pointer is on it.
    waited: bool,
    /// Where the volume's line stands, in percent: it glides to the level.
    line: Spring,
}

impl Notices {
    pub(super) fn new() -> Self {
        Self {
            now: None,
            next: None,
            waited: false,
            line: Spring::new(0.0, 0.25),
        }
    }

    pub(super) fn showing(&self) -> Option<&Notice> {
        self.now.as_ref().map(|(notice, _)| notice)
    }

    /// Takes in `notice` at `now`. Returns how long it is until `over` is to be asked.
    fn show(&mut self, notice: Notice, now: Instant) -> Duration {
        if let Some((showing, until)) = &self.now
            && showing.is_volume()
            && !notice.is_volume()
            && *until > now
        {
            let left = *until - now;
            self.next = Some(notice);
            return left;
        }
        if let Notice::Volume(level) = &notice {
            let goes_on = self.showing().is_some_and(Notice::is_volume);
            self.line.aim(f32::from(level.percent));
            // It doesn't swing past its level.
            self.line.loose = false;
            if !goes_on {
                self.line.land();
            }
        }
        let stays = notice.stays();
        self.now = Some((notice, now + stays));
        self.waited = false;
        stays
    }

    /// The time is up, unless the pointer is `on_it` or it was told of again since. Returns how
    /// long until this is to be asked again; None once there's nothing left to show.
    fn over(&mut self, now: Instant, on_it: bool) -> Option<Duration> {
        let (_, until) = self.now.as_mut()?;
        if *until > now {
            return Some(*until - now);
        }
        if on_it && !std::mem::replace(&mut self.waited, true) {
            *until = now + WAITS;
            return Some(WAITS);
        }
        self.now = None;
        let next = self.next.take()?;
        Some(self.show(next, now))
    }

    /// The pointer has left: one that only stayed for it goes, and the one that waited its turn
    /// comes. The timer that was to end the first is still running, and asks again.
    pub(super) fn let_go(&mut self) {
        if std::mem::take(&mut self.waited) {
            self.now = None;
            if let Some(next) = self.next.take() {
                self.show(next, Instant::now());
            }
        }
    }

    pub(super) fn settled(&self) -> bool {
        self.line.settled()
    }

    pub(super) fn step(&mut self, elapsed: f32) {
        self.line.step(elapsed);
    }
}

/// What's been seen of the power, to tell what has just happened to it.
#[derive(Default)]
pub struct PowerSeen {
    plugged_in: Option<bool>,
    percent: Option<u8>,
    /// The lowest of `LOW` that was told of, or passed before Macbar started, since the battery
    /// was last charged.
    told: Option<u8>,
}

impl PowerSeen {
    /// The charge as last seen.
    pub fn percent(&self) -> Option<u8> {
        self.percent
    }

    /// Takes in a new reading. Returns what's to be said of it, which is nothing the first time.
    /// A low battery that can't be shown now is told of when it can.
    pub fn read(&mut self, power: Option<status::Power>, can_show: bool) -> Option<Notice> {
        let first = self.percent.is_none();
        self.percent = power.map(|power| power.battery.percent);
        let power = power?;
        let percent = power.battery.percent;
        let before = self.plugged_in;
        self.plugged_in = power.plugged_in.or(before);
        let plugged_in = self.plugged_in == Some(true) || power.battery.charging;
        let says = |power| Some(Notice::Battery { percent, power });
        if plugged_in {
            self.told = None;
            return says(Power::PluggedIn).filter(|_| before == Some(false));
        }
        let low = LOW.into_iter().rev().find(|&low| percent <= low);
        let sinks = low.is_some_and(|low| self.told.is_none_or(|told| low < told));
        if sinks && (first || can_show) {
            self.told = low;
            if !first {
                return says(Power::Low);
            }
        }
        says(Power::Unplugged).filter(|_| before == Some(true))
    }
}

impl Island {
    /// Shows `notice` for its moment. Returns in how many milliseconds `notice_over` is to be
    /// asked whether that has passed.
    pub fn show_notice(&mut self, notice: Notice) -> u32 {
        self.song_yields();
        // What's under the pointer stays, but for the volume, which the user has just asked for:
        // that has its place for a moment, unless a song's line is being dragged.
        let open = matches!(self.over, Some(Kind::Timer | Kind::Song));
        if notice.is_volume() && open && !self.dragging() {
            self.before = self.over.replace(Kind::Notice);
        }
        let stays = self.notices.show(notice, Instant::now());
        self.set_off();
        milliseconds(stays)
    }

    /// The same moment has passed. Returns when to ask again, None if there's no notice any more.
    pub fn notice_over(&mut self) -> Option<u32> {
        let on_it = self.inside && self.over == Some(Kind::Notice);
        self.notices.over(Instant::now(), on_it).map(milliseconds)
    }

    /// Takes the notice away: it was clicked.
    pub fn drop_notice(&mut self) {
        (self.notices.now, self.notices.next) = (None, None);
    }

    /// The volume can't be set after all: takes away what said so.
    pub fn drop_volume(&mut self) {
        if self.notices.showing().is_some_and(Notice::is_volume) {
            self.drop_notice();
        }
    }

    /// Whether a notice would show at `place`: at the least its sign has room.
    pub fn shows_notices(&self, place: &super::Place) -> bool {
        self.on && place.room.is_some() && rest(TALL, TALL, false, self.room(place)).is_some()
    }

    /// Goes straight to where it's moving to, for while no frames are drawn.
    pub fn land(&mut self) {
        if self.moving {
            self.arrive();
            self.step(0.0);
        }
    }

    /// Has everything that moves be where it's going.
    pub(super) fn arrive(&mut self) {
        for spring in [
            &mut self.wide,
            &mut self.tall,
            &mut self.seen,
            &mut self.bubble,
            &mut self.notices.line,
        ] {
            spring.land();
        }
        self.play.land();
        self.turn = 1.0;
    }

    /// The island's picture once it's still, and where its top left corner goes on the screen.
    #[cfg(test)]
    pub fn landed(mut self) -> Option<(Pixmap, f32, f32)> {
        self.land();
        let (picture, middle) = self.render()?;
        let half = (self.place.monitor.right - self.place.monitor.left) / 2;
        let top = (super::TOP * self.scale).round();
        Some((picture, (half - middle) as f32, top))
    }

    /// How wide `notice` would like to be at rest, and the least it can say anything in.
    pub(super) fn notice_wants(&self, notice: &Notice) -> (f32, f32) {
        match notice {
            Notice::Volume(_) => (VOLUME_WIDE, FROM + PERCENT + END),
            Notice::Battery { .. } | Notice::Focus(_) => (WIDE, FROM + PERCENT + END),
            Notice::Connected { name, charge, .. } => {
                let name = self.long(name).min(NAME);
                let charge = charge.map_or(0.0, |_| PERCENT + 4.0);
                // Without the room for both, the charge goes first.
                let least = FROM + END + name.min(NAME_LEAST);
                (FROM + END + name + charge, least)
            }
        }
    }

    fn long(&self, text: &str) -> f32 {
        let words = self.words(text, TEXT, true, 600.0);
        words.map_or(0.0, |words| words.1 / self.scale)
    }

    /// The sign, which moves from its place in a circle to the ones at rest and grown.
    pub(super) fn paint_notice_sign(&self, canvas: &mut Pixmap, notice: &Notice, pill: &Pill) {
        let s = self.scale;
        let out = ((pill.width / s - TALL) / 24.0).clamp(0.0, 1.0);
        let fill = notice.fill(self.notices.line.at / 100.0);
        let small = if fill.is_some() { IN_RING } else { IN_CIRCLE };
        let beside = |in_circle, at_rest, grown| {
            between(between(in_circle, at_rest, out), grown, pill.growth)
        };
        let cx = pill.left + beside(TALL / 2.0, SIGN, GROWN_SIGN) * s;
        let cy = pill.height / 2.0;
        if let Some((share, ink)) = fill.filter(|_| out < 1.0) {
            draw_ring(canvas, (cx, cy), s, share, ink, 1.0 - out);
        }
        draw_sign(canvas, notice, cx, cy, beside(small, 0.95, GROWN_SIZE) * s);
    }

    /// What's beside the sign at rest: the level, a number, a name, or on and off.
    pub(super) fn paint_notice_rest(&self, canvas: &mut Pixmap, notice: &Notice, pill: &Pill) {
        let s = self.scale;
        let (middle, right) = (TALL / 2.0 * s, pill.left + pill.width);
        let end = (right - END * s, middle);
        let at_end = |canvas: &mut Pixmap, text: &str, ink, opacity| {
            if let Some(words) = self.words(text, SMALL_TEXT, true, 80.0) {
                self.write(canvas, &words, end, true, Some(ink), opacity);
            }
        };
        match notice {
            Notice::Volume(level) => {
                let opacity = if level.muted { 0.55 } else { 1.0 };
                at_end(canvas, &format!("{}%", level.percent), PLAIN, opacity);
                let from = pill.left + FROM * s;
                let to = right - (END + PERCENT + 6.0) * s;
                if to - from >= LINE_LEAST * s {
                    self.paint_level_line(canvas, notice, (from, to), middle, LINE * s);
                }
            }
            Notice::Battery { percent, power } => {
                at_end(canvas, &format!("{percent}%"), power.colour(*percent), 1.0);
            }
            Notice::Connected { name, charge, .. } => {
                let mut most = self.rest.width - FROM - END;
                let beside = most - PERCENT - 4.0;
                let fits = beside >= self.long(name).min(NAME_LEAST);
                if let Some(charge) = charge.filter(|_| fits) {
                    let ink = charge_colour(charge);
                    at_end(canvas, &format!("{charge}%"), ink, 0.75);
                    most = beside;
                }
                if let Some(name) = self.words(name, TEXT, true, most) {
                    let at = (pill.left + FROM * s, middle);
                    self.write(canvas, &name, at, false, None, 1.0);
                }
            }
            Notice::Focus(on) => {
                let (text, ink) = if *on { ("On", INDIGO) } else { ("Off", GREY) };
                at_end(canvas, text, ink, 1.0);
            }
        }
    }

    /// The same once the pill has grown, with room to say it in full.
    pub(super) fn paint_notice_grown(&self, canvas: &mut Pixmap, notice: &Notice, pill: &Pill) {
        let s = self.scale;
        let (middle, right) = (pill.height / 2.0, pill.left + pill.width);
        let (first, second, ink) = match notice {
            Notice::Volume(level) => {
                let opacity = if level.muted { 0.55 } else { 1.0 };
                let percent = format!("{}%", level.percent);
                if let Some(words) = self.words(&percent, 20.0, true, 80.0) {
                    let at = (right - GROWN_END * s, middle);
                    self.write(canvas, &words, at, true, None, opacity);
                }
                let across = (pill.left + GROWN_FROM * s, right - (GROWN_END + 62.0) * s);
                let share = self.notices.line.at / 100.0;
                let ink = if level.muted { GREY } else { PLAIN };
                return super::live::gauge(canvas, across, (middle, 26.0), s, share, ink);
            }
            Notice::Battery { percent, power } => {
                let (first, ink) = match power {
                    Power::PluggedIn => ("Plugged In", GREEN),
                    Power::Unplugged => ("On Battery", power.colour(*percent)),
                    Power::Low => ("Low Battery", RED),
                };
                if let Some(words) = self.words(first, TITLE_TEXT, true, 160.0) {
                    let at = (pill.left + GROWN_FROM * s, middle - 14.0 * s);
                    self.write(canvas, &words, at, false, None, 1.0);
                }
                if let Some(words) = self.words(&format!("{percent}%"), 20.0, true, 80.0) {
                    let at = (right - GROWN_END * s, middle - 14.0 * s);
                    self.write(canvas, &words, at, true, Some(ink), 1.0);
                }
                let across = (pill.left + GROWN_FROM * s, right - GROWN_END * s);
                let share = f32::from(*percent) / 100.0;
                return super::live::gauge(
                    canvas,
                    across,
                    (middle + 14.0 * s, 18.0),
                    s,
                    share,
                    ink,
                );
            }
            Notice::Connected { name, charge, .. } => {
                // Its charge in a ring at the end.
                if let Some(charge) = charge {
                    let at = (right - 42.0 * s, middle);
                    let ink = if *charge <= LOW[0] { RED } else { GREEN };
                    charge_ring(canvas, at, s, f32::from(*charge) / 100.0, ink);
                    if let Some(words) = self.words(&charge.to_string(), TEXT, true, 40.0) {
                        let x = at.0 - words.1 / 2.0;
                        self.write(canvas, &words, (x, middle), false, None, 1.0);
                    }
                }
                (name.as_str(), "Connected".to_owned(), PLAIN)
            }
            Notice::Focus(on) => {
                let second = if *on { "On" } else { "Off" };
                ("Do Not Disturb", second.to_owned(), PLAIN)
            }
        };
        let ring = matches!(
            notice,
            Notice::Connected {
                charge: Some(_),
                ..
            }
        );
        let most = self.grown - GROWN_FROM - if ring { 74.0 } else { GROWN_END };
        let x = pill.left + GROWN_FROM * s;
        if let Some(words) = self.words(first, TITLE_TEXT, true, most) {
            self.write(canvas, &words, (x, middle - 9.0 * s), false, None, 1.0);
        }
        let opacity = if ink == PLAIN { SECOND } else { 1.0 };
        if let Some(words) = self.words(&second, SMALL_TEXT, false, most) {
            let at = (x, middle + 9.0 * s);
            self.write(canvas, &words, at, false, Some(ink), opacity);
        }
    }

    /// The volume's line from `from` to `to`, `thick` pixels high, as full as the sound is loud.
    fn paint_level_line(
        &self,
        canvas: &mut Pixmap,
        notice: &Notice,
        (from, to): (f32, f32),
        cy: f32,
        thick: f32,
    ) {
        let Some((share, ink)) = notice.fill(self.notices.line.at / 100.0) else {
            return;
        };
        // On whole pixels, so its edges are sharp.
        let (from, thick) = (from.round(), thick.round().max(2.0));
        let (wide, top) = (to.round() - from, (cy - thick / 2.0).round());
        let track = colour(PLAIN, 0.25);
        fill_rounded(canvas, from, top, wide, thick, thick / 2.0, track);
        let full = wide * share.clamp(0.0, 1.0);
        if full >= 0.5 {
            // Its end is as round as the track's, however short it is.
            let full = full.max(thick);
            fill_rounded(
                canvas,
                from,
                top,
                full,
                thick,
                thick / 2.0,
                colour(ink, 1.0),
            );
        }
    }

    /// Whether going from what the pill shows to `main` is a change to something else, which
    /// fades in, and not to another value of the same.
    pub(super) fn turns_to(&self, main: &Content) -> bool {
        match (&self.main, main) {
            (Some(Content::Notice(old)), Content::Notice(new)) => !old.goes_on_as(new),
            (old, new) => old.as_ref().map(Content::kind) != Some(new.kind()),
        }
    }
}

impl Notice {
    pub(super) fn action(&self) -> Action {
        Action::Open(self.opens())
    }
}

/// Windows' timers can go off a little early.
fn milliseconds(wait: Duration) -> u32 {
    wait.as_millis() as u32 + 20
}

fn charge_colour(percent: u8) -> (u8, u8, u8) {
    if percent <= LOW[0] { RED } else { PLAIN }
}

/// The sign for `notice`, centred on `(cx, cy)`, as the menu bar draws it on black.
fn draw_sign(canvas: &mut Pixmap, notice: &Notice, cx: f32, cy: f32, s: f32) {
    crate::theme::in_look(true, || match notice {
        Notice::Volume(level) => {
            let left = cx - crate::glyphs::SPEAKER / 2.0 * s;
            let shown = status::Volume {
                muted: level.silent(),
                ..level.volume()
            };
            crate::menubar::draw_volume(canvas, left, cy, s, shown);
        }
        Notice::Battery { percent, power } => {
            // The battery and its tip are 23.8 wide; the other signs are smaller.
            let s = 0.86 * s;
            let battery = Battery {
                percent: *percent,
                charging: *power == Power::PluggedIn,
            };
            crate::menubar::draw_battery(canvas, cx - 11.9 * s, cy, s, battery);
        }
        Notice::Connected { kind, .. } => {
            crate::glyphs::device(canvas, *kind, cx, cy, s, Color::WHITE);
        }
        Notice::Focus(on) => {
            let ink = colour(if *on { INDIGO } else { GREY }, 1.0);
            crate::control::draw_moon(canvas, cx, cy, s, ink);
        }
    });
}

/// A device's charge as a ring, bigger than those round a sign.
fn charge_ring(canvas: &mut Pixmap, (cx, cy): (f32, f32), s: f32, share: f32, ink: (u8, u8, u8)) {
    for (share, ink) in [(1.0, colour(ink, 0.26)), (share, colour(ink, 1.0))] {
        let mut path = PathBuilder::new();
        crate::render::arc(&mut path, cx, cy, 20.0 * s, 90.0, 90.0 - 360.0 * share, 64);
        if let Some(path) = path.finish() {
            canvas.stroke_shape(&path, &paint(ink), &round_line(4.6 * s));
        }
    }
}

/// A ring round a circle's sign, lit clockwise from the top as far as `share`.
fn draw_ring(
    canvas: &mut Pixmap,
    (cx, cy): (f32, f32),
    s: f32,
    share: f32,
    ink: (u8, u8, u8),
    opacity: f32,
) {
    let mut line = |share: f32, ink| {
        let mut path = PathBuilder::new();
        crate::render::arc(&mut path, cx, cy, RING * s, 90.0, 90.0 - 360.0 * share, 48);
        if let Some(path) = path.finish() {
            canvas.stroke_shape(&path, &paint(ink), &round_line(RING_LINE * s));
        }
    };
    line(1.0, colour(PLAIN, 0.24 * opacity));
    if share > 0.005 {
        line(share.min(1.0), colour(ink, opacity));
    }
}

const _: () = assert!(GROWN_FROM + GROWN_END < GROWN.0);

#[cfg(test)]
pub mod tests {
    use super::super::tests::{at, call, click, film, free, island, minute, open, point};
    use super::super::tests::{settle, shown, song, tell};
    use super::super::{GAP, GROWN, LINGER};
    use super::*;
    use crate::render::blit;

    pub fn volume(percent: u8) -> Notice {
        Notice::Volume(Level {
            percent,
            muted: false,
        })
    }

    fn muted(percent: u8) -> Notice {
        Notice::Volume(Level {
            percent,
            muted: true,
        })
    }

    fn battery(percent: u8, power: Power) -> Notice {
        Notice::Battery { percent, power }
    }

    fn buds(charge: Option<u8>) -> Notice {
        Notice::Connected {
            name: "Pixel Buds Pro".to_owned(),
            kind: devices::Kind::Headphones,
            charge,
        }
    }

    /// Every notice, by the name of its picture.
    fn every() -> Vec<(&'static str, Notice)> {
        let long = Notice::Connected {
            name: "Logitech MX Master 3S for Business".to_owned(),
            kind: devices::Kind::Mouse,
            charge: Some(15),
        };
        vec![
            ("volume 64", volume(64)),
            ("volume 6", volume(6)),
            ("volume 100", volume(100)),
            ("muted", muted(40)),
            ("nothing left", muted(0)),
            ("plugged in", battery(64, Power::PluggedIn)),
            ("unplugged", battery(64, Power::Unplugged)),
            ("low", battery(20, Power::Low)),
            ("nearly empty", battery(10, Power::Low)),
            ("headphones", buds(Some(82))),
            ("no charge told", buds(None)),
            ("a long name", long),
            ("focus on", Notice::Focus(true)),
            ("focus off", Notice::Focus(false)),
        ]
    }

    /// Shows `notice` as the Dock does.
    fn notice(island: &mut Island, notice: Notice, place: super::super::Place) {
        island.show_notice(notice);
        tell(island, None, None, place);
    }

    /// Its time is up, as Windows' timer says.
    fn time_is_up(island: &mut Island) -> Option<u32> {
        if let Some((_, until)) = &mut island.notices.now {
            *until = Instant::now();
        }
        island.notice_over()
    }

    fn power(plugged_in: Option<bool>, percent: u8) -> Option<status::Power> {
        let charging = plugged_in == Some(true) && percent < 100;
        Some(status::Power {
            battery: Battery { percent, charging },
            plugged_in,
            seconds_left: None,
        })
    }

    #[test]
    fn the_newest_shows_and_the_volume_is_not_interrupted() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let ms = Duration::from_millis;
        let mut notices = Notices::new();
        assert_eq!(notices.show(Notice::Focus(true), start), STAYS);
        assert_eq!(notices.show(buds(None), at(100)), STAYS);
        assert_eq!(notices.showing(), Some(&buds(None)), "the newest");
        assert_eq!(notices.show(volume(50), at(200)), VOLUME_STAYS);
        assert_eq!(notices.showing(), Some(&volume(50)));
        // Others wait until the volume is done, the newest of them only.
        assert_eq!(notices.show(Notice::Focus(false), at(300)), ms(1400));
        assert_eq!(notices.show(battery(20, Power::Low), at(400)), ms(1300));
        assert_eq!(notices.showing(), Some(&volume(50)));
        // Each press starts its time afresh.
        assert_eq!(notices.show(volume(52), at(1000)), VOLUME_STAYS);
        assert_eq!(notices.over(at(1700), false), Some(ms(800)));
        assert_eq!(notices.over(at(2500), false), Some(STAYS));
        assert_eq!(notices.showing(), Some(&battery(20, Power::Low)));
        assert_eq!(notices.over(at(5000), false), None);
        assert_eq!(notices.showing(), None);
        assert_eq!(notices.over(at(5001), false), None);
    }

    #[test]
    fn it_stays_a_little_for_the_pointer_and_no_longer() {
        let start = Instant::now();
        let mut notices = Notices::new();
        notices.show(volume(50), start);
        let mut now = start + VOLUME_STAYS;
        assert_eq!(notices.over(now, true), Some(WAITS));
        now += WAITS;
        assert_eq!(notices.over(now, true), None, "it isn't kept for good");
        // Once the pointer has left it goes at once, but not before its own time.
        notices.show(volume(50), start);
        notices.let_go();
        assert!(notices.showing().is_some());
        notices.over(start + VOLUME_STAYS, true);
        notices.let_go();
        assert!(notices.showing().is_none());
        // What waited its turn meanwhile comes now, and isn't left for some later time.
        let now = Instant::now();
        notices.show(volume(50), now);
        notices.show(battery(64, Power::PluggedIn), now);
        notices.over(now + VOLUME_STAYS, true);
        notices.let_go();
        assert_eq!(notices.showing(), Some(&battery(64, Power::PluggedIn)));
        assert!(notices.next.is_none());
    }

    #[test]
    fn the_charger_is_told_of_only_as_it_goes_in_or_out() {
        let mut seen = PowerSeen::default();
        assert_eq!(seen.read(power(Some(true), 50), true), None, "at the start");
        assert_eq!(seen.read(power(Some(true), 51), true), None);
        let unplugged = Some(battery(51, Power::Unplugged));
        assert_eq!(seen.read(power(Some(false), 51), true), unplugged);
        assert_eq!(seen.read(power(Some(false), 50), true), None);
        // Windows doesn't always know.
        assert_eq!(seen.read(power(None, 50), true), None);
        let plugged_in = Some(battery(50, Power::PluggedIn));
        assert_eq!(seen.read(power(Some(true), 50), true), plugged_in);
        // A computer without a battery.
        let mut seen = PowerSeen::default();
        assert_eq!((seen.read(None, true), seen.percent()), (None, None));
        assert_eq!(seen.read(None, true), None);
    }

    #[test]
    fn a_battery_is_low_once_at_a_fifth_and_once_at_a_tenth() {
        let told = |seen: &mut PowerSeen, plugged_in, charges: &[u8]| -> Vec<u8> {
            let low = |&percent: &u8| match seen.read(power(Some(plugged_in), percent), true) {
                Some(Notice::Battery {
                    percent,
                    power: Power::Low,
                }) => Some(percent),
                _ => None,
            };
            charges.iter().filter_map(low).collect()
        };
        let mut seen = PowerSeen::default();
        let down = [22, 21, 20, 19, 20, 11, 10, 11, 10, 9, 3];
        assert_eq!(told(&mut seen, false, &down), [20, 10]);
        // Charged a little, it can run low again.
        assert!(told(&mut seen, true, &[3, 15]).is_empty());
        assert_eq!(told(&mut seen, false, &[15, 14, 9]), [15, 9]);
        // The PC slept through the first of the two: the second alone.
        let mut seen = PowerSeen::default();
        assert_eq!(told(&mut seen, false, &[30, 8, 7]), [8]);
        // Low from the start is no news, but the tenth is.
        let mut seen = PowerSeen::default();
        assert_eq!(told(&mut seen, false, &[15, 14, 10]), [10]);
    }

    #[test]
    fn a_low_battery_behind_a_film_is_told_of_after_it() {
        let mut seen = PowerSeen::default();
        seen.read(power(Some(false), 30), true);
        assert_eq!(seen.read(power(Some(false), 20), false), None);
        assert_eq!(seen.read(power(Some(false), 19), false), None);
        let low = Some(battery(19, Power::Low));
        assert_eq!(seen.read(power(Some(false), 19), true), low);
        assert_eq!(seen.read(power(Some(false), 18), true), None);
    }

    #[test]
    fn a_notice_goes_before_the_song_and_the_timer_and_gives_them_back() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Timer), Some(Kind::Song)));
        assert!(island.show_notice(volume(40)) >= 1500);
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Notice), Some(Kind::Timer)));
        assert_eq!(time_is_up(&mut island), None);
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Timer), Some(Kind::Song)));
        // With nothing else to show, it leaves nothing behind.
        let mut island = self::island(1.0);
        notice(&mut island, Notice::Focus(true), open());
        settle(&mut island);
        assert_eq!(shown(&island), (Some(Kind::Notice), None));
        time_is_up(&mut island);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert!(!island.visible && island.picture.is_none() && island.told().is_none());
    }

    #[test]
    fn who_waits_for_the_user_goes_before_a_notice() {
        for prompt in [true, false] {
            let mut island = island(1.0);
            let waits = || Some(call("Slack", prompt));
            tell(&mut island, waits(), minute(), open());
            island.show_notice(volume(40));
            tell(&mut island, waits(), minute(), open());
            settle(&mut island);
            assert_eq!(shown(&island), (Some(Kind::Call), Some(Kind::Notice)));
        }
    }

    #[test]
    fn nothing_shows_over_a_film_or_while_the_island_is_off() {
        let mut island = island(1.0);
        notice(&mut island, volume(40), film());
        settle(&mut island);
        assert_eq!(shown(&island), (None, None));
        assert!(!island.shows_notices(&film()) && island.shows_notices(&open()));
        island.set_on(false);
        notice(&mut island, volume(40), open());
        settle(&mut island);
        assert_eq!(shown(&island), (None, None));
        assert!(!island.shows_notices(&open()));
    }

    #[test]
    fn with_less_room_it_says_less_and_never_reaches_the_bars_items() {
        for (name, what) in every() {
            for scale in [1.0, 1.5] {
                for room in 0..130 {
                    let mut island = island(scale);
                    let place = free(300.0 * scale, room as f32 * scale);
                    notice(&mut island, what.clone(), place);
                    let fits = island.shows_notices(&place);
                    assert_eq!(island.span().is_some(), fits, "{name} in {room}");
                    if let Some((_, right)) = island.span() {
                        assert!(right <= 800.0 + room as f32 * scale, "{name} in {room}");
                    }
                    settle(&mut island);
                    assert_eq!(island.visible, fits);
                }
            }
        }
    }

    #[test]
    fn a_device_loses_its_charge_before_its_name() {
        let wide = |charge, room| {
            let mut island = island(1.0);
            notice(&mut island, buds(charge), free(room, room));
            island.rest.width
        };
        // In less room than both take there's still the name, as wide as without a charge.
        assert!(wide(Some(82), 400.0) > wide(None, 400.0) + PERCENT);
        for room in [50.0, 60.0, 70.0] {
            assert!(wide(Some(82), room) > TALL);
            assert_eq!(
                wide(Some(82), room),
                wide(None, room).max(2.0 * (room - super::super::CLEAR))
            );
        }
    }

    #[test]
    fn each_press_shows_at_once_without_moving_the_pill() {
        let mut island = island(1.0);
        notice(&mut island, volume(50), open());
        settle(&mut island);
        let wide = island.rest.width;
        for percent in [52, 54, 9, 100] {
            island.show_notice(volume(percent));
            tell(&mut island, None, None, open());
            assert_eq!(island.notices.showing(), Some(&volume(percent)));
            assert!(
                island.leaving.is_none(),
                "it doesn't fade from one to the next"
            );
            assert_eq!(island.wide.target, wide);
            // The line gets there without going past it.
            let from = island.notices.line.at;
            while !island.settled() {
                island.step(1.0 / 60.0);
                let (least, most) = (from.min(percent.into()), from.max(percent.into()));
                let line = island.notices.line.at;
                assert!(line >= least - 0.01 && line <= most + 0.01, "{line}");
            }
            assert_eq!(island.notices.line.at, f32::from(percent));
        }
        // Another notice fades in over it.
        time_is_up(&mut island);
        notice(&mut island, Notice::Focus(true), open());
        assert!(island.leaving.is_some());
    }

    #[test]
    fn nothing_is_drawn_for_a_press_that_changes_nothing() {
        let mut island = island(1.0);
        notice(&mut island, volume(100), open());
        settle(&mut island);
        island.picture.as_mut().unwrap().0.fill(Color::TRANSPARENT);
        notice(&mut island, volume(100), open());
        assert!(island.settled(), "no frames are asked for");
        let same = &island.picture.as_ref().unwrap().0;
        assert!(same.data().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn the_first_level_does_not_grow_from_an_old_one() {
        let mut island = island(1.0);
        notice(&mut island, volume(20), open());
        settle(&mut island);
        time_is_up(&mut island);
        tell(&mut island, None, None, open());
        settle(&mut island);
        notice(&mut island, volume(80), open());
        assert_eq!(island.notices.line.at, 80.0);
    }

    #[test]
    fn a_click_opens_what_the_notice_is_about() {
        for (_, what) in every() {
            let mut island = island(1.0);
            let opens = what.opens();
            notice(&mut island, what, open());
            settle(&mut island);
            assert_eq!(click(&mut island, 0.0, 12.0), Some(Action::Open(opens)));
            point(&mut island, 0.0, 12.0);
            assert_eq!((island.wide.at, island.tall.at), GROWN);
            assert_eq!(click(&mut island, 100.0, 60.0), Some(Action::Open(opens)));
            island.drop_notice();
            tell(&mut island, None, None, open());
            island.shrink(true);
            assert!(
                island.settled() && !island.visible,
                "gone before a menu opens"
            );
        }
    }

    #[test]
    fn the_volume_takes_the_place_of_a_song_under_the_pointer_and_others_do_not() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        point(&mut island, 0.0, 12.0);
        notice(&mut island, buds(None), open());
        settle(&mut island);
        assert_eq!(shown(&island).0, Some(Kind::Song));
        notice(&mut island, volume(40), open());
        settle(&mut island);
        assert_eq!(shown(&island).0, Some(Kind::Notice));
        assert_eq!(island.tall.at, GROWN.1, "as big as the pointer has it");
        // Its time and the little the pointer gives it: then the song again, still grown.
        assert!(time_is_up(&mut island).is_some());
        assert_eq!(time_is_up(&mut island), None);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert_eq!(shown(&island).0, Some(Kind::Song));
        assert_eq!(island.tall.at, GROWN.1);
    }

    #[test]
    fn the_volume_gives_back_what_was_open_and_keeps_open_what_was_kept() {
        let heard = |island: &mut Island, timer: Option<(String, bool)>| {
            island.show_notice(volume(40));
            tell(island, None, timer.clone(), open());
            settle(island);
            assert_eq!(shown(island).0, Some(Kind::Notice));
            while time_is_up(island).is_some() {}
            tell(island, None, timer, open());
            settle(island);
        };
        // The song in the bubble beside a timer, under the pointer.
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, minute(), open());
        settle(&mut island);
        let bubble = island.rest.width / 2.0 + GAP + TALL / 2.0;
        point(&mut island, bubble, 12.0);
        heard(&mut island, minute());
        assert_eq!(shown(&island).0, Some(Kind::Song), "not the timer");
        island.leave();
        settle(&mut island);
        assert_eq!(
            (shown(&island).0, island.tall.at),
            (Some(Kind::Timer), TALL)
        );
        // Kept open by a click with the pointer elsewhere, and paused a while ago.
        let mut island = self::island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        point(&mut island, 0.0, 12.0);
        island.keep_open();
        island.leave();
        island.set_song(Some(song(false)));
        island.paused_at = Instant::now().checked_sub(LINGER);
        heard(&mut island, None);
        assert_eq!((shown(&island).0, island.kept()), (Some(Kind::Song), true));
        assert_eq!(island.tall.at, GROWN.1);
        // Nobody's pointer is on it, so the volume goes in its own time.
        island.show_notice(volume(50));
        tell(&mut island, None, None, open());
        assert_eq!(time_is_up(&mut island), None);
        tell(&mut island, None, None, open());
        settle(&mut island);
        // A click elsewhere while the volume shows lets go of both.
        island.show_notice(volume(60));
        tell(&mut island, None, None, open());
        island.let_close();
        assert_eq!(time_is_up(&mut island), None);
        tell(&mut island, None, None, open());
        settle(&mut island);
        assert!(!island.has_song() && !island.visible);
    }

    #[test]
    fn a_volume_that_could_not_be_set_goes_at_once() {
        let mut island = island(1.0);
        notice(&mut island, volume(40), open());
        island.drop_volume();
        assert!(island.notices.showing().is_none());
        island.show_notice(buds(None));
        island.drop_volume();
        assert!(island.notices.showing().is_some(), "the others stay");
    }

    #[test]
    fn while_no_frames_are_drawn_it_is_there_at_once() {
        let mut island = island(1.0);
        island.set_song(Some(song(true)));
        tell(&mut island, None, None, open());
        settle(&mut island);
        notice(&mut island, volume(40), open());
        island.land();
        assert!(island.settled() && island.leaving.is_none());
        assert_eq!(shown(&island), (Some(Kind::Notice), Some(Kind::Song)));
        assert_eq!(island.notices.line.at, 40.0);
        time_is_up(&mut island);
        tell(&mut island, None, None, open());
        island.land();
        assert_eq!(shown(&island), (Some(Kind::Song), None));
        // Paused long ago, the song goes too, and the window with it.
        island.set_song(None);
        tell(&mut island, None, None, open());
        island.land();
        assert!(!island.visible && LINGER > STAYS);
    }

    #[test]
    fn a_pointer_that_leaves_lets_go_of_a_notice_that_waited_for_it() {
        let mut island = island(1.0);
        notice(&mut island, volume(40), open());
        settle(&mut island);
        let (x, y) = at(&island, 0.0, 12.0);
        island.point_at(x, y);
        island.stay();
        assert!(time_is_up(&mut island).is_some());
        island.leave();
        assert!(island.notices.showing().is_none());
    }

    /// Draws every notice at rest, grown, beside someone who waits and in a circle, over a dark
    /// menu bar and a light one, and then how the volume comes in over a song and goes again.
    #[test]
    #[ignore = "writes notice.png"]
    fn preview_notices() {
        let sheet = |s: f32, across: f32, down: f32| {
            Pixmap::new((across * s) as u32, (down * s) as u32).unwrap()
        };
        let bar = |sheet: &mut Pixmap, top: f32, high: f32, dark: bool, s: f32| {
            let (wall, bar) = if dark {
                ((52, 62, 92), (22, 22, 26))
            } else {
                ((150, 178, 214), (246, 246, 248))
            };
            let across = sheet.width() as f32;
            fill_rounded(sheet, 0.0, top, across, high, 0.0, colour(wall, 1.0));
            fill_rounded(sheet, 0.0, top, across, 28.0 * s, 0.0, colour(bar, 0.94));
        };
        let put = |sheet: &mut Pixmap, island: &Island, middle: f32, top: f32| {
            let (picture, from) = island.render().unwrap();
            blit(sheet, &picture, middle - from as f32, top, 1.0);
        };
        let notices = every();
        let mut parts = Vec::new();
        for s in [2.0, 1.0] {
            let row = 96.0 * s;
            let mut all = sheet(s, 860.0, 96.0 * notices.len() as f32);
            for (i, (_, what)) in notices.iter().enumerate() {
                let top = i as f32 * row;
                bar(&mut all, top, row, i % 2 == 0, s);
                let wide = || free(900.0, 900.0);
                // At rest, beside a song, narrow, in a circle, beside someone who waits, grown.
                let mut rest = island(s);
                notice(&mut rest, what.clone(), wide());
                settle(&mut rest);
                put(&mut all, &rest, 125.0 * s, top + 2.0 * s);
                let mut song_too = island(s);
                song_too.set_song(Some(song(true)));
                notice(&mut song_too, what.clone(), wide());
                settle(&mut song_too);
                put(&mut all, &song_too, 125.0 * s, top + 50.0 * s);
                let mut narrow = island(s);
                notice(&mut narrow, what.clone(), free(900.0, 54.0 * s));
                settle(&mut narrow);
                put(&mut all, &narrow, 300.0 * s, top + 2.0 * s);
                let mut circle = island(s);
                notice(&mut circle, what.clone(), free(900.0, 20.0 * s));
                settle(&mut circle);
                put(&mut all, &circle, 380.0 * s, top + 2.0 * s);
                let mut waits = island(s);
                waits.show_notice(what.clone());
                tell(&mut waits, Some(call("Slack", false)), None, wide());
                settle(&mut waits);
                put(&mut all, &waits, 325.0 * s, top + 50.0 * s);
                let mut grown = island(s);
                notice(&mut grown, what.clone(), wide());
                settle(&mut grown);
                point(&mut grown, 0.0, 12.0);
                put(&mut all, &grown, 660.0 * s, top + 2.0 * s);
            }
            parts.push(all);
        }
        // Every other frame of the volume over a song: in, three presses, and out again.
        let s = 1.5;
        let mut frames: Vec<(Pixmap, i32)> = Vec::new();
        let mut film = |island: &mut Island, most: usize| {
            for n in 0..most {
                if island.settled() {
                    break;
                }
                island.step(1.0 / 60.0);
                if n % 2 == 0 {
                    frames.extend(island.render());
                }
            }
        };
        let mut moves = island(s);
        moves.set_song(Some(song(true)));
        tell(&mut moves, None, None, free(900.0, 900.0));
        settle(&mut moves);
        notice(&mut moves, volume(48), free(900.0, 900.0));
        film(&mut moves, 100);
        for percent in [50, 52, 54] {
            notice(&mut moves, volume(percent), free(900.0, 900.0));
            film(&mut moves, 6);
        }
        time_is_up(&mut moves);
        tell(&mut moves, None, None, free(900.0, 900.0));
        film(&mut moves, 100);
        let columns = 5;
        let mut strip = sheet(s, 1300.0, 36.0 * frames.len().div_ceil(columns) as f32);
        let high = strip.height() as f32;
        bar(&mut strip, 0.0, high, false, s);
        for (i, (picture, middle)) in frames.iter().enumerate() {
            let x = (130.0 + 260.0 * (i % columns) as f32) * s - *middle as f32;
            blit(
                &mut strip,
                picture,
                x,
                ((i / columns) as f32 * 36.0 + 5.0) * s,
                1.0,
            );
        }
        parts.push(strip);
        let wide = parts.iter().map(Pixmap::width).max().unwrap();
        let high = parts.iter().map(|part| part.height() + 20).sum();
        let mut whole = Pixmap::new(wide, high).unwrap();
        whole.fill(Color::from_rgba8(110, 112, 118, 255));
        let mut top = 0.0;
        for part in &parts {
            blit(&mut whole, part, 0.0, top, 1.0);
            top += part.height() as f32 + 20.0;
        }
        whole.save_png("notice.png").unwrap();
        assert_eq!(GAP, 5.0, "the bubble beside it stands as drawn here");
    }
}
