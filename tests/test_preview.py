"""Historical preview: protocol safety, playback target, and one-file state.

These tests open no Bluetooth adapter and write no audio device.
"""

from __future__ import annotations

import ast
import asyncio
import time
import unittest
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

from soundcore_diag.cable import OutputDevice
from soundcore_diag.crypto_session import FILE_MAGIC, aes_ctr, derive_session_key
from soundcore_diag.harness import MemoryLink, rx_frame
from soundcore_diag.preview import (
    PcmHold,
    PreviewControl,
    PreviewPlaybackError,
    preview_allowed,
    preview_log_line,
    select_preview_output,
    take_playback,
)
from soundcore_diag.session import preview_recording
from soundcore_diag.tray_model import (
    preview_hint,
    preview_outcome_text,
    preview_pace,
    preview_status,
    recording_hit,
)

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "src" / "soundcore_diag"
FILE_ID = 1_700_000_000


class _Sink:
    def __init__(self) -> None:
        self.pcm: list[bytes] = []

    def write(self, pcm: bytes) -> None:
        self.pcm.append(bytes(pcm))


class _Peer:
    """Just enough of a device to answer info, handshake, list, and one pull."""

    def __init__(self, mode: str = "good", file_id: int = FILE_ID) -> None:
        self.mode = mode
        self.file_id = file_id
        self.private = ec.generate_private_key(ec.SECP256R1())
        self.session: bytes | None = None
        self.file_key = bytes(range(32))
        self.nonce = bytes(range(16))
        self.session_nonce = bytes(range(16, 32))
        self.files = {file_id: 40}
        self.open_id = 0
        self.deletes: list[int] = []

    def on_tx(self, frame: bytes) -> list[bytes]:
        cmd = (frame[5], frame[6])
        if cmd == (0x1B, 0x0E):
            return [rx_frame(0x1B, 0x0E, self._page())]
        if cmd == (0x1A, 0x10):
            self.deletes.append(int.from_bytes(frame[9:13], "little"))
            return [rx_frame(0x1A, 0x10, b"\x00")]
        if cmd == (0x01, 0x01):
            return [rx_frame(0x01, 0x01, _device_info())]
        if cmd == (0x2E, 0x01):
            return [self._handshake(frame[9:-1])]
        if cmd == (0x1A, 0x07):
            return self._transfer(frame)
        return []

    def _page(self) -> bytes:
        payload = bytearray((len(self.files)).to_bytes(2, "little"))
        for file_id, duration in self.files.items():
            payload += file_id.to_bytes(4, "little")
            payload += (file_id + 1).to_bytes(4, "little")
            payload += duration.to_bytes(4, "little")
        payload += self.open_id.to_bytes(4, "little") + bytes(4)
        return bytes(payload)

    def _handshake(self, app_public: bytes) -> bytes:
        peer = ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), app_public)
        shared = self.private.exchange(ec.ECDH(), peer)
        self.session = derive_session_key(shared)
        public = self.private.public_key().public_bytes(Encoding.X962, PublicFormat.UncompressedPoint)
        return rx_frame(0x2E, 0x01, public + shared)

    def _head(self, file_id: int, size: int, error: int = 0, plain: bytes | None = None) -> bytes:
        assert self.session is not None
        if plain is None:
            plain = FILE_MAGIC + self.file_key
        encrypted = aes_ctr(self.session, self.session_nonce, plain)
        assert encrypted is not None
        payload = bytearray()
        payload += file_id.to_bytes(4, "little")
        payload += size.to_bytes(4, "little")
        payload += self.nonce
        payload += encrypted
        payload += self.session_nonce
        payload.append(error)
        return rx_frame(0x1A, 0x07, bytes(payload))

    def _slice(self, sequence: int) -> bytes:
        assert self.session is not None
        counter = (sequence * 10).to_bytes(4, "big")
        encrypted = aes_ctr(self.file_key, self.nonce[:12] + counter, b"\x33" * 160)
        assert encrypted is not None
        payload = sequence.to_bytes(4, "little") + b"\x00" + encrypted + b"\x00"
        return rx_frame(0x1A, 0x08, payload)

    def _transfer(self, frame: bytes) -> list[bytes]:
        if self.mode == "refuse":
            return [rx_frame(0x1A, 0x07, b"\xff", status=1)]
        if self.mode == "mismatch":
            return [self._head(self.file_id + 1, 166)]
        if self.mode == "bad_key":
            return [self._head(self.file_id, 166, plain=b"not-the-prefix" + bytes(32))]
        if self.mode == "live_size":
            return [self._head(self.file_id, 0xFFFFFFFF)]
        if self.mode == "bad_size":
            return [self._head(self.file_id, 100)]
        if self.mode == "error_code":
            return [self._head(self.file_id, 166, error=1)]
        if self.mode == "stall":
            return [self._head(self.file_id, 166)]
        if self.mode == "gap":
            return [self._head(self.file_id, 332), self._slice(0), self._slice(2)]
        if self.mode == "short":
            return [self._head(self.file_id, 332), self._slice(0), rx_frame(0x1A, 0x0A)]
        if self.mode == "empty":
            return [self._head(self.file_id, 166), rx_frame(0x1A, 0x0A)]
        frames = [self._head(self.file_id, 332), self._slice(0), self._slice(1)]
        if self.mode == "good":
            frames.append(rx_frame(0x1A, 0x0A))
        return frames


def _device_info() -> bytes:
    payload = bytearray()
    payload.append(1)
    payload.append(5)
    payload.append(0)
    payload += b"04.92"
    payload += b"\x00" * 16
    payload += (1024).to_bytes(4, "little")
    payload += (512).to_bytes(4, "little")
    payload.append(0)
    payload += b"01.00"
    payload.append(9)
    payload += b"\x00" * 6
    payload += bytes((0, 0, 0, 0, 0, 1))
    payload += b"00.00"
    return bytes(payload)


class _Decoder:
    def __init__(self, pcm: bytes | None) -> None:
        self.pcm = pcm
        self.calls = 0

    def decode_frame(self, _packet: bytes) -> bytes | None:
        self.calls += 1
        return self.pcm


async def _drive(link: MemoryLink, peer: _Peer) -> None:
    seen = 0
    while not link.closed:
        if len(link.writes) == seen:
            await asyncio.sleep(0.005)
            continue
        frame = link.writes[seen]
        seen += 1
        for reply in peer.on_tx(frame):
            link.push(reply)


async def _pull(peer: _Peer, sink=None, stop=None, on_progress=None, decoder=None):
    link = MemoryLink()
    driver = asyncio.create_task(_drive(link, peer))
    result = await preview_recording(
        link,
        decoder if decoder is not None else _Decoder(b"\x00\x01" * 16),
        peer.file_id,
        sink=sink if sink is not None else _Sink(),
        stop=stop,
        on_progress=on_progress,
        command_timeout=1.0,
        head_timeout=1.0,
        stall_timeout=0.4,
    )
    await asyncio.wait_for(driver, 1)
    return link, result


def _names(path: Path, function: str) -> set[str]:
    tree = ast.parse(path.read_text(encoding="utf-8"))
    found = set()
    for node in ast.walk(tree):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == function:
            for child in ast.walk(node):
                if isinstance(child, ast.Name):
                    found.add(child.id)
                elif isinstance(child, ast.Attribute):
                    found.add(child.attr)
    return found


class PreviewSafetyTests(unittest.IsolatedAsyncioTestCase):
    async def test_pull_uses_flag_0_and_does_not_delete(self) -> None:
        peer = _Peer()
        sink = _Sink()
        link, result = await _pull(peer, sink)
        request = next(frame for frame in link.writes if frame[5:7] == b"\x1a\x07")
        self.assertEqual(request[9:13], b"\x00\x00\x00\x00")
        self.assertEqual(request[17], 0)
        self.assertEqual(int.from_bytes(request[13:17], "little"), FILE_ID)
        self.assertEqual(result.stop_reason, "done")
        self.assertEqual(result.pcm_frames, 2)
        self.assertEqual(len(sink.pcm), 2)
        self.assertTrue(result.transfer_stop_sent)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertNotIn((0x18, 0x82), result.commands)
        self.assertEqual(peer.deletes, [])
        self.assertIn(FILE_ID, peer.files)
        self.assertEqual(link.disconnects, 1)
        self.assertNotIn(str(FILE_ID), preview_log_line("done", reason=result.stop_reason, slices=result.slices, frames=result.pcm_frames))

    async def test_open_file_is_not_requested(self) -> None:
        peer = _Peer()
        peer.open_id = FILE_ID
        link, result = await _pull(peer)
        self.assertEqual(result.stop_reason, "open_file")
        self.assertFalse(any(frame[5:7] == b"\x1a\x07" for frame in link.writes))
        self.assertFalse(result.transfer_stop_sent)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertEqual(result.pcm_frames, 0)

    async def test_missing_file_is_not_requested(self) -> None:
        peer = _Peer()
        peer.files.clear()
        link, result = await _pull(peer)
        self.assertEqual(result.stop_reason, "missing")
        self.assertFalse(any(frame[5:7] == b"\x1a\x07" for frame in link.writes))
        self.assertNotIn((0x1A, 0x10), result.commands)

    async def test_mismatched_head_stops_without_audio_or_delete(self) -> None:
        _link, result = await _pull(_Peer("mismatch"), _Sink())
        self.assertEqual(result.stop_reason, "file_mismatch")
        self.assertEqual(result.pcm_frames, 0)
        self.assertTrue(result.transfer_stop_sent)
        self.assertNotIn((0x1A, 0x10), result.commands)

    async def test_bad_key_decode_and_refusal_stop_cleanly(self) -> None:
        for mode, reason in (
            ("bad_key", "crypto_failure"),
            ("refuse", "refused"),
            ("error_code", "refused"),
            ("live_size", "open_file"),
            ("bad_size", "protocol_error"),
            ("empty", "no_audio"),
        ):
            with self.subTest(mode=mode):
                sink = _Sink()
                _link, result = await _pull(_Peer(mode), sink)
                self.assertEqual(result.stop_reason, reason)
                self.assertEqual(sink.pcm, [])
                self.assertNotIn((0x1A, 0x10), result.commands)
                self.assertNotIn((0x18, 0x82), result.commands)
                self.assertTrue(result.transfer_stop_sent)

    async def test_a_gap_stops_without_deleting(self) -> None:
        peer = _Peer("gap")
        sink = _Sink()
        _link, result = await _pull(peer, sink)
        self.assertEqual(result.stop_reason, "protocol_error")
        self.assertLess(len(sink.pcm), 2)
        self.assertEqual(peer.deletes, [])
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertTrue(result.transfer_stop_sent)

    async def test_decode_failure_leaves_the_file(self) -> None:
        peer = _Peer()
        _link, result = await _pull(peer, decoder=_Decoder(None))
        self.assertEqual(result.stop_reason, "decode_failure")
        self.assertEqual(result.pcm_frames, 0)
        self.assertEqual(peer.deletes, [])
        self.assertTrue(result.transfer_stop_sent)

    async def test_short_transfer_plays_what_arrived(self) -> None:
        sink = _Sink()
        _link, result = await _pull(_Peer("short"), sink)
        self.assertEqual(result.stop_reason, "short")
        self.assertEqual(result.slices, 1)
        self.assertEqual(len(sink.pcm), 1)
        self.assertNotIn((0x1A, 0x10), result.commands)

    async def test_cancel_stops_quickly_and_does_not_delete(self) -> None:
        cancelled = {"now": False}

        def on_progress(got: int, _expected: int) -> None:
            if got >= 1:
                cancelled["now"] = True

        peer = _Peer("good")
        started = time.monotonic()
        link, result = await _pull(peer, stop=lambda: cancelled["now"], on_progress=on_progress)
        self.assertLess(time.monotonic() - started, 2.0)
        self.assertEqual(result.stop_reason, "cancelled")
        self.assertLessEqual(result.pcm_frames, 1)
        self.assertTrue(result.transfer_stop_sent)
        self.assertNotIn((0x1A, 0x10), result.commands)
        self.assertEqual(peer.deletes, [])
        self.assertGreaterEqual(link.disconnects, 1)
        self.assertIn(FILE_ID, peer.files)

    async def test_stall_does_not_hang(self) -> None:
        started = time.monotonic()
        _link, result = await _pull(_Peer("stall"))
        self.assertLess(time.monotonic() - started, 2.0)
        self.assertEqual(result.stop_reason, "timeout")
        self.assertEqual(result.pcm_frames, 0)
        self.assertTrue(result.transfer_stop_sent)

    def test_paths_do_not_delete_switch_or_use_the_cable(self) -> None:
        session_names = _names(PACKAGE / "session.py", "preview_recording")
        session_names |= _names(PACKAGE / "session.py", "_preview_stream")
        live_names = _names(PACKAGE / "live.py", "run_preview")
        for banned in ("delete_request", "streamed", "set_enabled", "open_cable_input", "SetDefaultEndpoint"):
            self.assertNotIn(banned, session_names, banned)
        for banned in (
            "delete_request",
            "streamed",
            "set_enabled",
            "open_cable_input",
            "SetDefaultEndpoint",
            "mic_switch",
        ):
            self.assertNotIn(banned, live_names, banned)


class PreviewStateTests(unittest.TestCase):
    def test_preview_is_allowed_only_when_idle(self) -> None:
        self.assertTrue(preview_allowed(bridging=False, listing=False, previewing=False, open_row=False))
        for flag in ("bridging", "listing", "previewing", "open_row"):
            kwargs = {"bridging": False, "listing": False, "previewing": False, "open_row": False}
            kwargs[flag] = True
            self.assertFalse(preview_allowed(**kwargs), flag)

    def test_row_click_zones(self) -> None:
        self.assertEqual(recording_hit(10, 0, 300, 36, (240, 280)), "checkbox")
        self.assertEqual(recording_hit(250, 0, 300, 36, (240, 280)), "play")
        self.assertEqual(recording_hit(80, 0, 300, 36, (240, 280)), "body")
        self.assertEqual(recording_hit(400, 0, 300, 36, None), "outside")
        self.assertEqual(recording_hit(20, 0, 300, 36, None), "checkbox")

    def test_default_speakers_are_used_and_cable_is_refused(self) -> None:
        speakers = OutputDevice(3, "Speakers", "Windows WASAPI", 2, 48000)
        cable = OutputDevice(1, "CABLE Input (VB-Audio Virtual Cable)", "Windows WASAPI", 2, 48000)
        asio = OutputDevice(4, "Speakers", "ASIO", 2, 48000)
        self.assertEqual(select_preview_output([cable, speakers], 3).index, 3)
        with self.assertRaises(PreviewPlaybackError) as cable_error:
            select_preview_output([cable, speakers], 1)
        self.assertIn("CABLE Input", str(cable_error.exception))
        self.assertIn("不会", str(cable_error.exception))
        with self.assertRaises(PreviewPlaybackError):
            select_preview_output([asio], 4)
        with self.assertRaises(PreviewPlaybackError):
            select_preview_output([speakers], None)
        mute = OutputDevice(0, "Digital Output", "Windows WASAPI", 0, 48000)
        with self.assertRaises(PreviewPlaybackError):
            select_preview_output([mute], 0)

    def test_pause_does_not_drop_buffered_audio(self) -> None:
        hold = PcmHold(2, cap=64)
        hold.append(b"\x01\x02" * 8)
        silence, taken = take_playback(hold, True, 4)
        self.assertEqual(silence, b"\x00" * 4)
        self.assertEqual(taken, 0)
        self.assertEqual(hold.pending(), 16)
        audio, taken = take_playback(hold, False, 4)
        self.assertEqual(audio, b"\x01\x02\x01\x02")
        self.assertEqual(taken, 4)
        self.assertEqual(hold.pending(), 12)

    def test_overflow_spills_and_close_discards_it(self) -> None:
        hold = PcmHold(2, cap=32)
        payload = bytes(range(80))
        hold.append(payload)
        self.assertGreater(hold.pending(), 32)
        self.assertEqual(hold.pull(80), payload)
        self.assertEqual(hold.pending(), 0)
        hold.append(b"\xff" * 40)
        hold.close()
        self.assertEqual(hold.pending(), 0)
        self.assertEqual(hold.pull(8), b"")
        hold.close()

    def test_control_pause_and_cancel(self) -> None:
        seen: list[int] = []
        control = PreviewControl(FILE_ID, 1_000, on_change=lambda: seen.append(1))
        self.assertEqual(control.snapshot().phase, "connect")
        self.assertFalse(control.paused())
        self.assertTrue(control.toggle_pause())
        self.assertTrue(control.snapshot().paused)
        control.note_transfer(1, 4)
        snap = control.snapshot()
        self.assertEqual(snap.transfer, 0.25)
        self.assertEqual(snap.duration_ms, 80)
        self.assertEqual(snap.file_id, FILE_ID)
        control.mark_transfer_done()
        self.assertEqual(control.snapshot().transfer, 1.0)
        control.cancel()
        self.assertTrue(control.cancelled())
        self.assertTrue(seen)

    def test_copy_says_slow_speakers_and_keeps_the_file(self) -> None:
        hint = preview_hint()
        self.assertIn("十几分钟", hint)
        self.assertIn("扬声器", hint)
        self.assertIn("不存成文件", hint)
        self.assertIn("十几分钟", preview_pace())
        snap = PreviewControl(FILE_ID, 90_000).snapshot()
        self.assertIn("正在连接", preview_status(snap))
        for reason in (
            "done",
            "cancelled",
            "refused",
            "file_mismatch",
            "crypto_failure",
            "decode_failure",
            "playback_error",
            "open_file",
        ):
            text = preview_outcome_text(reason)
            self.assertIn("还在", text, reason)
            self.assertNotIn("已删除", text, reason)
        self.assertNotIn("还在", preview_outcome_text("missing"))
        detailed = preview_outcome_text("playback_error", "扬声器打不开。没有修改系统默认设备。")
        self.assertIn("扬声器打不开", detailed)
        self.assertIn("还在", detailed)
        start = preview_log_line("start", duration_ms=1500)
        self.assertEqual(start, "preview start duration_ms=1500")
        self.assertNotIn(str(FILE_ID), start)


if __name__ == "__main__":
    unittest.main()
