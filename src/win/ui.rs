//! Glass control panel and recordings window.

#![cfg(windows)]

use crate::tray_instance::PANEL_CLASS;
use crate::tray_model::{state_view, Notice, RecordingRow, TITLE};
use crate::version;
use crate::win::tray::TrayHandle;
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMSBT_TRANSIENTWINDOW,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK,
    FW_BOLD, FW_NORMAL, HBRUSH, HFONT, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    LoadCursorW, PostQuitMessage, RegisterClassExW, SetWindowPos, ShowWindow, TranslateMessage,
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, HCURSOR, IDC_ARROW, MSG, SWP_NOZORDER,
    SW_SHOW, WM_DESTROY, WM_LBUTTONUP, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};

#[derive(Clone)]
pub struct PanelModel {
    pub state: String,
    pub notice: Option<Notice>,
    pub elapsed: String,
    pub mic: String,
    pub default_mic: String,
    pub auto_clean: bool,
}

pub fn apply_glass(hwnd: HWND) {
    unsafe {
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
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            4,
        );
    }
}

fn font(size: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Microsoft YaHei UI"),
        )
    }
}

fn text(hdc: windows::Win32::Graphics::Gdi::HDC, font: HFONT, value: &str, rect: RECT, color: u32) {
    unsafe {
        let old = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(color));
        let mut wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let mut rect = rect;
        DrawTextW(
            hdc,
            &mut wide,
            &mut rect,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        SelectObject(hdc, old);
    }
}

fn text_wrap(hdc: windows::Win32::Graphics::Gdi::HDC, font: HFONT, value: &str, rect: RECT, color: u32) {
    unsafe {
        let old = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(color));
        let mut wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let mut rect = rect;
        DrawTextW(hdc, &mut wide, &mut rect, DT_WORDBREAK | DT_END_ELLIPSIS);
        SelectObject(hdc, old);
    }
}

fn fill(hdc: windows::Win32::Graphics::Gdi::HDC, rect: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(brush);
    }
}

pub struct PanelWindow {
    pub hwnd: HWND,
}

impl PanelWindow {
    pub fn show(owner: Arc<Mutex<TrayHandle>>, x: i32, y: i32) -> String {
        register(PANEL_CLASS, Some(panel_proc));
        let model = owner.lock().unwrap().panel_model();
        PANEL_STATE.lock().unwrap().replace(PanelState {
            owner: owner.clone(),
            model,
            cmd: String::new(),
        });
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(wide(PANEL_CLASS).as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                280,
                330,
                None,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            apply_glass(hwnd);
            ShowWindow(hwnd, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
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

struct PanelState {
    owner: Arc<Mutex<TrayHandle>>,
    model: PanelModel,
    cmd: String,
}

static PANEL_STATE: Mutex<Option<PanelState>> = Mutex::new(None);
static REC_STATE: Mutex<Option<RecState>> = Mutex::new(None);

struct RecState {
    owner: Arc<Mutex<TrayHandle>>,
    rows: Vec<RecordingRow>,
    status: String,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn register(name: &str, proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>) {
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or(HCURSOR::default()),
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR(wide(name).as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&class);
    }
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            fill(hdc, rect, 0x001C1412);
            let model = PANEL_STATE
                .lock()
                .unwrap()
                .as_ref()
                .map(|state| state.model.clone())
                .unwrap_or(PanelModel {
                    state: "idle".into(),
                    notice: None,
                    elapsed: String::new(),
                    mic: String::new(),
                    default_mic: String::new(),
                    auto_clean: true,
                });
            let view = state_view(&model.state);
            let title_font = font(13, false);
            let head_font = font(16, true);
            let body_font = font(13, false);
            text(hdc, title_font, TITLE, RECT { left: 52, top: 12, right: 180, bottom: 30 }, 0x00D6D2C8);
            text(
                hdc,
                title_font,
                &version::label(false),
                RECT { left: 150, top: 12, right: 268, bottom: 30 },
                0x00A8A296,
            );
            text(hdc, head_font, view.headline, RECT { left: 52, top: 30, right: 268, bottom: 52 }, 0x00FFFFFF);
            text_wrap(hdc, body_font, view.hint, RECT { left: 16, top: 70, right: 264, bottom: 110 }, 0x00D6D2C8);
            fill(hdc, RECT { left: 16, top: 118, right: 264, bottom: 150 }, 0x00FF6B2F);
            text(hdc, body_font, view.button, RECT { left: 16, top: 118, right: 264, bottom: 150 }, 0x00FFFFFF);
            text(hdc, body_font, "麦克风", RECT { left: 16, top: 160, right: 90, bottom: 186 }, 0x00D6D2C8);
            text(hdc, body_font, "录音豆", RECT { left: 100, top: 160, right: 170, bottom: 186 }, 0x00FFFFFF);
            text(
                hdc,
                body_font,
                "系统麦克风",
                RECT { left: 176, top: 160, right: 264, bottom: 186 },
                0x00D6D2C8,
            );
            text(
                hdc,
                body_font,
                "当前默认录音设备",
                RECT { left: 16, top: 192, right: 264, bottom: 210 },
                0x00A8A296,
            );
            text_wrap(
                hdc,
                body_font,
                &model.default_mic,
                RECT { left: 16, top: 210, right: 264, bottom: 246 },
                0x00FFFFFF,
            );
            text(
                hdc,
                body_font,
                "停后删录音",
                RECT { left: 16, top: 238, right: 100, bottom: 264 },
                0x00D6D2C8,
            );
            text(
                hdc,
                body_font,
                if model.auto_clean { "开" } else { "关" },
                RECT { left: 120, top: 238, right: 180, bottom: 264 },
                0x00FFFFFF,
            );
            text(
                hdc,
                body_font,
                "整理录音    声音设置    退出",
                RECT { left: 16, top: 286, right: 264, bottom: 314 },
                0x00D6D2C8,
            );
            let _ = DeleteObject(title_font);
            let _ = DeleteObject(head_font);
            let _ = DeleteObject(body_font);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
            let mut state = PANEL_STATE.lock().unwrap();
            if let Some(panel) = state.as_mut() {
                if (118..150).contains(&y) {
                    if panel.model.state == "idle" {
                        panel.owner.lock().unwrap().start();
                    } else {
                        panel.owner.lock().unwrap().stop();
                    }
                    panel.model = panel.owner.lock().unwrap().panel_model();
                } else if (160..186).contains(&y) && x >= 100 {
                    let target = if x < 176 { "bean" } else { "system" };
                    panel.owner.lock().unwrap().switch_mic(target);
                    panel.model = panel.owner.lock().unwrap().panel_model();
                } else if (238..264).contains(&y) && x >= 110 {
                    let next = !panel.model.auto_clean;
                    panel.owner.lock().unwrap().set_auto_clean(next);
                    panel.model = panel.owner.lock().unwrap().panel_model();
                } else if (286..314).contains(&y) {
                    panel.cmd = if x < 100 {
                        "recordings".into()
                    } else if x < 190 {
                        "settings".into()
                    } else {
                        "exit".into()
                    };
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn show_recordings(owner: Arc<Mutex<TrayHandle>>) {
    register("KunSoundcoreWorkMicRecordings", Some(recordings_proc));
    let rows = owner.lock().unwrap().recording_rows();
    let status = owner.lock().unwrap().recording_status();
    REC_STATE.lock().unwrap().replace(RecState {
        owner: owner.clone(),
        rows,
        status,
    });
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(wide("KunSoundcoreWorkMicRecordings").as_ptr()),
            w!("豆里的录音"),
            WS_POPUP | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            380,
            520,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        apply_glass(hwnd);
        let _ = SetWindowPos(hwnd, None, 240, 120, 380, 520, SWP_NOZORDER);
        ShowWindow(hwnd, SW_SHOW);
    }
}

unsafe extern "system" fn recordings_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            fill(hdc, rect, 0x001C1412);
            let title_font = font(16, true);
            let body_font = font(13, false);
            text(
                hdc,
                title_font,
                "豆里的录音",
                RECT { left: 16, top: 12, right: 240, bottom: 40 },
                0x00FFFFFF,
            );
            let state = REC_STATE.lock().unwrap();
            if let Some(state) = state.as_ref() {
                text_wrap(
                    hdc,
                    body_font,
                    &state.status,
                    RECT { left: 16, top: 44, right: 364, bottom: 76 },
                    0x00D6D2C8,
                );
                for (index, row) in state.rows.iter().take(8).enumerate() {
                    let top = 80 + index as i32 * 34;
                    let label = format!("{}  {}{}", row.when, row.length, if row.mic { "  麦克风" } else { "" });
                    text(
                        hdc,
                        body_font,
                        &label,
                        RECT { left: 16, top, right: 300, bottom: top + 28 },
                        0x00FFFFFF,
                    );
                    if !row.open {
                        text(
                            hdc,
                            body_font,
                            "播放",
                            RECT { left: 310, top, right: 360, bottom: top + 28 },
                            0x00FF6B2F,
                        );
                    }
                }
            }
            text_wrap(
                hdc,
                body_font,
                crate::tray_model::preview_hint(),
                RECT { left: 16, top: 368, right: 364, bottom: 424 },
                0x00A8A296,
            );
            text(
                hdc,
                body_font,
                "刷新",
                RECT { left: 300, top: 12, right: 360, bottom: 40 },
                0x00FFFFFF,
            );
            let _ = DeleteObject(title_font);
            let _ = DeleteObject(body_font);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
            if (12..40).contains(&y) && x >= 300 {
                if let Some(state) = REC_STATE.lock().unwrap().as_ref() {
                    state.owner.lock().unwrap().refresh_recordings();
                }
            } else if (80..360).contains(&y) {
                let index = ((y - 80) / 34) as usize;
                if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                    if let Some(row) = state.rows.get(index) {
                        if !row.open {
                            state
                                .owner
                                .lock()
                                .unwrap()
                                .preview(row.file_id, row.duration_ms);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[allow(dead_code)]
fn _center() {
    let _ = DT_CENTER;
}
