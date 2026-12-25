//! Glass control panel and recordings window.

#![cfg(windows)]

use crate::recordings_select::{
    can_manage, delete_all_ids, delete_selected_ids, key_scroll_rows, retain_selectable, row_at,
    scroll_by, select_all, select_mic, selected_rows, toggle_checked, wheel_rows, ROW_HEIGHT,
    ROW_TOP, VISIBLE_ROWS,
};
use crate::tray_instance::PANEL_CLASS;
use crate::preview::PreviewSnapshot;
use crate::tray_model::{
    auto_clean_from_click, delete_prompt, preview_hint, preview_outcome_text, preview_pace,
    preview_status, state_view, Notice, RecordingRow, STEPS, TITLE,
};
use crate::version;
use crate::win::glass::{apply_glass, Surface};
use crate::win::tray::TrayHandle;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, IsIconic, IsWindow, KillTimer,
    LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow,
    SetTimer, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HCURSOR, IDC_ARROW, IDYES, MB_DEFBUTTON2,
    MB_ICONWARNING, MB_YESNO, MSG, MSLLHOOKSTRUCT, SW_RESTORE,
    SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WH_MOUSE_LL,
    WM_ACTIVATE, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_CAPTION,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_VISIBLE,
};

const PANEL_W: i32 = 300;
const PANEL_H: i32 = 348;
const REC_W: i32 = 380;
const REC_H: i32 = 520;

#[derive(Clone)]
pub struct PanelModel {
    pub state: String,
    pub notice: Option<Notice>,
    pub elapsed: String,
    pub mic: String,
    pub default_mic: String,
    pub auto_clean: bool,
}

pub struct PanelWindow {
    pub hwnd: HWND,
}

impl PanelWindow {
    pub fn show(owner: Arc<Mutex<TrayHandle>>, tray: HWND, icon: Option<RECT>) -> String {
        register(PANEL_CLASS, Some(panel_proc));
        let model = owner.lock().unwrap().panel_model();
        PANEL_STATE.lock().unwrap().replace(PanelState {
            owner: owner.clone(),
            model,
            cmd: String::new(),
            can_dismiss: false,
            anchor: icon,
        });
        let (x, y) = panel_origin(icon);
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                PCWSTR(wide(PANEL_CLASS).as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                PANEL_W,
                PANEL_H,
                tray,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            *PANEL_HWND.lock().unwrap() = hwnd.0 as isize;
            let report = apply_glass(hwnd, PANEL_W, PANEL_H);
            crate::win::tray::log_line(&format!(
                "panel glass backdrop={} frame={}",
                report.system_backdrop, report.frame_extended
            ));
            paint_panel(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
            install_panel_hook();
            let _ = SetTimer(hwnd, 1, 500, None);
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

struct PanelState {
    owner: Arc<Mutex<TrayHandle>>,
    model: PanelModel,
    cmd: String,
    can_dismiss: bool,
    anchor: Option<RECT>,
}

static PANEL_STATE: Mutex<Option<PanelState>> = Mutex::new(None);
static PANEL_HWND: Mutex<isize> = Mutex::new(0);
static PANEL_HOOK: Mutex<isize> = Mutex::new(0);
static TOAST_HWND: Mutex<isize> = Mutex::new(0);
static REC_STATE: Mutex<Option<RecState>> = Mutex::new(None);
static REC_HWND: Mutex<isize> = Mutex::new(0);
const WM_PREVIEW_DONE: u32 = 0x8000 + 20;
const WM_PREVIEW_PROGRESS: u32 = 0x8000 + 21;
const WM_ENABLE_DISMISS: u32 = 0x8000 + 22;
const WM_CLICKED_OUTSIDE: u32 = 0x8000 + 23;
const WM_PANEL_REFRESH: u32 = 0x8000 + 24;
const WM_RECORDINGS_CHANGED: u32 = 0x8000 + 25;
static PREVIEW_RESULT: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

struct RecState {
    owner: Arc<Mutex<TrayHandle>>,
    rows: Vec<RecordingRow>,
    status: String,
    summary: String,
    checked: HashSet<u32>,
    bridging: bool,
    busy: bool,
    listed: bool,
    previewing: bool,
    preview: Option<PreviewSnapshot>,
    scroll: usize,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn register(name: &str, proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>) {
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or(HCURSOR::default()),
            lpszClassName: PCWSTR(wide(name).as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&class);
    }
}

fn paint_glass_base(surface: &mut Surface) {
    surface.fill_round(0, 0, surface.width, surface.height, 16, [18, 20, 28, 176]);
    surface.stroke_round(0, 0, surface.width, surface.height, 16, [255, 255, 255, 96]);
}

fn paint_panel(hwnd: HWND) {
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
    let (tone, headline, hint) = if model.state == "idle" {
        if let Some(notice) = model.notice.as_ref().filter(|item| item.sticky) {
            (notice.tone.as_str(), notice.title.as_str(), notice.body.as_str())
        } else {
            (view.tone, view.headline, view.hint)
        }
    } else {
        (view.tone, view.headline, view.hint)
    };
    let rgb = crate::tray_model::tone_rgb(tone);
    let tone_color = [
        ((rgb >> 16) & 0xFF) as u8,
        ((rgb >> 8) & 0xFF) as u8,
        (rgb & 0xFF) as u8,
        255,
    ];
    let mut surface = Surface::new(PANEL_W, PANEL_H);
    paint_glass_base(&mut surface);
    surface.fill_round(16, 16, 28, 28, 14, tone_color);
    surface.text(TITLE, 54, 18, 13.0, [210, 214, 224, 255]);
    surface.text(&version::label(false), 168, 16, 11.0, [150, 156, 170, 255]);
    surface.text(headline, 54, 36, 16.0, [255, 255, 255, 255]);
    if !model.elapsed.is_empty() {
        surface.text(&model.elapsed, PANEL_W - 72, 36, 13.0, [210, 214, 224, 255]);
    }
    for index in 0..3 {
        let color = if (index as i32) < view.step {
            tone_color
        } else {
            [70, 74, 86, 255]
        };
        surface.fill_round(16 + index * 90, 64, 82, 4, 2, color);
        surface.text(
            STEPS[index as usize],
            16 + index * 90,
            72,
            12.0,
            if (index as i32) < view.step {
                [255, 255, 255, 255]
            } else {
                [150, 156, 170, 255]
            },
        );
    }
    surface.text_wrapped(hint, 16, 100, 12.0, (PANEL_W - 32) as f32, 16, [198, 202, 214, 255]);
    let button = if view.button_primary {
        [47, 107, 255, 230]
    } else {
        [56, 60, 74, 220]
    };
    surface.fill_round(16, 136, PANEL_W - 32, 32, 8, button);
    surface.text(view.button, 110, 144, 14.0, [255, 255, 255, 255]);
    surface.text("麦克风", 16, 184, 13.0, [198, 202, 214, 255]);
    surface.fill_round(116, 178, 168, 28, 8, [50, 54, 68, 220]);
    let bean_on = model.mic == "bean";
    if bean_on {
        surface.fill_round(118, 180, 82, 24, 6, [90, 96, 112, 230]);
    } else {
        surface.fill_round(202, 180, 80, 24, 6, [90, 96, 112, 230]);
    }
    surface.text("录音豆", 132, 184, 12.0, [255, 255, 255, 255]);
    surface.text("系统麦克风", 196, 184, 12.0, [198, 202, 214, 255]);
    surface.text("当前默认录音设备", 16, 216, 12.0, [160, 166, 180, 255]);
    surface.text_wrapped(
        &model.default_mic,
        16,
        234,
        13.0,
        (PANEL_W - 32) as f32,
        16,
        [255, 255, 255, 255],
    );
    surface.text("停后删录音", 16, 268, 13.0, [198, 202, 214, 255]);
    surface.fill_round(116, 262, 168, 28, 8, [50, 54, 68, 220]);
    if model.auto_clean {
        surface.fill_round(118, 264, 82, 24, 6, [90, 96, 112, 230]);
    } else {
        surface.fill_round(202, 264, 80, 24, 6, [90, 96, 112, 230]);
    }
    surface.text("开", 148, 268, 12.0, [255, 255, 255, 255]);
    surface.text("关", 224, 268, 12.0, [198, 202, 214, 255]);
    surface.text("整理录音", 28, 312, 12.0, [198, 202, 214, 255]);
    surface.text("声音设置", 118, 312, 12.0, [198, 202, 214, 255]);
    surface.text("退出", 230, 312, 12.0, [198, 202, 214, 255]);
    surface.present(hwnd);
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            validate_paint(hwnd, || paint_panel(hwnd));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
            let mut state = PANEL_STATE.lock().unwrap();
            if let Some(panel) = state.as_mut() {
                if (136..168).contains(&y) {
                    if panel.model.state == "idle" {
                        panel.owner.lock().unwrap().start();
                    } else {
                        panel.owner.lock().unwrap().stop();
                    }
                    panel.model = panel.owner.lock().unwrap().panel_model();
                } else if (178..206).contains(&y) && x >= 116 {
                    let target = if x < 200 { "bean" } else { "system" };
                    panel.owner.lock().unwrap().switch_mic(target);
                    panel.model = panel.owner.lock().unwrap().panel_model();
                } else if (262..290).contains(&y) && x >= 116 {
                    let next = auto_clean_from_click(x, 200);
                    panel.owner.lock().unwrap().set_auto_clean(next);
                    panel.model = panel.owner.lock().unwrap().panel_model();
                } else if (304..336).contains(&y) {
                    panel.cmd = if x < 100 {
                        "recordings".into()
                    } else if x < 200 {
                        "settings".into()
                    } else {
                        "exit".into()
                    };
                    let _ = DestroyWindow(hwnd);
                }
            }
            paint_panel(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u32 == 0x1B {
                close_panel();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            refresh_panel_model();
            paint_panel(hwnd);
            LRESULT(0)
        }
        WM_PANEL_REFRESH => {
            refresh_panel_model();
            paint_panel(hwnd);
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
            if (wparam.0 as u32 & 0xFFFF) == WA_INACTIVE && panel_can_dismiss() {
                close_panel();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, 1);
            remove_panel_hook();
            *PANEL_HWND.lock().unwrap() = 0;
            if let Ok(tray) = windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                PCWSTR(wide(crate::tray_instance::WINDOW_CLASS).as_ptr()),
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

fn reload_recordings(state: &mut RecState) {
    let owner = state.owner.lock().unwrap();
    state.rows = owner.recording_rows();
    state.status = owner.rec_status.clone();
    state.summary = owner.recording_status();
    state.bridging = owner.state != "idle";
    state.busy = owner.rec_busy;
    state.listed = owner.recordings_listed();
    state.previewing = owner.preview_snapshot().is_some();
    state.preview = owner.preview_snapshot();
    drop(owner);
    retain_selectable(&state.rows, &mut state.checked);
    state.scroll = crate::recordings_select::clamp_scroll(state.rows.len(), VISIBLE_ROWS, state.scroll as i32);
}

fn validate_paint(hwnd: HWND, draw: impl FnOnce()) {
    unsafe {
        let mut ps = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
        let _ = windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
        draw();
        let _ = windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
    }
}

fn paint_recordings(hwnd: HWND) {
    let snapshot = REC_STATE.lock().unwrap().as_ref().map(|state| {
        (
            state.rows.clone(),
            state.status.clone(),
            state.summary.clone(),
            state.checked.clone(),
            state.bridging,
            state.busy,
            state.listed,
            state.previewing,
            state.preview.clone(),
            state.scroll,
        )
    });
    let mut surface = Surface::new(REC_W, REC_H);
    paint_glass_base(&mut surface);
    surface.text("豆里的录音", 16, 16, 16.0, [255, 255, 255, 255]);
    surface.fill_round(REC_W - 80, 14, 64, 28, 8, [56, 60, 74, 220]);
    surface.text("刷新", REC_W - 64, 20, 13.0, [255, 255, 255, 255]);
    if let Some((rows, status, summary, checked, bridging, busy, listed, _previewing, preview, scroll)) = snapshot {
        let idle = can_manage(bridging, busy, preview.is_some());
        let _ = (bridging, busy, listed);
        surface.text_wrapped(&summary, 16, 50, 12.0, (REC_W - 32) as f32, 16, [198, 202, 214, 255]);
        surface.fill_round(16, 78, REC_W - 32, 250, 10, [28, 32, 44, 140]);
        for (index, row) in rows.iter().skip(scroll).take(VISIBLE_ROWS).enumerate() {
            let y = ROW_TOP + index as i32 * ROW_HEIGHT;
            let playing = preview.as_ref().map(|snap| snap.file_id == row.file_id).unwrap_or(false);
            if playing {
                surface.fill_round(20, y + 8, 3, 18, 1, [47, 107, 255, 255]);
            }
            if row.open {
                surface.fill_round(28, y + 8, 16, 16, 3, [70, 74, 86, 220]);
            } else if checked.contains(&row.file_id) {
                surface.fill_round(28, y + 8, 16, 16, 3, [47, 107, 255, 230]);
            } else {
                surface.stroke_round(28, y + 8, 16, 16, 3, [180, 186, 198, 255]);
            }
            surface.text(&row.when, 54, y + 8, 13.0, [255, 255, 255, 255]);
            surface.text(&row.length, 170, y + 8, 12.0, [198, 202, 214, 255]);
            if !row.open && idle {
                surface.fill_round(250, y + 6, 40, 22, 6, [56, 60, 74, 220]);
                surface.text("播放", 256, y + 10, 12.0, [255, 255, 255, 255]);
            }
            if row.mic {
                surface.fill_round(300, y + 6, 50, 20, 10, [31, 170, 89, 230]);
                surface.text("麦克风", 306, y + 9, 11.0, [255, 255, 255, 255]);
            } else if row.open {
                surface.fill_round(300, y + 6, 54, 20, 10, [245, 159, 10, 230]);
                surface.text("正在录", 306, y + 9, 11.0, [255, 255, 255, 255]);
            }
        }
        if let Some(preview) = preview.as_ref() {
            let bar_w = REC_W - 32;
            surface.fill_round(16, 338, bar_w, 6, 3, [70, 74, 86, 220]);
            let fill_w = ((bar_w as f64) * preview.transfer.clamp(0.0, 1.0)).round() as i32;
            if fill_w > 0 {
                surface.fill_round(16, 338, fill_w.max(6), 6, 3, [47, 107, 255, 255]);
            }
            if preview.duration_ms > 0 {
                let mark = ((bar_w as f32)
                    * (preview.played_ms as f32 / preview.duration_ms as f32).clamp(0.0, 1.0))
                    as i32;
                surface.fill_round(16 + mark, 337, 2, 8, 1, [255, 255, 255, 255]);
            }
            surface.text(&preview_status(preview), 16, 350, 12.0, [255, 255, 255, 255]);
            surface.text(preview_pace(), 16, 368, 11.0, [160, 166, 180, 255]);
            let paused = preview.paused || preview.phase == "paused";
            surface.fill_round(16, 386, 64, 26, 6, [47, 107, 255, 230]);
            surface.text(if paused { "继续" } else { "暂停" }, 32, 392, 12.0, [255, 255, 255, 255]);
            surface.fill_round(88, 386, 64, 26, 6, [56, 60, 74, 220]);
            surface.text("停止", 108, 392, 12.0, [255, 255, 255, 255]);
        } else {
            let note = if status.is_empty() {
                preview_hint().to_string()
            } else {
                status.clone()
            };
            surface.text_wrapped(
                &note,
                16,
                338,
                12.0,
                (REC_W - 32) as f32,
                16,
                [160, 166, 180, 255],
            );
        }
        let tool = if idle { [56, 60, 74, 220] } else { [40, 44, 54, 180] };
        let preview_open = preview.is_some();
        let tools_y = if preview_open { 420 } else { 400 };
        let clean_y = if preview_open { 460 } else { 440 };
        surface.fill_round(16, tools_y, 52, 28, 8, tool);
        surface.text("全选", 26, tools_y + 6, 12.0, [255, 255, 255, 255]);
        surface.fill_round(76, tools_y, 108, 28, 8, tool);
        surface.text("选麦克风录的", 86, tools_y + 6, 12.0, [255, 255, 255, 255]);
        let delete_label = if checked.is_empty() {
            "删除所选".to_string()
        } else {
            format!("删除所选（{}）", checked.len())
        };
        surface.fill_round(REC_W - 120, tools_y, 104, 28, 8, [47, 107, 255, 230]);
        surface.text(&delete_label, REC_W - 112, tools_y + 6, 12.0, [255, 255, 255, 255]);
        surface.fill_round(16, clean_y, REC_W - 32, 32, 8, [229, 72, 77, 230]);
        surface.text("一键清理全部录音", 110, clean_y + 8, 13.0, [255, 255, 255, 255]);
        if rows.len() > VISIBLE_ROWS {
            let track_h = 250 - 8;
            let thumb_h = (track_h * VISIBLE_ROWS as i32 / rows.len() as i32).max(20);
            let span = (rows.len() - VISIBLE_ROWS).max(1) as i32;
            let thumb_y = 82 + (track_h - thumb_h) * scroll as i32 / span;
            surface.fill_round(REC_W - 22, thumb_y, 3, thumb_h, 1, [180, 186, 198, 255]);
        }
    }
    surface.present(hwnd);
}

fn confirm_delete(hwnd: HWND, text: &str) -> bool {
    unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR(wide(text).as_ptr()),
            w!("删除录音"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

pub fn show_recordings(owner: Arc<Mutex<TrayHandle>>) {
    register("KunSoundcoreWorkMicRecordings", Some(recordings_proc));
    let mut state = RecState {
        owner: owner.clone(),
        rows: Vec::new(),
        status: String::new(),
        summary: String::new(),
        checked: HashSet::new(),
        bridging: false,
        busy: false,
        listed: false,
        previewing: false,
        preview: None,
        scroll: 0,
    };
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
            paint_recordings(hwnd);
            return;
        }
    }
    reload_recordings(&mut state);
    REC_STATE.lock().unwrap().replace(state);
    unsafe {
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: REC_W,
            bottom: REC_H,
        };
        let _ = AdjustWindowRectEx(&mut frame, style, false, WS_EX_LAYERED);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED,
            PCWSTR(wide("KunSoundcoreWorkMicRecordings").as_ptr()),
            w!("整理录音 · 录音豆麦克风"),
            style | WS_VISIBLE,
            240,
            120,
            frame.right - frame.left,
            frame.bottom - frame.top,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        let report = apply_glass(hwnd, REC_W, REC_H);
        crate::win::tray::log_line(&format!(
            "recordings glass backdrop={} frame={}",
            report.system_backdrop, report.frame_extended
        ));
        *REC_HWND.lock().unwrap() = hwnd.0 as isize;
        paint_recordings(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
    }
}

fn post_recordings(msg: u32) {
    let hwnd = *REC_HWND.lock().unwrap();
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            HWND(hwnd as *mut _),
            msg,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

pub fn notify_preview_progress() {
    post_recordings(WM_PREVIEW_PROGRESS);
}

pub fn notify_preview_finished(reason: String, detail: String) {
    *PREVIEW_RESULT.lock().unwrap() = (reason, detail);
    post_recordings(WM_PREVIEW_DONE);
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
            validate_paint(hwnd, || paint_recordings(hwnd));
            LRESULT(0)
        }
        WM_PREVIEW_PROGRESS => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            paint_recordings(hwnd);
            LRESULT(0)
        }
        WM_PREVIEW_DONE => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                let (reason, detail) = PREVIEW_RESULT.lock().unwrap().clone();
                if !reason.is_empty() {
                    state.owner.lock().unwrap().rec_status = preview_outcome_text(&reason, &detail);
                }
                reload_recordings(state);
            }
            paint_recordings(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u32;
            if key == 0x1B {
                close_recordings_window(hwnd);
                return LRESULT(0);
            }
            if let Some(rows) = key_scroll_rows(key, VISIBLE_ROWS) {
                if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                    state.scroll = scroll_by(state.rows.len(), VISIBLE_ROWS, state.scroll, rows);
                }
                paint_recordings(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                state.scroll = scroll_by(state.rows.len(), VISIBLE_ROWS, state.scroll, wheel_rows(delta));
            }
            paint_recordings(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
            let mut guard = REC_STATE.lock().unwrap();
            if let Some(state) = guard.as_mut() {
                reload_recordings(state);
                if state.preview.is_some() && (386..412).contains(&y) {
                    if (16..80).contains(&x) {
                        state.owner.lock().unwrap().preview_toggle();
                        reload_recordings(state);
                    } else if (88..152).contains(&x) {
                        state.owner.lock().unwrap().preview_cancel();
                        reload_recordings(state);
                    }
                }
                let idle = can_manage(state.bridging, state.busy, state.preview.is_some());
                if (14..42).contains(&y) && x >= REC_W - 80 && idle {
                    state.owner.lock().unwrap().refresh_recordings();
                    reload_recordings(state);
                } else if idle && (ROW_TOP..ROW_TOP + VISIBLE_ROWS as i32 * ROW_HEIGHT).contains(&y) {
                    if let Some(index) = row_at(y, state.scroll) {
                        if let Some(row) = state.rows.get(index).cloned() {
                            if (28..48).contains(&x) {
                                toggle_checked(&mut state.checked, &row);
                            } else if !row.open {
                                state
                                    .owner
                                    .lock()
                                    .unwrap()
                                    .preview(row.file_id, row.duration_ms);
                                reload_recordings(state);
                            }
                        }
                    }
                }
                let preview_open = state.preview.is_some();
                let tools_y = if preview_open { 420 } else { 400 };
                let clean_y = if preview_open { 460 } else { 440 };
                if idle && (tools_y..tools_y + 28).contains(&y) {
                    if (16..68).contains(&x) {
                        state.checked = select_all(&state.rows, &state.checked);
                    } else if (76..184).contains(&x) {
                        state.checked = select_mic(&state.rows);
                    } else if x >= REC_W - 120 {
                        let chosen: Vec<RecordingRow> = selected_rows(&state.rows, &state.checked)
                            .into_iter()
                            .cloned()
                            .collect();
                        let ids = delete_selected_ids(&state.rows, &state.checked);
                        if !ids.is_empty() && confirm_delete(hwnd, &delete_prompt(&chosen, false)) {
                            state.owner.lock().unwrap().delete_recordings(ids);
                            state.checked.clear();
                            reload_recordings(state);
                        }
                    }
                } else if idle && (clean_y..clean_y + 32).contains(&y) {
                    let rows: Vec<RecordingRow> =
                        state.rows.iter().filter(|row| !row.open).cloned().collect();
                    let ids = delete_all_ids(&state.rows);
                    if !ids.is_empty() && confirm_delete(hwnd, &delete_prompt(&rows, true)) {
                        state.owner.lock().unwrap().delete_recordings(ids);
                        state.checked.clear();
                        reload_recordings(state);
                    }
                }
            }
            drop(guard);
            paint_recordings(hwnd);
            LRESULT(0)
        }
        WM_RECORDINGS_CHANGED => {
            if let Some(state) = REC_STATE.lock().unwrap().as_mut() {
                reload_recordings(state);
            }
            paint_recordings(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            close_recordings_window(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            *REC_HWND.lock().unwrap() = 0;
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn work_area_at(x: i32, y: i32) -> RECT {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }
}

fn panel_origin(icon: Option<RECT>) -> (i32, i32) {
    unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let (cx, cy) = if let Some(anchor) = icon {
            ((anchor.left + anchor.right) / 2, (anchor.top + anchor.bottom) / 2)
        } else {
            (cursor.x, cursor.y)
        };
        let work = work_area_at(cx, cy);
        let margin = 12;
        let x = (cx - PANEL_W / 2).clamp(work.left + margin, work.right - PANEL_W - margin);
        let y = if cy >= (work.top + work.bottom) / 2 {
            let edge = icon.map(|rect| rect.top).unwrap_or(cy).min(work.bottom) - margin;
            (edge - PANEL_H).max(work.top + margin)
        } else {
            icon.map(|rect| rect.bottom).unwrap_or(cy).max(work.top) + margin
        };
        (x, y)
    }
}

fn refresh_panel_model() {
    if let Some(panel) = PANEL_STATE.lock().unwrap().as_mut() {
        panel.model = panel.owner.lock().unwrap().panel_model();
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
        let _ = UnhookWindowsHookEx(windows::Win32::UI::WindowsAndMessaging::HHOOK(hook as *mut _));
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
                info.pt.x >= area.left && info.pt.x < area.right && info.pt.y >= area.top && info.pt.y < area.bottom
            };
            if !inside(rect) && !anchor.map(inside).unwrap_or(false) {
                let _ = PostMessageW(hwnd, WM_CLICKED_OUTSIDE, WPARAM(0), LPARAM(0));
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn close_recordings_window(hwnd: HWND) {
    if let Some(state) = REC_STATE.lock().unwrap().as_ref() {
        state.owner.lock().unwrap().preview_cancel();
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
    *TOAST_NOTICE.lock().unwrap() = Some(notice.clone());
    *TOAST_ALPHA.lock().unwrap() = 0;
    unsafe {
        let (cx, cy) = if let Some(rect) = anchor {
            ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)
        } else {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            (cursor.x, cursor.y)
        };
        let work = work_area_at(cx, cy);
        let width = 280;
        let height = if notice.body.is_empty() { 56 } else { 78 };
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            PCWSTR(wide("KunSoundcoreWorkMicTrayToast").as_ptr()),
            w!("录音豆麦克风"),
            WS_POPUP,
            work.right - width - 12,
            work.bottom - height - 12,
            width,
            height,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        *TOAST_HWND.lock().unwrap() = hwnd.0 as isize;
        let _ = apply_glass(hwnd, width, height);
        paint_toast(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetTimer(hwnd, TIMER_FADE_IN, 15, None);
    }
}

static TOAST_NOTICE: Mutex<Option<Notice>> = Mutex::new(None);
static TOAST_ALPHA: Mutex<u8> = Mutex::new(0);
const TIMER_LIFE: usize = 1;
const TIMER_FADE_IN: usize = 2;
const TIMER_FADE_OUT: usize = 3;

fn toast_life_ms(notice: &Notice) -> u32 {
    if notice.tone == "error" {
        9000
    } else if notice.tone == "wait" {
        8000
    } else {
        4500
    }
}

fn paint_toast(hwnd: HWND) {
    let notice = TOAST_NOTICE.lock().unwrap().clone();
    let Some(notice) = notice else {
        return;
    };
    let width = 280;
    let height = if notice.body.is_empty() { 56 } else { 78 };
    let mut surface = Surface::new(width, height);
    paint_glass_base(&mut surface);
    surface.text(&notice.title, 16, 12, 13.0, [255, 255, 255, 255]);
    if !notice.body.is_empty() {
        surface.text_wrapped(&notice.body, 16, 34, 12.0, (width - 32) as f32, 16, [198, 202, 214, 255]);
    }
    surface.present_alpha(hwnd, *TOAST_ALPHA.lock().unwrap());
}

unsafe extern "system" fn toast_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            validate_paint(hwnd, || paint_toast(hwnd));
            LRESULT(0)
        }
        WM_TIMER => {
            let timer = wparam.0;
            if timer == TIMER_FADE_IN {
                let mut alpha = TOAST_ALPHA.lock().unwrap();
                *alpha = alpha.saturating_add(40);
                let done = *alpha == 255;
                drop(alpha);
                paint_toast(hwnd);
                if done {
                    let _ = KillTimer(hwnd, TIMER_FADE_IN);
                    let life = TOAST_NOTICE
                        .lock()
                        .unwrap()
                        .as_ref()
                        .map(toast_life_ms)
                        .unwrap_or(4500);
                    let _ = SetTimer(hwnd, TIMER_LIFE, life, None);
                }
            } else if timer == TIMER_LIFE {
                let _ = KillTimer(hwnd, TIMER_LIFE);
                let _ = SetTimer(hwnd, TIMER_FADE_OUT, 15, None);
            } else if timer == TIMER_FADE_OUT {
                let mut alpha = TOAST_ALPHA.lock().unwrap();
                *alpha = alpha.saturating_sub(40);
                let done = *alpha == 0;
                drop(alpha);
                if done {
                    hide_toast();
                } else {
                    paint_toast(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            hide_toast();
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_LIFE);
            let _ = KillTimer(hwnd, TIMER_FADE_IN);
            let _ = KillTimer(hwnd, TIMER_FADE_OUT);
            *TOAST_HWND.lock().unwrap() = 0;
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
