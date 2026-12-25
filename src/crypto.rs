//! In-memory P-256 ECDH, HKDF-SHA256, and AES-CTR for one session.

use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use aes::{Aes128, Aes192, Aes256};
use hkdf::Hkdf;
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::{EncodedPoint, PublicKey};
use rand_core::OsRng;
use sha2::Sha256;

pub const FILE_MAGIC: &[u8] = b"soundcored3200";
const HKDF_SALT: [u8; 3] = [1, 2, 3];
const HKDF_INFO: [u8; 3] = [1, 2, 3];

pub fn derive_session_key(shared: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(&HKDF_SALT), shared);
    let mut out = [0u8; 32];
    hk.expand(&HKDF_INFO, &mut out)
        .expect("32-byte HKDF output is valid");
    out
}

fn aes_encrypt_block(key: &[u8], block: &mut [u8; 16]) -> Option<()> {
    let mut data = GenericArray::clone_from_slice(block);
    match key.len() {
        16 => Aes128::new_from_slice(key).ok()?.encrypt_block(&mut data),
        24 => Aes192::new_from_slice(key).ok()?.encrypt_block(&mut data),
        32 => Aes256::new_from_slice(key).ok()?.encrypt_block(&mut data),
        _ => return None,
    }
    block.copy_from_slice(&data);
    Some(())
}

/// AES-CTR with a 16-byte big-endian counter, matching the Python session.
pub fn aes_ctr(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if ![16, 24, 32].contains(&key.len()) || iv.len() != 16 {
        return None;
    }
    let mut counter = [0u8; 16];
    counter.copy_from_slice(iv);
    let mut out = vec![0u8; data.len()];
    let mut offset = 0;
    while offset < data.len() {
        let mut stream = counter;
        aes_encrypt_block(key, &mut stream)?;
        let take = (data.len() - offset).min(16);
        for index in 0..take {
            out[offset + index] = data[offset + index] ^ stream[index];
        }
        offset += take;
        for byte in counter.iter_mut().rev() {
            let (next, carry) = byte.overflowing_add(1);
            *byte = next;
            if !carry {
                break;
            }
        }
    }
    Some(out)
}

fn wipe(buf: &mut Option<Vec<u8>>) {
    if let Some(bytes) = buf {
        bytes.fill(0);
    }
    *buf = None;
}

pub struct SessionCrypto {
    secret: Option<EphemeralSecret>,
    session: Option<Vec<u8>>,
    file_key: Option<Vec<u8>>,
    nonce12: Option<[u8; 12]>,
}

impl SessionCrypto {
    pub fn new() -> Self {
        Self {
            secret: Some(EphemeralSecret::random(&mut OsRng)),
            session: None,
            file_key: None,
            nonce12: None,
        }
    }

    pub fn public_uncompressed(&self) -> Vec<u8> {
        let secret = self.secret.as_ref().expect("session key still present");
        secret
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec()
    }

    pub fn complete(&mut self, device_public: &[u8], device_shared: &[u8]) -> bool {
        if device_public.len() != 65 || device_public[0] != 0x04 || device_shared.len() != 32 {
            return false;
        }
        let Some(secret) = self.secret.as_ref() else {
            return false;
        };
        let point = EncodedPoint::from_bytes(device_public).ok();
        let Some(point) = point else {
            return false;
        };
        let peer = PublicKey::from_encoded_point(&point);
        if peer.is_none().into() {
            return false;
        }
        let peer = peer.unwrap();
        let shared = secret.diffie_hellman(&peer);
        let shared_bytes = shared.raw_secret_bytes();
        if shared_bytes.len() != 32 {
            return false;
        }
        if !constant_eq(shared_bytes.as_slice(), device_shared) {
            return false;
        }
        self.session = Some(derive_session_key(shared_bytes.as_slice()).to_vec());
        true
    }

    pub fn install_file_key(&mut self, encrypted: &[u8], session_nonce: &[u8], nonce: &[u8]) -> bool {
        let Some(session) = self.session.as_ref() else {
            return false;
        };
        if session_nonce.len() != 16 || nonce.len() < 12 {
            return false;
        }
        let Some(plain) = aes_ctr(session, session_nonce, encrypted) else {
            return false;
        };
        let mut plain = plain;
        let ok = plain.len() >= 46 && plain.starts_with(FILE_MAGIC);
        if ok {
            self.file_key = Some(plain[14..46].to_vec());
            let mut nonce12 = [0u8; 12];
            nonce12.copy_from_slice(&nonce[..12]);
            self.nonce12 = Some(nonce12);
        }
        plain.fill(0);
        ok
    }

    pub fn decrypt_chunk(&self, sequence: u32, data: &[u8]) -> Option<Vec<u8>> {
        let file_key = self.file_key.as_ref()?;
        let nonce12 = self.nonce12?;
        if data.len() != 160 {
            return None;
        }
        let counter = sequence.wrapping_mul(10);
        let mut iv = [0u8; 16];
        iv[..12].copy_from_slice(&nonce12);
        iv[12..].copy_from_slice(&counter.to_be_bytes());
        aes_ctr(file_key, &iv, data)
    }

    pub fn wipe(&mut self) {
        wipe(&mut self.session);
        wipe(&mut self.file_key);
        self.nonce12 = None;
        self.secret = None;
    }
}

impl Default for SessionCrypto {
    fn default() -> Self {
        Self::new()
    }
}

fn constant_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right.iter())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}
