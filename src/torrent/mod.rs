//! BitTorrent downloads: magnet links and `.torrent` files, on librqbit.
//!
//! The queue stays the owner of task state (I-4): this module turns one
//! queue task into one torrent in the engine's session and reports it through
//! the same progress contract as every other download (I-3). librqbit is
//! named only inside this module, so a change of its API costs one folder.

pub mod engine;
pub mod input;
pub mod library;
mod placed;
pub mod preview;

pub use engine::{
    Checked, Downloaded, EngineConfig, FileReader, Seeding, TorrentEngine, TorrentSpec,
};
pub use input::{
    fetch_torrent_file, parse_magnet, read_torrent_file, MagnetLink, MAX_TORRENT_FILE_BYTES,
};
pub use preview::{PreviewFile, RawFile, TorrentPreview};

/// When finished torrents are shared with other peers, and how fast.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct SeedingRules {
    /// Share a torrent as soon as its download finishes.
    #[serde(default)]
    pub after_download: bool,
    /// Stop sharing a torrent once it has uploaded this many times the size
    /// of what it downloaded. `None`: until it is stopped by hand.
    #[serde(default)]
    pub ratio: Option<f32>,
    /// All uploads together, in bytes per second. `None`: no limit.
    #[serde(default)]
    pub upload_limit: Option<u32>,
}

/// What a torrent is doing while its queue task is Downloading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorrentPhase {
    /// Asking peers for the file list of a magnet link.
    ResolvingMetadata,
    /// Hashing what is on disk, at a start, a resume or a recheck.
    Verifying,
    /// Connected to nobody who has the missing pieces.
    WaitingForPeers,
    Downloading,
}

/// The part of a torrent's progress other downloads don't have.
#[derive(Debug, Clone, PartialEq)]
pub struct TorrentProgress {
    pub phase: TorrentPhase,
    /// Peers connected now.
    pub peers: u32,
    /// Peers heard of, connected or not.
    pub known_peers: u32,
    /// Bytes per second.
    pub upload_speed: f64,
    pub uploaded_bytes: u64,
    /// Verified bytes of each file, by its place in the torrent.
    pub file_bytes: Vec<u64>,
}

/// Why a torrent can't be added or downloaded, in words a person can act on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TorrentError {
    #[error("This isn't a magnet link Rustloader can read: {0}")]
    BadMagnet(String),
    #[error("This torrent is BitTorrent v2 only. Rustloader downloads v1 and hybrid torrents")]
    V2Only,
    #[error("This torrent file can't be read: {0}")]
    BadTorrentFile(String),
    #[error("This torrent file is {0} bytes; Rustloader reads torrent files up to {MAX_TORRENT_FILE_BYTES} bytes")]
    TorrentFileTooLarge(u64),
    #[error("This torrent names a file Rustloader won't write: {0}")]
    UnsafePath(String),
    #[error("This torrent lists {0} files; Rustloader accepts up to {max}", max = preview::MAX_FILES)]
    TooManyFiles(usize),
    #[error(
        "No peer sent this torrent's file list within {0} seconds. It may have no seeders \
         right now: try again later, or add its .torrent file instead"
    )]
    NoMetadata(u64),
    #[error("This torrent's file list is no longer stored. Add the torrent again")]
    MetadataGone,
    #[error("This torrent is already in the queue")]
    AlreadyActive,
    #[error("Pick at least one file of this torrent")]
    NothingSelected,
    #[error("This torrent isn't downloading right now. Start or resume it first")]
    NotRunning,
    #[error("That file isn't one of the files chosen for download")]
    NotSelected,
    #[error(
        "The torrents in the queue already hold {open} files open, and this one has {wanted} \
         more. Let one finish, or remove one, then start this torrent again"
    )]
    TooManyOpenFiles { open: usize, wanted: usize },
    #[error(
        "Its files are no longer as they were downloaded, so they are not shared. \
         Recheck shows which"
    )]
    Changed,
    #[error("{0}")]
    Disk(String),
    #[error("The torrent engine stopped this download: {0}")]
    Engine(String),
}
