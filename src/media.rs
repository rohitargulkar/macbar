//! What's playing, for the menu bar's Now Playing item: the song or video an app reports to
//! Windows' media controls (the ones the volume flyout shows), and buttons to control it.
//! A background thread listens for changes, so nothing is polled.
//! It also keeps the song's position, for the Now Playing panel's progress bar.
//!
//! Every app that reports something is listened to, not only the one Windows calls current:
//! that one may have been paused long ago while another plays (see `preferred`).

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_skia::Pixmap;

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    /// The app playing it, by its app ID.
    pub app: String,
    pub playing: bool,
    /// The track's picture, `ART` pixels square, if the app gives one.
    pub art: Option<Arc<Pixmap>>,
}

/// The side of a track's picture, in pixels.
const ART: u32 = 128;

/// What a click on a player's button asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    PlayPause,
    Next,
    Previous,
}

/// Which of its buttons the app playing lets others press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offers {
    pub previous: bool,
    pub next: bool,
    pub play_pause: bool,
}

impl Default for Offers {
    /// An app that doesn't say is taken to offer them all.
    fn default() -> Self {
        Self {
            previous: true,
            next: true,
            play_pause: true,
        }
    }
}

static NOW: Mutex<Option<NowPlaying>> = Mutex::new(None);
static OFFERS: Mutex<Option<Offers>> = Mutex::new(None);
/// The session `NOW` was read from, which the buttons go to.
static CHOSEN: Mutex<Option<Session>> = Mutex::new(None);
/// The icon of an app that gave no picture, by its app ID: the last one asked for.
static ICON: Mutex<Option<(String, Option<Arc<Pixmap>>)>> = Mutex::new(None);
/// Wakes the thread that listens.
static LISTENER: Mutex<Option<Sender<Event>>> = Mutex::new(None);

/// What's playing, as of the last change.
pub fn now_playing() -> Option<NowPlaying> {
    NOW.lock().ok()?.clone()
}

/// How far along what's playing is, if the app says, and the buttons it offers.
pub fn progress() -> (Option<Timeline>, Offers) {
    let offers = OFFERS.lock().ok().and_then(|offers| *offers);
    (timeline(), offers.unwrap_or_default())
}

/// The icon of the app with the ID `app`, `ART` pixels square, if what it plays has no picture.
pub fn app_icon(app: &str) -> Option<Arc<Pixmap>> {
    let icon = ICON.lock().ok()?;
    icon.as_ref().filter(|(id, _)| id == app)?.1.clone()
}

/// Windows' times count tenths of a microsecond.
const TICKS: f64 = 10_000_000.0;

/// How far along the song is, as the app last reported it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeline {
    /// Where the song starts, and how long it is, in seconds.
    start: f64,
    pub length: f64,
    /// Seconds into the song when it was reported, and when that was, in Windows' ticks.
    position: f64,
    updated: i64,
    /// Seconds of song to a second, while it plays.
    rate: f64,
    playing: bool,
    /// The app lets the position be set.
    pub can_seek: bool,
}

impl Timeline {
    /// One reported just now.
    #[cfg(test)]
    pub fn reported(position: f64, length: f64, playing: bool, can_seek: bool) -> Self {
        Self {
            start: 0.0,
            length,
            position,
            updated: ticks(),
            rate: 1.0,
            playing,
            can_seek,
        }
    }

    /// Seconds into the song at `now`, in Windows' ticks: it has moved on since the report
    /// if it's playing.
    pub fn position_at(&self, now: i64) -> f64 {
        let since = if self.playing && self.updated > 0 {
            (now - self.updated).max(0) as f64 / TICKS
        } else {
            0.0
        };
        (self.position + since * self.rate).clamp(0.0, self.length)
    }
}

static TIMELINE: Mutex<Option<Timeline>> = Mutex::new(None);

/// `read`, unless it was reported before the place already known for the same song, as one
/// from before a seek is: the song stays where it was taken to.
fn latest(known: Option<Timeline>, read: Option<Timeline>) -> Option<Timeline> {
    match (known, read) {
        (Some(known), Some(read))
            if read.updated < known.updated && read.length == known.length =>
        {
            Some(Timeline {
                position: known.position,
                updated: known.updated,
                ..read
            })
        }
        (_, read) => read,
    }
}

/// How far along what's playing is; None if the app doesn't say.
pub fn timeline() -> Option<Timeline> {
    *TIMELINE.lock().ok()?
}

/// The time now, in Windows' ticks.
pub fn ticks() -> i64 {
    let time = unsafe { GetSystemTimeAsFileTime() };
    (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime)
}

/// From the least to the most there is to look at: each covers those before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    /// The position moved.
    Moved,
    /// The title, the playback state or the buttons changed.
    Changed,
    /// An app came or went, or another's session became the current one.
    SessionChanged,
    /// Ask Windows for everything afresh.
    Again,
}

/// `first` and all that wait after it as one. An app tells of a new song several times at
/// once, and each would have its picture decoded; and while one app is slow to answer they
/// would pile up.
fn together(first: Event, waiting: &Receiver<Event>) -> Event {
    waiting.try_iter().fold(first, Event::max)
}

/// How long an app has to answer: its picture comes from the app itself, which may hang.
const ANSWER: Duration = Duration::from_secs(4);
/// How often something that plays but can't be read yet is tried again, the first time after a
/// second and each time after twice as long.
const TRIES: u32 = 5;
/// The longest wait before Windows' media controls are asked for again.
const LONGEST: Duration = Duration::from_secs(300);

/// What Windows answers with, on its way from the thread it answers on. Not everything says of
/// itself that threads may share it, but both these are in the same COM apartment, whose
/// threads may.
struct Carried<T>(T);
unsafe impl<T> Send for Carried<T> {}

/// The result of a call that Windows answers later, or None if that fails or takes too long.
macro_rules! answer {
    ($asked:expr) => {{
        let (done, answered) = channel();
        $asked
            .and_then(|asked| {
                asked.when(move |result| {
                    let _ = done.send(Carried(result.ok()));
                })
            })
            .ok()
            .and_then(|()| answered.recv_timeout(ANSWER).ok()?.0)
    }};
}

/// Starts listening, posting `message` to `notify` whenever what's playing changes.
pub fn start(notify: HWND, message: u32) {
    let notify = notify.0 as usize;
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut wait = Duration::from_secs(1);
        loop {
            // Windows starts the service behind this only after signing in, so it may not be
            // there yet; and one that's started anew has forgotten who listens.
            let Some(manager) = answer!(Manager::RequestAsync()) else {
                std::thread::sleep(wait);
                wait = (wait * 2).min(LONGEST);
                continue;
            };
            wait = Duration::from_secs(1);
            if !listen(&manager, notify, message) {
                return;
            }
        }
    });
}

/// Asks for what's playing afresh, as after the PC was locked or asleep: Windows may have
/// stopped telling meanwhile.
pub fn look_again() {
    if let Ok(listener) = LISTENER.lock()
        && let Some(events) = listener.as_ref()
    {
        let _ = events.send(Event::Again);
    }
}

/// An app's session that's listened to, with what stops that.
struct Watched {
    session: Session,
    app: String,
    tokens: [i64; 3],
    told: Arc<Mutex<Told>>,
    /// It has been asked how it stands, which is done once only.
    asked: bool,
}

/// What a session last said of itself.
///
/// Windows hands its playback state out without a lock: asked for as Windows replaces it, both
/// free it, and that ends the whole program (it did, four times in one night, always in
/// `GetPlaybackInfo`). So a session is asked only in its own events, which come from the very
/// thread that has just replaced the state, and otherwise once, before it has said anything.
#[derive(Clone, Copy, Default)]
struct Told {
    playback: Option<Playback>,
    times: Option<Times>,
}

#[derive(Clone, Copy)]
struct Playback {
    playing: bool,
    rate: f64,
    can_seek: bool,
    offers: Offers,
}

/// Where a song is, in seconds, as `Timeline` has it.
#[derive(Clone, Copy)]
struct Times {
    start: f64,
    length: f64,
    position: f64,
    updated: i64,
}

impl Watched {
    fn told(&self) -> Told {
        self.told.lock().map(|told| *told).unwrap_or_default()
    }

    fn plays(&self) -> bool {
        self.told()
            .playback
            .is_some_and(|playback| playback.playing)
    }
}

impl Told {
    fn timeline(&self) -> Option<Timeline> {
        let (times, playback) = (self.times?, self.playback?);
        Some(Timeline {
            start: times.start,
            length: times.length,
            position: times.position,
            updated: times.updated,
            rate: playback.rate,
            playing: playback.playing,
            can_seek: playback.can_seek,
        })
    }
}

/// Listens until `look_again` asks for a new `manager`. Returns whether it did.
fn listen(manager: &Manager, notify: usize, message: u32) -> bool {
    let (events, received) = channel::<Event>();
    if let Ok(mut listener) = LISTENER.lock() {
        *listener = Some(events.clone());
    }
    let (on_current, on_sessions) = (events.clone(), events.clone());
    let current_changed = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = on_current.send(Event::SessionChanged);
        Ok(())
    }));
    let sessions_changed = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = on_sessions.send(Event::SessionChanged);
        Ok(())
    }));
    let mut watched: Vec<Watched> = Vec::new();
    // The one shown, by its place in `watched`, and its app.
    let mut chosen: Option<usize> = None;
    let mut chosen_app = String::new();
    let mut event = Event::SessionChanged;
    let mut tries = 0;
    let mut retry_at = Instant::now();
    // When the song was last seen to start playing again, in ticks.
    let mut resumed = 0;
    let mut was_playing = None;
    let again = loop {
        if let Event::SessionChanged = event {
            watched = sessions(manager, std::mem::take(&mut watched), &events);
            chosen = watched.iter().position(|w| w.app == chosen_app);
        }
        let playing: Vec<bool> = watched.iter().map(Watched::plays).collect();
        let mut unread = false;
        // A moved position says nothing new about the song, whose picture would be decoded
        // again for nothing.
        let mut now = None;
        if !matches!(event, Event::Moved) {
            let current = manager.GetCurrentSession().ok().map(|session| id(&session));
            let current = current.and_then(|app| watched.iter().position(|w| w.app == app));
            let order = preferred(&playing, current, chosen);
            let mut found = None;
            for i in order {
                // One that's paused doesn't stand in for one that plays and can't be read yet.
                if unread && !playing[i] {
                    break;
                }
                if let Some(read) = read(&watched[i].session, playing[i]) {
                    found = Some((i, read));
                    break;
                }
                unread |= playing[i];
            }
            let still = chosen.is_some_and(|i| playing[i]) && tries < TRIES;
            match found {
                Some((i, read)) => (chosen, now) = (Some(i), Some(read)),
                // One that's shown already stays while it can't be read for a moment.
                None if unread && still => now = now_playing(),
                None => chosen = None,
            }
        }
        let session = chosen.and_then(|i| watched.get(i));
        let app = session.map(|w| w.app.clone()).unwrap_or_default();
        if app != chosen_app {
            (chosen_app, was_playing, resumed) = (app, None, 0);
            set(&TIMELINE, None);
        }
        let mut timeline = session.and_then(|w| w.told().timeline());
        if let Some(timeline) = &mut timeline {
            // An app may not report afresh when it carries on, and the time it was
            // paused would then count as played.
            if was_playing == Some(false) && timeline.playing {
                resumed = ticks();
            }
            was_playing = Some(timeline.playing);
            if timeline.updated > 0 {
                timeline.updated = timeline.updated.max(resumed);
            }
        }
        let mut told = false;
        if let Ok(mut current) = TIMELINE.lock() {
            // Who shows it reads the place itself, but not that there is one at all.
            told = current.is_some() != timeline.is_some();
            *current = latest(*current, timeline);
        }
        if !matches!(event, Event::Moved) {
            if let Ok(mut current) = CHOSEN.lock() {
                *current = session.map(|w| w.session.clone());
            }
            let offers = session.and_then(|w| Some(w.told().playback?.offers));
            let offered = set(&OFFERS, offers);
            // The island shows it for something without a picture or a sign of its own.
            let bare = |now: &&NowPlaying| now.art.is_none() && !crate::island::has_sign(now);
            if let Some(now) = now.as_ref().filter(bare) {
                load_icon(&now.app);
            }
            let heard = NOW.lock().map(|mut current| {
                let now = same_picture(current.as_ref(), now);
                std::mem::replace(&mut *current, now.clone()) != now
            });
            told |= heard.unwrap_or(false) || offered;
            // Several events at once are one try, or a burst would use them all up.
            if !unread {
                tries = 0;
            } else if tries == 0 || Instant::now() >= retry_at {
                tries += 1;
                retry_at = Instant::now() + Duration::from_secs(1 << (tries.min(TRIES) - 1));
            }
        }
        if told {
            let hwnd = HWND(notify as *mut _);
            unsafe {
                let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
            }
        }
        let next = if (1..=TRIES).contains(&tries) {
            received.recv_timeout(retry_at.saturating_duration_since(Instant::now()))
        } else {
            received.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        event = match next.map(|first| together(first, &received)) {
            Ok(Event::Again) => break true,
            // One that moves on may be read by now too.
            Ok(Event::Moved) if (1..=TRIES).contains(&tries) => Event::Changed,
            Ok(next) => next,
            Err(RecvTimeoutError::Timeout) => Event::Changed,
            Err(RecvTimeoutError::Disconnected) => break false,
        };
    };
    for old in &watched {
        unwatch(old);
    }
    if let Ok(token) = current_changed {
        let _ = manager.RemoveCurrentSessionChanged(token);
    }
    if let Ok(token) = sessions_changed {
        let _ = manager.RemoveSessionsChanged(token);
    }
    again
}

/// The sessions, by place, from the first to be shown to the last: what plays before what's
/// paused, Windows' `current` one first among those that play, and the one already `shown` among
/// those that are paused, so that pausing it doesn't bring up another that was paused long ago.
fn preferred(playing: &[bool], current: Option<usize>, shown: Option<usize>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..playing.len()).collect();
    order.sort_by_key(|&i| {
        let (current, shown) = (Some(i) == current, Some(i) == shown);
        match (playing[i], current, shown) {
            (true, true, _) => 0,
            (true, _, true) => 1,
            (true, ..) => 2,
            (false, _, true) => 3,
            (false, true, _) => 4,
            (false, ..) => 5,
        }
    });
    order
}

/// `now` with the picture `known` has, if that looks the same: it's decoded anew each time, and
/// who shows it compares pictures by whether they're the same one.
fn same_picture(known: Option<&NowPlaying>, now: Option<NowPlaying>) -> Option<NowPlaying> {
    let mut now = now?;
    if let Some(known) = known.filter(|known| known.art == now.art) {
        now.art = known.art.clone();
    }
    Some(now)
}

/// Puts `value` in `place`. Returns whether that's something else than was there.
fn set<T: PartialEq>(place: &Mutex<T>, value: T) -> bool {
    let Ok(mut place) = place.lock() else {
        return false;
    };
    let changed = *place != value;
    *place = value;
    changed
}

/// Has the icon of the app with the ID `app` ready, for something it plays without a picture.
fn load_icon(app: &str) {
    let known = ICON
        .lock()
        .is_ok_and(|icon| icon.as_ref().is_some_and(|(id, _)| id == app));
    if app.is_empty() || known {
        return;
    }
    // As the Dock shows it, without the margin that it keeps round every icon. By the helper,
    // so what the shell keeps for an icon this big goes with it.
    let margin = ART / 18;
    let source = crate::icon_helper::Address::name(&format!(r"shell:AppsFolder\{app}"));
    let inside = tiny_skia::IntRect::from_xywh(margin as i32, margin as i32, ART, ART);
    let icon = crate::icon_helper::one(ART + 2 * margin, source)
        .and_then(|tile| tile.clone_rect(inside?))
        .map(Arc::new);
    if let Ok(mut place) = ICON.lock() {
        *place = Some((app.to_owned(), icon));
    }
}

fn id(session: &Session) -> String {
    let id = session.SourceAppUserModelId();
    id.map(|id| id.to_string_lossy()).unwrap_or_default()
}

/// How long a new session gets to say how it stands by itself before it's asked.
const QUIET: Duration = Duration::from_millis(150);

/// Every app's session, listened to from now on: those `known` already as they are, and the
/// new ones. Those that are gone are no longer listened to.
fn sessions(manager: &Manager, mut known: Vec<Watched>, events: &Sender<Event>) -> Vec<Watched> {
    let Ok(all) = manager.GetSessions() else {
        known.iter().for_each(unwatch);
        return Vec::new();
    };
    let found = (0..all.Size().unwrap_or(0)).filter_map(|i| all.GetAt(i).ok());
    let mut new = false;
    let mut watched: Vec<Watched> = found
        .map(|session| {
            if let Some(i) = known.iter().position(|w| w.session == session) {
                return known.swap_remove(i);
            }
            new = true;
            let told = Arc::new(Mutex::new(Told::default()));
            Watched {
                tokens: watch(&session, &told, events),
                app: id(&session),
                session,
                told,
                asked: false,
            }
        })
        .collect();
    known.iter().for_each(unwatch);
    if new {
        std::thread::sleep(QUIET);
        for w in watched.iter_mut().filter(|w| !w.asked) {
            w.asked = true;
            let told = w.told();
            // Not asked while the lock is held: its events wait for that.
            let playback = told.playback.or_else(|| read_playback(&w.session));
            let times = told.times.or_else(|| read_times(&w.session));
            if let Ok(mut told) = w.told.lock() {
                // What it has said meanwhile is newer.
                told.playback = told.playback.or(playback);
                told.times = told.times.or(times);
            }
        }
    }
    watched
}

/// Listens to `session`'s title, playback and position changes, which go to `told`; returns the
/// tokens to stop. One that can't be listened to is still shown.
fn watch(session: &Session, told: &Arc<Mutex<Told>>, events: &Sender<Event>) -> [i64; 3] {
    let (a, b, c) = (events.clone(), events.clone(), events.clone());
    let (playback_told, times_told) = (told.clone(), told.clone());
    let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
        let _ = a.send(Event::Changed);
        Ok(())
    }));
    let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(
        move |session: windows::core::Ref<Session>, _| {
            let read = session.as_ref().and_then(read_playback);
            if let Ok(mut told) = playback_told.lock()
                && read.is_some()
            {
                told.playback = read;
            }
            let _ = b.send(Event::Changed);
            Ok(())
        },
    ));
    let moved = session.TimelinePropertiesChanged(&TypedEventHandler::new(
        move |session: windows::core::Ref<Session>, _| {
            // None too: a song that keeps no position has none.
            let read = session.as_ref().and_then(read_times);
            if let Ok(mut told) = times_told.lock() {
                told.times = read;
            }
            let _ = c.send(Event::Moved);
            Ok(())
        },
    ));
    [properties, playback, moved].map(Result::unwrap_or_default)
}

fn unwatch(watched: &Watched) {
    let (session, [properties, playback, moved]) = (&watched.session, watched.tokens);
    let _ = session.RemoveMediaPropertiesChanged(properties);
    let _ = session.RemovePlaybackInfoChanged(playback);
    let _ = session.RemoveTimelinePropertiesChanged(moved);
}

/// How `session` plays. The only place that asks; see `Told` for when that's safe.
fn read_playback(session: &Session) -> Option<Playback> {
    let info = session.GetPlaybackInfo().ok()?;
    let controls = info.Controls().ok()?;
    let can = |enabled: windows::core::Result<bool>| enabled.unwrap_or(false);
    Some(Playback {
        playing: info.PlaybackStatus().is_ok_and(|s| s == Status::Playing),
        rate: info
            .PlaybackRate()
            .and_then(|rate| rate.Value())
            .unwrap_or(1.0),
        can_seek: can(controls.IsPlaybackPositionEnabled()),
        offers: Offers {
            previous: can(controls.IsPreviousEnabled()),
            next: can(controls.IsNextEnabled()),
            play_pause: can(controls.IsPlayPauseToggleEnabled())
                || can(controls.IsPlayEnabled())
                || can(controls.IsPauseEnabled()),
        },
    })
}

/// The session what's shown was read from, or Windows' current one.
fn chosen() -> Option<Session> {
    let chosen = CHOSEN.lock().ok().and_then(|chosen| chosen.clone());
    chosen.or_else(|| answer!(Manager::RequestAsync())?.GetCurrentSession().ok())
}

/// Where `session`'s song is. As with `read_playback`, asked only when `Told` says it's safe.
fn read_times(session: &Session) -> Option<Times> {
    let times = session.GetTimelineProperties().ok()?;
    let seconds = |ticks: i64| ticks as f64 / TICKS;
    let start = seconds(times.StartTime().ok()?.duration);
    let length = seconds(times.EndTime().ok()?.duration) - start;
    // An app that keeps no position reports an empty song.
    if length <= 0.0 {
        return None;
    }
    Some(Times {
        start,
        length,
        position: seconds(times.Position().ok()?.duration) - start,
        updated: times.LastUpdatedTime().map_or(0, |t| t.universal_time),
    })
}

/// Asks the app to go to `seconds` into the song. The panel shows it there straight away.
pub fn seek(seconds: f64) {
    let Ok(mut current) = TIMELINE.lock() else {
        return;
    };
    let Some(timeline) = current.as_mut() else {
        return;
    };
    let seconds = seconds.clamp(0.0, timeline.length);
    (timeline.position, timeline.updated) = (seconds, ticks());
    let ticks = ((timeline.start + seconds) * TICKS) as i64;
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Some(session) = chosen() else {
            return;
        };
        let _ = session
            .TryChangePlaybackPositionAsync(ticks)
            .and_then(|op| op.join());
    });
}

fn read(session: &Session, playing: bool) -> Option<NowPlaying> {
    let properties = answer!(session.TryGetMediaPropertiesAsync())?;
    let title = properties.Title().ok()?.to_string_lossy();
    if title.trim().is_empty() {
        return None;
    }
    Some(NowPlaying {
        title,
        artist: properties
            .Artist()
            .map(|a| a.to_string_lossy())
            .unwrap_or_default(),
        app: id(session),
        playing,
        art: art(&properties),
    })
}

/// The picture the app gives for the track, cut to a square from its middle.
fn art(properties: &Properties) -> Option<Arc<Pixmap>> {
    let stream = answer!(properties.Thumbnail().ok()?.OpenReadAsync())?;
    let decoder = answer!(BitmapDecoder::CreateAsync(&stream))?;
    let (width, height) = (decoder.PixelWidth().ok()?, decoder.PixelHeight().ok()?);
    let scale = ART as f32 / width.min(height).max(1) as f32;
    let width = ((width as f32 * scale).round() as u32).max(ART);
    let height = ((height as f32 * scale).round() as u32).max(ART);
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(width).ok()?;
    transform.SetScaledHeight(height).ok()?;
    transform
        .SetBounds(BitmapBounds {
            X: (width - ART) / 2,
            Y: (height - ART) / 2,
            Width: ART,
            Height: ART,
        })
        .ok()?;
    let pixels = answer!(decoder.GetPixelDataTransformedAsync(
        BitmapPixelFormat::Rgba8,
        BitmapAlphaMode::Premultiplied,
        &transform,
        ExifOrientationMode::IgnoreExifOrientation,
        ColorManagementMode::DoNotColorManage,
    ))?
    .DetachPixelData()
    .ok()?;
    let mut picture = Pixmap::new(ART, ART)?;
    (pixels.len() == picture.data().len()).then(|| {
        picture.data_mut().copy_from_slice(&pixels);
        Arc::new(picture)
    })
}

/// Asks the app that's playing to play, pause or skip. Done on its own thread, since the
/// app may take a moment to answer.
pub fn send(command: Command) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Some(session) = chosen() else {
            return;
        };
        let asked = match command {
            Command::PlayPause => session.TryTogglePlayPauseAsync(),
            Command::Next => session.TrySkipNextAsync(),
            Command::Previous => session.TrySkipPreviousAsync(),
        };
        let _ = asked.and_then(|op| op.join());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_position_moves_on_only_while_playing() {
        let mut timeline = Timeline {
            start: 0.0,
            length: 200.0,
            position: 60.0,
            updated: 1_000 * TICKS as i64,
            rate: 1.0,
            playing: true,
            can_seek: true,
        };
        let later = |seconds: i64| (1_000 + seconds) * TICKS as i64;
        assert_eq!(timeline.position_at(later(5)), 65.0);
        assert_eq!(
            timeline.position_at(later(500)),
            200.0,
            "no further than its end"
        );
        assert_eq!(timeline.position_at(later(-5)), 60.0);
        timeline.playing = false;
        assert_eq!(timeline.position_at(later(5)), 60.0);
        // Without a time for the report there's nothing to count from.
        timeline = Timeline {
            playing: true,
            updated: 0,
            ..timeline
        };
        assert_eq!(timeline.position_at(later(5)), 60.0);
    }

    #[test]
    fn a_report_from_before_a_seek_does_not_put_the_song_back() {
        let at = |position, updated, length| {
            Some(Timeline {
                start: 0.0,
                length,
                position,
                updated,
                rate: 1.0,
                playing: true,
                can_seek: true,
            })
        };
        let sought = at(90.0, 200, 180.0);
        assert_eq!(latest(sought, at(10.0, 100, 180.0)), sought);
        let newer = at(91.0, 300, 180.0);
        assert_eq!(latest(sought, newer), newer);
        let another = at(0.0, 100, 240.0);
        assert_eq!(latest(sought, another), another);
    }

    #[test]
    fn events_that_wait_are_taken_as_one() {
        use Event::{Again, Changed, Moved, SessionChanged};
        let (events, received) = channel();
        let after = |first, more: &[Event]| {
            more.iter().for_each(|event| events.send(*event).unwrap());
            let one = together(first, &received);
            assert!(received.try_recv().is_err(), "none is left");
            one
        };
        assert_eq!(after(Moved, &[]), Moved);
        assert_eq!(after(Changed, &[Moved; 500]), Changed);
        assert_eq!(after(Moved, &[SessionChanged, Changed]), SessionChanged);
        assert_eq!(after(Changed, &[Again, SessionChanged]), Again);
    }

    #[test]
    fn what_plays_is_shown_before_what_is_paused() {
        let first = |playing: &[bool], current, shown| preferred(playing, current, shown)[0];
        // Windows' current one is paused while another plays.
        assert_eq!(first(&[false, true], Some(0), None), 1);
        assert_eq!(first(&[false, true], Some(0), Some(0)), 1);
        // Two play: the current one, else the one already shown.
        assert_eq!(first(&[true, true], Some(1), Some(0)), 1);
        assert_eq!(first(&[true, true, false], Some(2), Some(1)), 1);
        // The one that was shown is paused, and stays rather than another paused one.
        assert_eq!(first(&[false, false], Some(0), Some(1)), 1);
        assert_eq!(first(&[false, false], Some(1), None), 1);
        // Windows names none, as it does for a moment while they change.
        assert_eq!(first(&[false, true], None, None), 1);
        assert!(preferred(&[], None, None).is_empty());
        // Whichever can't be read, every one gets its turn.
        assert_eq!(preferred(&[false, true, true], Some(2), Some(0)), [2, 1, 0]);
    }

    /// Only reads: nothing is played, paused or shown.
    #[test]
    #[ignore = "asks this PC what's playing, for the icons of two of its apps, and prints it"]
    fn windows_answers() {
        for app in [
            "Chrome",
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            "No.Such.App",
        ] {
            load_icon(app);
            println!("{app}: icon {}", app_icon(app).is_some());
        }
        start(HWND::default(), 0);
        for _ in 0..2 {
            std::thread::sleep(Duration::from_secs(2));
            let now = now_playing().map(|now| (now.app, now.playing, now.art.is_some()));
            println!("playing: {now:?}, {:?}", progress());
            assert!(LISTENER.lock().unwrap().is_some(), "it listens");
            look_again();
        }
    }

    #[test]
    fn a_picture_read_again_stays_the_one_it_was() {
        let song = |title: &str, shade: u8| {
            let mut art = Pixmap::new(2, 2).unwrap();
            art.fill(tiny_skia::Color::from_rgba8(shade, 0, 0, 255));
            NowPlaying {
                title: title.to_owned(),
                artist: String::new(),
                app: String::new(),
                playing: true,
                art: Some(Arc::new(art)),
            }
        };
        let known = song("One", 200);
        let same = |now: NowPlaying| {
            let now = same_picture(Some(&known), Some(now)).unwrap();
            Arc::ptr_eq(now.art.as_ref().unwrap(), known.art.as_ref().unwrap())
        };
        assert!(same(song("One", 200)) && same(song("Two", 200)));
        assert!(!same(song("One", 90)));
        assert!(same_picture(Some(&known), None).is_none());
    }
}
