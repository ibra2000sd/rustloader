//! Rustloader library

pub mod app;
pub mod backend;
pub mod bridge;
pub mod cli;
pub mod database;
pub mod downloader;
pub mod extractor;
pub mod gui;
pub mod queue;
pub mod search;
pub mod stream;
pub mod torrent;
pub mod utils;

// Re-export main types for easier use
pub use downloader::{DownloadConfig, DownloadEngine, DownloadProgress, DownloadStatus};
pub use extractor::{Format, HybridExtractor, VideoInfo, YtDlpExtractor};
pub use gui::{Message, RustloaderApp, View};
pub use queue::{DownloadTask, QueueManager, TaskStatus};
pub use utils::{AppSettings, RustloaderError};
