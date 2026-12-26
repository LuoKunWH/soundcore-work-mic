//! VB-CABLE endpoint selection and PCM helpers. Opening a device is Windows-only.

use std::sync::Mutex;

pub const OFFICIAL_URL: &str = "https://vb-audio.com/Cable/";
pub const PACK_NAME: &str = "VBCABLE_Driver_Pack46.zip";
pub const SAMPLE_RATE: u32 = 16000;
const MIN_RATE: i32 = 8000;
const MAX_RATE: i32 = 192000;

pub const MISSING_TEXT: &str = "没有找到标准 VB-CABLE 的播放端 “CABLE Input”。\n\
本程序不会安装驱动，也不会修改系统默认扬声器或麦克风。\n\
请只安装官方标准包，不要使用 A+B 或 C+D：\n\
https://vb-audio.com/Cable/\n\
厂商页面当前列出的 Windows 包是 VBCABLE_Driver_Pack46.zip（2026 年 11 月）。\n\
厂商安装步骤：解压全部文件，以管理员身份运行安装程序，安装或卸载后重启。\n\
其他程序把麦克风选成 “CABLE Output”。本程序只向 “CABLE Input” 写入。";

pub const OPEN_FAILED: &str =
    "无法打开 CABLE Input。已尝试该播放端当前的采样率和 16000 Hz，没有修改系统默认设备。";

#[derive(Debug, Clone)]
pub struct OutputDevice {
    pub index: i32,
    pub name: String,
    pub hostapi: String,
    pub max_output_channels: i32,
    pub default_samplerate: i32,
}

#[derive(Debug, Clone)]
pub struct CableSelection {
    pub index: i32,
    pub name: String,
    pub hostapi: String,
    pub channels: i32,
    pub default_samplerate: i32,
}

fn fold_name(name: &str) -> String {
    name.to_lowercase()
        .replace(['(', ')'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_standard_cable_input(name: &str) -> bool {
    let folded = fold_name(name);
    if !folded.starts_with("cable input") {
        return false;
    }
    if folded.contains("cable output") {
        return false;
    }
    const BANNED: [&str; 9] = [
        "cable a", "cable b", "cable c", "cable d", "hi-fi", "hifi", "asio", "16ch", "16 ch",
    ];
    !BANNED.iter().any(|token| folded.contains(token))
}

pub fn is_standard_cable_output(name: &str) -> bool {
    let folded = fold_name(name);
    if !folded.starts_with("cable output") {
        return false;
    }
    const BANNED: [&str; 9] = [
        "cable a", "cable b", "cable c", "cable d", "hi-fi", "hifi", "asio", "16ch", "16 ch",
    ];
    !BANNED.iter().any(|token| folded.contains(token))
}

pub fn select_cable_input(devices: &[OutputDevice]) -> Result<CableSelection, String> {
    let mut matches = Vec::new();
    for device in devices {
        if device.max_output_channels < 1 {
            continue;
        }
        if device.hostapi.to_lowercase().contains("asio") {
            continue;
        }
        if !is_standard_cable_input(&device.name) {
            continue;
        }
        matches.push(device);
    }
    let wasapi: Vec<_> = matches
        .iter()
        .copied()
        .filter(|device| device.hostapi.to_lowercase().contains("wasapi"))
        .collect();
    let pool = if wasapi.is_empty() { matches } else { wasapi };
    if pool.is_empty() {
        return Err(MISSING_TEXT.to_string());
    }
    if pool.len() != 1 {
        return Err(format!(
            "找到多个标准 CABLE Input 播放端，没有自动挑选。\n{MISSING_TEXT}"
        ));
    }
    let chosen = pool[0];
    Ok(CableSelection {
        index: chosen.index,
        name: chosen.name.clone(),
        hostapi: chosen.hostapi.clone(),
        channels: if chosen.max_output_channels >= 2 { 2 } else { 1 },
        default_samplerate: chosen.default_samplerate,
    })
}

pub fn device_rate(value: f64) -> i32 {
    let rate = value.round() as i32;
    if rate < MIN_RATE || rate > MAX_RATE {
        0
    } else {
        rate
    }
}

pub fn playback_rates(default_samplerate: i32) -> Vec<i32> {
    let rate = device_rate(default_samplerate as f64);
    if rate == 0 || rate == SAMPLE_RATE as i32 {
        vec![SAMPLE_RATE as i32]
    } else {
        vec![rate, SAMPLE_RATE as i32]
    }
}

pub fn pcm_peak(mono: &[u8]) -> i32 {
    let usable = mono.len() - (mono.len() % 2);
    let mut peak = 0;
    let mut index = 0;
    while index < usable {
        let sample = i16::from_le_bytes([mono[index], mono[index + 1]]);
        peak = peak.max(sample.unsigned_abs() as i32);
        index += 2;
    }
    peak
}

pub fn expand_pcm(mono: &[u8], channels: i32) -> Result<Vec<u8>, String> {
    if channels != 1 && channels != 2 {
        return Err("CABLE Input 只接受单声道或双声道".into());
    }
    let mut mono = mono.to_vec();
    if mono.len() % 2 == 1 {
        mono.pop();
    }
    if channels == 1 {
        return Ok(mono);
    }
    let frames = mono.len() / 2;
    let mut out = vec![0u8; frames * 4];
    for index in 0..frames {
        let sample = &mono[2 * index..2 * index + 2];
        let start = 4 * index;
        out[start..start + 2].copy_from_slice(sample);
        out[start + 2..start + 4].copy_from_slice(sample);
    }
    Ok(out)
}

pub struct Pcm16Resampler {
    src_rate: i32,
    dst_rate: i32,
    prev: i16,
    have: bool,
    pos: i64,
}

impl Pcm16Resampler {
    pub fn new(src_rate: i32, dst_rate: i32) -> Self {
        Self {
            src_rate,
            dst_rate,
            prev: 0,
            have: false,
            pos: 0,
        }
    }

    pub fn feed(&mut self, mono: &[u8]) -> Vec<u8> {
        let mut mono = mono.to_vec();
        if mono.len() % 2 == 1 {
            mono.pop();
        }
        if self.src_rate == self.dst_rate || self.src_rate <= 0 || self.dst_rate <= 0 {
            return mono;
        }
        let count = (mono.len() / 2) as i64;
        if count == 0 {
            return Vec::new();
        }
        let src: Vec<i16> = mono
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if !self.have {
            self.prev = src[0];
            self.have = true;
        }
        let den = self.dst_rate as i64;
        let limit = count * den;
        let mut pos = self.pos;
        let step = self.src_rate as i64;
        let mut out = Vec::new();
        while pos < limit {
            let index = pos / den;
            let frac = pos % den;
            let left = if index <= 0 {
                self.prev
            } else {
                src[(index - 1) as usize]
            };
            let right = if index < count {
                src[index as usize]
            } else {
                *src.last().unwrap()
            };
            let mut sample = left as i32 + ((right as i32 - left as i32) * frac as i32) / den as i32;
            sample = sample.clamp(-32768, 32767);
            out.extend_from_slice(&(sample as i16).to_le_bytes());
            pos += step;
        }
        self.pos = pos - limit;
        self.prev = *src.last().unwrap();
        out
    }
}

pub struct PcmByteQueue {
    max_bytes: usize,
    buf: Mutex<Vec<u8>>,
    pulls: Mutex<u64>,
    dropped: Mutex<u64>,
}

impl PcmByteQueue {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            buf: Mutex::new(Vec::new()),
            pulls: Mutex::new(0),
            dropped: Mutex::new(0),
        }
    }

    pub fn push(&self, data: &[u8], frame_bytes: usize) {
        if data.is_empty() {
            return;
        }
        let frame = if frame_bytes == 0 { 1 } else { frame_bytes };
        let mut buf = self.buf.lock().unwrap();
        buf.extend_from_slice(data);
        let extra = buf.len().saturating_sub(self.max_bytes);
        if extra == 0 {
            return;
        }
        let aligned = (buf.len() / frame) * frame;
        let drop = if self.max_bytes == 0 {
            aligned
        } else {
            (((extra + frame - 1) / frame) * frame).min(aligned)
        };
        if drop > 0 {
            buf.drain(..drop);
            *self.dropped.lock().unwrap() += drop as u64;
        }
    }

    pub fn pull(&self, nbytes: usize) -> Vec<u8> {
        *self.pulls.lock().unwrap() += 1;
        if nbytes == 0 {
            return Vec::new();
        }
        let mut buf = self.buf.lock().unwrap();
        let take = nbytes.min(buf.len());
        let mut got: Vec<u8> = buf.drain(..take).collect();
        if got.len() < nbytes {
            got.resize(nbytes, 0);
        }
        got
    }

    pub fn snapshot(&self) -> (u64, u64, usize) {
        (
            *self.pulls.lock().unwrap(),
            *self.dropped.lock().unwrap(),
            self.buf.lock().unwrap().len(),
        )
    }
}

pub fn hostapi_rank(hostapi: &str) -> i32 {
    let name = hostapi.to_lowercase();
    if name.contains("wasapi") {
        0
    } else if name == "mme" || name.ends_with(" mme") || name.starts_with("mme") {
        1
    } else if name.contains("directsound") {
        2
    } else {
        9
    }
}

pub fn hostapi_token(hostapi: &str) -> String {
    let name = hostapi.to_lowercase();
    if name.contains("wasapi") {
        "wasapi".into()
    } else if name.contains("directsound") {
        "directsound".into()
    } else if name.contains("mme") {
        "mme".into()
    } else {
        name
    }
}

pub fn standard_cable_candidates(devices: &[OutputDevice]) -> Result<Vec<OutputDevice>, String> {
    let mut matches: Vec<OutputDevice> = devices
        .iter()
        .filter(|device| {
            device.max_output_channels >= 1
                && !device.hostapi.to_lowercase().contains("asio")
                && is_standard_cable_input(&device.name)
        })
        .cloned()
        .collect();
    if matches.is_empty() {
        return Err(MISSING_TEXT.to_string());
    }
    matches.sort_by_key(|device| (hostapi_rank(&device.hostapi), device.index));
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    for device in matches {
        let token = hostapi_token(&device.hostapi);
        if seen.insert(token) {
            candidates.push(device);
        }
    }
    Ok(candidates)
}
