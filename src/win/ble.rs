//! Windows BLE link for the D3200. Addresses are never written to logs.

#![cfg(windows)]

use crate::live::{is_d3200_uuid, D3200_SERVICE, NOTIFY_CHAR, SCAN_SECONDS, WRITE_CHAR};
use crate::protocol::assert_tx_frame;
use crate::session::{Link, LinkClosed};
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use windows::core::{GUID, RuntimeType};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattDeviceService, GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Foundation::{
    AsyncOperationCompletedHandler, AsyncStatus, EventRegistrationToken, IAsyncOperation,
    TypedEventHandler,
};
use windows::Storage::Streams::{DataReader, DataWriter};

const SCAN_GRACE_AFTER_HIT: Duration = Duration::from_millis(800);
const CONNECT_OP_TIMEOUT: Duration = Duration::from_secs(12);
const WRITE_OP_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_CCCD_TIMEOUT: Duration = Duration::from_secs(2);

pub struct BleLink {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    write_char: GattCharacteristic,
    notify_char: GattCharacteristic,
    value_token: Mutex<Option<EventRegistrationToken>>,
    conn_token: Mutex<Option<EventRegistrationToken>>,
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

async fn await_winrt<T>(op: IAsyncOperation<T>, timeout: Duration) -> Result<T, String>
where
    T: RuntimeType + 'static,
{
    let (tx, rx) = oneshot::channel::<AsyncStatus>();
    let tx = Mutex::new(Some(tx));
    op.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, status| {
        if let Some(sender) = tx.lock().unwrap().take() {
            let _ = sender.send(status);
        }
        Ok(())
    }))
    .map_err(|err| err.to_string())?;

    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(AsyncStatus::Completed)) => op.GetResults().map_err(|err| err.to_string()),
        Ok(Ok(status)) => Err(format!("winrt async status {status:?}")),
        Ok(Err(_)) => Err("winrt async channel closed".into()),
        Err(_) => {
            let _ = op.Cancel();
            Err("bluetooth operation timed out".into())
        }
    }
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
    let first_hit: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let found_cb = found.clone();
    let hit_cb = first_hit.clone();
    let token = watcher
        .Received(&TypedEventHandler::new(
            move |_, args: &Option<BluetoothLEAdvertisementReceivedEventArgs>| {
                if let Some(args) = args {
                    if uuid_hit(args) {
                        if let (Ok(rssi), Ok(address)) =
                            (args.RawSignalStrengthInDBm(), args.BluetoothAddress())
                        {
                            found_cb.lock().unwrap().push((rssi, address));
                            let mut guard = hit_cb.lock().unwrap();
                            if guard.is_none() {
                                *guard = Some(Instant::now());
                            }
                        }
                    }
                }
                Ok(())
            },
        ))
        .map_err(|err| err.to_string())?;
    watcher.Start().map_err(|err| err.to_string())?;

    let end = Instant::now() + Duration::from_secs_f64(SCAN_SECONDS);
    while Instant::now() < end {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // Stop early once we have heard the bean (keeping a short 1.2s grace window
        // to still prefer the nearest device if multiple beans are advertising).
        if let Some(t0) = *first_hit.lock().unwrap() {
            if t0.elapsed() >= SCAN_GRACE_AFTER_HIT {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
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

async fn open_d3200_service(device: &BluetoothLEDevice) -> Result<GattDeviceService, String> {
    let target = guid(D3200_SERVICE);
    // Try Cached first for instant reconnection (2-3s faster & avoids Win11 Uncached hangs);
    // fall back to Uncached if cached discovery returns empty or fails.
    for mode in [BluetoothCacheMode::Cached, BluetoothCacheMode::Uncached] {
        let Ok(op) = device.GetGattServicesForUuidWithCacheModeAsync(target, mode) else {
            continue;
        };
        let Ok(result) = await_winrt(op, CONNECT_OP_TIMEOUT).await else {
            continue;
        };
        if result.Status().ok() != Some(GattCommunicationStatus::Success) {
            continue;
        }
        if let Ok(list) = result.Services() {
            if list.Size().unwrap_or(0) > 0 {
                if let Ok(service) = list.GetAt(0) {
                    return Ok(service);
                }
            }
        }
    }
    Err("设备特征不匹配，已断开。未发送录音控制。".into())
}

async fn find_d3200_chars(
    service: &GattDeviceService,
) -> Result<(GattCharacteristic, GattCharacteristic), String> {
    for mode in [BluetoothCacheMode::Cached, BluetoothCacheMode::Uncached] {
        let Ok(op) = service.GetCharacteristicsWithCacheModeAsync(mode) else {
            continue;
        };
        let Ok(result) = await_winrt(op, CONNECT_OP_TIMEOUT).await else {
            continue;
        };
        if result.Status().ok() != Some(GattCommunicationStatus::Success) {
            continue;
        }
        let Ok(chars) = result.Characteristics() else {
            continue;
        };
        let mut write_char = None;
        let mut notify_char = None;
        for index in 0..chars.Size().unwrap_or(0) {
            let Ok(item) = chars.GetAt(index) else {
                continue;
            };
            let uuid = format!("{:?}", item.Uuid().unwrap_or(GUID::zeroed())).to_lowercase();
            if uuid.contains("00007777") {
                write_char = Some(item.clone());
            }
            if uuid.contains("00008888") {
                notify_char = Some(item);
            }
        }
        if let (Some(w), Some(n)) = (write_char, notify_char) {
            return Ok((w, n));
        }
    }
    Err("设备特征不匹配，已断开。未发送录音控制。".into())
}

pub async fn connect(address: u64) -> Result<BleLink, String> {
    let op = BluetoothLEDevice::FromBluetoothAddressAsync(address).map_err(|e| e.to_string())?;
    let device = await_winrt(op, CONNECT_OP_TIMEOUT).await?;

    let service = match open_d3200_service(&device).await {
        Ok(svc) => svc,
        Err(err) => {
            let _ = device.Close();
            return Err(err);
        }
    };

    let (write_char, notify_char) = match find_d3200_chars(&service).await {
        Ok(pair) => pair,
        Err(err) => {
            let _ = service.Close();
            let _ = device.Close();
            return Err(err);
        }
    };
    let _ = (WRITE_CHAR, NOTIFY_CHAR);

    let (tx, rx) = mpsc::unbounded_channel();
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = Arc::new(AtomicBool::new(false));
    let closed = Arc::new(AtomicBool::new(false));

    let tx_cb = tx.clone();
    let overflow_cb = overflow.clone();
    let value_token = match notify_char.ValueChanged(&TypedEventHandler::new(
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
    )) {
        Ok(tok) => tok,
        Err(err) => {
            let _ = service.Close();
            let _ = device.Close();
            return Err(err.to_string());
        }
    };

    let cccd_res = match notify_char.WriteClientCharacteristicConfigurationDescriptorAsync(
        GattClientCharacteristicConfigurationDescriptorValue::Notify,
    ) {
        Ok(op) => await_winrt(op, CONNECT_OP_TIMEOUT).await,
        Err(err) => Err(err.to_string()),
    };
    match cccd_res {
        Ok(GattCommunicationStatus::Success) => {}
        Ok(status) => {
            let _ = notify_char.RemoveValueChanged(value_token);
            let _ = service.Close();
            let _ = device.Close();
            return Err(format!(
                "连接录音豆失败（{status:?}）。请把录音豆靠近电脑并先断开手机连接后重试。"
            ));
        }
        Err(_) => {
            let _ = notify_char.RemoveValueChanged(value_token);
            let _ = service.Close();
            let _ = device.Close();
            return Err("连接录音豆超时。请把录音豆靠近电脑，先断开手机连接后再试。".into());
        }
    }

    let lost_cb = lost.clone();
    let tx_lost = tx.clone();
    let conn_token = match device.ConnectionStatusChanged(&TypedEventHandler::new(
        move |sender: &Option<BluetoothLEDevice>, _| {
            if let Some(sender) = sender {
                if sender.ConnectionStatus().ok() != Some(BluetoothConnectionStatus::Connected) {
                    lost_cb.store(true, Ordering::SeqCst);
                    let _ = tx_lost.send(None);
                }
            }
            Ok(())
        },
    )) {
        Ok(tok) => tok,
        Err(err) => {
            let _ = notify_char.RemoveValueChanged(value_token);
            let _ = service.Close();
            let _ = device.Close();
            return Err(err.to_string());
        }
    };

    Ok(BleLink {
        device,
        service,
        write_char,
        notify_char,
        value_token: Mutex::new(Some(value_token)),
        conn_token: Mutex::new(Some(conn_token)),
        write_with_response: true,
        rx,
        tx,
        closed,
        lost,
        overflow,
    })
}

impl BleLink {
    fn close_handles_sync(&self) {
        if let Some(tok) = self.value_token.lock().unwrap().take() {
            let _ = self.notify_char.RemoveValueChanged(tok);
        }
        if let Some(tok) = self.conn_token.lock().unwrap().take() {
            let _ = self.device.RemoveConnectionStatusChanged(tok);
        }
        let _ = self.tx.send(None);
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}

impl Drop for BleLink {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.close_handles_sync();
    }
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
        let op = {
            let writer = DataWriter::new().map_err(|_| LinkClosed)?;
            writer.WriteBytes(frame).map_err(|_| LinkClosed)?;
            let buffer = writer.DetachBuffer().map_err(|_| LinkClosed)?;
            let option = if self.write_with_response {
                GattWriteOption::WriteWithResponse
            } else {
                GattWriteOption::WriteWithoutResponse
            };
            self.write_char
                .WriteValueWithOptionAsync(&buffer, option)
                .map_err(|_| LinkClosed)?
        };
        let status = await_winrt(op, WRITE_OP_TIMEOUT)
            .await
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
        if let Some(tok) = self.value_token.lock().unwrap().take() {
            let _ = self.notify_char.RemoveValueChanged(tok);
        }
        if !self.lost.load(Ordering::SeqCst) {
            if let Ok(op) = self
                .notify_char
                .WriteClientCharacteristicConfigurationDescriptorAsync(
                    GattClientCharacteristicConfigurationDescriptorValue::None,
                )
            {
                let _ = await_winrt(op, CLOSE_CCCD_TIMEOUT).await;
            }
        }
        self.close_handles_sync();
    }
}
