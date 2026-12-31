//! How Macbar's panels come and go: a short fade, drawn by Windows from the picture that's
//! there already. A panel that closes is gone at once for everything but the eye: its picture
//! and glass move to a window of their own, which the pointer passes through, and fade there,
//! so nothing waits for it. Nothing fades with Windows' animations off or on battery saver.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetWindowPos, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use windows::core::w;

use crate::glass::Glass;
use crate::surface::Surface;

/// How long a panel takes to come and to go, in milliseconds.
const IN_MS: f32 = 100.0;
const OUT_MS: f32 = 130.0;
/// The longest a panel waits for its glass before it comes without.
const LONGEST_WAIT_MS: u128 = 120;
/// The timer a panel's window steps its coming with, and how often: Windows rounds it up to a
/// frame.
pub const TIMER: usize = 0xFADE;
const FRAME_MS: u32 = 10;

/// Fast at first and gentle at the end.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Whether anything moves at all.
fn moves() -> bool {
    !crate::island::song::still()
}

/// A panel's coming: how far along it is.
#[derive(Default)]
pub struct Coming {
    since: Cell<Option<Instant>>,
    /// Its glass isn't on the screen yet, and nothing else of it shows until it is: words over
    /// the window behind it would flash by.
    waits: Cell<bool>,
}

impl Coming {
    /// Starts it for the panel `hwnd`, whose window then gets [`TIMER`] until it's there.
    pub fn start(&self, hwnd: HWND) {
        if moves() {
            self.since.set(Some(Instant::now()));
            self.waits.set(true);
            crate::win::start_timer(hwnd, TIMER, FRAME_MS);
        }
    }

    /// How much of the panel shows, from 0 to 1.
    pub fn opacity(&self) -> f32 {
        match self.since.get() {
            Some(_) if self.waits.get() => 0.0,
            Some(since) => ease(since.elapsed().as_secs_f32() * 1000.0 / IN_MS),
            None => 1.0,
        }
    }

    /// The same as Windows counts it.
    pub fn alpha(&self) -> u8 {
        (self.opacity() * 255.0).round() as u8
    }

    /// Starts to show once the glass is `ready`, or has kept it waiting for too long.
    fn wait(&self, ready: bool) {
        let long = |since: Instant| since.elapsed().as_millis() >= LONGEST_WAIT_MS;
        if self.waits.get() && (ready || self.since.get().is_none_or(long)) {
            self.waits.set(false);
            self.since.set(Some(Instant::now()));
        }
    }

    /// One frame of it, in answer to [`TIMER`].
    pub fn step<'a>(
        &self,
        hwnd: HWND,
        surface: Option<&Surface>,
        position: POINT,
        glasses: impl IntoIterator<Item = &'a Glass>,
    ) {
        let glasses: Vec<&Glass> = glasses.into_iter().collect();
        self.wait(glasses.iter().all(|glass| glass.ready()));
        let opacity = self.opacity();
        if opacity >= 1.0 {
            self.since.set(None);
            crate::win::stop_timer(hwnd, TIMER);
        }
        if let Some(surface) = surface {
            surface.fade(hwnd, position, (opacity * 255.0).round() as u8);
        }
        for glass in glasses {
            glass.fade(opacity);
        }
    }
}

/// A panel that has closed, while its picture fades.
struct Gone {
    hwnd: HWND,
    surface: Surface,
    position: POINT,
    glasses: Vec<Glass>,
    since: Instant,
    /// How much of it showed as it closed.
    from: f32,
}

impl Drop for Gone {
    fn drop(&mut self) {
        // Its glass goes with it.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

thread_local! {
    static GONE: RefCell<Vec<Gone>> = const { RefCell::new(Vec::new()) };
}

/// Fades the picture of a panel that has just closed at `position`, with the glass under it.
/// Called while the panel's own window still shows, so there's no frame without either.
pub fn away(surface: Option<Surface>, position: POINT, glasses: Vec<Glass>, from: f32) {
    let Some(surface) = surface.filter(|_| moves() && from > 0.0) else {
        return;
    };
    crate::win::register(crate::win::bare_class(w!("MacbarGone"), gone_proc));
    let Ok(hwnd) = crate::win::popup(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        w!("MacbarGone"),
        w!(""),
    ) else {
        return;
    };
    surface.fade(hwnd, position, (from * 255.0).round() as u8);
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
    }
    for glass in &glasses {
        glass.restack(hwnd);
    }
    let gone = Gone {
        hwnd,
        surface,
        position,
        glasses,
        since: Instant::now(),
        from,
    };
    GONE.with_borrow_mut(|all| all.push(gone));
    crate::win::start_timer(hwnd, TIMER, FRAME_MS);
}

/// Ends every fade at once, for a picture of the screen without them.
pub fn finish() {
    // Taken out first: destroying a window sends it messages.
    let all = GONE.with_borrow_mut(std::mem::take);
    drop(all);
}

unsafe extern "system" fn gone_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message != WM_TIMER || wparam.0 != TIMER {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let ended = GONE.with_borrow_mut(|all| {
        let i = all.iter().position(|gone| gone.hwnd == hwnd)?;
        let gone = &all[i];
        let left = gone.from * (1.0 - gone.since.elapsed().as_secs_f32() * 1000.0 / OUT_MS);
        if left <= 0.0 {
            return Some(all.swap_remove(i));
        }
        gone.surface
            .fade(hwnd, gone.position, (left * 255.0).round() as u8);
        for glass in &gone.glasses {
            glass.fade(left);
        }
        None
    });
    // Out here, as destroying the window sends it messages.
    drop(ended);
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_comes_fast_and_settles() {
        assert_eq!(ease(0.0), 0.0);
        assert!(ease(0.5) > 0.8);
        assert_eq!(ease(1.0), 1.0);
        assert_eq!(ease(7.0), 1.0);
    }

    #[test]
    fn a_panel_that_does_not_come_is_there() {
        let coming = Coming::default();
        assert_eq!((coming.opacity(), coming.alpha()), (1.0, 255));
        coming.since.set(Some(Instant::now()));
        assert!(coming.opacity() < 0.5);
    }

    #[test]
    fn nothing_shows_before_the_glass_does() {
        let ago = |ms| Instant::now().checked_sub(std::time::Duration::from_millis(ms));
        let coming = Coming::default();
        coming.since.set(ago(60));
        coming.waits.set(true);
        coming.wait(false);
        assert_eq!(coming.alpha(), 0);
        coming.wait(true);
        assert!(
            !coming.waits.get() && coming.opacity() < 0.5,
            "from the start"
        );
        // Glass that never comes doesn't keep it away.
        coming.waits.set(true);
        coming.since.set(ago(130));
        coming.wait(false);
        assert!(!coming.waits.get());
    }
}
