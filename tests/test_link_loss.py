"""GATT disconnect and live-transfer stall, without a tray or a radio.

The bean sends no audio while it waits for the record button or while a
recording is paused, so those states end only when the link is reported
down. An open transfer keeps notifying through silence; a gap of
LIVE_NOTIFY_STALL seconds ends it. Neither path deletes a recording.
"""

from __future__ import annotations

import asyncio
import threading
import time
import unittest
from pathlib import Path

from soundcore_diag import __version__
from soundcore_diag.harness import MemoryLink
from soundcore_diag.live import LIVE_NOTIFY_STALL, BleakLink
from soundcore_diag.selftest import BytesDecoder, _Hooks, _Peer, _drive
from soundcore_diag.session import run_diagnostic

ROOT = Path(__file__).resolve().parents[1]
LIVE = ROOT / "src" / "soundcore_diag" / "live.py"
TRAY = ROOT / "src" / "soundcore_diag" / "tray.py"
SILENCE = b"\x00\x00" * 320


class _NoFilePeer(_Peer):
    """Handshake completes and the record button is never pressed."""

    def __init__(self) -> None:
        super().__init__("good")

    def on_tx(self, frame: bytes) -> list[bytes]:
        if (frame[5], frame[6]) == (0x2E, 0x01):
            return [self._handshake(frame[9:-1], mismatch=False)]
        return super().on_tx(frame)


class _SilentTransferPeer(_Peer):
    """The record button was pressed, but the transfer never sends a slice."""

    def __init__(self) -> None:
        super().__init__("good")

    def on_tx(self, frame: bytes) -> list[bytes]:
        if (frame[5], frame[6]) == (0x1A, 0x07):
            return []
        return super().on_tx(frame)


class _PausePeer(_Peer):
    """The first transfer ends on the device and no later 1A/06 arrives."""

    def __init__(self) -> None:
        super().__init__("pause_resume")

    def on_tx(self, frame: bytes) -> list[bytes]:
        if (frame[5], frame[6]) == (0x1A, 0x11):
            return []
        return super().on_tx(frame)


class _Client:
    def __init__(self) -> None:
        self.is_connected = True

    async def stop_notify(self, _char) -> None:
        return None

    async def disconnect(self) -> None:
        self.is_connected = False


class _RadioError:
    @property
    def is_connected(self) -> bool:
        raise RuntimeError("radio")


async def _run(
    peer,
    *,
    deadline,
    notify_stall,
    on_rearm=None,
    cleanup=None,
    drive=None,
    side=None,
    pcm_timeout=None,
):
    link = MemoryLink()
    driver = asyncio.create_task((drive or _drive)(link, peer))
    extra = asyncio.create_task(side(link)) if side is not None else None
    try:
        result = await asyncio.wait_for(
            run_diagnostic(
                link,
                BytesDecoder(SILENCE),
                deadline=deadline,
                pcm_timeout=pcm_timeout,
                command_timeout=1.0,
                on_rearm=on_rearm,
                cleanup=cleanup,
                notify_stall=notify_stall,
            ),
            3,
        )
    finally:
        if not link.closed:
            await link.disconnect()
        await asyncio.wait_for(driver, 1)
        if extra is not None:
            extra.cancel()
            try:
                await extra
            except asyncio.CancelledError:
                pass
    return link, result


def _saw(link: MemoryLink, cmd: tuple[int, int]) -> bool:
    return any((frame[5], frame[6]) == cmd for frame in link.writes)


async def _after_command(link: MemoryLink, cmd: tuple[int, int]) -> None:
    while not _saw(link, cmd):
        if link.closed:
            return
        await asyncio.sleep(0.01)
    await asyncio.sleep(0.02)


async def _drive_quiet(link: MemoryLink, peer: _Peer) -> None:
    """Keep handing the session silent slices until it disconnects."""
    seen = 0
    seq = 1
    streaming = False
    while not link.closed:
        if streaming:
            await asyncio.sleep(0.04)
            if link.closed:
                return
            link.push(peer._slice(seq, b"\x11" * 160))
            seq += 1
            if seq > 40:
                return
            continue
        if len(link.writes) == seen:
            await asyncio.sleep(0.005)
            continue
        frame = link.writes[seen]
        seen += 1
        for reply in peer.on_tx(frame):
            link.push(reply)
        if (frame[5], frame[6]) == (0x1A, 0x07):
            streaming = True


class LinkLossTests(unittest.IsolatedAsyncioTestCase):
    async def test_reported_disconnect_while_waiting_for_the_button(self) -> None:
        async def drop(link: MemoryLink) -> None:
            await _after_command(link, (0x2E, 0x01))
            link.lost = True

        _link, result = await _run(
            _NoFilePeer(),
            deadline=None,
            notify_stall=0.2,
            side=drop,
        )
        self.assertEqual(result.stop_reason, "disconnected")
        self.assertNotIn((0x1A, 0x07), result.commands)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)
        self.assertFalse(result.transfer_stop_sent)

    async def test_sentinel_while_waiting_is_the_same_disconnect(self) -> None:
        async def drop(link: MemoryLink) -> None:
            await _after_command(link, (0x2E, 0x01))
            await link.disconnect()

        link, result = await _run(
            _NoFilePeer(),
            deadline=None,
            notify_stall=LIVE_NOTIFY_STALL,
            side=drop,
        )
        self.assertEqual(result.stop_reason, "disconnected")
        self.assertEqual(link.disconnects, 1)
        self.assertNotIn((0x1A, 0x07), result.commands)
        self.assertNotIn((0x1A, 0x10), result.commands)

    async def test_waiting_without_packets_stays_up(self) -> None:
        started = time.monotonic()
        _link, result = await _run(
            _NoFilePeer(),
            deadline=started + 0.85,
            notify_stall=0.2,
        )
        self.assertEqual(result.stop_reason, "timeout")
        self.assertGreaterEqual(time.monotonic() - started, 0.7)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)

    async def test_reported_disconnect_while_paused(self) -> None:
        rearms: list[int] = []

        async def drop(link: MemoryLink) -> None:
            while not rearms:
                if link.closed:
                    return
                await asyncio.sleep(0.01)
            link.lost = True

        peer = _PausePeer()
        _link, result = await _run(
            peer,
            deadline=None,
            notify_stall=0.2,
            on_rearm=lambda: rearms.append(1),
            side=drop,
        )
        self.assertEqual(result.stop_reason, "disconnected")
        self.assertEqual(rearms, [1])
        self.assertEqual(result.command_names.count("realtime_active"), 1)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)
        self.assertGreaterEqual(result.pcm_frames, 1)

    async def test_paused_without_packets_stays_up(self) -> None:
        rearms: list[int] = []
        started = time.monotonic()
        _link, result = await _run(
            _PausePeer(),
            deadline=started + 0.85,
            notify_stall=0.2,
            on_rearm=lambda: rearms.append(1),
        )
        self.assertEqual(result.stop_reason, "timeout")
        self.assertEqual(rearms, [1])
        self.assertGreaterEqual(time.monotonic() - started, 0.7)
        self.assertEqual(result.command_names.count("realtime_active"), 1)
        self.assertNotIn((0x1A, 0x10), result.commands)

    async def test_reported_disconnect_during_transfer_does_not_delete(self) -> None:
        peer = _Peer("good")
        peer.files[peer.file_id] = 4000
        hooks = _Hooks()

        async def drop(link: MemoryLink) -> None:
            while not hooks.ids:
                if link.closed:
                    return
                await asyncio.sleep(0.01)
            link.lost = True

        _link, result = await _run(
            peer,
            deadline=None,
            notify_stall=2.0,
            cleanup=hooks,
            side=drop,
        )
        self.assertEqual(result.stop_reason, "disconnected")
        self.assertGreaterEqual(result.pcm_frames, 1)
        self.assertEqual(hooks.ids, [peer.file_id])
        self.assertEqual(hooks.removed, set())
        self.assertIn(peer.file_id, peer.files)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x1B, 0x0E), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)
        self.assertFalse(result.transfer_stop_sent)

    async def test_stall_before_the_first_slice_stops_without_deleting(self) -> None:
        started = time.monotonic()
        _link, result = await _run(
            _SilentTransferPeer(),
            deadline=None,
            notify_stall=0.3,
        )
        self.assertEqual(result.stop_reason, "disconnected")
        self.assertLess(time.monotonic() - started, 2.0)
        self.assertEqual(result.pcm_frames, 0)
        self.assertIn((0x1A, 0x07), result.commands)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)

    async def test_transfer_stall_stops_without_deleting(self) -> None:
        peer = _Peer("good")
        peer.files[peer.file_id] = 4000
        hooks = _Hooks()
        started = time.monotonic()
        _link, result = await _run(
            peer,
            deadline=None,
            notify_stall=0.3,
            cleanup=hooks,
        )
        elapsed = time.monotonic() - started
        self.assertEqual(result.stop_reason, "disconnected")
        self.assertLess(elapsed, 2.0)
        self.assertGreaterEqual(result.pcm_frames, 1)
        self.assertTrue(result.transfer_stop_sent)
        self.assertEqual(hooks.ids, [peer.file_id])
        self.assertEqual(hooks.removed, set())
        self.assertIn(peer.file_id, peer.files)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x1B, 0x0E), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)

    async def test_silent_frames_do_not_drop_the_transfer(self) -> None:
        peer = _Peer("good")
        started = time.monotonic()
        _link, result = await _run(
            peer,
            deadline=started + 0.55,
            notify_stall=1.2,
            drive=_drive_quiet,
        )
        self.assertEqual(result.stop_reason, "duration_cap")
        self.assertGreaterEqual(result.pcm_frames, 2)
        self.assertEqual(result.peak_abs, 0)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)

    async def test_mark_lost_wakes_the_reader_from_another_thread(self) -> None:
        link = BleakLink(_Client())

        def fire() -> None:
            link.mark_lost()

        thread = threading.Thread(target=fire)
        thread.start()
        got = await asyncio.wait_for(link.queue.get(), 1)
        thread.join(1)
        self.assertFalse(thread.is_alive())
        self.assertIsNone(got)
        self.assertTrue(link.link_lost())

    async def test_is_connected_false_is_loss_without_a_callback(self) -> None:
        client = _Client()
        link = BleakLink(client)
        self.assertFalse(link.link_lost())
        client.is_connected = False
        self.assertTrue(link.link_lost())
        self.assertFalse(link.lost)
        broken = BleakLink(_RadioError())
        self.assertFalse(broken.link_lost())
        broken.mark_lost()
        self.assertTrue(broken.link_lost())


class LinkLossShapeTests(unittest.TestCase):
    def test_version_and_stall(self) -> None:
        self.assertEqual(__version__, "0.3.4")
        self.assertEqual(LIVE_NOTIFY_STALL, 5.0)

    def test_clients_share_one_disconnect_callback(self) -> None:
        text = LIVE.read_text(encoding="utf-8")
        self.assertEqual(text.count("BleakClient("), 1)
        self.assertIn("disconnected_callback=on_disconnect", text)
        self.assertIn("notify_stall=LIVE_NOTIFY_STALL", text)
        self.assertNotIn("0x18", text)

    def test_session_end_still_restores_the_microphone_and_idle_icon(self) -> None:
        finish = TRAY.read_text(encoding="utf-8").split("def _finish", 1)[1].split("\n    def ", 1)[0]
        self.assertIn('_switch_mic("system"', finish)
        self.assertIn('_set_state("idle")', finish)


if __name__ == "__main__":
    unittest.main()
