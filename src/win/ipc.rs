//! Minimal Win32 IPC (`WM_COPYDATA`), Job Object lifecycle, and named stop-event helpers.
//! Keeps the resident Tray Host completely free of Direct2D, Direct3D, Composition, WinRT, and Tokio.

#![cfg(windows)]

use crate::tray_model::Notice;
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, CREATE_NO_WINDOW,
    EVENT_ALL_ACCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, LoadImageW, SendMessageTimeoutW, HICON, IMAGE_ICON, LR_LOADFROMFILE,
    SMTO_ABORTIFHUNG, SMTO_NORMAL, WM_COPYDATA,
};

pub const IPC_HOST_SNAPSHOT: usize = 1;
pub const IPC_PANEL_READY: usize = 2;
pub const IPC_PANEL_CLOSING: usize = 3;
pub const IPC_PANEL_CMD: usize = 4;
pub const IPC_SYSTEM_MIC: usize = 5;
pub const IPC_REC_READY: usize = 6;
pub const IPC_REC_CLOSED: usize = 7;
pub const IPC_REC_BUSY: usize = 8;
pub const IPC_TOAST_READY: usize = 9;
pub const IPC_TOAST_CLOSED: usize = 10;
pub const IPC_BRIDGE_STATUS: usize = 11;
pub const IPC_BRIDGE_DONE: usize = 12;

pub const ENV_HOST_STATE: &str = "SC_HOST_STATE";
pub const ENV_TOAST_JSON: &str = "SC_TOAST_JSON";
pub const ENV_SYSTEM_MIC: &str = "SC_SYSTEM_MIC";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSnapshot {
    pub state: String,
    pub notice: Option<Notice>,
    pub run_started_ms: Option<u64>,
    pub auto_clean: bool,
    pub system_mic: String,
}

impl Default for HostSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            notice: None,
            run_started_ms: None,
            auto_clean: true,
            system_mic: String::new(),
        }
    }
}

impl HostSnapshot {
    pub fn to_json(&self) -> String {
        let notice = self.notice.as_ref().map(notice_to_value);
        json!({
            "state": self.state,
            "notice": notice,
            "run_started_ms": self.run_started_ms,
            "auto_clean": self.auto_clean,
            "system_mic": self.system_mic,
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Option<Self> {
        let val: Value = serde_json::from_str(text).ok()?;
        let obj = val.as_object()?;
        let state = obj
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("idle")
            .to_string();
        let notice = obj.get("notice").and_then(notice_from_value);
        let run_started_ms = obj.get("run_started_ms").and_then(Value::as_u64);
        let auto_clean = obj
            .get("auto_clean")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let system_mic = obj
            .get("system_mic")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Some(Self {
            state,
            notice,
            run_started_ms,
            auto_clean,
            system_mic,
        })
    }
}

pub fn notice_to_value(notice: &Notice) -> Value {
    json!({
        "tone": notice.tone,
        "title": notice.title,
        "body": notice.body,
        "state": notice.state,
        "toast": notice.toast,
        "sticky": notice.sticky,
    })
}

pub fn notice_from_value(val: &Value) -> Option<Notice> {
    let obj = val.as_object()?;
    Some(Notice {
        tone: obj.get("tone")?.as_str()?.to_string(),
        title: obj.get("title")?.as_str()?.to_string(),
        body: obj.get("body")?.as_str()?.to_string(),
        state: obj.get("state").and_then(Value::as_str).map(String::from),
        toast: obj.get("toast").and_then(Value::as_bool).unwrap_or(false),
        sticky: obj.get("sticky").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub fn notice_to_json(notice: &Notice) -> String {
    notice_to_value(notice).to_string()
}

pub fn notice_from_json(text: &str) -> Option<Notice> {
    let val: Value = serde_json::from_str(text).ok()?;
    notice_from_value(&val)
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn send_ipc(target: HWND, tag: usize, payload: &str) -> bool {
    if target.0.is_null() {
        return false;
    }
    let bytes = payload.as_bytes();
    let cds = COPYDATASTRUCT {
        dwData: tag,
        cbData: bytes.len() as u32,
        lpData: if bytes.is_empty() {
            std::ptr::null_mut()
        } else {
            bytes.as_ptr() as *mut _
        },
    };
    unsafe {
        let mut result = 0usize;
        let ok = SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            1500,
            Some(&mut result),
        );
        ok.0 != 0
    }
}

pub fn decode_copydata(lparam: LPARAM) -> Option<(usize, String)> {
    if lparam.0 == 0 {
        return None;
    }
    unsafe {
        let cds = &*(lparam.0 as *const COPYDATASTRUCT);
        let text = if cds.cbData == 0 || cds.lpData.is_null() {
            String::new()
        } else {
            let slice = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
            String::from_utf8_lossy(slice).into_owned()
        };
        Some((cds.dwData, text))
    }
}

/// Parent-bound Windows Job Object: guarantees all spawned UI/bridge children exit if the
/// resident Tray Host terminates for any reason (zero orphan processes).
pub struct ChildJob {
    handle: isize,
}

impl ChildJob {
    pub fn new() -> Self {
        let handle = unsafe {
            let Ok(job) = CreateJobObjectW(None, None) else {
                return Self { handle: 0 };
            };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            job.0 as isize
        };
        Self { handle }
    }

    pub fn spawn_self(&self, args: &[&str], envs: &[(&str, &str)]) -> Option<ChildProc> {
        let exe = std::env::current_exe().ok()?;
        let mut cmd = Command::new(exe);
        cmd.args(args);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.creation_flags(CREATE_NO_WINDOW.0);
        let child = cmd.spawn().ok()?;
        if self.handle != 0 {
            unsafe {
                let job = HANDLE(self.handle as *mut _);
                let raw = HANDLE(child.as_raw_handle() as *mut _);
                let _ = AssignProcessToJobObject(job, raw);
            }
        }
        Some(ChildProc { child })
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.handle as *mut _));
            }
        }
    }
}

pub struct ChildProc {
    child: Child,
}

impl ChildProc {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn wait_timeout(&mut self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return true,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }

    pub fn kill_and_reap(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct StopEvent {
    handle: isize,
}

impl StopEvent {
    pub fn create(name: &str) -> Option<Self> {
        let w = wide(name);
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR(w.as_ptr())).ok()? };
        Some(Self {
            handle: handle.0 as isize,
        })
    }

    pub fn open(name: &str) -> Option<Self> {
        let w = wide(name);
        let handle = unsafe { OpenEventW(EVENT_ALL_ACCESS, false, PCWSTR(w.as_ptr())).ok()? };
        Some(Self {
            handle: handle.0 as isize,
        })
    }

    pub fn signal(&self) {
        if self.handle != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(self.handle as *mut _));
            }
        }
    }

    pub fn wait_ms(&self, ms: u32) -> bool {
        if self.handle == 0 {
            return true;
        }
        unsafe { WaitForSingleObject(HANDLE(self.handle as *mut _), ms).0 == 0 }
    }
}

impl Drop for StopEvent {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.handle as *mut _));
            }
        }
    }
}

pub fn root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn log_line(message: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(root().join("tray.log"))
    {
        let _ = writeln!(file, "{message}");
    }
}

static APP_ICON_CACHE: Mutex<Option<(isize, isize)>> = Mutex::new(None);

fn load_icon_sized(path: &std::path::Path, size: i32) -> HICON {
    let w = wide(&path.to_string_lossy());
    unsafe {
        LoadImageW(
            None,
            PCWSTR(w.as_ptr()),
            IMAGE_ICON,
            size,
            size,
            LR_LOADFROMFILE,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default()
    }
}

/// Cached application icons (32x32 big, 16x16 small) for the Recordings window taskbar button.
pub fn app_icons() -> (HICON, HICON) {
    let mut cache = APP_ICON_CACHE.lock().unwrap();
    if let Some((big, small)) = *cache {
        return (HICON(big as *mut _), HICON(small as *mut _));
    }
    let dir = root().join("tray_icons");
    let primary = dir.join("app.ico");
    let path = if primary.exists() {
        primary
    } else {
        dir.join("tray-idle.ico")
    };
    let big = if path.exists() {
        load_icon_sized(&path, 32)
    } else {
        HICON::default()
    };
    let small = if path.exists() {
        load_icon_sized(&path, 16)
    } else {
        HICON::default()
    };
    *cache = Some((big.0 as isize, small.0 as isize));
    (big, small)
}

pub fn clear_app_icon_cache() {
    if let Some((big, small)) = APP_ICON_CACHE.lock().unwrap().take() {
        unsafe {
            if big != 0 {
                let _ = DestroyIcon(HICON(big as *mut _));
            }
            if small != 0 {
                let _ = DestroyIcon(HICON(small as *mut _));
            }
        }
    }
}
