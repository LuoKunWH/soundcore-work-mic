//! On-demand BLE + WASAPI microphone bridge child worker (`--worker-bridge`).
//! Runs only while bridging is active; exiting returns 100% of WinRT Bluetooth, WASAPI,
//! Opus, and Tokio memory back to Windows immediately.

#![cfg(windows)]

use crate::recording_store::{RecordingStore, FILE_NAME};
use crate::win::ipc::{
    log_line, root, send_ipc, StopEvent, ENV_SYSTEM_MIC, IPC_BRIDGE_DONE, IPC_BRIDGE_STATUS,
};
use crate::win::live::run_cable_session;
use crate::win::mic;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

fn switch_mic(target: &str, system_mic: &Arc<Mutex<String>>) -> bool {
    let Some(mics) = mic::read() else {
        log_line(&format!("mic switch target={target} manual=false ok=false"));
        return false;
    };
    if mics.current() == "system" {
        let mut saved = system_mic.lock().unwrap();
        if saved.is_empty() {
            *saved = mics.default_id.clone();
        }
    }
    let desired = if target == "bean" {
        mics.bean()
    } else {
        let saved = system_mic.lock().unwrap().clone();
        mics.system(&saved)
    };
    let Some(endpoint) = desired else {
        log_line(&format!("mic switch target={target} manual=false ok=false"));
        return false;
    };
    let ok = if endpoint.id == mics.default_id {
        true
    } else {
        mic::set_default(&endpoint.id)
    };
    log_line(&format!("mic switch target={target} manual=false ok={ok}"));
    ok
}

pub fn run(host_hwnd_raw: isize, stop_event_name: &str) -> i32 {
    let host_hwnd = HWND(host_hwnd_raw as *mut _);
    let initial_sys = std::env::var(ENV_SYSTEM_MIC).unwrap_or_default();
    let system_mic = Arc::new(Mutex::new(initial_sys));
    if system_mic.lock().unwrap().is_empty() {
        if let Some(mics) = mic::read() {
            if mics.current() == "system" {
                *system_mic.lock().unwrap() = mics.default_id;
            }
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));

    // Watch both the host's named StopEvent and host HWND liveness so the bridge always stops cleanly.
    let stop_watch = stop.clone();
    let done_watch = done.clone();
    let ev_name = stop_event_name.to_string();
    let host_raw = host_hwnd_raw;
    let watcher = thread::spawn(move || {
        let ev = StopEvent::open(&ev_name);
        while !done_watch.load(Ordering::SeqCst) {
            let signaled = ev.as_ref().map(|e| e.wait_ms(80)).unwrap_or(false);
            let host_dead = host_raw != 0
                && unsafe { !IsWindow(HWND(host_raw as *mut _)).as_bool() };
            if signaled || host_dead {
                stop_watch.store(true, Ordering::SeqCst);
                break;
            }
            if ev.is_none() {
                thread::sleep(std::time::Duration::from_millis(80));
            }
        }
    });

    let store = Arc::new(RecordingStore::with_log(
        root().join(FILE_NAME),
        |line| log_line(line),
    ));

    let sys_for_status = system_mic.clone();
    let on_status: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |text: &str| {
        log_line(text);
        let _ = send_ipc(HWND(host_raw as *mut _), IPC_BRIDGE_STATUS, text);
        if text.contains("正在传输声音") {
            let _ = switch_mic("bean", &sys_for_status);
        }
    });
    let on_log: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|line: &str| {
        log_line(line);
    });

    let code = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(run_cable_session(
            stop.clone(),
            on_status,
            Some(store),
            on_log,
        )),
        Err(err) => {
            log_line(&format!("bridge runtime error: {err}"));
            2
        }
    };

    done.store(true, Ordering::SeqCst);
    let _ = watcher.join();

    // Always restore the user's system microphone before exiting.
    let _ = switch_mic("system", &system_mic);
    let _ = send_ipc(host_hwnd, IPC_BRIDGE_DONE, "");
    code
}
