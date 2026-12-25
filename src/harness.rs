//! In-memory link used by offline tests. It does not open Bluetooth.

use crate::protocol::checksum;
use crate::session::{Link, LinkClosed};
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

pub fn rx_frame(cmd_type: u8, cmd_id: u8, payload: &[u8], status: u8) -> Vec<u8> {
    let body_len = 10 + payload.len();
    let mut out = vec![0x09, 0xff, 0x00, 0x00, status, cmd_type, cmd_id];
    out.push((body_len & 0xFF) as u8);
    out.push(((body_len >> 8) & 0xFF) as u8);
    out.extend_from_slice(payload);
    let sum = checksum(&out);
    out.push(sum);
    out
}

pub struct MemoryLink {
    pub writes: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    pub tx: mpsc::UnboundedSender<Option<Vec<u8>>>,
    pub rx: mpsc::UnboundedReceiver<Option<Vec<u8>>>,
    pub closed: Arc<AtomicBool>,
    pub overflow: Arc<AtomicBool>,
    pub lost: Arc<AtomicBool>,
    pub disconnects: Arc<std::sync::Mutex<u32>>,
}

impl MemoryLink {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            writes: Arc::new(std::sync::Mutex::new(Vec::new())),
            tx,
            rx,
            closed: Arc::new(AtomicBool::new(false)),
            overflow: Arc::new(AtomicBool::new(false)),
            lost: Arc::new(AtomicBool::new(false)),
            disconnects: Arc::new(std::sync::Mutex::new(0)),
        }
    }

    pub fn push(&self, data: Vec<u8>) {
        let _ = self.tx.send(Some(data));
    }

    pub fn writes(&self) -> Vec<Vec<u8>> {
        self.writes.lock().unwrap().clone()
    }

    pub fn disconnects(&self) -> u32 {
        *self.disconnects.lock().unwrap()
    }

    pub fn mark_lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
        let _ = self.tx.send(None);
    }
}

impl Default for MemoryLink {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Link for MemoryLink {
    async fn write(&mut self, frame: &[u8]) -> Result<(), LinkClosed> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(LinkClosed);
        }
        self.writes.lock().unwrap().push(frame.to_vec());
        Ok(())
    }

    async fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkClosed> {
        if self.lost.load(Ordering::SeqCst) {
            return Err(LinkClosed);
        }
        match tokio::time::timeout(timeout, self.rx.recv()).await {
            Ok(Some(Some(data))) => Ok(Some(data)),
            Ok(Some(None)) | Ok(None) => Err(LinkClosed),
            Err(_) => Ok(None),
        }
    }

    fn overflow(&self) -> bool {
        self.overflow.load(Ordering::SeqCst)
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn link_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst) || self.closed.load(Ordering::SeqCst)
    }

    async fn disconnect(&mut self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        *self.disconnects.lock().unwrap() += 1;
        let _ = self.tx.send(None);
    }
}

pub struct LinkHandle {
    pub writes: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    pub tx: mpsc::UnboundedSender<Option<Vec<u8>>>,
    pub closed: Arc<AtomicBool>,
    pub lost: Arc<AtomicBool>,
    pub disconnects: Arc<std::sync::Mutex<u32>>,
}

impl MemoryLink {
    pub fn handle(&self) -> LinkHandle {
        LinkHandle {
            writes: self.writes.clone(),
            tx: self.tx.clone(),
            closed: self.closed.clone(),
            lost: self.lost.clone(),
            disconnects: self.disconnects.clone(),
        }
    }
}
