//! Native Windows 11/10 DWM Acrylic glass backdrop and hardware-antialiased GDI+ PARGB canvas.
//! Uses zero heap-loaded font files (native Microsoft YaHei UI via GDI+) to keep RAM minimal.

#![cfg(windows)]

use crate::text_wrap::wrap_text;
use std::ptr;
use std::sync::OnceLock;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMSBT_TRANSIENTWINDOW, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::Graphics::GdiPlus::{
    CompositingQualityHighQuality, FillModeWinding, FontStyleBold, FontStyleRegular,
    GdipAddPathArc, GdipCloneStringFormat, GdipClosePathFigure, GdipCreateBitmapFromScan0,
    GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateLineBrush, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteFont, GdipDeleteFontFamily,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDeleteStringFormat, GdipDisposeImage,
    GdipDrawLine, GdipDrawPath, GdipDrawString, GdipFillEllipse, GdipFillPath,
    GdipGetImageGraphicsContext, GdipGraphicsClear, GdipMeasureString, GdipSetCompositingQuality,
    GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdipSetStringFormatAlign,
    GdipSetStringFormatFlags, GdipSetStringFormatLineAlign, GdipSetStringFormatTrimming,
    GdipSetTextRenderingHint, GdipStringFormatGetGenericTypographic, GdiplusStartup,
    GdiplusStartupInput, GpBitmap, GpBrush, GpFont, GpFontFamily, GpGraphics, GpImage,
    GpLineGradient, GpPath, GpPen, GpSolidFill, GpStringFormat, PixelOffsetModeHighQuality,
    PointF, RectF, SmoothingModeHighQuality, Status, StringAlignmentCenter, StringAlignmentFar,
    StringAlignmentNear, StringFormatFlagsMeasureTrailingSpaces, StringFormatFlagsNoWrap,
    StringTrimmingEllipsisCharacter, TextRenderingHintAntiAliasGridFit, UnitPixel,
    WrapModeTileFlipXY,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};

// PixelFormat32bppPARGB = 11 | (32 << 8) | 0x00040000 | 0x00080000 | 0x00020000
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

static GDIPLUS_TOKEN: OnceLock<usize> = OnceLock::new();

#[derive(Clone, Copy)]
struct SharedFontFamily(*mut GpFontFamily);
unsafe impl Send for SharedFontFamily {}
unsafe impl Sync for SharedFontFamily {}

static FONT_FAMILY: OnceLock<SharedFontFamily> = OnceLock::new();

#[inline]
pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline]
pub const fn rgb_argb(a: u8, rgb: u32) -> u32 {
    ((a as u32) << 24) | (rgb & 0x00FF_FFFF)
}

#[inline]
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

pub fn scale(px: f32, dpi: u32) -> f32 {
    px * dpi as f32 / 96.0
}

pub fn scale_i(px: f32, dpi: u32) -> i32 {
    scale(px, dpi).round() as i32
}

pub struct GlassReport {
    pub system_backdrop: bool,
    pub frame_extended: bool,
    pub rounded: bool,
}

/// Apply authentic Windows 11 DWM Dark Acrylic backdrop + hardware rounded corners + subtle luminous rim.
/// Must be called on a non-WS_EX_LAYERED window (never with UpdateLayeredWindow or SetWindowRgn).
pub fn apply_glass(hwnd: HWND) -> GlassReport {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            4,
        );

        let corner = DWMWCP_ROUND;
        let rounded = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            4,
        )
        .is_ok();

        // Crisp cool-frosted luminous outer rim (COLORREF is 0x00BBGGRR: RGB 144, 158, 182).
        let border = COLORREF(0x00B6_9E90);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const _,
            4,
        );

        // Extend DWM glass sheet over the full client area.
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let frame_extended = DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok();

        // Prefer live Acrylic blur behind (WCA ACCENT_ENABLE_ACRYLICBLURBEHIND) so the dark
        // frosted glass keeps blurring the desktop & windows behind it even when unfocused
        // (unlike DWMSBT_TRANSIENTWINDOW which falls back to solid opaque gray when inactive).
        let acrylic_live = enable_acrylic_blur_behind(hwnd);
        let system_backdrop = if acrylic_live {
            true
        } else {
            let backdrop = DWMSBT_TRANSIENTWINDOW;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const _,
                4,
            )
            .is_ok()
        };

        GlassReport {
            system_backdrop,
            frame_extended,
            rounded,
        }
    }
}

fn enable_acrylic_blur_behind(hwnd: HWND) -> bool {
    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        color: u32,
        animation: u32,
    }
    #[repr(C)]
    struct CompositionAttrib {
        attrib: u32,
        data: *mut core::ffi::c_void,
        size: usize,
    }
    type SetAttr = unsafe extern "system" fn(HWND, *mut CompositionAttrib) -> i32;
    unsafe {
        let Ok(user32) =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(w!("user32.dll"))
        else {
            return false;
        };
        let Some(proc) = windows::Win32::System::LibraryLoader::GetProcAddress(
            user32,
            windows::core::s!("SetWindowCompositionAttribute"),
        ) else {
            return false;
        };
        let set_attr: SetAttr = std::mem::transmute(proc);
        // ABGR: alpha=0x88 (~53%), B=0x20 (32), G=0x16 (22), R=0x10 (16) -> deep smoked glass
        // that clearly blurs wallpaper & windows behind while keeping white text effortlessly crisp.
        let mut policy = AccentPolicy {
            state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
            flags: 2,
            color: 0x8820_1610,
            animation: 0,
        };
        let mut data = CompositionAttrib {
            attrib: 19, // WCA_ACCENT_POLICY
            data: &mut policy as *mut _ as *mut _,
            size: std::mem::size_of::<AccentPolicy>(),
        };
        set_attr(hwnd, &mut data) != 0
    }
}

fn ensure_gdiplus() {
    GDIPLUS_TOKEN.get_or_init(|| unsafe {
        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let _ = GdiplusStartup(&mut token, &input, ptr::null_mut());
        token
    });
}

fn ui_font_family() -> *mut GpFontFamily {
    ensure_gdiplus();
    FONT_FAMILY
        .get_or_init(|| unsafe {
            let candidates = [
                w!("Microsoft YaHei UI"),
                w!("Microsoft YaHei"),
                w!("Segoe UI"),
            ];
            for name in candidates {
                let mut family: *mut GpFontFamily = ptr::null_mut();
                if GdipCreateFontFamilyFromName(name, ptr::null_mut(), &mut family) == Status(0)
                    && !family.is_null()
                {
                    return SharedFontFamily(family);
                }
            }
            SharedFontFamily(ptr::null_mut())
        })
        .0
}

fn wide_units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// Offscreen 32-bit premultiplied ARGB canvas backed by a top-down DIBSection.
/// Presents via BitBlt(SRCCOPY) directly onto a DWM-extended glass window so alpha=0
/// shows pure live Acrylic blur and antialiased shapes/text composite cleanly over it.
pub struct GlassCanvas {
    pub width: i32,
    pub height: i32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    gp_bitmap: *mut GpBitmap,
    gp_graphics: *mut GpGraphics,
}

impl GlassCanvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        ensure_gdiplus();
        let width = width.max(1);
        let height = height.max(1);
        unsafe {
            let screen = GetDC(HWND::default());
            let mem_dc = CreateCompatibleDC(screen);
            ReleaseDC(HWND::default(), screen);
            if mem_dc.is_invalid() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = ptr::null_mut();
            let bitmap = match CreateDIBSection(mem_dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bmp.is_invalid() && !bits.is_null() => bmp,
                _ => {
                    let _ = DeleteDC(mem_dc);
                    return None;
                }
            };
            let old_obj = SelectObject(mem_dc, bitmap);
            let mut gp_bitmap: *mut GpBitmap = ptr::null_mut();
            if GdipCreateBitmapFromScan0(
                width,
                height,
                width * 4,
                PIXEL_FORMAT_32BPP_PARGB,
                Some(bits as *const u8),
                &mut gp_bitmap,
            ) != Status(0)
                || gp_bitmap.is_null()
            {
                SelectObject(mem_dc, old_obj);
                let _ = DeleteObject(bitmap);
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let mut gp_graphics: *mut GpGraphics = ptr::null_mut();
            if GdipGetImageGraphicsContext(gp_bitmap as *mut GpImage, &mut gp_graphics) != Status(0)
                || gp_graphics.is_null()
            {
                let _ = GdipDisposeImage(gp_bitmap as *mut GpImage);
                SelectObject(mem_dc, old_obj);
                let _ = DeleteObject(bitmap);
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let _ = GdipSetSmoothingMode(gp_graphics, SmoothingModeHighQuality);
            let _ = GdipSetPixelOffsetMode(gp_graphics, PixelOffsetModeHighQuality);
            let _ = GdipSetCompositingQuality(gp_graphics, CompositingQualityHighQuality);
            let _ = GdipSetTextRenderingHint(gp_graphics, TextRenderingHintAntiAliasGridFit);
            let _ = GdipGraphicsClear(gp_graphics, 0x0000_0000);
            Some(Self {
                width,
                height,
                mem_dc,
                bitmap,
                old_obj,
                gp_bitmap,
                gp_graphics,
            })
        }
    }

    /// Paint Smooth-style dark frosted glass depth sheen + crisp luminous inner rim.
    /// Keeps client alpha light so the live blurred Windows 11 Acrylic backdrop shines vividly through.
    pub fn paint_glass_shell(&mut self, dpi: u32, rounded: bool) {
        let w = self.width as f32;
        let h = self.height as f32;
        let r = if rounded { scale(8.0, dpi) } else { 0.0 };

        // Whisper-light vertical dark depth tint so blurred wallpaper stays rich & alive.
        self.fill_rect_vgrad(0.0, 0.0, w, h, argb(26, 14, 20, 34), argb(56, 8, 11, 20));

        // Soft top glass specular sheen catching light along the upper rim.
        let sheen_h = scale(48.0, dpi).min(h * 0.35);
        self.fill_rect_vgrad(0.0, 0.0, w, sheen_h, argb(32, 232, 242, 255), argb(0, 255, 255, 255));

        // Crisp 1px inner luminous glass border (pairs cleanly with DWM's rounded outer rim).
        let stroke_w = scale(1.0, dpi).max(1.0);
        if rounded {
            self.stroke_round_rect(
                stroke_w * 0.5,
                stroke_w * 0.5,
                w - stroke_w,
                h - stroke_w,
                (r - stroke_w * 0.5).max(1.0),
                stroke_w,
                argb(60, 255, 255, 255),
            );
            // Extra crisp bright highlight across top inner edge.
            self.draw_line(
                r,
                stroke_w * 0.5,
                w - r,
                stroke_w * 0.5,
                stroke_w,
                argb(122, 255, 255, 255),
            );
        } else {
            self.stroke_round_rect(
                0.5,
                0.5,
                w - 1.0,
                h - 1.0,
                0.0,
                1.0,
                argb(84, 255, 255, 255),
            );
        }
    }

    pub fn fill_rect_vgrad(&mut self, x: f32, y: f32, w: f32, h: f32, top: u32, bottom: u32) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        unsafe {
            let p1 = PointF { X: x, Y: y };
            let p2 = PointF { X: x, Y: y + h };
            let mut brush: *mut GpLineGradient = ptr::null_mut();
            if GdipCreateLineBrush(&p1, &p2, top, bottom, WrapModeTileFlipXY, &mut brush)
                == Status(0)
                && !brush.is_null()
            {
                let path = make_round_path(x, y, w, h, 0.0);
                if !path.is_null() {
                    let _ = GdipFillPath(self.gp_graphics, brush as *mut GpBrush, path);
                    let _ = GdipDeletePath(path);
                }
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    pub fn fill_round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32) {
        if w <= 0.0 || h <= 0.0 || (color >> 24) == 0 {
            return;
        }
        unsafe {
            let path = make_round_path(x, y, w, h, radius);
            if path.is_null() {
                return;
            }
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == Status(0) && !brush.is_null() {
                let _ = GdipFillPath(self.gp_graphics, brush as *mut GpBrush, path);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            let _ = GdipDeletePath(path);
        }
    }

    pub fn fill_round_rect_vgrad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        top: u32,
        bottom: u32,
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        unsafe {
            let path = make_round_path(x, y, w, h, radius);
            if path.is_null() {
                return;
            }
            let p1 = PointF { X: x, Y: y };
            let p2 = PointF { X: x, Y: y + h };
            let mut brush: *mut GpLineGradient = ptr::null_mut();
            if GdipCreateLineBrush(&p1, &p2, top, bottom, WrapModeTileFlipXY, &mut brush)
                == Status(0)
                && !brush.is_null()
            {
                let _ = GdipFillPath(self.gp_graphics, brush as *mut GpBrush, path);
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            let _ = GdipDeletePath(path);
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
        color: u32,
    ) {
        if w <= 0.0 || h <= 0.0 || stroke_width <= 0.0 || (color >> 24) == 0 {
            return;
        }
        unsafe {
            let half = stroke_width * 0.5;
            let path = make_round_path(
                x + half,
                y + half,
                (w - stroke_width).max(0.5),
                (h - stroke_width).max(0.5),
                (radius - half).max(0.0),
            );
            if path.is_null() {
                return;
            }
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, stroke_width, UnitPixel, &mut pen) == Status(0)
                && !pen.is_null()
            {
                let _ = GdipDrawPath(self.gp_graphics, pen, path);
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeletePath(path);
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: u32) {
        if radius <= 0.0 || (color >> 24) == 0 {
            return;
        }
        unsafe {
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == Status(0) && !brush.is_null() {
                let _ = GdipFillEllipse(
                    self.gp_graphics,
                    brush as *mut GpBrush,
                    cx - radius,
                    cy - radius,
                    radius * 2.0,
                    radius * 2.0,
                );
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    pub fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: u32) {
        if width <= 0.0 || (color >> 24) == 0 {
            return;
        }
        unsafe {
            let mut pen: *mut GpPen = ptr::null_mut();
            if GdipCreatePen1(color, width, UnitPixel, &mut pen) == Status(0) && !pen.is_null() {
                let _ = GdipDrawLine(self.gp_graphics, pen, x1, y1, x2, y2);
                let _ = GdipDeletePen(pen);
            }
        }
    }

    pub fn draw_checkmark(&mut self, x: f32, y: f32, size: f32, color: u32) {
        let stroke = (size * 0.14).max(1.5);
        let x1 = x + size * 0.24;
        let y1 = y + size * 0.52;
        let x2 = x + size * 0.43;
        let y2 = y + size * 0.72;
        let x3 = x + size * 0.78;
        let y3 = y + size * 0.30;
        self.draw_line(x1, y1, x2, y2, stroke, color);
        self.draw_line(x2, y2, x3, y3, stroke, color);
    }

    /// Authentic soundcore Work bean badge with clip, ambient glow, and white state glyph.
    pub fn draw_bean_badge(&mut self, x: f32, y: f32, size: f32, tone: &str) {
        let rgb = crate::tray_model::tone_rgb(tone);
        // Subtle ambient status glow halo behind the bean.
        let body_cx = x + 0.50 * size;
        let body_cy = y + 0.56 * size;
        let body_r = 0.40 * size;
        self.fill_circle(body_cx, body_cy, body_r * 1.28, rgb_argb(38, rgb));

        // Top magnetic clip.
        let clip_w = 0.28 * size;
        let clip_h = 0.20 * size;
        let clip_r = 0.07 * size;
        self.fill_round_rect(
            x + (0.50 - 0.14) * size,
            y + 0.06 * size,
            clip_w,
            clip_h,
            clip_r,
            rgb_argb(245, shade_rgb(rgb, 0.72)),
        );

        // Main bean body disc with subtle top sheen.
        self.fill_circle(body_cx, body_cy, body_r, rgb_argb(255, rgb));
        self.fill_circle(
            body_cx,
            body_cy - body_r * 0.18,
            body_r * 0.74,
            argb(24, 255, 255, 255),
        );

        // White state glyph inside the bean (matching tray-states.png).
        let gx = body_cx - body_r;
        let gy = body_cy - body_r;
        let gs = body_r * 2.0;
        let white = argb(250, 255, 255, 255);
        match tone {
            "connect" => {
                for cx in [0.27f32, 0.50, 0.73] {
                    self.fill_circle(gx + cx * gs, gy + 0.50 * gs, 0.08 * gs, white);
                }
            }
            "wait" => {
                self.fill_circle(gx + 0.50 * gs, gy + 0.50 * gs, 0.24 * gs, white);
                self.fill_circle(gx + 0.50 * gs, gy + 0.50 * gs, 0.12 * gs, rgb_argb(255, rgb));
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
                // idle dash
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

    pub fn measure_text(&self, text: &str, px: f32, bold: bool) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        unsafe {
            let font = create_font(px, bold);
            if font.is_null() {
                return text.chars().count() as f32 * px * 0.75;
            }
            let fmt = create_string_format(TextAlign::Left, true, false);
            let units = wide_units(text);
            let layout = RectF {
                X: 0.0,
                Y: 0.0,
                Width: 4096.0,
                Height: px * 2.5,
            };
            let mut bounds = RectF::default();
            let mut fitted = 0i32;
            let mut lines = 0i32;
            let _ = GdipMeasureString(
                self.gp_graphics,
                PCWSTR(units.as_ptr()),
                units.len() as i32,
                font,
                &layout,
                fmt,
                &mut bounds,
                &mut fitted,
                &mut lines,
            );
            if !fmt.is_null() {
                let _ = GdipDeleteStringFormat(fmt);
            }
            let _ = GdipDeleteFont(font);
            bounds.Width
        }
    }

    pub fn wrap_lines(&self, text: &str, px: f32, bold: bool, max_width: f32) -> Vec<String> {
        wrap_text(text, max_width, |s| self.measure_text(s, px, bold))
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
        color: u32,
        align: TextAlign,
    ) {
        if text.is_empty() || w <= 0.0 || h <= 0.0 || (color >> 24) == 0 {
            return;
        }
        unsafe {
            let font = create_font(px, bold);
            if font.is_null() {
                return;
            }
            let fmt = create_string_format(align, true, true);
            let mut brush: *mut GpSolidFill = ptr::null_mut();
            if GdipCreateSolidFill(color, &mut brush) == Status(0) && !brush.is_null() {
                let units = wide_units(text);
                let rect = RectF {
                    X: x,
                    Y: y,
                    Width: w,
                    Height: h,
                };
                let _ = GdipDrawString(
                    self.gp_graphics,
                    PCWSTR(units.as_ptr()),
                    units.len() as i32,
                    font,
                    &rect,
                    fmt,
                    brush as *const GpBrush,
                );
                let _ = GdipDeleteBrush(brush as *mut GpBrush);
            }
            if !fmt.is_null() {
                let _ = GdipDeleteStringFormat(fmt);
            }
            let _ = GdipDeleteFont(font);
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
        color: u32,
    ) {
        for (i, line) in lines.iter().enumerate() {
            self.draw_text_line(
                line,
                x,
                y + i as f32 * line_h,
                w,
                line_h,
                px,
                bold,
                color,
                TextAlign::Left,
            );
        }
    }

    /// Blit the premultiplied 32-bit DIB directly onto the destination window HDC.
    pub fn present(&self, hdc: HDC) {
        unsafe {
            let _ = BitBlt(
                hdc,
                0,
                0,
                self.width,
                self.height,
                self.mem_dc,
                0,
                0,
                SRCCOPY,
            );
        }
    }
}

impl Drop for GlassCanvas {
    fn drop(&mut self) {
        unsafe {
            if !self.gp_graphics.is_null() {
                let _ = GdipDeleteGraphics(self.gp_graphics);
                self.gp_graphics = ptr::null_mut();
            }
            if !self.gp_bitmap.is_null() {
                let _ = GdipDisposeImage(self.gp_bitmap as *mut GpImage);
                self.gp_bitmap = ptr::null_mut();
            }
            if !self.mem_dc.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(self.bitmap);
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

/// Measure text and wrap lines without creating a full window-sized DIB.
pub struct TextMeasurer {
    canvas: GlassCanvas,
}

impl TextMeasurer {
    pub fn new() -> Option<Self> {
        Some(Self {
            canvas: GlassCanvas::new(1, 1)?,
        })
    }

    pub fn wrap(&self, text: &str, px: f32, bold: bool, max_width: f32) -> Vec<String> {
        self.canvas.wrap_lines(text, px, bold, max_width)
    }

    pub fn width(&self, text: &str, px: f32, bold: bool) -> f32 {
        self.canvas.measure_text(text, px, bold)
    }
}

unsafe fn create_font(px: f32, bold: bool) -> *mut GpFont {
    let family = ui_font_family();
    if family.is_null() {
        return ptr::null_mut();
    }
    let mut font: *mut GpFont = ptr::null_mut();
    let style = if bold {
        FontStyleBold.0
    } else {
        FontStyleRegular.0
    };
    if GdipCreateFont(family, px.max(6.0), style, UnitPixel, &mut font) == Status(0) {
        font
    } else {
        ptr::null_mut()
    }
}

unsafe fn create_string_format(
    align: TextAlign,
    single_line: bool,
    ellipsis: bool,
) -> *mut GpStringFormat {
    let mut generic: *mut GpStringFormat = ptr::null_mut();
    let mut cloned: *mut GpStringFormat = ptr::null_mut();
    if GdipStringFormatGetGenericTypographic(&mut generic) != Status(0) || generic.is_null() {
        return ptr::null_mut();
    }
    if GdipCloneStringFormat(generic, &mut cloned) != Status(0) || cloned.is_null() {
        return ptr::null_mut();
    }
    let h_align = match align {
        TextAlign::Left => StringAlignmentNear,
        TextAlign::Center => StringAlignmentCenter,
        TextAlign::Right => StringAlignmentFar,
    };
    let _ = GdipSetStringFormatAlign(cloned, h_align);
    let _ = GdipSetStringFormatLineAlign(cloned, StringAlignmentCenter);
    let mut flags = StringFormatFlagsMeasureTrailingSpaces.0;
    if single_line {
        flags |= StringFormatFlagsNoWrap.0;
    }
    let _ = GdipSetStringFormatFlags(cloned, flags);
    if ellipsis {
        let _ = GdipSetStringFormatTrimming(cloned, StringTrimmingEllipsisCharacter);
    }
    cloned
}

unsafe fn make_round_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut GpPath {
    let mut path: *mut GpPath = ptr::null_mut();
    if GdipCreatePath(FillModeWinding, &mut path) != Status(0) || path.is_null() {
        return ptr::null_mut();
    }
    let d = (radius * 2.0).min(w).min(h).max(0.01);
    let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    let _ = GdipClosePathFigure(path);
    path
}

#[allow(dead_code)]
fn _unused_clean() {
    let _ = GdipDeleteFontFamily;
}
