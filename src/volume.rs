//! The volume keys, and the volume of what sound plays on. The keyboard hook notes a key here
//! and goes on; a thread of its own, asleep until then, has Windows change the volume, so
//! nothing that takes its time over that can hold up a key or a frame. Windows tells the same
//! thread when another program changes the volume, or sound moves to another output. Where it
//! can't do its work, for want of an output or because it came to a stop, the keys are Windows'
//! own again.
// The interfaces below keep Windows' own method names.
#![allow(non_snake_case)]

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{GUID, PCWSTR, Result, implement};

use crate::status::{self, Volume};

/// How far one press goes, in percent, as Windows' own keys do. Neither Windows nor macOS has a
/// finer step with Shift alone.
const STEP: u8 = 2;
/// The room the thread has for its calls. Only what it uses of it becomes memory.
const STACK: usize = 256 * 1024;
/// A press that has gone unanswered this long, in milliseconds: the thread is stuck in a call,
/// and the keys go to Windows until it's back.
const STUCK_MS: u32 = 1000;
/// Some outputs, wireless headsets above all, only have steps of their own, as few as sixteen,
/// and say which one they took a moment after they were set: how long, and how far off.
const ECHO: Duration = Duration::from_millis(500);
const ECHO_OFF: u8 = 3;
/// An output that wouldn't be set isn't tried again sooner, unless sound moves to another.
const REFUSED: Duration = Duration::from_secs(60);

/// What the changes made from here are signed with. Windows passes it on to who listens.
const KEYS: GUID = GUID::from_u128(0x6f0b1f0e_53c5_4d0a_9a55_2d1c7e0b7a11);

/// A volume key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Mute,
}

/// The volume as it's shown: in whole percents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub percent: u8,
    pub muted: bool,
}

impl Level {
    pub fn of(volume: Volume) -> Self {
        Self {
            percent: (volume.level.clamp(0.0, 1.0) * 100.0).round() as u8,
            muted: volume.muted,
        }
    }

    /// The same for the menu bar's own speaker.
    pub fn volume(self) -> Volume {
        Volume {
            level: f32::from(self.percent) / 100.0,
            muted: self.muted,
        }
    }

    /// No sound comes out.
    pub fn silent(self) -> bool {
        self.muted || self.percent == 0
    }

    /// What a press of `key` makes of it. Turning it up or down also unmutes it, unless nothing
    /// is left, as the sliders do.
    fn after(self, key: Key) -> Self {
        let turned = |percent: u8| Self {
            percent,
            muted: percent == 0,
        };
        match key {
            Key::Up => turned((self.percent + STEP).min(100)),
            Key::Down => turned(self.percent.saturating_sub(STEP)),
            Key::Mute => Self {
                muted: !self.muted,
                ..self
            },
        }
    }

    /// Both in one number, which can be changed in one go.
    const fn bits(self) -> u32 {
        self.percent as u32 | (self.muted as u32) << 8
    }

    const fn from_bits(bits: u32) -> Self {
        Self {
            percent: bits as u8,
            muted: bits >> 8 != 0,
        }
    }
}

/// `Shared::heard`: nothing, a change made in one of Macbar's own panels, and one made by
/// another program. The panels show theirs themselves.
const SILENCE: u8 = 0;
const OURS: u8 = 1;
const THEIRS: u8 = 2;

/// What the hook, the Dock, Windows and the thread tell each other: numbers only, so none of
/// them ever waits for another.
struct Shared {
    /// The settings ask for the thread.
    on: AtomicBool,
    /// The island can show what the keys do.
    shown: AtomicBool,
    /// The thread has an output and can set its volume.
    ready: AtomicBool,
    /// The level as it's to be, in `Level::bits`. The thread sees to it that it is.
    wanted: AtomicU32,
    /// When the first press came that the thread hasn't answered, by Windows' clock; 0 for none.
    asked_at: AtomicU32,
    /// The volume was changed elsewhere since the thread last looked.
    heard: AtomicU8,
    /// Sound plays on another output.
    moved: AtomicBool,
    /// There's a thread.
    running: AtomicBool,
    /// Windows' event that wakes it; made once and kept.
    event: AtomicIsize,
    /// The window that's told of changes made elsewhere, and with which message.
    notify: AtomicIsize,
    message: AtomicU32,
}

static SHARED: Shared = Shared::new();

impl Shared {
    const fn new() -> Self {
        Self {
            on: AtomicBool::new(false),
            shown: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            wanted: AtomicU32::new(0),
            asked_at: AtomicU32::new(0),
            heard: AtomicU8::new(SILENCE),
            moved: AtomicBool::new(false),
            running: AtomicBool::new(false),
            event: AtomicIsize::new(0),
            notify: AtomicIsize::new(0),
            message: AtomicU32::new(0),
        }
    }

    /// Makes the event, if there's none yet. Returns whether there is one.
    fn has_event(&self) -> bool {
        if self.event.load(SeqCst) == 0
            && let Ok(event) = unsafe { CreateEventW(None, false, false, None) }
        {
            self.event.store(event.0 as isize, SeqCst);
        }
        self.event.load(SeqCst) != 0
    }

    fn wake(&self) {
        let event = self.event.load(SeqCst);
        if event != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(event as *mut _));
            }
        }
    }

    /// Sleeps until `wake`, or not at all if that came first.
    fn sleep(&self) {
        unsafe { WaitForSingleObject(HANDLE(self.event.load(SeqCst) as *mut _), INFINITE) };
    }

    fn takes_keys(&self, now: u32) -> bool {
        let asked_at = self.asked_at.load(SeqCst);
        let stuck = asked_at != 0 && now.wrapping_sub(asked_at) > STUCK_MS;
        self.shown.load(SeqCst) && self.ready.load(SeqCst) && !stuck
    }

    fn press(&self, key: Key, now: u32) -> bool {
        if !self.takes_keys(now) {
            return false;
        }
        let mut before = self.wanted.load(SeqCst);
        // Tried again only when the thread wrote a new level at this very moment.
        while let Err(newer) = self.wanted.compare_exchange(
            before,
            Level::from_bits(before).after(key).bits(),
            SeqCst,
            SeqCst,
        ) {
            before = newer;
        }
        let _ = self
            .asked_at
            .compare_exchange(0, now.max(1), SeqCst, SeqCst);
        self.wake();
        true
    }

    fn level(&self) -> Option<Level> {
        let ready = self.ready.load(SeqCst);
        ready.then(|| Level::from_bits(self.wanted.load(SeqCst)))
    }

    /// Tells the window that the volume isn't what it was.
    fn tell(&self) {
        let window = self.notify.load(SeqCst);
        if window != 0 {
            unsafe {
                let window = HWND(window as *mut _);
                let message = self.message.load(SeqCst);
                let _ = PostMessageW(Some(window), message, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Windows' clock, in milliseconds.
pub fn now() -> u32 {
    unsafe { GetTickCount() }
}

/// Whether the volume keys are Macbar's `now`: the island can show them, and the volume can be
/// set.
pub fn takes_keys(now: u32) -> bool {
    SHARED.takes_keys(now)
}

/// Does what volume `key` asks for, from the keyboard hook: it notes the new level and wakes the
/// thread. Returns false, having done nothing, when the key is Windows'.
pub fn press(key: Key, now: u32) -> bool {
    SHARED.press(key, now)
}

/// The volume as it's to be, whether or not Windows has got to it. None while it can't be set.
pub fn level() -> Option<Level> {
    SHARED.level()
}

/// Whether the island can show what the volume keys do; they are Windows' while it can't.
pub fn set_shown(shown: bool) {
    SHARED.shown.store(shown, SeqCst);
}

/// Starts the thread, or ends it. While it's there, `notify` gets `message` when another program
/// has changed the volume, or it can't be set any more.
pub fn set_on(on: bool, notify: HWND, message: u32) {
    SHARED.notify.store(notify.0 as isize, SeqCst);
    SHARED.message.store(message, SeqCst);
    set_running(&SHARED, on, || {
        let started = std::thread::Builder::new()
            .name("volume".to_owned())
            .stack_size(STACK)
            .spawn(|| {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                serve(&SHARED, || Speakers::new(&SHARED));
                unsafe { CoUninitialize() };
            });
        started.is_ok()
    });
}

fn set_running(shared: &Shared, on: bool, start: impl FnOnce() -> bool) {
    let was_on = shared.on.swap(on, SeqCst);
    if !on {
        shared.ready.store(false, SeqCst);
        if was_on {
            shared.wake();
        }
        return;
    }
    if shared.has_event() && !shared.running.swap(true, SeqCst) && !start() {
        shared.running.store(false, SeqCst);
    }
}

/// There is an output again, as far as the Dock can tell: the thread looks too, if it's without.
pub fn look_again() {
    if SHARED.on.load(SeqCst) && !SHARED.ready.load(SeqCst) {
        SHARED.wake();
    }
}

/// What sound can play on, as the thread sees it. The tests have one of their own, so that none
/// touches the PC's volume.
trait Outputs {
    type Output: Output;
    /// The one sound plays on now.
    fn current(&mut self) -> Option<Self::Output>;
}

trait Output {
    fn level(&self) -> Option<Level>;
    /// Changes it from one level to the other. Returns whether Windows did.
    fn set(&self, from: Level, to: Level) -> bool;
}

/// The thread's work, until it's no longer wanted.
fn serve<O: Outputs>(shared: &Shared, outputs: impl Fn() -> Option<O>) {
    /// However the thread comes to its end, the keys are Windows' from then on.
    struct Fallen<'a>(&'a Shared);
    impl Drop for Fallen<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.ready.store(false, SeqCst);
                self.0.running.store(false, SeqCst);
                self.0.tell();
            }
        }
    }
    let _fallen = Fallen(shared);
    loop {
        if let Some(outputs) = outputs() {
            let mut worker = Worker::new(outputs);
            while shared.on.load(SeqCst) {
                if worker.work(shared) {
                    shared.tell();
                }
                shared.sleep();
            }
        }
        shared.ready.store(false, SeqCst);
        // Without a way to ask for outputs there's nothing to wait for either.
        let wanted_again = shared.on.load(SeqCst);
        shared.running.store(false, SeqCst);
        // Turned on again since, while this thread still counted as there: it carries on.
        if wanted_again || !shared.on.load(SeqCst) || shared.running.swap(true, SeqCst) {
            return;
        }
    }
}

struct Worker<O: Outputs> {
    outputs: O,
    output: Option<O::Output>,
    /// The output's level as last set or read, and when it was last set.
    level: Level,
    set_at: Option<Instant>,
    /// When the output wouldn't be set.
    refused: Option<Instant>,
}

impl<O: Outputs> Worker<O> {
    fn new(outputs: O) -> Self {
        Self {
            outputs,
            output: None,
            level: Level::default(),
            set_at: None,
            refused: None,
        }
    }

    /// Does what there is to do. Returns whether the island has something to hear of: another
    /// program changed the volume, or it can't be set any more.
    fn work(&mut self, shared: &Shared) -> bool {
        let moved = shared.moved.swap(false, SeqCst);
        if moved {
            self.refused = None;
        }
        let waits = self.refused.is_some_and(|at| at.elapsed() < REFUSED);
        if moved || self.output.is_none() && !waits {
            self.open(shared);
        }
        let done = self.follow_keys(shared);
        shared.asked_at.store(0, SeqCst);
        if !done {
            shared.ready.store(false, SeqCst);
            self.output = None;
            self.refused = Some(Instant::now());
            return true;
        }
        self.listen(shared)
    }

    /// Takes the output sound plays on now. What was asked of the last one isn't asked of this
    /// one: headphones mustn't start as loud as the speakers were.
    fn open(&mut self, shared: &Shared) {
        self.output = None;
        let found = self.outputs.current();
        let found = found.and_then(|output| Some((output.level()?, output)));
        if let Some((level, _)) = &found {
            // Before it's ready, or a key pressed right now would be lost.
            shared.wanted.store(level.bits(), SeqCst);
            shared.heard.store(SILENCE, SeqCst);
        }
        shared.ready.store(found.is_some(), SeqCst);
        if let Some((level, output)) = found {
            (self.level, self.output) = (level, Some(output));
        }
    }

    /// Sets the level the keys ask for. Presses that come meanwhile are one step for Windows.
    fn follow_keys(&mut self, shared: &Shared) -> bool {
        let Some(output) = &self.output else {
            return true;
        };
        loop {
            let wanted = Level::from_bits(shared.wanted.load(SeqCst));
            if wanted == self.level {
                return true;
            }
            if !output.set(self.level, wanted) {
                return false;
            }
            (self.level, self.set_at) = (wanted, Some(Instant::now()));
        }
    }

    /// Takes over a level set elsewhere. Returns whether it was another program's doing.
    fn listen(&mut self, shared: &Shared) -> bool {
        let heard = shared.heard.swap(SILENCE, SeqCst);
        let read = (self.output.as_ref()).filter(|_| heard != SILENCE);
        let Some(level) = read.and_then(Output::level) else {
            return false;
        };
        let near = level.muted == self.level.muted
            && level.percent.abs_diff(self.level.percent) <= ECHO_OFF
            && self.set_at.is_some_and(|at| at.elapsed() < ECHO);
        if level == self.level || near {
            return false;
        }
        // Not over a key pressed this very moment, which wakes the thread again.
        let (old, new) = (self.level.bits(), level.bits());
        let taken = (shared.wanted)
            .compare_exchange(old, new, SeqCst, SeqCst)
            .is_ok();
        if taken {
            self.level = level;
        }
        taken && heard == THEIRS
    }
}

/// Windows' outputs, and its notice when sound moves from one to another.
struct Speakers {
    devices: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    shared: &'static Shared,
}

impl Speakers {
    fn new(shared: &'static Shared) -> Option<Self> {
        let client: IMMNotificationClient = Moves(shared).into();
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            devices.RegisterEndpointNotificationCallback(&client).ok()?;
            Some(Self {
                devices,
                client,
                shared,
            })
        }
    }
}

impl Drop for Speakers {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.devices).UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

impl Outputs for Speakers {
    type Output = Speaker;

    fn current(&mut self) -> Option<Speaker> {
        unsafe {
            let device = (self.devices).GetDefaultAudioEndpoint(eRender, eConsole);
            let volume: IAudioEndpointVolume = device.ok()?.Activate(CLSCTX_ALL, None).ok()?;
            let callback: IAudioEndpointVolumeCallback = Changes(self.shared).into();
            volume.RegisterControlChangeNotify(&callback).ok()?;
            Some(Speaker { volume, callback })
        }
    }
}

struct Speaker {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.callback);
        }
    }
}

impl Output for Speaker {
    fn level(&self) -> Option<Level> {
        status::volume_of(&self.volume).map(Level::of)
    }

    fn set(&self, from: Level, to: Level) -> bool {
        unsafe {
            // Muting alone leaves a level between two percents as it is.
            let level = to.percent == from.percent
                || (self.volume)
                    .SetMasterVolumeLevelScalar(to.volume().level, &KEYS)
                    .is_ok();
            self.volume.SetMute(to.muted, &KEYS).is_ok() && level
        }
    }
}

/// Windows calls this on a thread of its own when the volume changes, whoever did it.
#[implement(IAudioEndpointVolumeCallback)]
struct Changes(&'static Shared);

impl IAudioEndpointVolumeCallback_Impl for Changes_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        let by = unsafe { data.as_ref() }.map(|data| data.guidEventContext);
        if by != Some(KEYS) {
            let ours = by == Some(status::PANELS);
            let heard = if ours { OURS } else { THEIRS };
            self.0.heard.fetch_max(heard, SeqCst);
            self.0.wake();
        }
        Ok(())
    }
}

/// And this when an output comes, goes or takes over.
#[implement(IMMNotificationClient)]
struct Moves(&'static Shared);

impl IMMNotificationClient_Impl for Moves_Impl {
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            // The keys are Windows' until the thread has the new one.
            self.0.ready.store(false, SeqCst);
            self.0.moved.store(true, SeqCst);
            self.0.wake();
        }
        Ok(())
    }

    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// For the tests of the keyboard hook: the volume as if there were a thread, for as long as
/// what this gives is kept. One test has it at a time.
#[cfg(test)]
pub fn pretend(percent: u8) -> impl Drop {
    use std::sync::{Mutex, MutexGuard};
    static ONE: Mutex<()> = Mutex::new(());
    struct Pretence(#[allow(dead_code)] MutexGuard<'static, ()>);
    impl Drop for Pretence {
        fn drop(&mut self) {
            for flag in [&SHARED.shown, &SHARED.ready] {
                flag.store(false, SeqCst);
            }
            SHARED.asked_at.store(0, SeqCst);
        }
    }
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let level = Level {
        percent,
        muted: false,
    };
    SHARED.wanted.store(level.bits(), SeqCst);
    SHARED.asked_at.store(0, SeqCst);
    for flag in [&SHARED.shown, &SHARED.ready] {
        flag.store(true, SeqCst);
    }
    Pretence(one)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn level(percent: u8) -> Level {
        Level {
            percent,
            muted: false,
        }
    }

    fn muted(percent: u8) -> Level {
        Level {
            percent,
            muted: true,
        }
    }

    /// An output no PC has.
    #[derive(Default)]
    struct Fake {
        level: Mutex<Level>,
        /// Every level it was set to.
        set: Mutex<Vec<Level>>,
        /// It's gone, or won't be set.
        gone: AtomicBool,
        refuses: AtomicBool,
        /// Setting it ends the thread.
        fatal: AtomicBool,
        /// What another program does while it's being set.
        meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl Fake {
        fn at(percent: u8) -> Arc<Self> {
            Arc::new(Self {
                level: Mutex::new(level(percent)),
                ..Self::default()
            })
        }

        /// Another program sets it to `level`, and Windows says so.
        fn turned(&self, shared: &Shared, level: Level, by: u8) {
            *self.level.lock().unwrap() = level;
            shared.heard.fetch_max(by, SeqCst);
            shared.wake();
        }
    }

    impl Outputs for Arc<Fake> {
        type Output = Self;
        fn current(&mut self) -> Option<Self> {
            (!self.gone.load(SeqCst)).then(|| self.clone())
        }
    }

    impl Output for Arc<Fake> {
        fn level(&self) -> Option<Level> {
            Some(*self.level.lock().unwrap())
        }

        fn set(&self, _: Level, to: Level) -> bool {
            if self.fatal.load(SeqCst) {
                // As a panic ends a thread, but without its message.
                std::panic::resume_unwind(Box::new(()));
            }
            if let Some(meanwhile) = self.meanwhile.lock().unwrap().take() {
                meanwhile();
            }
            if self.refuses.load(SeqCst) || self.gone.load(SeqCst) {
                return false;
            }
            *self.level.lock().unwrap() = to;
            self.set.lock().unwrap().push(to);
            true
        }
    }

    /// What the tests share with a thread, with the island there to show the keys.
    fn shared() -> &'static Shared {
        let shared: &'static Shared = Box::leak(Box::new(Shared::new()));
        shared.shown.store(true, SeqCst);
        shared
    }

    /// The same with `fake` taken by a worker, which the test has work by hand.
    fn at_work(fake: &Arc<Fake>) -> (&'static Shared, Worker<Arc<Fake>>) {
        let (shared, mut worker) = (shared(), Worker::new(fake.clone()));
        assert!(!worker.work(shared), "nothing to tell of at the start");
        (shared, worker)
    }

    fn start(shared: &'static Shared, fake: &Arc<Fake>) {
        let fake = fake.clone();
        set_running(shared, true, move || {
            std::thread::spawn(move || serve(shared, || Some(fake.clone())));
            true
        });
    }

    /// Waits for `what` to come true: the thread's work takes it no time to speak of.
    fn soon(what: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !what() {
            if start.elapsed() > Duration::from_secs(5) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    #[test]
    fn a_press_goes_as_far_as_windows_own_keys_do() {
        assert_eq!(level(40).after(Key::Up), level(42));
        assert_eq!(level(40).after(Key::Down), level(38));
        // Not past the ends, and down to nothing it's muted, as with the sliders.
        assert_eq!(level(99).after(Key::Up), level(100));
        assert_eq!(level(100).after(Key::Up), level(100));
        assert_eq!(level(1).after(Key::Down), muted(0));
        assert_eq!(muted(0).after(Key::Up), level(2));
        // Muting keeps the level, and turning it either way unmutes.
        assert_eq!(level(40).after(Key::Mute), muted(40));
        assert_eq!(muted(40).after(Key::Mute), level(40));
        assert_eq!(muted(40).after(Key::Up), level(42));
        assert_eq!(muted(40).after(Key::Down), level(38));
    }

    #[test]
    fn a_level_is_one_number_and_back() {
        for percent in 0..=100 {
            for level in [level(percent), muted(percent)] {
                assert_eq!(Level::from_bits(level.bits()), level);
                assert_eq!(Level::of(level.volume()), level);
            }
        }
        let between = Volume {
            level: 0.4537,
            muted: false,
        };
        assert_eq!(Level::of(between), level(45));
    }

    #[test]
    fn a_run_of_presses_is_known_at_once_and_set_in_one_go() {
        let fake = Fake::at(50);
        let (shared, mut worker) = at_work(&fake);
        for n in 1..=5 {
            assert!(shared.press(Key::Up, 1000));
            // Before the thread has done anything.
            assert_eq!(shared.level(), Some(level(50 + 2 * n)));
        }
        assert!(!worker.work(shared), "the keys show themselves");
        assert_eq!(*fake.set.lock().unwrap(), [level(60)]);
        assert_eq!(shared.asked_at.load(SeqCst), 0);
        // One that comes while the output is being set isn't left out.
        *fake.meanwhile.lock().unwrap() = Some(Box::new(|| {
            assert!(shared.press(Key::Mute, 1000));
        }));
        shared.press(Key::Down, 1000);
        worker.work(shared);
        assert_eq!(*fake.level.lock().unwrap(), muted(58));
    }

    #[test]
    fn a_change_from_elsewhere_is_told_and_one_from_macbars_own_panels_is_not() {
        let fake = Fake::at(50);
        let (shared, mut worker) = at_work(&fake);
        fake.turned(shared, level(30), THEIRS);
        assert!(worker.work(shared));
        assert_eq!(shared.level(), Some(level(30)));
        fake.turned(shared, muted(30), THEIRS);
        assert!(worker.work(shared));
        fake.turned(shared, level(80), OURS);
        assert!(!worker.work(shared));
        // The next press goes on from there all the same.
        assert!(shared.press(Key::Up, 1000));
        assert_eq!(shared.level(), Some(level(82)));
        // Nothing new: nothing to tell, and nothing is set.
        worker.work(shared);
        fake.turned(shared, level(82), THEIRS);
        assert!(!worker.work(shared));
        assert_eq!(*fake.set.lock().unwrap(), [level(82)]);
    }

    #[test]
    fn an_output_that_rounds_what_it_was_set_to_does_not_answer_the_keys() {
        let fake = Fake::at(50);
        let (shared, mut worker) = at_work(&fake);
        // One with sixteen steps: 52 is still 50 to it, and so it would stay for good.
        for wanted in [52, 54, 56] {
            assert!(shared.press(Key::Up, 1000));
            worker.work(shared);
            let took = (f32::from(wanted) / 6.25).round() * 6.25;
            fake.turned(shared, level(took as u8), THEIRS);
            assert!(!worker.work(shared));
            assert_eq!(shared.level(), Some(level(wanted)));
        }
        // Later it's another program's step.
        worker.set_at = Instant::now().checked_sub(ECHO);
        fake.turned(shared, level(57), THEIRS);
        assert!(worker.work(shared));
    }

    #[test]
    fn another_output_keeps_its_own_level_whatever_was_asked_of_the_last() {
        let fake = Fake::at(80);
        let (shared, mut worker) = at_work(&fake);
        // Headphones go in as the speakers are turned up.
        *fake.level.lock().unwrap() = level(20);
        shared.press(Key::Up, 1000);
        shared.moved.store(true, SeqCst);
        assert!(!worker.work(shared));
        assert!(fake.set.lock().unwrap().is_empty());
        assert_eq!(shared.level(), Some(level(20)));
    }

    #[test]
    fn without_the_island_or_an_output_the_keys_are_windows() {
        let fake = Fake::at(50);
        let (shared, mut worker) = at_work(&fake);
        shared.shown.store(false, SeqCst);
        assert!(!shared.press(Key::Up, 1000));
        assert_eq!(shared.level(), Some(level(50)));
        shared.shown.store(true, SeqCst);
        // The output is pulled out: the press on the way is told of, and the next is Windows'.
        fake.gone.store(true, SeqCst);
        assert!(shared.press(Key::Up, 1000));
        assert!(worker.work(shared), "what the island shows isn't so");
        assert_eq!(shared.level(), None);
        assert!(!shared.press(Key::Up, 1000));
        // Another takes over.
        fake.gone.store(false, SeqCst);
        shared.moved.store(true, SeqCst);
        assert!(!worker.work(shared));
        assert!(shared.press(Key::Up, 1000));
    }

    #[test]
    fn an_output_that_will_not_be_set_is_left_alone_for_a_while() {
        let fake = Fake::at(50);
        let (shared, mut worker) = at_work(&fake);
        fake.refuses.store(true, SeqCst);
        assert!(shared.press(Key::Up, 1000));
        assert!(worker.work(shared));
        assert!(!shared.press(Key::Up, 1000));
        // Woken again and again it stays that way, until it's worth another try.
        worker.work(shared);
        assert!(!shared.press(Key::Up, 1000));
        worker.refused = Instant::now().checked_sub(REFUSED);
        worker.work(shared);
        assert!(shared.press(Key::Up, 1000));
    }

    #[test]
    fn a_thread_that_does_not_answer_gives_the_keys_back() {
        let fake = Fake::at(50);
        let (shared, mut worker) = at_work(&fake);
        // Windows' clock is about to start over.
        let pressed = u32::MAX - 100;
        assert!(shared.press(Key::Up, pressed));
        assert!(shared.press(Key::Up, pressed.wrapping_add(STUCK_MS)));
        let late = pressed.wrapping_add(STUCK_MS + 1);
        assert!(!shared.press(Key::Up, late));
        // Back at work, it does what was asked and has them again.
        worker.work(shared);
        assert_eq!(*fake.level.lock().unwrap(), level(54));
        assert!(shared.press(Key::Up, late));
    }

    #[test]
    fn the_thread_sleeps_until_a_key_and_ends_when_turned_off() {
        let (shared, fake) = (shared(), Fake::at(50));
        start(shared, &fake);
        assert!(soon(|| shared.level() == Some(level(50))));
        for _ in 0..10 {
            assert!(shared.press(Key::Down, now()));
        }
        assert!(soon(|| *fake.level.lock().unwrap() == level(30)));
        assert!(soon(|| shared.asked_at.load(SeqCst) == 0));
        // The keys are Windows' before the thread has even heard.
        set_running(shared, false, || unreachable!());
        assert!(!shared.press(Key::Up, now()));
        assert!(soon(|| !shared.running.load(SeqCst)));
        assert_eq!(Arc::strong_count(&fake), 1, "it has let go of the output");
        // On and off again as fast as it goes, one thread comes of it.
        for _ in 0..50 {
            start(shared, &fake);
            set_running(shared, false, || unreachable!());
        }
        start(shared, &fake);
        shared.wake();
        assert!(soon(|| shared.level().is_some()));
        assert!(shared.press(Key::Up, now()));
        assert!(soon(|| *fake.level.lock().unwrap() == level(32)));
        set_running(shared, false, || unreachable!());
        assert!(soon(|| Arc::strong_count(&fake) == 1));
    }

    #[test]
    fn if_the_thread_falls_over_the_keys_go_back_to_windows_at_once() {
        let (shared, fake) = (shared(), Fake::at(50));
        start(shared, &fake);
        assert!(soon(|| shared.level().is_some()));
        fake.fatal.store(true, SeqCst);
        assert!(shared.press(Key::Up, now()));
        assert!(soon(|| !shared.running.load(SeqCst)));
        assert!(!shared.press(Key::Up, now()));
        assert_eq!(shared.level(), None);
        // Turned off and on in the settings, there's a new one.
        fake.fatal.store(false, SeqCst);
        start(shared, &fake);
        assert!(soon(|| shared.press(Key::Up, now())));
        assert!(soon(|| *fake.level.lock().unwrap() == level(52)));
        set_running(shared, false, || unreachable!());
    }

    /// Reads this PC's volume and listens to it for a moment, changing nothing.
    #[test]
    #[ignore = "reads this PC's volume; prints what the thread takes"]
    fn on_this_pc() {
        use windows::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
        use windows::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadStackLimits};
        let private = || {
            let mut memory = PROCESS_MEMORY_COUNTERS::default();
            let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let _ = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size) };
            memory.PagefileUsage / 1024
        };
        // As the status thread has it before the volume's thread is there.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        println!("the status thread reads {:?}", status::volume());
        let (shared, before) = (shared(), private());
        assert!(shared.has_event());
        let work = std::thread::Builder::new().stack_size(STACK).spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut worker = Worker::new(Speakers::new(shared).unwrap());
            worker.work(shared);
            let (mut at, mut end, mut stack) = (0, 0, 0);
            unsafe { GetCurrentThreadStackLimits(&mut at, &mut end) };
            while at < end {
                let mut part = MEMORY_BASIC_INFORMATION::default();
                let size = size_of::<MEMORY_BASIC_INFORMATION>();
                if unsafe { VirtualQuery(Some(at as *const _), &mut part, size) } == 0 {
                    break;
                }
                if part.State == MEM_COMMIT {
                    stack += part.RegionSize / 1024;
                }
                at += part.RegionSize;
            }
            println!(
                "the volume's thread reads {:?}; its stack takes {stack} KB, and all of it {} KB",
                shared.level(),
                private() as i64 - before as i64
            );
            assert!(shared.heard.load(SeqCst) == SILENCE && !shared.moved.load(SeqCst));
        });
        work.unwrap().join().unwrap();
    }
}
