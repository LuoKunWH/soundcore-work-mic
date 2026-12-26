//! One diagnostic session over an already-open notification stream.

use crate::crypto::SessionCrypto;
use crate::opus::FrameDecoder;
use crate::protocol::{
    assert_tx_frame, command_name, delete_request, device_info_request, drain_packets,
    handshake_request, historical_request, list_request, parse_active_file_id, parse_device_info,
    parse_file_head, parse_handshake, parse_recording_page, parse_slices, realtime_request,
    transfer_stop_request, Packet, ProtocolError, Recording, LIST_PAGE_SIZE, LIVE_TRANSFER_SIZE,
    MAX_LIST_PAGES, SLICE_WIRE_BYTES,
};
use async_trait::async_trait;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub const OPEN_FILE_RETRIES: u32 = 2;
pub const OPEN_FILE_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
pub struct LinkClosed;

#[async_trait]
pub trait Link: Send {
    async fn write(&mut self, frame: &[u8]) -> Result<(), LinkClosed>;
    async fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkClosed>;
    fn overflow(&self) -> bool;
    fn closed(&self) -> bool;
    fn link_lost(&self) -> bool;
    async fn disconnect(&mut self);
}

pub trait PcmSink: Send {
    fn write(&mut self, pcm: &[u8]) -> Result<(), String>;
}

pub trait CleanupHooks: Send {
    fn enabled(&self) -> bool {
        false
    }
    fn pending(&self) -> Vec<u32> {
        Vec::new()
    }
    fn streamed(&mut self, _file_id: u32) {}
    fn gone(&mut self, _file_ids: &[u32]) {}
}

pub struct NoCleanup;
impl CleanupHooks for NoCleanup {}

impl CleanupHooks for crate::recording_store::RecordingStore {
    fn enabled(&self) -> bool {
        RecordingStore::enabled(self)
    }
    fn pending(&self) -> Vec<u32> {
        RecordingStore::pending(self)
    }
    fn streamed(&mut self, file_id: u32) {
        RecordingStore::streamed(self, file_id)
    }
    fn gone(&mut self, file_ids: &[u32]) {
        RecordingStore::gone(self, file_ids)
    }
}

impl CleanupHooks for std::sync::Arc<crate::recording_store::RecordingStore> {
    fn enabled(&self) -> bool {
        RecordingStore::enabled(self)
    }
    fn pending(&self) -> Vec<u32> {
        RecordingStore::pending(self)
    }
    fn streamed(&mut self, file_id: u32) {
        RecordingStore::streamed(self, file_id)
    }
    fn gone(&mut self, file_ids: &[u32]) {
        RecordingStore::gone(self, file_ids)
    }
}

use crate::recording_store::RecordingStore;

#[derive(Debug, Clone)]
pub struct SessionResult {
    pub stop_reason: String,
    pub firmware_field: String,
    pub recording_byte: Option<u8>,
    pub mic_battery_percent: Option<u8>,
    pub case_battery_percent: Option<u8>,
    pub notify_count: u32,
    pub slice_count: u32,
    pub decrypted_frames: u32,
    pub pcm_frames: u32,
    pub pcm_samples: u32,
    pub duration_ms: u32,
    pub peak_abs: i32,
    pub rms: f64,
    pub commands: Vec<(u8, u8)>,
    pub transfer_stop_sent: bool,
    pub cable_writes: Option<u32>,
}

impl SessionResult {
    pub fn command_names(&self) -> Vec<&'static str> {
        self.commands.iter().copied().map(command_name).collect()
    }
}

impl Default for SessionResult {
    fn default() -> Self {
        Self {
            stop_reason: "protocol_error".into(),
            firmware_field: String::new(),
            recording_byte: None,
            mic_battery_percent: None,
            case_battery_percent: None,
            notify_count: 0,
            slice_count: 0,
            decrypted_frames: 0,
            pcm_frames: 0,
            pcm_samples: 0,
            duration_ms: 0,
            peak_abs: 0,
            rms: 0.0,
            commands: Vec::new(),
            transfer_stop_sent: false,
            cable_writes: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecordingsResult {
    pub stop_reason: String,
    pub recordings: Vec<Recording>,
    pub open_id: u32,
    pub recording_byte: Option<u8>,
    pub listed: bool,
    pub deleted: Vec<u32>,
    pub commands: Vec<(u8, u8)>,
}

#[derive(Debug, Clone)]
pub struct PreviewResult {
    pub stop_reason: String,
    pub slices: u32,
    pub expected: u32,
    pub pcm_frames: u32,
    pub commands: Vec<(u8, u8)>,
    pub transfer_stop_sent: bool,
    pub detail: String,
}

pub struct SessionOptions<'a> {
    pub deadline: Option<Instant>,
    pub pcm_timeout: Option<Duration>,
    pub command_timeout: Duration,
    pub sink: Option<&'a mut dyn PcmSink>,
    pub stop: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    pub on_rearm: Option<&'a mut (dyn FnMut() + Send)>,
    pub cleanup: Option<&'a mut dyn CleanupHooks>,
    pub notify_stall: Option<Duration>,
}

struct Runner<'a> {
    link: &'a mut dyn Link,
    decoder: Option<&'a mut dyn FrameDecoder>,
    deadline: Option<Instant>,
    pcm_timeout: Option<Duration>,
    command_timeout: Duration,
    notify_stall: Option<Duration>,
    heard: Instant,
    sink: Option<&'a mut dyn PcmSink>,
    stop: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    on_rearm: Option<&'a mut (dyn FnMut() + Send)>,
    cleanup: Option<&'a mut dyn CleanupHooks>,
    streamed: HashSet<u32>,
    peer_finished: bool,
    played: HashMap<u32, u32>,
    buffer: Vec<u8>,
    pending: VecDeque<Packet>,
    crypto: SessionCrypto,
    result: SessionResult,
    active_file_id: Option<u32>,
    transfer_started: bool,
    samples: u64,
    sum_sq: u64,
    peak: i32,
    pcm_frames: u32,
}

impl<'a> Runner<'a> {
    fn user_stop(&self) -> bool {
        self.stop.map(|stop| stop()).unwrap_or(false)
    }

    fn timed_out(&self) -> bool {
        self.deadline
            .map(|deadline| Instant::now() >= deadline)
            .unwrap_or(false)
    }

    fn wait_slice(&self, cap: Duration) -> Duration {
        match self.deadline {
            None => cap,
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .min(cap),
        }
    }

    fn stall_hit(&self) -> bool {
        match self.notify_stall {
            Some(limit) if !limit.is_zero() => self.heard.elapsed() >= limit,
            _ => false,
        }
    }

    async fn write(&mut self, frame: &[u8]) -> Result<(), SessionFail> {
        if self.link.link_lost() {
            return Err(SessionFail::Link);
        }
        assert_tx_frame(frame).map_err(|_| SessionFail::Protocol)?;
        match self.link.write(frame).await {
            Ok(()) => {}
            Err(_) if self.link.link_lost() => return Err(SessionFail::Link),
            Err(_) => return Err(SessionFail::LinkError),
        }
        self.result.commands.push((frame[5], frame[6]));
        Ok(())
    }

    async fn next_packet(&mut self, timeout: Duration) -> Result<Option<Packet>, SessionFail> {
        if self.user_stop() {
            return Err(SessionFail::UserStop);
        }
        if self.link.link_lost() {
            return Err(SessionFail::Link);
        }
        if let Some(packet) = self.pending.pop_front() {
            return Ok(Some(packet));
        }
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if self.user_stop() {
                return Err(SessionFail::UserStop);
            }
            if self.link.link_lost() {
                return Err(SessionFail::Link);
            }
            if let Some(packet) = self.pending.pop_front() {
                return Ok(Some(packet));
            }
            let remain = end.saturating_duration_since(Instant::now());
            let slice = remain.min(Duration::from_millis(200));
            match self.link.recv(slice).await {
                Ok(Some(chunk)) => {
                    self.heard = Instant::now();
                    self.result.notify_count += 1;
                    self.buffer.extend_from_slice(&chunk);
                    self.pending.extend(drain_packets(&mut self.buffer));
                    if self.buffer.len() > 65536 {
                        return Err(SessionFail::Protocol);
                    }
                }
                Ok(None) => {
                    if self.link.link_lost() {
                        return Err(SessionFail::Link);
                    }
                }
                Err(_) => return Err(SessionFail::Link),
            }
        }
        Ok(self.pending.pop_front())
    }

    async fn wait_for(
        &mut self,
        cmd_type: u8,
        cmd_id: u8,
        timeout: Duration,
    ) -> Result<Option<Packet>, SessionFail> {
        let end = Instant::now() + timeout;
        loop {
            let remain = end.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                return Ok(None);
            }
            let Some(packet) = self.next_packet(remain).await? else {
                return Ok(None);
            };
            if packet.cmd_type == cmd_type && packet.cmd_id == cmd_id {
                return Ok(Some(packet));
            }
            self.note_early(&packet);
        }
    }

    fn note_early(&mut self, packet: &Packet) {
        if packet.cmd_type == 0x1A && packet.cmd_id == 0x06 && !self.transfer_started {
            if let Some(file_id) = parse_active_file_id(&packet.payload) {
                self.active_file_id = Some(file_id);
            }
        }
    }

    fn consume_pcm(&mut self, pcm: &[u8]) -> Result<(), SessionFail> {
        let usable = pcm.len() - (pcm.len() % 2);
        if usable == 0 {
            return Err(SessionFail::Protocol);
        }
        let mut index = 0;
        while index < usable {
            let sample = i16::from_le_bytes([pcm[index], pcm[index + 1]]) as i32;
            self.samples += 1;
            self.sum_sq += (sample * sample) as u64;
            self.peak = self.peak.max(sample.abs());
            index += 2;
        }
        self.pcm_frames += 1;
        if let Some(sink) = self.sink.as_mut() {
            sink.write(&pcm[..usable]).map_err(|_| SessionFail::Cable)?;
            self.result.cable_writes = Some(self.result.cable_writes.unwrap_or(0) + 1);
        }
        Ok(())
    }

    fn fill_levels(&mut self) {
        self.result.pcm_frames = self.pcm_frames;
        self.result.pcm_samples = self.samples as u32;
        self.result.peak_abs = self.peak;
        self.result.duration_ms = ((self.samples * 1000) / 16000) as u32;
        if self.samples > 0 {
            self.result.rms = ((self.sum_sq as f64) / (self.samples as f64)).sqrt();
        }
    }

    async fn stream(&mut self, file_id: u32) -> Result<(), SessionFail> {
        let pcm_deadline = match self.pcm_timeout {
            None => self.deadline,
            Some(timeout) => {
                let mut end = Instant::now() + timeout;
                if let Some(deadline) = self.deadline {
                    end = end.min(deadline);
                }
                Some(end)
            }
        };
        let mut expected: Option<u32> = None;
        let mut head_ready = false;
        let mut played_up_to = *self.played.get(&file_id).unwrap_or(&0);
        self.heard = Instant::now();
        while !self.timed_out() {
            if self.user_stop() {
                self.result.stop_reason = "stopped".into();
                return Ok(());
            }
            if self.link.overflow() {
                self.result.stop_reason = "notify_overflow".into();
                return Ok(());
            }
            if self.pcm_frames == 0 {
                if let Some(deadline) = pcm_deadline {
                    if Instant::now() >= deadline {
                        self.result.stop_reason = "no_valid_pcm".into();
                        return Ok(());
                    }
                }
            }
            let packet = self.next_packet(self.wait_slice(Duration::from_millis(200))).await?;
            let Some(packet) = packet else {
                if self.stall_hit() {
                    self.result.stop_reason = "disconnected".into();
                    return Ok(());
                }
                continue;
            };
            if packet.cmd_type == 0x1A && packet.cmd_id == 0x06 {
                if let Some(new_id) = parse_active_file_id(&packet.payload) {
                    if new_id != file_id {
                        self.result.stop_reason = "active_file_changed".into();
                        return Ok(());
                    }
                }
                continue;
            }
            if packet.cmd_type == 0x1A && packet.cmd_id == 0x07 {
                if packet.rejected() || !packet.success() {
                    self.result.stop_reason = "refused".into();
                    return Ok(());
                }
                let Some(head) = parse_file_head(&packet.payload) else {
                    self.result.stop_reason = "protocol_error".into();
                    return Ok(());
                };
                if head.file_id != file_id {
                    self.result.stop_reason = "file_mismatch".into();
                    return Ok(());
                }
                if head.error_code != 0 {
                    self.result.stop_reason = "refused".into();
                    return Ok(());
                }
                if !self.crypto.install_file_key(
                    &head.encrypted_file_key,
                    &head.session_nonce,
                    &head.nonce,
                ) {
                    self.result.stop_reason = "crypto_failure".into();
                    return Ok(());
                }
                head_ready = true;
                continue;
            }
            if packet.cmd_type == 0x1A && (packet.cmd_id == 0x08 || packet.cmd_id == 0x12) {
                if !head_ready {
                    self.result.stop_reason = "protocol_error".into();
                    return Ok(());
                }
                let slices = parse_slices(&packet.raw);
                if slices.is_empty() {
                    self.result.stop_reason = "protocol_error".into();
                    return Ok(());
                }
                for (sequence, blob) in slices {
                    self.result.slice_count += 1;
                    match expected {
                        None => expected = Some(sequence),
                        Some(want) if sequence != want => {
                            self.result.stop_reason = "protocol_error".into();
                            return Ok(());
                        }
                        _ => {}
                    }
                    expected = Some(sequence.wrapping_add(1));
                    if sequence < played_up_to {
                        continue;
                    }
                    let Some(plain) = self.crypto.decrypt_chunk(sequence, &blob) else {
                        self.result.stop_reason = "crypto_failure".into();
                        return Ok(());
                    };
                    self.result.decrypted_frames += 1;
                    let decoder = self.decoder.as_mut().expect("live session has a decoder");
                    let Some(pcm) = decoder.decode_frame(&plain) else {
                        self.result.stop_reason = "decode_failure".into();
                        return Ok(());
                    };
                    self.consume_pcm(&pcm)?;
                    played_up_to = sequence + 1;
                    self.played.insert(file_id, played_up_to);
                    if let Some(cleanup) = self.cleanup.as_mut() {
                        if self.streamed.insert(file_id) {
                            cleanup.streamed(file_id);
                        }
                    }
                }
                continue;
            }
            if packet.cmd_type == 0x1A && packet.cmd_id == 0x0A {
                self.peer_finished = true;
                self.result.stop_reason = if self.pcm_frames > 0 {
                    "transfer_finished".into()
                } else {
                    "no_valid_pcm".into()
                };
                return Ok(());
            }
        }
        if self.user_stop() {
            self.result.stop_reason = "stopped".into();
            return Ok(());
        }
        self.result.stop_reason = if self.pcm_frames > 0 {
            "duration_cap".into()
        } else {
            "no_valid_pcm".into()
        };
        Ok(())
    }

    async fn greet(&mut self) -> Result<String, SessionFail> {
        if self.link.overflow() || self.timed_out() {
            return Ok("timeout".into());
        }
        self.write(&device_info_request()).await?;
        let Some(info_packet) = self
            .wait_for(0x01, 0x01, self.wait_slice(self.command_timeout))
            .await?
        else {
            return Ok("timeout".into());
        };
        if info_packet.rejected() || !info_packet.success() {
            return Ok("refused".into());
        }
        let Some(info) = parse_device_info(&info_packet.payload) else {
            return Ok("protocol_error".into());
        };
        self.result.firmware_field = info.firmware_field;
        self.result.recording_byte = info.recording_byte;
        self.result.mic_battery_percent = info.mic_battery_percent;
        self.result.case_battery_percent = info.case_battery_percent;
        if self.timed_out() {
            return Ok("timeout".into());
        }
        let public = self.crypto.public_uncompressed();
        let shake_frame = handshake_request(&public).map_err(|_| SessionFail::Protocol)?;
        self.write(&shake_frame).await?;
        let Some(shake) = self
            .wait_for(0x2E, 0x01, self.wait_slice(self.command_timeout))
            .await?
        else {
            return Ok("timeout".into());
        };
        if shake.rejected() || !shake.success() {
            return Ok("refused".into());
        }
        let Some((device_public, device_shared)) = parse_handshake(&shake.payload) else {
            return Ok("crypto_failure".into());
        };
        if !self.crypto.complete(&device_public, &device_shared) {
            return Ok("crypto_failure".into());
        }
        Ok(String::new())
    }

    pub async fn list_recordings(&mut self) -> Result<Option<(Vec<Recording>, u32)>, SessionFail> {
        let mut found = HashMap::new();
        let mut open_id = 0u32;
        for page in 0..MAX_LIST_PAGES {
            let frame = list_request(page).map_err(|_| SessionFail::Protocol)?;
            self.write(&frame).await?;
            let packet = self
                .wait_for(0x1B, 0x0E, self.wait_slice(self.command_timeout))
                .await?;
            let Some(packet) = packet else {
                return Ok(None);
            };
            if packet.rejected() {
                return Ok(None);
            }
            let Some(parsed) = parse_recording_page(&packet.payload) else {
                return Ok(None);
            };
            if parsed.open_id != 0 {
                open_id = parsed.open_id;
            }
            let mut added = false;
            let page_len = parsed.recordings.len();
            for item in parsed.recordings {
                if found.insert(item.file_id, item).is_none() {
                    added = true;
                }
            }
            if page_len < LIST_PAGE_SIZE || !added {
                return Ok(Some((found.into_values().collect(), open_id)));
            }
        }
        Ok(None)
    }

    pub async fn delete_recordings(
        &mut self,
        wanted: &[u32],
    ) -> Result<(Vec<u32>, Option<(Vec<Recording>, u32)>), SessionFail> {
        let mut unique = Vec::new();
        for item in wanted {
            if *item != 0 && !unique.contains(item) {
                unique.push(*item);
            }
        }
        if unique.is_empty() {
            return Ok((Vec::new(), None));
        }
        let mut listing = None;
        for attempt in 0..=OPEN_FILE_RETRIES {
            listing = self.list_recordings().await?;
            let Some((_, open_id)) = listing.as_ref() else {
                return Ok((Vec::new(), None));
            };
            if !unique.contains(open_id) || attempt == OPEN_FILE_RETRIES {
                break;
            }
            tokio::time::sleep(OPEN_FILE_WAIT).await;
        }
        let (recordings, open_id) = listing.clone().unwrap();
        let present: HashSet<u32> = recordings.iter().map(|item| item.file_id).collect();
        let targets: Vec<u32> = unique
            .iter()
            .copied()
            .filter(|item| present.contains(item) && *item != open_id)
            .collect();
        for file_id in &targets {
            let frame = delete_request(*file_id).map_err(|_| SessionFail::Protocol)?;
            self.write(&frame).await?;
            let _ = self
                .wait_for(0x1A, 0x10, self.wait_slice(self.command_timeout))
                .await?;
        }
        let after = if targets.is_empty() {
            listing.clone()
        } else {
            self.list_recordings().await?
        };
        let Some((after_recordings, after_open)) = after.clone() else {
            let gone = unique
                .iter()
                .copied()
                .filter(|item| !present.contains(item) && *item != open_id)
                .collect();
            return Ok((gone, None));
        };
        let mut still: HashSet<u32> = after_recordings.iter().map(|item| item.file_id).collect();
        still.insert(after_open);
        still.insert(open_id);
        let gone = unique
            .into_iter()
            .filter(|item| !still.contains(item))
            .collect();
        Ok((gone, after))
    }

    async fn auto_clean(&mut self) -> Result<(), SessionFail> {
        let Some(cleanup) = self.cleanup.as_ref() else {
            return Ok(());
        };
        if !cleanup.enabled() {
            return Ok(());
        }
        let pending = cleanup.pending();
        if pending.is_empty() {
            return Ok(());
        }
        let (gone, _) = self.delete_recordings(&pending).await?;
        if !gone.is_empty() {
            if let Some(cleanup) = self.cleanup.as_mut() {
                cleanup.gone(&gone);
            }
        }
        Ok(())
    }

    async fn wait_file(&mut self) -> Result<Option<u32>, SessionFail> {
        if let Some(file_id) = self.active_file_id {
            return Ok(Some(file_id));
        }
        while !self.timed_out() {
            if self.user_stop() || self.link.overflow() {
                return Ok(None);
            }
            let packet = self.next_packet(self.wait_slice(Duration::from_millis(200))).await?;
            if let Some(packet) = packet {
                if packet.cmd_type == 0x1A && packet.cmd_id == 0x06 {
                    if let Some(file_id) = parse_active_file_id(&packet.payload) {
                        return Ok(Some(file_id));
                    }
                }
            }
        }
        Ok(None)
    }

    async fn stop_transfer(&mut self) {
        if self.transfer_started && !self.link.closed() && !self.link.link_lost() {
            self.transfer_started = false;
            let frame = transfer_stop_request();
            if tokio::time::timeout(Duration::from_secs(2), self.write(&frame))
                .await
                .ok()
                .and_then(|result| result.ok())
                .is_some()
            {
                self.result.transfer_stop_sent = true;
            }
        }
    }

    async fn cleanup_link(&mut self) {
        self.fill_levels();
        self.stop_transfer().await;
        let _ = self.link.disconnect().await;
        self.crypto.wipe();
    }
}

enum SessionFail {
    UserStop,
    Cable,
    Link,
    Protocol,
    LinkError,
}

pub async fn run_diagnostic<'a>(
    link: &'a mut dyn Link,
    decoder: &'a mut dyn FrameDecoder,
    options: SessionOptions<'a>,
) -> SessionResult {
    let SessionOptions {
        deadline,
        pcm_timeout,
        command_timeout,
        sink,
        stop,
        on_rearm,
        cleanup,
        notify_stall,
    } = options;
    let has_sink = sink.is_some();
    let mut runner = Runner {
        link,
        decoder: Some(decoder),
        deadline,
        pcm_timeout,
        command_timeout,
        notify_stall,
        heard: Instant::now(),
        sink,
        stop,
        on_rearm,
        cleanup,
        streamed: HashSet::new(),
        peer_finished: false,
        played: HashMap::new(),
        buffer: Vec::new(),
        pending: VecDeque::new(),
        crypto: SessionCrypto::new(),
        result: SessionResult {
            cable_writes: if has_sink { Some(0) } else { None },
            ..SessionResult::default()
        },
        active_file_id: None,
        transfer_started: false,
        samples: 0,
        sum_sq: 0,
        peak: 0,
        pcm_frames: 0,
    };
    let outcome = runner.run_inner().await;
    match outcome {
        Ok(()) => {}
        Err(SessionFail::UserStop) => runner.result.stop_reason = "stopped".into(),
        Err(SessionFail::Cable) => runner.result.stop_reason = "cable_error".into(),
        Err(SessionFail::Link) => runner.result.stop_reason = "disconnected".into(),
        Err(SessionFail::Protocol) => runner.result.stop_reason = "protocol_error".into(),
        Err(SessionFail::LinkError) => runner.result.stop_reason = "link_error".into(),
    }
    runner.cleanup_link().await;
    runner.result
}

impl<'a> Runner<'a> {
    async fn run_inner(&mut self) -> Result<(), SessionFail> {
        let reason = self.greet().await?;
        if !reason.is_empty() {
            self.result.stop_reason = reason;
            return Ok(());
        }
        self.auto_clean().await?;
        loop {
            let file_id = self.wait_file().await?;
            let Some(file_id) = file_id else {
                self.result.stop_reason = if self.user_stop() {
                    "stopped".into()
                } else if self.timed_out() {
                    "timeout".into()
                } else {
                    "no_active_file".into()
                };
                return Ok(());
            };
            if self.timed_out() {
                self.result.stop_reason = "timeout".into();
                return Ok(());
            }
            let frame = realtime_request(file_id).map_err(|_| SessionFail::Protocol)?;
            self.write(&frame).await?;
            self.transfer_started = true;
            self.stream(file_id).await?;
            let rearm = self.on_rearm.is_some() && self.peer_finished;
            if !rearm {
                return Ok(());
            }
            self.stop_transfer().await;
            self.peer_finished = false;
            self.active_file_id = None;
            if let Some(callback) = self.on_rearm.as_mut() {
                callback();
            }
            self.auto_clean().await?;
        }
    }
}

pub async fn manage_recordings(
    link: &mut dyn Link,
    delete: &[u32],
    command_timeout: Duration,
    stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> RecordingsResult {
    let mut runner = Runner {
        link,
        decoder: None,
        deadline: None,
        pcm_timeout: None,
        command_timeout,
        notify_stall: None,
        heard: Instant::now(),
        sink: None,
        stop,
        on_rearm: None,
        cleanup: None,
        streamed: HashSet::new(),
        peer_finished: false,
        played: HashMap::new(),
        buffer: Vec::new(),
        pending: VecDeque::new(),
        crypto: SessionCrypto::new(),
        result: SessionResult::default(),
        active_file_id: None,
        transfer_started: false,
        samples: 0,
        sum_sq: 0,
        peak: 0,
        pcm_frames: 0,
    };
    let mut out = RecordingsResult {
        stop_reason: "protocol_error".into(),
        recordings: Vec::new(),
        open_id: 0,
        recording_byte: None,
        listed: false,
        deleted: Vec::new(),
        commands: Vec::new(),
    };
    let outcome = async {
        let reason = runner.greet().await?;
        out.recording_byte = runner.result.recording_byte;
        if !reason.is_empty() {
            out.stop_reason = reason;
            return Ok(());
        }
        let mut listing = None;
        if !delete.is_empty() {
            let (deleted, after) = runner.delete_recordings(delete).await?;
            out.deleted = deleted;
            listing = after;
        }
        if listing.is_none() {
            listing = runner.list_recordings().await?;
        }
        let Some((recordings, open_id)) = listing else {
            out.stop_reason = "timeout".into();
            return Ok(());
        };
        out.recordings = recordings;
        out.open_id = open_id;
        out.listed = true;
        out.stop_reason = "done".into();
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => {}
        Err(SessionFail::UserStop) => out.stop_reason = "stopped".into(),
        Err(SessionFail::Link) => out.stop_reason = "disconnected".into(),
        Err(SessionFail::Protocol) => out.stop_reason = "protocol_error".into(),
        Err(_) => out.stop_reason = "link_error".into(),
    }
    runner.cleanup_link().await;
    out.commands = runner.result.commands.clone();
    out
}

pub async fn preview_recording<'a>(
    link: &'a mut dyn Link,
    decoder: &'a mut dyn FrameDecoder,
    file_id: u32,
    sink: Option<&'a mut dyn PcmSink>,
    stop: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    mut on_progress: Option<&'a mut (dyn FnMut(u32, u32) + Send)>,
    command_timeout: Duration,
    head_timeout: Duration,
    stall_timeout: Duration,
) -> PreviewResult {
    let mut runner = Runner {
        link,
        decoder: Some(decoder),
        deadline: None,
        pcm_timeout: None,
        command_timeout,
        notify_stall: None,
        heard: Instant::now(),
        sink,
        stop,
        on_rearm: None,
        cleanup: None,
        streamed: HashSet::new(),
        peer_finished: false,
        played: HashMap::new(),
        buffer: Vec::new(),
        pending: VecDeque::new(),
        crypto: SessionCrypto::new(),
        result: SessionResult::default(),
        active_file_id: None,
        transfer_started: false,
        samples: 0,
        sum_sq: 0,
        peak: 0,
        pcm_frames: 0,
    };
    let mut out = PreviewResult {
        stop_reason: "protocol_error".into(),
        slices: 0,
        expected: 0,
        pcm_frames: 0,
        commands: Vec::new(),
        transfer_stop_sent: false,
        detail: String::new(),
    };
    let outcome = async {
        if file_id == 0 {
            return Ok(());
        }
        let reason = runner.greet().await?;
        if !reason.is_empty() {
            out.stop_reason = reason;
            return Ok(());
        }
        if runner.user_stop() {
            out.stop_reason = "cancelled".into();
            return Ok(());
        }
        let Some((recordings, open_id)) = runner.list_recordings().await? else {
            out.stop_reason = "timeout".into();
            return Ok(());
        };
        if file_id == open_id && open_id != 0 {
            out.stop_reason = "open_file".into();
            return Ok(());
        }
        if !recordings.iter().any(|item| item.file_id == file_id) {
            out.stop_reason = "missing".into();
            return Ok(());
        }
        if runner.user_stop() {
            out.stop_reason = "cancelled".into();
            return Ok(());
        }
        let frame = historical_request(file_id).map_err(|_| SessionFail::Protocol)?;
        runner.write(&frame).await?;
        runner.transfer_started = true;
        preview_stream(
            &mut runner,
            file_id,
            &mut on_progress,
            &mut out,
            head_timeout,
            stall_timeout,
        )
        .await?;
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => {}
        Err(SessionFail::UserStop) => out.stop_reason = "cancelled".into(),
        Err(SessionFail::Cable) => out.stop_reason = "playback_error".into(),
        Err(SessionFail::Link) => out.stop_reason = "disconnected".into(),
        Err(SessionFail::Protocol) => out.stop_reason = "protocol_error".into(),
        Err(SessionFail::LinkError) => out.stop_reason = "link_error".into(),
    }
    runner.cleanup_link().await;
    out.commands = runner.result.commands.clone();
    out.transfer_stop_sent = runner.result.transfer_stop_sent;
    out.pcm_frames = runner.result.pcm_frames;
    out
}

async fn preview_stream(
    runner: &mut Runner<'_>,
    file_id: u32,
    on_progress: &mut Option<&mut (dyn FnMut(u32, u32) + Send)>,
    out: &mut PreviewResult,
    head_timeout: Duration,
    stall_timeout: Duration,
) -> Result<(), SessionFail> {
    let mut expected = 0u32;
    let mut got = 0u32;
    let mut head_ready = false;
    let mut next_seq: Option<u32> = None;
    let head_deadline = Instant::now() + head_timeout;
    let mut stall_deadline = head_deadline;
    loop {
        if runner.user_stop() {
            out.stop_reason = "cancelled".into();
            break;
        }
        if runner.link.overflow() {
            out.stop_reason = "overflow".into();
            break;
        }
        let packet = runner.next_packet(Duration::from_millis(200)).await?;
        let now = Instant::now();
        let Some(packet) = packet else {
            let limit = if head_ready {
                stall_deadline
            } else {
                head_deadline
            };
            if now >= limit {
                out.stop_reason = "timeout".into();
                break;
            }
            continue;
        };
        if packet.cmd_type == 0x1A && packet.cmd_id == 0x07 {
            if head_ready {
                out.stop_reason = "protocol_error".into();
                break;
            }
            if packet.rejected() || !packet.success() {
                out.stop_reason = "refused".into();
                break;
            }
            let Some(head) = parse_file_head(&packet.payload) else {
                out.stop_reason = "protocol_error".into();
                break;
            };
            if head.file_id != file_id {
                out.stop_reason = "file_mismatch".into();
                break;
            }
            if head.error_code != 0 {
                out.stop_reason = "refused".into();
                break;
            }
            if head.file_size == LIVE_TRANSFER_SIZE {
                out.stop_reason = "open_file".into();
                break;
            }
            if head.file_size == 0 || head.file_size as usize % SLICE_WIRE_BYTES != 0 {
                out.stop_reason = "protocol_error".into();
                break;
            }
            if !runner.crypto.install_file_key(
                &head.encrypted_file_key,
                &head.session_nonce,
                &head.nonce,
            ) {
                out.stop_reason = "crypto_failure".into();
                break;
            }
            expected = head.file_size / SLICE_WIRE_BYTES as u32;
            head_ready = true;
            stall_deadline = now + stall_timeout;
            if let Some(callback) = on_progress.as_mut() {
                callback(0, expected);
            }
            continue;
        }
        if packet.cmd_type == 0x1A && (packet.cmd_id == 0x08 || packet.cmd_id == 0x12) {
            if !head_ready {
                out.stop_reason = "protocol_error".into();
                break;
            }
            let slices = parse_slices(&packet.raw);
            if slices.is_empty() {
                out.stop_reason = "protocol_error".into();
                break;
            }
            stall_deadline = now + stall_timeout;
            for (sequence, blob) in slices {
                match next_seq {
                    None => next_seq = Some(sequence),
                    Some(want) if sequence != want => {
                        out.stop_reason = "protocol_error".into();
                        out.slices = got;
                        out.expected = expected;
                        return Ok(());
                    }
                    _ => {}
                }
                next_seq = Some(sequence.wrapping_add(1));
                let Some(plain) = runner.crypto.decrypt_chunk(sequence, &blob) else {
                    out.stop_reason = "crypto_failure".into();
                    out.slices = got;
                    out.expected = expected;
                    return Ok(());
                };
                let decoder = runner.decoder.as_mut().unwrap();
                let Some(pcm) = decoder.decode_frame(&plain) else {
                    out.stop_reason = "decode_failure".into();
                    out.slices = got;
                    out.expected = expected;
                    return Ok(());
                };
                runner.consume_pcm(&pcm)?;
                got += 1;
                if let Some(callback) = on_progress.as_mut() {
                    callback(got, expected);
                }
                if runner.user_stop() {
                    out.stop_reason = "cancelled".into();
                    out.slices = got;
                    out.expected = expected;
                    return Ok(());
                }
            }
            if expected > 0 && got >= expected {
                out.stop_reason = "done".into();
                break;
            }
            continue;
        }
        if packet.cmd_type == 0x1A && packet.cmd_id == 0x0A {
            if !head_ready {
                out.stop_reason = "protocol_error".into();
            } else if got == 0 {
                out.stop_reason = "no_audio".into();
            } else if expected > 0 && got < expected {
                out.stop_reason = "short".into();
            } else {
                out.stop_reason = "done".into();
            }
            break;
        }
    }
    out.slices = got;
    out.expected = expected;
    Ok(())
}
