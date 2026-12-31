//! A window's picture: a bitmap the size of the window that each frame is drawn into and
//! shown with per-pixel transparency. Screenshots use the same bitmaps to hold the frozen
//! screens and to blend their marks onto.

use std::cell::Cell;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindow,
    UpdateLayeredWindowIndirect,
};

/// A memory DC holding a top-down 32-bit DIB section the size of the window, made once and
/// reused for every frame so hovering doesn't allocate GDI objects on each mouse move.
pub struct Surface {
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
    /// The window that shows this picture as it is now, where, and how see-through.
    shown: Cell<Option<(HWND, POINT, u8)>>,
}

/// Shows what the layered window `hwnd` was last given at `opacity`, without drawing it anew.
pub fn fade(hwnd: HWND, opacity: u8) {
    let blend = blend(opacity);
    unsafe {
        let blend = Some(&raw const blend);
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            None,
            None,
            None,
            None,
            COLORREF(0),
            blend,
            ULW_ALPHA,
        );
    }
}

impl Surface {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let (width, height) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        if width == 0 || height == 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bitmap) =
                CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(memory);
                return None;
            };
            let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
            Some(Self {
                memory,
                bitmap,
                previous,
                bits: bits.cast(),
                width,
                height,
                shown: Cell::new(None),
            })
        }
    }

    /// A copy of `pixmap`, for blending onto a DC.
    pub fn from_pixmap(pixmap: &Pixmap) -> Option<Self> {
        let surface = Self::new(pixmap.width(), pixmap.height())?;
        surface.copy_from(pixmap);
        Some(surface)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// The memory DC the bitmap is selected into, for GDI to draw on or copy from.
    pub fn dc(&self) -> HDC {
        self.memory
    }

    /// The pixels, top row first, each blue, green, red, alpha.
    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.width * self.height * 4) as usize) }
    }

    #[allow(clippy::mut_from_ref)]
    pub fn bytes_mut(&self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height * 4) as usize)
        }
    }

    /// Copies in `canvas`, the same size, putting its colours in GDI's order. Returns the part
    /// that's different from before, if any is.
    fn copy_from(&self, canvas: &Pixmap) -> Option<RECT> {
        let wide = self.width as usize * 4;
        let mut row = vec![0; wide];
        let mut changed: Option<RECT> = None;
        let rows = self.bytes_mut().chunks_exact_mut(wide);
        for (y, (dst, src)) in rows.zip(canvas.data().chunks_exact(wide)).enumerate() {
            for (new, src) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                new.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
            }
            if dst == row.as_slice() {
                continue;
            }
            let differs = |(a, b): (&[u8], &[u8])| a != b;
            let mut pixels = dst.chunks_exact(4).zip(row.chunks_exact(4));
            let left = pixels.position(differs).unwrap_or(0) as i32;
            let mut pixels = dst.chunks_exact(4).zip(row.chunks_exact(4));
            let right = pixels
                .rposition(differs)
                .map_or(self.width, |x| x as i32 + 1);
            dst.copy_from_slice(&row);
            let y = y as i32;
            let part = changed.get_or_insert(RECT {
                left,
                top: y,
                right,
                bottom: y + 1,
            });
            part.left = part.left.min(left);
            part.right = part.right.max(right);
            part.bottom = y + 1;
        }
        changed
    }

    /// Blends this (premultiplied) picture onto `target` at `(x, y)`, stretched to `w` by `h`.
    pub fn blend_onto(&self, target: HDC, x: i32, y: i32, w: i32, h: i32) {
        let blend = blend(255);
        unsafe {
            let _ = AlphaBlend(
                target,
                x,
                y,
                w,
                h,
                self.memory,
                0,
                0,
                self.width,
                self.height,
                blend,
            );
        }
    }

    pub fn present(&self, hwnd: HWND, canvas: &Pixmap, position: POINT) {
        self.present_faded(hwnd, canvas, position, 255);
    }

    /// Shows `canvas` as a whole `opacity` see-through. Where the window shows the last one
    /// already, only the part that changed is handed to Windows, and nothing if none has.
    pub fn present_faded(&self, hwnd: HWND, canvas: &Pixmap, position: POINT, opacity: u8) {
        let changed = self.copy_from(canvas);
        if self.shown.get() == Some((hwnd, position, opacity)) && self.lies_at(hwnd, position) {
            match changed {
                None => return,
                Some(part) if self.show_part(hwnd, part, opacity) => return,
                Some(_) => {}
            }
        }
        self.fade(hwnd, position, opacity);
    }

    /// Whether the window is where it was put, and as big: Windows can move one by itself, as
    /// when a screen comes or goes.
    fn lies_at(&self, hwnd: HWND, position: POINT) -> bool {
        let mut place = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut place) }.is_ok()
            && (place.left, place.top) == (position.x, position.y)
            && (place.right - place.left, place.bottom - place.top) == (self.width, self.height)
    }

    /// Hands Windows `part` of the picture for the window that shows the rest of it already.
    /// Returns whether that worked.
    fn show_part(&self, hwnd: HWND, part: RECT, opacity: u8) -> bool {
        let (blend, source) = (blend(opacity), POINT::default());
        // The size stays as it is, but has to be said: without it Windows answers that all went
        // well, and shows nothing of it.
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &size,
            hdcSrc: self.memory,
            pptSrc: &source,
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: &part,
            ..Default::default()
        };
        unsafe { UpdateLayeredWindowIndirect(hwnd, &info) }.as_bool()
    }

    /// Shows what `canvas`, the same size as this, has new inside `area`, in a window that
    /// already shows the rest of it and stays where it is. Only those pixels are copied, and
    /// Windows is told that no others changed. Returns whether it took them.
    pub fn present_part(&self, hwnd: HWND, canvas: &Pixmap, area: RECT) -> bool {
        let across = |x: i32| x.clamp(0, self.width) as usize;
        let down = |y: i32| y.clamp(0, self.height) as usize;
        let (left, right) = (across(area.left), across(area.right));
        if left >= right || canvas.width() != self.width as u32 {
            return false;
        }
        let row = self.width as usize * 4;
        let (to, from) = (self.bytes_mut(), canvas.data());
        for y in down(area.top)..down(area.bottom).min(canvas.height() as usize) {
            let part = y * row + left * 4..y * row + right * 4;
            for (dst, src) in (to[part.clone()].chunks_exact_mut(4)).zip(from[part].chunks_exact(4))
            {
                dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
            }
        }
        self.show_part(hwnd, area, 255)
    }

    /// Shows what was last presented again, as a whole `opacity` see-through: a fade costs
    /// no drawing.
    pub fn fade(&self, hwnd: HWND, position: POINT, opacity: u8) {
        let blend = blend(opacity);
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let source = POINT::default();
        unsafe {
            let screen = GetDC(None);
            let shown = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&position),
                Some(&size),
                Some(self.memory),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
            let now = (hwnd, position, opacity);
            self.shown.set(shown.is_ok().then_some(now));
        }
    }
}

/// The picture over what's behind, as a whole `opacity` see-through.
fn blend(opacity: u8) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: opacity,
        AlphaFormat: AC_SRC_ALPHA as u8,
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memory, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{Color, Paint, Rect, Transform};

    fn dot(canvas: &mut Pixmap, x: f32, y: f32) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(200, 100, 50, 255));
        paint.anti_alias = false;
        let area = Rect::from_xywh(x, y, 1.0, 1.0).unwrap();
        canvas.fill_rect(area, &paint, Transform::identity(), None);
    }

    #[test]
    fn copying_a_picture_in_says_what_part_of_it_is_new() {
        let mut canvas = Pixmap::new(20, 10).unwrap();
        let surface = Surface::new(20, 10).unwrap();
        // Both are empty.
        assert_eq!(surface.copy_from(&canvas), None);
        dot(&mut canvas, 3.0, 2.0);
        dot(&mut canvas, 11.0, 6.0);
        let part = RECT {
            left: 3,
            top: 2,
            right: 12,
            bottom: 7,
        };
        assert_eq!(surface.copy_from(&canvas), Some(part));
        assert_eq!(surface.copy_from(&canvas), None);
        // In GDI's order: blue, green, red.
        let at = (6 * 20 + 11) * 4;
        assert_eq!(surface.bytes()[at..at + 4], [50, 100, 200, 255]);
        canvas.fill(Color::TRANSPARENT);
        assert_eq!(surface.copy_from(&canvas), Some(part));
        assert!(surface.bytes().iter().all(|&byte| byte == 0));
    }
    /// What only the screen can say: that a part handed to Windows is seen. Windows answers yes
    /// even when it shows nothing.
    /// `cargo test --release surface::tests::a_part_that_changed_is_seen -- --exact --include-ignored`
    #[test]
    #[ignore = "shows a small strip near the top of the screen for a moment"]
    fn a_part_that_changed_is_seen() {
        use windows::Win32::Graphics::Dwm::DwmFlush;
        use windows::Win32::Graphics::Gdi::GetPixel;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        };
        // In the screen's own pixels, whatever its scaling.
        let own = windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
        unsafe { windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(own) };
        let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let window = unsafe {
            CreateWindowExW(
                style | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                windows::core::w!("STATIC"),
                None,
                WS_POPUP,
                200,
                80,
                200,
                20,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let seen = |x: i32| unsafe {
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            let _ = DwmFlush();
            let _ = DwmFlush();
            let screen = GetDC(None);
            let colour = GetPixel(screen, x, 90).0;
            ReleaseDC(None, screen);
            colour
        };
        let surface = Surface::new(200, 20).unwrap();
        let mut canvas = Pixmap::new(200, 20).unwrap();
        canvas.fill(Color::from_rgba8(255, 0, 0, 255));
        let place = POINT { x: 200, y: 80 };
        surface.present(window, &canvas, place);
        let first = seen(250);
        let mut blue = Paint::default();
        blue.set_color(Color::from_rgba8(0, 0, 255, 255));
        let half = Rect::from_xywh(0.0, 0.0, 100.0, 20.0).unwrap();
        canvas.fill_rect(half, &blue, Transform::identity(), None);
        surface.present(window, &canvas, place);
        let (changed, beside) = (seen(250), seen(350));
        let _ = unsafe { DestroyWindow(window) };
        // GDI's order: blue, green, red.
        assert_eq!([first, changed, beside], [0x0000FF, 0xFF0000, 0x0000FF]);
    }
}
