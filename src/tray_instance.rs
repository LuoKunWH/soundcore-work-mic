//! Second-launch decisions. A second launch never starts the microphone bridge.

pub const MUTEX_NAME: &str = "Local\\KunSoundcoreWorkMicTray";
pub const WINDOW_CLASS: &str = "KunSoundcoreWorkMicTrayWindow";
pub const PANEL_CLASS: &str = "KunSoundcoreWorkMicTrayPanel";
pub const TASKBAR_MESSAGE: &str = "TaskbarCreated";

pub const WM_APP: u32 = 0x8000;
pub const WM_SHOW: u32 = WM_APP + 6;
pub const WM_OPEN_PANEL: u32 = WM_APP + 7;
pub const WM_RAISE: u32 = WM_APP + 8;
pub const SHOW_ACK: isize = 1;

pub const FIND_ATTEMPTS: u32 = 30;
pub const FIND_PAUSE_S: f64 = 0.1;
pub const SIGNAL_TIMEOUT_MS: u32 = 3000;
pub const PANEL_WAIT_S: f64 = 1.0;
pub const ADD_ATTEMPTS: u32 = 3;
pub const ADD_PAUSE_S: f64 = 0.2;

pub const START: &str = "start";
pub const SHOWN: &str = "shown";
pub const UNREACHABLE: &str = "unreachable";
pub const KEEP_ICON: &str = "keep";
pub const RESTORE_ICON: &str = "restore";
pub const RAISE_PANEL: &str = "raise";
pub const OPEN_PANEL: &str = "open";

pub const UNREACHABLE_MESSAGE: &str = "录音豆麦克风已经在运行，但这次没能联系上它。\n\n\
请打开任务管理器，结束「录音豆麦克风」。\
如果进程名是 pythonw，只结束正在运行本程序的那一个，电脑上可能还有别的 Python 程序。\n\n\
结束后，再从桌面快捷方式重新启动。";

pub fn signal_answered(sent: bool, reply: isize) -> bool {
    sent && reply == SHOW_ACK
}

pub fn second_launch(
    owns_lock: bool,
    mut find_window: impl FnMut() -> bool,
    mut signal: impl FnMut() -> bool,
    mut raise_panel: impl FnMut(),
    mut sleep: impl FnMut(f64),
) -> &'static str {
    if owns_lock {
        return START;
    }
    for attempt in 0..FIND_ATTEMPTS {
        if find_window() {
            if signal() {
                raise_panel();
                return SHOWN;
            }
            return UNREACHABLE;
        }
        if attempt + 1 < FIND_ATTEMPTS {
            sleep(FIND_PAUSE_S);
        }
    }
    UNREACHABLE
}

pub fn icon_action(modify_ok: bool, visible: Option<bool>) -> &'static str {
    if modify_ok && visible != Some(false) {
        KEEP_ICON
    } else {
        RESTORE_ICON
    }
}

pub fn show_panel(open_already: bool) -> &'static str {
    if open_already {
        RAISE_PANEL
    } else {
        OPEN_PANEL
    }
}

pub fn await_panel(
    mut find_panel: impl FnMut() -> bool,
    mut raise_hwnd: impl FnMut(),
    mut sleep: impl FnMut(f64),
    mut clock: impl FnMut() -> f64,
    wait_s: f64,
    pause_s: f64,
) -> bool {
    let deadline = clock() + wait_s;
    loop {
        if find_panel() {
            raise_hwnd();
            return true;
        }
        let remaining = deadline - clock();
        if remaining <= 0.0 {
            return false;
        }
        sleep(if pause_s < remaining { pause_s } else { remaining });
    }
}
