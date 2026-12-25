//! Windows BLE link for the D3200. Addresses are never written to logs.

#![cfg(windows)]

use crate::live::{is_d3200_uuid, D3200_SERVICE, NOTIFY_CHAR, SCAN_SECONDS, WRITE_CHAR};
use crate::protocol::assert_tx_frame;
use crate::session::{Link, LinkClosed};
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use windows::core::GUID;
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
    GattWriteOption,
};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothLEDevice};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter};

pub struct BleLink {
    device: BluetoothLEDevice,
    write_char: GattCharacteristic,
    notify_char: GattCharacteristic,
    write_with_response: bool,
    rx: mpsc::UnboundedReceiver<Option<Vec<u8>>>,
    tx: mpsc::UnboundedSender<Option<Vec<u8>>>,
    closed: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
    overflow: Arc<AtomicBool>,
}

fn guid(text: &str) -> GUID {
    GUID::from(text)
}

fn uuid_hit(args: &BluetoothLEAdvertisementReceivedEventArgs) -> bool {
    let Ok(advertisement) = args.Advertisement() else {
        return false;
    };
    if let Ok(uuids) = advertisement.ServiceUuids() {
        for index in 0..uuids.Size().unwrap_or(0) {
            if let Ok(uuid) = uuids.GetAt(index) {
                if is_d3200_uuid(&format!("{uuid:?}")) {
                    return true;
                }
            }
        }
    }
    false
}

pub async fn scan_nearest(stop: Arc<AtomicBool>) -> Result<u64, String> {
    let watcher = BluetoothLEAdvertisementWatcher::new().map_err(|err| err.to_string())?;
    watcher
        .SetScanningMode(BluetoothLEScanningMode::Active)
        .map_err(|err| err.to_string())?;
    let found: Arc<Mutex<Vec<(i16, u64)>>> = Arc::new(Mutex::new(Vec::new()));
    let found_cb = found.clone();
    let token = watcher
        .Received(&TypedEventHandler::new(
            move |_, args: &Option<BluetoothLEAdvertisementReceivedEventArgs>| {
                if let Some(args) = args {
                    if uuid_hit(args) {
                        if let (Ok(rssi), Ok(address)) =
                            (args.RawSignalStrengthInDBm(), args.BluetoothAddress())
                        {
                            found_cb.lock().unwrap().push((rssi, address));
                        }
                    }
                }
                Ok(())
            },
        ))
        .map_err(|err| err.to_string())?;
    watcher.Start().map_err(|err| err.to_string())?;
    let end = std::time::Instant::now() + Duration::from_secs_f64(SCAN_SECONDS);
    while std::time::Instant::now() < end {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let _ = watcher.Stop();
    let _ = watcher.RemoveReceived(token);
    if stop.load(Ordering::SeqCst) {
        return Err("已取消，未连接。".into());
    }
    let mut items = found.lock().unwrap().clone();
    if items.is_empty() {
        return Err("没有找到录音豆。请把它靠近电脑，并先断开手机上的连接后再试。".into());
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(items[0].1)
}

pub async fn connect(address: u64) -> Result<BleLink, String> {
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
        .map_err(|err| err.to_string())?
        .get()
        .map_err(|err| err.to_string())?;
    let services = device
        .GetGattServicesForUuidWithCacheModeAsync(guid(D3200_SERVICE), BluetoothCacheMode::Uncached)
        .map_err(|err| err.to_string())?
        .get()
        .map_err(|err| err.to_string())?;
    if services.Status().map_err(|err| err.to_string())? != GattCommunicationStatus::Success {
        return Err("设备特征不匹配，已断开。未发送录音控制。".into());
    }
    let list = services.Services().map_err(|err| err.to_string())?;
    if list.Size().unwrap_or(0) == 0 {
        return Err("设备特征不匹配，已断开。未发送录音控制。".into());
    }
    let service = list.GetAt(0).map_err(|err| err.to_string())?;
    let chars = service
        .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)
        .map_err(|err| err.to_string())?
        .get()
        .map_err(|err| err.to_string())?;
    let chars = chars.Characteristics().map_err(|err| err.to_string())?;
    let mut write_char = None;
    let mut notify_char = None;
    let mut write_with_response = true;
    for index in 0..chars.Size().unwrap_or(0) {
        let item = chars.GetAt(index).map_err(|err| err.to_string())?;
        let uuid = format!("{:?}", item.Uuid().unwrap_or(GUID::zeroed()));
        if uuid.to_lowercase().contains("00007777") {
            write_char = Some(item.clone());
            write_with_response = true;
        }
        if uuid.to_lowercase().contains("00008888") {
            notify_char = Some(item);
        }
    }
    let _ = (WRITE_CHAR, NOTIFY_CHAR);
    let write_char = write_char.ok_or_else(|| "设备特征不匹配，已断开。未发送录音控制。".to_string())?;
    let notify_char =
        notify_char.ok_or_else(|| "设备特征不匹配，已断开。未发送录音控制。".to_string())?;
    let (tx, rx) = mpsc::unbounded_channel();
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));
    let tx_cb = tx.clone();
    let overflow_cb = overflow.clone();
    notify_char
        .ValueChanged(&TypedEventHandler::new(
            move |_,
                  args: &Option<
                windows::Devices::Bluetooth::GenericAttributeProfile::GattValueChangedEventArgs,
            >| {
                if let Some(args) = args {
                    if let Ok(buffer) = args.CharacteristicValue() {
                        if let Ok(reader) = DataReader::FromBuffer(&buffer) {
                            let len = reader.UnconsumedBufferLength().unwrap_or(0);
                            let mut data = vec![0u8; len as usize];
                            if reader.ReadBytes(&mut data).is_ok() {
                                if tx_cb.send(Some(data)).is_err() {
                                    overflow_cb.store(true, Ordering::SeqCst);
                                }
                            }
                        }
                    }
                }
                Ok(())
            },
        ))
        .map_err(|err| err.to_string())?;
    let status = notify_char
        .WriteClientCharacteristicConfigurationDescriptorAsync(
            GattClientCharacteristicConfigurationDescriptorValue::Notify,
        )
        .map_err(|err| err.to_string())?
        .get()
        .map_err(|err| err.to_string())?;
    if status != GattCommunicationStatus::Success {
        return Err("设备特征不匹配，已断开。未发送录音控制。".into());
    }
    let lost_cb = lost.clone();
    let tx_lost = tx.clone();
    device
        .ConnectionStatusChanged(&TypedEventHandler::new(
            move |sender: &Option<BluetoothLEDevice>, _| {
                if let Some(sender) = sender {
                    if sender.ConnectionStatus().ok()
                        != Some(windows::Devices::Bluetooth::BluetoothConnectionStatus::Connected)
                    {
                        lost_cb.store(true, Ordering::SeqCst);
                        let _ = tx_lost.send(None);
                    }
                }
                Ok(())
            },
        ))
        .map_err(|err| err.to_string())?;
    Ok(BleLink {
        device,
        write_char,
        notify_char,
        write_with_response,
        rx,
        tx,
        closed,
        lost,
        overflow,
    })
}

#[async_trait]
impl Link for BleLink {
    async fn write(&mut self, frame: &[u8]) -> Result<(), LinkClosed> {
        if self.closed.load(Ordering::SeqCst) || self.lost.load(Ordering::SeqCst) {
            return Err(LinkClosed);
        }
        if assert_tx_frame(frame).is_err() {
            return Err(LinkClosed);
        }
        let writer = DataWriter::new().map_err(|_| LinkClosed)?;
        writer.WriteBytes(frame).map_err(|_| LinkClosed)?;
        let buffer = writer.DetachBuffer().map_err(|_| LinkClosed)?;
        let option = if self.write_with_response {
            GattWriteOption::WriteWithResponse
        } else {
            GattWriteOption::WriteWithoutResponse
        };
        let status = self
            .write_char
            .WriteValueWithOptionAsync(&buffer, option)
            .map_err(|_| LinkClosed)?
            .get()
            .map_err(|_| LinkClosed)?;
        if status != GattCommunicationStatus::Success {
            return Err(LinkClosed);
        }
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
        let _ = self
            .notify_char
            .WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::None,
            );
        let _ = self.tx.send(None);
        let _ = self.device.Close();
    }
}

