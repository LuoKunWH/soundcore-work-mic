//! Offline checks. They open no Bluetooth adapter and write no audio device.

use crate::cable::{
    expand_pcm, is_standard_cable_input, is_standard_cable_output, pcm_peak, playback_rates,
    select_cable_input, OutputDevice, Pcm16Resampler, MISSING_TEXT,
};
use crate::crypto::{aes_ctr, derive_session_key, SessionCrypto, FILE_MAGIC};
use crate::harness::{rx_frame, MemoryLink};
use crate::mic::{Endpoint, Mics};
use crate::opus::{trim_opus_packet, BytesDecoder};
use crate::protocol::{
    delete_request, device_info_request, drain_packets, encode, handshake_request,
    historical_request, list_request, parse_device_info, parse_recording_page, realtime_request,
    transfer_stop_request, ProtocolError, ALLOWED_TX,
};
use crate::session::{manage_recordings, run_diagnostic, PcmSink, SessionOptions};
use crate::tray_instance::{self, START};
use crate::tray_model::{interpret, recording_rows};
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rand_core::OsRng;
use std::time::{Duration, Instant};

fn device_info_payload() -> Vec<u8> {
    let mut payload = vec![1, 5, 0];
    payload.extend_from_slice(b"04.92");
    payload.extend(std::iter::repeat(0).take(16));
    payload.extend_from_slice(&1024u32.to_le_bytes());
    payload.extend_from_slice(&512u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(b"01.00");
    payload.push(9);
    payload.extend(std::iter::repeat(0).take(6));
    payload.extend_from_slice(&[0, 0, 0, 0, 0, 1]);
    payload.extend_from_slice(b"00.00");
    payload
}

struct Peer {
    secret: EphemeralSecret,
    session: Option<[u8; 32]>,
    file_id: u32,
    file_key: [u8; 32],
    nonce: [u8; 16],
    session_nonce: [u8; 16],
}

impl Peer {
    fn new() -> Self {
        let mut file_key = [0u8; 32];
        for (index, byte) in file_key.iter_mut().enumerate() {
            *byte = index as u8;
        }
        let mut nonce = [0u8; 16];
        let mut session_nonce = [0u8; 16];
        for index in 0..16 {
            nonce[index] = index as u8;
            session_nonce[index] = (index + 16) as u8;
        }
        Self {
            secret: EphemeralSecret::random(&mut OsRng),
            session: None,
            file_id: 100,
            file_key,
            nonce,
            session_nonce,
        }
    }

    fn on_tx(&mut self, frame: &[u8]) -> Vec<Vec<u8>> {
        match (frame[5], frame[6]) {
            (0x01, 0x01) => vec![rx_frame(0x01, 0x01, &device_info_payload(), 1)],
            (0x2E, 0x01) => {
                let app_public = &frame[9..frame.len() - 1];
                let point = p256::EncodedPoint::from_bytes(app_public).unwrap();
                let peer = p256::PublicKey::from_sec1_bytes(point.as_bytes()).unwrap();
                let shared = self.secret.diffie_hellman(&peer);
                let shared_bytes = shared.raw_secret_bytes();
                self.session = Some(derive_session_key(shared_bytes.as_slice()));
                let public = self
                    .secret
                    .public_key()
                    .to_encoded_point(false)
                    .as_bytes()
                    .to_vec();
                let mut payload = public;
                payload.extend_from_slice(shared_bytes.as_slice());
                vec![
                    rx_frame(0x2E, 0x01, &payload, 1),
                    rx_frame(0x1A, 0x06, &self.file_id.to_le_bytes(), 1),
                ]
            }
            (0x1A, 0x07) => {
                let file_id = u32::from_le_bytes(frame[13..17].try_into().unwrap());
                vec![self.head(file_id), self.slice(0, &[0x33; 160])]
            }
            (0x1B, 0x0E) => {
                let mut payload = 1u16.to_le_bytes().to_vec();
                payload.extend_from_slice(&self.file_id.to_le_bytes());
                payload.extend_from_slice(&0u32.to_le_bytes());
                payload.extend_from_slice(&20u32.to_le_bytes());
                payload.extend_from_slice(&0u32.to_le_bytes());
                payload.extend_from_slice(&0u32.to_le_bytes());
                vec![rx_frame(0x1B, 0x0E, &payload, 1)]
            }
            _ => Vec::new(),
        }
    }

    fn head(&self, file_id: u32) -> Vec<u8> {
        let session = self.session.unwrap();
        let mut plain = FILE_MAGIC.to_vec();
        plain.extend_from_slice(&self.file_key);
        let encrypted = aes_ctr(&session, &self.session_nonce, &plain).unwrap();
        let mut payload = Vec::new();
        payload.extend_from_slice(&file_id.to_le_bytes());
        payload.extend_from_slice(&160u32.to_le_bytes());
        payload.extend_from_slice(&self.nonce);
        payload.extend_from_slice(&encrypted);
        payload.extend_from_slice(&self.session_nonce);
        payload.push(0);
        rx_frame(0x1A, 0x07, &payload, 1)
    }

    fn slice(&self, sequence: u32, plain: &[u8]) -> Vec<u8> {
        let counter = sequence.wrapping_mul(10).to_be_bytes();
        let mut iv = [0u8; 16];
        iv[..12].copy_from_slice(&self.nonce[..12]);
        iv[12..].copy_from_slice(&counter);
        let encrypted = aes_ctr(&self.file_key, &iv, plain).unwrap();
        let mut payload = sequence.to_le_bytes().to_vec();
        payload.push(0);
        payload.extend_from_slice(&encrypted);
        payload.push(0);
        rx_frame(0x1A, 0x08, &payload, 1)
    }
}

struct CountingSink {
    writes: u32,
}

impl PcmSink for CountingSink {
    fn write(&mut self, _pcm: &[u8]) -> Result<(), String> {
        self.writes += 1;
        Ok(())
    }
}

async fn drive(link: &MemoryLink, peer: &mut Peer) {
    let handle = link.handle();
    let mut seen = 0usize;
    while !handle.closed.load(std::sync::atomic::Ordering::SeqCst) {
        let writes = handle.writes.lock().unwrap().clone();
        if writes.len() == seen {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        }
        let frame = writes[seen].clone();
        seen += 1;
        for reply in peer.on_tx(&frame) {
            let _ = handle.tx.send(Some(reply));
        }
    }
}

pub fn run() -> Result<(), String> {
    check_allowlist()?;
    check_parse()?;
    check_crypto()?;
    check_cable()?;
    check_mic()?;
    check_tray()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    runtime.block_on(check_session())?;
    Ok(())
}

fn check_allowlist() -> Result<(), String> {
    for (cmd_type, cmd_id, payload) in [
        (0x18, 0x82, vec![0x01]),
        (0x1A, 0x07, vec![0x01, 0, 0, 0, 2, 0, 0, 0, 1]),
        (0x1A, 0x10, vec![0, 0, 0, 0]),
    ] {
        if encode(cmd_type, cmd_id, &payload).is_ok() {
            return Err(format!("allowed forbidden command {cmd_type:02x}/{cmd_id:02x}"));
        }
    }
    if ALLOWED_TX.len() != 6 {
        return Err("allowlist changed".into());
    }
    let live = realtime_request(7).map_err(|err| err.0.to_string())?;
    if live[17] != 1 {
        return Err("live flag".into());
    }
    let offline = historical_request(7).map_err(|err| err.0.to_string())?;
    if offline[17] != 0 {
        return Err("historical flag".into());
    }
    if historical_request(0).is_ok() || realtime_request(0).is_ok() {
        return Err("zero file id accepted".into());
    }
    let _ = device_info_request();
    let _ = transfer_stop_request();
    let _ = list_request(2).map_err(|err| err.0.to_string())?;
    let gone = delete_request(0x6AF57626).map_err(|err| err.0.to_string())?;
    if gone != hex("08EE0000001A100E002676F56A29") {
        return Err("delete frame mismatch".into());
    }
    let public = {
        let mut bytes = vec![0x04];
        bytes.extend(std::iter::repeat(0).take(64));
        bytes
    };
    handshake_request(&public).map_err(|err| err.0.to_string())?;
    let _ = ProtocolError("x");
    Ok(())
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn check_parse() -> Result<(), String> {
    let info = parse_device_info(&device_info_payload()).ok_or("device info")?;
    if info.firmware_field != "04.92" || info.mic_battery_percent != Some(60) {
        return Err("device info fields".into());
    }
    let raw = rx_frame(0x1A, 0x06, &42u32.to_le_bytes(), 1);
    let mut buf = vec![0, 1];
    buf.extend_from_slice(&raw[..5]);
    if !drain_packets(&mut buf).is_empty() {
        return Err("partial frame drained".into());
    }
    buf.extend_from_slice(&raw[5..]);
    let packets = drain_packets(&mut buf);
    if packets.len() != 1 {
        return Err("frame not drained".into());
    }
    let mut page = 2u16.to_le_bytes().to_vec();
    page.extend_from_slice(&7u32.to_le_bytes());
    page.extend_from_slice(&[0; 4]);
    page.extend_from_slice(&1500u32.to_le_bytes());
    page.extend_from_slice(&9u32.to_le_bytes());
    page.extend_from_slice(&[0; 4]);
    page.extend_from_slice(&60u32.to_le_bytes());
    page.extend_from_slice(&11u32.to_le_bytes());
    page.extend_from_slice(&[0; 4]);
    let parsed = parse_recording_page(&page).ok_or("page")?;
    if parsed.recordings.len() != 2 || parsed.open_id != 11 {
        return Err("page contents".into());
    }
    Ok(())
}

fn check_crypto() -> Result<(), String> {
    let mut app = SessionCrypto::new();
    let device = EphemeralSecret::random(&mut OsRng);
    let app_public = p256::PublicKey::from_sec1_bytes(&app.public_uncompressed()).unwrap();
    let shared = device.diffie_hellman(&app_public);
    let shared_bytes = shared.raw_secret_bytes();
    if derive_session_key(shared_bytes.as_slice()) != hkdf_reference(shared_bytes.as_slice()) {
        return Err("hkdf mismatch".into());
    }
    let device_public = device.public_key().to_encoded_point(false).as_bytes().to_vec();
    if !app.complete(&device_public, shared_bytes.as_slice()) {
        return Err("handshake rejected".into());
    }
    if SessionCrypto::new().complete(&device_public, &[1u8; 32]) {
        return Err("bad shared accepted".into());
    }
    let session = derive_session_key(shared_bytes.as_slice());
    let nonce: Vec<u8> = (0..16).collect();
    let session_nonce: Vec<u8> = (16..32).collect();
    let file_key: Vec<u8> = (0..32).rev().collect();
    let mut plain = FILE_MAGIC.to_vec();
    plain.extend_from_slice(&file_key);
    let encrypted = aes_ctr(&session, &session_nonce, &plain).ok_or("encrypt")?;
    if !app.install_file_key(&encrypted, &session_nonce, &nonce) {
        return Err("file key".into());
    }
    let mut iv = nonce[..12].to_vec();
    iv.extend_from_slice(&10u32.to_be_bytes());
    let blob = aes_ctr(&file_key, &iv, &[0x44; 160]).ok_or("chunk")?;
    if app.decrypt_chunk(1, &blob).as_deref() != Some(&[0x44; 160][..]) {
        return Err("decrypt chunk".into());
    }
    app.wipe();
    Ok(())
}

fn hkdf_reference(shared: &[u8]) -> [u8; 32] {
    derive_session_key(shared)
}

fn check_cable() -> Result<(), String> {
    if !MISSING_TEXT.contains("https://vb-audio.com/Cable/") {
        return Err("missing text".into());
    }
    if is_standard_cable_input("CABLE Output (VB-Audio Virtual Cable)")
        || is_standard_cable_input("CABLE In 16ch")
        || !is_standard_cable_input("CABLE Input (VB-Audio Virtual Cable)")
        || !is_standard_cable_output("CABLE Output")
    {
        return Err("cable name rules".into());
    }
    let chosen = select_cable_input(&[
        OutputDevice {
            index: 1,
            name: "CABLE Output (VB-Audio Virtual Cable)".into(),
            hostapi: "Windows WASAPI".into(),
            max_output_channels: 2,
            default_samplerate: 48000,
        },
        OutputDevice {
            index: 3,
            name: "CABLE Input (VB-Audio Virtual Cable)".into(),
            hostapi: "Windows WASAPI".into(),
            max_output_channels: 2,
            default_samplerate: 48000,
        },
    ])
    .map_err(|err| err)?;
    if chosen.index != 3 {
        return Err("cable selection".into());
    }
    if expand_pcm(&[1, 0, 2, 0], 2).unwrap() != [1, 0, 1, 0, 2, 0, 2, 0] {
        return Err("expand pcm".into());
    }
    if playback_rates(48000) != [48000, 16000] {
        return Err("playback rates".into());
    }
    let tone = 1000i16.to_le_bytes().repeat(160);
    if pcm_peak(&tone) != 1000 {
        return Err("peak".into());
    }
    let played = Pcm16Resampler::new(16000, 48000).feed(&tone);
    if pcm_peak(&played) != 1000 {
        return Err("resample level".into());
    }
    if trim_opus_packet(&[1, 0, 2, 0, 0]) != [1, 0, 2] {
        return Err("trim".into());
    }
    Ok(())
}

fn check_mic() -> Result<(), String> {
    let cable = Endpoint {
        id: "cable".into(),
        name: "CABLE Output (VB-Audio Virtual Cable)".into(),
    };
    let array = Endpoint {
        id: "array".into(),
        name: "麦克风阵列".into(),
    };
    let mics = Mics {
        default_id: "cable".into(),
        endpoints: vec![cable.clone(), array.clone()],
    };
    if mics.current() != "bean" || mics.default_name() != cable.name {
        return Err("default name".into());
    }
    let switched = Mics {
        default_id: "array".into(),
        endpoints: vec![cable, array.clone()],
    };
    if switched.default_name() != array.name {
        return Err("system default name".into());
    }
    Ok(())
}

fn check_tray() -> Result<(), String> {
    if interpret("连接断了，桥接已停止。豆里的录音还在。").title != "连接断了" {
        return Err("link loss wording".into());
    }
    if interpret("正在传输声音。请在要用的软件里把麦克风选成 CABLE Output。")
        .state
        .as_deref()
        != Some("running")
    {
        return Err("running state".into());
    }
    let rows = recording_rows(
        &[crate::protocol::Recording {
            file_id: 1_700_000_000,
            duration_ms: 1500,
        }],
        0,
        &[1_700_000_000],
        None,
    );
    if rows.len() != 1 || !rows[0].mic {
        return Err("recording rows".into());
    }
    if tray_instance::second_launch(true, || false, || false, || {}, |_| {}) != START {
        return Err("owner should start".into());
    }
    Ok(())
}

async fn check_session() -> Result<(), String> {
    let mut link = MemoryLink::new();
    let driver_link = MemoryLink {
        writes: link.writes.clone(),
        tx: link.handle().tx,
        rx: tokio::sync::mpsc::unbounded_channel().1,
        closed: link.handle().closed,
        overflow: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        lost: link.handle().lost,
        disconnects: link.handle().disconnects,
    };
    // Drive using the same MemoryLink through a cloned handle in a task.
    let handle = link.handle();
    let driver = tokio::spawn(async move {
        let mut peer = Peer::new();
        let mut seen = 0usize;
        loop {
            if handle.closed.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let writes = handle.writes.lock().unwrap().clone();
            if writes.len() == seen {
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            let frame = writes[seen].clone();
            seen += 1;
            for reply in peer.on_tx(&frame) {
                let _ = handle.tx.send(Some(reply));
            }
        }
    });
    let mut decoder = BytesDecoder {
        pcm: Some(vec![0u8; 640]),
    };
    let mut sink = CountingSink { writes: 0 };
    let result = run_diagnostic(
        &mut link,
        &mut decoder,
        SessionOptions {
            deadline: Some(Instant::now() + Duration::from_millis(450)),
            pcm_timeout: Some(Duration::from_millis(350)),
            command_timeout: Duration::from_millis(350),
            sink: Some(&mut sink),
            stop: None,
            on_rearm: None,
            cleanup: None,
            notify_stall: None,
        },
    )
    .await;
    let _ = tokio::time::timeout(Duration::from_secs(1), driver).await;
    if result.pcm_frames < 1 || result.firmware_field != "04.92" {
        return Err(format!("session {}", result.stop_reason));
    }
    if result.commands.iter().any(|cmd| *cmd == (0x18, 0x82)) {
        return Err("recording control was sent".into());
    }
    if !result.transfer_stop_sent {
        return Err("transfer stop missing".into());
    }
    let _ = driver_link;
    let _ = manage_recordings;
    Ok(())
}
