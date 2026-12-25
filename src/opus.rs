//! Decode one Opus packet to 16 kHz mono PCM16.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

const SAMPLE_RATE: i32 = 16000;
const CHANNELS: i32 = 1;
const MAX_SAMPLES: i32 = 1920;

#[derive(Debug)]
pub struct OpusUnavailable(pub String);

impl std::fmt::Display for OpusUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

extern "C" {
    fn opus_decoder_create(fs: i32, channels: i32, error: *mut c_int) -> *mut u8;
    fn opus_decoder_destroy(st: *mut u8);
    fn opus_decode(
        st: *mut u8,
        data: *const u8,
        len: i32,
        pcm: *mut i16,
        frame_size: i32,
        decode_fec: i32,
    ) -> i32;
    fn opus_get_version_string() -> *const c_char;
}

pub fn opus_version() -> String {
    unsafe {
        let raw = opus_get_version_string();
        if raw.is_null() {
            String::new()
        } else {
            CStr::from_ptr(raw).to_string_lossy().into_owned()
        }
    }
}

pub fn trim_opus_packet(packet: &[u8]) -> &[u8] {
    let mut end = packet.len();
    while end > 1 && packet[end - 1] == 0 {
        end -= 1;
    }
    &packet[..end]
}

pub struct OpusPcmDecoder {
    handle: *mut u8,
}

unsafe impl Send for OpusPcmDecoder {}

impl OpusPcmDecoder {
    pub fn new() -> Result<Self, OpusUnavailable> {
        let mut error = 0;
        let handle = unsafe { opus_decoder_create(SAMPLE_RATE, CHANNELS, &mut error) };
        if handle.is_null() || error != 0 {
            return Err(OpusUnavailable("opus_decoder_create failed".into()));
        }
        Ok(Self { handle })
    }

    pub fn decode_frame(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let trimmed = trim_opus_packet(packet);
        if trimmed.is_empty() {
            return None;
        }
        let mut pcm = [0i16; MAX_SAMPLES as usize];
        let count = unsafe {
            opus_decode(
                self.handle,
                trimmed.as_ptr(),
                trimmed.len() as i32,
                pcm.as_mut_ptr(),
                MAX_SAMPLES,
                0,
            )
        };
        if count <= 0 {
            return None;
        }
        let mut out = Vec::with_capacity(count as usize * 2);
        for sample in &pcm[..count as usize] {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        Some(out)
    }
}

impl Drop for OpusPcmDecoder {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { opus_decoder_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

pub trait FrameDecoder: Send {
    fn decode_frame(&mut self, packet: &[u8]) -> Option<Vec<u8>>;
}

impl FrameDecoder for OpusPcmDecoder {
    fn decode_frame(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        OpusPcmDecoder::decode_frame(self, packet)
    }
}

pub struct BytesDecoder {
    pub pcm: Option<Vec<u8>>,
}

impl FrameDecoder for BytesDecoder {
    fn decode_frame(&mut self, _packet: &[u8]) -> Option<Vec<u8>> {
        self.pcm.clone()
    }
}
