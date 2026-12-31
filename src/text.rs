//! Text for the dock's own drawings, rendered by DirectWrite, Windows' modern text engine (GDI
//! if that can't start). Each text is drawn in the colour it will be shown in, white in dark
//! and a near-black in light, so its edges are shaped for that; its coverage then becomes the
//! alpha of a white image that can be laid over anything and tinted.

use tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
    DT_CALCRECT, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, FW_NORMAL, FW_SEMIBOLD, HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::core::{PCWSTR, w};

pub struct Style {
    /// Text height in pixels.
    pub size: f32,
    pub bold: bool,
}

/// Text as `render` gives it: the picture and the width the text takes, None if it has none.
pub type Rendered = Option<(Pixmap, u32)>;

/// Windows' letters come in three cuts: open and sturdy for the smallest text, plain for most,
/// and finer, closer ones for large. Which suits text `size` pixels tall at screen scale `s`.
fn face(size: f32, s: f32) -> PCWSTR {
    let points = size / s;
    if points < 11.5 {
        w!("Segoe UI Variable Small")
    } else if points < 19.5 {
        w!("Segoe UI Variable Text")
    } else {
        w!("Segoe UI Variable Display")
    }
}

thread_local! {
    /// Text is a little heavier than most on this thread now.
    static MEDIUM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Draws with `draw`, whose text is a little heavier: for glass, over which thin letters
/// get lost.
pub fn medium<R>(draw: impl FnOnce() -> R) -> R {
    let before = MEDIUM.replace(true);
    let drawn = draw();
    MEDIUM.set(before);
    drawn
}

/// The screen's scale.
fn scale() -> f32 {
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

/// Whether `text` is a figure that changes while it shows, as a clock, a share or a speed: its
/// digits are then all as wide, so that nothing beside it moves.
fn changes(text: &str) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let around = |i: usize| {
        let after = text[i + 1..].chars().next();
        digit(text[..i].chars().next_back()) && digit(after)
    };
    let clock = text.match_indices(':').any(|(i, _)| around(i));
    let share = text
        .strip_suffix('%')
        .is_some_and(|rest| digit(rest.chars().next_back()));
    let bare = !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    clock || share || bare || text.ends_with("B/s")
}

/// Renders `text` on one line no wider than `max_width`, shortened with an ellipsis if needed.
/// The image is exactly `max_width` wide and as tall as the line; the text sits at its left.
/// Returns the image and the width the text actually takes.
pub fn render(text: &str, style: &Style, max_width: u32) -> Option<(Pixmap, u32)> {
    draw(text, style, max_width, face(style.size, scale()))
}

/// How far into `text`, as [`render`] draws it whole, its letter at byte `at` starts, in parts
/// of a pixel.
pub fn place(text: &str, at: usize, style: &Style) -> f32 {
    if at == 0 {
        return 0.0;
    }
    let face = face(style.size, scale());
    let units = text[..at].encode_utf16().count() as u32;
    // If DirectWrite can't start, by the picture GDI makes.
    direct::place(text, units, style, face)
        .or_else(|| Some(draw(&text[..at], style, 4000, face)?.1 as f32))
        .unwrap_or_default()
}

/// Renders `text` as [`render`] does, in a font whose letters are all one width, for code.
pub fn render_mono(text: &str, style: &Style, max_width: u32) -> Option<(Pixmap, u32)> {
    draw(text, style, max_width, w!("Consolas"))
}

fn draw(text: &str, style: &Style, max_width: u32, face: PCWSTR) -> Option<(Pixmap, u32)> {
    let height = (style.size * 1.45).ceil() as i32;
    let width = max_width as i32;
    if width <= 0 || height <= 0 {
        return None;
    }
    // Windows reads the first letter even of empty text, which crashes: there isn't one.
    if text.is_empty() {
        return Some((Pixmap::new(width as u32, height as u32)?, 0));
    }
    unsafe {
        let memory = CreateCompatibleDC(None);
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
        let Ok(bitmap) = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(memory);
            return None;
        };
        let font = CreateFontW(
            -(style.size.round() as i32),
            0,
            0,
            0,
            if style.bold {
                FW_SEMIBOLD.0
            } else {
                FW_NORMAL.0
            } as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            face,
        );
        let old_bitmap = SelectObject(memory, HGDIOBJ(bitmap.0));
        let old_font = SelectObject(memory, HGDIOBJ(font.0));
        // DirectWrite first; the font made above is only for GDI, if that fails.
        if let Some(used) = direct::draw(memory, width, height, text, style, face) {
            let len = (width * height * 4) as usize;
            let source = std::slice::from_raw_parts(bits.cast::<u8>(), len);
            let mut rgba = Vec::with_capacity(len);
            for px in source.chunks_exact(4) {
                // Premultiplied: the alpha is the coverage, whatever the colour.
                let coverage = px[3];
                rgba.extend_from_slice(&[coverage, coverage, coverage, coverage]);
            }
            SelectObject(memory, old_font);
            SelectObject(memory, old_bitmap);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
            let pixmap = Pixmap::from_vec(rgba, IntSize::from_wh(width as u32, height as u32)?)?;
            return Some((pixmap, used));
        }
        SetBkMode(memory, TRANSPARENT);
        SetTextColor(memory, COLORREF(0x00FF_FFFF));

        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut measure = RECT {
            right: width,
            bottom: height,
            ..Default::default()
        };
        DrawTextW(
            memory,
            &mut wide,
            &mut measure,
            DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS | DT_VCENTER | DT_CALCRECT,
        );
        let used = measure.right.clamp(0, width) as u32;
        let mut area = RECT {
            right: width,
            bottom: height,
            ..Default::default()
        };
        let format = DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS | DT_VCENTER;
        DrawTextW(memory, &mut wide, &mut area, format);

        let len = (width * height * 4) as usize;
        let source = std::slice::from_raw_parts(bits.cast::<u8>(), len);
        let mut rgba = Vec::with_capacity(len);
        for px in source.chunks_exact(4) {
            let coverage = px[0].max(px[1]).max(px[2]);
            rgba.extend_from_slice(&[coverage, coverage, coverage, coverage]);
        }

        SelectObject(memory, old_font);
        SelectObject(memory, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);

        let pixmap = Pixmap::from_vec(rgba, IntSize::from_wh(width as u32, height as u32)?)?;
        Some((pixmap, used))
    }
}

/// Drawing with DirectWrite through a Direct2D target bound to the bitmap's device context.
mod direct {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
        D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
        DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
        DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
        IDWriteTextLayout,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Gdi::HDC;
    use windows::core::{PCWSTR, w};

    struct Engine {
        write: IDWriteFactory,
        target: ID2D1DCRenderTarget,
    }

    thread_local! {
        /// Made once per thread on first use; None if DirectWrite or Direct2D can't start.
        /// Never let go: a thread's own values are dropped as it exits, while Windows holds
        /// its loader lock, and releasing these then hangs the thread for good.
        static ENGINE: std::mem::ManuallyDrop<Option<Engine>> =
            std::mem::ManuallyDrop::new(start());
    }

    fn start() -> Option<Engine> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            // In software: small text needs no graphics card, whose driver would cost tens of
            // megabytes and many threads. 96 DPI: one unit is one pixel, as the sizes given
            // are already in pixels.
            let target = factory
                .CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                })
                .ok()?;
            Some(Engine { write, target })
        }
    }

    /// Draws `text` into the bitmap selected into `dc`, `width` by `height`, as `super::draw`
    /// describes. Returns the width it takes, or None if it couldn't be drawn this way.
    pub(super) fn draw(
        dc: HDC,
        width: i32,
        height: i32,
        text: &str,
        style: &super::Style,
        face: PCWSTR,
    ) -> Option<u32> {
        ENGINE.with(|engine| {
            let engine = engine.as_ref()?;
            unsafe { engine.draw(dc, width, height, text, style, face) }
        })
    }

    /// Where the UTF-16 unit `at` of `text` starts; None if DirectWrite can't start.
    pub(super) fn place(text: &str, at: u32, style: &super::Style, face: PCWSTR) -> Option<f32> {
        ENGINE.with(|engine| {
            let engine = engine.as_ref()?;
            unsafe {
                let (layout, _) = engine.lay_out(text, style, face, 1.0e6, 100.0)?;
                let (mut x, mut y) = (0.0, 0.0);
                let mut letter = DWRITE_HIT_TEST_METRICS::default();
                layout
                    .HitTestTextPosition(at, false, &mut x, &mut y, &mut letter)
                    .ok()?;
                Some(x)
            }
        })
    }

    impl Engine {
        /// `text` laid out on one line with `room` by `height` for it, and the format it's in.
        unsafe fn lay_out(
            &self,
            text: &str,
            style: &super::Style,
            face: PCWSTR,
            room: f32,
            height: f32,
        ) -> Option<(IDWriteTextLayout, IDWriteTextFormat)> {
            unsafe {
                let weight = match (style.bold, super::MEDIUM.get()) {
                    (true, true) => DWRITE_FONT_WEIGHT_BOLD,
                    (true, false) => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    (false, true) => DWRITE_FONT_WEIGHT_MEDIUM,
                    (false, false) => DWRITE_FONT_WEIGHT_NORMAL,
                };
                let format = self
                    .write
                    .CreateTextFormat(
                        face,
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        style.size,
                        w!(""),
                    )
                    .ok()?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
                format
                    .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)
                    .ok()?;
                let wide: Vec<u16> = text.encode_utf16().collect();
                let layout = self
                    .write
                    .CreateTextLayout(&wide, &format, room, height)
                    .ok()?;
                if super::changes(text)
                    && let Ok(figures) = self.write.CreateTypography()
                {
                    let whole = DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: wide.len() as u32,
                    };
                    let even = DWRITE_FONT_FEATURE {
                        nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                        parameter: 1,
                    };
                    let _ = figures.AddFontFeature(even);
                    let _ = layout.SetTypography(&figures, whole);
                }
                Some((layout, format))
            }
        }

        #[allow(clippy::too_many_arguments)]
        unsafe fn draw(
            &self,
            dc: HDC,
            width: i32,
            height: i32,
            text: &str,
            style: &super::Style,
            face: PCWSTR,
        ) -> Option<u32> {
            unsafe {
                let (w, h) = (width as f32, height as f32);
                let (layout, format) = self.lay_out(text, style, face, w, h)?;
                let sign = self.write.CreateEllipsisTrimmingSign(&format).ok()?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                layout.SetTrimming(&trimming, &sign).ok()?;
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics).ok()?;
                let whole = metrics.widthIncludingTrailingWhitespace;
                let used = (whole.ceil() as i32).clamp(0, width) as u32;

                let area = RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                };
                self.target.BindDC(dc, &area).ok()?;
                let (r, g, b) = crate::theme::ink_rgb();
                let ink = D2D1_COLOR_F {
                    r: f32::from(r) / 255.0,
                    g: f32::from(g) / 255.0,
                    b: f32::from(b) / 255.0,
                    a: 1.0,
                };
                let brush = self.target.CreateSolidColorBrush(&ink, None).ok()?;
                self.target.BeginDraw();
                self.target.Clear(Some(&D2D1_COLOR_F::default()));
                self.target
                    .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                self.target.DrawTextLayout(
                    windows_numerics::Vector2 { x: 0.0, y: 0.0 },
                    &layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                self.target.EndDraw(None, None).ok()?;
                Some(used)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_a_blank_image() {
        let style = Style {
            size: 13.0,
            bold: false,
        };
        let (image, used) = render("", &style, 100).unwrap();
        assert_eq!((image.width(), used), (100, 0));
        assert!(image.data().iter().all(|b| *b == 0));
    }

    /// What drawing the first words costs in memory, and the next ones.
    #[test]
    #[ignore = "weighs the text engine: run alone with --nocapture"]
    fn weigh_the_engine() {
        use windows::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        let taken = |when: &str| {
            let mut now = PROCESS_MEMORY_COUNTERS_EX::default();
            let size = size_of_val(&now) as u32;
            let _ = unsafe {
                K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut now).cast(), size)
            };
            println!("{:>6.2} MB {when}", now.PrivateUsage as f64 / 1_048_576.0);
        };
        taken("at first");
        for size in [16.25, 13.75, 27.5] {
            let style = Style { size, bold: false };
            render("Tue Dec 29", &style, 300);
            taken(&format!("after words {size} pixels tall"));
            let style = Style { size, bold: true };
            render("Google Chrome 0123456789", &style, 500);
            taken(&format!("after bold ones {size} tall"));
        }
        for i in 0..400 {
            let style = Style {
                size: 16.25,
                bold: i % 2 == 0,
            };
            render(&format!("Line {i} of many"), &style, 500);
        }
        taken("after 400 more");
    }

    #[test]
    fn a_clock_keeps_its_width_as_its_digits_change() {
        let style = Style {
            size: 16.25,
            bold: false,
        };
        let wide = |text: &str| render(text, &style, 600).unwrap().1;
        assert_eq!(wide("Tue Dec 29   1:11 PM"), wide("Tue Dec 29   4:58 PM"));
        assert_eq!(wide("11%"), wide("48%"));
        assert_eq!(wide("111 KB/s"), wide("845 KB/s"));
        // Names keep the letters' own spacing.
        assert!(wide("Windows 11 a") < wide("Windows 48 a"));
        for (text, does) in [
            ("4:59", true),
            ("100%", true),
            ("62", true),
            ("Windows 11", false),
            ("50% off", false),
            ("Note: 3", false),
            ("", false),
        ] {
            assert_eq!(changes(text), does, "{text}");
        }
    }

    #[test]
    fn the_places_of_the_letters_run_from_the_start_to_the_end_of_a_text() {
        let style = Style {
            size: 22.0,
            bold: false,
        };
        // Digits that change take the same room wherever the text is cut.
        for text in ["visual studio ", "timer 12:30", "naïve 🙂 dog"] {
            let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]);
            let places: Vec<f32> = ends.map(|i| place(text, i, &style)).collect();
            assert_eq!(places[0], 0.0);
            assert!(places.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
            let used = render(text, &style, 600).unwrap().1 as f32;
            assert!((places.last().unwrap() - used).abs() <= 1.0, "{text}");
        }
    }
}
