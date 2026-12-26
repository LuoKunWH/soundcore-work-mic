//! WASAPI playback for CABLE Input and preview speakers.

#![cfg(windows)]

use crate::cable::{
    expand_pcm, is_standard_cable_input, playback_rates, standard_cable_candidates, OutputDevice,
    Pcm16Resampler, PcmByteQueue, SAMPLE_RATE,
};
use crate::preview::{
    select_preview_output, PreviewControl, ASIO_ENV, CABLE_DEFAULT, OPEN_FAILED, PLAYBACK_STOPPED,
};
use crate::session::PcmSink;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};

const WAVE_FORMAT_PCM: u16 = 1;

fn ensure_mta() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn device_name(device: &IMMDevice) -> String {
    crate::win::mic_name(device)
}

pub fn list_render_devices() -> Result<Vec<OutputDevice>, String> {
    if std::env::var_os("SD_ENABLE_ASIO").is_some() {
        return Err("检测到 SD_ENABLE_ASIO。本程序不加载 ASIO 版 PortAudio，也没有打开声卡。".into());
    }
    ensure_mta();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|err| err.to_string())?;
        let collection = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|err| err.to_string())?;
        let count = collection.GetCount().map_err(|err| err.to_string())?;
        let mut devices = Vec::new();
        for index in 0..count {
            let Ok(device) = collection.Item(index) else {
                continue;
            };
            let name = device_name(&device);
            let rate = mix_rate(&device).unwrap_or(0);
            devices.push(OutputDevice {
                index: index as i32,
                name,
                hostapi: "Windows WASAPI".into(),
                max_output_channels: 2,
                default_samplerate: rate,
            });
        }
        Ok(devices)
    }
}

fn mix_rate(device: &IMMDevice) -> Option<i32> {
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let format = client.GetMixFormat().ok()?;
        let rate = (*format).nSamplesPerSec as i32;
        CoTaskMemFree(Some(format as *const _));
        Some(rate)
    }
}

fn default_render_index(devices: &[OutputDevice]) -> Option<i32> {
    ensure_mta();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let default = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let name = device_name(&default);
        devices
            .iter()
            .find(|device| device.name == name)
            .map(|device| device.index)
    }
}

fn open_device_by_index(index: i32) -> Result<IMMDevice, String> {
    ensure_mta();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|err| err.to_string())?;
        let collection = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(|err| err.to_string())?;
        collection
            .Item(index as u32)
            .map_err(|err| err.to_string())
    }
}

struct WasapiPlayer {
    queue: Arc<PcmByteQueue>,
    stop: Arc<AtomicBool>,
    pulls: Arc<AtomicU32>,
    dead: Arc<AtomicBool>,
    played: Arc<AtomicU32>,
    handle: Option<thread::JoinHandle<()>>,
    channels: i32,
    rate: i32,
}

impl WasapiPlayer {
    fn start(index: i32, channels: i32, rate: i32) -> Result<Self, String> {
        Self::start_with_pause(index, channels, rate, None)
    }

    fn start_with_pause(
        index: i32,
        channels: i32,
        rate: i32,
        paused: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    ) -> Result<Self, String> {
        let queue = Arc::new(PcmByteQueue::new((rate * channels * 2) as usize));
        let stop = Arc::new(AtomicBool::new(false));
        let pulls = Arc::new(AtomicU32::new(0));
        let dead = Arc::new(AtomicBool::new(false));
        let played = Arc::new(AtomicU32::new(0));
        let queue_t = queue.clone();
        let stop_t = stop.clone();
        let pulls_t = pulls.clone();
        let dead_t = dead.clone();
        let played_t = played.clone();
        let handle = thread::spawn(move || {
            ensure_mta();
            let device = match open_device_by_index(index) {
                Ok(device) => device,
                Err(_) => {
                    dead_t.store(true, Ordering::SeqCst);
                    return;
                }
            };
            if play_loop(device, channels, rate, queue_t, stop_t, pulls_t, played_t, paused).is_err() {
                dead_t.store(true, Ordering::SeqCst);
            }
        });
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(400) {
            if pulls.load(Ordering::SeqCst) > 0 {
                break;
            }
            if dead.load(Ordering::SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if pulls.load(Ordering::SeqCst) == 0 {
            stop.store(true, Ordering::SeqCst);
            let _ = handle.join();
            return Err("播放回调没有运行".into());
        }
        Ok(Self {
            queue,
            stop,
            pulls,
            dead,
            played,
            handle: Some(handle),
            channels,
            rate,
        })
    }

    fn write_pcm(&self, payload: &[u8]) {
        self.queue.push(payload, (self.channels * 2) as usize);
    }

    fn close(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn play_loop(
    device: IMMDevice,
    channels: i32,
    rate: i32,
    queue: Arc<PcmByteQueue>,
    stop: Arc<AtomicBool>,
    pulls: Arc<AtomicU32>,
    played: Arc<AtomicU32>,
    paused: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
) -> Result<(), String> {
    unsafe {
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|err| err.to_string())?;
        let mut format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: channels as u16,
            nSamplesPerSec: rate as u32,
            nAvgBytesPerSec: (rate * channels * 2) as u32,
            nBlockAlign: (channels * 2) as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                800_000,
                0,
                &format,
                None,
            )
            .map_err(|err| err.to_string())?;
        let render: IAudioRenderClient = client.GetService().map_err(|err| err.to_string())?;
        let buffer_frames = client.GetBufferSize().map_err(|err| err.to_string())?;
        client.Start().map_err(|err| err.to_string())?;
        while !stop.load(Ordering::SeqCst) {
            let padding = client.GetCurrentPadding().unwrap_or(0);
            let available = buffer_frames.saturating_sub(padding);
            if available == 0 {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            let bytes = available as usize * format.nBlockAlign as usize;
            let payload = if paused.as_ref().map(|check| check()).unwrap_or(false) {
                vec![0u8; bytes]
            } else {
                let before = queue.snapshot().2;
                let chunk = queue.pull(bytes);
                let taken = before.min(bytes) as u32;
                played.fetch_add(taken, Ordering::SeqCst);
                chunk
            };
            let ptr = render
                .GetBuffer(available)
                .map_err(|err| err.to_string())?;
            std::ptr::copy_nonoverlapping(payload.as_ptr(), ptr, payload.len());
            render
                .ReleaseBuffer(available, 0)
                .map_err(|err| err.to_string())?;
            pulls.fetch_add(1, Ordering::SeqCst);
        }
        let _ = client.Stop();
        let _ = format;
        Ok(())
    }
}

pub struct CableSink {
    player: WasapiPlayer,
    resampler: Option<Pcm16Resampler>,
    pub name: String,
    writes: u32,
    peak: i32,
}

impl CableSink {
    pub fn open(log: impl Fn(&str)) -> Result<Self, String> {
        let devices = list_render_devices()?;
        let candidates = standard_cable_candidates(&devices)?;
        let mut last = OPEN_FAILED.to_string();
        for device in candidates {
            for rate in playback_rates(device.default_samplerate) {
                match WasapiPlayer::start(
                    device.index,
                    if device.max_output_channels >= 2 { 2 } else { 1 },
                    rate,
                ) {
                    Ok(player) => {
                        log(&format!(
                            "cable open name={} hostapi={} channels={} rate={} source_hz={}",
                            device.name,
                            device.hostapi,
                            player.channels,
                            player.rate,
                            SAMPLE_RATE
                        ));
                        return Ok(Self {
                            resampler: if rate == SAMPLE_RATE as i32 {
                                None
                            } else {
                                Some(Pcm16Resampler::new(SAMPLE_RATE as i32, rate))
                            },
                            name: device.name,
                            player,
                            writes: 0,
                            peak: 0,
                        });
                    }
                    Err(err) => last = err,
                }
            }
        }
        Err(last)
    }
}

impl PcmSink for CableSink {
    fn write(&mut self, pcm: &[u8]) -> Result<(), String> {
        let peak = crate::cable::pcm_peak(pcm);
        let resampled = if let Some(resampler) = self.resampler.as_mut() {
            resampler.feed(pcm)
        } else {
            pcm.to_vec()
        };
        let payload = expand_pcm(&resampled, self.player.channels)?;
        self.player.write_pcm(&payload);
        self.writes += 1;
        self.peak = self.peak.max(peak);
        if self.player.dead.load(Ordering::SeqCst) {
            return Err("CABLE Input 已打开但没有在播放。没有修改系统默认设备。".into());
        }
        Ok(())
    }
}

impl Drop for CableSink {
    fn drop(&mut self) {
        self.player.close();
    }
}

pub struct SpeakerSink {
    player: WasapiPlayer,
    resampler: Option<Pcm16Resampler>,
    hold: crate::preview::PcmHold,
    control: Arc<PreviewControl>,
    complete: bool,
}

impl SpeakerSink {
    pub fn open(control: Arc<PreviewControl>, log: impl Fn(&str)) -> Result<Self, String> {
        if std::env::var_os("SD_ENABLE_ASIO").is_some() {
            return Err(ASIO_ENV.into());
        }
        let devices = list_render_devices()?;
        let chosen = select_preview_output(&devices, default_render_index(&devices))?;
        if is_standard_cable_input(&chosen.name) {
            return Err(CABLE_DEFAULT.into());
        }
        let channels = 2;
        let mut last = OPEN_FAILED.to_string();
        for rate in playback_rates(chosen.default_samplerate) {
            let pause_control = control.clone();
            match WasapiPlayer::start_with_pause(
                chosen.index,
                channels,
                rate,
                Some(Arc::new(move || pause_control.paused() || pause_control.cancelled())),
            ) {
                Ok(player) => {
                    log(&format!(
                        "preview open hostapi={} channels={} rate={}",
                        chosen.hostapi, channels, rate
                    ));
                    return Ok(Self {
                        resampler: if rate == SAMPLE_RATE as i32 {
                            None
                        } else {
                            Some(Pcm16Resampler::new(SAMPLE_RATE as i32, rate))
                        },
                        hold: crate::preview::PcmHold::new((channels * 2) as usize),
                        player,
                        control,
                        complete: false,
                    });
                }
                Err(err) => last = err,
            }
        }
        Err(last)
    }

    pub fn mark_complete(&mut self) {
        self.complete = true;
    }

    pub fn drained(&self) -> bool {
        self.complete && self.hold.pending() == 0 && self.player.queue.snapshot().2 == 0
    }

    pub fn stuck(&self) -> bool {
        self.player.dead.load(Ordering::SeqCst)
    }
}

impl PcmSink for SpeakerSink {
    fn write(&mut self, pcm: &[u8]) -> Result<(), String> {
        if self.control.cancelled() {
            return Ok(());
        }
        if self.player.dead.load(Ordering::SeqCst) {
            return Err(PLAYBACK_STOPPED.into());
        }
        let resampled = if let Some(resampler) = self.resampler.as_mut() {
            resampler.feed(pcm)
        } else {
            pcm.to_vec()
        };
        let payload = expand_pcm(&resampled, self.player.channels)?;
        self.hold.append(&payload);
        self.pump();
        Ok(())
    }
}

impl SpeakerSink {
    pub fn pump(&mut self) {
        if self.control.paused() || self.control.cancelled() {
            return;
        }
        let pending = self.hold.pending();
        if pending > 0 {
            let chunk = self.hold.pull(pending.min(self.player.rate as usize * 4));
            self.player.write_pcm(&chunk);
        }
        let frames = self.player.played.load(Ordering::SeqCst) / (self.player.channels as u32 * 2);
        if self.player.rate > 0 {
            self.control
                .note_played(frames.saturating_mul(1000) / self.player.rate as u32);
        }
    }
}

impl Drop for SpeakerSink {
    fn drop(&mut self) {
        self.player.close();
        self.hold.close();
    }
}

#[allow(dead_code)]
fn _capture_roles() {
    let _ = (eCapture, eConsole);
    let _ = CoUninitialize;
}
