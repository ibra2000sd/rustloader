use crate::extractor::VideoInfo;
use crate::gui::DownloadProgressData;
use crate::search::{Page, SearchQuery};
use crate::torrent::{Checked, SeedingRules, TorrentPreview};
use crate::utils::config::{OutputFormat, VideoQuality};
use std::path::PathBuf;

/// Where a torrent's description comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TorrentSource {
    Magnet(String),
    /// A `.torrent` file on this Mac.
    File(PathBuf),
    /// The web address of a `.torrent` file.
    Url(String),
}

/// What a finished torrent's row shows of its sharing and its checks.
#[derive(Debug, Clone, PartialEq)]
pub enum ShareState {
    /// Its files are being hashed: before they are shared (`sharing`), or
    /// because a check was asked for.
    Checking {
        done: u64,
        total: u64,
        sharing: bool,
    },
    /// Shared with other peers.
    Seeding {
        /// Every byte uploaded for the task, this session and before.
        uploaded: u64,
        /// The size of what it downloaded: what `uploaded` is a ratio of.
        size: u64,
        /// Bytes per second.
        speed: f64,
        peers: u32,
        /// Downloaded files that no longer match and are not shared.
        changed: Vec<String>,
    },
    /// A check that was asked for has finished.
    Checked(Checked),
    /// Not shared. `Some`: why, when it was not the user who stopped it.
    Idle(Option<String>),
}

/// Commands sent from GUI to Backend
#[derive(Debug, Clone)]
pub enum BackendCommand {
    ExtractInfo {
        /// Chosen by the sender and echoed in this check's events. A newer
        /// `ExtractInfo` ends the check before it, so an answer is matched to
        /// its request by this, never by arrival order.
        id: u64,
        url: String,
        /// Per-request cookie override: a Netscape-format cookies.txt (the
        /// browser-bridge writes one from extension-supplied cookies,
        /// F-EXT-001). `None` = the extractor's settings-derived cookies.
        /// Applied via `CookieConfig { file }` (invariant I-7).
        cookies_file: Option<std::path::PathBuf>,
    },
    StartDownload {
        // Boxed: VideoInfo is large; boxing keeps the enum variants similar in
        // size (clippy::large_enum_variant).
        video_info: Box<VideoInfo>,
        output_path: PathBuf,
        format_id: Option<String>,
        /// The user's quality choice, applied by format selection when no
        /// explicit `format_id` is given (B-GUI-003).
        quality: VideoQuality,
        /// The user's output format/container choice (B-GUI-005). `Best`
        /// keeps today's behaviour; anything else routes the download through
        /// yt-dlp for a remux or audio extraction.
        output_format: OutputFormat,
        /// Per-download "Ignore certificate errors (unsafe)" opt-in. Only the
        /// GUI checkbox sets this — bridge/extension requests never do.
        insecure_tls: bool,
    },
    /// Describe a torrent before anything is downloaded. It shares the one
    /// check slot with `ExtractInfo`: the newest of either ends the other,
    /// and `id` names the answer the same way.
    InspectTorrent {
        id: u64,
        source: TorrentSource,
    },
    /// Queue the files `selected` names of a torrent `InspectTorrent`
    /// described, for the download folder `save_to`.
    StartTorrent {
        preview: Box<TorrentPreview>,
        /// The link it was described from, if it was a magnet link.
        magnet: Option<String>,
        selected: Vec<usize>,
        save_to: PathBuf,
    },
    /// Ask for a queued torrent's files; answered by `TorrentFiles`.
    TorrentFiles(String),
    /// Choose again which files a queued torrent downloads; answered by
    /// `TorrentFiles`.
    SelectTorrentFiles {
        task_id: String,
        selected: Vec<usize>,
    },
    /// Ask for an address a player on this Mac can read one file of a
    /// downloading torrent from; answered by `WatchReady`.
    WatchTorrentFile {
        task_id: String,
        /// The file's place in the torrent.
        file: usize,
    },
    /// Ask one search source for one page of results; answered by
    /// `SearchAnswered`. Nothing is downloaded: a result is a link for
    /// `InspectTorrent` (I-20).
    Search {
        /// Chosen by the sender and echoed in the answer.
        id: u64,
        /// A `ProviderMetadata::id`.
        source: String,
        query: SearchQuery,
    },
    /// Share a finished torrent's files with other peers, from where they
    /// are in the library. Followed by `TorrentShare` events.
    SeedTorrent(String),
    /// Stop sharing a torrent. Its files and its row stay.
    StopSeeding(String),
    /// Hash a finished torrent's files again and say which still match.
    /// Nothing is written and no peer is contacted.
    RecheckTorrent(String),
    /// Remove a finished torrent's row and delete the files it downloaded.
    /// Answered by `TorrentDataDeleted`.
    RemoveTorrentAndData(String),
    /// New rules for sharing finished torrents.
    UpdateSeeding(SeedingRules),
    PauseDownload(String),
    ResumeDownload(String),
    CancelDownload(String),
    RemoveTask(String),
    ClearCompleted,
    ResumeAll,
    /// New "Max concurrent downloads" and segment counts (UI-02), for
    /// downloads that start from now on.
    UpdateLimits {
        max_concurrent: usize,
        segments: usize,
    },
    // System
    Shutdown,
}

/// Events sent from Backend to GUI
#[derive(Debug, Clone)]
pub enum BackendEvent {
    // Extraction
    /// `id` is the `ExtractInfo` this belongs to.
    ExtractionStarted {
        id: u64,
    },
    ExtractionCompleted {
        id: u64,
        result: Result<VideoInfo, String>,
    },

    /// The answer to the `InspectTorrent` that `id` names.
    TorrentInspected {
        id: u64,
        result: Result<Box<TorrentPreview>, String>,
    },
    /// A queued torrent's files, and the ones it downloads.
    TorrentFiles {
        task_id: String,
        result: Result<(Box<TorrentPreview>, Vec<usize>), String>,
    },
    /// The address asked for with `WatchTorrentFile`, or why there is none.
    WatchReady {
        task_id: String,
        result: Result<String, String>,
    },
    /// One source's answer to the `Search` that `id` names.
    SearchAnswered {
        id: u64,
        source: String,
        result: Result<Page, String>,
    },

    /// What a finished torrent's sharing or check is doing now.
    TorrentShare {
        task_id: String,
        state: ShareState,
    },
    /// The answer to `RemoveTorrentAndData`: how many files were deleted.
    /// After `Ok` the task is gone.
    TorrentDataDeleted {
        task_id: String,
        result: Result<usize, String>,
    },

    // Download Life-cycle
    DownloadStarted {
        task_id: String,
        video_info: VideoInfo,
    },
    /// Tasks recovered from the event log at startup.
    ///
    /// The Downloads view builds its rows from `DownloadStarted`, which is
    /// emitted only for downloads started in the CURRENT session — so without
    /// this, a task paused before a restart came back into the queue with no
    /// row to represent it: invisible, and impossible to resume or cancel.
    TasksRestored {
        tasks: Vec<RestoredTask>,
    },
    DownloadProgress {
        task_id: String,
        data: DownloadProgressData,
    },
    DownloadCompleted {
        task_id: String,
        /// Final on-disk path after organization, so the GUI's Open File /
        /// Show in Folder actions point at the real file.
        file_path: Option<String>,
        /// What is on disk: the file, or everything in a torrent's folder.
        file_size: Option<u64>,
    },
    DownloadFailed {
        task_id: String,
        error: String,
    },

    // Task Status Updates (for Pause/Resume/Cancel confirmation)
    TaskStatusUpdated {
        task_id: String,
        status: String, // "Paused", "Cancelled", "Queued"
    },

    /// A `StartDownload` that queued nothing; `url` is its `video_info.url`.
    StartFailed {
        url: String,
        error: String,
    },
}

/// One task rehydrated from the event log, in the shape the Downloads view
/// needs to render a row for it.
#[derive(Debug, Clone)]
pub struct RestoredTask {
    pub task_id: String,
    pub title: String,
    pub url: String,
    /// Same string vocabulary as `TaskStatusUpdated` ("Paused", "Queued", …),
    /// so a restored row and a live one are styled by identical logic.
    pub status: String,
    /// Where a finished one's files are, and their size: only a torrent
    /// that is shared comes back finished.
    pub file_path: Option<String>,
    pub file_size: Option<u64>,
}
