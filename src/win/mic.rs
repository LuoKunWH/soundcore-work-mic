//! Read and switch the Windows default recording device.

#![cfg(windows)]

use crate::mic::{Endpoint, Mics};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::core::Interface;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn device_id(device: &IMMDevice) -> String {
    unsafe {
        match device.GetId() {
            Ok(id) => {
                let text = id.to_string().unwrap_or_default();
                CoTaskMemFree(Some(id.0 as *const _));
                text
            }
            Err(_) => String::new(),
        }
    }
}

fn friendly_name(device: &IMMDevice) -> String {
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

pub fn read() -> Option<Mics> {
    let _com = ComGuard::new();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let default_id = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()
            .map(|device| device_id(&device))
            .unwrap_or_default();
        let collection = enumerator
            .EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)
            .ok()?;
        let count = collection.GetCount().ok()?;
        let mut endpoints = Vec::new();
        for index in 0..count {
            let Ok(device) = collection.Item(index) else {
                continue;
            };
            let id = device_id(&device);
            if id.is_empty() {
                continue;
            }
            endpoints.push(Endpoint {
                id,
                name: friendly_name(&device),
            });
        }
        Some(Mics {
            default_id,
            endpoints,
        })
    }
}

pub fn default_recording_name() -> String {
    read()
        .map(|mics| mics.default_name())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "读不到当前默认录音设备".into())
}

pub fn set_default(endpoint_id: &str) -> bool {
    let _com = ComGuard::new();
    unsafe {
        let policy: windows::core::IUnknown =
            match CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) {
                Ok(value) => value,
                Err(_) => return false,
            };
        let mut raw = std::ptr::null_mut();
        if policy.query(&IID_IPOLICY_CONFIG, &mut raw).is_err() || raw.is_null() {
            return false;
        }
        let wide: Vec<u16> = endpoint_id.encode_utf16().chain(std::iter::once(0)).collect();
        let vtable = *(raw as *const *const usize);
        let set_default: extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> windows::core::HRESULT =
            std::mem::transmute(*vtable.add(13));
        let mut ok = true;
        for role in [eConsole.0, eMultimedia.0, eCommunications.0] {
            if set_default(raw, PCWSTR(wide.as_ptr()), role).is_err() {
                ok = false;
            }
        }
        let release: extern "system" fn(*mut core::ffi::c_void) -> u32 =
            std::mem::transmute(*vtable.add(2));
        release(raw);
        ok
    }
}
