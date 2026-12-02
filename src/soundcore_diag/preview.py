"""Play one completed recording on the computer's current speakers.

The bridge writes live audio to CABLE Input. Preview does not: it opens the
playback device Windows is already using, and it never changes the default
playback or recording device. Audio is not kept. A short lead stays in
memory; anything past that goes to a temporary file that is wiped and
removed when preview ends. Nothing is added to the microphone-file list.
"""

from __future__ import annotations

import os
import tempfile
import threading
import time
from dataclasses import dataclass

from soundcore_diag.cable import (
    SAMPLE_RATE,
    CableUnavailable,
    OutputDevice,
    Pcm16Resampler,
    expand_pcm,
    is_standard_cable_input,
    playback_rates,
    query_output_devices,
)

# About five seconds of 48 kHz stereo, past which the rest of the lead is
# spilled. Short clips that play while they arrive usually stay under this.
PREVIEW_MEMORY_CAP = 16 * 1024 * 1024

CABLE_DEFAULT = (
    "当前默认播放设备是 CABLE Input。预览只走扬声器或耳机，不会往虚拟声卡里写，也不会改默认设备。"
    "请到声音设置把播放设备改回扬声器后再试。"
)
ASIO_DEFAULT = "默认播放设备走 ASIO。预览没有打开它，也没有修改系统默认设备。"
ASIO_ENV = "检测到 SD_ENABLE_ASIO。预览没有打开声卡，也没有修改系统默认设备。"
NO_DEFAULT = "读不到当前的默认播放设备。没有修改系统默认设备。"
NO_OUTPUT = "默认播放设备不能出声。没有修改系统默认设备。"
OPEN_FAILED = "扬声器打不开。没有修改系统默认设备。"
PLAYBACK_STOPPED = "播放中断了。没有修改系统默认设备。"


class PreviewPlaybackError(Exception):
    """The speakers could not be used. The default devices were not changed."""


def preview_allowed(*, bridging: bool, listing: bool, previewing: bool, open_row: bool) -> bool:
    """One completed file, and only while nothing else owns the bean."""
    return not bridging and not listing and not previewing and not open_row


def select_preview_output(devices: list[OutputDevice], default_index: int | None) -> OutputDevice:
    """The playback device Windows is using right now.

    The index is used as PortAudio reports it. This does not look for a
    different device, and it refuses the virtual cable and ASIO instead of
    changing the default.
    """
    if default_index is None:
        raise PreviewPlaybackError(NO_DEFAULT)
    chosen = None
    for device in devices:
        if device.index == int(default_index):
            chosen = device
            break
    if chosen is None:
        raise PreviewPlaybackError(NO_DEFAULT)
    if chosen.max_output_channels < 1:
        raise PreviewPlaybackError(NO_OUTPUT)
    if "asio" in chosen.hostapi.lower():
        raise PreviewPlaybackError(ASIO_DEFAULT)
    if is_standard_cable_input(chosen.name):
        raise PreviewPlaybackError(CABLE_DEFAULT)
    return chosen


def preview_log_line(
    kind: str,
    *,
    reason: str = "",
    slices: int = 0,
    frames: int = 0,
    duration_ms: int = 0,
) -> str:
    """A tray.log line with counts only. File ids are not accepted here."""
    if kind == "start":
        return f"preview start duration_ms={int(duration_ms)}"
    return f"preview done reason={reason} slices={int(slices)} frames={int(frames)}"


@dataclass(frozen=True)
class PreviewSnapshot:
    """What the cleanup window draws. The file id only highlights the row."""

    file_id: int
    active: bool
    paused: bool
    phase: str
    transfer: float
    played_ms: int
    duration_ms: int
    detail: str = ""


class PreviewControl:
    """Pause, cancel, and progress shared by the transfer and the speakers.

    Cancel is checked by the Bluetooth session. Pause only affects playback:
    the device keeps sending, and unplayed audio stays buffered.
    """

    def __init__(self, file_id: int, duration_ms: int, on_change=None) -> None:
        self.file_id = int(file_id)
        self._duration_ms = max(0, int(duration_ms))
        self._on_change = on_change
        self._lock = threading.Lock()
        self._cancel = False
        self._paused = False
        self._active = True
        self._phase = "connect"
        self._slices = 0
        self._expected = 0
        self._transfer_done = False
        self._played_ms = 0
        self._detail = ""
        self._last_emit = 0.0

    def cancel(self) -> None:
        with self._lock:
            self._cancel = True
        self._emit(force=True)

    def cancelled(self) -> bool:
        with self._lock:
            return self._cancel

    def toggle_pause(self) -> bool:
        with self._lock:
            if self._cancel or not self._active:
                return self._paused
            self._paused = not self._paused
            paused = self._paused
        self._emit(force=True)
        return paused

    def paused(self) -> bool:
        with self._lock:
            return self._paused

    def set_phase(self, phase: str) -> None:
        with self._lock:
            if self._active:
                self._phase = phase
        self._emit()

    def set_detail(self, detail: str) -> None:
        with self._lock:
            self._detail = detail
        self._emit()

    def set_duration(self, duration_ms: int) -> None:
        if duration_ms <= 0:
            return
        with self._lock:
            self._duration_ms = int(duration_ms)

    def note_transfer(self, slices: int, expected: int) -> None:
        with self._lock:
            self._slices = max(0, int(slices))
            self._expected = max(0, int(expected))
            if expected > 0:
                self._duration_ms = int(expected) * 20
            if self._phase == "connect":
                self._phase = "transfer"
        self._emit()

    def mark_transfer_done(self) -> None:
        with self._lock:
            self._transfer_done = True
        self._emit(force=True)

    def note_played(self, played_ms: int) -> None:
        with self._lock:
            self._played_ms = max(0, int(played_ms))
        self._emit()

    def deactivate(self) -> None:
        with self._lock:
            self._active = False
        self._emit(force=True)

    def snapshot(self) -> PreviewSnapshot:
        with self._lock:
            if self._transfer_done:
                transfer = 1.0
            elif self._expected > 0:
                transfer = min(1.0, self._slices / self._expected)
            else:
                transfer = 0.0
            return PreviewSnapshot(
                self.file_id,
                self._active,
                self._paused,
                self._phase,
                transfer,
                self._played_ms,
                self._duration_ms,
                self._detail,
            )

    def _emit(self, force: bool = False) -> None:
        if self._on_change is None:
            return
        now = time.monotonic()
        if not force and now - self._last_emit < 0.12:
            return
        self._last_emit = now
        try:
            self._on_change()
        except Exception:
            pass


class PcmHold:
    """Unplayed PCM. Past the cap, older bytes move to a temporary file.

    close() zeroes that file and closes it, which removes it. Nothing here
    is added to the recordings kept for the microphone.
    """

    def __init__(self, frame_bytes: int, cap: int = PREVIEW_MEMORY_CAP) -> None:
        self._frame = frame_bytes if frame_bytes > 0 else 2
        self._cap = max(self._frame, int(cap))
        self._mem = bytearray()
        self._spill = None
        self._spill_size = 0
        self._spill_read = 0
        self._closed = False
        self._lock = threading.Lock()

    def append(self, data: bytes) -> None:
        if not data:
            return
        with self._lock:
            if self._closed:
                return
            self._mem.extend(data)
            if len(self._mem) > self._cap:
                self._flush_locked()

    def _flush_locked(self) -> None:
        frame = self._frame
        keep = min(len(self._mem), max(frame, self._cap // 2))
        keep -= keep % frame
        head_len = len(self._mem) - keep
        head_len -= head_len % frame
        if head_len <= 0:
            return
        if self._spill is None:
            self._spill = tempfile.TemporaryFile()
        self._spill.seek(self._spill_size)
        self._spill.write(self._mem[:head_len])
        self._spill_size += head_len
        del self._mem[:head_len]

    def pull(self, nbytes: int) -> bytes:
        """Up to nbytes, oldest first. Short when the hold is running dry."""
        if nbytes <= 0:
            return b""
        with self._lock:
            if self._closed:
                return b""
            out = bytearray()
            need = nbytes
            if self._spill is not None and self._spill_read < self._spill_size:
                take = min(need, self._spill_size - self._spill_read)
                self._spill.seek(self._spill_read)
                chunk = self._spill.read(take)
                self._spill_read += len(chunk)
                out.extend(chunk)
                need -= len(chunk)
            if need and self._mem:
                take = min(need, len(self._mem))
                out.extend(self._mem[:take])
                del self._mem[:take]
            return bytes(out)

    def pending(self) -> int:
        with self._lock:
            if self._closed:
                return 0
            spilled = 0 if self._spill is None else self._spill_size - self._spill_read
            return spilled + len(self._mem)

    def close(self) -> None:
        with self._lock:
            if self._closed:
                return
            self._closed = True
            mem = self._mem
            self._mem = bytearray()
            spill = self._spill
            size = self._spill_size
            self._spill = None
            self._spill_size = 0
            self._spill_read = 0
        for index in range(len(mem)):
            mem[index] = 0
        if spill is None:
            return
        try:
            spill.seek(0)
            zero = b"\x00" * 65536
            left = size
            while left > 0:
                step = min(left, len(zero))
                spill.write(zero[:step])
                left -= step
        except Exception:
            pass
        try:
            spill.close()
        except Exception:
            pass


def take_playback(hold: PcmHold, paused: bool, nbytes: int) -> tuple[bytes, int]:
    """Fill one playback block. While paused, the hold is left untouched."""
    if nbytes <= 0:
        return b"", 0
    if paused:
        return bytes(nbytes), 0
    got = hold.pull(nbytes)
    taken = len(got)
    if taken < nbytes:
        got += bytes(nbytes - taken)
    return got, taken


class SpeakerSink:
    """16 kHz mono PCM on the already-selected default playback device.

    The callback pulls from the hold, so pause does not block the Bluetooth
    thread and a stalled driver does not freeze it. Shared WASAPI mode is
    requested when that is the device's host API. ASIO is not opened.
    """

    def __init__(self, device: OutputDevice, control: PreviewControl, log=None) -> None:
        if os.environ.get("SD_ENABLE_ASIO"):
            raise PreviewPlaybackError(ASIO_ENV)
        if is_standard_cable_input(device.name):
            raise PreviewPlaybackError(CABLE_DEFAULT)
        if "asio" in device.hostapi.lower() or device.max_output_channels < 1:
            raise PreviewPlaybackError(ASIO_DEFAULT if "asio" in device.hostapi.lower() else NO_OUTPUT)
        self._control = control
        self._log = log
        self._channels = 2 if device.max_output_channels >= 2 else 1
        self._frame = self._channels * 2
        self._hold = PcmHold(self._frame)
        self._resampler: Pcm16Resampler | None = None
        self._stream = None
        self._generation = 0
        self._dead = False
        self._complete = False
        self._closed = False
        self._pulled = 0
        self._callbacks = 0
        self._last_pull = 0.0
        self.samplerate = SAMPLE_RATE
        self.error = ""
        rates = playback_rates(device.default_samplerate)
        last: PreviewPlaybackError | None = None
        for rate in rates:
            try:
                self._open_at(device, rate)
            except PreviewPlaybackError as exc:
                last = exc
                self._close_stream()
                continue
            self._say(
                f"preview open hostapi={device.hostapi} channels={self._channels} "
                f"rate={self.samplerate}"
            )
            return
        raise last if last is not None else PreviewPlaybackError(OPEN_FAILED)

    def _say(self, line: str) -> None:
        if self._log is None:
            return
        try:
            self._log(line)
        except Exception:
            pass

    def _open_at(self, device: OutputDevice, rate: int) -> None:
        import sounddevice as sd

        self._generation += 1
        generation = self._generation
        self._dead = False
        self._callbacks = 0
        self.samplerate = rate
        self._resampler = None if rate == SAMPLE_RATE else Pcm16Resampler(SAMPLE_RATE, rate)
        extra = None
        if "wasapi" in device.hostapi.lower():
            extra = sd.WasapiSettings(exclusive=False, auto_convert=True)

        def callback(outdata, _frames, _time, _status, generation=generation) -> None:
            self._on_audio(generation, outdata)

        stream = None
        try:
            stream = sd.RawOutputStream(
                samplerate=rate,
                channels=self._channels,
                dtype="int16",
                device=device.index,
                blocksize=max(1, rate // 50),
                dither_off=True,
                latency=0.08,
                extra_settings=extra,
                callback=callback,
                finished_callback=lambda generation=generation: self._on_finished(generation),
            )
            stream.start()
        except PreviewPlaybackError:
            raise
        except Exception as exc:
            if stream is not None:
                try:
                    stream.close()
                except Exception:
                    pass
            raise PreviewPlaybackError(
                f"无法以 {rate} Hz 打开当前播放设备（{type(exc).__name__}）。没有修改系统默认设备。"
            ) from None
        self._stream = stream
        deadline = time.monotonic() + 0.3
        while time.monotonic() < deadline and not self._dead:
            if self._callbacks:
                break
            time.sleep(0.01)
        if self._dead or self._callbacks == 0:
            self._close_stream()
            raise PreviewPlaybackError(
                f"无法以 {rate} Hz 打开当前播放设备（播放回调没有运行）。没有修改系统默认设备。"
            )
        self._last_pull = time.monotonic()

    def _on_audio(self, generation: int, outdata) -> None:
        try:
            if generation != self._generation or self._closed:
                outdata[:] = bytes(len(outdata))
                return
            self._callbacks += 1
            self._last_pull = time.monotonic()
            paused = self._control.paused() or self._control.cancelled()
            block, taken = take_playback(self._hold, paused, len(outdata))
            outdata[:] = block
            if taken:
                self._pulled += taken
                frames = self._pulled // self._frame
                if self.samplerate > 0:
                    self._control.note_played(frames * 1000 // self.samplerate)
        except Exception:
            self._dead = True
            self.error = PLAYBACK_STOPPED
            try:
                outdata[:] = bytes(len(outdata))
            except Exception:
                pass

    def _on_finished(self, generation: int) -> None:
        if generation == self._generation:
            self._dead = True
            self.error = PLAYBACK_STOPPED

    def write(self, mono_pcm: bytes) -> None:
        if self._closed or self._control.cancelled():
            return
        if self._dead:
            raise PreviewPlaybackError(self.error or PLAYBACK_STOPPED)
        pcm = mono_pcm if self._resampler is None else self._resampler.feed(mono_pcm)
        payload = expand_pcm(pcm, self._channels)
        if payload:
            self._hold.append(payload)

    def mark_complete(self) -> None:
        self._complete = True

    def drained(self) -> bool:
        return self._complete and self._hold.pending() == 0

    def stuck(self) -> bool:
        """The device stopped pulling while audio is still waiting."""
        if self._dead:
            return True
        if not self._complete or self._control.paused() or self._hold.pending() == 0:
            return False
        return time.monotonic() - self._last_pull > 3.0

    def _close_stream(self) -> None:
        self._generation += 1
        stream = self._stream
        self._stream = None
        if stream is None:
            return
        try:
            stream.stop()
        except Exception:
            pass
        try:
            stream.close()
        except Exception:
            pass

    def close(self) -> None:
        self._closed = True
        self._close_stream()
        self._hold.close()


def _default_output_index() -> int:
    import sounddevice as sd

    info = sd.query_devices(kind="output")
    if not info:
        raise PreviewPlaybackError(NO_DEFAULT)
    try:
        return int(info["index"])
    except (KeyError, TypeError, ValueError):
        raise PreviewPlaybackError(NO_DEFAULT) from None


def open_preview_speaker(control: PreviewControl, log=None) -> SpeakerSink:
    """Open the current default playback device. Does not change it."""
    if os.environ.get("SD_ENABLE_ASIO"):
        raise PreviewPlaybackError(ASIO_ENV)
    try:
        devices = query_output_devices()
        chosen = select_preview_output(devices, _default_output_index())
    except PreviewPlaybackError:
        raise
    except CableUnavailable as exc:
        raise PreviewPlaybackError(str(exc)) from None
    except Exception:
        raise PreviewPlaybackError(NO_DEFAULT) from None
    return SpeakerSink(chosen, control, log=log)
