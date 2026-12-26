//! Windows tray application.

#![cfg(windows)]

use crate::live::{run_cable_session, run_preview, run_recordings};
use crate::preview::{preview_allowed, PreviewControl};
use crate::recording_store::{RecordingStore, FILE_NAME};
use crate::session::RecordingsResult;
use crate::tray_instance::{
    await_panel, second_launch, show_panel, signal_answered, MUTEX_NAME, PANEL_CLASS,
    PANEL_WAIT_S, FIND_PAUSE_S, SHOWN, SIGNAL_TIMEOUT_MS, START, TASKBAR_MESSAGE, UNREACHABLE,
    UNREACHABLE_MESSAGE, WINDOW_CLASS, WM_OPEN_PANEL, WM_RAISE, WM_SHOW,
};
use crate::tray_model::{
    format_elapsed, interpret, recording_rows, started, tooltip, Notice, RecordingRow, TITLE,
};
use crate::version;
use crate::win::mic;
use crate::win::ui::{
    close_recordings, hide_toast, panel_open, refresh_panel, show_recordings, show_toast,
    PanelModel,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, FindWindowW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
    LoadIconW, LoadImageW, MessageBoxW, PostMessageW, RegisterClassExW, RegisterWindowMessageW,
    SendMessageTimeoutW, SetForegroundWindow, ShowWindow, TranslateMessage, HICON, IDI_APPLICATION,
    IMAGE_ICON, LR_LOADFROMFILE, MB_ICONINFORMATION, MSG, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_HIDE,
    WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_STATUS: u32 = WM_APP + 2;
const WM_DONE: u32 = WM_APP + 3;
pub const WM_RECORDINGS: u32 = WM_APP + 4;
const TRAY_CLICK_GUARD: Duration = Duration::from_millis(400);
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;

pub struct TrayHandle {
    pub state: String,
    pub notice: Option<Notice>,
    pub default_mic: String,
    pub mic: String,
    pub mic_options: Option<(bool, bool)>,
    pub store: Arc<RecordingStore>,
    pub rec_result: Option<RecordingsResult>,
    pub rec_status: String,
    pub rec_busy: bool,
    system_mic: String,
    run_started: Option<Instant>,
    stop: Arc<AtomicBool>,
    previewing: Arc<AtomicBool>,
    preview_ctrl: Arc<Mutex<Option<Arc<PreviewControl>>>>,
    worker: Arc<Mutex<Option<JoinHandle<()>>>>,
    preview_worker: Arc<Mutex<Option<JoinHandle<()>>>>,
    hwnd: isize,
    host_hwnd: isize,
}

impl TrayHandle {
    /// Lightweight recordings-only controller for the `--ui-recordings` child process.
    pub fn new_for_recordings(host_hwnd: isize, bridging: bool) -> Arc<Mutex<Self>> {
        let store = Arc::new(RecordingStore::new(crate::win::ipc::root().join(FILE_NAME)));
        Arc::new(Mutex::new(Self {
            state: if bridging { "running".into() } else { "idle".into() },
            notice: None,
            default_mic: String::new(),
            mic: String::new(),
            mic_options: None,
            store,
            rec_result: None,
            rec_status: String::new(),
            rec_busy: false,
            system_mic: String::new(),
            run_started: None,
            stop: Arc::new(AtomicBool::new(false)),
            previewing: Arc::new(AtomicBool::new(false)),
            preview_ctrl: Arc::new(Mutex::new(None)),
            worker: Arc::new(Mutex::new(None)),
            preview_worker: Arc::new(Mutex::new(None)),
            hwnd: 0,
            host_hwnd,
        }))
    }

    pub fn set_rec_hwnd(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
    }

    pub fn set_bridging(&mut self, bridging: bool) {
        self.state = if bridging { "running".into() } else { "idle".into() };
    }

    pub fn handle_recordings_msg(&mut self, done: bool) {
        if done {
            self.recordings_finished();
        } else {
            let live = REC_LIVE.lock().unwrap().clone();
            if !live.is_empty() {
                self.rec_status = live;
            }
            crate::win::ui::notify_recordings_changed();
        }
    }

    pub fn wait_preview_exit(&mut self) {
        self.preview_cancel();
        let slot = self.preview_worker.clone();
        Self::join_worker(&slot, Duration::from_secs(4));
    }

    fn notify_host_busy(&self, state: &str) {
        if self.host_hwnd != 0 {
            let _ = crate::win::ipc::send_ipc(
                HWND(self.host_hwnd as *mut _),
                crate::win::ipc::IPC_REC_BUSY,
                state,
            );
        }
    }
    pub fn panel_model(&mut self) -> PanelModel {
        self.read_mics();
        self.panel_model_cached()
    }

    pub fn panel_model_cached(&self) -> PanelModel {
        let elapsed = if self.state == "running" {
            self.run_started
                .map(|started| format_elapsed(started.elapsed().as_secs_f64()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        PanelModel {
            state: self.state.clone(),
            notice: self.notice.clone(),
            elapsed,
            mic: self.mic.clone(),
            mic_options: self.mic_options,
            default_mic: self.default_mic.clone(),
            auto_clean: self.store.enabled(),
        }
    }

    fn read_mics(&mut self) {
        if let Some(mics) = mic::read() {
            self.default_mic = mics.default_name();
            self.mic = mics.current().to_string();
            let bean_ok = mics.bean().is_some();
            let sys_ok = mics.system(&self.system_mic).is_some();
            self.mic_options = Some((bean_ok, sys_ok));
            if self.mic == "system" {
                self.system_mic = mics.default_id.clone();
            }
        } else {
            self.default_mic = mic::default_recording_name();
            self.mic_options = None;
        }
    }

    pub fn start(&mut self) {
        if self.previewing() {
            show_toast(
                &Notice {
                    tone: "connect".into(),
                    title: "正在试听录音".into(),
                    body: "点窗口里的「停止」，或等它播完，再开始桥接。".into(),
                    state: None,
                    toast: true,
                    sticky: false,
                },
                icon_rect(HWND(self.hwnd as *mut _)),
            );
            return;
        }
        if self.rec_busy {
            show_toast(
                &Notice {
                    tone: "connect".into(),
                    title: "正在整理录音".into(),
                    body: "等这一步做完再开始桥接。".into(),
                    state: None,
                    toast: true,
                    sticky: false,
                },
                icon_rect(HWND(self.hwnd as *mut _)),
            );
            return;
        }
        if self.state != "idle" {
            show_toast(&crate::tray_model::busy(), icon_rect(HWND(self.hwnd as *mut _)));
            return;
        }
        self.notice = None;
        hide_toast();
        self.state = "starting".into();
        self.stop.store(false, Ordering::SeqCst);
        let stop = self.stop.clone();
        let hwnd = self.hwnd;
        let store = self.store.clone();
        let worker = thread::spawn(move || {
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
                Some(store),
                Arc::new(|line| log_line(line)),
            ));
            unsafe {
                let _ = PostMessageW(HWND(hwnd as *mut _), WM_DONE, WPARAM(code as usize), LPARAM(0));
            }
        });
        *self.worker.lock().unwrap() = Some(worker);
        ensure_icon_state(HWND(self.hwnd as *mut _), &self.state, false);
        refresh_panel();
    }

    pub fn stop(&mut self) {
        if self.state == "idle" {
            show_toast(
                &crate::tray_model::not_running(),
                icon_rect(HWND(self.hwnd as *mut _)),
            );
            return;
        }
        self.stop.store(true, Ordering::SeqCst);
        self.state = "stopping".into();
        hide_toast();
        ensure_icon_state(HWND(self.hwnd as *mut _), &self.state, false);
        refresh_panel();
    }

    pub fn switch_mic(&mut self, target: &str) {
        self.switch_mic_inner(target, true);
    }

    fn switch_mic_inner(&mut self, target: &str, manual: bool) {
        self.read_mics();
        let Some(mics) = mic::read() else {
            return;
        };
        if mics.current() == target {
            self.panel_model();
            return;
        }
        let endpoint = if target == "bean" {
            mics.bean().cloned()
        } else {
            mics.system(&self.system_mic).cloned()
        };
        let Some(endpoint) = endpoint else {
            return;
        };
        let ok = mic::set_default(&endpoint.id);
        log_line(&format!("mic switch target={target} manual={manual} ok={ok}"));
        self.read_mics();
        if !ok && manual {
            open_sound_settings();
        }
    }

    pub fn set_auto_clean(&mut self, value: bool) {
        self.store.set_enabled(value);
        log_line(&format!("auto clean={}", if value { "on" } else { "off" }));
    }

    pub fn recording_rows(&self) -> Vec<RecordingRow> {
        match &self.rec_result {
            Some(result) if result.listed => recording_rows(
                &result.recordings,
                result.open_id,
                &self.store.pending(),
                None,
            ),
            _ => Vec::new(),
        }
    }

    pub fn recordings_listed(&self) -> bool {
        self.rec_result.as_ref().map(|result| result.listed).unwrap_or(false)
    }

    pub fn recording_status(&self) -> String {
        crate::tray_model::recordings_summary(
            self.state != "idle",
            self.rec_busy,
            self.recordings_listed(),
            &self.rec_status,
            &self.recording_rows(),
        )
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
        if self.rec_busy || self.state != "idle" || self.previewing() {
            return;
        }
        self.rec_busy = true;
        self.notify_host_busy("1");
        REC_ASKED.store(file_ids.len() as u32, Ordering::SeqCst);
        self.rec_status = "正在连接录音豆…".into();
        let hwnd = self.hwnd;
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let status_hwnd = hwnd;
            let result = runtime.block_on(run_recordings(
                file_ids,
                Arc::new(AtomicBool::new(false)),
                Arc::new(move |message| {
                    *REC_LIVE.lock().unwrap() = message.to_string();
                    unsafe {
                        let _ = PostMessageW(
                            HWND(status_hwnd as *mut _),
                            WM_RECORDINGS,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }),
            ));
            *REC_DONE.lock().unwrap() = Some(result);
            unsafe {
                let _ = PostMessageW(HWND(hwnd as *mut _), WM_RECORDINGS, WPARAM(1), LPARAM(0));
            }
        });
        crate::win::ui::notify_recordings_changed();
    }

    fn recordings_finished(&mut self) {
        let result = REC_DONE.lock().unwrap().take().flatten();
        self.rec_busy = false;
        self.notify_host_busy(if self.previewing() { "preview" } else { "0" });
        let asked = REC_ASKED.swap(0, Ordering::SeqCst) as usize;
        match result {
            None => {
                if self.rec_status.is_empty() || self.rec_status.starts_with("正在") {
                    self.rec_status =
                        "没有连上录音豆。请靠近电脑、断开手机上的连接后点「刷新」。".into();
                }
            }
            Some(result) if !result.listed => {
                self.rec_status = "录音豆没有回应，读不到录音列表。请点「刷新」再试一次。".into();
                if !result.deleted.is_empty() {
                    self.store.gone(&result.deleted);
                }
            }
            Some(result) => {
                let present: Vec<u32> = result
                    .recordings
                    .iter()
                    .map(|item| item.file_id)
                    .chain(std::iter::once(result.open_id))
                    .collect();
                self.store.gone(&result.deleted);
                self.store.forget_missing(&present);
                let left = result
                    .recordings
                    .iter()
                    .filter(|item| item.file_id != result.open_id)
                    .count();
                self.rec_status = if asked > 0 {
                    crate::tray_model::delete_outcome(asked, result.deleted.len(), left)
                } else {
                    String::new()
                };
                self.rec_result = Some(result);
            }
        }
        crate::win::ui::notify_recordings_changed();
    }

    pub fn preview(&mut self, file_id: u32, duration_ms: u32) {
        let open_row = self
            .rec_result
            .as_ref()
            .map(|result| file_id == result.open_id)
            .unwrap_or(false);
        if !preview_allowed(self.state != "idle", self.rec_busy, self.previewing(), open_row) {
            return;
        }
        self.previewing.store(true, Ordering::SeqCst);
        self.notify_host_busy("preview");
        self.rec_status.clear();
        let control = Arc::new(PreviewControl::new(file_id, duration_ms).with_change(|| {
            crate::win::ui::notify_preview_progress();
        }));
        *self.preview_ctrl.lock().unwrap() = Some(control.clone());
        let previewing = self.previewing.clone();
        let preview_ctrl = self.preview_ctrl.clone();
        let host_hwnd = self.host_hwnd;
        let worker = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let outcome = runtime.block_on(run_preview(file_id, control.clone(), Arc::new(|line| log_line(line))));
            control.deactivate();
            *preview_ctrl.lock().unwrap() = None;
            previewing.store(false, Ordering::SeqCst);
            if host_hwnd != 0 {
                let _ = crate::win::ipc::send_ipc(
                    HWND(host_hwnd as *mut _),
                    crate::win::ipc::IPC_REC_BUSY,
                    "0",
                );
            }
            crate::win::ui::notify_preview_finished(outcome.reason, outcome.detail);
        });
        *self.preview_worker.lock().unwrap() = Some(worker);
        crate::win::ui::notify_recordings_changed();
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

    fn join_worker(slot: &Arc<Mutex<Option<JoinHandle<()>>>>, wait: Duration) {
        let handle = slot.lock().unwrap().take();
        if let Some(handle) = handle {
            let started = Instant::now();
            while !handle.is_finished() && started.elapsed() < wait {
                thread::sleep(Duration::from_millis(50));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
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
static REC_DONE: Mutex<Option<Option<RecordingsResult>>> = Mutex::new(None);
static REC_LIVE: Mutex<String> = Mutex::new(String::new());
static REC_ASKED: AtomicU32 = AtomicU32::new(0);
static TASKBAR_MSG: AtomicU32 = AtomicU32::new(0);
static PANEL_REQUESTED: AtomicBool = AtomicBool::new(false);
static IGNORE_TRAY_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
static ICON_ADDED: AtomicBool = AtomicBool::new(false);
static ICON_CACHE: Mutex<[isize; 4]> = Mutex::new([0; 4]);
static APP_ICON_CACHE: Mutex<[isize; 2]> = Mutex::new([0; 2]);

pub fn run() -> i32 {
    crate::win::glass::enable_dpi_awareness();
    unsafe {
        let mutex_name = wide(MUTEX_NAME);
        let mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())).ok();
        let already = windows::Win32::Foundation::GetLastError()
            == windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
        let outcome = second_launch(
            !already,
            || {
                let wcls = wide(WINDOW_CLASS);
                FindWindowW(PCWSTR(wcls.as_ptr()), None).is_ok()
            },
            signal_show,
            raise_peer_panel,
            |seconds| thread::sleep(Duration::from_secs_f64(seconds)),
        );
        if outcome != START {
            log_line(&format!("second launch: {outcome}"));
            if outcome == UNREACHABLE {
                let msg_w = wide(UNREACHABLE_MESSAGE);
                let _ = MessageBoxW(
                    None,
                    PCWSTR(msg_w.as_ptr()),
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
        let tb_msg = wide(TASKBAR_MESSAGE);
        TASKBAR_MSG.store(
            RegisterWindowMessageW(PCWSTR(tb_msg.as_ptr())),
            Ordering::SeqCst,
        );
        let _ = ShowWindow(hwnd, SW_HIDE);
        let store = Arc::new(RecordingStore::new(root().join(FILE_NAME)));
        let handle = Arc::new(Mutex::new(TrayHandle {
            state: "idle".into(),
            notice: None,
            default_mic: mic::default_recording_name(),
            mic: String::new(),
            mic_options: None,
            store,
            rec_result: None,
            rec_status: String::new(),
            rec_busy: false,
            system_mic: String::new(),
            run_started: None,
            stop: Arc::new(AtomicBool::new(false)),
            previewing: Arc::new(AtomicBool::new(false)),
            preview_ctrl: Arc::new(Mutex::new(None)),
            worker: Arc::new(Mutex::new(None)),
            preview_worker: Arc::new(Mutex::new(None)),
            hwnd: hwnd.0 as isize,
            host_hwnd: 0,
        }));
        handle.lock().unwrap().read_mics();
        *APP.lock().unwrap() = Some(handle);
        add_icon(hwnd);
        show_toast(&started(), icon_rect(hwnd));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        clear_icon_cache();
        let _ = mutex;
        0
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn signal_show() -> bool {
    let wcls = wide(WINDOW_CLASS);
    unsafe {
        let Ok(hwnd) = FindWindowW(PCWSTR(wcls.as_ptr()), None) else {
            return false;
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        signal_message(hwnd, WM_SHOW)
    }
}

fn signal_message(hwnd: HWND, message: u32) -> bool {
    unsafe {
        let mut replied = 0usize;
        let sent = SendMessageTimeoutW(
            hwnd,
            message,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            SIGNAL_TIMEOUT_MS,
            Some(&mut replied),
        );
        signal_answered(sent.0 != 0, replied as isize)
    }
}

fn raise_peer_panel() {
    let started = Instant::now();
    let _ = await_panel(
        || {
            let pcls = wide(PANEL_CLASS);
            unsafe { FindWindowW(PCWSTR(pcls.as_ptr()), None).is_ok() }
        },
        || {
            let wcls = wide(WINDOW_CLASS);
            if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(wcls.as_ptr()), None) } {
                let _ = signal_message(hwnd, WM_RAISE);
            }
        },
        |seconds| thread::sleep(Duration::from_secs_f64(seconds)),
        || started.elapsed().as_secs_f64(),
        PANEL_WAIT_S,
        FIND_PAUSE_S,
    );
}

fn bind_icon(hwnd: HWND, state: &str, data: &mut NOTIFYICONDATAW) {
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = load_icon(state);
    let tip = tooltip(state);
    data.szTip = [0; 128];
    for (index, unit) in tip.encode_utf16().take(127).enumerate() {
        data.szTip[index] = unit;
    }
}

fn current_state() -> String {
    APP.lock()
        .unwrap()
        .as_ref()
        .map(|app| app.lock().unwrap().state.clone())
        .unwrap_or_else(|| "idle".into())
}

fn add_icon(hwnd: HWND) {
    let state = current_state();
    unsafe {
        let mut data = NOTIFYICONDATAW::default();
        bind_icon(hwnd, &state, &mut data);
        for attempt in 0..crate::tray_instance::ADD_ATTEMPTS {
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
                ICON_ADDED.store(true, Ordering::SeqCst);
                return;
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            if attempt + 1 < crate::tray_instance::ADD_ATTEMPTS {
                thread::sleep(Duration::from_secs_f64(crate::tray_instance::ADD_PAUSE_S));
            }
        }
    }
}

fn ensure_icon(hwnd: HWND, force: bool) {
    let state = current_state();
    ensure_icon_state(hwnd, &state, force);
}

fn ensure_icon_state(hwnd: HWND, state: &str, force: bool) {
    unsafe {
        let mut data = NOTIFYICONDATAW::default();
        bind_icon(hwnd, state, &mut data);
        let modify_ok = Shell_NotifyIconW(NIM_MODIFY, &data).as_bool();
        let visible = if force && modify_ok {
            Some(icon_rect(hwnd).is_some())
        } else {
            None
        };
        if crate::tray_instance::icon_action(modify_ok, visible) == crate::tray_instance::KEEP_ICON {
            return;
        }
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            ICON_ADDED.store(true, Ordering::SeqCst);
            log_line("tray icon restored");
            return;
        }
        if !force {
            log_line("tray icon restore failed");
            return;
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            log_line("tray icon restored");
        } else {
            log_line("tray icon restore failed");
        }
    }
}

pub fn icon_rect(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let ident = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: 1,
            guidItem: Default::default(),
        };
        match Shell_NotifyIconGetRect(&ident) {
            Ok(rect) if rect.right > rect.left && rect.bottom > rect.top => Some(rect),
            _ => None,
        }
    }
}

fn load_icon(state: &str) -> HICON {
    let (slot, name) = match crate::tray_model::state_view(state).tone {
        "connect" => (1usize, "tray-connect.ico"),
        "wait" => (2usize, "tray-wait.ico"),
        "run" => (3usize, "tray-run.ico"),
        _ => (0usize, "tray-idle.ico"),
    };
    let mut cache = ICON_CACHE.lock().unwrap();
    if cache[slot] != 0 {
        return HICON(cache[slot] as *mut _);
    }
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
                cache[slot] = handle.0 as isize;
                return HICON(handle.0);
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

fn clear_icon_cache() {
    let mut cache = ICON_CACHE.lock().unwrap();
    for slot in cache.iter_mut() {
        if *slot != 0 {
            unsafe {
                let _ = DestroyIcon(HICON(*slot as *mut _));
            }
            *slot = 0;
        }
    }
    let mut app_cache = APP_ICON_CACHE.lock().unwrap();
    for slot in app_cache.iter_mut() {
        if *slot != 0 {
            unsafe {
                let _ = DestroyIcon(HICON(*slot as *mut _));
            }
            *slot = 0;
        }
    }
}

/// Load (big 32x32, small 16x16) application icons for the Recordings window taskbar button.
pub fn app_icons() -> (HICON, HICON) {
    let mut cache = APP_ICON_CACHE.lock().unwrap();
    if cache[0] != 0 || cache[1] != 0 {
        return (HICON(cache[0] as *mut _), HICON(cache[1] as *mut _));
    }
    let candidates = [
        root().join("tray_icons").join("app.ico"),
        root().join("tray_icons").join("tray-idle.ico"),
    ];
    for path in candidates {
        if !path.is_file() {
            continue;
        }
        let path_w = wide(&path.to_string_lossy());
        unsafe {
            let big = LoadImageW(
                None,
                PCWSTR(path_w.as_ptr()),
                IMAGE_ICON,
                32,
                32,
                LR_LOADFROMFILE,
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default();
            let small = LoadImageW(
                None,
                PCWSTR(path_w.as_ptr()),
                IMAGE_ICON,
                16,
                16,
                LR_LOADFROMFILE,
            )
            .map(|h| HICON(h.0))
            .unwrap_or(big);
            if !big.is_invalid() {
                cache[0] = big.0 as isize;
                cache[1] = small.0 as isize;
                return (big, small);
            }
        }
    }
    let fallback = unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
    (fallback, fallback)
}

pub fn ignore_tray_clicks() {
    *IGNORE_TRAY_UNTIL.lock().unwrap() = Some(Instant::now() + TRAY_CLICK_GUARD);
}

fn refresh_tray() {
    let Some(app) = APP.lock().unwrap().clone() else {
        return;
    };
    let (hwnd, state) = {
        let guard = app.lock().unwrap();
        (guard.hwnd, guard.state.clone())
    };
    ensure_icon_state(HWND(hwnd as *mut _), &state, false);
    refresh_panel();
}

fn drain_status() {
    let Some(app) = APP.lock().unwrap().clone() else {
        return;
    };
    let mut app = app.lock().unwrap();
    let items: Vec<String> = PENDING.lock().unwrap().drain(..).collect();
    let mut last = None;
    for message in items {
        let notice = interpret(&message);
        if app.state != "stopping" {
            if notice.state.as_deref() == Some("running") {
                if app.state != "running" {
                    app.run_started = Some(Instant::now());
                    app.switch_mic_inner("bean", false);
                }
                app.state = "running".into();
            } else if notice.state.as_deref() == Some("waiting") {
                app.state = "waiting".into();
            } else if notice.state.as_deref() == Some("starting")
                && app.state != "waiting"
                && app.state != "running"
            {
                app.state = "starting".into();
            }
        }
        if !notice.title.is_empty() {
            last = Some(notice);
        }
    }
    if let Some(notice) = last {
        if notice.sticky {
            app.notice = Some(notice.clone());
        }
        drop(app);
        let hwnd = APP
            .lock()
            .unwrap()
            .as_ref()
            .map(|app| app.lock().unwrap().hwnd)
            .unwrap_or(0);
        show_toast(&notice, icon_rect(HWND(hwnd as *mut _)));
    } else {
        drop(app);
    }
    refresh_tray();
}

fn finish_bridge() {
    let Some(app) = APP.lock().unwrap().clone() else {
        return;
    };
    drain_status();
    let mut app = app.lock().unwrap();
    app.switch_mic_inner("system", false);
    app.state = "idle".into();
    app.run_started = None;
    let _ = app.worker.lock().unwrap().take();
    drop(app);
    refresh_tray();
}

fn request_exit() {
    let Some(app) = APP.lock().unwrap().clone() else {
        return;
    };
    {
        let bridging = app.lock().unwrap().state != "idle";
        if bridging {
            {
                let mut guard = app.lock().unwrap();
                guard.stop.store(true, Ordering::SeqCst);
                guard.state = "stopping".into();
            }
            let worker = app.lock().unwrap().worker.clone();
            TrayHandle::join_worker(&worker, Duration::from_secs(8));
            app.lock().unwrap().switch_mic_inner("system", false);
        }
        app.lock().unwrap().preview_cancel();
        let preview = app.lock().unwrap().preview_worker.clone();
        TrayHandle::join_worker(&preview, Duration::from_secs(8));
    }
    close_recordings();
    hide_toast();
    let hwnd = app.lock().unwrap().hwnd;
    unsafe {
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = HWND(hwnd as *mut _);
        data.uID = 1;
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        let _ = DestroyWindow(HWND(hwnd as *mut _));
    }
}

fn open_sound_settings() {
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
}

fn bring_to_foreground(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let mut attached = false;
        let mut fg_tid = 0u32;
        if fg.0 != std::ptr::null_mut() && fg != hwnd {
            fg_tid = GetWindowThreadProcessId(fg, None);
            let our_tid = windows::Win32::System::Threading::GetCurrentThreadId();
            if fg_tid != 0 && fg_tid != our_tid {
                attached = windows::Win32::System::Threading::AttachThreadInput(our_tid, fg_tid, true)
                    .as_bool();
            }
        }
        let _ = SetForegroundWindow(hwnd);
        if attached && fg_tid != 0 {
            let _ = windows::Win32::System::Threading::AttachThreadInput(
                windows::Win32::System::Threading::GetCurrentThreadId(),
                fg_tid,
                false,
            );
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_SHOW {
        return LRESULT(on_show_request(hwnd));
    }
    if msg == WM_OPEN_PANEL {
        PANEL_REQUESTED.store(false, Ordering::SeqCst);
        if show_panel(panel_open()) == crate::tray_instance::RAISE_PANEL {
            crate::win::ui::raise_panel();
            if let Some(hwnd) = crate::win::ui::panel_hwnd() {
                bring_to_foreground(hwnd);
            }
        } else {
            *IGNORE_TRAY_UNTIL.lock().unwrap() = None;
            popup(hwnd);
        }
        return LRESULT(0);
    }
    if msg == WM_RAISE {
        crate::win::ui::raise_panel();
        if let Some(panel) = crate::win::ui::panel_hwnd() {
            bring_to_foreground(panel);
        }
        return LRESULT(crate::tray_instance::SHOW_ACK);
    }
    let taskbar = TASKBAR_MSG.load(Ordering::SeqCst);
    if taskbar != 0 && msg == taskbar {
        ensure_icon(hwnd, true);
        return LRESULT(0);
    }
    if msg == WM_TRAY {
        let event = (lparam.0 as u32) & 0xFFFF;
        if matches!(
            event,
            WM_LBUTTONUP | WM_RBUTTONUP | WM_LBUTTONDBLCLK | WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT
        ) {
            popup(hwnd);
            return LRESULT(0);
        }
    } else if msg == WM_STATUS {
        drain_status();
        return LRESULT(0);
    } else if msg == WM_DONE {
        finish_bridge();
        return LRESULT(0);
    } else if msg == WM_RECORDINGS {
        if let Some(app) = APP.lock().unwrap().clone() {
            let mut app = app.lock().unwrap();
            if wparam.0 == 1 {
                app.recordings_finished();
            } else {
                let live = REC_LIVE.lock().unwrap().clone();
                if !live.is_empty() {
                    app.rec_status = live;
                }
                crate::win::ui::notify_recordings_changed();
            }
        }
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

fn on_show_request(hwnd: HWND) -> isize {
    log_line("second launch");
    let icon_ok = {
        ensure_icon(hwnd, true);
        true
    };
    if show_panel(panel_open()) == crate::tray_instance::RAISE_PANEL {
        crate::win::ui::raise_panel();
        if let Some(panel) = crate::win::ui::panel_hwnd() {
            bring_to_foreground(panel);
        }
        return crate::tray_instance::SHOW_ACK;
    }
    if PANEL_REQUESTED.swap(true, Ordering::SeqCst) {
        return crate::tray_instance::SHOW_ACK;
    }
    let posted = unsafe { PostMessageW(hwnd, WM_OPEN_PANEL, WPARAM(0), LPARAM(0)).is_ok() };
    if posted || icon_ok {
        crate::tray_instance::SHOW_ACK
    } else {
        PANEL_REQUESTED.store(false, Ordering::SeqCst);
        0
    }
}

fn popup(hwnd: HWND) {
    if let Some(until) = *IGNORE_TRAY_UNTIL.lock().unwrap() {
        if Instant::now() < until {
            return;
        }
    }
    if panel_open() {
        if crate::win::ui::panel_can_dismiss() {
            crate::win::ui::close_panel();
            *IGNORE_TRAY_UNTIL.lock().unwrap() = Some(Instant::now() + TRAY_CLICK_GUARD);
        }
        return;
    }
    *IGNORE_TRAY_UNTIL.lock().unwrap() = Some(Instant::now() + TRAY_CLICK_GUARD);
    hide_toast();
    let Some(app) = APP.lock().unwrap().clone() else {
        return;
    };
    app.lock().unwrap().read_mics();
    let cmd = crate::win::ui::PanelWindow::show(app.clone(), hwnd, icon_rect(hwnd));
    if cmd == "settings" {
        open_sound_settings();
    } else if cmd == "recordings" {
        let listed = app.lock().unwrap().recordings_listed();
        show_recordings(app.clone());
        if !listed {
            app.lock().unwrap().refresh_recordings();
        }
    } else if cmd == "exit" {
        request_exit();
    }
}

#[allow(dead_code)]
fn _keep() {
    let _ = (SHOWN, TITLE);
}
