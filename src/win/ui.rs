//! Smooth-inspired dark frosted glass Control Panel, Frameless Recordings Window, and Toast.
//! Rendered with Windows 11/10 native DWM Acrylic + GDI+ 32bpp PARGB (zero fontdue heap overhead).

#![cfg(windows)]

use crate::preview::PreviewSnapshot;
use crate::recordings_select::{
    can_manage, delete_all_ids, delete_selected_ids, key_scroll_rows, retain_selectable, scroll_by,
    select_all, select_mic, selected_rows, toggle_checked, wheel_rows, VISIBLE_ROWS,
};
use crate::tray_instance::PANEL_CLASS;
use crate::tray_model::{
    delete_prompt, preview_hint, preview_outcome_text, preview_pace, preview_status, state_view,
    tone_rgb, Notice, RecordingRow, STEPS, TITLE,
};
use crate::version;
use crate::win::glass::{
    apply_glass, argb, enable_dpi_awareness, monitor_at, rgb_argb, scale, scale_i, shade_rgb,
    window_dpi, GlassCanvas, TextAlign, TextMeasurer,
};
use crate::win::tray::TrayHandle;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
const WM_MOUSELEAVE: u32 = 0x02A3;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetCursorPos, GetMessageW, GetWindowRect, IsIconic, IsWindow, KillTimer, LoadCursorW,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HCURSOR, HHOOK, HTCAPTION, HWND_TOPMOST,
    IDC_ARROW, IDYES, MA_ACTIVATE, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MSG, MSLLHOOKSTRUCT,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WH_MOUSE_LL, WM_ACTIVATE, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP, WS_VISIBLE,
};

const PANEL_DIP_W: f32 = 324.0;
const REC_DIP_W: f32 = 416.0;
const REC_DIP_H: f32 = 556.0;

const WM_PREVIEW_DONE: u32 = 0x8000 + 20;
const WM_PREVIEW_PROGRESS: u32 = 0x8000 + 21;
const WM_ENABLE_DISMISS: u32 = 0x8000 + 22;
const WM_CLICKED_OUTSIDE: u32 = 0x8000 + 23;
const WM_PANEL_REFRESH: u32 = 0x8000 + 24;
const WM_RECORDINGS_CHANGED: u32 = 0x8000 + 25;

const TIMER_PANEL_TICK: usize = 1;
const TIMER_TOAST_LIFE: usize = 1;

// Shared glass palette tuned for Smooth-style dark frosted acrylic
const COL_TEXT_PRIMARY: u32 = argb(252, 250, 252, 255);
const COL_TEXT_SECONDARY: u32 = argb(222, 212, 220, 236);
const COL_TEXT_MUTED: u32 = argb(182, 184, 196, 216);
const COL_TEXT_DISABLED: u32 = argb(115, 160, 170, 188);

const COL_SURFACE_RECESS: u32 = argb(96, 6, 10, 18);
const COL_SURFACE_RECESS_BORDER: u32 = argb(36, 255, 255, 255);
const COL_SURFACE_CARD: u32 = argb(82, 8, 12, 22);
const COL_SURFACE_CARD_BORDER: u32 = argb(42, 255, 255, 255);

const COL_BTN_GLASS: u32 = argb(34, 255, 255, 255);
const COL_BTN_GLASS_HOVER: u32 = argb(54, 255, 255, 255);
const COL_BTN_GLASS_PRESS: u32 = argb(22, 255, 255, 255);
const COL_BTN_GLASS_BORDER: u32 = argb(48, 255, 255, 255);
const COL_BTN_DISABLED: u32 = argb(18, 255, 255, 255);

const COL_SEG_ACTIVE_TOP: u32 = argb(72, 255, 255, 255);
const COL_SEG_ACTIVE_BOT: u32 = argb(46, 232, 240, 255);
const COL_SEG_ACTIVE_BORDER: u32 = argb(78, 255, 255, 255);

const COL_ACCENT: u32 = 0x3B7BFF;
const COL_DANGER: u32 = 0xE5484D;
const COL_DIVIDER: u32 = argb(28, 255, 255, 255);

#[derive(Clone, PartialEq, Eq)]
pub struct PanelModel {
    pub state: String,
    pub notice: Option<Notice>,
    pub elapsed: String,
    pub mic: String,
    pub mic_options: Option<(bool, bool)>,
    pub default_mic: String,
    pub auto_clean: bool,
}

#[derive(Clone, Copy)]
struct BoxF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl BoxF {
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Clone)]
struct HitItem {
    name: &'static str,
    rect: BoxF,
    enabled: bool,
}

#[derive(Clone)]
struct PanelLayout {
    width: i32,
    height: i32,
    dpi: u32,
    pad: f32,
    badge_size: f32,
    step_y: f32,
    hint_y: f32,
    hint_line_h: f32,
    hint_lines: Vec<String>,
    mic_label_box: BoxF,
    mic_track_box: BoxF,
    device_card_box: BoxF,
    device_caption_y: f32,
    device_text_y: f32,
    device_line_h: f32,
    device_lines: Vec<String>,
    clean_label_box: BoxF,
    clean_track_box: BoxF,
    divider_y: f32,
    items: Vec<HitItem>,
}

fn panel_content<'a>(model: &'a PanelModel) -> (&'a str, &'a str, &'a str, crate::tray_model::StateView) {
    let view = state_view(&model.state);
    if model.state == "idle" {
        if let Some(notice) = model.notice.as_ref().filter(|item| item.sticky) {
            let body = if notice.body.is_empty() {
                view.hint
            } else {
                notice.body.as_str()
            };
            return (notice.tone.as_str(), notice.title.as_str(), body, view);
        }
    }
    (view.tone, view.headline, view.hint, view)
}

fn compute_panel_layout(model: &PanelModel, dpi: u32) -> PanelLayout {
    let s = |v: f32| scale(v, dpi);
    let width = scale_i(PANEL_DIP_W, dpi);
    let pad = s(16.0);
    let inner = width as f32 - pad * 2.0;
    let badge_size = s(36.0);

    let (_tone, _headline, hint, view) = panel_content(model);
    let measurer = TextMeasurer::new();

    let hint_px = s(12.0);
    let hint_line_h = s(17.0);
    let hint_lines = measurer
        .as_ref()
        .map(|m| m.wrap(hint, hint_px, false, inner))
        .unwrap_or_else(|| vec![hint.to_string()]);
    let hint_lines = if hint_lines.is_empty() {
        vec![hint.to_string()]
    } else {
        hint_lines
    };

    let dev_pad_x = s(11.0);
    let dev_pad_y = s(8.0);
    let dev_px = s(12.5);
    let dev_line_h = s(17.5);
    let dev_text = if model.default_mic.trim().is_empty() {
        "读不到当前默认录音设备"
    } else {
        model.default_mic.as_str()
    };
    let dev_lines = measurer
        .as_ref()
        .map(|m| m.wrap(dev_text, dev_px, false, (inner - dev_pad_x * 2.0).max(s(80.0))))
        .unwrap_or_else(|| vec![dev_text.to_string()]);
    let dev_lines = if dev_lines.is_empty() {
        vec![dev_text.to_string()]
    } else {
        dev_lines
    };

    let mut y = pad + badge_size + s(14.0);
    let step_y = y;
    y += s(4.0) + s(6.0) + s(15.0) + s(10.0);

    let hint_y = y;
    y += (hint_lines.len() as f32 * hint_line_h).max(hint_line_h) + s(12.0);

    let mut items = Vec::with_capacity(9);
    let cta_h = s(34.0);
    items.push(HitItem {
        name: "primary",
        rect: BoxF {
            x: pad,
            y,
            w: inner,
            h: cta_h,
        },
        enabled: view.button_enabled,
    });
    y += cta_h + s(12.0);

    let row_h = s(30.0);
    let switch_w = s(176.0);
    let switch_x = pad + inner - switch_w;
    let half_w = switch_w * 0.5;

    let (bean_ok, sys_ok) = model.mic_options.unwrap_or((true, true));
    let mic_label_box = BoxF {
        x: pad,
        y,
        w: switch_x - pad - s(8.0),
        h: row_h,
    };
    let mic_track_box = BoxF {
        x: switch_x,
        y,
        w: switch_w,
        h: row_h,
    };
    items.push(HitItem {
        name: "mic_bean",
        rect: BoxF {
            x: switch_x,
            y,
            w: half_w,
            h: row_h,
        },
        enabled: bean_ok,
    });
    items.push(HitItem {
        name: "mic_system",
        rect: BoxF {
            x: switch_x + half_w,
            y,
            w: switch_w - half_w,
            h: row_h,
        },
        enabled: sys_ok,
    });
    y += row_h + s(10.0);

    let dev_caption_h = s(14.0);
    let dev_caption_gap = s(4.0);
    let dev_text_h = (dev_lines.len() as f32 * dev_line_h).max(dev_line_h);
    let dev_card_h = dev_pad_y + dev_caption_h + dev_caption_gap + dev_text_h + dev_pad_y;
    let device_card_box = BoxF {
        x: pad,
        y,
        w: inner,
        h: dev_card_h,
    };
    let device_caption_y = y + dev_pad_y;
    let device_text_y = device_caption_y + dev_caption_h + dev_caption_gap;
    y += dev_card_h + s(10.0);

    let clean_label_box = BoxF {
        x: pad,
        y,
        w: switch_x - pad - s(8.0),
        h: row_h,
    };
    let clean_track_box = BoxF {
        x: switch_x,
        y,
        w: switch_w,
        h: row_h,
    };
    items.push(HitItem {
        name: "clean_on",
        rect: BoxF {
            x: switch_x,
            y,
            w: half_w,
            h: row_h,
        },
        enabled: true,
    });
    items.push(HitItem {
        name: "clean_off",
        rect: BoxF {
            x: switch_x + half_w,
            y,
            w: switch_w - half_w,
            h: row_h,
        },
        enabled: true,
    });
    y += row_h + s(12.0);

    let divider_y = y;
    y += s(1.0) + s(7.0);

    let footer_h = s(30.0);
    let footer_pad_x = s(8.0);
    let footer_gap = s(4.0);
    let cell_w = (width as f32 - footer_pad_x * 2.0 - footer_gap * 2.0) / 3.0;
    for (idx, name) in ["recordings", "settings", "exit"].iter().enumerate() {
        items.push(HitItem {
            name,
            rect: BoxF {
                x: footer_pad_x + idx as f32 * (cell_w + footer_gap),
                y,
                w: cell_w,
                h: footer_h,
            },
            enabled: true,
        });
    }
    y += footer_h + s(9.0);

    PanelLayout {
        width,
        height: y.ceil() as i32,
        dpi,
        pad,
        badge_size,
        step_y,
        hint_y,
        hint_line_h,
        hint_lines,
        mic_label_box,
        mic_track_box,
        device_card_box,
        device_caption_y,
        device_text_y,
        device_line_h: dev_line_h,
        device_lines: dev_lines,
        clean_label_box,
        clean_track_box,
        divider_y,
        items,
    }
}

fn is_segment(name: &str) -> bool {
    name.starts_with("mic_") || name.starts_with("clean_")
}

fn segment_active(name: &str, model: &PanelModel) -> bool {
    match name {
        "mic_bean" => model.mic == "bean",
        "mic_system" => model.mic == "system",
        "clean_on" => model.auto_clean,
        "clean_off" => !model.auto_clean,
        _ => false,
    }
}

fn draw_panel_canvas(
    canvas: &mut GlassCanvas,
    layout: &PanelLayout,
    model: &PanelModel,
    hover: i32,
    pressed: i32,
    rounded: bool,
) {
    let dpi = layout.dpi;
    let s = |v: f32| scale(v, dpi);
    let pad = layout.pad;
    let inner = layout.width as f32 - pad * 2.0;
    let (tone, headline, _hint, view) = panel_content(model);
    let tone_color = tone_rgb(tone);

    canvas.paint_glass_shell(dpi, rounded);

    // Header: Bean badge + title + version + headline + elapsed
    canvas.draw_bean_badge(pad, pad, layout.badge_size, tone);

    let text_x = pad + layout.badge_size + s(11.0);
    let right_x = layout.width as f32 - pad;
    let title_h = s(15.0);
    let ver = version::label(false);
    let ver_w = (canvas.measure_text(&ver, s(10.5), false) + s(4.0)).min(inner * 0.48);
    canvas.draw_text_line(
        &ver,
        right_x - ver_w,
        pad + s(1.0),
        ver_w,
        title_h,
        s(10.5),
        false,
        COL_TEXT_MUTED,
        TextAlign::Right,
    );
    canvas.draw_text_line(
        TITLE,
        text_x,
        pad,
        (right_x - ver_w - text_x - s(6.0)).max(s(40.0)),
        title_h,
        s(11.5),
        false,
        COL_TEXT_SECONDARY,
        TextAlign::Left,
    );

    let head_y = pad + title_h + s(2.0);
    let head_h = s(22.0);
    let mut elapsed_w = 0.0f32;
    if !model.elapsed.is_empty() {
        elapsed_w = canvas.measure_text(&model.elapsed, s(12.5), false) + s(6.0);
        canvas.draw_text_line(
            &model.elapsed,
            right_x - elapsed_w,
            head_y,
            elapsed_w,
            head_h,
            s(12.5),
            false,
            COL_TEXT_SECONDARY,
            TextAlign::Right,
        );
        elapsed_w += s(6.0);
    }
    canvas.draw_text_line(
        headline,
        text_x,
        head_y,
        (right_x - elapsed_w - text_x).max(s(40.0)),
        head_h,
        s(15.5),
        true,
        COL_TEXT_PRIMARY,
        TextAlign::Left,
    );

    // 3-step glass indicator
    let gap = s(6.0);
    let seg_w = (inner - gap * 2.0) / 3.0;
    let bar_h = s(4.0);
    for idx in 0..3 {
        let sx = pad + idx as f32 * (seg_w + gap);
        let lit = (idx as i32) < view.step;
        let fill = if lit {
            rgb_argb(245, tone_color)
        } else {
            argb(36, 255, 255, 255)
        };
        canvas.fill_round_rect(sx, layout.step_y, seg_w, bar_h, bar_h * 0.5, fill);
        canvas.draw_text_line(
            STEPS[idx],
            sx,
            layout.step_y + bar_h + s(5.0),
            seg_w,
            s(15.0),
            s(11.0),
            lit,
            if lit { COL_TEXT_PRIMARY } else { COL_TEXT_MUTED },
            TextAlign::Left,
        );
    }

    // Hint copy
    canvas.draw_wrapped_lines(
        &layout.hint_lines,
        pad,
        layout.hint_y,
        inner,
        layout.hint_line_h,
        s(12.0),
        false,
        COL_TEXT_SECONDARY,
    );

    // Primary CTA button
    if let Some(cta) = layout.items.first() {
        let active = cta.enabled && hover == 0;
        let down = active && pressed == 0;
        let r = s(8.0);
        if !cta.enabled {
            canvas.fill_round_rect(cta.rect.x, cta.rect.y, cta.rect.w, cta.rect.h, r, COL_BTN_DISABLED);
        } else if view.button_primary {
            let (top, bot) = if down {
                (rgb_argb(235, shade_rgb(COL_ACCENT, 0.85)), rgb_argb(242, shade_rgb(COL_ACCENT, 0.72)))
            } else if active {
                (rgb_argb(246, shade_rgb(COL_ACCENT, 1.12)), rgb_argb(246, shade_rgb(COL_ACCENT, 0.94)))
            } else {
                (rgb_argb(236, shade_rgb(COL_ACCENT, 1.04)), rgb_argb(240, shade_rgb(COL_ACCENT, 0.86)))
            };
            canvas.fill_round_rect_vgrad(cta.rect.x, cta.rect.y, cta.rect.w, cta.rect.h, r, top, bot);
            canvas.stroke_round_rect(
                cta.rect.x,
                cta.rect.y,
                cta.rect.w,
                cta.rect.h,
                r,
                s(1.0).max(1.0),
                argb(74, 255, 255, 255),
            );
        } else {
            let fill = if down {
                COL_BTN_GLASS_PRESS
            } else if active {
                COL_BTN_GLASS_HOVER
            } else {
                COL_BTN_GLASS
            };
            canvas.fill_round_rect(cta.rect.x, cta.rect.y, cta.rect.w, cta.rect.h, r, fill);
            canvas.stroke_round_rect(
                cta.rect.x,
                cta.rect.y,
                cta.rect.w,
                cta.rect.h,
                r,
                s(1.0).max(1.0),
                COL_BTN_GLASS_BORDER,
            );
        }
        canvas.draw_text_line(
            view.button,
            cta.rect.x,
            cta.rect.y,
            cta.rect.w,
            cta.rect.h,
            s(13.0),
            true,
            if cta.enabled { COL_TEXT_PRIMARY } else { COL_TEXT_DISABLED },
            TextAlign::Center,
        );
    }

    // Segmented switch tracks (Mic + Auto Clean)
    for track in [layout.mic_track_box, layout.clean_track_box] {
        let r = s(8.0);
        canvas.fill_round_rect(track.x, track.y, track.w, track.h, r, COL_SURFACE_RECESS);
        canvas.stroke_round_rect(
            track.x,
            track.y,
            track.w,
            track.h,
            r,
            s(1.0).max(1.0),
            COL_SURFACE_RECESS_BORDER,
        );
    }

    // Row labels
    canvas.draw_text_line(
        "麦克风",
        layout.mic_label_box.x,
        layout.mic_label_box.y,
        layout.mic_label_box.w,
        layout.mic_label_box.h,
        s(12.5),
        false,
        COL_TEXT_SECONDARY,
        TextAlign::Left,
    );
    canvas.draw_text_line(
        "停后删录音",
        layout.clean_label_box.x,
        layout.clean_label_box.y,
        layout.clean_label_box.w,
        layout.clean_label_box.h,
        s(12.5),
        false,
        COL_TEXT_SECONDARY,
        TextAlign::Left,
    );

    // Current default recording device recessed frosted card
    let card = layout.device_card_box;
    let card_r = s(8.0);
    canvas.fill_round_rect(card.x, card.y, card.w, card.h, card_r, COL_SURFACE_CARD);
    canvas.stroke_round_rect(
        card.x,
        card.y,
        card.w,
        card.h,
        card_r,
        s(1.0).max(1.0),
        COL_SURFACE_CARD_BORDER,
    );
    let dev_pad_x = s(11.0);
    canvas.draw_text_line(
        "当前默认录音设备",
        card.x + dev_pad_x,
        layout.device_caption_y,
        card.w - dev_pad_x * 2.0,
        s(14.0),
        s(10.5),
        false,
        COL_TEXT_MUTED,
        TextAlign::Left,
    );
    canvas.draw_wrapped_lines(
        &layout.device_lines,
        card.x + dev_pad_x,
        layout.device_text_y,
        card.w - dev_pad_x * 2.0,
        layout.device_line_h,
        s(12.5),
        false,
        COL_TEXT_PRIMARY,
    );

    // Segments & footer buttons
    let inset = s(2.5);
    for (idx, item) in layout.items.iter().enumerate().skip(1) {
        let is_hover = item.enabled && hover == idx as i32;
        let is_down = is_hover && pressed == idx as i32;
        if is_segment(item.name) {
            let bx = item.rect.x + inset;
            let by = item.rect.y + inset;
            let bw = item.rect.w - inset * 2.0;
            let bh = item.rect.h - inset * 2.0;
            let r = s(6.0);
            let on = segment_active(item.name, model);
            if on {
                canvas.fill_round_rect_vgrad(bx, by, bw, bh, r, COL_SEG_ACTIVE_TOP, COL_SEG_ACTIVE_BOT);
                canvas.stroke_round_rect(bx, by, bw, bh, r, s(1.0).max(1.0), COL_SEG_ACTIVE_BORDER);
            } else if is_hover {
                canvas.fill_round_rect(
                    bx,
                    by,
                    bw,
                    bh,
                    r,
                    if is_down { argb(18, 255, 255, 255) } else { argb(26, 255, 255, 255) },
                );
            }
            let label = match item.name {
                "mic_bean" => "录音豆",
                "mic_system" => "系统麦克风",
                "clean_on" => "开",
                "clean_off" => "关",
                _ => "",
            };
            let color = if !item.enabled {
                COL_TEXT_DISABLED
            } else if on {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_SECONDARY
            };
            canvas.draw_text_line(label, bx, by, bw, bh, s(12.0), on, color, TextAlign::Center);
        } else {
            // Footer buttons
            if is_hover {
                canvas.fill_round_rect(
                    item.rect.x,
                    item.rect.y,
                    item.rect.w,
                    item.rect.h,
                    s(6.0),
                    if is_down { COL_BTN_GLASS_PRESS } else { COL_BTN_GLASS },
                );
            }
            let label = match item.name {
                "recordings" => "整理录音",
                "settings" => "声音设置",
                "exit" => "退出",
                _ => "",
            };
            let color = if is_hover {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_SECONDARY
            };
            canvas.draw_text_line(
                label,
                item.rect.x,
                item.rect.y,
                item.rect.w,
                item.rect.h,
                s(12.0),
                false,
                color,
                TextAlign::Center,
            );
        }
    }

    // Hairline glass divider above footer
    canvas.draw_line(
        pad,
        layout.divider_y,
        layout.width as f32 - pad,
        layout.divider_y,
        s(1.0).max(1.0),
        COL_DIVIDER,
    );
}

// ============================================================================
// Control Panel Window
// ============================================================================

struct PanelState {
    owner: Option<Arc<Mutex<TrayHandle>>>,
    model: PanelModel,
    layout: PanelLayout,
    cmd: String,
    can_dismiss: bool,
    preview_only: bool,
    anchor: Option<RECT>,
    x: i32,
    edge: i32,
    grow_up: bool,
    rounded: bool,
    hover: i32,
    pressed: i32,
    tracking_leave: bool,
    tick_count: u32,
}

static PANEL_STATE: Mutex<Option<PanelState>> = Mutex::new(None);
static PANEL_HWND: Mutex<isize> = Mutex::new(0);
static PANEL_HOOK: Mutex<isize> = Mutex::new(0);
static TOAST_HWND: Mutex<isize> = Mutex::new(0);
static REC_STATE: Mutex<Option<RecState>> = Mutex::new(None);
static REC_HWND: Mutex<isize> = Mutex::new(0);
static PREVIEW_RESULT: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

pub struct PanelWindow {
    pub hwnd: HWND,
}

impl PanelWindow {
    pub fn show(owner: Arc<Mutex<TrayHandle>>, tray: HWND, icon: Option<RECT>) -> String {
        register(PANEL_CLASS, Some(panel_proc));
        let model = owner.lock().unwrap().panel_model();
        let (cx, cy) = anchor_center(icon);
        let (work, dpi) = monitor_at(cx, cy);
        let layout = compute_panel_layout(&model, dpi);
        let margin = scale_i(12.0, dpi);
        let x = (cx - layout.width / 2).clamp(work.left + margin, work.right - layout.width - margin);
        let grow_up = cy >= (work.top + work.bottom) / 2;
        let (edge, y) = if grow_up {
            let e = icon.map(|r| r.top).unwrap_or(cy).min(work.bottom) - margin;
            (e, (e - layout.height).max(work.top + margin))
        } else {
            let e = icon.map(|r| r.bottom).unwrap_or(cy).max(work.top) + margin;
            (e, e)
        };

        PANEL_STATE.lock().unwrap().replace(PanelState {
            owner: Some(owner),
            model,
            layout: layout.clone(),
            cmd: String::new(),
            can_dismiss: false,
            preview_only: false,
            anchor: icon,
            x,
            edge,
            grow_up,
            rounded: true,
            hover: -1,
            pressed: -1,
            tracking_leave: false,
            tick_count: 0,
        });

        let class_name = wide(PANEL_CLASS);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP,
                x,
                y,
                layout.width,
                layout.height,
                tray,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            *PANEL_HWND.lock().unwrap() = hwnd.0 as isize;
            let report = apply_glass(hwnd);
            if let Some(st) = PANEL_STATE.lock().unwrap().as_mut() {
                st.rounded = report.rounded;
            }
            crate::win::tray::log_line(&format!(
                "panel glass backdrop={} frame={} rounded={} dpi={}",
                report.system_backdrop, report.frame_extended, report.rounded, dpi
            ));
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            install_panel_hook();
            let _ = SetTimer(hwnd, TIMER_PANEL_TICK, 500, None);
            let _ = PostMessageW(hwnd, WM_ENABLE_DISMISS, WPARAM(0), LPARAM(0));

            let mut msg = MSG::default();
            while IsWindow(hwnd).as_bool() {
                let result = GetMessageW(&mut msg, None, 0, 0);
                if result.0 == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                if result.0 == -1 {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            remove_panel_hook();
            *PANEL_HWND.lock().unwrap() = 0;
            let cmd = PANEL_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|state| state.cmd.clone())
                .unwrap_or_default();
            PANEL_STATE.lock().unwrap().take();
            cmd
        }
    }
}

fn anchor_center(icon: Option<RECT>) -> (i32, i32) {
    if let Some(rect) = icon {
        ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)
    } else {
        unsafe {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            (cursor.x, cursor.y)
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn mouse_xy(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
    (x, y)
}

fn register(
    name: &str,
    proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
) {
    let class_name = wide(name);
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or(HCURSOR::default()),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&class);
    }
}

fn panel_item_at(layout: &PanelLayout, x: f32, y: f32) -> i32 {
    for (idx, item) in layout.items.iter().enumerate() {
        if item.rect.contains(x, y) {
            return idx as i32;
        }
    }
    -1
}

fn paint_panel_to_hdc(hwnd: HWND) {
    let snapshot = PANEL_STATE.lock().unwrap().as_ref().map(|st| {
        (
            st.model.clone(),
            st.layout.clone(),
            st.hover,
            st.pressed,
            st.rounded,
        )
    });
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if let Some((model, layout, hover, pressed, rounded)) = snapshot {
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            let w = (client.right - client.left).max(layout.width);
            let h = (client.bottom - client.top).max(layout.height);
            if let Some(mut canvas) = GlassCanvas::new(w, h) {
                draw_panel_canvas(&mut canvas, &layout, &model, hover, pressed, rounded);
                canvas.present(hdc);
            }
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

fn sync_panel_model(hwnd: HWND, poll_mics: bool) {
    let mut need_redraw = false;
    let mut resize_to: Option<(i32, i32, i32, i32)> = None;
    {
        let mut guard = PANEL_STATE.lock().unwrap();
        if let Some(panel) = guard.as_mut() {
            if let Some(owner) = panel.owner.as_ref() {
                let next = if poll_mics {
                    owner.lock().unwrap().panel_model()
                } else {
                    owner.lock().unwrap().panel_model_cached()
                };
                if next != panel.model {
                    panel.model = next;
                    let new_layout = compute_panel_layout(&panel.model, panel.layout.dpi);
                    if new_layout.height != panel.layout.height || new_layout.width != panel.layout.width {
                        let new_y = if panel.grow_up {
                            panel.edge - new_layout.height
                        } else {
                            panel.edge
                        };
                        resize_to = Some((panel.x, new_y, new_layout.width, new_layout.height));
                    }
                    panel.layout = new_layout;
                    need_redraw = true;
                }
            }
        }
    }
    unsafe {
        if let Some((x, y, w, h)) = resize_to {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        if need_redraw {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn activate_panel_item(hwnd: HWND, index: i32) {
    if index < 0 {
        return;
    }
    let action: Option<(&'static str, Option<Arc<Mutex<TrayHandle>>>)> = {
        let guard = PANEL_STATE.lock().unwrap();
        guard.as_ref().and_then(|panel| {
            let item = panel.layout.items.get(index as usize)?;
            if !item.enabled {
                return None;
            }
            Some((item.name, panel.owner.clone()))
        })
    };
    let Some((name, owner)) = action else {
        return;
    };
    match name {
        "primary" => {
            if let Some(owner) = owner {
                let mut guard = owner.lock().unwrap();
                if guard.state == "idle" {
                    guard.start();
                } else {
                    guard.stop();
                }
            }
            sync_panel_model(hwnd, true);
        }
        "mic_bean" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().switch_mic("bean");
            }
            sync_panel_model(hwnd, true);
        }
        "mic_system" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().switch_mic("system");
            }
            sync_panel_model(hwnd, true);
        }
        "clean_on" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().set_auto_clean(true);
            }
            sync_panel_model(hwnd, false);
        }
        "clean_off" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().set_auto_clean(false);
            }
            sync_panel_model(hwnd, false);
        }
        "recordings" | "settings" | "exit" => {
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                if panel.preview_only {
                    return;
                }
                panel.cmd = name.to_string();
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn panel_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_PAINT => {
            paint_panel_to_hdc(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_xy(lparam);
            let mut changed = false;
            let mut start_track = false;
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                let idx = panel_item_at(&panel.layout, x, y);
                if idx != panel.hover {
                    panel.hover = idx;
                    changed = true;
                }
                if !panel.tracking_leave {
                    panel.tracking_leave = true;
                    start_track = true;
                }
            }
            if start_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                panel.tracking_leave = false;
                panel.hover = -1;
                panel.pressed = -1;
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_xy(lparam);
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                let idx = panel_item_at(&panel.layout, x, y);
                panel.pressed = idx;
                panel.hover = idx;
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_xy(lparam);
            let hit = {
                let mut guard = PANEL_STATE.lock().unwrap();
                if let Some(panel) = guard.as_mut() {
                    let idx = panel_item_at(&panel.layout, x, y);
                    let was = panel.pressed;
                    panel.pressed = -1;
                    if idx >= 0 && idx == was {
                        Some(idx)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            let _ = InvalidateRect(hwnd, None, false);
            if let Some(idx) = hit {
                activate_panel_item(hwnd, idx);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u32;
            if key == 0x1B {
                close_panel();
                return LRESULT(0);
            }
            if matches!(key, 0x26 | 0x28 | 0x09) {
                // VK_UP, VK_DOWN, VK_TAB
                let step: isize = if key == 0x26 { -1 } else { 1 };
                if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                    let enabled: Vec<i32> = panel
                        .layout
                        .items
                        .iter()
                        .enumerate()
                        .filter(|(_, item)| item.enabled)
                        .map(|(i, _)| i as i32)
                        .collect();
                    if !enabled.is_empty() {
                        panel.hover = if let Some(pos) = enabled.iter().position(|&i| i == panel.hover) {
                            let next = (pos as isize + step).rem_euclid(enabled.len() as isize) as usize;
                            enabled[next]
                        } else if step > 0 {
                            enabled[0]
                        } else {
                            *enabled.last().unwrap()
                        };
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            if matches!(key, 0x0D | 0x20) {
                let idx = PANEL_STATE.lock().unwrap().as_ref().map(|p| p.hover).unwrap_or(-1);
                if idx >= 0 {
                    activate_panel_item(hwnd, idx);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            // Poll default recording device every 1000ms (2 ticks); refresh elapsed every 500ms.
            let poll_mics = {
                let mut guard = PANEL_STATE.lock().unwrap();
                if let Some(panel) = guard.as_mut() {
                    panel.tick_count = panel.tick_count.wrapping_add(1);
                    panel.tick_count % 2 == 0
                } else {
                    false
                }
            };
            sync_panel_model(hwnd, poll_mics);
            LRESULT(0)
        }
        WM_PANEL_REFRESH => {
            sync_panel_model(hwnd, true);
            LRESULT(0)
        }
        WM_ENABLE_DISMISS => {
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                panel.can_dismiss = true;
            }
            LRESULT(0)
        }
        WM_CLICKED_OUTSIDE => {
            if panel_can_dismiss() {
                crate::win::tray::ignore_tray_clicks();
                close_panel();
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let preview_only = PANEL_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.preview_only)
                .unwrap_or(false);
            if !preview_only && (wparam.0 as u32 & 0xFFFF) == WA_INACTIVE && panel_can_dismiss() {
                close_panel();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_PANEL_TICK);
            remove_panel_hook();
            *PANEL_HWND.lock().unwrap() = 0;
            let tray_class = wide(crate::tray_instance::WINDOW_CLASS);
            if let Ok(tray) = windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                PCWSTR(tray_class.as_ptr()),
                None,
            ) {
                let _ = PostMessageW(
                    tray,
                    windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn panel_hwnd() -> Option<HWND> {
    let hwnd = *PANEL_HWND.lock().unwrap();
    if hwnd != 0 && unsafe { IsWindow(HWND(hwnd as *mut _)).as_bool() } {
        Some(HWND(hwnd as *mut _))
    } else {
        None
    }
}

pub fn panel_open() -> bool {
    panel_hwnd().is_some()
}

pub fn panel_can_dismiss() -> bool {
    PANEL_STATE
        .lock()
        .unwrap()
        .as_ref()
        .map(|panel| panel.can_dismiss)
        .unwrap_or(false)
}

pub fn close_panel() {
    let hwnd = *PANEL_HWND.lock().unwrap();
    if hwnd != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(hwnd as *mut _));
        }
    }
}

pub fn raise_panel() {
    let hwnd = *PANEL_HWND.lock().unwrap();
    if hwnd == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(hwnd as *mut _);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn refresh_panel() {
    let hwnd = *PANEL_HWND.lock().unwrap();
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(HWND(hwnd as *mut _), WM_PANEL_REFRESH, WPARAM(0), LPARAM(0));
    }
}

fn install_panel_hook() {
    unsafe {
        if *PANEL_HOOK.lock().unwrap() != 0 {
            return;
        }
        if let Ok(hook) = SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(panel_mouse_hook),
            GetModuleHandleW(None).unwrap_or_default(),
            0,
        ) {
            *PANEL_HOOK.lock().unwrap() = hook.0 as isize;
        }
    }
}

fn remove_panel_hook() {
    let hook = *PANEL_HOOK.lock().unwrap();
    if hook == 0 {
        return;
    }
    unsafe {
        let _ = UnhookWindowsHookEx(HHOOK(hook as *mut _));
    }
    *PANEL_HOOK.lock().unwrap() = 0;
}

unsafe extern "system" fn panel_mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0
        && matches!(
            wparam.0 as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN
        )
        && panel_can_dismiss()
    {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let hwnd_value = *PANEL_HWND.lock().unwrap();
        if hwnd_value != 0 {
            let hwnd = HWND(hwnd_value as *mut _);
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            let anchor = PANEL_STATE.lock().unwrap().as_ref().and_then(|panel| panel.anchor);
            let inside = |area: RECT| {
                info.pt.x >= area.left
                    && info.pt.x < area.right
                    && info.pt.y >= area.top
                    && info.pt.y < area.bottom
            };
            if !inside(rect) && !anchor.map(inside).unwrap_or(false) {
                let _ = PostMessageW(hwnd, WM_CLICKED_OUTSIDE, WPARAM(0), LPARAM(0));
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

// ============================================================================
// Frameless Dark Frosted Glass Recordings Window (Option A)
// ============================================================================

struct RecState {
    owner: Option<Arc<Mutex<TrayHandle>>>,
    rows: Vec<RecordingRow>,
    status: String,
    summary: String,
    checked: HashSet<u32>,
    bridging: bool,
    busy: bool,
    listed: bool,
    preview: Option<PreviewSnapshot>,
    scroll: usize,
    dpi: u32,
    rounded: bool,
    hover_item: i32,
    pressed_item: i32,
    hover_row: i32,
    hover_play: i32,
    down_row_zone: &'static str,
    down_row_index: i32,
    tracking_leave: bool,
}

#[derive(Clone)]
struct RecLayout {
    width: i32,
    height: i32,
    dpi: u32,
    pad: f32,
    header_h: f32,
    summary_y: f32,
    list_box: BoxF,
    row_h: f32,
    visible: usize,
    preview_box: BoxF,
    items: Vec<HitItem>,
    plays: Vec<(usize, BoxF, bool)>,
}

fn compute_rec_layout(state: &RecState) -> RecLayout {
    let dpi = state.dpi;
    let s = |v: f32| scale(v, dpi);
    let width = scale_i(REC_DIP_W, dpi);
    let height = scale_i(REC_DIP_H, dpi);
    let pad = s(16.0);
    let right = width as f32 - pad;
    let header_h = s(46.0);

    let preview = state.preview.as_ref().filter(|p| p.active);
    let idle = can_manage(state.bridging, state.busy, preview.is_some());

    let mut items = Vec::with_capacity(10);

    // Custom frameless window controls (top-right): Refresh pill, Minimize (—), Close (×)
    let win_btn_s = s(28.0);
    let btn_y = s(11.0);
    let close_x = right - win_btn_s;
    let min_x = close_x - s(6.0) - win_btn_s;
    let refresh_w = s(58.0);
    let refresh_x = min_x - s(8.0) - refresh_w;

    items.push(HitItem {
        name: "close",
        rect: BoxF {
            x: close_x,
            y: btn_y,
            w: win_btn_s,
            h: win_btn_s,
        },
        enabled: true,
    });
    items.push(HitItem {
        name: "minimize",
        rect: BoxF {
            x: min_x,
            y: btn_y,
            w: win_btn_s,
            h: win_btn_s,
        },
        enabled: true,
    });
    items.push(HitItem {
        name: "refresh",
        rect: BoxF {
            x: refresh_x,
            y: btn_y,
            w: refresh_w,
            h: win_btn_s,
        },
        enabled: idle,
    });

    // Bottom buttons: Delete All + Toolbar row
    let bottom = height as f32 - pad;
    let clean_h = s(34.0);
    let tool_h = s(30.0);
    let clean_y = bottom - clean_h;
    let tools_y = clean_y - s(10.0) - tool_h;

    let selectable_count = state.rows.iter().filter(|r| !r.open).count();
    let has_mic = state.rows.iter().any(|r| !r.open && r.mic);

    let sel_all_w = s(52.0);
    let sel_mic_w = s(104.0);
    let del_sel_w = s(112.0);
    items.push(HitItem {
        name: "select_all",
        rect: BoxF {
            x: pad,
            y: tools_y,
            w: sel_all_w,
            h: tool_h,
        },
        enabled: idle && selectable_count > 0,
    });
    items.push(HitItem {
        name: "select_mic",
        rect: BoxF {
            x: pad + sel_all_w + s(8.0),
            y: tools_y,
            w: sel_mic_w,
            h: tool_h,
        },
        enabled: idle && has_mic,
    });
    items.push(HitItem {
        name: "delete",
        rect: BoxF {
            x: right - del_sel_w,
            y: tools_y,
            w: del_sel_w,
            h: tool_h,
        },
        enabled: idle && !state.checked.is_empty(),
    });
    items.push(HitItem {
        name: "delete_all",
        rect: BoxF {
            x: pad,
            y: clean_y,
            w: right - pad,
            h: clean_h,
        },
        enabled: idle && selectable_count > 0,
    });

    // Preview deck or hint strip
        let mut buf_h = s(54.0);
        if preview.is_some() {
            buf_h = s(100.0);
        }
        let band_h = buf_h;
    let band_y = tools_y - s(10.0) - band_h;
    let preview_box = BoxF {
        x: pad,
        y: band_y,
        w: right - pad,
        h: band_h,
    };

    if preview.is_some() {
        let bw = s(68.0);
        let bh = s(28.0);
        let by = band_y + band_h - bh - s(8.0);
        let bx = pad + s(10.0);
        items.push(HitItem {
            name: "pause",
            rect: BoxF {
                x: bx,
                y: by,
                w: bw,
                h: bh,
            },
            enabled: true,
        });
        items.push(HitItem {
            name: "stop_preview",
            rect: BoxF {
                x: bx + bw + s(8.0),
                y: by,
                w: bw,
                h: bh,
            },
            enabled: true,
        });
    }

    let summary_y = header_h + s(2.0);
    let list_top = summary_y + s(24.0);
    let list_bottom = band_y - s(10.0);
    let list_box = BoxF {
        x: pad,
        y: list_top,
        w: right - pad,
        h: (list_bottom - list_top).max(s(80.0)),
    };
    let row_h = s(36.0);
    let visible = (((list_box.h - s(8.0)) / row_h).floor() as usize).clamp(1, VISIBLE_ROWS + 2);

    let mut plays = Vec::new();
    if preview.is_none() {
        let y0 = list_box.y + s(4.0);
        for (offset, row) in state.rows.iter().skip(state.scroll).take(visible).enumerate() {
            if row.open {
                continue;
            }
            let ry = y0 + offset as f32 * row_h;
            let play_w = s(44.0);
            let play_h = s(22.0);
            let mut play_right = list_box.x + list_box.w - s(12.0);
            if state.rows.len() > visible {
                play_right -= s(6.0);
            }
            if row.mic {
                play_right -= s(48.0) + s(6.0);
            }
            let rect = BoxF {
                x: play_right - play_w,
                y: ry + (row_h - play_h) * 0.5,
                w: play_w,
                h: play_h,
            };
            plays.push((state.scroll + offset, rect, idle));
        }
    }

    RecLayout {
        width,
        height,
        dpi,
        pad,
        header_h,
        summary_y,
        list_box,
        row_h,
        visible,
        preview_box,
        items,
        plays,
    }
}

fn rec_item_at(layout: &RecLayout, x: f32, y: f32) -> i32 {
    for (idx, item) in layout.items.iter().enumerate() {
        if item.rect.contains(x, y) {
            return idx as i32;
        }
    }
    -1
}

fn rec_row_at(layout: &RecLayout, scroll: usize, x: f32, y: f32) -> i32 {
    let s = |v: f32| scale(v, layout.dpi);
    let top = layout.list_box.y + s(4.0);
    if x < layout.list_box.x
        || x >= layout.list_box.x + layout.list_box.w
        || y < top
        || y >= layout.list_box.y + layout.list_box.h - s(4.0)
    {
        return -1;
    }
    let rel = ((y - top) / layout.row_h) as usize;
    if rel >= layout.visible {
        return -1;
    }
    (scroll + rel) as i32
}

fn rec_hit_row(layout: &RecLayout, scroll: usize, x: f32, y: f32) -> (&'static str, i32) {
    let idx = rec_row_at(layout, scroll, x, y);
    if idx < 0 {
        return ("none", -1);
    }
    for (play_idx, rect, _) in &layout.plays {
        if *play_idx == idx as usize && rect.contains(x, y) {
            return ("play", idx);
        }
    }
    let cb_right = layout.list_box.x + scale(40.0, layout.dpi);
    if x < cb_right {
        ("checkbox", idx)
    } else {
        ("body", idx)
    }
}

fn draw_recordings_canvas(canvas: &mut GlassCanvas, state: &RecState, layout: &RecLayout) {
    let dpi = layout.dpi;
    let s = |v: f32| scale(v, dpi);
    let pad = layout.pad;
    let preview = state.preview.as_ref().filter(|p| p.active);
    let paused = preview.map(|p| p.paused || p.phase == "paused").unwrap_or(false);
    let idle = can_manage(state.bridging, state.busy, preview.is_some());

    canvas.paint_glass_shell(dpi, state.rounded);

    // Frameless custom header bar (draggable)
    canvas.draw_bean_badge(pad, s(11.0), s(24.0), if state.bridging { "run" } else { "idle" });
    canvas.draw_text_line(
        "豆里的录音",
        pad + s(32.0),
        s(10.0),
        s(120.0),
        s(26.0),
        s(15.5),
        true,
        COL_TEXT_PRIMARY,
        TextAlign::Left,
    );

    // Subtle header hairline
    canvas.draw_line(
        pad,
        layout.header_h,
        layout.width as f32 - pad,
        layout.header_h,
        s(1.0).max(1.0),
        argb(20, 255, 255, 255),
    );

    // Summary status line
    let summary_color = if state.bridging {
        rgb_argb(245, tone_rgb("connect"))
    } else {
        COL_TEXT_SECONDARY
    };
    canvas.draw_text_line(
        &state.summary,
        pad,
        layout.summary_y,
        layout.width as f32 - pad * 2.0,
        s(20.0),
        s(12.0),
        false,
        summary_color,
        TextAlign::Left,
    );

    // Recessed dark glass list box
    let lb = layout.list_box;
    let lb_r = s(10.0);
    canvas.fill_round_rect(lb.x, lb.y, lb.w, lb.h, lb_r, COL_SURFACE_RECESS);
    canvas.stroke_round_rect(lb.x, lb.y, lb.w, lb.h, lb_r, s(1.0).max(1.0), COL_SURFACE_RECESS_BORDER);

    let shown: Vec<&RecordingRow> = state
        .rows
        .iter()
        .skip(state.scroll)
        .take(layout.visible)
        .collect();

    if shown.is_empty() {
        let empty = if state.listed && !state.busy {
            "豆里没有录音"
        } else if !state.busy {
            "连接录音豆后在这里列出录音"
        } else {
            ""
        };
        canvas.draw_text_line(
            empty,
            lb.x,
            lb.y,
            lb.w,
            lb.h,
            s(12.5),
            false,
            COL_TEXT_MUTED,
            TextAlign::Center,
        );
    } else {
        let y0 = lb.y + s(4.0);
        let cb_size = s(16.0);
        let has_scroll = state.rows.len() > layout.visible;
        let right_edge = lb.x + lb.w - s(if has_scroll { 16.0 } else { 12.0 });

        for (offset, row) in shown.iter().enumerate() {
            let abs_idx = state.scroll + offset;
            let ry = y0 + offset as f32 * layout.row_h;
            let playing = preview.map(|p| p.file_id == row.file_id).unwrap_or(false);
            let hovered = abs_idx as i32 == state.hover_row && !row.open && idle;

            if playing {
                canvas.fill_round_rect(
                    lb.x + s(5.0),
                    ry + s(2.0),
                    lb.w - s(if has_scroll { 15.0 } else { 10.0 }),
                    layout.row_h - s(4.0),
                    s(6.0),
                    rgb_argb(38, COL_ACCENT),
                );
                canvas.fill_round_rect(
                    lb.x + s(6.0),
                    ry + s(8.0),
                    s(3.0),
                    layout.row_h - s(16.0),
                    s(1.5),
                    rgb_argb(255, COL_ACCENT),
                );
            } else if hovered {
                canvas.fill_round_rect(
                    lb.x + s(5.0),
                    ry + s(2.0),
                    lb.w - s(if has_scroll { 15.0 } else { 10.0 }),
                    layout.row_h - s(4.0),
                    s(6.0),
                    argb(22, 255, 255, 255),
                );
            }

            // Checkbox
            let cbx = lb.x + s(14.0);
            let cby = ry + (layout.row_h - cb_size) * 0.5;
            if row.open {
                canvas.fill_round_rect(cbx, cby, cb_size, cb_size, s(4.0), argb(26, 255, 255, 255));
            } else if state.checked.contains(&row.file_id) {
                canvas.fill_round_rect(cbx, cby, cb_size, cb_size, s(4.0), rgb_argb(245, COL_ACCENT));
                canvas.draw_checkmark(cbx, cby, cb_size, argb(255, 255, 255, 255));
            } else {
                canvas.fill_round_rect(cbx, cby, cb_size, cb_size, s(4.0), argb(18, 255, 255, 255));
                canvas.stroke_round_rect(
                    cbx,
                    cby,
                    cb_size,
                    cb_size,
                    s(4.0),
                    s(1.2).max(1.0),
                    argb(110, 200, 210, 230),
                );
            }

            // Timestamp & duration
            let text_x = lb.x + s(40.0);
            let when_w = s(106.0);
            canvas.draw_text_line(
                &row.when,
                text_x,
                ry,
                when_w,
                layout.row_h,
                s(12.5),
                false,
                if row.open { COL_TEXT_MUTED } else { COL_TEXT_PRIMARY },
                TextAlign::Left,
            );
            canvas.draw_text_line(
                &row.length,
                text_x + when_w + s(4.0),
                ry,
                s(76.0),
                layout.row_h,
                s(12.0),
                false,
                COL_TEXT_SECONDARY,
                TextAlign::Left,
            );

            // Play pill button
            if let Some((_, pbox, penabled)) = layout.plays.iter().find(|(i, _, _)| *i == abs_idx) {
                let phover = *penabled && state.hover_play == abs_idx as i32;
                let fill = if !*penabled {
                    COL_BTN_DISABLED
                } else if phover {
                    COL_BTN_GLASS_HOVER
                } else {
                    COL_BTN_GLASS
                };
                canvas.fill_round_rect(pbox.x, pbox.y, pbox.w, pbox.h, s(6.0), fill);
                if *penabled {
                    canvas.stroke_round_rect(
                        pbox.x,
                        pbox.y,
                        pbox.w,
                        pbox.h,
                        s(6.0),
                        s(1.0).max(1.0),
                        COL_BTN_GLASS_BORDER,
                    );
                }
                canvas.draw_text_line(
                    "播放",
                    pbox.x,
                    pbox.y,
                    pbox.w,
                    pbox.h,
                    s(11.0),
                    false,
                    if *penabled { COL_TEXT_PRIMARY } else { COL_TEXT_DISABLED },
                    TextAlign::Center,
                );
            }

            // Status tags (麦克风 / 正在录)
            if row.mic || row.open {
                let tag_w = s(if row.mic { 46.0 } else { 48.0 });
                let tag_h = s(20.0);
                let tag_x = right_edge - tag_w;
                let tag_y = ry + (layout.row_h - tag_h) * 0.5;
                let (bg, border, text_col, label) = if row.mic {
                    (
                        rgb_argb(66, tone_rgb("run")),
                        rgb_argb(148, tone_rgb("run")),
                        argb(255, 166, 244, 194),
                        "麦克风",
                    )
                } else {
                    (
                        rgb_argb(72, tone_rgb("connect")),
                        rgb_argb(156, tone_rgb("connect")),
                        argb(255, 255, 224, 152),
                        "正在录",
                    )
                };
                canvas.fill_round_rect(tag_x, tag_y, tag_w, tag_h, tag_h * 0.5, bg);
                canvas.stroke_round_rect(tag_x, tag_y, tag_w, tag_h, tag_h * 0.5, s(1.0).max(1.0), border);
                canvas.draw_text_line(label, tag_x, tag_y, tag_w, tag_h, s(10.5), true, text_col, TextAlign::Center);
            }
        }

        // Slim frosted scrollbar thumb
        if has_scroll {
            let track_h = lb.h - s(12.0);
            let thumb_h = (track_h * layout.visible as f32 / state.rows.len() as f32).max(s(24.0));
            let span = (state.rows.len() - layout.visible).max(1) as f32;
            let thumb_y = lb.y + s(6.0) + (track_h - thumb_h) * state.scroll as f32 / span;
            canvas.fill_round_rect(
                lb.x + lb.w - s(7.0),
                thumb_y,
                s(3.5),
                thumb_h,
                s(1.75),
                argb(96, 210, 220, 240),
            );
        }
    }

    // Preview deck or hint strip
    let pb = layout.preview_box;
    if let Some(snap) = preview {
        canvas.fill_round_rect(pb.x, pb.y, pb.w, pb.h, s(10.0), COL_SURFACE_CARD);
        canvas.stroke_round_rect(pb.x, pb.y, pb.w, pb.h, s(10.0), s(1.0).max(1.0), COL_SURFACE_CARD_BORDER);

        let bar_x = pb.x + s(10.0);
        let bar_y = pb.y + s(10.0);
        let bar_w = pb.w - s(20.0);
        let bar_h = s(6.0);
        canvas.fill_round_rect(bar_x, bar_y, bar_w, bar_h, bar_h * 0.5, argb(40, 255, 255, 255));
        let fill_w = (bar_w * snap.transfer.clamp(0.0, 1.0) as f32).round();
        if fill_w > 0.0 {
            canvas.fill_round_rect(
                bar_x,
                bar_y,
                fill_w.max(bar_h),
                bar_h,
                bar_h * 0.5,
                rgb_argb(245, COL_ACCENT),
            );
        }
        if snap.duration_ms > 0 {
            let frac = (snap.played_ms as f32 / snap.duration_ms as f32).clamp(0.0, 1.0);
            let mark_x = bar_x + (bar_w - s(2.5)) * frac;
            canvas.fill_round_rect(
                mark_x,
                bar_y - s(1.5),
                s(2.5),
                bar_h + s(3.0),
                s(1.25),
                argb(255, 255, 255, 255),
            );
        }
        canvas.draw_text_line(
            &preview_status(snap),
            bar_x,
            bar_y + bar_h + s(6.0),
            bar_w,
            s(17.0),
            s(12.0),
            false,
            COL_TEXT_PRIMARY,
            TextAlign::Left,
        );
        canvas.draw_text_line(
            preview_pace(),
            bar_x,
            bar_y + bar_h + s(24.0),
            bar_w,
            s(15.0),
            s(10.5),
            false,
            COL_TEXT_MUTED,
            TextAlign::Left,
        );
    } else {
        let note = if state.status.is_empty() {
            preview_hint().to_string()
        } else {
            state.status.clone()
        };
        let note_col = if state.status.is_empty() {
            COL_TEXT_MUTED
        } else {
            COL_TEXT_SECONDARY
        };
        let lines = canvas.wrap_lines(&note, s(11.5), false, pb.w);
        let max_lines = lines.into_iter().take(3).collect::<Vec<_>>();
        canvas.draw_wrapped_lines(&max_lines, pb.x, pb.y + s(3.0), pb.w, s(16.5), s(11.5), false, note_col);
    }

    // All buttons in layout.items
    for (idx, item) in layout.items.iter().enumerate() {
        let active = item.enabled && state.hover_item == idx as i32;
        let down = active && state.pressed_item == idx as i32;
        let r = s(8.0);
        match item.name {
            "close" => {
                if active {
                    let fill = if down {
                        rgb_argb(230, shade_rgb(COL_DANGER, 0.82))
                    } else {
                        rgb_argb(210, COL_DANGER)
                    };
                    canvas.fill_round_rect(item.rect.x, item.rect.y, item.rect.w, item.rect.h, s(7.0), fill);
                }
                let cx = item.rect.x + item.rect.w * 0.5;
                let cy = item.rect.y + item.rect.h * 0.5;
                let d = s(4.5);
                let col = if active { COL_TEXT_PRIMARY } else { COL_TEXT_SECONDARY };
                canvas.draw_line(cx - d, cy - d, cx + d, cy + d, s(1.4).max(1.2), col);
                canvas.draw_line(cx + d, cy - d, cx - d, cy + d, s(1.4).max(1.2), col);
            }
            "minimize" => {
                if active {
                    canvas.fill_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        s(7.0),
                        if down { COL_BTN_GLASS_PRESS } else { COL_BTN_GLASS_HOVER },
                    );
                }
                let cx = item.rect.x + item.rect.w * 0.5;
                let cy = item.rect.y + item.rect.h * 0.5;
                let d = s(5.0);
                let col = if active { COL_TEXT_PRIMARY } else { COL_TEXT_SECONDARY };
                canvas.draw_line(cx - d, cy, cx + d, cy, s(1.4).max(1.2), col);
            }
            "delete_all" => {
                if item.enabled {
                    let (top, bot) = if down {
                        (rgb_argb(220, shade_rgb(COL_DANGER, 0.82)), rgb_argb(230, shade_rgb(COL_DANGER, 0.72)))
                    } else if active {
                        (rgb_argb(235, shade_rgb(COL_DANGER, 1.08)), rgb_argb(235, shade_rgb(COL_DANGER, 0.90)))
                    } else {
                        (rgb_argb(206, COL_DANGER), rgb_argb(216, shade_rgb(COL_DANGER, 0.84)))
                    };
                    canvas.fill_round_rect_vgrad(item.rect.x, item.rect.y, item.rect.w, item.rect.h, r, top, bot);
                    canvas.stroke_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        s(1.0).max(1.0),
                        argb(66, 255, 255, 255),
                    );
                } else {
                    canvas.fill_round_rect(item.rect.x, item.rect.y, item.rect.w, item.rect.h, r, COL_BTN_DISABLED);
                }
                canvas.draw_text_line(
                    "一键清理全部录音",
                    item.rect.x,
                    item.rect.y,
                    item.rect.w,
                    item.rect.h,
                    s(12.5),
                    true,
                    if item.enabled { COL_TEXT_PRIMARY } else { COL_TEXT_DISABLED },
                    TextAlign::Center,
                );
            }
            "delete" | "pause" => {
                if item.enabled {
                    let (top, bot) = if down {
                        (rgb_argb(230, shade_rgb(COL_ACCENT, 0.84)), rgb_argb(236, shade_rgb(COL_ACCENT, 0.74)))
                    } else if active {
                        (rgb_argb(244, shade_rgb(COL_ACCENT, 1.10)), rgb_argb(244, shade_rgb(COL_ACCENT, 0.92)))
                    } else {
                        (rgb_argb(228, COL_ACCENT), rgb_argb(234, shade_rgb(COL_ACCENT, 0.86)))
                    };
                    canvas.fill_round_rect_vgrad(item.rect.x, item.rect.y, item.rect.w, item.rect.h, r, top, bot);
                    canvas.stroke_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        s(1.0).max(1.0),
                        argb(68, 255, 255, 255),
                    );
                } else {
                    canvas.fill_round_rect(item.rect.x, item.rect.y, item.rect.w, item.rect.h, r, COL_BTN_DISABLED);
                }
                let label = if item.name == "pause" {
                    if paused { "继续".to_string() } else { "暂停".to_string() }
                } else if state.checked.is_empty() {
                    "删除所选".to_string()
                } else {
                    format!("删除所选（{}）", state.checked.len())
                };
                canvas.draw_text_line(
                    &label,
                    item.rect.x,
                    item.rect.y,
                    item.rect.w,
                    item.rect.h,
                    s(12.0),
                    item.enabled,
                    if item.enabled { COL_TEXT_PRIMARY } else { COL_TEXT_DISABLED },
                    TextAlign::Center,
                );
            }
            _ => {
                let fill = if !item.enabled {
                    COL_BTN_DISABLED
                } else if down {
                    COL_BTN_GLASS_PRESS
                } else if active {
                    COL_BTN_GLASS_HOVER
                } else {
                    COL_BTN_GLASS
                };
                canvas.fill_round_rect(item.rect.x, item.rect.y, item.rect.w, item.rect.h, r, fill);
                if item.enabled {
                    canvas.stroke_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        s(1.0).max(1.0),
                        COL_BTN_GLASS_BORDER,
                    );
                }
                let label = match item.name {
                    "refresh" => "刷新",
                    "select_all" => "全选",
                    "select_mic" => "选麦克风录的",
                    "stop_preview" => "停止",
                    _ => "",
                };
                canvas.draw_text_line(
                    label,
                    item.rect.x,
                    item.rect.y,
                    item.rect.w,
                    item.rect.h,
                    s(12.0),
                    false,
                    if item.enabled { COL_TEXT_PRIMARY } else { COL_TEXT_DISABLED },
                    TextAlign::Center,
                );
            }
        }
    }
}

fn reload_recordings(state: &mut RecState) {
    if let Some(owner_arc) = state.owner.as_ref() {
        let owner = owner_arc.lock().unwrap();
        state.rows = owner.recording_rows();
        state.status = owner.rec_status.clone();
        state.summary = owner.recording_status();
        state.bridging = owner.state != "idle";
        state.busy = owner.rec_busy;
        state.listed = owner.recordings_listed();
        state.preview = owner.preview_snapshot();
    }
    retain_selectable(&state.rows, &mut state.checked);
    let visible = compute_rec_layout(state).visible;
    state.scroll = crate::recordings_select::clamp_scroll(state.rows.len(), visible, state.scroll as i32);
}

fn paint_recordings_to_hdc(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let guard = REC_STATE.lock().unwrap();
        if let Some(state) = guard.as_ref() {
            let layout = compute_rec_layout(state);
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            let w = (client.right - client.left).max(layout.width);
            let h = (client.bottom - client.top).max(layout.height);
            if let Some(mut canvas) = GlassCanvas::new(w, h) {
                draw_recordings_canvas(&mut canvas, state, &layout);
                canvas.present(hdc);
            }
        }
        drop(guard);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn confirm_delete(hwnd: HWND, text: &str) -> bool {
    let text_w = wide(text);
    unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR(text_w.as_ptr()),
            w!("删除录音"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

pub fn show_recordings(owner: Arc<Mutex<TrayHandle>>) {
    register("KunSoundcoreWorkMicRecordings", Some(recordings_proc));
    unsafe {
        let existing = *REC_HWND.lock().unwrap();
        if existing != 0 && IsWindow(HWND(existing as *mut _)).as_bool() {
            let hwnd = HWND(existing as *mut _);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            let _ = InvalidateRect(hwnd, None, false);
            return;
        }
    }
    let (cx, cy) = anchor_center(None);
    let (work, dpi) = monitor_at(cx, cy);
    let mut state = RecState {
        owner: Some(owner),
        rows: Vec::new(),
        status: String::new(),
        summary: String::new(),
        checked: HashSet::new(),
        bridging: false,
        busy: false,
        listed: false,
        preview: None,
        scroll: 0,
        dpi,
        rounded: true,
        hover_item: -1,
        pressed_item: -1,
        hover_row: -1,
        hover_play: -1,
        down_row_zone: "none",
        down_row_index: -1,
        tracking_leave: false,
    };
    reload_recordings(&mut state);
    let layout = compute_rec_layout(&state);
    REC_STATE.lock().unwrap().replace(state);

    let x = ((work.left + work.right - layout.width) / 2).max(work.left);
    let y = ((work.top + work.bottom - layout.height) / 2).max(work.top);
    let rec_class = wide("KunSoundcoreWorkMicRecordings");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(rec_class.as_ptr()),
            w!("整理录音 · 录音豆麦克风"),
            WS_POPUP | WS_MINIMIZEBOX | WS_VISIBLE,
            x,
            y,
            layout.width,
            layout.height,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        let report = apply_glass(hwnd);
        if let Some(st) = REC_STATE.lock().unwrap().as_mut() {
            st.rounded = report.rounded;
            st.dpi = window_dpi(hwnd);
        }
        crate::win::tray::log_line(&format!(
            "recordings glass backdrop={} frame={} rounded={} dpi={}",
            report.system_backdrop, report.frame_extended, report.rounded, dpi
        ));
        *REC_HWND.lock().unwrap() = hwnd.0 as isize;
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn post_recordings(msg: u32) {
    let hwnd = *REC_HWND.lock().unwrap();
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(HWND(hwnd as *mut _), msg, WPARAM(0), LPARAM(0));
    }
}

pub fn notify_preview_progress() {
    post_recordings(WM_PREVIEW_PROGRESS);
}

pub fn notify_preview_finished(reason: String, detail: String) {
    *PREVIEW_RESULT.lock().unwrap() = (reason, detail);
    post_recordings(WM_PREVIEW_DONE);
}

fn activate_rec_button(hwnd: HWND, name: &str) {
    match name {
        "close" => {
            close_recordings_window(hwnd);
            return;
        }
        "minimize" => {
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            return;
        }
        _ => {}
    }

    let mut prompt: Option<(String, Vec<u32>)> = None;
    {
        let mut guard = REC_STATE.lock().unwrap();
        if let Some(state) = guard.as_mut() {
            reload_recordings(state);
            let idle = can_manage(
                state.bridging,
                state.busy,
                state.preview.as_ref().map(|p| p.active).unwrap_or(false),
            );
            match name {
                "pause" => {
                    if let Some(owner) = state.owner.as_ref() {
                        owner.lock().unwrap().preview_toggle();
                    }
                    reload_recordings(state);
                }
                "stop_preview" => {
                    if let Some(owner) = state.owner.as_ref() {
                        owner.lock().unwrap().preview_cancel();
                    }
                    reload_recordings(state);
                }
                "refresh" if idle => {
                    if let Some(owner) = state.owner.as_ref() {
                        owner.lock().unwrap().refresh_recordings();
                    }
                    reload_recordings(state);
                }
                "select_all" if idle => {
                    state.checked = select_all(&state.rows, &state.checked);
                }
                "select_mic" if idle => {
                    state.checked = select_mic(&state.rows);
                }
                "delete" if idle => {
                    let chosen: Vec<RecordingRow> = selected_rows(&state.rows, &state.checked)
                        .into_iter()
                        .cloned()
                        .collect();
                    let ids = delete_selected_ids(&state.rows, &state.checked);
                    if !ids.is_empty() {
                        prompt = Some((delete_prompt(&chosen, false), ids));
                    }
                }
                "delete_all" if idle => {
                    let rows: Vec<RecordingRow> =
                        state.rows.iter().filter(|r| !r.open).cloned().collect();
                    let ids = delete_all_ids(&state.rows);
                    if !ids.is_empty() {
                        prompt = Some((delete_prompt(&rows, true), ids));
                    }
                }
                _ => {}
            }
        }
    }

    if let Some((text, ids)) = prompt {
        if confirm_delete(hwnd, &text) {
            let mut guard = REC_STATE.lock().unwrap();
            if let Some(state) = guard.as_mut() {
                if let Some(owner) = state.owner.as_ref() {
                    owner.lock().unwrap().delete_recordings(ids);
                }
                state.checked.clear();
                reload_recordings(state);
            }
        }
    }
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe extern "system" fn recordings_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_recordings_to_hdc(hwnd);
            LRESULT(0)
        }
        WM_PREVIEW_PROGRESS => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_PREVIEW_DONE => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                let (reason, detail) = PREVIEW_RESULT.lock().unwrap().clone();
                if !reason.is_empty() {
                    if let Some(owner) = state.owner.as_ref() {
                        owner.lock().unwrap().rec_status = preview_outcome_text(&reason, &detail);
                    }
                }
                reload_recordings(state);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_RECORDINGS_CHANGED => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_xy(lparam);
            let mut changed = false;
            let mut start_track = false;
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                let layout = compute_rec_layout(state);
                let item = rec_item_at(&layout, x, y);
                let (zone, row) = rec_hit_row(&layout, state.scroll, x, y);
                let play = if zone == "play" { row } else { -1 };
                if item != state.hover_item || row != state.hover_row || play != state.hover_play {
                    state.hover_item = item;
                    state.hover_row = row;
                    state.hover_play = play;
                    changed = true;
                }
                if !state.tracking_leave {
                    state.tracking_leave = true;
                    start_track = true;
                }
            }
            if start_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                state.tracking_leave = false;
                state.hover_item = -1;
                state.pressed_item = -1;
                state.hover_row = -1;
                state.hover_play = -1;
                state.down_row_zone = "none";
                state.down_row_index = -1;
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_xy(lparam);
            let mut drag_window = false;
            {
                let mut guard = REC_STATE.lock().unwrap();
                if let Some(state) = guard.as_mut() {
                    let layout = compute_rec_layout(state);
                    let item = rec_item_at(&layout, x, y);
                    if item < 0 && y < layout.header_h {
                        drag_window = true;
                    } else {
                        state.pressed_item = item;
                        let (zone, row) = rec_hit_row(&layout, state.scroll, x, y);
                        state.down_row_zone = zone;
                        state.down_row_index = row;
                        let idle = can_manage(
                            state.bridging,
                            state.busy,
                            state.preview.as_ref().map(|p| p.active).unwrap_or(false),
                        );
                        if item < 0 && idle && zone == "checkbox" && row >= 0 {
                            if let Some(r) = state.rows.get(row as usize).cloned() {
                                toggle_checked(&mut state.checked, &r);
                            }
                        }
                    }
                }
            }
            if drag_window {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            } else {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_xy(lparam);
            let mut btn_action: Option<&'static str> = None;
            let mut play_row: Option<(u32, u32)> = None;
            {
                let mut guard = REC_STATE.lock().unwrap();
                if let Some(state) = guard.as_mut() {
                    let layout = compute_rec_layout(state);
                    let item = rec_item_at(&layout, x, y);
                    let (zone, row) = rec_hit_row(&layout, state.scroll, x, y);
                    let was_item = state.pressed_item;
                    let down_zone = state.down_row_zone;
                    let down_idx = state.down_row_index;
                    state.pressed_item = -1;
                    state.down_row_zone = "none";
                    state.down_row_index = -1;

                    if item >= 0 && item == was_item {
                        if let Some(hit) = layout.items.get(item as usize) {
                            if hit.enabled {
                                btn_action = Some(hit.name);
                            }
                        }
                    } else if matches!(down_zone, "play" | "body")
                        && zone == down_zone
                        && row == down_idx
                        && row >= 0
                    {
                        let idle = can_manage(
                            state.bridging,
                            state.busy,
                            state.preview.as_ref().map(|p| p.active).unwrap_or(false),
                        );
                        if idle {
                            if let Some(r) = state.rows.get(row as usize) {
                                if !r.open {
                                    play_row = Some((r.file_id, r.duration_ms));
                                }
                            }
                        }
                    }
                }
            }

            if let Some(name) = btn_action {
                activate_rec_button(hwnd, name);
            } else if let Some((file_id, duration_ms)) = play_row {
                if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                    if let Some(owner) = state.owner.as_ref() {
                        owner.lock().unwrap().preview(file_id, duration_ms);
                    }
                    reload_recordings(state);
                }
                let _ = InvalidateRect(hwnd, None, false);
            } else {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                let visible = compute_rec_layout(state).visible;
                state.scroll = scroll_by(state.rows.len(), visible, state.scroll, wheel_rows(delta));
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u32;
            if key == 0x1B {
                close_recordings_window(hwnd);
                return LRESULT(0);
            }
            let visible = REC_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|s| compute_rec_layout(s).visible)
                .unwrap_or(VISIBLE_ROWS);
            if let Some(rows) = key_scroll_rows(key, visible) {
                if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                    state.scroll = scroll_by(state.rows.len(), visible, state.scroll, rows);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close_recordings_window(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            *REC_HWND.lock().unwrap() = 0;
            REC_STATE.lock().unwrap().take();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn close_recordings_window(hwnd: HWND) {
    if let Some(state) = REC_STATE.lock().unwrap().as_ref() {
        if let Some(owner) = state.owner.as_ref() {
            owner.lock().unwrap().preview_cancel();
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

pub fn close_recordings() {
    let hwnd = *REC_HWND.lock().unwrap();
    if hwnd != 0 {
        close_recordings_window(HWND(hwnd as *mut _));
    }
}

pub fn notify_recordings_changed() {
    post_recordings(WM_RECORDINGS_CHANGED);
}

// ============================================================================
// Dark Frosted Glass Toast Notification Card
// ============================================================================

struct ToastState {
    notice: Notice,
    dpi: u32,
    rounded: bool,
    width: i32,
    height: i32,
    body_lines: Vec<String>,
}

static TOAST_STATE: Mutex<Option<ToastState>> = Mutex::new(None);

fn toast_life_ms(notice: &Notice) -> u32 {
    if notice.tone == "error" {
        9000
    } else if notice.tone == "wait" {
        8000
    } else {
        4500
    }
}

pub fn hide_toast() {
    let hwnd = *TOAST_HWND.lock().unwrap();
    if hwnd != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(hwnd as *mut _));
        }
    }
}

pub fn show_toast(notice: &Notice, anchor: Option<RECT>) {
    if !notice.toast || notice.title.is_empty() || panel_open() {
        return;
    }
    hide_toast();
    register("KunSoundcoreWorkMicTrayToast", Some(toast_proc));
    let (cx, cy) = anchor_center(anchor);
    let (work, dpi) = monitor_at(cx, cy);
    let s = |v: f32| scale(v, dpi);
    let pad = s(12.0);
    let badge = s(28.0);
    let text_x = pad + badge + s(10.0);
    let width = scale_i(308.0, dpi);
    let max_text_w = (width as f32 - text_x - pad).max(s(120.0));
    let body_lines = if notice.body.is_empty() {
        Vec::new()
    } else {
        TextMeasurer::new()
            .map(|m| m.wrap(&notice.body, s(12.0), false, max_text_w))
            .unwrap_or_else(|| vec![notice.body.clone()])
    };
    let title_h = s(18.0);
    let body_h = body_lines.len() as f32 * s(16.5);
    let text_h = title_h + if body_h > 0.0 { s(3.0) + body_h } else { 0.0 };
    let height = (pad * 2.0 + text_h.max(badge)).ceil() as i32;
    let margin = scale_i(12.0, dpi);

    TOAST_STATE.lock().unwrap().replace(ToastState {
        notice: notice.clone(),
        dpi,
        rounded: true,
        width,
        height,
        body_lines,
    });

    let toast_class = wide("KunSoundcoreWorkMicTrayToast");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            PCWSTR(toast_class.as_ptr()),
            w!("录音豆麦克风"),
            WS_POPUP,
            work.right - width - margin,
            work.bottom - height - margin,
            width,
            height,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        *TOAST_HWND.lock().unwrap() = hwnd.0 as isize;
        let report = apply_glass(hwnd);
        if let Some(st) = TOAST_STATE.lock().unwrap().as_mut() {
            st.rounded = report.rounded;
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
        );
        let _ = InvalidateRect(hwnd, None, false);
        let _ = SetTimer(hwnd, TIMER_TOAST_LIFE, toast_life_ms(notice), None);
    }
}

unsafe extern "system" fn toast_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Some(st) = TOAST_STATE.lock().unwrap().as_ref() {
                if let Some(mut canvas) = GlassCanvas::new(st.width, st.height) {
                    let s = |v: f32| scale(v, st.dpi);
                    let pad = s(12.0);
                    let badge = s(28.0);
                    canvas.paint_glass_shell(st.dpi, st.rounded);
                    canvas.draw_bean_badge(pad, (st.height as f32 - badge) * 0.5, badge, &st.notice.tone);
                    let text_x = pad + badge + s(10.0);
                    let text_w = st.width as f32 - text_x - pad;
                    let title_h = s(18.0);
                    let body_h = st.body_lines.len() as f32 * s(16.5);
                    let total_h = title_h + if body_h > 0.0 { s(3.0) + body_h } else { 0.0 };
                    let top = (st.height as f32 - total_h) * 0.5;
                    canvas.draw_text_line(
                        &st.notice.title,
                        text_x,
                        top,
                        text_w,
                        title_h,
                        s(13.0),
                        true,
                        COL_TEXT_PRIMARY,
                        TextAlign::Left,
                    );
                    if !st.body_lines.is_empty() {
                        canvas.draw_wrapped_lines(
                            &st.body_lines,
                            text_x,
                            top + title_h + s(3.0),
                            text_w,
                            s(16.5),
                            s(11.5),
                            false,
                            COL_TEXT_SECONDARY,
                        );
                    }
                    canvas.present(hdc);
                }
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TOAST_LIFE {
                hide_toast();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            hide_toast();
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_TOAST_LIFE);
            *TOAST_HWND.lock().unwrap() = 0;
            TOAST_STATE.lock().unwrap().take();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ============================================================================
// Safe Real-Windows Offline Visual & Memory Preview Harness (--preview-ui)
// Does not touch Bluetooth, audio settings, or the installed tray instance.
// ============================================================================

pub fn run_preview_ui(mode: &str, duration_ms: u32) -> i32 {
    enable_dpi_awareness();
    let (work, dpi) = monitor_at(200, 200);
    let real_mic = crate::win::mic::default_recording_name();
    let sample_mic = if real_mic.contains("读不到") {
        "麦克风阵列 (3- 适用于数字麦克风的英特尔® 智音技术)".to_string()
    } else {
        real_mic
    };

    if mode == "idle-bench" {
        // Measure idle memory after reading mics + showing and closing a toast, matching real tray startup
        // without conflicting with the installed tray's mutex or touching Bluetooth/audio devices.
        let _mics = crate::win::mic::read();
        show_toast(&crate::tray_model::started(), None);
        let start = std::time::Instant::now();
        unsafe {
            let mut msg = MSG::default();
            while start.elapsed() < std::time::Duration::from_millis(duration_ms.max(500) as u64) {
                while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
                .as_bool()
                {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if start.elapsed() > std::time::Duration::from_millis(300) {
                    hide_toast();
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        return 0;
    }

    let show_panel_win = matches!(mode, "panel" | "both");
    let show_rec_win = matches!(mode, "recordings" | "recordings-preview" | "both");
    let with_preview = mode == "recordings-preview";

    let mut hwnds = Vec::new();

    if show_panel_win {
        register(PANEL_CLASS, Some(panel_proc));
        let model = PanelModel {
            state: "idle".into(),
            notice: None,
            elapsed: String::new(),
            mic: "system".into(),
            mic_options: Some((true, true)),
            default_mic: sample_mic,
            auto_clean: false,
        };
        let layout = compute_panel_layout(&model, dpi);
        let x = work.left + scale_i(110.0, dpi);
        let y = work.top + scale_i(120.0, dpi);
        PANEL_STATE.lock().unwrap().replace(PanelState {
            owner: None,
            model,
            layout: layout.clone(),
            cmd: String::new(),
            can_dismiss: false,
            preview_only: true,
            anchor: None,
            x,
            edge: y,
            grow_up: false,
            rounded: true,
            hover: -1,
            pressed: -1,
            tracking_leave: false,
            tick_count: 0,
        });
        let panel_class = wide(PANEL_CLASS);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(panel_class.as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                layout.width,
                layout.height,
                None,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            let report = apply_glass(hwnd);
            if let Some(st) = PANEL_STATE.lock().unwrap().as_mut() {
                st.rounded = report.rounded;
            }
            *PANEL_HWND.lock().unwrap() = hwnd.0 as isize;
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = InvalidateRect(hwnd, None, false);
            hwnds.push(hwnd);
        }
    }

    if show_rec_win {
        register("KunSoundcoreWorkMicRecordings", Some(recordings_proc));
        let rows = vec![
            RecordingRow {
                file_id: 1_766_700_000,
                when: "今天 14:20".into(),
                length: "34:02".into(),
                duration_ms: 2_042_000,
                mic: false,
                open: false,
            },
            RecordingRow {
                file_id: 1_766_695_000,
                when: "今天 11:32".into(),
                length: "1:01:27".into(),
                duration_ms: 3_687_000,
                mic: true,
                open: false,
            },
            RecordingRow {
                file_id: 1_766_688_000,
                when: "12-25 15:01".into(),
                length: "46:37".into(),
                duration_ms: 2_797_000,
                mic: true,
                open: false,
            },
            RecordingRow {
                file_id: 1_766_670_000,
                when: "12-25 09:40".into(),
                length: "0:42".into(),
                duration_ms: 42_000,
                mic: false,
                open: false,
            },
            RecordingRow {
                file_id: 1_766_650_000,
                when: "12-24 22:06".into(),
                length: "18:14".into(),
                duration_ms: 1_094_000,
                mic: true,
                open: false,
            },
        ];
        let mut checked = HashSet::new();
        checked.insert(1_766_695_000);
        let preview = if with_preview {
            Some(PreviewSnapshot {
                file_id: 1_766_695_000,
                active: true,
                paused: false,
                phase: "transfer".into(),
                transfer: 0.42,
                played_ms: 28_000,
                duration_ms: 120_000,
                detail: String::new(),
            })
        } else {
            None
        };
        let summary = crate::tray_model::total_label(&rows);
        let state = RecState {
            owner: None,
            rows,
            status: String::new(),
            summary,
            checked,
            bridging: false,
            busy: false,
            listed: true,
            preview,
            scroll: 0,
            dpi,
            rounded: true,
            hover_item: -1,
            pressed_item: -1,
            hover_row: -1,
            hover_play: -1,
            down_row_zone: "none",
            down_row_index: -1,
            tracking_leave: false,
        };
        let layout = compute_rec_layout(&state);
        REC_STATE.lock().unwrap().replace(state);
        let x = if show_panel_win {
            work.left + scale_i(110.0 + PANEL_DIP_W + 28.0, dpi)
        } else {
            (work.left + work.right - layout.width) / 2
        };
        let y = work.top + scale_i(90.0, dpi);
        let rec_class = wide("KunSoundcoreWorkMicRecordings");
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW | WS_EX_TOPMOST,
                PCWSTR(rec_class.as_ptr()),
                w!("整理录音 · 录音豆麦克风"),
                WS_POPUP | WS_MINIMIZEBOX | WS_VISIBLE,
                x,
                y,
                layout.width,
                layout.height,
                None,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            let report = apply_glass(hwnd);
            if let Some(st) = REC_STATE.lock().unwrap().as_mut() {
                st.rounded = report.rounded;
            }
            *REC_HWND.lock().unwrap() = hwnd.0 as isize;
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = InvalidateRect(hwnd, None, false);
            hwnds.push(hwnd);
        }
    }

    let start = std::time::Instant::now();
    let deadline = if duration_ms == 0 {
        None
    } else {
        Some(std::time::Duration::from_millis(duration_ms as u64))
    };

    unsafe {
        let mut msg = MSG::default();
        loop {
            if let Some(limit) = deadline {
                if start.elapsed() >= limit {
                    break;
                }
            }
            let any_alive = hwnds.iter().any(|h| IsWindow(*h).as_bool());
            if !any_alive {
                break;
            }
            while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            )
            .as_bool()
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        for h in hwnds {
            if IsWindow(h).as_bool() {
                let _ = DestroyWindow(h);
            }
        }
    }
    0
}
