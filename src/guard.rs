//! Gives the screen back if Macbar dies. A crash inside Windows' own code, or End task in Task
//! Manager, ends Macbar before it can show the taskbar again, so a second copy of the program
//! (`macbar.exe --guard <process id>`) sleeps until the Dock ends and, unless it quit by
//! itself, puts back what it had changed.
//!
//! It also has Alt+/, which goes between the Mac look and Windows' own: the Dock quits, giving
//! everything back, and this sleeping copy alone stays, to start it again at the next Alt+/.

use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, WAIT_EVENT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetExitCodeProcess, INFINITE, OpenEventW, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, SetEvent,
    TerminateProcess,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_OEM_2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PeekMessageW, PostMessageW, QS_ALLINPUT, WM_CLOSE, WM_HOTKEY,
};
use windows::core::{PCWSTR, w};

use crate::{running, shake, shell};

const FLAG: &str = "--guard";
/// How long a Dock that's being restarted gets to come back before the taskbar does.
const RESTART: Duration = Duration::from_millis(700);

/// The event a copy waits on while Windows has its own look, set to send it away: Macbar was
/// started some other way, or is being installed or uninstalled.
const WAITING: PCWSTR = w!("Local\\Macbar.Waiting");
const SWITCH: i32 = 1;
/// How soon Alt+/ is asked for again while another guard, just ending, still has it, and how
/// long after once it's clear that another app does.
const RETRY: Duration = Duration::from_millis(400);
const RETRY_SLOWLY: Duration = Duration::from_secs(30);
const QUICK_RETRIES: u32 = 12;
/// How long a Dock that was asked to quit gets, before it's taken for hung and ended.
const HUNG: Duration = Duration::from_secs(5);
/// A Dock that ran this long before it crashed is started again. One that crashes sooner
/// would only do so over and over.
const STEADY: Duration = Duration::from_secs(20);
/// One that crashes again within this time of its start counts as the same trouble, and after
/// this many starts in a row it stays away until Alt+/: the taskbar would only come and go.
const SETTLED: Duration = Duration::from_secs(600);
const MOST_STARTS: u32 = 3;
/// How often in a row the Dock was started after a crash. The Dock hands it on to its guard,
/// as every program does with its environment.
const STARTS: &str = "MACBAR_STARTED_AFTER_CRASH";

/// Sends away the copy that waits for Alt+/ while Windows has its own look, if there is one.
/// Returns whether there was.
pub fn dismiss_waiting() -> bool {
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, WAITING) }) else {
        return false;
    };
    unsafe {
        let _ = SetEvent(event);
        let _ = CloseHandle(event);
    }
    true
}

/// Has every waiting copy go, and gives them a moment to: one may only just have started to
/// wait.
pub fn dismiss_all_waiting() {
    for _ in 0..20 {
        if !dismiss_waiting() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What ended a wait.
#[derive(PartialEq)]
enum Woke {
    Signalled,
    Pressed,
    TimeUp,
}

/// Alt+/, for as long as this is kept.
struct Switch {
    taken: bool,
    tries: u32,
}

impl Switch {
    fn new() -> Self {
        let mut switch = Self {
            taken: false,
            tries: 0,
        };
        switch.take();
        switch
    }

    fn take(&mut self) {
        if !self.taken {
            self.tries += 1;
            let keys = MOD_ALT | MOD_NOREPEAT;
            self.taken =
                unsafe { RegisterHotKey(None, SWITCH, keys, u32::from(VK_OEM_2.0)) }.is_ok();
        }
    }

    /// How long to sleep at most, with `until` the time to wake at.
    fn patience(&self, until: Option<Instant>) -> u32 {
        let retry = match (self.taken, self.tries <= QUICK_RETRIES) {
            (true, _) => None,
            (false, true) => Some(RETRY),
            (false, false) => Some(RETRY_SLOWLY),
        };
        let left = until.map(|until| until.saturating_duration_since(Instant::now()));
        let least = [retry, left].into_iter().flatten().min();
        // Rounded up, so it doesn't wake just before the time and sleep for nothing.
        least.map_or(INFINITE, |time| time.as_millis() as u32 + 1)
    }

    /// Sleeps until `event` is signalled, Alt+/ is pressed, or `until` comes.
    fn wait(&mut self, event: HANDLE, until: Option<Instant>) -> Woke {
        loop {
            let patience = self.patience(until);
            let woke: WAIT_EVENT =
                unsafe { MsgWaitForMultipleObjects(Some(&[event]), false, patience, QS_ALLINPUT) };
            if woke == WAIT_OBJECT_0 {
                return Woke::Signalled;
            }
            self.take();
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message == WM_HOTKEY {
                    return Woke::Pressed;
                }
            }
            if until.is_some_and(|until| Instant::now() >= until) {
                return Woke::TimeUp;
            }
        }
    }
}

impl Drop for Switch {
    fn drop(&mut self) {
        if self.taken {
            unsafe {
                let _ = UnregisterHotKey(None, SWITCH);
            }
        }
    }
}

/// Has the Dock of process `dock` quit, as Quit Macbar does.
fn ask_to_quit(dock: u32) {
    let mut after: Option<HWND> = None;
    while let Ok(found) = unsafe { FindWindowExW(None, after, w!("MacbarDock"), None) } {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(found, Some(&mut process)) };
        if process == dock {
            unsafe {
                let _ = PostMessageW(Some(found), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        after = Some(found);
    }
}

/// Windows has its own look: sleeps until Alt+/ starts Macbar again, or another copy sends
/// this one away.
fn wait_for_return(mut switch: Switch) {
    let Ok(event) = (unsafe { CreateEventW(None, false, false, WAITING) }) else {
        return;
    };
    // Macbar may have been started again just before the event was there to say so.
    let sent_away =
        running::other_macbar().is_some() || switch.wait(event, None) == Woke::Signalled;
    unsafe {
        let _ = CloseHandle(event);
    }
    // The new Dock's guard takes the keys over.
    drop(switch);
    if !sent_away && let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).env_remove(STARTS).spawn();
    }
}

/// Which start in a row it is if a Dock that crashed after `lasted` is started again, with
/// `before` such starts before it. None if it's to stay away.
fn next_start(lasted: Duration, before: u32) -> Option<u32> {
    let before = if lasted >= SETTLED { 0 } else { before };
    (lasted >= STEADY && before < MOST_STARTS).then_some(before + 1)
}

/// The process this copy of Macbar is to guard, if that's what it was started for.
pub fn guarding() -> Option<u32> {
    let mut arguments = std::env::args().skip_while(|a| a != FLAG);
    arguments.next()?;
    arguments.next()?.parse().ok()
}

/// Starts the guard of this process.
pub fn start() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe)
            .arg(FLAG)
            .arg(std::process::id().to_string())
            .spawn();
    }
}

/// Waits for process `dock` to end, then gives the screen back unless it did so itself.
pub fn run(dock: u32) {
    let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE;
    let Ok(process) = (unsafe { OpenProcess(access, false, dock) }) else {
        return;
    };
    let since = Instant::now();
    let mut switch = Switch::new();
    // When Alt+/ first had the Dock asked to quit.
    let mut asked: Option<Instant> = None;
    loop {
        match switch.wait(process, asked.map(|at| at + HUNG)) {
            Woke::Signalled => break,
            Woke::Pressed => {
                asked.get_or_insert_with(Instant::now);
                ask_to_quit(dock);
            }
            // It hangs, with Windows' taskbar hidden: ended here, it counts as a crash below.
            Woke::TimeUp => {
                unsafe {
                    let _ = TerminateProcess(process, 1);
                }
                asked = Some(Instant::now());
            }
        }
    }
    let switching = asked.is_some();
    let quit = ended_well(process);
    let before = std::env::var(STARTS).ok().and_then(|n| n.parse().ok());
    let comes_back =
        next_start(since.elapsed(), before.unwrap_or(0)).filter(|_| !switching && crashed(process));
    unsafe {
        let _ = CloseHandle(process);
    }
    if quit {
        if switching {
            wait_for_return(switch);
        }
        return;
    }
    drop(switch);
    // It may have been peeking at a window.
    crate::peek::end();
    // It may have been big, being shaken.
    shake::restore_pointers();
    std::thread::sleep(RESTART);
    // Started again already: the screen is that one's now.
    if running::other_macbar().is_some() {
        return;
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    shell::give_screen_back(false);
    if minimize_animation_wanted() {
        running::set_minimize_animation(true);
    }
    // A crash isn't the end of it: the Dock comes back by itself.
    if let Some(start) = comes_back
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = Command::new(exe).env(STARTS, start.to_string()).spawn();
        return;
    }
    // Alt+/ still brings the Dock back.
    wait_for_return(Switch::new());
}

/// Whether `process`, which has ended, quit by itself: a crash, or being ended by another
/// program, leaves another exit code.
fn ended_well(process: HANDLE) -> bool {
    let mut code = 1;
    unsafe { GetExitCodeProcess(process, &mut code) }.is_ok() && code == 0
}

/// Whether `process` ended by a fault of its own. Windows gives those codes from 0xC0000000 on;
/// End task and the like give small ones, and what was ended on purpose stays away.
fn crashed(process: HANDLE) -> bool {
    let mut code = 0;
    unsafe { GetExitCodeProcess(process, &mut code) }.is_ok() && code >= 0xC000_0000
}

/// Whether the user has Windows' minimize animation on. Macbar only ever turns it off without
/// saving that, so the saved setting is theirs.
fn minimize_animation_wanted() -> bool {
    let mut text = [0u16; 8];
    let mut size = size_of_val(&text) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Control Panel\Desktop\WindowMetrics"),
            w!("MinAnimate"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && text[0] != u16::from(b'0')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;

    #[test]
    fn a_dock_that_keeps_crashing_stays_away_in_the_end() {
        let minute = Duration::from_secs(60);
        assert_eq!(next_start(Duration::from_secs(5), 0), None);
        assert_eq!(next_start(minute, 0), Some(1));
        assert_eq!(next_start(minute, MOST_STARTS - 1), Some(MOST_STARTS));
        assert_eq!(next_start(minute, MOST_STARTS), None);
        // Now and then in a night is no such trouble.
        assert_eq!(next_start(90 * minute, MOST_STARTS), Some(1));
    }

    #[test]
    fn only_quitting_counts_as_quitting() {
        // Exit codes of a quit, of End task, and of an access violation.
        for (code, quit, crash) in [
            ("0", true, false),
            ("1", false, false),
            ("-1073741819", false, true),
        ] {
            let mut child = Command::new("cmd")
                .args(["/c", "exit", code])
                // CREATE_NO_WINDOW: a test has no console to share, so each would flash up its own.
                .creation_flags(0x0800_0000)
                .spawn()
                .unwrap();
            let _ = child.wait();
            let process = HANDLE(child.as_raw_handle());
            assert_eq!(ended_well(process), quit, "exit code {code}");
            assert_eq!(crashed(process), crash, "exit code {code}");
        }
    }
}
