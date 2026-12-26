#![cfg(windows)]

pub mod audio;
pub mod ble;
pub mod bridge_worker;
pub mod glass;
pub mod host;
pub mod ipc;
pub mod live;
pub mod mic;
pub mod tray;
pub mod ui;

use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::Media::Audio::IMMDevice;
use windows::Win32::System::Com::STGM_READ;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

pub fn mic_name(device: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return String::new();
        };
        let store: IPropertyStore = store;
        let key = PROPERTYKEY {
            fmtid: DEVPKEY_Device_FriendlyName.fmtid,
            pid: DEVPKEY_Device_FriendlyName.pid,
        };
        match store.GetValue(&key) {
            Ok(value) => value.to_string(),
            Err(_) => String::new(),
        }
    }
}
