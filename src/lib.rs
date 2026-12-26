//! soundcore Work microphone bridge, rewritten in Rust.
//! Importing this crate does not open Bluetooth or audio devices.

pub mod cable;
pub mod crypto;
pub mod harness;
pub mod layered;
pub mod live;
pub mod mic;
pub mod opus;
pub mod preview;
pub mod protocol;
pub mod recording_store;
pub mod recordings_select;
#[cfg(feature = "offline-render")]
pub mod render;
pub mod selftest;
pub mod session;
pub mod text_wrap;
pub mod tray_instance;
pub mod tray_model;
pub mod version;

#[cfg(windows)]
pub mod win;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LIVE_NOTIFY_STALL: f64 = 5.0;
