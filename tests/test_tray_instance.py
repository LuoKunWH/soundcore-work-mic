"""Second-launch decisions. No Windows tray and no Bluetooth."""

from __future__ import annotations

import ast
import unittest
from pathlib import Path

from soundcore_diag import tray_instance as instance
from soundcore_diag.tray_model import TITLE

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "src" / "soundcore_diag"
OLD_DIALOG = "请在任务栏右下角找到它的图标"


def _source(path: Path, qualname: str) -> str:
    text = path.read_text(encoding="utf-8")
    tree = ast.parse(text)
    class_name, _, name = qualname.partition(".")
    body = tree.body
    if name:
        for node in tree.body:
            if isinstance(node, ast.ClassDef) and node.name == class_name:
                body = node.body
                break
        else:
            raise AssertionError(qualname)
    else:
        name = class_name
    for node in body:
        if isinstance(node, ast.FunctionDef) and node.name == name:
            return ast.get_source_segment(text, node) or ""
    raise AssertionError(qualname)


class Probe:
    def __init__(self, appear_on: int | None, answers: bool = True) -> None:
        self.appear_on = appear_on
        self.answers = answers
        self.finds = 0
        self.signals = 0
        self.raises = 0
        self.sleeps: list[float] = []

    def find_window(self) -> bool:
        found = self.appear_on is not None and self.finds >= self.appear_on
        self.finds += 1
        return found

    def signal(self) -> bool:
        self.signals += 1
        return self.answers

    def raise_panel(self) -> None:
        self.raises += 1

    def sleep(self, seconds: float) -> None:
        self.sleeps.append(seconds)


def _launch(probe: Probe, owns_lock: bool) -> str:
    return instance.second_launch(
        owns_lock=owns_lock,
        find_window=probe.find_window,
        signal=probe.signal,
        raise_panel=probe.raise_panel,
        sleep=probe.sleep,
    )


class SecondLaunchTests(unittest.TestCase):
    def test_the_owner_starts_and_does_not_signal_anyone(self) -> None:
        def fail():
            raise AssertionError("second-launch callback")

        self.assertEqual(
            instance.second_launch(
                owns_lock=True, find_window=fail, signal=fail, raise_panel=fail, sleep=fail
            ),
            instance.START,
        )

    def test_an_answer_shows_the_running_copy_and_does_not_start_another(self) -> None:
        probe = Probe(appear_on=0)
        self.assertEqual(_launch(probe, owns_lock=False), instance.SHOWN)
        self.assertEqual((probe.finds, probe.signals, probe.raises, probe.sleeps), (1, 1, 1, []))
        self.assertNotEqual(instance.SHOWN, instance.START)

    def test_waits_for_the_window_while_the_first_copy_is_starting(self) -> None:
        probe = Probe(appear_on=3)
        self.assertEqual(_launch(probe, owns_lock=False), instance.SHOWN)
        self.assertEqual(probe.finds, 4)
        self.assertEqual(probe.signals, 1)
        self.assertEqual(probe.sleeps, [instance.FIND_PAUSE_S] * 3)

    def test_no_window_is_unreachable_and_never_starts_the_bridge(self) -> None:
        probe = Probe(appear_on=None)
        self.assertEqual(_launch(probe, owns_lock=False), instance.UNREACHABLE)
        self.assertEqual(probe.finds, instance.FIND_ATTEMPTS)
        self.assertEqual(len(probe.sleeps), instance.FIND_ATTEMPTS - 1)
        self.assertEqual(probe.signals, 0)
        self.assertEqual(probe.raises, 0)

    def test_a_window_that_does_not_answer_is_unreachable(self) -> None:
        # Hung, or an older build whose window procedure returns 0.
        probe = Probe(appear_on=0, answers=False)
        self.assertEqual(_launch(probe, owns_lock=False), instance.UNREACHABLE)
        self.assertEqual(probe.signals, 1)
        self.assertEqual(probe.raises, 0)
        self.assertEqual(probe.finds, 1)

    def test_only_an_acknowledgement_counts_as_reached(self) -> None:
        self.assertTrue(instance.signal_answered(True, instance.SHOW_ACK))
        self.assertFalse(instance.signal_answered(True, 0))
        self.assertFalse(instance.signal_answered(False, instance.SHOW_ACK))

    def test_unreachable_message_explains_task_manager_and_not_the_icon(self) -> None:
        text = instance.UNREACHABLE_MESSAGE
        self.assertIn(TITLE, text)
        self.assertIn("任务管理器", text)
        self.assertIn("录音豆麦克风", text)
        self.assertIn("pythonw", text)
        self.assertIn("别的 Python 程序", text)
        self.assertIn("桌面快捷方式", text)
        self.assertNotIn("图标", text)
        self.assertNotIn("任务栏", text)
        self.assertNotIn("右下角", text)
        self.assertNotIn(OLD_DIALOG, text)

    def test_identifiers_still_match_a_copy_that_is_already_running(self) -> None:
        self.assertEqual(instance.MUTEX_NAME, "Local\\KunSoundcoreWorkMicTray")
        self.assertEqual(instance.WINDOW_CLASS, "KunSoundcoreWorkMicTrayWindow")
        self.assertEqual(instance.PANEL_CLASS, "KunSoundcoreWorkMicTrayPanel")
        self.assertEqual(instance.TASKBAR_MESSAGE, "TaskbarCreated")
        self.assertGreaterEqual(instance.ADD_ATTEMPTS, 2)


class IconAndPanelTests(unittest.TestCase):
    def test_a_healthy_icon_is_left_alone(self) -> None:
        self.assertEqual(instance.icon_action(modify_ok=True, visible=None), instance.KEEP_ICON)
        self.assertEqual(instance.icon_action(modify_ok=True, visible=True), instance.KEEP_ICON)

    def test_a_missing_icon_is_restored(self) -> None:
        self.assertEqual(instance.icon_action(modify_ok=False, visible=None), instance.RESTORE_ICON)
        self.assertEqual(instance.icon_action(modify_ok=False, visible=True), instance.RESTORE_ICON)
        # Modify can succeed after Explorer has dropped the icon.
        self.assertEqual(instance.icon_action(modify_ok=True, visible=False), instance.RESTORE_ICON)

    def test_a_second_launch_raises_an_open_panel_and_never_closes_it(self) -> None:
        self.assertEqual(instance.show_panel(open_already=True), instance.RAISE_PANEL)
        self.assertEqual(instance.show_panel(open_already=False), instance.OPEN_PANEL)

    def test_waits_until_the_panel_exists_then_raises_it(self) -> None:
        now = [0.0]
        seen: list[int] = []

        def clock() -> float:
            return now[0]

        def sleep(seconds: float) -> None:
            now[0] += seconds

        def find_panel():
            return 42 if now[0] >= 0.25 else 0

        self.assertTrue(instance.await_panel(find_panel, seen.append, sleep, clock))
        self.assertEqual(seen, [42])
        self.assertGreaterEqual(now[0], 0.25)
        self.assertLess(now[0], instance.PANEL_WAIT_S)

    def test_gives_up_when_the_panel_never_appears(self) -> None:
        now = [0.0]
        seen: list[int] = []

        def clock() -> float:
            return now[0]

        def sleep(seconds: float) -> None:
            now[0] += seconds

        self.assertFalse(instance.await_panel(find_panel=lambda: 0, raise_hwnd=seen.append, sleep=sleep, clock=clock))
        self.assertEqual(seen, [])
        self.assertGreaterEqual(now[0], instance.PANEL_WAIT_S)


class ShowRequestTests(unittest.TestCase):
    def _app(self):
        from soundcore_diag.tray import TrayApp

        app = TrayApp.__new__(TrayApp)
        app.logs = []
        app._log = app.logs.append
        app._open_menu = None
        app.raised = []
        app.posted = 0
        app.icon_ok = True
        app._ensure_icon = lambda *, force: app.icon_ok
        app._bring_to_foreground = lambda hwnd: app.raised.append(hwnd)

        def post() -> bool:
            app.posted += 1
            return app.posted_ok

        app.posted_ok = True
        app._post_open_panel = post
        return app

    def test_acks_and_posts_the_panel_when_it_is_closed(self) -> None:
        app = self._app()
        self.assertEqual(app._on_show_request(), instance.SHOW_ACK)
        self.assertEqual(app.posted, 1)
        self.assertEqual(app.raised, [])

    def test_acks_and_raises_a_panel_that_is_already_up(self) -> None:
        app = self._app()
        app._open_menu = type("Panel", (), {"hwnd": 7})()
        self.assertEqual(app._on_show_request(), instance.SHOW_ACK)
        self.assertEqual(app.posted, 0)
        self.assertEqual(app.raised, [7])

    def test_no_ack_when_the_icon_and_the_panel_both_fail(self) -> None:
        app = self._app()
        app.icon_ok = False
        app.posted_ok = False
        self.assertEqual(app._on_show_request(), 0)
        self.assertEqual(app.posted, 1)

    def test_an_icon_alone_is_enough_to_ack(self) -> None:
        app = self._app()
        app.posted_ok = False
        self.assertEqual(app._on_show_request(), instance.SHOW_ACK)


class WiringTests(unittest.TestCase):
    def test_run_asks_the_running_copy_before_it_can_start_a_bridge(self) -> None:
        run = _source(PACKAGE / "tray.py", "TrayApp.run")
        self.assertIn("second_launch", run)
        self.assertLess(run.index("second_launch"), run.index("_load_icons"))
        self.assertIn("UNREACHABLE_MESSAGE", run)
        self.assertNotIn("run_cable_session", run)
        text = (PACKAGE / "tray.py").read_text(encoding="utf-8")
        self.assertNotIn(OLD_DIALOG, text)
        self.assertNotIn("请先点图标", text)
        wnd = _source(PACKAGE / "tray.py", "TrayApp._wndproc")
        for name in ("WM_SHOW", "WM_OPEN_PANEL", "WM_RAISE", "_taskbar_msg", "_ensure_icon"):
            self.assertIn(name, wnd)
        ui = (PACKAGE / "tray_ui.py").read_text(encoding="utf-8")
        self.assertIn("CLASS_NAME = PANEL_CLASS", ui)

    def test_decision_module_does_not_import_win32(self) -> None:
        import sys

        self.assertNotIn("soundcore_diag.tray_win32", sys.modules)
        text = (PACKAGE / "tray_instance.py").read_text(encoding="utf-8")
        self.assertNotIn("ctypes", text)
        self.assertNotIn("tray_win32", text)


if __name__ == "__main__":
    unittest.main()
