//! GUI module
#![allow(unused_imports)]

pub mod app;
pub mod clipboard;
pub mod clipboard_monitor;
pub mod components;
pub mod icon;
pub mod icons;
pub mod player;
pub mod theme;
pub mod thumbnail;
pub mod views;

// Re-export for convenience
pub use app::DownloadProgressData;
pub use app::Message;
pub use app::RustloaderApp;
pub use app::View;
