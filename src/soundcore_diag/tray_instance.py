"""What a second launch does when the tray is already running.

The Windows code owns the mutex, the hidden window and the icon. This
module only decides, so the rule can be tested without a tray: a second
launch never starts the microphone bridge.

It finds the running window by WINDOW_CLASS and sends WM_SHOW. A reply of
SHOW_ACK means that copy will open its panel and put the tray icon back.
A window that does not understand the message (an older build returns 0)
or does not answer in time is unreachable.
"""

from __future__ import annotations

from soundcore_diag.tray_model import TITLE

# Unchanged so a new build can still see a copy that is already running.
MUTEX_NAME = "Local\\KunSoundcoreWorkMicTray"
WINDOW_CLASS = "KunSoundcoreWorkMicTrayWindow"
PANEL_CLASS = "KunSoundcoreWorkMicTrayPanel"
TASKBAR_MESSAGE = "TaskbarCreated"

WM_APP = 0x8000
# Free above the tray's own WM_APP + 1..5. The panel window uses +10 and +11.
WM_SHOW = WM_APP + 6
WM_OPEN_PANEL = WM_APP + 7
WM_RAISE = WM_APP + 8
SHOW_ACK = 1

# The hidden window is created before the first process pumps messages.
FIND_ATTEMPTS = 30
FIND_PAUSE_S = 0.1
SIGNAL_TIMEOUT_MS = 3000
# The panel is created on the next turn of that window's loop.
PANEL_WAIT_S = 1.0

# First creation, while the shell may still be starting.
ADD_ATTEMPTS = 3
ADD_PAUSE_S = 0.2

START = "start"
SHOWN = "shown"
UNREACHABLE = "unreachable"

KEEP_ICON = "keep"
RESTORE_ICON = "restore"
RAISE_PANEL = "raise"
OPEN_PANEL = "open"

UNREACHABLE_MESSAGE = (
    f"{TITLE}已经在运行，但这次没能联系上它。\n\n"
    "请打开任务管理器，结束「录音豆麦克风」。"
    "如果进程名是 pythonw，只结束正在运行本程序的那一个，电脑上可能还有别的 Python 程序。\n\n"
    "结束后，再从桌面快捷方式重新启动。"
)


def signal_answered(sent: bool, reply: int) -> bool:
    """True only when the running window handled WM_SHOW.

    A timeout leaves sent false. An older build delivers the message and
    then returns 0 from the default window procedure.
    """
    return bool(sent) and reply == SHOW_ACK


def second_launch(*, owns_lock: bool, find_window, signal, raise_panel, sleep) -> str:
    """START, SHOWN or UNREACHABLE.

    owns_lock is false when the mutex already belonged to another process.
    find_window reports the hidden tray window. signal is that window's
    SHOW_ACK. raise_panel runs only after an acknowledgement, to bring the
    panel forward once the running copy has created it. sleep waits between
    lookups while the first process is still starting.
    """
    if owns_lock:
        return START
    for attempt in range(FIND_ATTEMPTS):
        if find_window():
            if signal():
                raise_panel()
                return SHOWN
            return UNREACHABLE
        if attempt + 1 < FIND_ATTEMPTS:
            sleep(FIND_PAUSE_S)
    return UNREACHABLE


def icon_action(*, modify_ok: bool, visible: bool | None) -> str:
    """KEEP_ICON or RESTORE_ICON after one modify attempt.

    visible is None when the caller did not ask the shell for a rectangle
    (a routine state refresh). A failed modify, or a missing rectangle,
    means the icon has to be added again.
    """
    if modify_ok and visible is not False:
        return KEEP_ICON
    return RESTORE_ICON


def show_panel(*, open_already: bool) -> str:
    """RAISE_PANEL or OPEN_PANEL. A second launch never closes the panel."""
    if open_already:
        return RAISE_PANEL
    return OPEN_PANEL


def await_panel(
    find_panel, raise_hwnd, sleep, clock, wait_s: float = PANEL_WAIT_S, pause_s: float = FIND_PAUSE_S
) -> bool:
    """Wait until the panel exists, then ask raise_hwnd to bring it forward.

    Returns false when the wait ends with no panel. The running copy has
    already been asked to restore the icon.
    """
    deadline = clock() + wait_s
    while True:
        hwnd = find_panel()
        if hwnd:
            raise_hwnd(hwnd)
            return True
        remaining = deadline - clock()
        if remaining <= 0:
            return False
        sleep(pause_s if pause_s < remaining else remaining)
