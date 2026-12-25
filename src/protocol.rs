//! D3200 frame layout. Only the six allowed transmit commands are built.

use thiserror::Error;

pub const TX_MAGIC: [u8; 5] = [0x08, 0xee, 0x00, 0x00, 0x00];
pub const RX_MAGIC: [u8; 4] = [0x09, 0xff, 0x00, 0x00];
pub const MAX_FRAME: usize = 2048;
pub const MAX_LIST_PAGES: u16 = 100;
pub const LIST_PAGE_SIZE: usize = 10;
pub const SLICE_WIRE_BYTES: usize = 166;
pub const LIVE_TRANSFER_SIZE: u32 = 0xFFFF_FFFF;

pub const ALLOWED_TX: [(u8, u8); 6] = [
    (0x01, 0x01),
    (0x2E, 0x01),
    (0x1A, 0x07),
    (0x1A, 0x11),
    (0x1B, 0x0E),
    (0x1A, 0x10),
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("{0}")]
pub struct ProtocolError(pub &'static str);

pub fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |acc, byte| acc.wrapping_add(*byte))
}

fn allowed(cmd_type: u8, cmd_id: u8) -> bool {
    ALLOWED_TX.contains(&(cmd_type, cmd_id))
}

fn validate_tx(cmd_type: u8, cmd_id: u8, payload: &[u8]) -> Result<(), ProtocolError> {
    if !allowed(cmd_type, cmd_id) {
        return Err(ProtocolError("command is not allowed"));
    }
    match (cmd_type, cmd_id) {
        (0x01, 0x01) => {
            if !payload.is_empty() {
                return Err(ProtocolError("device info payload must be empty"));
            }
        }
        (0x2E, 0x01) => {
            if payload.len() != 65 || payload[0] != 0x04 {
                return Err(ProtocolError(
                    "handshake public key must be 65 uncompressed bytes",
                ));
            }
        }
        (0x1A, 0x07) => {
            if payload.len() != 9 || (payload[8] != 0 && payload[8] != 1) {
                return Err(ProtocolError(
                    "transfer requires a 9-byte payload and flag 0 or 1",
                ));
            }
            let offset = u32::from_le_bytes(payload[0..4].try_into().unwrap());
            let file_id = u32::from_le_bytes(payload[4..8].try_into().unwrap());
            if offset != 0 || file_id == 0 {
                return Err(ProtocolError(
                    "transfer offset must be 0 and file id nonzero",
                ));
            }
        }
        (0x1A, 0x11) => {
            if payload != [0x00] {
                return Err(ProtocolError("transfer stop payload must be 0x00"));
            }
        }
        (0x1B, 0x0E) => {
            if payload.len() != 2 || u16::from_le_bytes(payload.try_into().unwrap()) >= MAX_LIST_PAGES
            {
                return Err(ProtocolError(
                    "list request takes one page number below the page cap",
                ));
            }
        }
        (0x1A, 0x10) => {
            if payload.len() != 4 || u32::from_le_bytes(payload.try_into().unwrap()) == 0 {
                return Err(ProtocolError("delete takes exactly one nonzero file id"));
            }
        }
        _ => return Err(ProtocolError("command is not allowed")),
    }
    Ok(())
}

pub fn encode(cmd_type: u8, cmd_id: u8, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    validate_tx(cmd_type, cmd_id, payload)?;
    let body_len = 10 + payload.len();
    let mut out = Vec::with_capacity(body_len);
    out.extend_from_slice(&TX_MAGIC);
    out.push(cmd_type);
    out.push(cmd_id);
    out.push((body_len & 0xFF) as u8);
    out.push(((body_len >> 8) & 0xFF) as u8);
    out.extend_from_slice(payload);
    let sum = checksum(&out);
    out.push(sum);
    Ok(out)
}

pub fn device_info_request() -> Vec<u8> {
    encode(0x01, 0x01, &[]).expect("device info is allowed")
}

pub fn handshake_request(public_key: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    encode(0x2E, 0x01, public_key)
}

pub fn realtime_request(file_id: u32) -> Result<Vec<u8>, ProtocolError> {
    let mut payload = [0u8; 9];
    payload[4..8].copy_from_slice(&file_id.to_le_bytes());
    payload[8] = 1;
    encode(0x1A, 0x07, &payload)
}

pub fn historical_request(file_id: u32) -> Result<Vec<u8>, ProtocolError> {
    let mut payload = [0u8; 9];
    payload[4..8].copy_from_slice(&file_id.to_le_bytes());
    encode(0x1A, 0x07, &payload)
}

pub fn transfer_stop_request() -> Vec<u8> {
    encode(0x1A, 0x11, &[0x00]).expect("stop is allowed")
}

pub fn list_request(page: u16) -> Result<Vec<u8>, ProtocolError> {
    encode(0x1B, 0x0E, &page.to_le_bytes())
}

pub fn delete_request(file_id: u32) -> Result<Vec<u8>, ProtocolError> {
    encode(0x1A, 0x10, &file_id.to_le_bytes())
}

pub fn assert_tx_frame(frame: &[u8]) -> Result<(), ProtocolError> {
    if frame.len() < 10 || frame[..5] != TX_MAGIC {
        return Err(ProtocolError("not a diagnostic transmit frame"));
    }
    if checksum(&frame[..frame.len() - 1]) != frame[frame.len() - 1] {
        return Err(ProtocolError("transmit checksum mismatch"));
    }
    validate_tx(frame[5], frame[6], &frame[9..frame.len() - 1])
}

#[derive(Debug, Clone)]
pub struct Packet {
    pub raw: Vec<u8>,
    pub status: u8,
    pub cmd_type: u8,
    pub cmd_id: u8,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn rejected(&self) -> bool {
        self.payload == [0xff]
    }

    pub fn success(&self) -> bool {
        !self.rejected() && (self.status & 0x0F) == 1
    }

    pub fn from_frame(frame: &[u8]) -> Self {
        let payload = if frame.len() > 10 {
            frame[9..frame.len() - 1].to_vec()
        } else {
            Vec::new()
        };
        Self {
            raw: frame.to_vec(),
            status: frame[4],
            cmd_type: frame[5],
            cmd_id: frame[6],
            payload,
        }
    }
}

pub fn drain_packets(buf: &mut Vec<u8>) -> Vec<Packet> {
    let mut out = Vec::new();
    loop {
        let start = buf.windows(4).position(|window| window == RX_MAGIC);
        let Some(start) = start else {
            if buf.len() > 3 {
                let keep = buf.split_off(buf.len() - 3);
                *buf = keep;
            }
            return out;
        };
        if start > 0 {
            buf.drain(..start);
        }
        if buf.len() < 10 {
            return out;
        }
        let total = buf[7] as usize | ((buf[8] as usize) << 8);
        if total < 10 || total > MAX_FRAME {
            buf.remove(0);
            continue;
        }
        if buf.len() < total {
            return out;
        }
        let frame: Vec<u8> = buf.drain(..total).collect();
        if checksum(&frame[..frame.len() - 1]) == frame[frame.len() - 1] {
            out.push(Packet::from_frame(&frame));
        }
    }
}

fn battery_percent(raw: u8) -> Option<u8> {
    if raw <= 9 {
        Some((raw + 1) * 10)
    } else if (10..=100).contains(&raw) {
        Some(raw)
    } else {
        None
    }
}

fn field5(data: &[u8]) -> String {
    if data.len() != 5 {
        return String::new();
    }
    if data.iter().all(|byte| (32..127).contains(byte)) {
        String::from_utf8_lossy(data)
            .trim_end_matches('\0')
            .trim()
            .to_string()
    } else {
        data.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub firmware_field: String,
    pub recording_byte: Option<u8>,
    pub mic_battery_percent: Option<u8>,
    pub case_battery_percent: Option<u8>,
}

pub fn parse_device_info(payload: &[u8]) -> Option<DeviceInfo> {
    if payload.len() < 8 {
        return None;
    }
    Some(DeviceInfo {
        firmware_field: field5(&payload[3..8]),
        recording_byte: payload.get(50).copied(),
        mic_battery_percent: battery_percent(payload[1]),
        case_battery_percent: payload.get(38).copied().and_then(battery_percent),
    })
}

pub fn parse_handshake(payload: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if payload.len() < 97 || payload[0] != 0x04 {
        return None;
    }
    Some((payload[0..65].to_vec(), payload[65..97].to_vec()))
}

#[derive(Debug, Clone)]
pub struct FileHead {
    pub file_id: u32,
    pub file_size: u32,
    pub nonce: Vec<u8>,
    pub encrypted_file_key: Vec<u8>,
    pub session_nonce: Vec<u8>,
    pub error_code: u8,
}

pub fn parse_file_head(payload: &[u8]) -> Option<FileHead> {
    if payload.len() < 87 {
        return None;
    }
    Some(FileHead {
        file_id: u32::from_le_bytes(payload[0..4].try_into().unwrap()),
        file_size: u32::from_le_bytes(payload[4..8].try_into().unwrap()),
        nonce: payload[8..24].to_vec(),
        encrypted_file_key: payload[24..70].to_vec(),
        session_nonce: payload[70..86].to_vec(),
        error_code: payload[86],
    })
}

pub fn parse_active_file_id(payload: &[u8]) -> Option<u32> {
    if payload.len() < 4 {
        return None;
    }
    let file_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
    if file_id == 0 {
        None
    } else {
        Some(file_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recording {
    pub file_id: u32,
    pub duration_ms: u32,
}

#[derive(Debug, Clone)]
pub struct RecordingPage {
    pub recordings: Vec<Recording>,
    pub open_id: u32,
}

pub fn parse_recording_page(payload: &[u8]) -> Option<RecordingPage> {
    if payload.is_empty() {
        return Some(RecordingPage {
            recordings: Vec::new(),
            open_id: 0,
        });
    }
    if payload.len() < 10 {
        return None;
    }
    let count = u16::from_le_bytes(payload[0..2].try_into().unwrap()) as usize;
    let trailer = 2 + count * 12;
    if count > LIST_PAGE_SIZE * 2 || payload.len() < trailer + 8 {
        return None;
    }
    let mut items = Vec::new();
    let mut index = 2;
    while index < trailer {
        let file_id = u32::from_le_bytes(payload[index..index + 4].try_into().unwrap());
        let duration = u32::from_le_bytes(payload[index + 8..index + 12].try_into().unwrap());
        if file_id != 0 {
            items.push(Recording {
                file_id,
                duration_ms: duration,
            });
        }
        index += 12;
    }
    let open_id = u32::from_le_bytes(payload[trailer..trailer + 4].try_into().unwrap());
    Some(RecordingPage {
        recordings: items,
        open_id,
    })
}

pub fn parse_slices(frame: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    if frame.is_empty() {
        return out;
    }
    let limit = frame.len() - 1;
    let mut index = 9;
    while limit.saturating_sub(index) >= 165 {
        let seq = u32::from_le_bytes(frame[index..index + 4].try_into().unwrap());
        index += 5;
        let data = frame[index..index + 160].to_vec();
        index += 160;
        if index < limit {
            index += 1;
        }
        out.push((seq, data));
    }
    out
}

pub fn command_name(cmd: (u8, u8)) -> &'static str {
    match cmd {
        (0x01, 0x01) => "device_info",
        (0x2E, 0x01) => "handshake",
        (0x1A, 0x07) => "realtime_active",
        (0x1A, 0x11) => "transfer_stop",
        (0x1B, 0x0E) => "list",
        (0x1A, 0x10) => "delete",
        _ => "blocked",
    }
}
