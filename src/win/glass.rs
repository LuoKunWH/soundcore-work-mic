//! Layered glass painting for the control panel and recordings window.

#![cfg(windows)]

use fontdue::{Font, FontSettings};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWMSBT_TRANSIENTWINDOW,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateRoundRectRgn, DeleteDC, DeleteObject, GetDC,
    ReleaseDC, SelectObject, SetWindowRgn,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, SetWindowLongW, UpdateLayeredWindow, GWL_EXSTYLE, ULW_ALPHA,
    WS_EX_LAYERED,
};

const FONT_CANDIDATES: [&str; 4] = [
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\msyh.ttf",
    "C:\\Windows\\Fonts\\msyhbd.ttc",
    "C:\\Windows\\Fonts\\simhei.ttf",
];

pub struct GlassReport {
    pub system_backdrop: bool,
    pub frame_extended: bool,
}

pub fn apply_glass(hwnd: HWND, width: i32, height: i32) -> GlassReport {
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as i32);
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            4,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            4,
        );
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let system_backdrop = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            4,
        )
        .is_ok();
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let frame_extended = DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok();
        if !system_backdrop {
            let _ = enable_win10_acrylic(hwnd);
        }
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, 16, 16);
        if !region.is_invalid() {
            let _ = SetWindowRgn(hwnd, region, true);
        }
        GlassReport {
            system_backdrop,
            frame_extended,
        }
    }
}

fn enable_win10_acrylic(hwnd: HWND) -> bool {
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
        let user32 = windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!("user32.dll"));
        let Ok(user32) = user32 else {
            return false;
        };
        let proc = windows::Win32::System::LibraryLoader::GetProcAddress(
            user32,
            windows::core::s!("SetWindowCompositionAttribute"),
        );
        let Some(proc) = proc else {
            return false;
        };
        let set_attr: SetAttr = std::mem::transmute(proc);
        let mut policy = AccentPolicy {
            state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
            flags: 2,
            color: 0x991C1412,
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

pub struct Surface {
    pub width: i32,
    pub height: i32,
    pixels: Vec<u8>,
    font: Font,
}

impl Surface {
    pub fn new(width: i32, height: i32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
            font: load_font(),
        }
    }

    fn blend(&mut self, x: i32, y: i32, color: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height || color[3] == 0 {
            return;
        }
        let index = ((y * self.width + x) * 4) as usize;
        let alpha = color[3] as f32 / 255.0;
        let dst_a = self.pixels[index + 3] as f32 / 255.0;
        let out_a = alpha + dst_a * (1.0 - alpha);
        if out_a <= 0.0 {
            return;
        }
        for channel in 0..3 {
            let src = color[channel] as f32;
            let dst = self.pixels[index + (2 - channel)] as f32;
            let out = (src * alpha + dst * dst_a * (1.0 - alpha)) / out_a;
            self.pixels[index + (2 - channel)] = out.round() as u8;
        }
        self.pixels[index + 3] = (out_a * 255.0).round() as u8;
    }

    pub fn fill_round(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, color: [u8; 4]) {
        for py in y..y + h {
            for px in x..x + w {
                if inside_round(px, py, x, y, w, h, radius) {
                    self.blend(px, py, color);
                }
            }
        }
    }

    pub fn stroke_round(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, color: [u8; 4]) {
        for py in y..y + h {
            for px in x..x + w {
                let inside = inside_round(px, py, x, y, w, h, radius);
                let inner = inside_round(px, py, x + 1, y + 1, w - 2, h - 2, (radius - 1).max(0));
                if inside && !inner {
                    self.blend(px, py, color);
                }
            }
        }
    }

    pub fn text(&mut self, text: &str, x: i32, y: i32, size: f32, color: [u8; 4]) {
        let mut cursor = x as f32;
        for ch in text.chars() {
            let (metrics, bitmap) = self.font.rasterize(ch, size);
            for row in 0..metrics.height {
                for col in 0..metrics.width {
                    let alpha = bitmap[row * metrics.width + col];
                    if alpha == 0 {
                        continue;
                    }
                    let px = cursor as i32 + metrics.xmin + col as i32;
                    let py = y + (size as i32) - metrics.height as i32 - metrics.ymin + row as i32;
                    self.blend(
                        px,
                        py,
                        [
                            color[0],
                            color[1],
                            color[2],
                            ((color[3] as u16 * alpha as u16) / 255) as u8,
                        ],
                    );
                }
            }
            cursor += metrics.advance_width;
        }
    }

    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        text.chars()
            .map(|ch| self.font.metrics(ch, size).advance_width)
            .sum()
    }

    pub fn wrap_lines(&self, text: &str, size: f32, max_width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for ch in text.chars() {
            let mut next = current.clone();
            next.push(ch);
            if !current.is_empty() && self.text_width(&next, size) > max_width {
                lines.push(current);
                current = ch.to_string();
            } else {
                current = next;
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
        lines
    }

    pub fn text_wrapped(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        size: f32,
        max_width: f32,
        line_height: i32,
        color: [u8; 4],
    ) {
        for (index, line) in self.wrap_lines(text, size, max_width).into_iter().enumerate() {
            self.text(&line, x, y + index as i32 * line_height, size, color);
        }
    }

    pub fn present(&self, hwnd: HWND) {
        self.present_alpha(hwnd, 255);
    }

    pub fn present_alpha(&self, hwnd: HWND, alpha: u8) {
        unsafe {
            let screen = GetDC(HWND::default());
            let mem = CreateCompatibleDC(screen);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.width,
                    biHeight: -self.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .unwrap_or(HBITMAP::default());
            if !bits.is_null() {
                let mut premul = self.pixels.clone();
                crate::layered::premultiply_bgra(&mut premul);
                std::ptr::copy_nonoverlapping(premul.as_ptr(), bits as *mut u8, premul.len());
            }
            let old = SelectObject(mem, bitmap);
            let size = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen,
                None,
                Some(&size),
                mem,
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem, old);
            let _ = DeleteObject(bitmap);
            let _ = DeleteDC(mem);
            ReleaseDC(HWND::default(), screen);
            let _ = PCWSTR::null();
        }
    }
}

fn inside_round(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, radius: i32) -> bool {
    if px < x || py < y || px >= x + w || py >= y + h {
        return false;
    }
    let radius = radius.max(0);
    let cx = if px < x + radius {
        x + radius
    } else if px >= x + w - radius {
        x + w - radius - 1
    } else {
        return true;
    };
    let cy = if py < y + radius {
        y + radius
    } else if py >= y + h - radius {
        y + h - radius - 1
    } else {
        return true;
    };
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy <= radius * radius
}

fn load_font() -> Font {
    for path in FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return font;
            }
        }
    }
    panic!("no CJK font found for Windows glass windows")
}
