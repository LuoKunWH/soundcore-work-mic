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
    delete_prompt, preview_hint, preview_outcome_text, preview_pace, preview_status, state_view,
    Notice, RecordingRow, STEPS, TITLE,
};
use crate::version;
use crate::win::glass::{apply_glass, Surface};
use crate::win::tray::TrayHandle;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, LoadCursorW,
    MessageBoxW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetWindowPos,
    ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, HCURSOR, IDC_ARROW, IDYES,
    MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MSG, SWP_NOZORDER, SW_SHOW, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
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
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                PCWSTR(wide(PANEL_CLASS).as_ptr()),
                w!("录音豆麦克风"),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                PANEL_W,
                PANEL_H,
                None,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default();
            let report = apply_glass(hwnd, PANEL_W, PANEL_H);
            crate::win::tray::log_line(&format!(
                "panel glass backdrop={} frame={}",
                report.system_backdrop, report.frame_extended
            ));
            paint_panel(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
                let _ = TranslateMessage(&msg);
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
static REC_HWND: Mutex<isize> = Mutex::new(0);
const WM_PREVIEW_DONE: u32 = 0x8000 + 20;
const WM_PREVIEW_PROGRESS: u32 = 0x8000 + 21;
static PREVIEW_RESULT: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

struct RecState {
    owner: Arc<Mutex<TrayHandle>>,
    rows: Vec<RecordingRow>,
    status: String,
    checked: HashSet<u32>,
    bridging: bool,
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
                    let next = !panel.model.auto_clean;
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
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn reload_recordings(state: &mut RecState) {
    let owner = state.owner.lock().unwrap();
    state.rows = owner.recording_rows();
    state.status = owner.recording_status();
    state.bridging = owner.state != "idle";
    state.previewing = owner.previewing();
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
            state.checked.clone(),
            state.bridging,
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
    if let Some((rows, status, checked, bridging, previewing, preview, scroll)) = snapshot {
        let idle = can_manage(bridging, false, previewing);
        surface.text_wrapped(&status, 16, 50, 12.0, (REC_W - 32) as f32, 16, [198, 202, 214, 255]);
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
            let note = if status.is_empty() || status.starts_with("连接录音豆") || status.starts_with("正在") {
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
        let tools_y = if preview.is_some() { 420 } else { 400 };
        let clean_y = if preview.is_some() { 460 } else { 440 };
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
        checked: HashSet::new(),
        bridging: false,
        previewing: false,
        preview: None,
        scroll: 0,
    };
    reload_recordings(&mut state);
    REC_STATE.lock().unwrap().replace(state);
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PCWSTR(wide("KunSoundcoreWorkMicRecordings").as_ptr()),
            w!("豆里的录音"),
            WS_POPUP | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            REC_W,
            REC_H,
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
        let _ = SetWindowPos(hwnd, None, 240, 120, REC_W, REC_H, SWP_NOZORDER);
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
                let _ = DestroyWindow(hwnd);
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
                if state.previewing && (386..412).contains(&y) {
                    if (16..80).contains(&x) {
                        state.owner.lock().unwrap().preview_toggle();
                        reload_recordings(state);
                    } else if (88..152).contains(&x) {
                        state.owner.lock().unwrap().preview_cancel();
                        reload_recordings(state);
                    }
                }
                let idle = can_manage(state.bridging, false, state.previewing);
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
                let tools_y = if state.previewing { 420 } else { 400 };
                let clean_y = if state.previewing { 460 } else { 440 };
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
        WM_DESTROY => {
            *REC_HWND.lock().unwrap() = 0;
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
