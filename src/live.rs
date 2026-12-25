//! Live bridge, recording list, and preview orchestration.
//! Status sentences never include a Bluetooth address.

use crate::cable::{pcm_peak, CableSelection, MISSING_TEXT};
use crate::opus::{FrameDecoder, OpusPcmDecoder, OpusUnavailable};
use crate::preview::PreviewControl;
use crate::protocol::Recording;
use crate::session::{
    manage_recordings, preview_recording, run_diagnostic, CleanupHooks, Link, PcmSink,
    PreviewResult, RecordingsResult, SessionOptions,
};
use crate::LIVE_NOTIFY_STALL;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const D3200_SERVICE: &str = "020cf5da-0000-1000-8000-00805f9b34fb";
pub const WRITE_CHAR: &str = "00007777-0000-1000-8000-00805f9b34fb";
pub const NOTIFY_CHAR: &str = "00008888-0000-1000-8000-00805f9b34fb";
pub const SCAN_SECONDS: f64 = 8.0;

pub fn is_d3200_uuid(text: &str) -> bool {
    text.to_lowercase().replace('-', "").contains("020cf5da")
}

pub struct FirstPcmSink<S: PcmSink> {
    inner: S,
    notify: Box<dyn FnMut() + Send>,
    sent: bool,
}

impl<S: PcmSink> FirstPcmSink<S> {
    pub fn new(inner: S, notify: impl FnMut() + Send + 'static) -> Self {
        Self {
            inner,
            notify: Box::new(notify),
            sent: false,
        }
    }

    pub fn rearm(&mut self) {
        self.sent = false;
    }
}

impl<S: PcmSink> PcmSink for FirstPcmSink<S> {
    fn write(&mut self, pcm: &[u8]) -> Result<(), String> {
        self.inner.write(pcm)?;
        if !self.sent && pcm_peak(pcm) > 0 {
            self.sent = true;
            (self.notify)();
        }
        Ok(())
    }
}

pub fn reason_text(reason: &str) -> &'static str {
    match reason {
        "duration_cap" => "已到本次时长上限",
        "transfer_finished" => "对端结束了传输",
        "refused" => "设备拒绝",
        "crypto_failure" => "握手或解密失败",
        "decode_failure" => "Opus 解码失败",
        "no_valid_pcm" => "超时仍无有效 PCM",
        "no_active_file" => "时限内没有当前录音通知",
        "timeout" => "命令超时",
        "disconnected" => "链路断开",
        "active_file_changed" => "当前文件通知发生变化，已停止",
        "file_mismatch" => "文件头与当前文件通知不一致",
        "notify_overflow" => "通知过多，已停止",
        "protocol_error" => "报文不符合约定",
        "link_error" => "写入失败",
        "stopped" => "已由停止请求结束",
        "cable_error" => "写入 CABLE Input 失败",
        _ => "已停止",
    }
}

pub fn bridge_status_for(result_reason: &str, pcm_frames: u32) -> (String, i32) {
    let reason = reason_text(result_reason);
    if result_reason == "disconnected" {
        return ("连接断了，桥接已停止。豆里的录音还在。".into(), 2);
    }
    if result_reason == "stopped" {
        return (
            "桥接已停止。请再按一下录音豆上的键，把豆上的录音停掉。".into(),
            0,
        );
    }
    if result_reason == "no_active_file" {
        return (
            "没有等到录音开始。若豆已经在录音，请先按停再按一次开始。".into(),
            2,
        );
    }
    if result_reason == "no_valid_pcm" {
        return (
            "已连接但没有收到声音。请确认豆上已经开始录音后再试。".into(),
            2,
        );
    }
    if pcm_frames > 0 && matches!(result_reason, "duration_cap" | "transfer_finished") {
        return (
            format!("桥接已结束（{reason}）。请再按一下豆上的键停掉录音。"),
            0,
        );
    }
    (
        format!("桥接已停止（{reason}）。请再按一下豆上的键停掉录音。"),
        2,
    )
}

#[cfg(windows)]
pub async fn run_cable_session(
    stop: Arc<AtomicBool>,
    on_status: Arc<dyn Fn(&str) + Send + Sync>,
    cleanup: Option<Arc<std::sync::Mutex<crate::recording_store::RecordingStore>>>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> i32 {
    crate::win::live::run_cable_session(stop, on_status, cleanup, on_log).await
}

#[cfg(not(windows))]
pub async fn run_cable_session(
    _stop: Arc<AtomicBool>,
    on_status: Arc<dyn Fn(&str) + Send + Sync>,
    _cleanup: Option<Arc<std::sync::Mutex<crate::recording_store::RecordingStore>>>,
    _on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> i32 {
    on_status("这个托盘程序只能在 Windows 上运行。");
    2
}

#[cfg(windows)]
pub async fn run_recordings(
    delete: Vec<u32>,
    stop: Arc<AtomicBool>,
    on_status: Arc<dyn Fn(&str) + Send + Sync>,
) -> Option<RecordingsResult> {
    crate::win::live::run_recordings(delete, stop, on_status).await
}

#[cfg(not(windows))]
pub async fn run_recordings(
    _delete: Vec<u32>,
    _stop: Arc<AtomicBool>,
    on_status: Arc<dyn Fn(&str) + Send + Sync>,
) -> Option<RecordingsResult> {
    on_status("整理录音只能在 Windows 上连接录音豆。");
    None
}

#[cfg(windows)]
pub async fn run_preview(
    file_id: u32,
    control: Arc<PreviewControl>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> PreviewOutcome {
    crate::win::live::run_preview(file_id, control, on_log).await
}

#[cfg(not(windows))]
pub async fn run_preview(
    _file_id: u32,
    _control: Arc<PreviewControl>,
    _on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> PreviewOutcome {
    PreviewOutcome {
        reason: "playback_error".into(),
        slices: 0,
        frames: 0,
        detail: "试听只能在 Windows 上打开扬声器。".into(),
    }
}

#[derive(Debug, Clone)]
pub struct PreviewOutcome {
    pub reason: String,
    pub slices: u32,
    pub frames: u32,
    pub detail: String,
}

pub fn decoder_or_status(on_status: &dyn Fn(&str)) -> Result<OpusPcmDecoder, i32> {
    match OpusPcmDecoder::new() {
        Ok(decoder) => Ok(decoder),
        Err(_) => {
            on_status("解码器不可用，未打开蓝牙。");
            Err(2)
        }
    }
}

pub async fn run_session_on_link<'a>(
    link: &'a mut dyn Link,
    decoder: &'a mut dyn FrameDecoder,
    sink: Option<&'a mut dyn PcmSink>,
    stop: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    on_rearm: Option<&'a mut (dyn FnMut() + Send)>,
    cleanup: Option<&'a mut dyn CleanupHooks>,
) -> crate::session::SessionResult {
    run_diagnostic(
        link,
        decoder,
        SessionOptions {
            deadline: None,
            pcm_timeout: None,
            command_timeout: Duration::from_secs(5),
            sink,
            stop,
            on_rearm,
            cleanup,
            notify_stall: Some(Duration::from_secs_f64(LIVE_NOTIFY_STALL)),
        },
    )
    .await
}

pub fn cable_missing_text() -> &'static str {
    MISSING_TEXT
}

pub fn _keep_types(_: Option<CableSelection>, _: Option<Recording>, _: Instant, _: Duration) {}
