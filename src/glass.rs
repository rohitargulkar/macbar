//! Glass for Macbar's panels (the Dock, the menu bar and the rest): what's under a panel shows
//! through blurred, as on macOS. The panels are layered windows, which the compositor can't
//! blur behind, so a window with no surface of its own lies right under each, over the same
//! area, and the compositor draws the glass there: the blurred backdrop under a tint, with light
//! falling on it from the top left and a fine bright line along its top, over a soft shadow, cut to the panel's rounded
//! shape, which follows the panel as it changes size and slides. The pointer passes straight
//! through it. A panel that opens over an app gets flat glass, as macOS's looks there.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};

use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBrush, CompositionColorGradientStop, CompositionEffectBrush,
    CompositionEffectSourceParameter, CompositionLinearGradientBrush, CompositionMappingMode,
    CompositionRoundedRectangleGeometry, CompositionVisualSurface, Compositor, ContainerVisual,
    ShapeVisual, SpriteVisual,
};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1ColorMatrix, Common::D2D1_COLORMATRIX_ALPHA_MODE_PREMULTIPLIED as PREMULTIPLIED_MODE,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
    ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, GUID, HSTRING, Interface, PCWSTR, implement, w};
use windows_numerics::{Vector2, Vector3};

/// The glass's place inside its panel's window: left, top, width and height, and its corners'
/// radius, in pixels.
#[derive(Clone, Copy, PartialEq)]
pub struct Bar {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

/// What a panel's glass looks like: its tint as red, green, blue and alpha, in dark and in
/// light, and its edge.
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub tint: ([u8; 4], [u8; 4]),
    /// Light on its face, and a fine line of it along its top and its bottom.
    pub rim: bool,
    /// A soft shadow under it: blur radius, how far down, and how dark (alpha) in dark and in
    /// light.
    pub shadow: Option<(f32, f32, (u8, u8))>,
    /// How much the colours behind are lifted: 1 leaves them, 1.4 is CSS's `saturate(140%)`.
    pub saturation: f32,
}

impl Look {
    /// It for a screen of scale `s`: its shadow as big there as on any other.
    fn at(self, s: f32) -> Self {
        Self {
            shadow: self
                .shadow
                .map(|(blur, down, alpha)| (blur * s, down * s, alpha)),
            ..self
        }
    }
}

/// The screen's scale.
pub fn scale() -> f32 {
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

/// The colour of all of Macbar's glass: a deep blue in dark, the palest one in light, with
/// enough of it for words to read over anything.
const TINT: ([u8; 4], [u8; 4]) = ([11, 20, 40, 200], [239, 246, 255, 173]);

/// The Dock.
pub const DOCK: Look = Look {
    tint: TINT,
    rim: true,
    shadow: Some((20.0, 5.0, (87, 56))),
    saturation: 1.0,
};

/// The menu bar: with no light or edge, which would run along the screen's own.
pub const MENU_BAR: Look = Look {
    rim: false,
    shadow: None,
    ..DOCK
};

/// Panels: one sheet of the same glass each.
pub const PANEL: Look = DOCK;

/// Cards that stand in a column, such as Notification Center's: the same with a shorter
/// shadow, which would otherwise fall on the card below.
pub const CARD: Look = Look {
    shadow: Some((12.0, 4.0, (76, 48))),
    ..PANEL
};

/// Small labels, such as an app's name over its Dock icon, with a small shadow.
pub const LABEL: Look = Look {
    shadow: Some((8.0, 2.0, (76, 48))),
    ..PANEL
};

/// White light, none of it yet: `stops` are how far along each is and its strength.
fn light(c: &Compositor, stops: &[(f32, u8)]) -> windows::core::Result<Light> {
    let brush = c.CreateLinearGradientBrush()?;
    brush.SetMappingMode(CompositionMappingMode::Absolute)?;
    let mut made = Vec::with_capacity(stops.len());
    for &(at, alpha) in stops {
        let stop = c.CreateColorGradientStopWithOffsetAndColor(at, rgba(255, 255, 255, alpha))?;
        brush.ColorStops()?.Append(&stop)?;
        made.push(stop);
    }
    Ok(Light { brush, stops: made })
}

/// A gradient that's put in place once the glass has a size.
struct Light {
    brush: CompositionLinearGradientBrush,
    stops: Vec<CompositionColorGradientStop>,
}

impl Light {
    fn run(&self, from: (f32, f32), to: (f32, f32)) -> windows::core::Result<()> {
        self.brush.SetStartPoint(v2(from.0, from.1))?;
        self.brush.SetEndPoint(v2(to.0, to.1))
    }
}

/// The Glass setting is on. Off until Macbar reads its settings, and so in tests' pictures.
#[cfg(not(test))]
static ON: AtomicBool = AtomicBool::new(false);
/// Liquid Glass is set to Tinted.
static TINTED: AtomicBool = AtomicBool::new(false);
/// How much of what a tint lets through Tinted takes away.
const TINTED_SHARE: f32 = 0.45;
/// Windows' "Transparency effects" is on. Without it Windows hands out a solid colour in place
/// of the blur, so there's no glass and every panel draws its own background as before.
static CLEAR: AtomicBool = AtomicBool::new(true);
/// Counts changes to Windows' transparency and colours, and to Clear or Tinted; each glass made
/// before the latest is made afresh.
static GENERATION: AtomicU32 = AtomicU32::new(0);

/// Turns glass on or off everywhere, as the setting says.
pub fn set_on(on: bool) {
    // Each test has its own, so that none beside it makes real glass.
    #[cfg(test)]
    return TEST_ON.set(on);
    #[cfg(not(test))]
    ON.store(on, Ordering::Relaxed);
}

#[cfg(test)]
thread_local! {
    static TEST_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes every glass Tinted or Clear, as the setting says. Returns whether that changed, so
/// what's showing is drawn again.
pub fn set_tinted(tinted: bool) -> bool {
    let changed = TINTED.swap(tinted, Ordering::Relaxed) != tinted;
    if changed {
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    changed
}

/// Whether glass is Tinted now.
pub fn tinted() -> bool {
    TINTED.load(Ordering::Relaxed)
}

/// A tint's red, green, blue and alpha as the glass takes it: as it is when Clear, more
/// solid when Tinted.
pub fn tint(colour: [u8; 4], tinted: bool) -> [u8; 4] {
    let [r, g, b, a] = colour;
    if !tinted {
        return colour;
    }
    let more = f32::from(255 - a) * TINTED_SHARE;
    [r, g, b, a + more.round() as u8]
}

/// Windows' transparency or colours changed: every glass is made afresh at its next showing,
/// as a blur made while transparency was off stays solid even once it's on.
pub fn changed() {
    CLEAR.store(transparency_on(), Ordering::Relaxed);
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Whether Windows' "Transparency effects" is on, as last read.
pub fn transparent() -> bool {
    CLEAR.load(Ordering::Relaxed)
}

/// Whether panels have glass under them now.
pub fn on() -> bool {
    #[cfg(test)]
    let on = TEST_ON.get();
    #[cfg(not(test))]
    let on = ON.load(Ordering::Relaxed);
    on && CLEAR.load(Ordering::Relaxed)
}

/// The glass under one panel. Nothing is made until it first shows.
pub struct Glass {
    look: Look,
    window: Option<HWND>,
    /// Made the first time the glass shows.
    scene: Option<Scene>,
    /// Where the window is on screen, while it's showing.
    placed: Option<RECT>,
    bar: Option<Bar>,
    /// The `GENERATION` the scene was made in.
    generation: u32,
    /// The compositor couldn't make it: the panel draws its own background.
    failed: bool,
    /// When the compositor had it on the screen, since it was last put there.
    shown: Option<Arc<OnceLock<Instant>>>,
}

struct Scene {
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    shadow_host: SpriteVisual,
    /// The bar's shape, drawn off screen for the shadow to take its shape from.
    mask: ShapeVisual,
    mask_outline: CompositionRoundedRectangleGeometry,
    mask_surface: CompositionVisualSurface,
    glass: ContainerVisual,
    outline: CompositionRoundedRectangleGeometry,
    rim: ShapeVisual,
    rim_outline: CompositionRoundedRectangleGeometry,
    /// How thick the line round it is, in pixels.
    line: f32,
    /// The light on its face and along its edge, where it has any.
    wash: Option<Light>,
    edge: Option<Light>,
    /// Whether it was made for the dark look.
    dark: bool,
}

impl Glass {
    pub const fn new(look: Look) -> Self {
        Self {
            look,
            window: None,
            scene: None,
            placed: None,
            bar: None,
            generation: 0,
            failed: false,
            shown: None,
        }
    }

    /// Whether there's glass, so the panel leaves its own background see-through, only
    /// keeping it clickable.
    pub fn shows(&self) -> bool {
        on() && !self.failed
    }

    /// Whether the glass is on the screen.
    pub fn placed(&self) -> bool {
        self.placed.is_some()
    }

    /// Whether it can be seen by now: the compositor works beside Macbar, and takes a few
    /// frames to bring a new glass up. True where there's none to wait for.
    pub fn ready(&self) -> bool {
        const FRAME: Duration = Duration::from_millis(16);
        self.placed.is_none()
            || self.shown.as_ref().is_none_or(|shown| {
                let since = shown.get();
                since.is_some_and(|since| since.elapsed() >= FRAME)
            })
    }

    /// Notices when what was asked of the compositor so far is on the screen.
    fn watch(&mut self) {
        let shown = Arc::new(OnceLock::new());
        let tell = shown.clone();
        let asked = crate::compositor::get()
            .and_then(|c| c.RequestCommitAsync())
            .and_then(|commit| {
                commit.when(move |_| {
                    let _ = tell.set(Instant::now());
                })
            });
        self.shown = asked.ok().map(|()| shown);
    }

    /// Hides the glass until it's next put somewhere.
    pub fn hide(&mut self) {
        if self.placed.take().is_some()
            && let Some(window) = self.window
        {
            unsafe {
                let _ = ShowWindow(window, SW_HIDE);
            }
        }
    }

    /// Fades the glass with its panel, from 0 (gone) to 1.
    pub fn fade(&self, opacity: f32) {
        if let Some(scene) = &self.scene {
            // Never quite gone, so that the compositor has the blur ready from the start.
            let _ = scene.root.SetOpacity(opacity.max(0.004));
        }
    }

    /// Tucks the glass back right under `panel`, after the panel was raised to the front.
    pub fn restack(&self, panel: HWND) {
        if self.placed.is_some()
            && let Some(window) = self.window
        {
            unsafe {
                let _ = SetWindowPos(
                    window,
                    Some(panel),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }

    /// The glass for a panel drawn at `position` on a canvas of `size`, its rounded rectangle
    /// at `left`, `top`, `width` by `height` with corners of `radius` inside it.
    pub fn sync_panel(&mut self, panel: HWND, position: POINT, size: (u32, u32), bar: Bar) {
        let area = RECT {
            left: position.x,
            top: position.y,
            right: position.x + size.0 as i32,
            bottom: position.y + size.1 as i32,
        };
        self.sync(panel, Some(area), bar);
    }

    /// Hides the glass and lets go of what the compositor holds for it.
    pub fn put_away(&mut self) {
        self.hide();
        self.drop_scene();
    }

    fn drop_scene(&mut self) {
        if let Some(old) = self.scene.take() {
            let _ = old.root.Children().and_then(|c| c.RemoveAll());
        }
        self.bar = None;
    }

    /// Puts the glass just under `panel`, over `area` (screen pixels, the panel window's own),
    /// with the glass itself at `bar` inside it; with no area, or glass off, hides it.
    pub fn sync(&mut self, panel: HWND, area: Option<RECT>, bar: Bar) {
        // The window reaches past the panel's as far as the shadow does, so it isn't cut off.
        let look = self.look.at(scale());
        let reach = look
            .shadow
            .map_or(0, |(blur, down, _)| (blur + down).ceil() as i32);
        let area = area.map(|a| RECT {
            left: a.left - reach,
            top: a.top - reach,
            right: a.right + reach,
            bottom: a.bottom + reach,
        });
        let bar = Bar {
            left: bar.left + reach as f32,
            top: bar.top + reach as f32,
            ..bar
        };
        let Some(area) = area.filter(|_| self.shows()) else {
            if !on() {
                self.put_away();
            } else {
                self.hide();
            }
            return;
        };
        let Some(window) = self.window.or_else(|| make_window().ok()) else {
            self.failed = true;
            return;
        };
        self.window = Some(window);
        let dark = crate::theme::dark();
        let generation = GENERATION.load(Ordering::Relaxed);
        if self.generation != generation
            || self.scene.as_ref().is_none_or(|scene| scene.dark != dark)
        {
            self.drop_scene();
            self.generation = generation;
            // Without it the blurred backdrop shows black.
            let yes = BOOL::from(true);
            unsafe {
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_USE_HOSTBACKDROPBRUSH,
                    (&raw const yes).cast(),
                    size_of::<BOOL>() as u32,
                );
            }
            self.scene = Scene::new(window, dark, look).ok();
            if self.scene.is_none() {
                self.failed = true;
                self.hide();
                return;
            }
        }
        if self.bar != Some(bar)
            && let Some(scene) = &self.scene
        {
            let _ = scene.fit(bar);
            self.bar = Some(bar);
        }
        let new = self.placed.is_none();
        if self.placed != Some(area) {
            self.placed = Some(area);
            unsafe {
                let _ = SetWindowPos(
                    window,
                    Some(panel),
                    area.left,
                    area.top,
                    area.right - area.left,
                    area.bottom - area.top,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        if new {
            self.watch();
        }
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        self.drop_scene();
        if let Some(window) = self.window.take() {
            unsafe {
                let _ = DestroyWindow(window);
            }
        }
    }
}

/// A window with no surface of its own, which the pointer passes straight through.
fn make_window() -> windows::core::Result<HWND> {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        crate::win::register(crate::win::bare_class(w!("MacbarGlass"), plain_proc));
    });
    crate::win::popup(
        WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_NOREDIRECTIONBITMAP
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE,
        w!("MacbarGlass"),
        w!("Macbar"),
    )
}

impl Scene {
    fn new(window: HWND, dark: bool, look: Look) -> windows::core::Result<Self> {
        let c: Compositor = crate::compositor::get()?;
        let target = unsafe {
            c.cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(window, true)?
        };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        target.SetRoot(&root)?;

        // A soft shadow under the glass, lifting it off what's behind. Its shape comes from a
        // rounded rectangle the compositor draws off screen.
        let mask_outline = c.CreateRoundedRectangleGeometry()?;
        let mask_shape = c.CreateSpriteShapeWithGeometry(&mask_outline)?;
        mask_shape.SetFillBrush(&c.CreateColorBrushWithColor(rgba(255, 255, 255, 255))?)?;
        let mask = c.CreateShapeVisual()?;
        mask.Shapes()?.Append(&mask_shape)?;
        let mask_surface = c.CreateVisualSurface()?;
        mask_surface.SetSourceVisual(&mask)?;
        let shadow_host = c.CreateSpriteVisual()?;
        if let Some((blur, down, alpha)) = look.shadow {
            let shadow = c.CreateDropShadow()?;
            shadow.SetMask(&c.CreateSurfaceBrushWithSurface(&mask_surface)?)?;
            shadow.SetBlurRadius(blur)?;
            shadow.SetOffset(Vector3 {
                x: 0.0,
                y: down,
                z: 0.0,
            })?;
            shadow.SetColor(rgba(5, 13, 28, if dark { alpha.0 } else { alpha.1 }))?;
            shadow_host.SetShadow(&shadow)?;
        }

        // The blur with its colours lifted and a tint over it, cut to the panel's shape.
        let glass = c.CreateContainerVisual()?;
        let outline = c.CreateRoundedRectangleGeometry()?;
        glass.SetClip(&c.CreateGeometricClipWithGeometry(&outline)?)?;
        let (on_dark, on_light) = look.tint;
        let [r, g, b, a] = tint(if dark { on_dark } else { on_light }, tinted());
        let fills: [CompositionBrush; 2] = [
            saturated_backdrop(&c, look.saturation)?.cast()?,
            c.CreateColorBrushWithColor(rgba(r, g, b, a))?.cast()?,
        ];
        let (wash, edge) = match look.rim {
            true => {
                let on = |(at, on_dark, on_light)| (at, if dark { on_dark } else { on_light });
                let [upper, lower] = [crate::design::UPPER_EDGE, crate::design::LOWER_EDGE]
                    .map(|edge| crate::design::edge_light(edge, scale(), dark));
                // The middle two are put in place with the glass: where its corners end.
                let along = [(0.0, upper), (0.0, 0), (1.0, 0), (1.0, lower)];
                (
                    Some(light(&c, &crate::design::WASH.map(on))?),
                    Some(light(&c, &along)?),
                )
            }
            false => (None, None),
        };
        let lit = match &wash {
            Some(wash) => Some(wash.brush.cast()?),
            None => None,
        };
        for brush in fills.into_iter().chain(lit) {
            let fill = c.CreateSpriteVisual()?;
            fill.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
            fill.SetBrush(&brush)?;
            glass.Children()?.InsertAtTop(&fill)?;
        }

        // A fine edge.
        let rim_outline = c.CreateRoundedRectangleGeometry()?;
        let rim_shape = c.CreateSpriteShapeWithGeometry(&rim_outline)?;
        if let Some(edge) = &edge {
            rim_shape.SetStrokeBrush(&edge.brush)?;
        }
        let line = (crate::design::UPPER_EDGE.1 * scale()).max(1.0);
        rim_shape.SetStrokeThickness(line)?;
        let rim = c.CreateShapeVisual()?;
        rim.Shapes()?.Append(&rim_shape)?;

        root.Children()?.InsertAtTop(&shadow_host)?;
        root.Children()?.InsertAtTop(&glass)?;
        root.Children()?.InsertAtTop(&rim)?;
        Ok(Self {
            _target: target,
            root,
            shadow_host,
            mask,
            mask_outline,
            mask_surface,
            glass,
            outline,
            rim,
            rim_outline,
            line,
            wash,
            edge,
            dark,
        })
    }

    fn fit(&self, bar: Bar) -> windows::core::Result<()> {
        let at = Vector3 {
            x: bar.left,
            y: bar.top,
            z: 0.0,
        };
        let size = v2(bar.width, bar.height);
        let radius = v2(bar.radius, bar.radius);
        self.shadow_host.SetOffset(at)?;
        self.shadow_host.SetSize(size)?;
        self.mask.SetSize(size)?;
        self.mask_outline.SetSize(size)?;
        self.mask_outline.SetCornerRadius(radius)?;
        self.mask_surface.SetSourceSize(size)?;
        self.glass.SetOffset(at)?;
        self.glass.SetSize(size)?;
        self.outline.SetSize(size)?;
        self.outline.SetCornerRadius(radius)?;
        self.rim.SetOffset(at)?;
        self.rim.SetSize(size)?;
        // The line is centred on its path, so the path runs half of it inside.
        let half = self.line / 2.0;
        self.rim_outline.SetOffset(v2(half, half))?;
        self.rim_outline
            .SetSize(v2(bar.width - self.line, bar.height - self.line))?;
        let radius = (bar.radius - half).max(0.0);
        self.rim_outline.SetCornerRadius(v2(radius, radius))?;
        if let Some(wash) = &self.wash {
            let (from, to) = crate::design::wash_line(bar.width, bar.height);
            wash.run(from, to)?;
        }
        if let Some(edge) = &self.edge {
            // It fades out as far down as the corners go, and in again at the bottom.
            let round = (bar.radius / bar.height.max(1.0)).clamp(0.01, 0.5);
            edge.stops[1].SetOffset(round)?;
            edge.stops[2].SetOffset(1.0 - round)?;
            edge.run((0.0, 0.0), (0.0, bar.height))?;
        }
        Ok(())
    }
}

/// What's behind the window, blurred by Windows, with its colours' saturation times `amount`.
fn saturated_backdrop(
    c: &Compositor,
    amount: f32,
) -> windows::core::Result<CompositionEffectBrush> {
    let effect: IGraphicsEffect = ColourMatrix {
        matrix: saturation_matrix(amount),
    }
    .into();
    let brush = c.CreateEffectFactory(&effect)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from(BACKDROP), &c.CreateHostBackdropBrush()?)?;
    Ok(brush)
}

const BACKDROP: &str = "Backdrop";

/// Direct2D's premultiplied alpha mode for the colour matrix, as the compositor takes it.
const PREMULTIPLIED: u32 = PREMULTIPLIED_MODE.0 as u32;

/// The colour matrix CSS's `saturate()` uses, as Direct2D lays it out: each row one colour
/// coming in (red, green, blue, alpha, a constant), each column one going out.
fn saturation_matrix(s: f32) -> [f32; 20] {
    let (r, g, b) = (0.213, 0.715, 0.072);
    [
        r + (1.0 - r) * s,
        r - r * s,
        r - r * s,
        0.0,
        g - g * s,
        g + (1.0 - g) * s,
        g - g * s,
        0.0,
        b - b * s,
        b - b * s,
        b + (1.0 - b) * s,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ]
}

/// Direct2D's colour matrix effect, described to the compositor, which builds the effects it
/// draws from such descriptions.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct ColourMatrix {
    matrix: [f32; 20],
}

impl IGraphicsEffect_Impl for ColourMatrix_Impl {
    fn Name(&self) -> windows::core::Result<HSTRING> {
        Ok(HSTRING::from("Saturation"))
    }

    fn SetName(&self, _: &HSTRING) -> windows::core::Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for ColourMatrix_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for ColourMatrix_Impl {
    fn GetEffectId(&self) -> windows::core::Result<GUID> {
        Ok(CLSID_D2D1ColorMatrix)
    }

    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows::core::Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> windows::core::Result<IPropertyValue> {
        let value = match index {
            0 => PropertyValue::CreateSingleArray(&self.matrix)?,
            // Premultiplied, as the backdrop is.
            1 => PropertyValue::CreateUInt32(PREMULTIPLIED)?,
            // Lifted colours stay colours.
            2 => PropertyValue::CreateBoolean(true)?,
            _ => return Err(E_INVALIDARG.into()),
        };
        value.cast()
    }

    fn GetSource(&self, index: u32) -> windows::core::Result<IGraphicsEffectSource> {
        if index == 0 {
            CompositionEffectSourceParameter::Create(&HSTRING::from(BACKDROP))?.cast()
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(1)
    }
}

thread_local! {
    /// The windows that have been given a backdrop, and whether each has it now and for dark.
    static BACKDROPS: std::cell::RefCell<Vec<(isize, bool, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Sees to it that an ordinary window has Windows' acrylic behind it while there's glass, in the
/// look there is. For its painting to call: it does something only when that has changed.
pub fn keep_backdrop(window: HWND) {
    let wanted = (window.0 as isize, on(), crate::theme::dark());
    let kept = BACKDROPS.with_borrow_mut(|all| {
        let kept = all.contains(&wanted);
        all.retain(|(other, ..)| *other != wanted.0);
        // A few at most, and a number may be another window's by then.
        all.truncate(3);
        all.insert(0, wanted);
        kept
    });
    if !kept {
        backdrop(window, wanted.1);
    }
}

/// Gives an ordinary window, such as Settings, Windows 11's own acrylic behind everything it
/// draws see-through, in Macbar's light or dark; with `on` false, puts it back as it was:
/// solid, with dark edges.
fn backdrop(window: HWND, on: bool) {
    use windows::Win32::Graphics::Dwm::{
        DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea,
    };
    use windows::Win32::UI::Controls::MARGINS;
    let kind = if on {
        DWMSBT_TRANSIENTWINDOW
    } else {
        DWMSBT_NONE
    };
    let reach = if on { -1 } else { 0 };
    let margins = MARGINS {
        cxLeftWidth: reach,
        cxRightWidth: reach,
        cyTopHeight: reach,
        cyBottomHeight: reach,
    };
    let dark = BOOL::from(!on || crate::theme::dark());
    unsafe {
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        );
        let _ = DwmExtendFrameIntoClientArea(window, &margins);
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const kind).cast(),
            size_of_val(&kind) as u32,
        );
    }
}

/// Whether Windows' "Transparency effects" is on; on if it can't be read, as by default.
fn transparency_on() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut on = 1u32;
    let mut size = size_of::<u32>() as u32;
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut on).cast()),
            Some(&mut size),
        )
    };
    on != 0
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color {
        A: a,
        R: r,
        G: g,
        B: b,
    }
}

unsafe extern "system" fn plain_proc(
    hwnd: HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, message, wparam, lparam)
    }
}
