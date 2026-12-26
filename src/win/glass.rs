//! Smooth-grade Windows.UI.Composition dark frosted glass engine.
//!
//! Renders true live HostBackdropBrush + D2D1Saturation(1.55) vibrancy blur inside Windows' own
//! DWM compositor with generous rounded corners, soft wide ambient drop shadows, top-to-bottom
//! fading luminous 1px glass rims, and Direct2D/DirectWrite content painted on D3D11 WARP
//! (avoiding ~80 MB of discrete GPU driver DLL overhead in the process).

#![cfg(windows)]

use crate::text_wrap::{wrap_sentences, wrap_text};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{implement, h, w, Error, GUID, HSTRING, Interface, PCWSTR, Result};
use windows::Foundation::Numerics::{Matrix3x2, Vector2, Vector3};
use windows::Foundation::{IPropertyValue, PropertyValue, Size};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::System::DispatcherQueueController;
use windows::UI::Color as UiColor;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionDrawingSurface, CompositionEffectSourceParameter,
    CompositionGraphicsDevice, CompositionRoundedRectangleGeometry, CompositionSpriteShape,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, ShapeVisual,
    SpriteVisual,
};
use windows::Win32::Foundation::{BOOL, E_INVALIDARG, HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation, D2D1CreateFactory, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1, ID2D1LinearGradientBrush, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice3};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};

#[derive(Clone, Copy, Debug)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }

    pub const fn hex(rgb: u32, a: f32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a,
        }
    }

    pub const fn white(a: f32) -> Self {
        Self {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a,
        }
    }

    pub const fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }

    pub fn ui(self) -> UiColor {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        UiColor {
            A: q(self.a),
            R: q(self.r),
            G: q(self.g),
            B: q(self.b),
        }
    }
}

pub fn shade_rgb(rgb: u32, factor: f32) -> u32 {
    let r = (((rgb >> 16) & 0xFF) as f32 * factor).clamp(0.0, 255.0).round() as u32;
    let g = (((rgb >> 8) & 0xFF) as f32 * factor).clamp(0.0, 255.0).round() as u32;
    let b = ((rgb & 0xFF) as f32 * factor).clamp(0.0, 255.0).round() as u32;
    (r << 16) | (g << 8) | b
}

pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn monitor_at(x: i32, y: i32) -> (RECT, u32) {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        };
        let mut dx = 96u32;
        let mut dy = 96u32;
        let dpi = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx >= 96 {
            dx
        } else {
            96
        };
        (work, dpi)
    }
}

pub fn window_dpi(hwnd: HWND) -> u32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi >= 96 {
            dpi
        } else {
            96
        }
    }
}

#[inline]
pub fn scale(px: f32, dpi: u32) -> f32 {
    px * dpi as f32 / 96.0
}

#[inline]
pub fn scale_i(px: f32, dpi: u32) -> i32 {
    scale(px, dpi).round() as i32
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

// ============================================================================
// Minimal Gaussian Blur + Saturation Effects for Windows.UI.Composition Backdrop
// ============================================================================

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlurEffect {
    standard_deviation: f32,
    source: IGraphicsEffectSource,
}

impl GaussianBlurEffect {
    fn new(source: IGraphicsEffectSource, standard_deviation: f32) -> IGraphicsEffect {
        Self {
            standard_deviation,
            source,
        }
        .into()
    }
}

impl IGraphicsEffect_Impl for GaussianBlurEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for GaussianBlurEffect_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for GaussianBlurEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            // D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION
            0 => PropertyValue::CreateSingle(self.standard_deviation)?.cast(),
            // D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION = Balanced (1)
            1 => PropertyValue::CreateUInt32(1)?.cast(),
            // D2D1_GAUSSIANBLUR_PROP_BORDER_MODE = Hard (1) to avoid edge dark halos
            2 => PropertyValue::CreateUInt32(1)?.cast(),
            _ => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_INVALIDARG.into())
        }
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct SaturationEffect {
    amount: f32,
    source: IGraphicsEffectSource,
}

impl SaturationEffect {
    fn new(source: IGraphicsEffectSource, amount: f32) -> IGraphicsEffect {
        Self { amount, source }.into()
    }
}

impl IGraphicsEffect_Impl for SaturationEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for SaturationEffect_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for SaturationEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1Saturation)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        if index == 0 {
            PropertyValue::CreateSingle(self.amount)?.cast()
        } else {
            Err(E_INVALIDARG.into())
        }
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_INVALIDARG.into())
        }
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

// ============================================================================
// Thread-local Composition + D2D (WARP) + DirectWrite Engine
// ============================================================================

struct Engine {
    compositor: Compositor,
    d2d_factory: ID2D1Factory1,
    d2d_device: ID2D1Device,
    d3d_device: ID3D11Device,
    graphics: CompositionGraphicsDevice,
    dwrite: IDWriteFactory,
}

thread_local! {
    // Keep DispatcherQueueController alive for the entire lifetime of the UI thread:
    // dropping it posts WM_QUIT to the thread's Win32 message loop.
    static DISPATCHER_QUEUE: RefCell<Option<DispatcherQueueController>> = const { RefCell::new(None) };
    static ENGINE: RefCell<Option<Rc<Engine>>> = const { RefCell::new(None) };
    static DWRITE_ONLY: RefCell<Option<IDWriteFactory>> = const { RefCell::new(None) };
    static ACTIVE_SURFACES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn ensure_dispatcher_queue() {
    DISPATCHER_QUEUE.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        if let Ok(q) = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })
        } {
            *slot.borrow_mut() = Some(q);
        }
    });
}

pub fn system_transparency_enabled() -> bool {
    unsafe {
        let mut val: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let ok = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
        .is_ok();
        !ok || val != 0
    }
}

fn create_d3d_warp() -> Result<ID3D11Device> {
    unsafe {
        let mut dev = None;
        let mut last = Error::empty();
        // Prefer WARP so UI painting does not pull ~80 MB of GPU driver DLLs into this tray process.
        for kind in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
            match D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            ) {
                Ok(()) => break,
                Err(err) => last = err,
            }
        }
        dev.ok_or(last)
    }
}

fn get_engine() -> Result<Rc<Engine>> {
    ENGINE.with(|slot| {
        if let Some(eng) = slot.borrow().as_ref() {
            return Ok(eng.clone());
        }
        let eng = Rc::new(init_engine()?);
        *slot.borrow_mut() = Some(eng.clone());
        Ok(eng)
    })
}

fn init_engine() -> Result<Engine> {
    ensure_dispatcher_queue();
    unsafe {
        let compositor = Compositor::new()?;
        let d2d_factory: ID2D1Factory1 =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d3d_device = create_d3d_warp()?;
        let dxgi: IDXGIDevice = d3d_device.cast()?;
        let d2d_device = d2d_factory.CreateDevice(&dxgi)?;
        let graphics = compositor
            .cast::<ICompositorInterop>()?
            .CreateGraphicsDevice(&d2d_device)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        Ok(Engine {
            compositor,
            d2d_factory,
            d2d_device,
            d3d_device,
            graphics,
            dwrite,
        })
    }
}

fn get_dwrite() -> Result<IDWriteFactory> {
    DWRITE_ONLY.with(|slot| {
        if let Some(dw) = slot.borrow().as_ref() {
            return Ok(dw.clone());
        }
        let dw: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        *slot.borrow_mut() = Some(dw.clone());
        Ok(dw)
    })
}

pub fn trim_graphics_memory() {
    ENGINE.with(|slot| {
        if let Some(eng) = slot.borrow().as_ref() {
            unsafe {
                eng.d2d_device.ClearResources(0);
                if let Ok(dxgi3) = eng.d3d_device.cast::<IDXGIDevice3>() {
                    dxgi3.Trim();
                }
            }
        }
    });
}

fn release_engine_if_idle() {
    let active = ACTIVE_SURFACES.with(|c| c.get());
    if active == 0 {
        trim_graphics_memory();
        ENGINE.with(|slot| {
            *slot.borrow_mut() = None;
        });
    } else {
        trim_graphics_memory();
    }
}

// ============================================================================
// DirectWrite Text Measurement & Smart Wrapping (No DIB Allocation)
// ============================================================================

fn make_text_format(
    dwrite: &IDWriteFactory,
    px: f32,
    bold: bool,
    align: TextAlign,
    ellipsis: bool,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let weight = if bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            px.max(6.0),
            w!("zh-CN"),
        )?;
        let h_align = match align {
            TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        fmt.SetTextAlignment(h_align)?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        if ellipsis {
            let sign = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            fmt.SetTrimming(&trimming, &sign)?;
        }
        Ok(fmt)
    }
}

pub fn measure_text_px(text: &str, px: f32, bold: bool) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let Ok(dwrite) = get_dwrite() else {
        return text.chars().count() as f32 * px * 0.72;
    };
    let Ok(fmt) = make_text_format(&dwrite, px, bold, TextAlign::Left, false) else {
        return text.chars().count() as f32 * px * 0.72;
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite.CreateTextLayout(&units, &fmt, 4096.0, px * 2.5) else {
            return text.chars().count() as f32 * px * 0.72;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.widthIncludingTrailingWhitespace
        } else {
            text.chars().count() as f32 * px * 0.72
        }
    }
}

pub fn wrap_text_px(text: &str, px: f32, bold: bool, max_width: f32) -> Vec<String> {
    wrap_text(text, max_width, |s| measure_text_px(s, px, bold))
}

pub fn wrap_sentences_px(text: &str, px: f32, bold: bool, max_width: f32) -> Vec<String> {
    wrap_sentences(text, max_width, |s| measure_text_px(s, px, bold))
}

// ============================================================================
// Composition Glass Surface (HostBackdrop + Saturation + Rounded Clip + Rim + Shadow)
// ============================================================================

pub struct GlassReport {
    pub live_backdrop: bool,
    pub corner_radius: f32,
}

pub struct GlassSurface {
    engine: Rc<Engine>,
    _target: DesktopWindowTarget,
    _root: ContainerVisual,
    shadow_visual: SpriteVisual,
    shadow_surface: Option<CompositionDrawingSurface>,
    body: ContainerVisual,
    clip_geo: CompositionRoundedRectangleGeometry,
    backdrop: SpriteVisual,
    backdrop_surface: Option<CompositionDrawingSurface>,
    backdrop_brush: Option<CompositionSurfaceBrush>,
    tint: SpriteVisual,
    content_visual: SpriteVisual,
    content_brush: CompositionSurfaceBrush,
    content_surface: Option<CompositionDrawingSurface>,
    rim_visual: ShapeVisual,
    rim_geo: CompositionRoundedRectangleGeometry,
    body_w: i32,
    body_h: i32,
    shadow_pad: i32,
    radius: f32,
    pub live_backdrop: bool,
}

impl GlassSurface {
    /// Attach a live Windows.UI.Composition Liquid Glass tree to a `WS_EX_NOREDIRECTIONBITMAP` HWND.
    /// `screen_x`/`screen_y` is the screen-space top-left of the visible rounded glass body (used
    /// when Windows' system Transparency Effects are turned off so we still blur the live screen behind).
    pub fn attach(
        hwnd: HWND,
        screen_x: i32,
        screen_y: i32,
        body_w: i32,
        body_h: i32,
        shadow_pad: i32,
        radius: f32,
    ) -> Result<Self> {
        unsafe {
            let on = BOOL(1);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                &on as *const _ as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
        let engine = get_engine()?;
        let c = &engine.compositor;
        let target: DesktopWindowTarget = unsafe {
            c.cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, false)?
        };
        let root = c.CreateContainerVisual()?;
        let total_w = (body_w + shadow_pad * 2) as f32;
        let total_h = (body_h + shadow_pad * 2) as f32;
        root.SetSize(Vector2 {
            X: total_w,
            Y: total_h,
        })?;
        target.SetRoot(&root)?;

        // 1. Floating soft ambient + contact drop shadow (compact NineGridBrush: tiny RAM!).
        let shadow_visual = c.CreateSpriteVisual()?;
        shadow_visual.SetSize(Vector2 {
            X: total_w,
            Y: total_h,
        })?;

        // 2. Clipped glass body container (true 20px smooth rounded corners).
        let body = c.CreateContainerVisual()?;
        body.SetOffset(Vector3 {
            X: shadow_pad as f32,
            Y: shadow_pad as f32,
            Z: 0.0,
        })?;
        body.SetSize(Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        })?;
        let clip_geo = c.CreateRoundedRectangleGeometry()?;
        clip_geo.SetSize(Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        })?;
        clip_geo.SetCornerRadius(Vector2 {
            X: radius,
            Y: radius,
        })?;
        body.SetClip(&c.CreateGeometricClipWithGeometry(&clip_geo)?)?;

        // 2a. Blurred + color-vibrant desktop backdrop:
        // - When Windows Transparency Effects are ON: live GPU HostBackdropBrush ->
        //   GaussianBlur(20.0, Balanced, Hard) -> Saturation(1.55)
        // - When Windows Transparency Effects are OFF: fast blurred + saturated live screen backdrop
        let backdrop = c.CreateSpriteVisual()?;
        backdrop.SetSize(Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        })?;
        let mut live_backdrop = false;
        let mut backdrop_brush = None;
        if system_transparency_enabled() {
            if let Ok(host_brush) = c.CreateHostBackdropBrush() {
                let src = CompositionEffectSourceParameter::Create(h!("behind"))?;
                let src_iface: IGraphicsEffectSource = src.cast()?;
                let blur = GaussianBlurEffect::new(src_iface.clone(), 20.0);
                let blur_src: IGraphicsEffectSource = blur.cast()?;
                let blur_sat = SaturationEffect::new(blur_src, 1.55);
                for effect in [&blur_sat, &blur] {
                    if let Ok(factory) = c.CreateEffectFactory(effect) {
                        if let Ok(effect_brush) = factory.CreateBrush() {
                            if effect_brush
                                .SetSourceParameter(h!("behind"), &host_brush)
                                .is_ok()
                            {
                                backdrop.SetBrush(&effect_brush)?;
                                live_backdrop = true;
                                break;
                            }
                        }
                    }
                }
                if !live_backdrop {
                    backdrop.SetBrush(&host_brush)?;
                    live_backdrop = true;
                }
            }
        }
        if !live_backdrop {
            let sb = c.CreateSurfaceBrush()?;
            sb.SetStretch(CompositionStretch::Fill)?;
            backdrop.SetBrush(&sb)?;
            backdrop_brush = Some(sb);
        }

        // 2b. Frosted obsidian glass vertical tint (balanced ~56%-64% opacity so the real blurred
        // desktop colors & shapes visibly glow through while keeping white text & controls crisp).
        let tint = c.CreateSpriteVisual()?;
        tint.SetSize(Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        })?;
        let tint_brush = c.CreateLinearGradientBrush()?;
        tint_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        tint_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        tint_brush
            .ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(
                0.0,
                Rgba::new(14, 16, 24, 0.56).ui(),
            )?)?;
        tint_brush
            .ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(
                1.0,
                Rgba::new(10, 12, 20, 0.64).ui(),
            )?)?;
        tint.SetBrush(&tint_brush)?;

        // 2c. Direct2D/DirectWrite UI content surface.
        let content_visual = c.CreateSpriteVisual()?;
        content_visual.SetSize(Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        })?;
        let content_brush = c.CreateSurfaceBrush()?;
        content_brush.SetStretch(CompositionStretch::None)?;
        content_brush.SetHorizontalAlignmentRatio(0.0)?;
        content_brush.SetVerticalAlignmentRatio(0.0)?;
        content_visual.SetBrush(&content_brush)?;

        let body_kids = body.Children()?;
        body_kids.InsertAtTop(&backdrop)?;
        body_kids.InsertAtTop(&tint)?;
        body_kids.InsertAtTop(&content_visual)?;

        // 3. Dual-layer Apple/Smooth crystal rim: crisp outer dark containment hairline +
        // bright top-lit specular glass edge fading softly around the corners.
        let rim_visual = c.CreateShapeVisual()?;
        rim_visual.SetOffset(Vector3 {
            X: shadow_pad as f32,
            Y: shadow_pad as f32,
            Z: 0.0,
        })?;
        rim_visual.SetSize(Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        })?;
        let rim_geo = c.CreateRoundedRectangleGeometry()?;
        rim_geo.SetOffset(Vector2 { X: 0.75, Y: 0.75 })?;
        rim_geo.SetSize(Vector2 {
            X: (body_w as f32 - 1.5).max(1.0),
            Y: (body_h as f32 - 1.5).max(1.0),
        })?;
        rim_geo.SetCornerRadius(Vector2 {
            X: (radius - 0.75).max(1.0),
            Y: (radius - 0.75).max(1.0),
        })?;
        let rim_shape: CompositionSpriteShape = c.CreateSpriteShapeWithGeometry(&rim_geo)?;
        rim_shape.SetStrokeThickness(1.25)?;
        let rim_brush = c.CreateLinearGradientBrush()?;
        rim_brush.SetStartPoint(Vector2 { X: 0.0, Y: 0.0 })?;
        rim_brush.SetEndPoint(Vector2 { X: 0.0, Y: 1.0 })?;
        rim_brush
            .ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(
                0.0,
                Rgba::white(0.44).ui(),
            )?)?;
        rim_brush
            .ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(
                0.28,
                Rgba::white(0.20).ui(),
            )?)?;
        rim_brush
            .ColorStops()?
            .Append(&c.CreateColorGradientStopWithOffsetAndColor(
                1.0,
                Rgba::white(0.10).ui(),
            )?)?;
        rim_shape.SetStrokeBrush(&rim_brush)?;
        rim_visual.Shapes()?.Append(&rim_shape)?;

        let root_kids = root.Children()?;
        root_kids.InsertAtTop(&shadow_visual)?;
        root_kids.InsertAtTop(&body)?;
        root_kids.InsertAtTop(&rim_visual)?;

        ACTIVE_SURFACES.with(|cnt| cnt.set(cnt.get() + 1));

        let mut this = Self {
            engine,
            _target: target,
            _root: root,
            shadow_visual,
            shadow_surface: None,
            body,
            clip_geo,
            backdrop,
            backdrop_surface: None,
            backdrop_brush,
            tint,
            content_visual,
            content_brush,
            content_surface: None,
            rim_visual,
            rim_geo,
            body_w,
            body_h,
            shadow_pad,
            radius,
            live_backdrop,
        };
        this.rebuild_shadow()?;
        if !this.live_backdrop {
            let _ = this.capture_screen_backdrop(screen_x, screen_y);
        }
        Ok(this)
    }

    /// Capture, blur, and saturate the live desktop behind `(screen_x, screen_y, body_w, body_h)`
    /// when Windows Transparency Effects are disabled.
    pub fn capture_screen_backdrop(&mut self, screen_x: i32, screen_y: i32) -> Result<()> {
        if self.live_backdrop {
            return Ok(());
        }
        let Some(brush) = self.backdrop_brush.as_ref() else {
            return Ok(());
        };
        let bw = self.body_w.max(2);
        let bh = self.body_h.max(2);
        // Capture with margin so edge blur samples real surrounding pixels instead of clamping.
        let pad = 28i32;
        let cap_w = bw + pad * 2;
        let cap_h = bh + pad * 2;
        let raw = match capture_desktop_bgra(screen_x - pad, screen_y - pad, cap_w, cap_h) {
            Some(buf) => buf,
            None => {
                let fallback: CompositionColorBrush = self
                    .engine
                    .compositor
                    .CreateColorBrushWithColor(Rgba::new(22, 26, 38, 0.92).ui())?;
                self.backdrop.SetBrush(&fallback)?;
                return Ok(());
            }
        };

        // Downsample 2x, run 3-pass separable Gaussian-approx blur (radius=11 @ half-res => sigma ~24px)
        // + 1.55x saturation vibrancy boost, then crop out the inner panel rect!
        let dw = (cap_w / 2).max(2) as usize;
        let dh = (cap_h / 2).max(2) as usize;
        let mut half = downsample_2x_bgra(&raw, cap_w as usize, cap_h as usize, dw, dh);
        box_blur_3pass_bgra(&mut half, dw, dh, 11);
        boost_saturation_bgra(&mut half, 1.55);

        let crop_x = (pad / 2) as usize;
        let crop_y = (pad / 2) as usize;
        let out_w = ((bw / 2) as usize).clamp(1, dw.saturating_sub(crop_x));
        let out_h = ((bh / 2) as usize).clamp(1, dh.saturating_sub(crop_y));
        let mut cropped = vec![0u8; out_w * out_h * 4];
        for y in 0..out_h {
            let src_off = ((y + crop_y) * dw + crop_x) * 4;
            let dst_off = y * out_w * 4;
            cropped[dst_off..dst_off + out_w * 4]
                .copy_from_slice(&half[src_off..src_off + out_w * 4]);
        }

        let surface = match self.backdrop_surface.as_ref() {
            Some(s) => {
                let interop: ICompositionDrawingSurfaceInterop = s.cast()?;
                unsafe {
                    interop.Resize(windows::Win32::Foundation::SIZE {
                        cx: out_w as i32,
                        cy: out_h as i32,
                    })?;
                }
                s.clone()
            }
            None => {
                let s = self.engine.graphics.CreateDrawingSurface(
                    Size {
                        Width: out_w as f32,
                        Height: out_h as f32,
                    },
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    DirectXAlphaMode::Premultiplied,
                )?;
                brush.SetSurface(&s)?;
                self.backdrop_surface = Some(s.clone());
                s
            }
        };
        upload_bgra_surface(&surface, out_w as u32, out_h as u32, &cropped)?;
        Ok(())
    }

    pub fn report(&self) -> GlassReport {
        GlassReport {
            live_backdrop: self.live_backdrop,
            corner_radius: self.radius,
        }
    }

    pub fn resize(&mut self, body_w: i32, body_h: i32, shadow_pad: i32, radius: f32) -> Result<()> {
        if self.body_w == body_w
            && self.body_h == body_h
            && self.shadow_pad == shadow_pad
            && (self.radius - radius).abs() < 0.1
        {
            return Ok(());
        }
        self.body_w = body_w;
        self.body_h = body_h;
        self.shadow_pad = shadow_pad;
        self.radius = radius;

        let total_w = (body_w + shadow_pad * 2) as f32;
        let total_h = (body_h + shadow_pad * 2) as f32;
        self._root.SetSize(Vector2 {
            X: total_w,
            Y: total_h,
        })?;
        self.shadow_visual.SetSize(Vector2 {
            X: total_w,
            Y: total_h,
        })?;
        let offset = Vector3 {
            X: shadow_pad as f32,
            Y: shadow_pad as f32,
            Z: 0.0,
        };
        let bsize = Vector2 {
            X: body_w as f32,
            Y: body_h as f32,
        };
        self.body.SetOffset(offset)?;
        self.body.SetSize(bsize)?;
        self.clip_geo.SetSize(bsize)?;
        self.clip_geo.SetCornerRadius(Vector2 {
            X: radius,
            Y: radius,
        })?;
        self.backdrop.SetSize(bsize)?;
        self.tint.SetSize(bsize)?;
        self.content_visual.SetSize(bsize)?;
        self.rim_visual.SetOffset(offset)?;
        self.rim_visual.SetSize(bsize)?;
        self.rim_geo.SetSize(Vector2 {
            X: (body_w as f32 - 1.5).max(1.0),
            Y: (body_h as f32 - 1.5).max(1.0),
        })?;
        self.rim_geo.SetCornerRadius(Vector2 {
            X: (radius - 0.75).max(1.0),
            Y: (radius - 0.75).max(1.0),
        })?;
        if let Some(surface) = self.content_surface.as_ref() {
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            unsafe {
                interop.Resize(windows::Win32::Foundation::SIZE {
                    cx: body_w.max(1),
                    cy: body_h.max(1),
                })?;
            }
        }
        self.rebuild_shadow()?;
        Ok(())
    }

    fn rebuild_shadow(&mut self) -> Result<()> {
        // Use a compact CompositionNineGridBrush (just ~100x100 px instead of full window size)
        // for razor-smooth soft ambient + contact drop shadow with almost zero RAM.
        let reach = self.shadow_pad.max(4) as f32;
        let corner = self.radius.max(4.0);
        let inset = (reach + corner).round();
        let n = (inset * 2.0) as u32 + 2;
        let half = n as f32 * 0.5;
        let edge = half - reach;
        let mut pixels = vec![0u8; (n * n * 4) as usize];
        for y in 0..n {
            let py = (y as f32 + 0.5 - half).abs();
            for x in 0..n {
                let px = (x as f32 + 0.5 - half).abs();
                let qx = px - edge + corner;
                let qy = py - edge + corner;
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner;
                let soft = (1.0 - (d / reach + 0.10).clamp(0.0, 1.0)).powi(3) * 0.54;
                let tight = (1.0 - (d / (reach * 0.24)).clamp(0.0, 1.0)).powi(2) * 0.28;
                let a = ((soft + tight) * 0.85).clamp(0.0, 1.0);
                let idx = ((y * n + x) * 4) as usize;
                pixels[idx + 3] = (a * 255.0).round() as u8;
            }
        }

        let s = self.engine.graphics.CreateDrawingSurface(
            Size {
                Width: n as f32,
                Height: n as f32,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        upload_bgra_surface(&s, n, n, &pixels)?;
        let sb = self.engine.compositor.CreateSurfaceBrushWithSurface(&s)?;
        sb.SetStretch(CompositionStretch::Fill)?;
        let nine = self.engine.compositor.CreateNineGridBrush()?;
        nine.SetInsets(inset)?;
        nine.SetSource(&sb)?;
        self.shadow_visual.SetBrush(&nine)?;
        self.shadow_visual.SetOffset(Vector3 {
            X: 0.0,
            Y: (reach * 0.16).round(),
            Z: 0.0,
        })?;
        self.shadow_surface = Some(s);
        Ok(())
    }

    pub fn paint(&mut self, draw: impl FnOnce(&mut D2dCanvas)) -> Result<()> {
        let w = self.body_w.max(1);
        let h = self.body_h.max(1);
        let surface = match self.content_surface.as_ref() {
            Some(s) => s.clone(),
            None => {
                let s = self.engine.graphics.CreateDrawingSurface(
                    Size {
                        Width: w as f32,
                        Height: h as f32,
                    },
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    DirectXAlphaMode::Premultiplied,
                )?;
                self.content_brush.SetSurface(&s)?;
                self.content_surface = Some(s.clone());
                s
            }
        };
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        unsafe {
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
            dc.SetDpi(96.0, 96.0);
            dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.SetTransform(&Matrix3x2 {
                M11: 1.0,
                M12: 0.0,
                M21: 0.0,
                M22: 1.0,
                M31: at.x as f32,
                M32: at.y as f32,
            });
            dc.Clear(None);
            let mut canvas = D2dCanvas {
                dc: &dc,
                factory: &self.engine.d2d_factory,
                dwrite: &self.engine.dwrite,
                width: w as f32,
                height: h as f32,
            };
            draw(&mut canvas);
            interop.EndDraw()?;
        }
        trim_graphics_memory();
        Ok(())
    }
}

impl Drop for GlassSurface {
    fn drop(&mut self) {
        self.content_surface = None;
        self.shadow_surface = None;
        self.backdrop_surface = None;
        ACTIVE_SURFACES.with(|cnt| cnt.set(cnt.get().saturating_sub(1)));
        release_engine_if_idle();
    }
}

fn upload_bgra_surface(
    surface: &CompositionDrawingSurface,
    w: u32,
    h: u32,
    pixels: &[u8],
) -> Result<()> {
    let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
    unsafe {
        let mut at = POINT::default();
        let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
        dc.SetDpi(96.0, 96.0);
        dc.SetTransform(&Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: at.x as f32,
            M32: at.y as f32,
        });
        dc.Clear(None);
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let bmp = dc.CreateBitmap(
            D2D_SIZE_U { width: w, height: h },
            Some(pixels.as_ptr() as *const _),
            w * 4,
            &props,
        )?;
        dc.DrawBitmap(
            &bmp,
            Some(&D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: w as f32,
                bottom: h as f32,
            }),
            1.0,
            windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR,
            None,
            None,
        );
        interop.EndDraw()?;
    }
    Ok(())
}

fn capture_desktop_bgra(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(HWND::default());
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        if mem.is_invalid() {
            ReleaseDC(HWND::default(), screen);
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem);
            ReleaseDC(HWND::default(), screen);
            return None;
        };
        if bmp.is_invalid() || bits.is_null() {
            let _ = DeleteDC(mem);
            ReleaseDC(HWND::default(), screen);
            return None;
        }
        let old = SelectObject(mem, bmp);
        let ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY).is_ok();
        let out = if ok {
            let len = (w * h * 4) as usize;
            let mut buf = vec![0u8; len];
            std::ptr::copy_nonoverlapping(bits as *const u8, buf.as_mut_ptr(), len);
            for chunk in buf.chunks_exact_mut(4) {
                chunk[3] = 255;
            }
            Some(buf)
        } else {
            None
        };
        SelectObject(mem, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        ReleaseDC(HWND::default(), screen);
        out
    }
}

fn downsample_2x_bgra(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let sy0 = (y * 2).min(sh - 1);
        let sy1 = (y * 2 + 1).min(sh - 1);
        for x in 0..dw {
            let sx0 = (x * 2).min(sw - 1);
            let sx1 = (x * 2 + 1).min(sw - 1);
            let i00 = (sy0 * sw + sx0) * 4;
            let i10 = (sy0 * sw + sx1) * 4;
            let i01 = (sy1 * sw + sx0) * 4;
            let i11 = (sy1 * sw + sx1) * 4;
            let dst = (y * dw + x) * 4;
            for c in 0..3 {
                let sum = src[i00 + c] as u32
                    + src[i10 + c] as u32
                    + src[i01 + c] as u32
                    + src[i11 + c] as u32;
                out[dst + c] = (sum >> 2) as u8;
            }
            out[dst + 3] = 255;
        }
    }
    out
}

fn box_blur_3pass_bgra(buf: &mut [u8], w: usize, h: usize, radius: usize) {
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut tmp = vec![0u8; buf.len()];
    let div = (radius * 2 + 1) as u32;
    let r = radius as isize;
    for _ in 0..3 {
        // Horizontal pass
        for y in 0..h {
            let row = y * w;
            let mut acc = [0u32; 3];
            for k in -r..=r {
                let sx = k.clamp(0, w as isize - 1) as usize;
                let idx = (row + sx) * 4;
                acc[0] += buf[idx] as u32;
                acc[1] += buf[idx + 1] as u32;
                acc[2] += buf[idx + 2] as u32;
            }
            for x in 0..w {
                let out = (row + x) * 4;
                tmp[out] = (acc[0] / div) as u8;
                tmp[out + 1] = (acc[1] / div) as u8;
                tmp[out + 2] = (acc[2] / div) as u8;
                tmp[out + 3] = 255;
                let remove_x = (x as isize - r).clamp(0, w as isize - 1) as usize;
                let add_x = (x as isize + r + 1).clamp(0, w as isize - 1) as usize;
                let ri = (row + remove_x) * 4;
                let ai = (row + add_x) * 4;
                for c in 0..3 {
                    acc[c] = acc[c] + buf[ai + c] as u32 - buf[ri + c] as u32;
                }
            }
        }
        // Vertical pass
        for x in 0..w {
            let mut acc = [0u32; 3];
            for k in -r..=r {
                let sy = k.clamp(0, h as isize - 1) as usize;
                let idx = (sy * w + x) * 4;
                acc[0] += tmp[idx] as u32;
                acc[1] += tmp[idx + 1] as u32;
                acc[2] += tmp[idx + 2] as u32;
            }
            for y in 0..h {
                let out = (y * w + x) * 4;
                buf[out] = (acc[0] / div) as u8;
                buf[out + 1] = (acc[1] / div) as u8;
                buf[out + 2] = (acc[2] / div) as u8;
                buf[out + 3] = 255;
                let remove_y = (y as isize - r).clamp(0, h as isize - 1) as usize;
                let add_y = (y as isize + r + 1).clamp(0, h as isize - 1) as usize;
                let ri = (remove_y * w + x) * 4;
                let ai = (add_y * w + x) * 4;
                for c in 0..3 {
                    acc[c] = acc[c] + tmp[ai + c] as u32 - tmp[ri + c] as u32;
                }
            }
        }
    }
}

fn boost_saturation_bgra(buf: &mut [u8], factor: f32) {
    for px in buf.chunks_exact_mut(4) {
        let b = px[0] as f32;
        let g = px[1] as f32;
        let r = px[2] as f32;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        px[0] = (luma + (b - luma) * factor).clamp(0.0, 255.0).round() as u8;
        px[1] = (luma + (g - luma) * factor).clamp(0.0, 255.0).round() as u8;
        px[2] = (luma + (r - luma) * factor).clamp(0.0, 255.0).round() as u8;
        px[3] = 255;
    }
}

// ============================================================================
// Direct2D + DirectWrite Antialiased Canvas Primitives
// ============================================================================

pub struct D2dCanvas<'a> {
    dc: &'a ID2D1DeviceContext,
    factory: &'a ID2D1Factory1,
    dwrite: &'a IDWriteFactory,
    pub width: f32,
    pub height: f32,
}

impl<'a> D2dCanvas<'a> {
    /// Subtle upper-edge glass light catch + delicate outer dark hairline framing.
    pub fn paint_top_sheen(&mut self, dpi: u32) {
        let sheen_h = scale(64.0, dpi).min(self.height * 0.36);
        self.fill_rect_vgrad(
            0.0,
            0.0,
            self.width,
            sheen_h,
            Rgba::new(220, 232, 255, 0.095),
            Rgba::new(220, 232, 255, 0.0),
        );
    }

    pub fn fill_rect_vgrad(&mut self, x: f32, y: f32, w: f32, h: f32, top: Rgba, bottom: Rgba) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: top.d2d(),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: bottom.d2d(),
                },
            ];
            let Ok(coll) = ID2D1RenderTarget::CreateGradientStopCollection(
                self.dc,
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x, y },
                endPoint: D2D_POINT_2F { x, y: y + h },
            };
            let Ok(brush): Result<ID2D1LinearGradientBrush> =
                self.dc.CreateLinearGradientBrush(&props, None, &coll)
            else {
                return;
            };
            self.dc.FillRectangle(
                &D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                &brush,
            );
        }
    }

    pub fn fill_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba) {
        if w <= 0.0 || h <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            let Ok(brush) = self.dc.CreateSolidColorBrush(&color.d2d(), None) else {
                return;
            };
            let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
            self.dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + w,
                        bottom: y + h,
                    },
                    radiusX: r,
                    radiusY: r,
                },
                &brush,
            );
        }
    }

    pub fn fill_round_rect_vgrad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        top: Rgba,
        bottom: Rgba,
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: top.d2d(),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: bottom.d2d(),
                },
            ];
            let Ok(coll) = ID2D1RenderTarget::CreateGradientStopCollection(
                self.dc,
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x, y },
                endPoint: D2D_POINT_2F { x, y: y + h },
            };
            let Ok(brush): Result<ID2D1LinearGradientBrush> =
                self.dc.CreateLinearGradientBrush(&props, None, &coll)
            else {
                return;
            };
            let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
            self.dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + w,
                        bottom: y + h,
                    },
                    radiusX: r,
                    radiusY: r,
                },
                &brush,
            );
        }
    }

    pub fn stroke_round_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        stroke_width: f32,
        color: Rgba,
    ) {
        if w <= 0.0 || h <= 0.0 || stroke_width <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            let Ok(brush) = self.dc.CreateSolidColorBrush(&color.d2d(), None) else {
                return;
            };
            let half = stroke_width * 0.5;
            let r = (radius - half).min((w - stroke_width) * 0.5).min((h - stroke_width) * 0.5).max(0.0);
            self.dc.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + half,
                        top: y + half,
                        right: x + w - half,
                        bottom: y + h - half,
                    },
                    radiusX: r,
                    radiusY: r,
                },
                &brush,
                stroke_width,
                None,
            );
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba) {
        if radius <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            let Ok(brush) = self.dc.CreateSolidColorBrush(&color.d2d(), None) else {
                return;
            };
            self.dc.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &brush,
            );
        }
    }

    pub fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgba) {
        if width <= 0.0 || color.a <= 0.0 {
            return;
        }
        unsafe {
            let Ok(brush) = self.dc.CreateSolidColorBrush(&color.d2d(), None) else {
                return;
            };
            let style = ID2D1Factory::CreateStrokeStyle(
                self.factory,
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok();
            self.dc.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                &brush,
                width,
                style.as_ref(),
            );
        }
    }

    pub fn draw_checkmark(&mut self, x: f32, y: f32, size: f32, color: Rgba) {
        let stroke = (size * 0.14).max(1.5);
        let x1 = x + size * 0.23;
        let y1 = y + size * 0.52;
        let x2 = x + size * 0.43;
        let y2 = y + size * 0.72;
        let x3 = x + size * 0.78;
        let y3 = y + size * 0.30;
        self.draw_line(x1, y1, x2, y2, stroke, color);
        self.draw_line(x2, y2, x3, y3, stroke, color);
    }

    /// Authentic soundcore Work bean badge with clip, soft ambient glow, and crisp white state glyph.
    pub fn draw_bean_badge(&mut self, x: f32, y: f32, size: f32, tone: &str) {
        let rgb = crate::tray_model::tone_rgb(tone);
        let body_cx = x + 0.50 * size;
        let body_cy = y + 0.56 * size;
        let body_r = 0.40 * size;
        // Ambient halo glow
        self.fill_circle(body_cx, body_cy, body_r * 1.32, Rgba::hex(rgb, 0.16));

        // Top magnetic clip
        let clip_w = 0.28 * size;
        let clip_h = 0.20 * size;
        let clip_r = 0.07 * size;
        self.fill_round_rect(
            x + (0.50 - 0.14) * size,
            y + 0.06 * size,
            clip_w,
            clip_h,
            clip_r,
            Rgba::hex(shade_rgb(rgb, 0.72), 0.96),
        );

        // Main bean body
        self.fill_circle(body_cx, body_cy, body_r, Rgba::hex(rgb, 1.0));
        self.fill_circle(body_cx, body_cy - body_r * 0.18, body_r * 0.72, Rgba::white(0.10));

        // Crisp white state glyph
        let gx = body_cx - body_r;
        let gy = body_cy - body_r;
        let gs = body_r * 2.0;
        let white = Rgba::white(0.98);
        match tone {
            "connect" => {
                for cx in [0.27f32, 0.50, 0.73] {
                    self.fill_circle(gx + cx * gs, gy + 0.50 * gs, 0.08 * gs, white);
                }
            }
            "wait" => {
                self.fill_circle(gx + 0.50 * gs, gy + 0.50 * gs, 0.24 * gs, white);
                self.fill_circle(gx + 0.50 * gs, gy + 0.50 * gs, 0.12 * gs, Rgba::hex(rgb, 1.0));
            }
            "run" => {
                for (cx, h) in [(0.29f32, 0.30f32), (0.50, 0.52), (0.71, 0.30)] {
                    let bw = 0.11 * gs;
                    let bh = h * gs;
                    self.fill_round_rect(
                        gx + cx * gs - bw * 0.5,
                        gy + 0.50 * gs - bh * 0.5,
                        bw,
                        bh,
                        bw * 0.5,
                        white,
                    );
                }
            }
            "error" => {
                let bw = 0.12 * gs;
                self.fill_round_rect(
                    gx + 0.50 * gs - bw * 0.5,
                    gy + 0.24 * gs,
                    bw,
                    0.34 * gs,
                    bw * 0.5,
                    white,
                );
                self.fill_circle(gx + 0.50 * gs, gy + 0.72 * gs, 0.075 * gs, white);
            }
            _ => {
                let bw = 0.42 * gs;
                let bh = 0.12 * gs;
                self.fill_round_rect(
                    gx + 0.50 * gs - bw * 0.5,
                    gy + 0.50 * gs - bh * 0.5,
                    bw,
                    bh,
                    bh * 0.5,
                    white,
                );
            }
        }
    }

    pub fn draw_text_line(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        px: f32,
        bold: bool,
        color: Rgba,
        align: TextAlign,
    ) {
        if text.is_empty() || w <= 0.0 || h <= 0.0 || color.a <= 0.0 {
            return;
        }
        let Ok(fmt) = make_text_format(self.dwrite, px, bold, align, true) else {
            return;
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(brush) = self.dc.CreateSolidColorBrush(&color.d2d(), None) else {
                return;
            };
            self.dc.DrawText(
                &units,
                &fmt,
                &D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn draw_wrapped_lines(
        &mut self,
        lines: &[String],
        x: f32,
        y: f32,
        w: f32,
        line_h: f32,
        px: f32,
        bold: bool,
        color: Rgba,
    ) {
        for (idx, line) in lines.iter().enumerate() {
            self.draw_text_line(
                line,
                x,
                y + idx as f32 * line_h,
                w,
                line_h,
                px,
                bold,
                color,
                TextAlign::Left,
            );
        }
    }
}
