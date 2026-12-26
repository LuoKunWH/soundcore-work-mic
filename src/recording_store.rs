//! Which recordings on the bean were made while it served as a microphone.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE_NAME: &str = "tray-settings.json";
const MAX_IDS: usize = 500;

pub struct RecordingStore {
    path: PathBuf,
    auto_delete: Mutex<bool>,
    ids: Mutex<Vec<u32>>,
    log: Box<dyn Fn(&str) + Send + Sync>,
}

impl RecordingStore {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self::with_log(path, |_| {})
    }

    pub fn with_log(path: impl AsRef<Path>, log: impl Fn(&str) + Send + Sync + 'static) -> Self {
        let store = Self {
            path: path.as_ref().to_path_buf(),
            auto_delete: Mutex::new(true),
            ids: Mutex::new(Vec::new()),
            log: Box::new(log),
        };
        store.load();
        store
    }

    fn load(&self) {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(data) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        let Some(object) = data.as_object() else {
            return;
        };
        if let Some(flag) = object.get("auto_delete") {
            *self.auto_delete.lock().unwrap() = flag != &Value::Bool(false);
        }
        if let Some(Value::Array(ids)) = object.get("mic_files") {
            let mut kept = Vec::new();
            for item in ids {
                if let Some(value) = item.as_u64() {
                    if value > 0 && value < (1u64 << 32) {
                        kept.push(value as u32);
                    }
                }
            }
            if kept.len() > MAX_IDS {
                kept = kept.split_off(kept.len() - MAX_IDS);
            }
            *self.ids.lock().unwrap() = kept;
        }
    }

    fn save(&self) {
        let data = serde_json::json!({
            "auto_delete": *self.auto_delete.lock().unwrap(),
            "mic_files": *self.ids.lock().unwrap(),
        });
        let _ = fs::write(&self.path, data.to_string());
    }

    pub fn reload(&self) {
        self.load();
    }

    pub fn enabled(&self) -> bool {
        self.load();
        *self.auto_delete.lock().unwrap()
    }

    pub fn set_enabled(&self, value: bool) {
        self.load();
        *self.auto_delete.lock().unwrap() = value;
        self.save();
    }

    pub fn pending(&self) -> Vec<u32> {
        self.ids.lock().unwrap().clone()
    }

    pub fn streamed(&self, file_id: u32) {
        let mut ids = self.ids.lock().unwrap();
        if ids.contains(&file_id) {
            return;
        }
        ids.push(file_id);
        if ids.len() > MAX_IDS {
            let extra = ids.len() - MAX_IDS;
            ids.drain(..extra);
        }
        let count = ids.len();
        drop(ids);
        self.save();
        (self.log)(&format!("mic recording noted, waiting to delete={count}"));
    }

    pub fn gone(&self, file_ids: &[u32]) {
        let mut ids = self.ids.lock().unwrap();
        let before = ids.len();
        ids.retain(|item| !file_ids.contains(item));
        let removed = before - ids.len();
        let still = ids.len();
        drop(ids);
        if removed > 0 {
            self.save();
            (self.log)(&format!(
                "mic recordings deleted from the bean={removed} still waiting={still}"
            ));
        }
    }

    pub fn forget_missing(&self, present: &[u32]) {
        let mut ids = self.ids.lock().unwrap();
        let kept: Vec<u32> = ids
            .iter()
            .copied()
            .filter(|item| present.contains(item))
            .collect();
        if kept != *ids {
            *ids = kept;
            drop(ids);
            self.save();
        }
    }
}
