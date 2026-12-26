//! Ultra-lightweight 1-thread Windows Tray Host (~1.5-2.2 MB Private RAM).
//!
//! Deliberately avoids loading Direct2D, Direct3D/WARP, DirectWrite, Windows.UI.Composition,
//! WinRT Bluetooth, WASAPI, COM, and Tokio. All frosted glass UI surfaces and BLE bridge sessions
//! run in on-demand child processes bound via a Windows Job Object so closing any surface or
//! stopping a bridge instantly returns 100% of graphics/Bluetooth/audio memory to the OS.

#![cfg(windows)]

use crate::recording_store::{RecordingStore, FILE_NAME};
use crate::tray_instance::{
    await_panel, second_launch, show_panel, signal_answered, FIND_PAUSE_S, MUTEX_NAME,
    PANEL_CLASS, PANEL_WAIT_S, RAISE_PANEL, SHOW_ACK, SIGNAL_TIMEOUT_MS, START, TASKBAR_MESSAGE,
    UNREACHABLE, UNREACHABLE_MESSAGE, WINDOW_CLASS, WM_OPEN_PANEL, WM_RAISE, WM_SHOW,
};
use crate::tray_model::{busy, interpret, started, tooltip, Notice};
use crate::version;
use crate::win::ipc::{
    decode_copydata, log_line, notice_to_json, now_epoch_ms, root, send_ipc, wide, ChildJob,
    ChildProc, HostSnapshot, StopEvent, ENV_HOST_STATE, ENV_SYSTEM_MIC, ENV_TOAST_JSON,
    IPC_BRIDGE_DONE, IPC_BRIDGE_STATUS, IPC_HOST_SNAPSHOT, IPC_PANEL_CLOSING, IPC_PANEL_CMD,
    IPC_PANEL_READY, IPC_REC_BUSY, IPC_REC_CLOSED, IPC_REC_READY, IPC_SYSTEM_MIC, IPC_TOAST_CLOSED,
    IPC_TOAST_READY,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP,
    NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW,
    NOTIFYICONIDENTIFIER, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, FindWindowW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
    IsWindow, KillTimer, LoadIconW, LoadImageW, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SendMessageTimeoutW, SetForegroundWindow, SetTimer,
    ShowWindow, TranslateMessage, HICON, IDI_APPLICATION, IMAGE_ICON, LR_LOADFROMFILE,
    MB_ICONINFORMATION, MSG, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

const WM_TRAY: u32 = WM_APP + 1;
const TRAY_CLICK_GUARD: Duration = Duration::from_millis(400);
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;
const TIMER_BRIDGE_WATCH: usize = 1;

static TASKBAR_MSG: AtomicU32 = AtomicU32::new(0);
static PANEL_REQUESTED: AtomicBool = AtomicBool::new(false);
static TRAY_ICON_CACHE: Mutex<Option<HashMap<String, isize>>> = Mutex::new(None);
static HOST: Mutex<Option<HostState>> = Mutex::new(None);

struct HostState {
    hwnd: isize,
    job: ChildJob,
    store: RecordingStore,
    snapshot: HostSnapshot,
    panel_hwnd: isize,
    panel_child: Option<ChildProc>,
    rec_hwnd: isize,
    rec_child: Option<ChildProc>,
    rec_busy: String,
    toast_hwnd: isize,
    toast_child: Option<ChildProc>,
    bridge_child: Option<ChildProc>,
    bridge_stop: Option<StopEvent>,
    bridge_seq: u32,
    ignore_tray_until: Option<Instant>,
    icon_state: String,
    icon_tip: String,
    icon_added: bool,
}

impl HostState {
    fn panel_alive(&mut self) -> Option<HWND> {
        if self.panel_hwnd != 0 {
            let h = HWND(self.panel_hwnd as *mut _);
            if unsafe { IsWindow(h).as_bool() } {
                return Some(h);
            }
            self.panel_hwnd = 0;
        }
        if let Some(child) = self.panel_child.as_mut() {
            if !child.is_alive() {
                self.panel_child = None;
            }
        }
        None
    }

    fn rec_alive(&mut self) -> Option<HWND> {
        if self.rec_hwnd != 0 {
            let h = HWND(self.rec_hwnd as *mut _);
            if unsafe { IsWindow(h).as_bool() } {
                return Some(h);
            }
            self.rec_hwnd = 0;
            self.rec_busy.clear();
        }
        if let Some(child) = self.rec_child.as_mut() {
            if !child.is_alive() {
                self.rec_child = None;
                self.rec_busy.clear();
            }
        }
        None
    }

    fn close_toast(&mut self) {
        if self.toast_hwnd != 0 {
            let h = HWND(self.toast_hwnd as *mut _);
            if unsafe { IsWindow(h).as_bool() } {
                unsafe {
                    let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            self.toast_hwnd = 0;
        }
        if let Some(child) = self.toast_child.as_mut() {
            if !child.is_alive() {
                self.toast_child = None;
            }
        }
    }

    fn spawn_toast(&mut self, notice: &Notice) {
        if !notice.toast || notice.title.is_empty() || self.panel_alive().is_some() {
            return;
        }
        self.close_toast();
        let hwnd = HWND(self.hwnd as *mut _);
        let anchor = icon_rect(hwnd).unwrap_or(RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        });
        let host_s = self.hwnd.to_string();
        let l = anchor.left.to_string();
        let t = anchor.top.to_string();
        let r = anchor.right.to_string();
        let b = anchor.bottom.to_string();
        let json = notice_to_json(notice);
        self.toast_child = self.job.spawn_self(
            &["--ui-toast", &host_s, &l, &t, &r, &b],
            &[(ENV_TOAST_JSON, &json)],
        );
    }

    fn push_snapshot(&mut self) {
        let json = self.snapshot.to_json();
        if let Some(ph) = self.panel_alive() {
            let _ = send_ipc(ph, IPC_HOST_SNAPSHOT, &json);
        }
        if let Some(rh) = self.rec_alive() {
            let _ = send_ipc(rh, IPC_HOST_SNAPSHOT, &json);
        }
    }

    fn sync_tray_icon(&mut self, force: bool) {
        let hwnd = HWND(self.hwnd as *mut _);
        let state = self.snapshot.state.clone();
        let tip = tooltip(&state);
        if !force && self.icon_added && self.icon_state == state && self.icon_tip == tip {
            return;
        }
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = load_tray_icon(&state);
        let tip_w: Vec<u16> = tip.encode_utf16().take(127).collect();
        for (idx, ch) in tip_w.iter().enumerate() {
            data.szTip[idx] = *ch;
        }
        unsafe {
            if !self.icon_added {
                let mut added = false;
                for _ in 0..3 {
                    if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
                        added = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                self.icon_added = added;
            } else if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                    let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
                }
            }
        }
        self.icon_state = state;
        self.icon_tip = tip;
    }

    fn open_or_toggle_panel(&mut self) {
        if let Some(until) = self.ignore_tray_until {
            if Instant::now() < until {
                return;
            }
        }
        if let Some(ph) = self.panel_alive() {
            unsafe {
                let _ = PostMessageW(ph, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            self.panel_hwnd = 0;
            self.ignore_tray_until = Some(Instant::now() + TRAY_CLICK_GUARD);
            return;
        }
        // Prevent double-spawning while a panel child is already initializing (<120ms).
        if let Some(child) = self.panel_child.as_mut() {
            if child.is_alive() {
                return;
            }
            self.panel_child = None;
        }
        self.ignore_tray_until = Some(Instant::now() + TRAY_CLICK_GUARD);
        self.close_toast();
        let hwnd = HWND(self.hwnd as *mut _);
        let anchor = icon_rect(hwnd).unwrap_or(RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        });
        let host_s = self.hwnd.to_string();
        let l = anchor.left.to_string();
        let t = anchor.top.to_string();
        let r = anchor.right.to_string();
        let b = anchor.bottom.to_string();
        let state_json = self.snapshot.to_json();
        if let Some(child) = self.job.spawn_self(
            &["--ui-panel", &host_s, &l, &t, &r, &b],
            &[(ENV_HOST_STATE, &state_json)],
        ) {
            unsafe {
                let _ = AllowSetForegroundWindow(child.pid());
            }
            self.panel_child = Some(child);
        }
    }

    fn start_bridge(&mut self) {
        if self.rec_alive().is_some() && self.rec_busy == "preview" {
            self.spawn_toast(&Notice {
                tone: "connect".into(),
                title: "正在试听录音".into(),
                body: "点窗口里的「停止」，或等它播完，再开始桥接。".into(),
                state: None,
                toast: true,
                sticky: false,
            });
            return;
        }
        if self.rec_alive().is_some() && self.rec_busy == "1" {
            self.spawn_toast(&Notice {
                tone: "connect".into(),
                title: "正在整理录音".into(),
                body: "等这一步做完再开始桥接。".into(),
                state: None,
                toast: true,
                sticky: false,
            });
            return;
        }
        if self.snapshot.state != "idle" {
            self.spawn_toast(&busy());
            return;
        }
        self.close_toast();
        self.snapshot.notice = None;
        self.snapshot.state = "starting".into();
        self.snapshot.run_started_ms = None;
        self.bridge_seq = self.bridge_seq.wrapping_add(1);
        let ev_name = format!(
            "Local\\KunSoundcoreBridgeStop_{}_{}",
            std::process::id(),
            self.bridge_seq
        );
        self.bridge_stop = StopEvent::create(&ev_name);
        let host_s = self.hwnd.to_string();
        let sys_mic = self.snapshot.system_mic.clone();
        self.bridge_child = self.job.spawn_self(
            &["--worker-bridge", &host_s, &ev_name],
            &[(ENV_SYSTEM_MIC, &sys_mic)],
        );
        if self.bridge_child.is_none() {
            self.snapshot.state = "idle".into();
            self.bridge_stop = None;
        } else {
            unsafe {
                let _ = SetTimer(HWND(self.hwnd as *mut _), TIMER_BRIDGE_WATCH, 1000, None);
            }
        }
        self.sync_tray_icon(false);
        self.push_snapshot();
    }

    fn stop_bridge(&mut self) {
        if self.snapshot.state == "idle" || self.snapshot.state == "stopping" {
            return;
        }
        self.snapshot.state = "stopping".into();
        if let Some(ev) = self.bridge_stop.as_ref() {
            ev.signal();
        }
        self.sync_tray_icon(false);
        self.push_snapshot();
    }

    fn open_recordings(&mut self) {
        if let Some(rh) = self.rec_alive() {
            if let Some(child) = self.rec_child.as_ref() {
                unsafe {
                    let _ = AllowSetForegroundWindow(child.pid());
                }
            }
            unsafe {
                let _ = ShowWindow(rh, SW_RESTORE);
                let _ = SetForegroundWindow(rh);
            }
            return;
        }
        if let Some(child) = self.rec_child.as_mut() {
            if child.is_alive() {
                return;
            }
            self.rec_child = None;
        }
        let host_s = self.hwnd.to_string();
        let state_json = self.snapshot.to_json();
        if let Some(child) = self.job.spawn_self(
            &["--ui-recordings", &host_s],
            &[(ENV_HOST_STATE, &state_json)],
        ) {
            unsafe {
                let _ = AllowSetForegroundWindow(child.pid());
            }
            self.rec_child = Some(child);
        }
    }

    fn handle_bridge_status(&mut self, text: &str) {
        let notice = interpret(text);
        if let Some(next_state) = notice.state.clone() {
            if next_state == "running" && self.snapshot.state != "running" {
                self.snapshot.run_started_ms = Some(now_epoch_ms());
            } else if next_state != "running" {
                self.snapshot.run_started_ms = None;
            }
            self.snapshot.state = next_state;
        }
        if notice.sticky || !notice.title.is_empty() {
            self.snapshot.notice = Some(notice.clone());
        }
        if notice.toast {
            self.spawn_toast(&notice);
        }
        self.sync_tray_icon(false);
        self.push_snapshot();
    }

    fn finish_bridge(&mut self) {
        unsafe {
            let _ = KillTimer(HWND(self.hwnd as *mut _), TIMER_BRIDGE_WATCH);
        }
        if let Some(mut child) = self.bridge_child.take() {
            let _ = child.wait_timeout(Duration::from_millis(500));
        }
        self.bridge_stop = None;
        self.snapshot.state = "idle".into();
        self.snapshot.run_started_ms = None;
        self.sync_tray_icon(false);
        self.push_snapshot();
    }

    fn request_exit(&mut self) {
        unsafe {
            let _ = KillTimer(HWND(self.hwnd as *mut _), TIMER_BRIDGE_WATCH);
        }
        if let Some(ev) = self.bridge_stop.as_ref() {
            ev.signal();
        }
        if let Some(mut bridge) = self.bridge_child.take() {
            self.snapshot.state = "stopping".into();
            self.sync_tray_icon(false);
            // Give the bridge worker up to 8s to disconnect BLE and restore system default mic.
            if !bridge.wait_timeout(Duration::from_secs(8)) {
                bridge.kill_and_reap();
            }
        }
        self.bridge_stop = None;
        if let Some(ph) = self.panel_alive() {
            unsafe {
                let _ = PostMessageW(ph, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(rh) = self.rec_alive() {
            unsafe {
                let _ = PostMessageW(rh, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        self.close_toast();
        if let Some(mut rec) = self.rec_child.take() {
            let _ = rec.wait_timeout(Duration::from_millis(1500));
        }
        if let Some(mut panel) = self.panel_child.take() {
            let _ = panel.wait_timeout(Duration::from_millis(500));
        }
        let hwnd = HWND(self.hwnd as *mut _);
        unsafe {
            let mut data = NOTIFYICONDATAW::default();
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = hwnd;
            data.uID = 1;
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub fn run() -> i32 {
    unsafe {
        let mutex_name = wide(MUTEX_NAME);
        let mutex = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())).ok();
        let owns_lock = mutex.is_some()
            && windows::Win32::Foundation::GetLastError()
                != windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
        let outcome = second_launch(
            owns_lock,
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
            lpfnWndProc: Some(host_wndproc),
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

        let store = RecordingStore::new(root().join(FILE_NAME));
        let auto_clean = store.enabled();
        let mut state = HostState {
            hwnd: hwnd.0 as isize,
            job: ChildJob::new(),
            store,
            snapshot: HostSnapshot {
                state: "idle".into(),
                notice: None,
                run_started_ms: None,
                auto_clean,
                system_mic: String::new(),
            },
            panel_hwnd: 0,
            panel_child: None,
            rec_hwnd: 0,
            rec_child: None,
            rec_busy: String::new(),
            toast_hwnd: 0,
            toast_child: None,
            bridge_child: None,
            bridge_stop: None,
            bridge_seq: 0,
            ignore_tray_until: None,
            icon_state: String::new(),
            icon_tip: String::new(),
            icon_added: false,
        };
        state.sync_tray_icon(true);
        state.spawn_toast(&started());
        *HOST.lock().unwrap() = Some(state);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        HOST.lock().unwrap().take();
        clear_tray_icon_cache();
        let _ = mutex;
        0
    }
}

fn trim_host_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn load_tray_icon(state: &str) -> HICON {
    let key = match state {
        "starting" | "stopping" => "connect",
        "waiting" => "wait",
        "running" => "run",
        _ => "idle",
    };
    let mut cache = TRAY_ICON_CACHE.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if let Some(&raw) = map.get(key) {
        return HICON(raw as *mut _);
    }
    let path = root().join("tray_icons").join(format!("tray-{key}.ico"));
    if path.exists() {
        let w = wide(&path.to_string_lossy());
        let handle = unsafe {
            LoadImageW(None, PCWSTR(w.as_ptr()), IMAGE_ICON, 32, 32, LR_LOADFROMFILE)
                .map(|h| HICON(h.0))
                .unwrap_or_default()
        };
        if !handle.0.is_null() {
            map.insert(key.to_string(), handle.0 as isize);
            return handle;
        }
    }
    unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() }
}

fn clear_tray_icon_cache() {
    if let Some(map) = TRAY_ICON_CACHE.lock().unwrap().take() {
        for raw in map.into_values() {
            if raw != 0 {
                unsafe {
                    let _ = DestroyIcon(HICON(raw as *mut _));
                }
            }
        }
    }
}

fn icon_rect(hwnd: HWND) -> Option<RECT> {
    let mut id = NOTIFYICONIDENTIFIER::default();
    id.cbSize = std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32;
    id.hWnd = hwnd;
    id.uID = 1;
    unsafe { Shell_NotifyIconGetRect(&id).ok() }
}

fn open_sound_settings() {
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:sound"),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn bring_to_foreground(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let mut attached = false;
        let mut fg_tid = 0u32;
        if !fg.0.is_null() && fg != hwnd {
            fg_tid = GetWindowThreadProcessId(fg, None);
            let our_tid = windows::Win32::System::Threading::GetCurrentThreadId();
            if fg_tid != 0 && fg_tid != our_tid {
                attached =
                    windows::Win32::System::Threading::AttachThreadInput(our_tid, fg_tid, true)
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
            unsafe {
                if let Ok(hwnd) = FindWindowW(PCWSTR(wcls.as_ptr()), None) {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != 0 {
                        let _ = AllowSetForegroundWindow(pid);
                    }
                    let _ = signal_message(hwnd, WM_RAISE);
                }
            }
        },
        |seconds| thread::sleep(Duration::from_secs_f64(seconds)),
        || started.elapsed().as_secs_f64(),
        PANEL_WAIT_S,
        FIND_PAUSE_S,
    );
}

fn on_show_request(hwnd: HWND) -> isize {
    log_line("second launch");
    let open = {
        let mut guard = HOST.lock().unwrap();
        if let Some(host) = guard.as_mut() {
            host.sync_tray_icon(true);
            if let Some(ph) = host.panel_alive() {
                if let Some(child) = host.panel_child.as_ref() {
                    unsafe {
                        let _ = AllowSetForegroundWindow(child.pid());
                    }
                }
                unsafe {
                    let _ = PostMessageW(ph, WM_RAISE, WPARAM(0), LPARAM(0));
                }
                bring_to_foreground(ph);
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if show_panel(open) == RAISE_PANEL {
        return SHOW_ACK;
    }
    if PANEL_REQUESTED.swap(true, Ordering::SeqCst) {
        return SHOW_ACK;
    }
    let posted = unsafe { PostMessageW(hwnd, WM_OPEN_PANEL, WPARAM(0), LPARAM(0)).is_ok() };
    if posted {
        SHOW_ACK
    } else {
        PANEL_REQUESTED.store(false, Ordering::SeqCst);
        0
    }
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_SHOW {
        return LRESULT(on_show_request(hwnd));
    }
    if msg == WM_OPEN_PANEL {
        PANEL_REQUESTED.store(false, Ordering::SeqCst);
        if let Some(host) = HOST.lock().unwrap().as_mut() {
            if let Some(ph) = host.panel_alive() {
                let _ = PostMessageW(ph, WM_RAISE, WPARAM(0), LPARAM(0));
                bring_to_foreground(ph);
            } else {
                host.ignore_tray_until = None;
                host.open_or_toggle_panel();
            }
        }
        return LRESULT(0);
    }
    if msg == WM_RAISE {
        if let Some(host) = HOST.lock().unwrap().as_mut() {
            if let Some(ph) = host.panel_alive() {
                if let Some(child) = host.panel_child.as_ref() {
                    let _ = AllowSetForegroundWindow(child.pid());
                }
                let _ = PostMessageW(ph, WM_RAISE, WPARAM(0), LPARAM(0));
                bring_to_foreground(ph);
            }
        }
        return LRESULT(SHOW_ACK);
    }
    let taskbar = TASKBAR_MSG.load(Ordering::SeqCst);
    if taskbar != 0 && msg == taskbar {
        if let Some(host) = HOST.lock().unwrap().as_mut() {
            host.icon_added = false;
            host.sync_tray_icon(true);
        }
        return LRESULT(0);
    }
    if msg == WM_TRAY {
        let event = (lparam.0 as u32) & 0xFFFF;
        if matches!(
            event,
            WM_LBUTTONUP
                | WM_RBUTTONUP
                | WM_LBUTTONDBLCLK
                | WM_CONTEXTMENU
                | NIN_SELECT
                | NIN_KEYSELECT
        ) {
            if let Some(host) = HOST.lock().unwrap().as_mut() {
                host.open_or_toggle_panel();
            }
            return LRESULT(0);
        }
    } else if msg == WM_COPYDATA {
        if let Some((tag, payload)) = decode_copydata(lparam) {
            let mut open_settings = false;
            if let Some(host) = HOST.lock().unwrap().as_mut() {
                match tag {
                    IPC_PANEL_READY => {
                        if let Ok(h) = payload.parse::<isize>() {
                            host.panel_hwnd = h;
                            host.push_snapshot();
                        }
                    }
                    IPC_PANEL_CLOSING => {
                        host.panel_hwnd = 0;
                        host.ignore_tray_until = Some(Instant::now() + TRAY_CLICK_GUARD);
                        trim_host_working_set();
                    }
                    IPC_SYSTEM_MIC => {
                        if !payload.is_empty() {
                            host.snapshot.system_mic = payload;
                        }
                    }
                    IPC_PANEL_CMD => match payload.as_str() {
                        "start" => host.start_bridge(),
                        "stop" => host.stop_bridge(),
                        "auto_clean:1" => {
                            host.store.set_enabled(true);
                            host.snapshot.auto_clean = true;
                            log_line("auto clean=on");
                            host.push_snapshot();
                        }
                        "auto_clean:0" => {
                            host.store.set_enabled(false);
                            host.snapshot.auto_clean = false;
                            log_line("auto clean=off");
                            host.push_snapshot();
                        }
                        "recordings" => {
                            host.panel_hwnd = 0;
                            host.open_recordings();
                        }
                        "settings" => {
                            host.panel_hwnd = 0;
                            open_settings = true;
                        }
                        "exit" => {
                            host.panel_hwnd = 0;
                            host.request_exit();
                        }
                        _ => {}
                    },
                    IPC_REC_READY => {
                        if let Ok(h) = payload.parse::<isize>() {
                            host.rec_hwnd = h;
                            host.push_snapshot();
                        }
                    }
                    IPC_REC_CLOSED => {
                        host.rec_hwnd = 0;
                        host.rec_busy.clear();
                        trim_host_working_set();
                    }
                    IPC_REC_BUSY => {
                        host.rec_busy = payload;
                    }
                    IPC_TOAST_READY => {
                        if let Ok(h) = payload.parse::<isize>() {
                            host.toast_hwnd = h;
                        }
                    }
                    IPC_TOAST_CLOSED => {
                        host.toast_hwnd = 0;
                        trim_host_working_set();
                    }
                    IPC_BRIDGE_STATUS => {
                        host.handle_bridge_status(&payload);
                    }
                    IPC_BRIDGE_DONE => {
                        host.finish_bridge();
                        trim_host_working_set();
                    }
                    _ => {}
                }
            }
            if open_settings {
                open_sound_settings();
            }
        }
        return LRESULT(1);
    } else if msg == WM_TIMER {
        if wparam.0 == TIMER_BRIDGE_WATCH {
            if let Some(host) = HOST.lock().unwrap().as_mut() {
                let exited = host
                    .bridge_child
                    .as_mut()
                    .map(|c| !c.is_alive())
                    .unwrap_or(true);
                if exited {
                    host.finish_bridge();
                }
            }
        }
        return LRESULT(0);
    } else if msg == WM_DESTROY {
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
