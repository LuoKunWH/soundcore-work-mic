//! Windows tray application.

#![cfg(windows)]

use crate::live::{run_cable_session, run_preview, run_recordings};
use crate::preview::{preview_allowed, PreviewControl};
use crate::recording_store::{RecordingStore, FILE_NAME};
use crate::session::RecordingsResult;
use crate::tray_instance::{
    second_launch, MUTEX_NAME, PANEL_CLASS, SHOWN, START, UNREACHABLE, UNREACHABLE_MESSAGE,
    WINDOW_CLASS,
};
use crate::tray_model::{interpret, recording_rows, tooltip, Notice, RecordingRow, TITLE};
use crate::version;
use crate::win::mic;
use crate::win::ui::{show_recordings, PanelModel, PanelWindow};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    LoadIconW, LoadImageW, MessageBoxW, PostMessageW, RegisterClassExW, TranslateMessage,
    HICON, IDI_APPLICATION, IMAGE_ICON, LR_LOADFROMFILE, MB_ICONINFORMATION, MSG, WM_APP,
    WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_STATUS: u32 = WM_APP + 2;
const WM_DONE: u32 = WM_APP + 3;

pub struct TrayHandle {
    pub state: String,
    pub notice: Option<Notice>,
    pub default_mic: String,
    pub mic: String,
    pub store: RecordingStore,
    pub rec_result: Option<RecordingsResult>,
    pub rec_status: String,
    stop: Arc<AtomicBool>,
    previewing: Arc<AtomicBool>,
    preview_ctrl: Arc<Mutex<Option<Arc<PreviewControl>>>>,
    hwnd: isize,
}

impl TrayHandle {
    pub fn panel_model(&mut self) -> PanelModel {
        if let Some(mics) = mic::read() {
            self.default_mic = mics.default_name();
            self.mic = mics.current().to_string();
        } else {
            self.default_mic = mic::default_recording_name();
        }
        PanelModel {
            state: self.state.clone(),
            notice: self.notice.clone(),
            elapsed: String::new(),
            mic: self.mic.clone(),
            default_mic: self.default_mic.clone(),
            auto_clean: STORE
                .lock()
                .unwrap()
                .as_ref()
                .map(|store| store.lock().unwrap().enabled())
                .unwrap_or_else(|| self.store.enabled()),
        }
    }

    pub fn start(&mut self) {
        if self.state != "idle" {
            return;
        }
        self.state = "starting".into();
        self.stop.store(false, Ordering::SeqCst);
        let stop = self.stop.clone();
        let hwnd = self.hwnd;
        let store = STORE.lock().unwrap().clone();
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let status_hwnd = hwnd;
            let code = runtime.block_on(run_cable_session(
                stop,
                Arc::new(move |message| {
                    post_status(status_hwnd, message);
                }),
                store,
                Arc::new(|line| log_line(line)),
            ));
            unsafe {
                let _ = PostMessageW(HWND(hwnd as *mut _), WM_DONE, WPARAM(code as usize), LPARAM(0));
            }
        });
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.state = "stopping".into();
    }

    pub fn switch_mic(&mut self, target: &str) {
        let Some(mics) = mic::read() else {
            return;
        };
        let endpoint = if target == "bean" {
            mics.bean().cloned()
        } else {
            mics.system("").cloned()
        };
        if let Some(endpoint) = endpoint {
            let _ = mic::set_default(&endpoint.id);
        }
        self.panel_model();
    }

    pub fn set_auto_clean(&mut self, value: bool) {
        self.store.set_enabled(value);
        if let Some(store) = STORE.lock().unwrap().as_ref() {
            store.lock().unwrap().set_enabled(value);
        }
    }

    pub fn recording_rows(&self) -> Vec<RecordingRow> {
        match &self.rec_result {
            Some(result) if result.listed => {
                recording_rows(&result.recordings, result.open_id, &self.store.pending(), None)
            }
            _ => Vec::new(),
        }
    }

    pub fn recording_status(&self) -> String {
        if self.state != "idle" {
            "正在桥接。先在面板里点「停止桥接」，再来整理或试听。".into()
        } else if self.rec_status.is_empty() {
            "连接录音豆后在这里列出录音".into()
        } else {
            self.rec_status.clone()
        }
    }

    pub fn previewing(&self) -> bool {
        self.previewing.load(Ordering::SeqCst)
    }

    pub fn refresh_recordings(&mut self) {
        if self.previewing() {
            return;
        }
        self.run_recordings_job(Vec::new());
    }

    pub fn delete_recordings(&mut self, file_ids: Vec<u32>) {
        if self.state != "idle" || self.previewing() || file_ids.is_empty() {
            return;
        }
        self.run_recordings_job(file_ids);
    }

    fn run_recordings_job(&mut self, file_ids: Vec<u32>) {
        if self.state != "idle" || self.previewing() {
            return;
        }
        self.rec_status = if file_ids.is_empty() {
            "正在连接录音豆…".into()
        } else {
            "正在删除所选录音…".into()
        };
        let runtime_status = Arc::new(Mutex::new(String::new()));
        let status_clone = runtime_status.clone();
        let asked = file_ids.len();
        let result = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(run_recordings(
                file_ids,
                Arc::new(AtomicBool::new(false)),
                Arc::new(move |message| {
                    *status_clone.lock().unwrap() = message.to_string();
                }),
            ))
        })
        .join()
        .ok()
        .flatten();
        if let Some(result) = result.as_ref() {
            if result.listed {
                let present: Vec<u32> = result
                    .recordings
                    .iter()
                    .map(|item| item.file_id)
                    .chain(std::iter::once(result.open_id))
                    .collect();
                self.store.gone(&result.deleted);
                self.store.forget_missing(&present);
                if asked > 0 {
                    let left = result
                        .recordings
                        .iter()
                        .filter(|item| item.file_id != result.open_id)
                        .count();
                    self.rec_status = crate::tray_model::delete_outcome(asked, result.deleted.len(), left);
                    self.rec_result = Some(result.clone());
                    return;
                }
            }
        }
        self.rec_result = result;
        self.rec_status = runtime_status.lock().unwrap().clone();
    }

    pub fn preview(&mut self, file_id: u32, duration_ms: u32) {
        if !preview_allowed(self.state != "idle", false, self.previewing(), false) {
            return;
        }
        self.previewing.store(true, Ordering::SeqCst);
        self.rec_status.clear();
        let control = Arc::new(PreviewControl::new(file_id, duration_ms).with_change(|| {
            crate::win::ui::notify_preview_progress();
        }));
        *self.preview_ctrl.lock().unwrap() = Some(control.clone());
        let previewing = self.previewing.clone();
        let preview_ctrl = self.preview_ctrl.clone();
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let outcome = runtime.block_on(run_preview(file_id, control.clone(), Arc::new(|line| log_line(line))));
            control.deactivate();
            *preview_ctrl.lock().unwrap() = None;
            previewing.store(false, Ordering::SeqCst);
            crate::win::ui::notify_preview_finished(outcome.reason, outcome.detail);
        });
    }

    pub fn preview_snapshot(&self) -> Option<crate::preview::PreviewSnapshot> {
        self.preview_ctrl
            .lock()
            .unwrap()
            .as_ref()
            .map(|control| control.snapshot())
            .filter(|snap| snap.active)
    }

    pub fn preview_toggle(&mut self) {
        if let Some(control) = self.preview_ctrl.lock().unwrap().as_ref() {
            if control.snapshot().active {
                control.toggle_pause();
            }
        }
    }

    pub fn preview_cancel(&mut self) {
        if let Some(control) = self.preview_ctrl.lock().unwrap().as_ref() {
            control.cancel();
        }
    }
}

fn root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|item| item.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn log_line(line: &str) {
    let path = root().join("tray.log");
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| {
            use std::io::Write;
            writeln!(file, "{line}")
        });
}

fn post_status(hwnd: isize, message: &str) {
    log_line(message);
    PENDING.lock().unwrap().push(message.to_string());
    unsafe {
        let _ = PostMessageW(HWND(hwnd as *mut _), WM_STATUS, WPARAM(0), LPARAM(0));
    }
}

static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
static APP: Mutex<Option<Arc<Mutex<TrayHandle>>>> = Mutex::new(None);
static STORE: Mutex<Option<Arc<Mutex<RecordingStore>>>> = Mutex::new(None);

pub fn run() -> i32 {
    unsafe {
        let mutex = CreateMutexW(None, true, PCWSTR(wide(MUTEX_NAME).as_ptr())).ok();
        let already = windows::Win32::Foundation::GetLastError()
            == windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
        let outcome = second_launch(
            !already,
            || FindWindowW(PCWSTR(wide(WINDOW_CLASS).as_ptr()), None).is_ok(),
            || {
                if let Ok(hwnd) = FindWindowW(PCWSTR(wide(WINDOW_CLASS).as_ptr()), None) {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                        hwnd,
                        crate::tray_instance::WM_SHOW,
                        WPARAM(0),
                        LPARAM(0),
                    );
                    true
                } else {
                    false
                }
            },
            || {},
            |seconds| thread::sleep(std::time::Duration::from_secs_f64(seconds)),
        );
        if outcome != START {
            log_line(&format!("second launch: {outcome}"));
            if outcome == UNREACHABLE {
                let _ = MessageBoxW(
                    None,
                    PCWSTR(wide(UNREACHABLE_MESSAGE).as_ptr()),
                    w!("录音豆麦克风"),
                    MB_ICONINFORMATION,
                );
            }
            let _ = mutex;
            return 0;
        }
        log_line(&format!("start {}", version::label(true)));
        let class_name = wide(WINDOW_CLASS);
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return 2;
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            w!("录音豆麦克风"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        let store = RecordingStore::new(root().join(FILE_NAME));
        *STORE.lock().unwrap() = Some(Arc::new(Mutex::new(RecordingStore::new(root().join(FILE_NAME)))));
        let handle = Arc::new(Mutex::new(TrayHandle {
            state: "idle".into(),
            notice: None,
            default_mic: mic::default_recording_name(),
            mic: String::new(),
            store,
            rec_result: None,
            rec_status: String::new(),
            stop: Arc::new(AtomicBool::new(false)),
            previewing: Arc::new(AtomicBool::new(false)),
            preview_ctrl: Arc::new(Mutex::new(None)),
            hwnd: hwnd.0 as isize,
        }));
        *APP.lock().unwrap() = Some(handle);
        add_icon(hwnd, "idle");
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = mutex;
        0
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn add_icon(hwnd: HWND, state: &str) {
    unsafe {
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = load_icon(state);
        let tip = tooltip(state);
        for (index, unit) in tip.encode_utf16().take(127).enumerate() {
            data.szTip[index] = unit;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &data);
    }
}

fn load_icon(state: &str) -> HICON {
    let name = match crate::tray_model::state_view(state).tone {
        "connect" => "tray-connect.ico",
        "wait" => "tray-wait.ico",
        "run" => "tray-run.ico",
        _ => "tray-idle.ico",
    };
    let path = root().join("tray_icons").join(name);
    unsafe {
        if path.is_file() {
            let wide = wide(&path.to_string_lossy());
            if let Ok(handle) = LoadImageW(
                None,
                PCWSTR(wide.as_ptr()),
                IMAGE_ICON,
                16,
                16,
                LR_LOADFROMFILE,
            ) {
                return HICON(handle.0);
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == crate::tray_instance::WM_SHOW {
        popup();
        return LRESULT(crate::tray_instance::SHOW_ACK);
    }
    if msg == WM_TRAY {
        let event = (lparam.0 as u32) & 0xFFFF;
        if event == WM_LBUTTONUP || event == WM_RBUTTONUP {
            popup();
            return LRESULT(0);
        }
    } else if msg == WM_STATUS {
        if let Some(app) = APP.lock().unwrap().clone() {
            let mut app = app.lock().unwrap();
            for message in PENDING.lock().unwrap().drain(..) {
                let notice = interpret(&message);
                if let Some(state) = notice.state.clone() {
                    if app.state != "stopping" {
                        if state == "running" && app.state != "running" {
                            app.switch_mic("bean");
                        }
                        app.state = state;
                    }
                }
                if notice.sticky {
                    app.notice = Some(notice);
                }
            }
        }
        return LRESULT(0);
    } else if msg == WM_DONE {
        if let Some(app) = APP.lock().unwrap().clone() {
            let mut app = app.lock().unwrap();
            app.switch_mic("system");
            app.state = "idle".into();
        }
        add_icon_refresh(hwnd);
        return LRESULT(0);
    } else if msg == WM_DESTROY {
        unsafe {
            let mut data = NOTIFYICONDATAW::default();
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = hwnd;
            data.uID = 1;
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn add_icon_refresh(hwnd: HWND) {
    let state = APP
        .lock()
        .unwrap()
        .as_ref()
        .map(|app| app.lock().unwrap().state.clone())
        .unwrap_or_else(|| "idle".into());
    add_icon(hwnd, &state);
}

fn popup() {
    let Some(app) = APP.lock().unwrap().clone() else {
        return;
    };
    let cmd = PanelWindow::show(app.clone(), 1400, 700);
    if cmd == "settings" {
        unsafe {
            let _ = windows::Win32::UI::Shell::ShellExecuteW(
                None,
                w!("open"),
                w!("ms-settings:sound"),
                None,
                None,
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
        }
    } else if cmd == "recordings" {
        app.lock().unwrap().refresh_recordings();
        show_recordings(app);
    } else if cmd == "exit" {
        if let Some(app) = APP.lock().unwrap().clone() {
            let hwnd = app.lock().unwrap().hwnd;
            unsafe {
                let _ = DestroyWindow(HWND(hwnd as *mut _));
            }
        }
    }
}

#[allow(dead_code)]
fn _keep() {
    let _ = (SHOWN, PANEL_CLASS, TITLE);
}
