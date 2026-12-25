#![cfg(windows)]

use crate::live::{bridge_status_for, decoder_or_status, FirstPcmSink, PreviewOutcome};
use crate::opus::OpusPcmDecoder;
use crate::preview::PreviewControl;
use crate::recording_store::RecordingStore;
use crate::session::{manage_recordings, preview_recording, PcmSink, RecordingsResult};
use crate::win::audio::{CableSink, SpeakerSink};
use crate::win::ble::{connect, scan_nearest};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct SinkHandle(Arc<Mutex<FirstPcmSink<CableSink>>>);

impl PcmSink for SinkHandle {
    fn write(&mut self, pcm: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().write(pcm)
    }
}

pub async fn run_cable_session(
    stop: Arc<AtomicBool>,
    on_status: Arc<dyn Fn(&str) + Send + Sync>,
    cleanup: Option<Arc<Mutex<RecordingStore>>>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> i32 {
    let mut decoder = match decoder_or_status(&*on_status) {
        Ok(decoder) => decoder,
        Err(code) => return code,
    };
    on_status("正在打开虚拟声卡…");
    let sink = match CableSink::open(|line| on_log(line)) {
        Ok(sink) => sink,
        Err(err) => {
            on_status(&err);
            return 2;
        }
    };
    on_status("虚拟声卡已打开。请在要用的软件里把麦克风选成 CABLE Output。");
    let status_pcm = on_status.clone();
    let sink = FirstPcmSink::new(sink, move || {
        status_pcm("正在传输声音。请在要用的软件里把麦克风选成 CABLE Output。");
    });
    let sink = Arc::new(Mutex::new(sink));
    let mut sink_write = SinkHandle(sink.clone());
    if stop.load(Ordering::SeqCst) {
        on_status("已取消，未连接。");
        return 2;
    }
    on_status("正在扫描录音豆…");
    let address = match scan_nearest(stop.clone()).await {
        Ok(address) => address,
        Err(err) => {
            on_status(&err);
            return 2;
        }
    };
    on_status("已找到录音豆，正在连接…");
    let mut link = match connect(address).await {
        Ok(link) => link,
        Err(_) => {
            on_status("连接或传输失败，已停止。没有改试其他认证或协议。");
            return 2;
        }
    };
    on_status("已连上。请按下录音豆上的录音键，灯变色后对着它说话。");
    let stop_flag = stop.clone();
    let stop_fn = move || stop_flag.load(Ordering::SeqCst);
    let status_rearm = on_status.clone();
    let sink_rearm = sink.clone();
    let mut on_rearm = move || {
        sink_rearm.lock().unwrap().rearm();
        status_rearm("录音已暂停，连接还在。再按一下录音豆上的录音键，就会接着传声。");
    };
    let result = if let Some(store) = cleanup {
        let mut guard = store.lock().unwrap();
        crate::live::run_session_on_link(
            &mut link,
            &mut decoder,
            Some(&mut sink_write),
            Some(&stop_fn),
            Some(&mut on_rearm),
            Some(&mut *guard),
        )
        .await
    } else {
        crate::live::run_session_on_link(
            &mut link,
            &mut decoder,
            Some(&mut sink_write),
            Some(&stop_fn),
            Some(&mut on_rearm),
            None,
        )
        .await
    };
    on_log(&format!(
        "pcm summary frames={} samples={} peak={} rms={:.1} writes={:?} reason={}",
        result.pcm_frames,
        result.pcm_samples,
        result.peak_abs,
        result.rms,
        result.cable_writes,
        result.stop_reason
    ));
    let (message, code) = bridge_status_for(&result.stop_reason, result.pcm_frames);
    on_status(&message);
    code
}

pub async fn run_recordings(
    delete: Vec<u32>,
    stop: Arc<AtomicBool>,
    on_status: Arc<dyn Fn(&str) + Send + Sync>,
) -> Option<RecordingsResult> {
    on_status("正在扫描录音豆…");
    let address = match scan_nearest(stop.clone()).await {
        Ok(address) => address,
        Err(err) => {
            on_status(&err);
            return None;
        }
    };
    on_status("已找到录音豆，正在连接…");
    let mut link = match connect(address).await {
        Ok(link) => link,
        Err(_) => {
            on_status("连接失败。请把录音豆靠近电脑，断开手机上的连接后再试。");
            return None;
        }
    };
    on_status(if delete.is_empty() {
        "正在读取豆里的录音…"
    } else {
        "正在删除所选录音…"
    });
    let stop_flag = stop.clone();
    let stop_fn = move || stop_flag.load(Ordering::SeqCst);
    Some(manage_recordings(&mut link, &delete, Duration::from_secs(5), Some(&stop_fn)).await)
}

pub async fn run_preview(
    file_id: u32,
    control: Arc<PreviewControl>,
    on_log: Arc<dyn Fn(&str) + Send + Sync>,
) -> PreviewOutcome {
    let mut decoder = match OpusPcmDecoder::new() {
        Ok(decoder) => decoder,
        Err(_) => {
            return PreviewOutcome {
                reason: "playback_error".into(),
                slices: 0,
                frames: 0,
                detail: "解码器不可用，没有打开蓝牙。".into(),
            }
        }
    };
    control.set_phase("connect");
    let mut sink = match SpeakerSink::open(control.clone(), |line| on_log(line)) {
        Ok(sink) => sink,
        Err(err) => {
            return PreviewOutcome {
                reason: "playback_error".into(),
                slices: 0,
                frames: 0,
                detail: err,
            }
        }
    };
    if control.cancelled() {
        return PreviewOutcome {
            reason: "cancelled".into(),
            slices: 0,
            frames: 0,
            detail: String::new(),
        };
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stop_scan = stop.clone();
    let control_scan = control.clone();
    let scan_watch = tokio::spawn(async move {
        while !stop_scan.load(Ordering::SeqCst) {
            if control_scan.cancelled() {
                stop_scan.store(true, Ordering::SeqCst);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let address = match scan_nearest(stop.clone()).await {
        result => {
            stop.store(true, Ordering::SeqCst);
            let _ = scan_watch.await;
            result
        }
    };
    let address = match address {
        Ok(address) => address,
        Err(err) => {
            if control.cancelled() {
                return PreviewOutcome {
                    reason: "cancelled".into(),
                    slices: 0,
                    frames: 0,
                    detail: String::new(),
                };
            }
            return PreviewOutcome {
                reason: "disconnected".into(),
                slices: 0,
                frames: 0,
                detail: err,
            }
        }
    };
    let mut link = match connect(address).await {
        Ok(link) => link,
        Err(_) => {
            if control.cancelled() {
                return PreviewOutcome {
                    reason: "cancelled".into(),
                    slices: 0,
                    frames: 0,
                    detail: String::new(),
                };
            }
            return PreviewOutcome {
                reason: "link_error".into(),
                slices: 0,
                frames: 0,
                detail: "连接失败。请把录音豆靠近电脑，断开手机上的连接后再试。".into(),
            }
        }
    };
    control.set_phase("transfer");
    let control_stop = control.clone();
    let stop_fn = move || control_stop.cancelled();
    let control_progress = control.clone();
    let mut on_progress = move |got, expected| control_progress.note_transfer(got, expected);
    let result = preview_recording(
        &mut link,
        &mut decoder,
        file_id,
        Some(&mut sink),
        Some(&stop_fn),
        Some(&mut on_progress),
        Duration::from_secs(8),
        Duration::from_secs(15),
        Duration::from_secs(20),
    )
    .await;
    if matches!(result.stop_reason.as_str(), "done" | "short") && !control.cancelled() {
        control.mark_transfer_done();
        sink.mark_complete();
        control.set_phase("play");
        while !control.cancelled() {
            sink.pump();
            if control.paused() {
                control.set_phase("paused");
            } else {
                control.set_phase("play");
            }
            if sink.drained() {
                tokio::time::sleep(Duration::from_millis(150)).await;
                break;
            }
            if sink.stuck() {
                return PreviewOutcome {
                    reason: "playback_error".into(),
                    slices: result.slices,
                    frames: result.pcm_frames,
                    detail: "播放中断了。没有修改系统默认设备。".into(),
                };
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        if control.cancelled() && !sink.drained() {
            return PreviewOutcome {
                reason: "cancelled".into(),
                slices: result.slices,
                frames: result.pcm_frames,
                detail: String::new(),
            };
        }
        return PreviewOutcome {
            reason: result.stop_reason,
            slices: result.slices,
            frames: result.pcm_frames,
            detail: result.detail,
        };
    }
    if control.cancelled()
        && matches!(
            result.stop_reason.as_str(),
            "timeout" | "cancelled" | "disconnected" | "stopped"
        )
    {
        return PreviewOutcome {
            reason: "cancelled".into(),
            slices: result.slices,
            frames: result.pcm_frames,
            detail: result.detail,
        };
    }
    PreviewOutcome {
        reason: result.stop_reason,
        slices: result.slices,
        frames: result.pcm_frames,
        detail: result.detail,
    }
}
