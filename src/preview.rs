//! Preview control, playback hold, and speaker selection rules.

use crate::cable::{is_standard_cable_input, OutputDevice};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Mutex;
use std::time::Instant;

pub const PREVIEW_MEMORY_CAP: usize = 16 * 1024 * 1024;
pub const CABLE_DEFAULT: &str = "当前默认播放设备是 CABLE Input。预览只走扬声器或耳机，不会往虚拟声卡里写，也不会改默认设备。请到声音设置把播放设备改回扬声器后再试。";
pub const ASIO_DEFAULT: &str = "默认播放设备走 ASIO。预览没有打开它，也没有修改系统默认设备。";
pub const ASIO_ENV: &str = "检测到 SD_ENABLE_ASIO。预览没有打开声卡，也没有修改系统默认设备。";
pub const NO_DEFAULT: &str = "读不到当前的默认播放设备。没有修改系统默认设备。";
pub const NO_OUTPUT: &str = "默认播放设备不能出声。没有修改系统默认设备。";
pub const OPEN_FAILED: &str = "扬声器打不开。没有修改系统默认设备。";
pub const PLAYBACK_STOPPED: &str = "播放中断了。没有修改系统默认设备。";

pub fn preview_allowed(bridging: bool, listing: bool, previewing: bool, open_row: bool) -> bool {
    !bridging && !listing && !previewing && !open_row
}

pub fn select_preview_output(
    devices: &[OutputDevice],
    default_index: Option<i32>,
) -> Result<OutputDevice, String> {
    let Some(default_index) = default_index else {
        return Err(NO_DEFAULT.into());
    };
    let Some(chosen) = devices.iter().find(|device| device.index == default_index) else {
        return Err(NO_DEFAULT.into());
    };
    if chosen.max_output_channels < 1 {
        return Err(NO_OUTPUT.into());
    }
    if chosen.hostapi.to_lowercase().contains("asio") {
        return Err(ASIO_DEFAULT.into());
    }
    if is_standard_cable_input(&chosen.name) {
        return Err(CABLE_DEFAULT.into());
    }
    Ok(chosen.clone())
}

pub fn preview_log_line(kind: &str, reason: &str, slices: u32, frames: u32, duration_ms: u32) -> String {
    if kind == "start" {
        format!("preview start duration_ms={duration_ms}")
    } else {
        format!("preview done reason={reason} slices={slices} frames={frames}")
    }
}

#[derive(Debug, Clone)]
pub struct PreviewSnapshot {
    pub file_id: u32,
    pub active: bool,
    pub paused: bool,
    pub phase: String,
    pub transfer: f64,
    pub played_ms: u32,
    pub duration_ms: u32,
    pub detail: String,
}

struct PreviewInner {
    cancel: bool,
    paused: bool,
    active: bool,
    phase: String,
    slices: u32,
    expected: u32,
    transfer_done: bool,
    played_ms: u32,
    duration_ms: u32,
    detail: String,
    last_emit: Instant,
}

pub struct PreviewControl {
    pub file_id: u32,
    inner: Mutex<PreviewInner>,
    on_change: Option<Box<dyn Fn() + Send + Sync>>,
}

impl PreviewControl {
    pub fn new(file_id: u32, duration_ms: u32) -> Self {
        Self {
            file_id,
            inner: Mutex::new(PreviewInner {
                cancel: false,
                paused: false,
                active: true,
                phase: "connect".into(),
                slices: 0,
                expected: 0,
                transfer_done: false,
                played_ms: 0,
                duration_ms,
                detail: String::new(),
                last_emit: Instant::now() - std::time::Duration::from_secs(1),
            }),
            on_change: None,
        }
    }

    pub fn with_change(mut self, on_change: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_change = Some(Box::new(on_change));
        self
    }

    pub fn cancel(&self) {
        self.inner.lock().unwrap().cancel = true;
        self.emit(true);
    }

    pub fn cancelled(&self) -> bool {
        self.inner.lock().unwrap().cancel
    }

    pub fn toggle_pause(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.cancel || !inner.active {
            return inner.paused;
        }
        inner.paused = !inner.paused;
        let paused = inner.paused;
        drop(inner);
        self.emit(true);
        paused
    }

    pub fn paused(&self) -> bool {
        self.inner.lock().unwrap().paused
    }

    pub fn set_phase(&self, phase: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner.active {
            inner.phase = phase.into();
        }
        drop(inner);
        self.emit(false);
    }

    pub fn set_detail(&self, detail: &str) {
        self.inner.lock().unwrap().detail = detail.into();
        self.emit(false);
    }

    pub fn note_transfer(&self, slices: u32, expected: u32) {
        let mut inner = self.inner.lock().unwrap();
        inner.slices = slices;
        inner.expected = expected;
        if expected > 0 {
            inner.duration_ms = expected * 20;
        }
        if inner.phase == "connect" {
            inner.phase = "transfer".into();
        }
        drop(inner);
        self.emit(false);
    }

    pub fn mark_transfer_done(&self) {
        self.inner.lock().unwrap().transfer_done = true;
        self.emit(true);
    }

    pub fn note_played(&self, played_ms: u32) {
        self.inner.lock().unwrap().played_ms = played_ms;
        self.emit(false);
    }

    pub fn deactivate(&self) {
        self.inner.lock().unwrap().active = false;
        self.emit(true);
    }

    pub fn snapshot(&self) -> PreviewSnapshot {
        let inner = self.inner.lock().unwrap();
        let transfer = if inner.transfer_done {
            1.0
        } else if inner.expected > 0 {
            (inner.slices as f64 / inner.expected as f64).min(1.0)
        } else {
            0.0
        };
        PreviewSnapshot {
            file_id: self.file_id,
            active: inner.active,
            paused: inner.paused,
            phase: inner.phase.clone(),
            transfer,
            played_ms: inner.played_ms,
            duration_ms: inner.duration_ms,
            detail: inner.detail.clone(),
        }
    }

    fn emit(&self, force: bool) {
        let Some(callback) = self.on_change.as_ref() else {
            return;
        };
        let mut inner = self.inner.lock().unwrap();
        if !force && inner.last_emit.elapsed().as_secs_f64() < 0.12 {
            return;
        }
        inner.last_emit = Instant::now();
        drop(inner);
        callback();
    }
}

pub struct PcmHold {
    frame: usize,
    cap: usize,
    mem: Mutex<Vec<u8>>,
    spill: Mutex<Option<File>>,
    spill_size: Mutex<u64>,
    spill_read: Mutex<u64>,
    closed: Mutex<bool>,
}

impl PcmHold {
    pub fn new(frame_bytes: usize) -> Self {
        Self::with_cap(frame_bytes, PREVIEW_MEMORY_CAP)
    }

    pub fn with_cap(frame_bytes: usize, cap: usize) -> Self {
        let frame = if frame_bytes == 0 { 2 } else { frame_bytes };
        Self {
            frame,
            cap: cap.max(frame),
            mem: Mutex::new(Vec::new()),
            spill: Mutex::new(None),
            spill_size: Mutex::new(0),
            spill_read: Mutex::new(0),
            closed: Mutex::new(false),
        }
    }

    pub fn append(&self, data: &[u8]) {
        if data.is_empty() || *self.closed.lock().unwrap() {
            return;
        }
        let mut mem = self.mem.lock().unwrap();
        mem.extend_from_slice(data);
        if mem.len() > self.cap {
            self.flush_locked(&mut mem);
        }
    }

    fn flush_locked(&self, mem: &mut Vec<u8>) {
        let frame = self.frame;
        let mut keep = mem.len().min(frame.max(self.cap / 2));
        keep -= keep % frame;
        let mut head_len = mem.len() - keep;
        head_len -= head_len % frame;
        if head_len == 0 {
            return;
        }
        let mut spill = self.spill.lock().unwrap();
        if spill.is_none() {
            *spill = tempfile_anon();
        }
        if let Some(file) = spill.as_mut() {
            let size = *self.spill_size.lock().unwrap();
            let _ = file.seek(SeekFrom::Start(size));
            let _ = file.write_all(&mem[..head_len]);
            *self.spill_size.lock().unwrap() = size + head_len as u64;
            mem.drain(..head_len);
        }
    }

    pub fn pull(&self, nbytes: usize) -> Vec<u8> {
        if nbytes == 0 || *self.closed.lock().unwrap() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut need = nbytes;
        let mut spill = self.spill.lock().unwrap();
        let size = *self.spill_size.lock().unwrap();
        let mut read = *self.spill_read.lock().unwrap();
        if let Some(file) = spill.as_mut() {
            if read < size {
                let take = need.min((size - read) as usize);
                let _ = file.seek(SeekFrom::Start(read));
                let mut chunk = vec![0u8; take];
                let got = file.read(&mut chunk).unwrap_or(0);
                chunk.truncate(got);
                read += got as u64;
                need -= got;
                out.extend_from_slice(&chunk);
            }
        }
        *self.spill_read.lock().unwrap() = read;
        drop(spill);
        if need > 0 {
            let mut mem = self.mem.lock().unwrap();
            let take = need.min(mem.len());
            out.extend_from_slice(&mem[..take]);
            mem.drain(..take);
        }
        out
    }

    pub fn pending(&self) -> usize {
        if *self.closed.lock().unwrap() {
            return 0;
        }
        let spilled = self
            .spill_size
            .lock()
            .unwrap()
            .saturating_sub(*self.spill_read.lock().unwrap()) as usize;
        spilled + self.mem.lock().unwrap().len()
    }

    pub fn close(&self) {
        let mut closed = self.closed.lock().unwrap();
        if *closed {
            return;
        }
        *closed = true;
        self.mem.lock().unwrap().fill(0);
        self.mem.lock().unwrap().clear();
        if let Some(mut file) = self.spill.lock().unwrap().take() {
            let size = *self.spill_size.lock().unwrap();
            let _ = file.seek(SeekFrom::Start(0));
            let zero = [0u8; 65536];
            let mut left = size;
            while left > 0 {
                let step = left.min(zero.len() as u64) as usize;
                let _ = file.write_all(&zero[..step]);
                left -= step as u64;
            }
        }
        *self.spill_size.lock().unwrap() = 0;
        *self.spill_read.lock().unwrap() = 0;
    }
}

fn tempfile_anon() -> Option<File> {
    tempfile_impl()
}

fn tempfile_impl() -> Option<File> {
    let path = std::env::temp_dir().join(format!(
        "soundcore-preview-{}-{}.bin",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .ok()?;
    let _ = std::fs::remove_file(&path);
    Some(file)
}

pub fn take_playback(hold: &PcmHold, paused: bool, nbytes: usize) -> (Vec<u8>, usize) {
    if nbytes == 0 {
        return (Vec::new(), 0);
    }
    if paused {
        return (vec![0u8; nbytes], 0);
    }
    let mut got = hold.pull(nbytes);
    let taken = got.len();
    if taken < nbytes {
        got.resize(nbytes, 0);
    }
    (got, taken)
}
