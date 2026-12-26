//! Smooth-inspired dark frosted Liquid Glass Control Panel, Frameless Recordings Window, and Toast.
//! Backed by Windows.UI.Composition (HostBackdropBrush + Saturation 1.55 + 20px rounded clip +
//! soft floating shadow + fading luminous rim) and Direct2D/DirectWrite on D3D11 WARP.

#![cfg(windows)]

use crate::preview::PreviewSnapshot;
use crate::recordings_select::{
    can_manage, delete_all_ids, delete_selected_ids, key_scroll_rows, retain_selectable, scroll_by,
    select_all, select_mic, selected_rows, toggle_checked, wheel_rows, VISIBLE_ROWS,
};
use crate::tray_instance::{PANEL_CLASS, WM_RAISE};
use crate::tray_model::{
    delete_prompt, format_elapsed, preview_hint, preview_outcome_text, preview_pace,
    preview_status, state_view, tone_rgb, Notice, RecordingRow, STEPS, TITLE,
};
use crate::version;
use crate::win::glass::{
    enable_dpi_awareness, measure_text_px, monitor_at, scale, scale_i, shade_rgb, window_dpi,
    wrap_sentences_px, wrap_text_px, D2dCanvas, GlassSurface, Rgba, TextAlign,
};
use crate::win::ipc::{
    app_icons, clear_app_icon_cache, decode_copydata, log_line, notice_from_json, now_epoch_ms,
    send_ipc, HostSnapshot, ENV_HOST_STATE, ENV_TOAST_JSON, IPC_HOST_SNAPSHOT, IPC_PANEL_CLOSING,
    IPC_PANEL_CMD, IPC_PANEL_READY, IPC_REC_CLOSED, IPC_REC_READY, IPC_SYSTEM_MIC,
    IPC_TOAST_CLOSED, IPC_TOAST_READY,
};
use crate::win::tray::{TrayHandle, WM_RECORDINGS};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, GetWindowRect, IsIconic, IsWindow, KillTimer, LoadCursorW, MessageBoxW,
    PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HCURSOR, HHOOK, HTCAPTION, HTCLIENT,
    HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, IDYES, MA_ACTIVATE, MB_DEFBUTTON2, MB_ICONWARNING,
    MB_YESNO, MSG, MSLLHOOKSTRUCT, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE,
    WH_MOUSE_LL, WM_ACTIVATE, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_ERASEBKGND, WM_EXITSIZEMOVE,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETICON, WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP,
    ICON_BIG, ICON_SMALL,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

const PANEL_DIP_W: f32 = 268.0;
const REC_DIP_W: f32 = 348.0;
const REC_DIP_H: f32 = 446.0;
const SHADOW_DIP: f32 = 18.0;
const PANEL_RADIUS_DIP: f32 = 15.0;
const TOAST_RADIUS_DIP: f32 = 13.0;

const WM_PREVIEW_DONE: u32 = 0x8000 + 20;
const WM_PREVIEW_PROGRESS: u32 = 0x8000 + 21;
const WM_ENABLE_DISMISS: u32 = 0x8000 + 22;
const WM_CLICKED_OUTSIDE: u32 = 0x8000 + 23;
const WM_PANEL_REFRESH: u32 = 0x8000 + 24;
const WM_RECORDINGS_CHANGED: u32 = 0x8000 + 25;

const TIMER_PANEL_TICK: usize = 1;
const TIMER_ENABLE_DISMISS: usize = 2;
const TIMER_TOAST_LIFE: usize = 1;

// Smooth / VisionOS obsidian-glass palette: rich depth, luminous edges, crisp contrast.
const COL_TEXT_PRIMARY: Rgba = Rgba::hex(0xF8F9FC, 1.0);
const COL_TEXT_SECONDARY: Rgba = Rgba::white(0.76);
const COL_TEXT_MUTED: Rgba = Rgba::white(0.58);
const COL_TEXT_DISABLED: Rgba = Rgba::white(0.32);

const COL_CARD: Rgba = Rgba::white(0.058);
const COL_CARD_RIM: Rgba = Rgba::white(0.085);
const COL_TRACK: Rgba = Rgba::new(0, 0, 0, 0.30);
const COL_TRACK_RIM: Rgba = Rgba::white(0.075);
const COL_RAISED_TOP: Rgba = Rgba::white(0.21);
const COL_RAISED_BOT: Rgba = Rgba::white(0.13);
const COL_RAISED_HOVER: Rgba = Rgba::white(0.25);
const COL_RAISED_RIM: Rgba = Rgba::white(0.22);

const COL_BTN: Rgba = Rgba::white(0.09);
const COL_BTN_HOVER: Rgba = Rgba::white(0.155);
const COL_BTN_PRESS: Rgba = Rgba::white(0.06);
const COL_BTN_RIM: Rgba = Rgba::white(0.11);
const COL_BTN_DISABLED: Rgba = Rgba::white(0.04);

const COL_DIVIDER: Rgba = Rgba::white(0.085);
const COL_ACCENT_TOP: u32 = 0x5282FF;
const COL_ACCENT_BOT: u32 = 0x3A66F0;
const COL_ACCENT: u32 = 0x4E7CFF;
const COL_DANGER: u32 = 0xF25C68;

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
    shadow_pad: i32,
    radius: f32,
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

fn panel_content<'a>(
    model: &'a PanelModel,
) -> (&'a str, &'a str, &'a str, crate::tray_model::StateView) {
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
    let shadow_pad = scale_i(SHADOW_DIP, dpi);
    let radius = s(PANEL_RADIUS_DIP);
    let pad = s(14.0);
    let inner = width as f32 - pad * 2.0;
    let badge_size = s(26.0);

    let (_tone, _headline, hint, view) = panel_content(model);

    let hint_px = s(10.5);
    let hint_line_h = s(14.5);
    let mut hint_lines = wrap_text_px(hint, hint_px, false, inner);
    if hint_lines.is_empty() {
        hint_lines.push(hint.to_string());
    }

    let dev_pad_x = s(10.0);
    let dev_pad_y = s(6.5);
    let dev_px = s(10.5);
    let dev_line_h = s(14.5);
    let dev_text = if model.default_mic.trim().is_empty() {
        "读不到当前默认录音设备"
    } else {
        model.default_mic.as_str()
    };
    let mut dev_lines = wrap_text_px(
        dev_text,
        dev_px,
        false,
        (inner - dev_pad_x * 2.0).max(s(80.0)),
    );
    if dev_lines.is_empty() {
        dev_lines.push(dev_text.to_string());
    }

    let mut y = pad + badge_size + s(10.0);
    let step_y = y;
    y += s(2.5) + s(4.0) + s(12.5) + s(8.0);

    let hint_y = y;
    y += (hint_lines.len() as f32 * hint_line_h).max(hint_line_h) + s(9.5);

    let mut items = Vec::with_capacity(9);
    let cta_h = s(29.0);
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
    y += cta_h + s(10.0);

    let row_h = s(25.0);
    let switch_w = s(144.0);
    let switch_x = pad + inner - switch_w;
    let half_w = switch_w * 0.5;

    let (bean_ok, sys_ok) = model.mic_options.unwrap_or((true, true));
    let mic_label_box = BoxF {
        x: pad,
        y,
        w: switch_x - pad - s(6.0),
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
    y += row_h + s(8.0);

    let dev_caption_h = s(11.5);
    let dev_caption_gap = s(2.5);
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
    y += dev_card_h + s(8.0);

    let clean_label_box = BoxF {
        x: pad,
        y,
        w: switch_x - pad - s(6.0),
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
    y += row_h + s(9.0);

    let divider_y = y;
    y += s(1.0) + s(5.0);

    let footer_h = s(24.0);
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
    y += footer_h + s(7.0);

    PanelLayout {
        width,
        height: y.ceil() as i32,
        shadow_pad,
        radius,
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
    canvas: &mut D2dCanvas,
    layout: &PanelLayout,
    model: &PanelModel,
    hover: i32,
    pressed: i32,
) {
    let dpi = layout.dpi;
    let s = |v: f32| scale(v, dpi);
    let pad = layout.pad;
    let inner = layout.width as f32 - pad * 2.0;
    let (tone, headline, _hint, view) = panel_content(model);
    let tone_color = tone_rgb(tone);

    canvas.paint_top_sheen(dpi);

    // Header: Bean badge + title + version + headline + elapsed
    canvas.draw_bean_badge(pad, pad + s(1.5), layout.badge_size, tone);

    let text_x = pad + layout.badge_size + s(9.0);
    let right_x = layout.width as f32 - pad;
    let title_h = s(12.0);
    let ver = version::label(false);
    let ver_w = (measure_text_px(&ver, s(8.5), false) + s(4.0)).min(inner * 0.48);
    canvas.draw_text_line(
        &ver,
        right_x - ver_w,
        pad,
        ver_w,
        title_h,
        s(8.5),
        false,
        COL_TEXT_MUTED,
        TextAlign::Right,
    );
    canvas.draw_text_line(
        TITLE,
        text_x,
        pad - s(0.5),
        (right_x - ver_w - text_x - s(4.0)).max(s(40.0)),
        title_h,
        s(9.5),
        false,
        COL_TEXT_SECONDARY,
        TextAlign::Left,
    );

    let head_y = pad + title_h + s(0.5);
    let head_h = s(17.0);
    let mut elapsed_w = 0.0f32;
    if !model.elapsed.is_empty() {
        elapsed_w = measure_text_px(&model.elapsed, s(10.5), false) + s(4.0);
        canvas.draw_text_line(
            &model.elapsed,
            right_x - elapsed_w,
            head_y,
            elapsed_w,
            head_h,
            s(10.5),
            false,
            COL_TEXT_SECONDARY,
            TextAlign::Right,
        );
        elapsed_w += s(4.0);
    }
    canvas.draw_text_line(
        headline,
        text_x,
        head_y,
        (right_x - elapsed_w - text_x).max(s(40.0)),
        head_h,
        s(13.5),
        true,
        COL_TEXT_PRIMARY,
        TextAlign::Left,
    );

    // 3-step sleek glass pill track
    let gap = s(5.0);
    let seg_w = (inner - gap * 2.0) / 3.0;
    let bar_h = s(2.5);
    for idx in 0..3 {
        let sx = pad + idx as f32 * (seg_w + gap);
        let lit = (idx as i32) < view.step;
        let fill = if lit {
            Rgba::hex(tone_color, 0.95)
        } else {
            Rgba::white(0.12)
        };
        canvas.fill_round_rect(sx, layout.step_y, seg_w, bar_h, bar_h * 0.5, fill);
        canvas.draw_text_line(
            STEPS[idx],
            sx,
            layout.step_y + bar_h + s(3.5),
            seg_w,
            s(12.5),
            s(9.5),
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
        s(10.5),
        false,
        COL_TEXT_SECONDARY,
    );

    // Primary CTA button (luminous sapphire glass pill with white bold text & specular top edge)
    if let Some(cta) = layout.items.first() {
        let active = cta.enabled && hover == 0;
        let down = active && pressed == 0;
        let r = s(8.0);
        if !cta.enabled {
            canvas.fill_round_rect(cta.rect.x, cta.rect.y, cta.rect.w, cta.rect.h, r, COL_BTN_DISABLED);
        } else if view.button_primary {
            let (top, bot) = if down {
                (
                    Rgba::hex(shade_rgb(COL_ACCENT_TOP, 0.86), 0.96),
                    Rgba::hex(shade_rgb(COL_ACCENT_BOT, 0.84), 0.98),
                )
            } else if active {
                (
                    Rgba::hex(shade_rgb(COL_ACCENT_TOP, 1.09), 0.98),
                    Rgba::hex(shade_rgb(COL_ACCENT_BOT, 1.06), 0.98),
                )
            } else {
                (
                    Rgba::hex(COL_ACCENT_TOP, 0.94),
                    Rgba::hex(COL_ACCENT_BOT, 0.96),
                )
            };
            canvas.fill_round_rect_vgrad(cta.rect.x, cta.rect.y, cta.rect.w, cta.rect.h, r, top, bot);
            canvas.stroke_round_rect(
                cta.rect.x,
                cta.rect.y,
                cta.rect.w,
                cta.rect.h,
                r,
                s(1.0).max(1.0),
                Rgba::white(0.24),
            );
        } else {
            let fill = if down {
                COL_BTN_PRESS
            } else if active {
                COL_BTN_HOVER
            } else {
                COL_BTN
            };
            canvas.fill_round_rect(cta.rect.x, cta.rect.y, cta.rect.w, cta.rect.h, r, fill);
            canvas.stroke_round_rect(
                cta.rect.x,
                cta.rect.y,
                cta.rect.w,
                cta.rect.h,
                r,
                s(1.0).max(1.0),
                COL_BTN_RIM,
            );
        }
        canvas.draw_text_line(
            view.button,
            cta.rect.x,
            cta.rect.y,
            cta.rect.w,
            cta.rect.h,
            s(11.5),
            true,
            if !cta.enabled {
                COL_TEXT_DISABLED
            } else {
                COL_TEXT_PRIMARY
            },
            TextAlign::Center,
        );
    }

    // Recessed glass wells (Mic + Auto Clean)
    for track in [layout.mic_track_box, layout.clean_track_box] {
        canvas.fill_round_rect(track.x, track.y, track.w, track.h, s(7.5), COL_TRACK);
        canvas.stroke_round_rect(
            track.x,
            track.y,
            track.w,
            track.h,
            s(7.5),
            s(1.0).max(1.0),
            COL_TRACK_RIM,
        );
    }

    canvas.draw_text_line(
        "麦克风",
        layout.mic_label_box.x,
        layout.mic_label_box.y,
        layout.mic_label_box.w,
        layout.mic_label_box.h,
        s(10.5),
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
        s(10.5),
        false,
        COL_TEXT_SECONDARY,
        TextAlign::Left,
    );

    // Current default recording device etched glass tile
    let card = layout.device_card_box;
    canvas.fill_round_rect(card.x, card.y, card.w, card.h, s(9.0), COL_CARD);
    canvas.stroke_round_rect(
        card.x,
        card.y,
        card.w,
        card.h,
        s(9.0),
        s(1.0).max(1.0),
        COL_CARD_RIM,
    );
    let dev_pad_x = s(10.0);
    canvas.draw_text_line(
        "当前默认录音设备",
        card.x + dev_pad_x,
        layout.device_caption_y,
        card.w - dev_pad_x * 2.0,
        s(11.5),
        s(9.0),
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
        s(10.5),
        false,
        COL_TEXT_PRIMARY,
    );

    // Segments & footer buttons
    let inset = s(2.0);
    for (idx, item) in layout.items.iter().enumerate().skip(1) {
        let is_hover = item.enabled && hover == idx as i32;
        let is_down = is_hover && pressed == idx as i32;
        if is_segment(item.name) {
            let bx = item.rect.x + inset;
            let by = item.rect.y + inset;
            let bw = item.rect.w - inset * 2.0;
            let bh = item.rect.h - inset * 2.0;
            let r = s(5.5);
            let on = segment_active(item.name, model);
            if on {
                if is_hover {
                    canvas.fill_round_rect(bx, by, bw, bh, r, COL_RAISED_HOVER);
                } else {
                    canvas.fill_round_rect_vgrad(bx, by, bw, bh, r, COL_RAISED_TOP, COL_RAISED_BOT);
                }
                canvas.stroke_round_rect(bx, by, bw, bh, r, s(1.0).max(1.0), COL_RAISED_RIM);
            } else if is_hover {
                canvas.fill_round_rect(
                    bx,
                    by,
                    bw,
                    bh,
                    r,
                    if is_down { Rgba::white(0.05) } else { Rgba::white(0.09) },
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
            canvas.draw_text_line(label, bx, by, bw, bh, s(10.0), on, color, TextAlign::Center);
        } else {
            if is_hover {
                canvas.fill_round_rect(
                    item.rect.x,
                    item.rect.y,
                    item.rect.w,
                    item.rect.h,
                    s(6.5),
                    if is_down { COL_BTN_PRESS } else { COL_BTN },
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
                s(10.5),
                false,
                color,
                TextAlign::Center,
            );
        }
    }

    // Whisper-thin divider above footer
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
    host_hwnd: isize,
    snapshot: HostSnapshot,
    system_mic: String,
    model: PanelModel,
    layout: PanelLayout,
    cmd: String,
    can_dismiss: bool,
    preview_only: bool,
    anchor: Option<RECT>,
    x: i32,
    edge: i32,
    grow_up: bool,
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

thread_local! {
    static PANEL_SURFACE: RefCell<Option<GlassSurface>> = const { RefCell::new(None) };
    static REC_SURFACE: RefCell<Option<GlassSurface>> = const { RefCell::new(None) };
    static TOAST_SURFACE: RefCell<Option<GlassSurface>> = const { RefCell::new(None) };
}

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
            host_hwnd: 0,
            snapshot: HostSnapshot::default(),
            system_mic: String::new(),
            model,
            layout: layout.clone(),
            cmd: String::new(),
            can_dismiss: false,
            preview_only: false,
            anchor: icon,
            x,
            edge,
            grow_up,
            hover: -1,
            pressed: -1,
            tracking_leave: false,
            tick_count: 0,
        });

        let pad = layout.shadow_pad;
        let class_name = wide(PANEL_CLASS);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP,
                PCWSTR(class_name.as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP,
                x - pad,
                y - pad,
                layout.width + pad * 2,
                layout.height + pad * 2,
                tray,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            *PANEL_HWND.lock().unwrap() = hwnd.0 as isize;
            if let Ok(surf) =
                GlassSurface::attach(hwnd, x, y, layout.width, layout.height, pad, layout.radius)
            {
                let report = surf.report();
                crate::win::tray::log_line(&format!(
                    "panel composition glass live={} radius={:.1} dpi={}",
                    report.live_backdrop, report.corner_radius, dpi
                ));
                PANEL_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
            }
            paint_panel_surface();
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
            PANEL_SURFACE.with(|slot| *slot.borrow_mut() = None);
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

fn mouse_xy_inset(lparam: LPARAM, shadow_pad: i32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as f32 - shadow_pad as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 - shadow_pad as f32;
    (x, y)
}

fn screen_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

fn register_with_icons(
    name: &str,
    proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    icon_sm: windows::Win32::UI::WindowsAndMessaging::HICON,
) {
    let class_name = wide(name);
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hIcon: icon,
            hIconSm: icon_sm,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or(HCURSOR::default()),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&class);
    }
}

fn register(
    name: &str,
    proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
) {
    register_with_icons(name, proc, Default::default(), Default::default());
}

fn panel_item_at(layout: &PanelLayout, x: f32, y: f32) -> i32 {
    for (idx, item) in layout.items.iter().enumerate() {
        if item.rect.contains(x, y) {
            return idx as i32;
        }
    }
    -1
}

fn paint_panel_surface() {
    let snapshot = PANEL_STATE
        .lock()
        .unwrap()
        .as_ref()
        .map(|st| (st.model.clone(), st.layout.clone(), st.hover, st.pressed));
    if let Some((model, layout, hover, pressed)) = snapshot {
        PANEL_SURFACE.with(|slot| {
            if let Some(surf) = slot.borrow_mut().as_mut() {
                let _ = surf.resize(layout.width, layout.height, layout.shadow_pad, layout.radius);
                let _ = surf.paint(|canvas| {
                    draw_panel_canvas(canvas, &layout, &model, hover, pressed);
                });
            }
        });
    }
}

fn build_child_panel_model(
    snapshot: &HostSnapshot,
    prev: &PanelModel,
    system_mic: &mut String,
    host_hwnd: isize,
    poll_mics: bool,
) -> PanelModel {
    let (mut default_mic, mut mic, mut mic_options) = (
        prev.default_mic.clone(),
        prev.mic.clone(),
        prev.mic_options,
    );
    if poll_mics || default_mic.is_empty() {
        if let Some(mics) = crate::win::mic::read() {
            default_mic = mics.default_name();
            mic = mics.current().to_string();
            let bean_ok = mics.bean().is_some();
            let sys_ok = mics.system(system_mic).is_some();
            mic_options = Some((bean_ok, sys_ok));
            if mic == "system" && *system_mic != mics.default_id && !mics.default_id.is_empty() {
                *system_mic = mics.default_id.clone();
                if host_hwnd != 0 {
                    let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_SYSTEM_MIC, system_mic);
                }
            }
        } else {
            default_mic = crate::win::mic::default_recording_name();
            mic_options = None;
        }
    }
    let elapsed = if snapshot.state == "running" {
        snapshot
            .run_started_ms
            .map(|started| {
                let secs = now_epoch_ms().saturating_sub(started) as f64 / 1000.0;
                format_elapsed(secs)
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    PanelModel {
        state: snapshot.state.clone(),
        notice: snapshot.notice.clone(),
        elapsed,
        mic,
        mic_options,
        default_mic,
        auto_clean: snapshot.auto_clean,
    }
}

fn sync_panel_model(hwnd: HWND, poll_mics: bool) {
    let mut need_redraw = false;
    let mut resize_to: Option<(i32, i32, i32, i32)> = None;
    {
        let mut guard = PANEL_STATE.lock().unwrap();
        if let Some(panel) = guard.as_mut() {
            let next = if let Some(owner) = panel.owner.as_ref() {
                Some(if poll_mics {
                    owner.lock().unwrap().panel_model()
                } else {
                    owner.lock().unwrap().panel_model_cached()
                })
            } else if panel.host_hwnd != 0 {
                Some(build_child_panel_model(
                    &panel.snapshot,
                    &panel.model,
                    &mut panel.system_mic,
                    panel.host_hwnd,
                    poll_mics,
                ))
            } else {
                None
            };
            if let Some(next) = next {
                if next != panel.model {
                    panel.model = next;
                    let new_layout = compute_panel_layout(&panel.model, panel.layout.dpi);
                    if new_layout.height != panel.layout.height
                        || new_layout.width != panel.layout.width
                    {
                        let new_y = if panel.grow_up {
                            panel.edge - new_layout.height
                        } else {
                            panel.edge
                        };
                        let pad = new_layout.shadow_pad;
                        resize_to = Some((
                            panel.x - pad,
                            new_y - pad,
                            new_layout.width + pad * 2,
                            new_layout.height + pad * 2,
                        ));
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
    }
    if need_redraw {
        paint_panel_surface();
    }
}

fn switch_mic_local(target: &str, system_mic: &mut String, host_hwnd: isize) {
    let Some(mics) = crate::win::mic::read() else {
        return;
    };
    if mics.current() == "system" && !mics.default_id.is_empty() {
        *system_mic = mics.default_id.clone();
        if host_hwnd != 0 {
            let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_SYSTEM_MIC, system_mic);
        }
    }
    let desired = if target == "bean" {
        mics.bean()
    } else {
        mics.system(system_mic)
    };
    let Some(endpoint) = desired else {
        return;
    };
    let ok = if endpoint.id == mics.default_id {
        true
    } else {
        crate::win::mic::set_default(&endpoint.id)
    };
    log_line(&format!("mic switch target={target} manual=true ok={ok}"));
}

fn activate_panel_item(hwnd: HWND, index: i32) {
    if index < 0 {
        return;
    }
    let action: Option<(&'static str, Option<Arc<Mutex<TrayHandle>>>, isize, String)> = {
        let guard = PANEL_STATE.lock().unwrap();
        guard.as_ref().and_then(|panel| {
            let item = panel.layout.items.get(index as usize)?;
            if !item.enabled {
                return None;
            }
            Some((
                item.name,
                panel.owner.clone(),
                panel.host_hwnd,
                panel.snapshot.state.clone(),
            ))
        })
    };
    let Some((name, owner, host_hwnd, snap_state)) = action else {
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
                drop(guard);
                sync_panel_model(hwnd, true);
            } else if host_hwnd != 0 {
                let cmd = if snap_state == "idle" { "start" } else { "stop" };
                let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_PANEL_CMD, cmd);
            }
        }
        "mic_bean" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().switch_mic("bean");
            } else if host_hwnd != 0 {
                let mut sys = PANEL_STATE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| p.system_mic.clone())
                    .unwrap_or_default();
                switch_mic_local("bean", &mut sys, host_hwnd);
                if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                    panel.system_mic = sys;
                }
            }
            sync_panel_model(hwnd, true);
        }
        "mic_system" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().switch_mic("system");
            } else if host_hwnd != 0 {
                let mut sys = PANEL_STATE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| p.system_mic.clone())
                    .unwrap_or_default();
                switch_mic_local("system", &mut sys, host_hwnd);
                if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                    panel.system_mic = sys;
                }
            }
            sync_panel_model(hwnd, true);
        }
        "clean_on" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().set_auto_clean(true);
            } else if host_hwnd != 0 {
                let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_PANEL_CMD, "auto_clean:1");
                if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                    panel.snapshot.auto_clean = true;
                }
            }
            sync_panel_model(hwnd, false);
        }
        "clean_off" => {
            if let Some(owner) = owner {
                owner.lock().unwrap().set_auto_clean(false);
            } else if host_hwnd != 0 {
                let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_PANEL_CMD, "auto_clean:0");
                if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                    panel.snapshot.auto_clean = false;
                }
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
            if host_hwnd != 0 {
                let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_PANEL_CMD, name);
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
        WM_NCHITTEST => {
            let (sx, sy) = screen_xy(lparam);
            let mut wr = RECT::default();
            let _ = GetWindowRect(hwnd, &mut wr);
            let pad = PANEL_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.layout.shadow_pad)
                .unwrap_or(0);
            if sx >= wr.left + pad
                && sx < wr.right - pad
                && sy >= wr.top + pad
                && sy < wr.bottom - pad
            {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            paint_panel_surface();
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut changed = false;
            let mut start_track = false;
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                let (x, y) = mouse_xy_inset(lparam, panel.layout.shadow_pad);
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
                paint_panel_surface();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                panel.tracking_leave = false;
                panel.hover = -1;
                panel.pressed = -1;
            }
            paint_panel_surface();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                let (x, y) = mouse_xy_inset(lparam, panel.layout.shadow_pad);
                let idx = panel_item_at(&panel.layout, x, y);
                panel.pressed = idx;
                panel.hover = idx;
            }
            paint_panel_surface();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let hit = {
                let mut guard = PANEL_STATE.lock().unwrap();
                if let Some(panel) = guard.as_mut() {
                    let (x, y) = mouse_xy_inset(lparam, panel.layout.shadow_pad);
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
            paint_panel_surface();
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
                        panel.hover = if let Some(pos) =
                            enabled.iter().position(|&i| i == panel.hover)
                        {
                            let next =
                                (pos as isize + step).rem_euclid(enabled.len() as isize) as usize;
                            enabled[next]
                        } else if step > 0 {
                            enabled[0]
                        } else {
                            *enabled.last().unwrap()
                        };
                    }
                }
                paint_panel_surface();
                return LRESULT(0);
            }
            if matches!(key, 0x0D | 0x20) {
                let idx = PANEL_STATE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| p.hover)
                    .unwrap_or(-1);
                if idx >= 0 {
                    activate_panel_item(hwnd, idx);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ENABLE_DISMISS {
                let _ = KillTimer(hwnd, TIMER_ENABLE_DISMISS);
                if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                    panel.can_dismiss = true;
                }
                return LRESULT(0);
            }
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
        WM_COPYDATA => {
            if let Some((tag, payload)) = decode_copydata(lparam) {
                if tag == IPC_HOST_SNAPSHOT {
                    if let Some(snap) = HostSnapshot::from_json(&payload) {
                        if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
                            panel.snapshot = snap;
                        }
                        sync_panel_model(hwnd, false);
                    }
                }
            }
            LRESULT(1)
        }
        WM_RAISE => {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            LRESULT(1)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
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
                let host_hwnd = PANEL_STATE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| p.host_hwnd)
                    .unwrap_or(0);
                if host_hwnd != 0 {
                    let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_PANEL_CLOSING, "");
                } else {
                    crate::win::tray::ignore_tray_clicks();
                }
                close_panel();
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let (preview_only, host_hwnd) = PANEL_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| (p.preview_only, p.host_hwnd))
                .unwrap_or((false, 0));
            if !preview_only && (wparam.0 as u32 & 0xFFFF) == WA_INACTIVE && panel_can_dismiss() {
                if host_hwnd != 0 {
                    let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_PANEL_CLOSING, "");
                } else {
                    crate::win::tray::ignore_tray_clicks();
                }
                close_panel();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let host_hwnd = PANEL_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.host_hwnd)
                .unwrap_or(0);
            let _ = KillTimer(hwnd, TIMER_PANEL_TICK);
            let _ = KillTimer(hwnd, TIMER_ENABLE_DISMISS);
            remove_panel_hook();
            PANEL_SURFACE.with(|slot| *slot.borrow_mut() = None);
            *PANEL_HWND.lock().unwrap() = 0;
            if host_hwnd != 0 {
                PostQuitMessage(0);
            } else {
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
            let (pad, anchor) = {
                let guard = PANEL_STATE.lock().unwrap();
                let pad = guard.as_ref().map(|p| p.layout.shadow_pad).unwrap_or(0);
                let anchor = guard.as_ref().and_then(|p| p.anchor);
                (pad, anchor)
            };
            let body_rect = RECT {
                left: rect.left + pad,
                top: rect.top + pad,
                right: rect.right - pad,
                bottom: rect.bottom - pad,
            };
            let inside = |area: RECT| {
                info.pt.x >= area.left
                    && info.pt.x < area.right
                    && info.pt.y >= area.top
                    && info.pt.y < area.bottom
            };
            if !inside(body_rect) && !anchor.map(inside).unwrap_or(false) {
                let _ = PostMessageW(hwnd, WM_CLICKED_OUTSIDE, WPARAM(0), LPARAM(0));
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

// ============================================================================
// Frameless Dark Frosted Glass Recordings Window (Option A, Smooth Tonal Style)
// ============================================================================

struct RecState {
    owner: Option<Arc<Mutex<TrayHandle>>>,
    host_hwnd: isize,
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
    shadow_pad: i32,
    radius: f32,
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
    let shadow_pad = scale_i(SHADOW_DIP, dpi);
    let radius = s(PANEL_RADIUS_DIP);
    let pad = s(14.0);
    let right = width as f32 - pad;
    let header_h = s(40.0);

    let preview = state.preview.as_ref().filter(|p| p.active);
    let idle = can_manage(state.bridging, state.busy, preview.is_some());

    let mut items = Vec::with_capacity(10);

    // Custom frameless window controls (top-right): Refresh pill, Minimize (—), Close (×)
    let win_btn_s = s(24.0);
    let btn_y = s(9.0);
    let close_x = right - win_btn_s;
    let min_x = close_x - s(4.0) - win_btn_s;
    let refresh_w = s(46.0);
    let refresh_x = min_x - s(6.0) - refresh_w;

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
    let clean_h = s(28.0);
    let tool_h = s(26.0);
    let clean_y = bottom - clean_h;
    let tools_y = clean_y - s(7.0) - tool_h;

    let selectable_count = state.rows.iter().filter(|r| !r.open).count();
    let has_mic = state.rows.iter().any(|r| !r.open && r.mic);

    let sel_all_w = s(44.0);
    let sel_mic_w = s(88.0);
    let del_sel_w = s(96.0);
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
            x: pad + sel_all_w + s(6.0),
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
    let band_h = s(if preview.is_some() { 86.0 } else { 46.0 });
    let band_y = tools_y - s(8.0) - band_h;
    let preview_box = BoxF {
        x: pad,
        y: band_y,
        w: right - pad,
        h: band_h,
    };

    if preview.is_some() {
        let bw = s(56.0);
        let bh = s(24.0);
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
                x: bx + bw + s(6.0),
                y: by,
                w: bw,
                h: bh,
            },
            enabled: true,
        });
    }

    let summary_y = header_h + s(1.0);
    let list_top = summary_y + s(19.0);
    let list_bottom = band_y - s(8.0);
    let list_box = BoxF {
        x: pad,
        y: list_top,
        w: right - pad,
        h: (list_bottom - list_top).max(s(80.0)),
    };
    let row_h = s(30.0);
    let visible = (((list_box.h - s(8.0)) / row_h).floor() as usize).clamp(1, VISIBLE_ROWS + 2);

    let mut plays = Vec::new();
    if preview.is_none() {
        let y0 = list_box.y + s(4.0);
        for (offset, row) in state
            .rows
            .iter()
            .skip(state.scroll)
            .take(visible)
            .enumerate()
        {
            if row.open {
                continue;
            }
            let ry = y0 + offset as f32 * row_h;
            let play_w = s(36.0);
            let play_h = s(19.0);
            let mut play_right = list_box.x + list_box.w - s(10.0);
            if state.rows.len() > visible {
                play_right -= s(5.0);
            }
            if row.mic {
                play_right -= s(40.0) + s(5.0);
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
        shadow_pad,
        radius,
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
    let top = layout.list_box.y + s(5.0);
    if x < layout.list_box.x
        || x >= layout.list_box.x + layout.list_box.w
        || y < top
        || y >= layout.list_box.y + layout.list_box.h - s(5.0)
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
    let cb_right = layout.list_box.x + scale(35.0, layout.dpi);
    if x < cb_right {
        ("checkbox", idx)
    } else {
        ("body", idx)
    }
}

fn draw_recordings_canvas(canvas: &mut D2dCanvas, state: &RecState, layout: &RecLayout) {
    let dpi = layout.dpi;
    let s = |v: f32| scale(v, dpi);
    let pad = layout.pad;
    let preview = state.preview.as_ref().filter(|p| p.active);
    let paused = preview
        .map(|p| p.paused || p.phase == "paused")
        .unwrap_or(false);
    let idle = can_manage(state.bridging, state.busy, preview.is_some());

    canvas.paint_top_sheen(dpi);

    // Frameless custom header bar
    canvas.draw_bean_badge(pad, s(11.0), s(20.0), if state.bridging { "run" } else { "idle" });
    canvas.draw_text_line(
        "豆里的录音",
        pad + s(27.0),
        s(10.0),
        s(110.0),
        s(22.0),
        s(13.5),
        true,
        COL_TEXT_PRIMARY,
        TextAlign::Left,
    );

    // Summary line
    let summary_color = if state.bridging {
        Rgba::hex(tone_rgb("connect"), 0.96)
    } else {
        COL_TEXT_SECONDARY
    };
    canvas.draw_text_line(
        &state.summary,
        pad,
        layout.summary_y,
        layout.width as f32 - pad * 2.0,
        s(16.0),
        s(10.5),
        false,
        summary_color,
        TextAlign::Left,
    );

    // Recessed frosted list surface with subtle etched edge
    let lb = layout.list_box;
    canvas.fill_round_rect(lb.x, lb.y, lb.w, lb.h, s(11.0), Rgba::new(0, 0, 0, 0.24));
    canvas.stroke_round_rect(lb.x, lb.y, lb.w, lb.h, s(11.0), s(1.0).max(1.0), COL_CARD_RIM);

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
            s(11.0),
            false,
            COL_TEXT_MUTED,
            TextAlign::Center,
        );
    } else {
        let y0 = lb.y + s(4.0);
        let cb_size = s(13.5);
        let has_scroll = state.rows.len() > layout.visible;
        let right_edge = lb.x + lb.w - s(if has_scroll { 14.0 } else { 10.0 });

        for (offset, row) in shown.iter().enumerate() {
            let abs_idx = state.scroll + offset;
            let ry = y0 + offset as f32 * layout.row_h;
            let playing = preview.map(|p| p.file_id == row.file_id).unwrap_or(false);
            let hovered = abs_idx as i32 == state.hover_row && !row.open && idle;

            if playing {
                canvas.fill_round_rect(
                    lb.x + s(5.0),
                    ry + s(1.5),
                    lb.w - s(if has_scroll { 14.0 } else { 10.0 }),
                    layout.row_h - s(3.0),
                    s(7.0),
                    Rgba::hex(COL_ACCENT, 0.18),
                );
                canvas.fill_round_rect(
                    lb.x + s(7.0),
                    ry + s(7.0),
                    s(2.5),
                    layout.row_h - s(14.0),
                    s(1.25),
                    Rgba::hex(COL_ACCENT, 1.0),
                );
            } else if hovered {
                canvas.fill_round_rect(
                    lb.x + s(5.0),
                    ry + s(1.5),
                    lb.w - s(if has_scroll { 14.0 } else { 10.0 }),
                    layout.row_h - s(3.0),
                    s(7.0),
                    Rgba::white(0.07),
                );
            }

            // Checkbox
            let cbx = lb.x + s(12.0);
            let cby = ry + (layout.row_h - cb_size) * 0.5;
            if row.open {
                canvas.fill_round_rect(cbx, cby, cb_size, cb_size, s(4.0), Rgba::white(0.08));
            } else if state.checked.contains(&row.file_id) {
                canvas.fill_round_rect(cbx, cby, cb_size, cb_size, s(4.0), Rgba::hex(COL_ACCENT, 0.96));
                canvas.draw_checkmark(cbx, cby, cb_size, Rgba::white(0.98));
            } else {
                canvas.fill_round_rect(cbx, cby, cb_size, cb_size, s(4.0), Rgba::white(0.07));
                canvas.stroke_round_rect(
                    cbx,
                    cby,
                    cb_size,
                    cb_size,
                    s(4.0),
                    s(1.1).max(1.0),
                    Rgba::white(0.32),
                );
            }

            // Timestamp & duration
            let text_x = lb.x + s(34.0);
            let when_w = s(88.0);
            canvas.draw_text_line(
                &row.when,
                text_x,
                ry,
                when_w,
                layout.row_h,
                s(11.0),
                false,
                if row.open { COL_TEXT_MUTED } else { COL_TEXT_PRIMARY },
                TextAlign::Left,
            );
            canvas.draw_text_line(
                &row.length,
                text_x + when_w + s(4.0),
                ry,
                s(60.0),
                layout.row_h,
                s(10.5),
                false,
                COL_TEXT_SECONDARY,
                TextAlign::Left,
            );

            // Play pill button (borderless frosted pill)
            if let Some((_, pbox, penabled)) = layout.plays.iter().find(|(i, _, _)| *i == abs_idx) {
                let phover = *penabled && state.hover_play == abs_idx as i32;
                let fill = if !*penabled {
                    COL_BTN_DISABLED
                } else if phover {
                    COL_BTN_HOVER
                } else {
                    COL_BTN
                };
                canvas.fill_round_rect(pbox.x, pbox.y, pbox.w, pbox.h, s(6.0), fill);
                canvas.draw_text_line(
                    "播放",
                    pbox.x,
                    pbox.y,
                    pbox.w,
                    pbox.h,
                    s(9.5),
                    false,
                    if *penabled {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_DISABLED
                    },
                    TextAlign::Center,
                );
            }

            // Status pills (soft glowing emerald / amber)
            if row.mic || row.open {
                let tag_w = s(if row.mic { 38.0 } else { 40.0 });
                let tag_h = s(17.0);
                let tag_x = right_edge - tag_w;
                let tag_y = ry + (layout.row_h - tag_h) * 0.5;
                let (bg, text_col, label) = if row.mic {
                    (Rgba::hex(0x4ADE80, 0.20), Rgba::hex(0x86EFAC, 1.0), "麦克风")
                } else {
                    (Rgba::hex(0xFBBF24, 0.22), Rgba::hex(0xFDE68A, 1.0), "正在录")
                };
                canvas.fill_round_rect(tag_x, tag_y, tag_w, tag_h, tag_h * 0.5, bg);
                canvas.draw_text_line(
                    label,
                    tag_x,
                    tag_y,
                    tag_w,
                    tag_h,
                    s(9.0),
                    true,
                    text_col,
                    TextAlign::Center,
                );
            }
        }

        // Slim frosted scrollbar thumb
        if has_scroll {
            let track_h = lb.h - s(12.0);
            let thumb_h = (track_h * layout.visible as f32 / state.rows.len() as f32).max(s(20.0));
            let span = (state.rows.len() - layout.visible).max(1) as f32;
            let thumb_y = lb.y + s(6.0) + (track_h - thumb_h) * state.scroll as f32 / span;
            canvas.fill_round_rect(
                lb.x + lb.w - s(6.0),
                thumb_y,
                s(3.0),
                thumb_h,
                s(1.5),
                Rgba::white(0.32),
            );
        }
    }

    // Preview deck or hint strip
    let pb = layout.preview_box;
    if let Some(snap) = preview {
        canvas.fill_round_rect(pb.x, pb.y, pb.w, pb.h, s(10.0), COL_CARD);

        let bar_x = pb.x + s(10.0);
        let bar_y = pb.y + s(10.0);
        let bar_w = pb.w - s(20.0);
        let bar_h = s(5.0);
        canvas.fill_round_rect(bar_x, bar_y, bar_w, bar_h, bar_h * 0.5, Rgba::white(0.14));
        let fill_w = (bar_w * snap.transfer.clamp(0.0, 1.0) as f32).round();
        if fill_w > 0.0 {
            canvas.fill_round_rect(
                bar_x,
                bar_y,
                fill_w.max(bar_h),
                bar_h,
                bar_h * 0.5,
                Rgba::hex(COL_ACCENT, 0.96),
            );
        }
        if snap.duration_ms > 0 {
            let frac = (snap.played_ms as f32 / snap.duration_ms as f32).clamp(0.0, 1.0);
            let mark_x = bar_x + (bar_w - s(2.0)) * frac;
            canvas.fill_round_rect(
                mark_x,
                bar_y - s(1.5),
                s(2.0),
                bar_h + s(3.0),
                s(1.0),
                Rgba::white(1.0),
            );
        }
        canvas.draw_text_line(
            &preview_status(snap),
            bar_x,
            bar_y + bar_h + s(5.0),
            bar_w,
            s(15.0),
            s(10.5),
            false,
            COL_TEXT_PRIMARY,
            TextAlign::Left,
        );
        canvas.draw_text_line(
            preview_pace(),
            bar_x,
            bar_y + bar_h + s(21.0),
            bar_w,
            s(13.0),
            s(9.5),
            false,
            COL_TEXT_MUTED,
            TextAlign::Left,
        );
    } else {
        let show_status = !state.status.is_empty() && !state.busy && state.status != state.summary;
        let note = if show_status {
            state.status.clone()
        } else {
            preview_hint().to_string()
        };
        let note_col = if show_status {
            COL_TEXT_SECONDARY
        } else {
            COL_TEXT_MUTED
        };
        let lines = wrap_sentences_px(&note, s(10.0), false, pb.w);
        let max_lines: Vec<String> = lines.into_iter().take(4).collect();
        canvas.draw_wrapped_lines(
            &max_lines,
            pb.x,
            pb.y + s(2.0),
            pb.w,
            s(14.0),
            s(10.0),
            false,
            note_col,
        );
    }

    // All buttons in layout.items (Smooth borderless glass pills)
    for (idx, item) in layout.items.iter().enumerate() {
        let active = item.enabled && state.hover_item == idx as i32;
        let down = active && state.pressed_item == idx as i32;
        let r = s(7.5);
        match item.name {
            "close" => {
                if active {
                    let fill = if down {
                        Rgba::hex(shade_rgb(COL_DANGER, 0.85), 0.90)
                    } else {
                        Rgba::hex(COL_DANGER, 0.78)
                    };
                    canvas.fill_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        s(6.5),
                        fill,
                    );
                }
                let cx = item.rect.x + item.rect.w * 0.5;
                let cy = item.rect.y + item.rect.h * 0.5;
                let d = s(3.8);
                let col = if active {
                    COL_TEXT_PRIMARY
                } else {
                    COL_TEXT_SECONDARY
                };
                canvas.draw_line(cx - d, cy - d, cx + d, cy + d, s(1.3).max(1.1), col);
                canvas.draw_line(cx + d, cy - d, cx - d, cy + d, s(1.3).max(1.1), col);
            }
            "minimize" => {
                if active {
                    canvas.fill_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        s(6.5),
                        if down { COL_BTN_PRESS } else { COL_BTN_HOVER },
                    );
                }
                let cx = item.rect.x + item.rect.w * 0.5;
                let cy = item.rect.y + item.rect.h * 0.5;
                let d = s(4.2);
                let col = if active {
                    COL_TEXT_PRIMARY
                } else {
                    COL_TEXT_SECONDARY
                };
                canvas.draw_line(cx - d, cy, cx + d, cy, s(1.3).max(1.1), col);
            }
            "delete_all" => {
                // Refined translucent ruby-glass destructive pill (vivid crimson on hover)
                if item.enabled {
                    let (fill, rim, txt) = if down {
                        (Rgba::hex(COL_DANGER, 0.85), Rgba::white(0.24), COL_TEXT_PRIMARY)
                    } else if active {
                        (Rgba::hex(COL_DANGER, 0.72), Rgba::hex(0xFF99A2, 0.45), COL_TEXT_PRIMARY)
                    } else {
                        (Rgba::hex(COL_DANGER, 0.22), Rgba::hex(0xFF8A94, 0.34), Rgba::hex(0xFF9AA3, 1.0))
                    };
                    canvas.fill_round_rect(item.rect.x, item.rect.y, item.rect.w, item.rect.h, r, fill);
                    canvas.stroke_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        s(1.0).max(1.0),
                        rim,
                    );
                    canvas.draw_text_line(
                        "一键清理全部录音",
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        s(11.0),
                        true,
                        txt,
                        TextAlign::Center,
                    );
                } else {
                    canvas.fill_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        COL_BTN_DISABLED,
                    );
                    canvas.draw_text_line(
                        "一键清理全部录音",
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        s(11.0),
                        true,
                        COL_TEXT_DISABLED,
                        TextAlign::Center,
                    );
                }
            }
            "delete" | "pause" => {
                if item.enabled {
                    let (top, bot) = if down {
                        (
                            Rgba::hex(shade_rgb(COL_ACCENT_TOP, 0.86), 0.96),
                            Rgba::hex(shade_rgb(COL_ACCENT_BOT, 0.84), 0.98),
                        )
                    } else if active {
                        (
                            Rgba::hex(shade_rgb(COL_ACCENT_TOP, 1.08), 0.98),
                            Rgba::hex(shade_rgb(COL_ACCENT_BOT, 1.05), 0.98),
                        )
                    } else {
                        (
                            Rgba::hex(COL_ACCENT_TOP, 0.94),
                            Rgba::hex(COL_ACCENT_BOT, 0.96),
                        )
                    };
                    canvas.fill_round_rect_vgrad(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        top,
                        bot,
                    );
                    canvas.stroke_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        s(1.0).max(1.0),
                        Rgba::white(0.24),
                    );
                } else {
                    canvas.fill_round_rect(
                        item.rect.x,
                        item.rect.y,
                        item.rect.w,
                        item.rect.h,
                        r,
                        COL_BTN_DISABLED,
                    );
                }
                let label = if item.name == "pause" {
                    if paused {
                        "继续".to_string()
                    } else {
                        "暂停".to_string()
                    }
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
                    s(10.5),
                    item.enabled,
                    if item.enabled {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_DISABLED
                    },
                    TextAlign::Center,
                );
            }
            _ => {
                let fill = if !item.enabled {
                    COL_BTN_DISABLED
                } else if down {
                    COL_BTN_PRESS
                } else if active {
                    COL_BTN_HOVER
                } else {
                    COL_BTN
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
                        COL_BTN_RIM,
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
                    s(10.5),
                    false,
                    if item.enabled {
                        COL_TEXT_PRIMARY
                    } else {
                        COL_TEXT_DISABLED
                    },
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
    state.scroll =
        crate::recordings_select::clamp_scroll(state.rows.len(), visible, state.scroll as i32);
}

fn paint_recordings_surface() {
    let guard = REC_STATE.lock().unwrap();
    if let Some(state) = guard.as_ref() {
        let layout = compute_rec_layout(state);
        REC_SURFACE.with(|slot| {
            if let Some(surf) = slot.borrow_mut().as_mut() {
                let _ = surf.resize(layout.width, layout.height, layout.shadow_pad, layout.radius);
                let _ = surf.paint(|canvas| {
                    draw_recordings_canvas(canvas, state, &layout);
                });
            }
        });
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
    let (icon_big, icon_small) = crate::win::tray::app_icons();
    register_with_icons(
        "KunSoundcoreWorkMicRecordings",
        Some(recordings_proc),
        icon_big,
        icon_small,
    );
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
            paint_recordings_surface();
            return;
        }
    }
    let (cx, cy) = anchor_center(None);
    let (work, dpi) = monitor_at(cx, cy);
    let mut state = RecState {
        owner: Some(owner),
        host_hwnd: 0,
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

    let pad = layout.shadow_pad;
    let x = ((work.left + work.right - layout.width) / 2).max(work.left);
    let y = ((work.top + work.bottom - layout.height) / 2).max(work.top);
    let rec_class = wide("KunSoundcoreWorkMicRecordings");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(rec_class.as_ptr()),
            w!("整理录音 · 录音豆麦克风"),
            WS_POPUP | WS_MINIMIZEBOX,
            x - pad,
            y - pad,
            layout.width + pad * 2,
            layout.height + pad * 2,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        if let Some(st) = REC_STATE.lock().unwrap().as_mut() {
            st.dpi = window_dpi(hwnd);
        }
        let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon_big.0 as isize));
        let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon_small.0 as isize));
        if let Ok(surf) =
            GlassSurface::attach(hwnd, x, y, layout.width, layout.height, pad, layout.radius)
        {
            let report = surf.report();
            crate::win::tray::log_line(&format!(
                "recordings composition glass live={} radius={:.1} dpi={}",
                report.live_backdrop, report.corner_radius, dpi
            ));
            REC_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
        }
        *REC_HWND.lock().unwrap() = hwnd.0 as isize;
        paint_recordings_surface();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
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
    paint_recordings_surface();
}

unsafe extern "system" fn recordings_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let (sx, sy) = screen_xy(lparam);
            let mut wr = RECT::default();
            let _ = GetWindowRect(hwnd, &mut wr);
            let pad = REC_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|s| scale_i(SHADOW_DIP, s.dpi))
                .unwrap_or(0);
            if sx >= wr.left + pad
                && sx < wr.right - pad
                && sy >= wr.top + pad
                && sy < wr.bottom - pad
            {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            paint_recordings_surface();
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_PREVIEW_PROGRESS => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            paint_recordings_surface();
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
            paint_recordings_surface();
            LRESULT(0)
        }
        WM_RECORDINGS_CHANGED => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            paint_recordings_surface();
            LRESULT(0)
        }
        WM_RECORDINGS => {
            let owner = REC_STATE
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|s| s.owner.clone());
            if let Some(owner) = owner {
                owner.lock().unwrap().handle_recordings_msg(wparam.0 == 1);
            }
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            paint_recordings_surface();
            LRESULT(0)
        }
        WM_COPYDATA => {
            if let Some((tag, payload)) = decode_copydata(lparam) {
                if tag == IPC_HOST_SNAPSHOT {
                    if let Some(snap) = HostSnapshot::from_json(&payload) {
                        let bridging = snap.state != "idle";
                        if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                            if let Some(owner) = state.owner.as_ref() {
                                owner.lock().unwrap().set_bridging(bridging);
                            }
                            reload_recordings(state);
                        }
                        paint_recordings_surface();
                    }
                }
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let mut changed = false;
            let mut start_track = false;
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                let layout = compute_rec_layout(state);
                let (x, y) = mouse_xy_inset(lparam, layout.shadow_pad);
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
                paint_recordings_surface();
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
            paint_recordings_surface();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut drag_window = false;
            {
                let mut guard = REC_STATE.lock().unwrap();
                if let Some(state) = guard.as_mut() {
                    let layout = compute_rec_layout(state);
                    let (x, y) = mouse_xy_inset(lparam, layout.shadow_pad);
                    let item = rec_item_at(&layout, x, y);
                    if item < 0 && y >= 0.0 && y < layout.header_h {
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
                paint_recordings_surface();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut btn_action: Option<&'static str> = None;
            let mut play_row: Option<(u32, u32)> = None;
            {
                let mut guard = REC_STATE.lock().unwrap();
                if let Some(state) = guard.as_mut() {
                    let layout = compute_rec_layout(state);
                    let (x, y) = mouse_xy_inset(lparam, layout.shadow_pad);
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
                paint_recordings_surface();
            } else {
                paint_recordings_surface();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                let visible = compute_rec_layout(state).visible;
                state.scroll = scroll_by(state.rows.len(), visible, state.scroll, wheel_rows(delta));
            }
            paint_recordings_surface();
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
                paint_recordings_surface();
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            let need_capture = REC_SURFACE.with(|slot| {
                slot.borrow().as_ref().map(|s| !s.live_backdrop).unwrap_or(false)
            });
            if need_capture {
                let mut wr = RECT::default();
                let _ = GetWindowRect(hwnd, &mut wr);
                let pad = REC_STATE
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|s| scale_i(SHADOW_DIP, s.dpi))
                    .unwrap_or(0);
                let _ = ShowWindow(hwnd, SW_HIDE);
                std::thread::sleep(std::time::Duration::from_millis(16));
                REC_SURFACE.with(|slot| {
                    if let Some(surf) = slot.borrow_mut().as_mut() {
                        let _ = surf.capture_screen_backdrop(wr.left + pad, wr.top + pad);
                    }
                });
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close_recordings_window(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let (host_hwnd, owner) = REC_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|s| (s.host_hwnd, s.owner.clone()))
                .unwrap_or((0, None));
            REC_SURFACE.with(|slot| *slot.borrow_mut() = None);
            *REC_HWND.lock().unwrap() = 0;
            REC_STATE.lock().unwrap().take();
            if host_hwnd != 0 {
                if let Some(owner) = owner {
                    owner.lock().unwrap().wait_preview_exit();
                }
                let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_REC_CLOSED, "");
                clear_app_icon_cache();
                PostQuitMessage(0);
            }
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
    host_hwnd: isize,
    notice: Notice,
    dpi: u32,
    width: i32,
    height: i32,
    shadow_pad: i32,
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

fn paint_toast_surface() {
    let snapshot = TOAST_STATE.lock().unwrap().as_ref().map(|st| {
        (
            st.notice.clone(),
            st.dpi,
            st.width,
            st.height,
            st.body_lines.clone(),
        )
    });
    if let Some((notice, dpi, width, height, body_lines)) = snapshot {
        TOAST_SURFACE.with(|slot| {
            if let Some(surf) = slot.borrow_mut().as_mut() {
                let _ = surf.paint(|canvas| {
                    let s = |v: f32| scale(v, dpi);
                    let pad = s(11.0);
                    let badge = s(22.0);
                    canvas.paint_top_sheen(dpi);
                    canvas.draw_bean_badge(
                        pad,
                        (height as f32 - badge) * 0.5,
                        badge,
                        &notice.tone,
                    );
                    let text_x = pad + badge + s(9.0);
                    let text_w = width as f32 - text_x - pad;
                    let title_h = s(15.0);
                    let body_h = body_lines.len() as f32 * s(14.0);
                    let total_h = title_h + if body_h > 0.0 { s(2.0) + body_h } else { 0.0 };
                    let top = (height as f32 - total_h) * 0.5;
                    canvas.draw_text_line(
                        &notice.title,
                        text_x,
                        top,
                        text_w,
                        title_h,
                        s(11.5),
                        true,
                        COL_TEXT_PRIMARY,
                        TextAlign::Left,
                    );
                    if !body_lines.is_empty() {
                        canvas.draw_wrapped_lines(
                            &body_lines,
                            text_x,
                            top + title_h + s(2.0),
                            text_w,
                            s(14.0),
                            s(10.0),
                            false,
                            COL_TEXT_SECONDARY,
                        );
                    }
                });
            }
        });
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
    let pad = s(11.0);
    let badge = s(22.0);
    let text_x = pad + badge + s(9.0);
    let width = scale_i(258.0, dpi);
    let max_text_w = (width as f32 - text_x - pad).max(s(110.0));
    let body_lines = if notice.body.is_empty() {
        Vec::new()
    } else {
        wrap_text_px(&notice.body, s(10.0), false, max_text_w)
    };
    let title_h = s(15.0);
    let body_h = body_lines.len() as f32 * s(14.0);
    let text_h = title_h + if body_h > 0.0 { s(2.0) + body_h } else { 0.0 };
    let height = (pad * 2.0 + text_h.max(badge)).ceil() as i32;
    let margin = scale_i(10.0, dpi);
    let shadow_pad = scale_i(16.0, dpi);
    let radius = s(TOAST_RADIUS_DIP);

    TOAST_STATE.lock().unwrap().replace(ToastState {
        host_hwnd: 0,
        notice: notice.clone(),
        dpi,
        width,
        height,
        shadow_pad,
        body_lines,
    });

    let tx = work.right - width - margin;
    let ty = work.bottom - height - margin;
    let toast_class = wide("KunSoundcoreWorkMicTrayToast");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(toast_class.as_ptr()),
            w!("录音豆麦克风"),
            WS_POPUP,
            tx - shadow_pad,
            ty - shadow_pad,
            width + shadow_pad * 2,
            height + shadow_pad * 2,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        *TOAST_HWND.lock().unwrap() = hwnd.0 as isize;
        if let Ok(surf) = GlassSurface::attach(hwnd, tx, ty, width, height, shadow_pad, radius) {
            TOAST_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
        }
        paint_toast_surface();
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
        WM_NCHITTEST => {
            let (sx, sy) = screen_xy(lparam);
            let mut wr = RECT::default();
            let _ = GetWindowRect(hwnd, &mut wr);
            let pad = TOAST_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|t| t.shadow_pad)
                .unwrap_or(0);
            if sx >= wr.left + pad
                && sx < wr.right - pad
                && sy >= wr.top + pad
                && sy < wr.bottom - pad
            {
                LRESULT(HTCLIENT as isize)
            } else {
                LRESULT(HTTRANSPARENT as isize)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            paint_toast_surface();
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TOAST_LIFE {
                hide_toast();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_CLOSE => {
            hide_toast();
            LRESULT(0)
        }
        WM_DESTROY => {
            let host_hwnd = TOAST_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|t| t.host_hwnd)
                .unwrap_or(0);
            let _ = KillTimer(hwnd, TIMER_TOAST_LIFE);
            TOAST_SURFACE.with(|slot| *slot.borrow_mut() = None);
            *TOAST_HWND.lock().unwrap() = 0;
            TOAST_STATE.lock().unwrap().take();
            if host_hwnd != 0 {
                let _ = send_ipc(HWND(host_hwnd as *mut _), IPC_TOAST_CLOSED, "");
                PostQuitMessage(0);
            }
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
    let force_long = matches!(mode, "panel-long" | "both-long");
    let real_mic = crate::win::mic::default_recording_name();
    let sample_mic = if force_long || real_mic.contains("读不到") {
        "麦克风阵列 (3- 适用于数字麦克风的英特尔® 智音技术)".to_string()
    } else {
        real_mic
    };

    if mode == "idle-bench" {
        let _mics = crate::win::mic::read();
        show_toast(&crate::tray_model::started(), None);
        let start = std::time::Instant::now();
        unsafe {
            let mut msg = MSG::default();
            while start.elapsed() < std::time::Duration::from_millis(duration_ms.max(500) as u64) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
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

    let show_panel_win = matches!(mode, "panel" | "panel-long" | "both" | "both-long");
    let show_rec_win = matches!(
        mode,
        "recordings" | "recordings-preview" | "recordings-bridging" | "both" | "both-long"
    );
    let with_preview = mode == "recordings-preview";
    let rec_bridging = mode == "recordings-bridging";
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
        let pad = layout.shadow_pad;
        let x = work.left + scale_i(96.0, dpi);
        let y = work.top + scale_i(110.0, dpi);
        PANEL_STATE.lock().unwrap().replace(PanelState {
            owner: None,
            host_hwnd: 0,
            snapshot: HostSnapshot::default(),
            system_mic: String::new(),
            model,
            layout: layout.clone(),
            cmd: String::new(),
            can_dismiss: false,
            preview_only: true,
            anchor: None,
            x,
            edge: y,
            grow_up: false,
            hover: -1,
            pressed: -1,
            tracking_leave: false,
            tick_count: 0,
        });
        let panel_class = wide(PANEL_CLASS);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP,
                PCWSTR(panel_class.as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP,
                x - pad,
                y - pad,
                layout.width + pad * 2,
                layout.height + pad * 2,
                None,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            if let Ok(surf) =
                GlassSurface::attach(hwnd, x, y, layout.width, layout.height, pad, layout.radius)
            {
                PANEL_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
            }
            *PANEL_HWND.lock().unwrap() = hwnd.0 as isize;
            paint_panel_surface();
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = InvalidateRect(hwnd, None, false);
            hwnds.push(hwnd);
        }
    }

    if show_rec_win {
        let (icon_big, icon_small) = crate::win::tray::app_icons();
        register_with_icons(
            "KunSoundcoreWorkMicRecordings",
            Some(recordings_proc),
            icon_big,
            icon_small,
        );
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
        let summary = if rec_bridging {
            "桥接中：先停止桥接再整理或试听。".to_string()
        } else {
            crate::tray_model::total_label(&rows)
        };
        let state = RecState {
            owner: None,
            host_hwnd: 0,
            rows,
            status: String::new(),
            summary,
            checked,
            bridging: rec_bridging,
            busy: false,
            listed: true,
            preview,
            scroll: 0,
            dpi,
            hover_item: -1,
            pressed_item: -1,
            hover_row: -1,
            hover_play: -1,
            down_row_zone: "none",
            down_row_index: -1,
            tracking_leave: false,
        };
        let layout = compute_rec_layout(&state);
        let pad = layout.shadow_pad;
        REC_STATE.lock().unwrap().replace(state);
        let x = if show_panel_win {
            work.left + scale_i(96.0 + PANEL_DIP_W + 32.0, dpi)
        } else {
            (work.left + work.right - layout.width) / 2
        };
        let y = work.top + scale_i(72.0, dpi);
        let rec_class = wide("KunSoundcoreWorkMicRecordings");
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP,
                PCWSTR(rec_class.as_ptr()),
                w!("整理录音 · 录音豆麦克风"),
                WS_POPUP | WS_MINIMIZEBOX,
                x - pad,
                y - pad,
                layout.width + pad * 2,
                layout.height + pad * 2,
                None,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            if !icon_big.0.is_null() {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon_big.0 as isize));
            }
            if !icon_small.0.is_null() {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    WPARAM(ICON_SMALL as usize),
                    LPARAM(icon_small.0 as isize),
                );
            }
            if let Ok(surf) =
                GlassSurface::attach(hwnd, x, y, layout.width, layout.height, pad, layout.radius)
            {
                REC_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
            }
            *REC_HWND.lock().unwrap() = hwnd.0 as isize;
            paint_recordings_surface();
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
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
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


// ============================================================================
// On-Demand Child Process Entrypoints (--ui-panel, --ui-recordings, --ui-toast)
// ============================================================================

pub fn run_ui_panel(host_hwnd: isize, icon: Option<RECT>) -> i32 {
    enable_dpi_awareness();
    let snapshot = std::env::var(ENV_HOST_STATE)
        .ok()
        .and_then(|s| HostSnapshot::from_json(&s))
        .unwrap_or_default();
    let mut system_mic = snapshot.system_mic.clone();
    let empty_prev = PanelModel {
        state: snapshot.state.clone(),
        notice: snapshot.notice.clone(),
        elapsed: String::new(),
        mic: String::new(),
        mic_options: None,
        default_mic: String::new(),
        auto_clean: snapshot.auto_clean,
    };
    let model = build_child_panel_model(&snapshot, &empty_prev, &mut system_mic, host_hwnd, true);

    register(PANEL_CLASS, Some(panel_proc));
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
        owner: None,
        host_hwnd,
        snapshot,
        system_mic,
        model,
        layout: layout.clone(),
        cmd: String::new(),
        can_dismiss: false,
        preview_only: false,
        anchor: icon,
        x,
        edge,
        grow_up,
        hover: -1,
        pressed: -1,
        tracking_leave: false,
        tick_count: 0,
    });

    let pad = layout.shadow_pad;
    let class_name = wide(PANEL_CLASS);
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(class_name.as_ptr()),
            w!("录音豆麦克风"),
            WS_POPUP,
            x - pad,
            y - pad,
            layout.width + pad * 2,
            layout.height + pad * 2,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        if hwnd.0.is_null() {
            return 2;
        }
        *PANEL_HWND.lock().unwrap() = hwnd.0 as isize;
        if let Ok(surf) =
            GlassSurface::attach(hwnd, x, y, layout.width, layout.height, pad, layout.radius)
        {
            let report = surf.report();
            log_line(&format!(
                "panel composition glass live={} radius={:.1} dpi={}",
                report.live_backdrop, report.corner_radius, dpi
            ));
            PANEL_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
        }
        paint_panel_surface();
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
        install_panel_hook();
        let _ = SetTimer(hwnd, TIMER_PANEL_TICK, 500, None);
        // Short 120ms focus-handoff grace avoids spurious WA_INACTIVE on child spawn / second-launch.
        let _ = SetTimer(hwnd, TIMER_ENABLE_DISMISS, 120, None);
        if host_hwnd != 0 {
            let _ = send_ipc(
                HWND(host_hwnd as *mut _),
                IPC_PANEL_READY,
                &(hwnd.0 as isize).to_string(),
            );
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        remove_panel_hook();
        PANEL_SURFACE.with(|slot| *slot.borrow_mut() = None);
        *PANEL_HWND.lock().unwrap() = 0;
        PANEL_STATE.lock().unwrap().take();
    }
    0
}

pub fn run_ui_recordings(host_hwnd: isize) -> i32 {
    enable_dpi_awareness();
    let snapshot = std::env::var(ENV_HOST_STATE)
        .ok()
        .and_then(|s| HostSnapshot::from_json(&s))
        .unwrap_or_default();
    let bridging = snapshot.state != "idle";
    let owner = TrayHandle::new_for_recordings(host_hwnd, bridging);

    let (icon_big, icon_small) = app_icons();
    register_with_icons(
        "KunSoundcoreWorkMicRecordings",
        Some(recordings_proc),
        icon_big,
        icon_small,
    );
    let (cx, cy) = anchor_center(None);
    let (work, dpi) = monitor_at(cx, cy);
    let mut state = RecState {
        owner: Some(owner.clone()),
        host_hwnd,
        rows: Vec::new(),
        status: String::new(),
        summary: String::new(),
        checked: HashSet::new(),
        bridging,
        busy: false,
        listed: false,
        preview: None,
        scroll: 0,
        dpi,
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

    let pad = layout.shadow_pad;
    let x = ((work.left + work.right - layout.width) / 2).max(work.left);
    let y = ((work.top + work.bottom - layout.height) / 2).max(work.top);
    let rec_class = wide("KunSoundcoreWorkMicRecordings");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(rec_class.as_ptr()),
            w!("整理录音 · 录音豆麦克风"),
            WS_POPUP | WS_MINIMIZEBOX,
            x - pad,
            y - pad,
            layout.width + pad * 2,
            layout.height + pad * 2,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        if hwnd.0.is_null() {
            return 2;
        }
        owner.lock().unwrap().set_rec_hwnd(hwnd.0 as isize);
        if let Some(st) = REC_STATE.lock().unwrap().as_mut() {
            st.dpi = window_dpi(hwnd);
        }
        if !icon_big.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(icon_big.0 as isize),
            );
        }
        if !icon_small.0.is_null() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(icon_small.0 as isize),
            );
        }
        if let Ok(surf) =
            GlassSurface::attach(hwnd, x, y, layout.width, layout.height, pad, layout.radius)
        {
            let report = surf.report();
            log_line(&format!(
                "recordings composition glass live={} radius={:.1} dpi={}",
                report.live_backdrop, report.corner_radius, dpi
            ));
            REC_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
        }
        *REC_HWND.lock().unwrap() = hwnd.0 as isize;
        paint_recordings_surface();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        if host_hwnd != 0 {
            let _ = send_ipc(
                HWND(host_hwnd as *mut _),
                IPC_REC_READY,
                &(hwnd.0 as isize).to_string(),
            );
        }
        if !bridging {
            owner.lock().unwrap().refresh_recordings();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    0
}

pub fn run_ui_toast(host_hwnd: isize, anchor: Option<RECT>) -> i32 {
    enable_dpi_awareness();
    let Some(notice) = std::env::var(ENV_TOAST_JSON)
        .ok()
        .and_then(|s| notice_from_json(&s))
    else {
        return 0;
    };
    if !notice.toast || notice.title.is_empty() {
        return 0;
    }
    register("KunSoundcoreWorkMicTrayToast", Some(toast_proc));
    let (cx, cy) = anchor_center(anchor);
    let (work, dpi) = monitor_at(cx, cy);
    let s = |v: f32| scale(v, dpi);
    let pad = s(11.0);
    let badge = s(22.0);
    let text_x = pad + badge + s(9.0);
    let width = scale_i(258.0, dpi);
    let max_text_w = (width as f32 - text_x - pad).max(s(110.0));
    let body_lines = if notice.body.is_empty() {
        Vec::new()
    } else {
        wrap_text_px(&notice.body, s(10.0), false, max_text_w)
    };
    let title_h = s(15.0);
    let body_h = body_lines.len() as f32 * s(14.0);
    let text_h = title_h + if body_h > 0.0 { s(2.0) + body_h } else { 0.0 };
    let height = (pad * 2.0 + text_h.max(badge)).ceil() as i32;
    let margin = scale_i(10.0, dpi);
    let shadow_pad = scale_i(16.0, dpi);
    let radius = s(TOAST_RADIUS_DIP);

    TOAST_STATE.lock().unwrap().replace(ToastState {
        host_hwnd,
        notice: notice.clone(),
        dpi,
        width,
        height,
        shadow_pad,
        body_lines,
    });

    let tx = work.right - width - margin;
    let ty = work.bottom - height - margin;
    let toast_class = wide("KunSoundcoreWorkMicTrayToast");
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(toast_class.as_ptr()),
            w!("录音豆麦克风"),
            WS_POPUP,
            tx - shadow_pad,
            ty - shadow_pad,
            width + shadow_pad * 2,
            height + shadow_pad * 2,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        if hwnd.0.is_null() {
            return 2;
        }
        *TOAST_HWND.lock().unwrap() = hwnd.0 as isize;
        if let Ok(surf) = GlassSurface::attach(hwnd, tx, ty, width, height, shadow_pad, radius) {
            TOAST_SURFACE.with(|slot| *slot.borrow_mut() = Some(surf));
        }
        paint_toast_surface();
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
        let _ = SetTimer(hwnd, TIMER_TOAST_LIFE, toast_life_ms(&notice), None);
        if host_hwnd != 0 {
            let _ = send_ipc(
                HWND(host_hwnd as *mut _),
                IPC_TOAST_READY,
                &(hwnd.0 as isize).to_string(),
            );
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    0
}
