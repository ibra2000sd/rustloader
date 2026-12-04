//! Main GUI application
#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use crate::backend::{BackendActor, BackendCommand, BackendEvent};
use crate::bridge::{self, BridgeEvent, BridgeRequest};
use crate::database::{initialize_database, DatabaseManager, DownloadRecord};
use crate::extractor::VideoInfo;
use crate::gui::clipboard;
use crate::gui::clipboard_monitor::ClipboardWatch;
use crate::gui::icons::{self, Icon};
use std::time::{Duration, Instant};
// DownloadProgressData defined below
use crate::cli::sanitize_filename;
use crate::queue::TaskStatus;
use crate::utils::config::{AppSettings, OutputFormat, VideoQuality};
use crate::utils::update_check::{self, UpdateInfo};
use crate::utils::{classify_error, ErrorKind};

use anyhow::Result;
use iced::{executor, Alignment, Application, Command, Element, Subscription, Theme};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tracing::error;
use uuid::Uuid;

/// Main application state
pub struct RustloaderApp {
    // Core components
    backend_sender: mpsc::Sender<BackendCommand>,
    backend_receiver: Arc<Mutex<Option<mpsc::Receiver<BackendEvent>>>>,
    db_manager: Arc<DatabaseManager>,
    // Keep a long-lived runtime so backend tasks stay alive
    runtime: Arc<Runtime>,

    // UI State
    current_view: View,
    url_input: String,
    status_message: String,

    // Download tasks
    active_downloads: Vec<DownloadTaskUI>,

    // Download history (Shape-3 PR-2): a read/delete-only projection of the
    // persisted `downloads` table (#34). Never a second authority over live
    // task state — the queue above remains authoritative for in-flight work.
    history: Vec<DownloadRecord>,
    history_loading: bool,
    history_error: Option<String>,

    // Settings
    download_location: String,
    max_concurrent: usize,
    segments_per_download: usize,
    quality: VideoQuality,
    output_format: OutputFormat,
    /// Browser to read cookies from for authenticated sites (yt-dlp
    /// `--cookies-from-browser`); empty = none.
    cookies_from_browser: String,
    /// Browsers detected on this machine (for the Settings cookies dropdown).
    cookie_browser_options: Vec<String>,

    // Clipboard monitoring (opt-in, default OFF). While enabled, a timer
    // subscription polls the clipboard; a newly copied http(s) URL is surfaced
    // as `detected_url` for the user to confirm — never auto-downloaded.
    // Clipboard content is only held in memory for de-dup, never persisted or
    // logged.
    clipboard_monitoring: bool,
    clipboard_watch: ClipboardWatch,
    detected_url: Option<String>,

    // Browser bridge (F-EXT-001, opt-in, default OFF). While enabled, a
    // subscription runs a loopback-only HTTP server (src/bridge) the paired
    // extension posts download requests to. `bridge_active` holds the
    // request whose extraction is in flight (its quality/format override the
    // defaults, and its temp cookie file is deleted when extraction ends);
    // `bridge_pending` queues requests that arrive while one is running.
    browser_bridge: bool,
    bridge_token: Option<String>,
    bridge_port: Option<u16>,
    bridge_error: Option<String>,
    bridge_active: Option<BridgeRequest>,
    bridge_pending: VecDeque<BridgeRequest>,
    // Single-use pairing window (design doc §8.2), shared with the server
    // task inside the bridge subscription. Armed by the Settings "Pair"
    // button; consumed by `GET /api/v1/pair`.
    bridge_pairing: Arc<bridge::PairingState>,

    // Launch-time update check (utils::update_check; opt-out, notify-only).
    // `update_available` drives a dismissible banner whose Download Update
    // hands the release's file to the browser — the app never fetches,
    // installs or replaces its own binary.
    check_updates_on_launch: bool,
    update_available: Option<UpdateInfo>,
    /// Version the user chose "Skip this version" for (persisted); a check
    /// result matching it stays silent.
    update_skip_version: Option<String>,
    update_status: UpdateStatus,
    /// When the last check started; checks are at least a minute apart.
    update_checked_at: Option<Instant>,
    /// The ETag of the last up-to-date answer (a free `304` next time).
    update_etag: Option<String>,
    /// Thumbnails fetched this session, by the video's page address.
    thumbnails: HashMap<String, iced::widget::image::Handle>,
    /// Settings › Advanced › Diagnostics: None until run.
    diagnostics: Option<String>,
    diagnostics_running: bool,
    engine_status: EngineStatus,
    engine_checked_at: Option<Instant>,
    /// New Download shows the download-compatibility update (and its
    /// progress) until Later or OK.
    engine_banner: bool,
    /// The installed engine update this launch uses, if any.
    engine_update_in_use: Option<String>,

    // Flags
    /// The newest link check hasn't been answered yet.
    is_extracting: bool,
    /// That check's id; answers carrying another are for a replaced check.
    extraction_id: u64,
    /// UI-04: a download the user started whose start the backend hasn't
    /// confirmed: the field's text then, and the extracted URL. The field
    /// keeps the text until that download is queued, so a failure leaves it.
    pending_start: Option<(String, String)>,
    /// A link whose check was asked for while another extraction ran; it is
    /// checked when that ends, if the field still holds it.
    check_queued: Option<String>,
    analysis: Analysis,
    /// Advanced options shown on New Download (remembered across launches).
    show_advanced: bool,
    show_error_details: bool,
    settings_section: SettingsSection,
    url_error: Option<String>,
    /// Why the chosen download folder was refused (shown in Settings).
    location_error: Option<String>,
}

/// Application view
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    Main,
    Queue,
    Settings,
    History,
}

/// What Settings › Updates says about Rustloader's own updates: only what
/// the last check really found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    NotChecked,
    Checking,
    UpToDate {
        at: String,
    },
    Available {
        version: String,
        page: String,
        at: String,
    },
    Failed {
        reason: &'static str,
        at: String,
    },
}

/// What Settings › Updates says about the video engine (video site support).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineStatus {
    Idle,
    Checking,
    UpToDate {
        in_use: String,
    },
    Available {
        in_use: String,
        latest: String,
    },
    Installing {
        latest: String,
    },
    /// Installed and checked; used from the next launch.
    Installed {
        version: String,
    },
    /// The included engine is used from the next launch.
    IncludedNextLaunch,
    Failed {
        reason: String,
        /// The version Try Again installs, when the failure was an install.
        retry: Option<String>,
    },
}

/// The part of Settings on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Downloads,
    Appearance,
    Updates,
    Privacy,
    Advanced,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 6] = [
        SettingsSection::General,
        SettingsSection::Downloads,
        SettingsSection::Appearance,
        SettingsSection::Updates,
        SettingsSection::Privacy,
        SettingsSection::Advanced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::General => "General",
            SettingsSection::Downloads => "Downloads",
            SettingsSection::Appearance => "Appearance",
            SettingsSection::Updates => "Updates",
            SettingsSection::Privacy => "Privacy",
            SettingsSection::Advanced => "Advanced",
        }
    }
}

/// Where the New Download screen is with the link in the field.
#[derive(Debug, Clone, Default)]
pub enum Analysis {
    #[default]
    Idle,
    /// The link that was sent for checking.
    Checking(String),
    /// Checked and waiting for Download: the link it was checked for, and
    /// the "Ignore certificate errors (unsafe)" opt-in ticked on this card.
    /// The opt-in is never saved and ends with the card, so it applies to
    /// this one download only; the browser extension's downloads never use it.
    Ready(String, Box<VideoInfo>, bool),
    /// Checking or starting failed; `detail` is the cleaned-up raw error.
    Failed { kind: ErrorKind, detail: String },
    /// A magnet link, summarised from the link itself (Rustloader doesn't
    /// download torrents yet). A `.torrent` file's address is an ordinary
    /// file download.
    Torrent(TorrentSummary),
}

/// What a magnet link says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentSummary {
    pub name: Option<String>,
    pub hash: Option<String>,
    pub trackers: usize,
}

/// A summary for a magnet link, read from the link alone; anything else is
/// not a torrent.
pub fn torrent_summary(url: &str) -> Option<TorrentSummary> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    match parsed.scheme() {
        "magnet" => {
            let mut summary = TorrentSummary {
                name: None,
                hash: None,
                trackers: 0,
            };
            for (key, value) in parsed.query_pairs() {
                match key.as_ref() {
                    "dn" => summary.name = Some(value.into_owned()),
                    "xt" => {
                        summary.hash = value
                            .strip_prefix("urn:btih:")
                            .map(|h| h.to_ascii_lowercase())
                    }
                    "tr" => summary.trackers += 1,
                    _ => {}
                }
            }
            Some(summary)
        }
        _ => None,
    }
}

/// Download task UI representation
#[derive(Debug, Clone)]
pub struct DownloadTaskUI {
    pub id: String,
    pub title: String,
    pub url: String,
    pub progress: f32,  // 0.0 to 1.0
    pub speed: f64,     // bytes per second
    pub status: String, // "Downloading", "Paused", "Completed", etc.
    pub downloaded_mb: f64,
    pub total_mb: f64,
    pub eta_seconds: Option<u64>,
    pub file_path: Option<String>, // Path to the downloaded file
    pub error_message: Option<String>,
    /// Raw byte count behind `downloaded_mb`, kept because stall detection
    /// needs an exact "did this advance?" comparison.
    pub downloaded_bytes: u64,
    pub last_progress_at: Instant,       // v0.6.0: For stall detection
    pub was_resumed_after_failure: bool, // v0.6.0: Track retry attempts
    pub details_open: bool,              // The Queue row's Details are shown
}

/// Why `folder` can't be the Download Location: it, or the `Rustloader`
/// library downloads are organized into under it, is inside the data folder.
fn download_location_conflict(folder: &Path) -> Option<String> {
    crate::utils::download_dir_conflict(folder)
        .or_else(|| crate::utils::download_dir_conflict(&crate::utils::library_root(folder)))
}

/// How long the system's launcher gets to hand a file, folder or address
/// over. It normally returns at once; a sleeping or network disk takes
/// longer, and macOS may first ask the user whether to open a downloaded
/// app or script (I-15), which takes as long as they do.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Open a file, folder or web address with the system's default app, off the
/// window's thread. A failure comes back as `Message::OpenFailed`, prefixed
/// with `failure` (UI-06: these errors used to be dropped).
fn open_in_background(target: std::ffi::OsString, failure: String) -> Command<Message> {
    Command::perform(
        async move {
            run_launcher(open::commands(target), OPEN_TIMEOUT)
                .await
                .err()
                .map(|e| format!("{failure}: {e}"))
        },
        |failed| failed.map_or(Message::Tick, Message::OpenFailed),
    )
}

/// What `open::that` does (the first launcher that starts decides), bounded:
/// a launcher still running after `limit` is killed (I-1).
async fn run_launcher(
    launchers: Vec<std::process::Command>,
    limit: Duration,
) -> Result<(), String> {
    let mut failed = String::from("no launcher is available");
    for launcher in launchers {
        let mut launcher = tokio::process::Command::from(launcher);
        launcher
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(limit, launcher.status()).await {
            Ok(Ok(status)) if status.success() => return Ok(()),
            Ok(Ok(status)) => return Err(format!("the system refused ({status})")),
            Ok(Err(e)) => failed = e.to_string(),
            Err(_) => return Err("the system took too long to answer".to_string()),
        }
    }
    Err(failed)
}

/// Hand one command to the backend actor, turning a refusal into the sentence
/// the user should read.
///
/// Free-standing rather than a method so it can be exercised against a real
/// channel — full, and closed — without standing up the whole application.
fn deliver_command(
    sender: &mpsc::Sender<BackendCommand>,
    command: BackendCommand,
) -> Result<(), String> {
    match sender.try_send(command) {
        Ok(()) => Ok(()),
        Err(mpsc::error::TrySendError::Full(_)) => {
            Err("Rustloader is busy and didn't take that — try again in a moment.".to_string())
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            error!("backend command channel is closed; the actor is not running");
            Err(
                "The download service isn't running, so that had no effect. Restart Rustloader — \
                 if it persists, check that yt-dlp is installed."
                    .to_string(),
            )
        }
    }
}

impl DownloadTaskUI {
    /// Fold a progress snapshot into this row.
    ///
    /// The stall clock only moves when bytes actually moved. The monitor
    /// re-sends the task's last snapshot on every poll, so a frozen download
    /// still produces a steady stream of identical progress events —
    /// refreshing the clock on arrival kept `last_progress_at` permanently
    /// fresh, making the Stalled state, its label, and its Restart button
    /// unreachable.
    fn apply_progress(&mut self, data: &DownloadProgressData) {
        let advanced = data.downloaded > self.downloaded_bytes;

        self.progress = data.progress;
        self.speed = data.speed;
        self.downloaded_bytes = data.downloaded;
        self.downloaded_mb = data.downloaded as f64 / (1024.0 * 1024.0);
        self.total_mb = data.total as f64 / (1024.0 * 1024.0);
        self.eta_seconds = data.eta;

        if advanced {
            self.last_progress_at = Instant::now();
        }
    }

    /// Downloading, mid-transfer, and no bytes for 30 s. Before the first byte
    /// (extraction) and at 100% (ffmpeg merge/remux) nothing is counted, so
    /// those phases are not stalls; extraction (60 s) and a yt-dlp run (30 min)
    /// have their own limits.
    pub fn is_stalled(&self) -> bool {
        self.status == "Downloading"
            && self.downloaded_bytes > 0
            && self.progress < 1.0
            && self.last_progress_at.elapsed() > Duration::from_secs(30)
    }

    /// Apply a status from the backend. Entering "Downloading" (a resume, or a
    /// queued task starting) restarts the stall clock: time spent paused or
    /// waiting is not a stall.
    fn set_status(&mut self, status: String) {
        if status == "Downloading" && self.status != "Downloading" {
            self.last_progress_at = Instant::now();
        }
        self.status = status;
    }
}

/// Progress data transfer object
#[derive(Debug, Clone)]
pub struct DownloadProgressData {
    pub progress: f32,
    pub speed: f64,
    pub downloaded: u64,
    pub total: u64,
    pub eta: Option<u64>,
}

/// Application messages
#[derive(Debug, Clone)]
pub enum Message {
    // Input events
    UrlInputChanged(String),
    DownloadButtonPressed,
    PasteFromClipboard,
    ClearUrlInput,

    // Backend Events
    // Boxed: BackendEvent carries a large VideoInfo; boxing keeps the Message
    // enum variants similar in size (clippy::large_enum_variant).
    BackendEventReceived(Box<BackendEvent>),

    // Queue control
    PauseDownload(String),
    ResumeDownload(String),
    CancelDownload(String),
    RemoveCompleted(String),
    ClearAllCompleted,
    ResumeAll,
    RetryDownload(String),
    OpenFile(String),
    OpenDownloadFolder(String),
    OpenFailed(String), // The system could not open a file, folder or page

    // v0.7.0: Recovery actions
    ResetTask(String),         // Start Over: remove it, check its link again
    ToggleTaskDetails(String), // A Queue row's Details
    RestartStalled(String),    // Pause + Resume for stalled tasks

    // View navigation
    SwitchToMain,
    SwitchToSettings,
    SwitchToHistory,
    SwitchToQueue,
    ToggleAdvancedOptions,
    ToggleErrorDetails,
    /// The "sign in" recovery: Settings, where a browser's sign-in is chosen.
    OpenSignInSettings,
    SettingsSectionSelected(SettingsSection),
    /// true for the light palette.
    AppearanceChanged(bool),

    // Download history (Shape-3 PR-2)
    RefreshHistory,
    HistoryLoaded(Result<Vec<DownloadRecord>, String>),
    RemoveFromHistory(String),
    HistoryRecordRemoved(Result<String, String>),
    OpenHistoryFolder(String),

    // Settings
    DownloadLocationChanged(String),
    BrowseDownloadLocation,
    /// The folder the async picker returned (`None` = the user cancelled).
    DownloadLocationPicked(Option<String>),
    MaxConcurrentChanged(usize),
    SegmentsChanged(usize),
    /// A limits slider was released: apply its value to new downloads now.
    ApplyLimits,
    QualityChanged(String),
    OutputFormatChanged(String),
    InsecureTlsToggled(bool),
    CookiesFromBrowserChanged(String),
    ClipboardMonitoringToggled(bool),
    BrowserBridgeToggled(bool),
    CopyBridgeToken,
    ArmBridgePairing,
    SaveSettings,
    SettingsSaved(Result<(), String>),

    // Browser bridge (F-EXT-001)
    BridgeEventReceived(BridgeEvent),

    // Clipboard monitoring (opt-in)
    ClipboardTick,      // Poll timer fired; check the clipboard for a new URL
    ConfirmDetectedUrl, // User accepted the detected URL — queue it
    DismissDetectedUrl, // User declined the detected URL

    // Update check (launch-time, opt-out)
    /// Ok(None): up to date. Err: why the check failed.
    UpdateCheckCompleted(Result<Option<UpdateInfo>, &'static str>),
    CheckForUpdatesNow,
    /// A thumbnail for the video at the page address, or None if it failed.
    ThumbnailLoaded(String, Option<iced::widget::image::Handle>),
    RunDiagnostics,
    DiagnosticsReady(String),
    CopyDiagnostics,
    /// (version in use, latest release) or why not.
    EngineChecked(Result<(String, String), String>),
    InstallEngineUpdate,
    EngineInstalled(Result<String, String>),
    UseIncludedEngine,
    DownloadUpdate,         // Download the new version's file for this platform
    OpenUpdateDownloadPage, // Open the release page in the browser
    DismissUpdateBanner,    // Hide the banner for this run
    DismissEngineBanner,    // Hide the download-compatibility banner
    SkipUpdateVersion,      // Never offer this version again
    UpdateSkipSaved(Result<(), String>),
    CheckUpdatesToggled(bool),

    // System
    Tick, // For periodic UI updates
}

impl RustloaderApp {
    /// Kick off extraction for a bridge request (same add path as the
    /// Download button — I-2: the GUI only sends commands). The request is
    /// held in `bridge_active` so `ExtractionCompleted` can apply its
    /// quality/format and clean up its cookie file.
    fn start_bridge_request(&mut self, req: BridgeRequest) {
        self.status_message = format!("Extracting (from browser): {}", req.url);
        // Only claim an extraction is in flight if the backend actually took
        // the command: `is_extracting` is cleared solely by
        // `ExtractionCompleted`, so setting it for a command that never
        // arrived wedges the Download button on "Extracting..." for good.
        if !self.send_check(req.url.clone(), req.cookies_file.clone()) {
            return;
        }
        self.bridge_active = Some(req);
    }

    /// Open `path` with the system's default app (see [`open_in_background`]).
    fn open_path(&mut self, path: PathBuf) -> Command<Message> {
        // For a missing path the launcher's own error is noise (an exit status).
        if !path.exists() {
            self.status_message = format!("Could not open {}: it no longer exists", path.display());
            return Command::none();
        }
        let failure = format!("Could not open {}", path.display());
        open_in_background(path.into_os_string(), failure)
    }

    /// Ask the backend to check `url`, replacing a check still running. The
    /// id moves on only for a command the backend took: an answer is awaited
    /// (`is_extracting`) for exactly the check `extraction_id` names.
    fn send_check(&mut self, url: String, cookies_file: Option<PathBuf>) -> bool {
        let id = self.extraction_id + 1;
        let sent = self.send_command(BackendCommand::ExtractInfo {
            id,
            url,
            cookies_file,
        });
        if sent {
            self.extraction_id = id;
            self.is_extracting = true;
        }
        sent
    }

    /// Fetch the checked video's thumbnail, once per page address. `checked`
    /// is the link the user typed; the extractor's own `info.url` is not
    /// trusted to widen where the thumbnail may come from.
    fn fetch_thumbnail(&self, info: &VideoInfo, checked: &str) -> Command<Message> {
        let Some(address) = info.thumbnail.clone() else {
            return Command::none();
        };
        if self.thumbnails.contains_key(&info.url) {
            return Command::none();
        }
        let page = info.url.clone();
        Command::perform(
            crate::gui::thumbnail::fetch(address, checked.to_string()),
            move |result| Message::ThumbnailLoaded(page.clone(), result.ok()),
        )
    }

    /// Send the field's link to be checked (New Download's first step).
    fn check_link(&mut self) {
        if self.url_input.is_empty() {
            return;
        }
        if let Some(summary) = torrent_summary(&self.url_input) {
            self.analysis = Analysis::Torrent(summary);
            self.status_message = "Torrents aren't supported yet".to_string();
            return;
        }
        self.show_error_details = false;
        self.status_message = "Checking your link…".to_string();
        if self.bridge_active.is_some() {
            // An extension request's check starts its download when it ends,
            // so it is never replaced: this link waits for it.
            self.check_queued = Some(self.url_input.clone());
            return;
        }
        // A check still running for another link ends here; the backend
        // answers only the newest.
        if self.send_check(self.url_input.clone(), None) {
            self.analysis = Analysis::Checking(self.url_input.clone());
        }
    }

    /// Queue a checked link with the current choices. `insecure_tls` is the
    /// Ready card's opt-in; the browser extension's starts pass false.
    fn start_download(&mut self, video_info: VideoInfo, insecure_tls: bool) {
        if let Some(reason) = download_location_conflict(Path::new(&self.download_location)) {
            // Refused before anything is queued; the engine refuses this
            // directory as well.
            self.url_error = Some(reason);
            self.status_message = "Download not started".to_string();
            return;
        }
        let output_path = PathBuf::from(&self.download_location)
            .join(format!("{}.mp4", sanitize_filename(&video_info.title)));

        self.url_error = None;
        self.status_message = format!("Starting download: {}", video_info.title);

        // A bridge-initiated extraction may carry its own quality/format
        // choice; anything absent or unparsable falls back to the settings.
        let (quality, output_format) = match &self.bridge_active {
            Some(req) => (
                req.quality
                    .as_deref()
                    .map(bridge_quality)
                    .unwrap_or_else(|| self.quality.clone()),
                req.output_format
                    .as_deref()
                    .map(OutputFormat::from_key)
                    .unwrap_or_else(|| self.output_format.clone()),
            ),
            None => (self.quality.clone(), self.output_format.clone()),
        };

        // A webpage-adjacent surface must never request insecure TLS.
        let insecure_tls = insecure_tls && self.bridge_active.is_none();

        let manual = self
            .bridge_active
            .is_none()
            .then(|| (self.url_input.clone(), video_info.url.clone()));
        let sent = self.send_command(BackendCommand::StartDownload {
            video_info: Box::new(video_info),
            output_path,
            // No explicit format: the backend picks one honouring the quality
            // choice (B-GUI-003 — it used to be ignored).
            format_id: None,
            quality,
            output_format,
            insecure_tls,
        });
        if sent && manual.is_some() {
            self.pending_start = manual;
        }
    }

    /// Hand a command to the backend actor, reporting failure rather than
    /// swallowing it.
    ///
    /// Every one of these carries a user action — a Pause, a Cancel, a
    /// Download. `try_send` fails when the actor never started (its
    /// construction can fail: no yt-dlp, or event-log/organizer init trouble)
    /// or when its queue is full, and discarding that error made the click do
    /// nothing at all, with nothing said anywhere.
    fn send_command(&mut self, command: BackendCommand) -> bool {
        match deliver_command(&self.backend_sender, command) {
            Ok(()) => true,
            Err(message) => {
                self.status_message = message;
                false
            }
        }
    }

    /// Called when an extraction finishes (success or failure): delete the
    /// active bridge request's temp cookie file, then start the next queued
    /// bridge request if the app is idle.
    fn finish_bridge_request(&mut self) {
        if let Some(req) = self.bridge_active.take() {
            if let Some(file) = req.cookies_file {
                let _ = std::fs::remove_file(file);
            }
        }
        if !self.is_extracting {
            if let Some(next) = self.bridge_pending.pop_front() {
                self.start_bridge_request(next);
            }
        }
    }
}

/// The browser-bridge subscription: bind the loopback listener, report the
/// port, then forward every accepted download request to the GUI. The
/// listener lives inside this future, so removing the subscription (toggle
/// OFF) closes the port; per-connection work is spawned and time-bounded in
/// `bridge::serve`.
fn bridge_subscription(
    token: String,
    pairing: Arc<bridge::PairingState>,
) -> Subscription<BridgeEvent> {
    iced::subscription::channel("browser-bridge", 32, move |mut output| async move {
        use futures::SinkExt;

        let listener = match bridge::bind().await {
            Ok(l) => l,
            Err(e) => {
                let _ = output
                    .send(BridgeEvent::Failed(format!(
                        "could not bind a bridge port ({}): {e}",
                        bridge::BRIDGE_PORTS
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )))
                    .await;
                return std::future::pending().await;
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let _ = output.send(BridgeEvent::Started(port)).await;

        let (tx, mut rx) = mpsc::channel::<BridgeRequest>(32);
        let serve = bridge::serve(listener, token, bridge::cookie_dir(), pairing, tx);
        futures::pin_mut!(serve);
        loop {
            tokio::select! {
                // serve() never returns while the listener is alive; the arm
                // exists so the accept loop is polled inside THIS future
                // (dropping the subscription must drop the listener).
                _ = &mut serve => return std::future::pending().await,
                received = rx.recv() => match received {
                    Some(request) => {
                        let _ = output.send(BridgeEvent::Request(request)).await;
                    }
                    None => return std::future::pending().await,
                },
            }
        }
    })
}

/// Map a bridge quality string ("Best" / "Worst" / a height like "1080")
/// onto [`VideoQuality`]; anything unparsable falls back to `Best`.
fn bridge_quality(s: &str) -> VideoQuality {
    match s {
        "Best" | "best" => VideoQuality::Best,
        "Worst" | "worst" => VideoQuality::Worst,
        h if h.parse::<u32>().is_ok() => VideoQuality::Specific(h.to_string()),
        _ => VideoQuality::Best,
    }
}

impl Application for RustloaderApp {
    type Executor = iced::executor::Default;
    type Message = Message;
    type Theme = Theme;
    type Flags = Vec<String>;

    fn new(startup_warnings: Self::Flags) -> (Self, Command<Message>) {
        // Initialize settings
        let mut settings = AppSettings::default();

        let db_path = crate::utils::get_database_path();
        let db_url = format!("sqlite://{}?mode=rwc", db_path.to_string_lossy());

        // Create a single runtime and keep it alive for the app lifetime
        let rt = Runtime::new().expect("Failed to create tokio runtime");

        // `main` opened this database a moment ago; failing now means it
        // changed underneath us, and there is no window yet to explain in.
        let db_pool = match rt.block_on(initialize_database(&db_url)) {
            Ok(pool) => pool,
            Err(e) => {
                eprintln!("ERROR: Rustloader could not open its database {db_path:?}: {e:#}");
                std::process::exit(1);
            }
        };

        let db_manager = Arc::new(DatabaseManager::new(db_pool));

        // Load settings from database
        if let Ok(loaded_settings) = rt.block_on(load_settings_from_db(&db_manager)) {
            settings = loaded_settings;
        }

        // Bridge cookie files are per-request temporaries; clear leftovers
        // from crashed sessions before the server can write new ones.
        let _ = std::fs::remove_dir_all(bridge::cookie_dir());

        // Update-check bookkeeping (not part of AppSettings): the ETag of the
        // last up-to-date answer and any "Skip this version" choice. Both
        // absent on first run.
        let update_etag = rt
            .block_on(db_manager.get_setting("update_check_etag"))
            .ok()
            .flatten()
            .filter(|s| !s.is_empty());
        let update_skip_version = rt
            .block_on(db_manager.get_setting("update_skip_version"))
            .ok()
            .flatten()
            .filter(|s| !s.is_empty());
        let show_advanced = rt
            .block_on(db_manager.get_setting(SHOW_ADVANCED_KEY))
            .ok()
            .flatten()
            .is_some_and(|v| v == "true");
        crate::gui::theme::set_light(
            rt.block_on(db_manager.get_setting(APPEARANCE_KEY))
                .ok()
                .flatten()
                .is_some_and(|v| v == "light"),
        );

        // Initialize Backend Actor
        let (cmd_tx, cmd_rx) = mpsc::channel(100);
        let (event_tx, event_rx) = mpsc::channel(100);

        // Spawn the actor on the runtime. Shares the SAME `DatabaseManager`
        // (and therefore the same sqlite connection pool/file) already
        // created above for settings — not a second DB instance — so the
        // actor's download-history writes and the GUI's settings reads/writes
        // are always looking at the same database.
        let settings_clone = settings.clone();
        let db_manager_for_actor = Arc::clone(&db_manager);
        rt.spawn(async move {
            match BackendActor::new(settings_clone, cmd_rx, event_tx, db_manager_for_actor).await {
                Ok(actor) => actor.run().await,
                Err(e) => error!("Failed to start backend actor: {}", e),
            }
        });

        // A saved download folder inside the data directory is left as the
        // user set it, but reported; downloads stay refused until it changes.
        let location_conflict = download_location_conflict(&settings.download_location);

        let check_engine_on_launch = settings.check_updates_on_launch && cfg!(target_os = "macos");
        let app = Self {
            backend_sender: cmd_tx,
            backend_receiver: Arc::new(Mutex::new(Some(event_rx))),
            db_manager,
            runtime: Arc::new(rt),
            current_view: View::Main,
            url_input: String::new(),
            // Surface any startup dependency-health warning as the initial
            // status banner (non-blocking); otherwise show "Ready".
            status_message: startup_warnings
                .first()
                .map(|w| format!("Warning: {w}"))
                .unwrap_or_else(|| "Ready".to_string()),
            active_downloads: Vec::new(),
            history: Vec::new(),
            history_loading: false,
            history_error: None,
            download_location: settings.download_location.to_string_lossy().to_string(),
            max_concurrent: settings.max_concurrent,
            segments_per_download: settings.segments,
            quality: settings.quality,
            output_format: settings.output_format,
            cookies_from_browser: settings.cookies_from_browser.clone().unwrap_or_default(),
            cookie_browser_options: crate::utils::cookies::detect_browsers(),
            clipboard_monitoring: settings.clipboard_monitoring,
            clipboard_watch: ClipboardWatch::new(),
            detected_url: None,
            browser_bridge: settings.browser_bridge,
            bridge_token: settings.bridge_token.clone(),
            bridge_port: None,
            bridge_error: None,
            bridge_active: None,
            bridge_pending: VecDeque::new(),
            bridge_pairing: Arc::new(bridge::PairingState::default()),
            check_updates_on_launch: settings.check_updates_on_launch,
            update_available: None,
            update_skip_version,
            update_status: if settings.check_updates_on_launch {
                UpdateStatus::Checking
            } else {
                UpdateStatus::NotChecked
            },
            update_checked_at: settings.check_updates_on_launch.then(Instant::now),
            update_etag: update_etag.clone(),
            thumbnails: HashMap::new(),
            diagnostics: None,
            diagnostics_running: false,
            engine_status: if check_engine_on_launch {
                EngineStatus::Checking
            } else {
                EngineStatus::Idle
            },
            engine_checked_at: check_engine_on_launch.then(Instant::now),
            engine_banner: false,
            engine_update_in_use: engine_update_in_use(),
            is_extracting: false,
            extraction_id: 0,
            pending_start: None,
            check_queued: None,
            analysis: Analysis::Idle,
            show_advanced,
            show_error_details: false,
            settings_section: SettingsSection::default(),
            url_error: location_conflict.clone(),
            location_error: location_conflict,
        };

        // The once-per-launch checks (Rustloader, and the download component
        // where it updates separately) run as async Commands so startup never
        // waits on the network; with the toggle off nothing is requested.
        let update_check_cmd = if settings.check_updates_on_launch {
            Command::batch([
                update_check_command(Arc::clone(&app.db_manager), update_etag),
                if check_engine_on_launch {
                    Command::perform(check_engine(), Message::EngineChecked)
                } else {
                    Command::none()
                },
            ])
        } else {
            Command::none()
        };

        (app, update_check_cmd)
    }

    fn title(&self) -> String {
        // Hidden in the merged macOS titlebar (`title_hidden`, see
        // `main.rs`); still shown in Mission Control, the Dock, and the
        // Windows/Linux titlebars.
        String::from("Rustloader")
    }

    fn update(&mut self, message: Message) -> Command<Message> {
        match message {
            // Input events
            Message::UrlInputChanged(url) => {
                self.url_input = url;
                self.url_error = None;
                // A card belongs to the link it was made for; a check still
                // running for the old link is dropped when it ends.
                self.analysis = Analysis::Idle;
                Command::none()
            }

            // Checks the link, or starts the download once it is checked.
            Message::DownloadButtonPressed => {
                if self.url_input.is_empty() || self.pending_start.is_some() {
                    return Command::none();
                }
                match &self.analysis {
                    Analysis::Ready(url, info, insecure_tls) if *url == self.url_input => {
                        // An extension request's extraction owns the start
                        // path until it ends (`bridge_active`).
                        if self.is_extracting {
                            self.status_message =
                                "Preparing a download from your browser; press Download again in \
                                 a moment"
                                    .to_string();
                        } else {
                            let (info, insecure_tls) = ((**info).clone(), *insecure_tls);
                            self.start_download(info, insecure_tls);
                        }
                    }
                    _ => self.check_link(),
                }
                Command::none()
            }

            Message::PasteFromClipboard => {
                match clipboard::get_clipboard_content() {
                    Ok(content) => {
                        // The user handled this content themselves; the
                        // monitor must not re-offer it on the next tick.
                        self.clipboard_watch.mark_seen(&content);
                        self.url_input = content;
                        self.url_error = None;
                        self.analysis = Analysis::Idle;
                        self.check_link();
                    }
                    Err(e) => {
                        self.status_message = format!("Failed to paste from clipboard: {}", e);
                    }
                }
                Command::none()
            }

            Message::ClearUrlInput => {
                self.url_input.clear();
                self.url_error = None;
                self.analysis = Analysis::Idle;
                Command::none()
            }

            // Backend Events Handling
            Message::BackendEventReceived(event) => {
                // Set by the terminal-state arms below (Completed/Failed/
                // Cancelled); if the history view is currently open, its list
                // is refreshed so it doesn't go stale while visible. History
                // itself is never mutated directly here — only reloaded from
                // the `downloads` table (#34 remains the sole writer).
                let mut should_refresh_history = false;
                let mut thumbnail_fetch = Command::none();
                match *event {
                    // A check that was replaced: its answer is for another link.
                    BackendEvent::ExtractionStarted { id }
                    | BackendEvent::ExtractionCompleted { id, .. }
                        if id != self.extraction_id => {}
                    BackendEvent::ExtractionStarted { .. } => {
                        self.status_message = "Extracting video information...".to_string();
                    }
                    BackendEvent::ExtractionCompleted { result, .. } => {
                        self.is_extracting = false;
                        let manual = self.bridge_active.is_none();
                        let checked = match std::mem::take(&mut self.analysis) {
                            Analysis::Checking(url) => Some(url),
                            other => {
                                self.analysis = other;
                                None
                            }
                        };
                        // A manual check answers the field only if it still
                        // holds the link that was checked.
                        let current = checked.as_deref() == Some(self.url_input.as_str());
                        match result {
                            // The browser extension's requests start at once.
                            Ok(video_info) if self.bridge_active.is_some() => {
                                self.start_download(video_info, false)
                            }
                            Ok(video_info) if current => {
                                self.status_message = format!("Ready: {}", video_info.title);
                                thumbnail_fetch =
                                    self.fetch_thumbnail(&video_info, &self.url_input);
                                self.analysis = Analysis::Ready(
                                    self.url_input.clone(),
                                    Box::new(video_info),
                                    false,
                                );
                            }
                            Ok(_) => {}
                            Err(e) if self.bridge_active.is_some() || !current => {
                                if self.bridge_active.is_some() {
                                    self.url_error = Some(make_error_user_friendly(&e));
                                    self.status_message = "Extraction failed".to_string();
                                }
                            }
                            Err(e) => {
                                self.status_message = "Couldn't prepare this link".to_string();
                                self.analysis = Analysis::Failed {
                                    kind: classify_error(&e),
                                    detail: error_detail(&e),
                                };
                            }
                        }
                        // Extraction over (either way): the bridge request's
                        // temp cookie file is no longer needed — the download
                        // stage uses the engine's settings-derived cookies
                        // (Phase-1 limit, see the design doc). Then serve the
                        // next queued bridge request, if any.
                        self.finish_bridge_request();
                        let queued = self.check_queued.take();
                        if queued.as_deref() == Some(self.url_input.as_str()) && !current {
                            // Re-queued if the extension's next request took the slot.
                            self.check_link();
                        } else if manual && !current {
                            // The link changed while it was being checked.
                            self.status_message = "Ready".to_string();
                        }
                    }
                    BackendEvent::DownloadStarted {
                        task_id,
                        video_info,
                    } => {
                        if self
                            .pending_start
                            .as_ref()
                            .is_some_and(|(_, url)| *url == video_info.url)
                        {
                            if let Some((text, _)) = self.pending_start.take() {
                                if self.url_input == text {
                                    self.url_input.clear();
                                }
                                self.analysis = Analysis::Idle;
                            }
                        }
                        let task_ui = DownloadTaskUI {
                            id: task_id.clone(),
                            title: video_info.title.clone(),
                            url: video_info.url.clone(),
                            progress: 0.0,
                            speed: 0.0,
                            status: "Queued".to_string(),
                            downloaded_mb: 0.0,
                            total_mb: video_info.filesize.unwrap_or(0) as f64 / (1024.0 * 1024.0),
                            eta_seconds: None,
                            file_path: None,
                            error_message: None,
                            downloaded_bytes: 0,
                            last_progress_at: Instant::now(),
                            was_resumed_after_failure: false,
                            details_open: false,
                        };
                        self.active_downloads.push(task_ui);
                        self.status_message = format!("Added to queue: {}", video_info.title);
                    }
                    BackendEvent::TasksRestored { tasks } => {
                        let restored = tasks.len();
                        for task in tasks {
                            if self.active_downloads.iter().any(|t| t.id == task.task_id) {
                                continue;
                            }
                            self.active_downloads.push(DownloadTaskUI {
                                id: task.task_id,
                                title: task.title,
                                url: task.url,
                                progress: 0.0,
                                speed: 0.0,
                                status: task.status,
                                downloaded_mb: 0.0,
                                total_mb: 0.0,
                                eta_seconds: None,
                                file_path: None,
                                error_message: None,
                                // Byte counts live in the engine, not the event
                                // log, so a restored row starts at zero and
                                // fills in once the task is resumed.
                                downloaded_bytes: 0,
                                last_progress_at: Instant::now(),
                                was_resumed_after_failure: false,
                                details_open: false,
                            });
                        }
                        if restored > 0 {
                            self.status_message = format!(
                                "Restored {restored} unfinished download{} from the last session",
                                if restored == 1 { "" } else { "s" }
                            );
                        }
                    }
                    BackendEvent::DownloadProgress { task_id, data } => {
                        if let Some(task) =
                            self.active_downloads.iter_mut().find(|t| t.id == task_id)
                        {
                            // Row status is owned solely by the status events
                            // (TaskStatusUpdated / DownloadCompleted / Failed).
                            // Ignore progress for already-terminal rows so a late
                            // event can't flip a finished download back to active,
                            // and never set the status here.
                            if !matches!(task.status.as_str(), "Completed" | "Failed" | "Cancelled")
                            {
                                task.apply_progress(&data);
                            }
                        }
                    }
                    BackendEvent::DownloadCompleted { task_id, file_path } => {
                        if let Some(task) =
                            self.active_downloads.iter_mut().find(|t| t.id == task_id)
                        {
                            task.status = "Completed".to_string();
                            task.progress = 1.0;
                            if let Some(p) = file_path {
                                task.file_path = Some(p);
                            }
                        }
                        self.status_message = "Download completed".to_string();
                        should_refresh_history = true;
                    }
                    BackendEvent::DownloadFailed { task_id, error } => {
                        if let Some(task) =
                            self.active_downloads.iter_mut().find(|t| t.id == task_id)
                        {
                            task.status = "Failed".to_string();
                            task.error_message = Some(error.clone());
                        }
                        // The raw cause stays in Details and the Queue row.
                        self.status_message =
                            format!("Download failed: {}", classify_error(&error).message());
                        should_refresh_history = true;
                    }
                    BackendEvent::TaskStatusUpdated { task_id, status } => {
                        if status == "Cancelled" {
                            should_refresh_history = true;
                        }
                        if let Some(task) =
                            self.active_downloads.iter_mut().find(|t| t.id == task_id)
                        {
                            task.set_status(status);
                        }
                    }
                    BackendEvent::StartFailed { url, error } => {
                        // Only the start it names ends (UI-13); that start's
                        // link stays in the field.
                        let pending = self.pending_start.take_if(|(_, started)| *started == url);
                        self.status_message = if let Some((text, _)) = pending {
                            if text == self.url_input {
                                self.analysis = Analysis::Failed {
                                    kind: classify_error(&error),
                                    detail: error_detail(&error),
                                };
                            }
                            "Couldn't start this download".to_string()
                        } else {
                            format!("Download failed: {}", classify_error(&error).message())
                        };
                    }
                }
                let history = if should_refresh_history && self.current_view == View::History {
                    self.history_loading = true;
                    reload_history_command(&self.db_manager)
                } else {
                    Command::none()
                };
                Command::batch([history, thumbnail_fetch])
            }

            Message::ThumbnailLoaded(page, handle) => {
                if let Some(handle) = handle {
                    // A session's worth; never unbounded.
                    if self.thumbnails.len() >= 200 {
                        self.thumbnails.clear();
                    }
                    self.thumbnails.insert(page, handle);
                }
                Command::none()
            }

            // Queue control
            Message::PauseDownload(task_id) => {
                self.send_command(BackendCommand::PauseDownload(task_id));
                Command::none()
            }

            Message::ResumeDownload(task_id) => {
                self.send_command(BackendCommand::ResumeDownload(task_id));
                Command::none()
            }

            Message::CancelDownload(task_id) => {
                // Optimistic UI update
                self.active_downloads.retain(|t| t.id != task_id);
                self.send_command(BackendCommand::CancelDownload(task_id));
                Command::none()
            }

            Message::RemoveCompleted(task_id) => {
                self.active_downloads.retain(|t| t.id != task_id);
                self.send_command(BackendCommand::RemoveTask(task_id));
                Command::none()
            }

            Message::ClearAllCompleted => {
                self.active_downloads.retain(|t| t.status != "Completed");
                self.send_command(BackendCommand::ClearCompleted);
                Command::none()
            }

            Message::ResumeAll => {
                self.send_command(BackendCommand::ResumeAll);
                Command::none()
            }

            Message::RetryDownload(task_id) => {
                // v0.6.0: Track that this was retried after failure
                if let Some(task) = self.active_downloads.iter_mut().find(|t| t.id == task_id) {
                    if task.status == "Failed" {
                        task.was_resumed_after_failure = true;
                        task.details_open = false;
                    }
                }
                self.send_command(BackendCommand::ResumeDownload(task_id));
                Command::none()
            }

            // Start Over: cancel and remove the task, then check its link on New Download
            Message::ResetTask(task_id) => {
                // Find the task and capture URL before removal
                if let Some(task) = self.active_downloads.iter().find(|t| t.id == task_id) {
                    let url = task.url.clone();

                    // Cancel and remove from backend
                    self.send_command(BackendCommand::CancelDownload(task_id.clone()));
                    self.send_command(BackendCommand::RemoveTask(task_id.clone()));

                    // Remove from UI
                    self.active_downloads.retain(|t| t.id != task_id);

                    // Start over on New Download: the link is checked again
                    // and its card offers the download.
                    self.url_input = url;
                    self.url_error = None;
                    self.analysis = Analysis::Idle;
                    self.current_view = View::Main;
                    self.check_link();
                }
                Command::none()
            }

            Message::ToggleTaskDetails(task_id) => {
                if let Some(task) = self.active_downloads.iter_mut().find(|t| t.id == task_id) {
                    task.details_open = !task.details_open;
                }
                Command::none()
            }

            // v0.7.0: Restart Stalled - Pause + Resume to restart engine
            Message::RestartStalled(task_id) => {
                // The monitor may never see the brief Paused state, so the
                // status-change reset can't be relied on here.
                if let Some(task) = self.active_downloads.iter_mut().find(|t| t.id == task_id) {
                    task.last_progress_at = Instant::now();
                }
                // First pause, then resume to restart the engine
                self.send_command(BackendCommand::PauseDownload(task_id.clone()));
                self.send_command(BackendCommand::ResumeDownload(task_id));
                self.status_message = "Restarting stalled download...".to_string();
                Command::none()
            }

            Message::OpenFile(task_id) => {
                if let Some(task) = self.active_downloads.iter().find(|t| t.id == task_id) {
                    // Logic to find file...
                    // Previously we set file_path in DownloadCompleted.
                    // We might need BackendEvent to include path in DownloadCompleted?
                    // Or keep track of it.
                    // For now, construct from download location + title?
                    if let Some(file_path) = &task.file_path {
                        return self.open_path(PathBuf::from(file_path));
                    }
                    // Fallback guess
                    let path = PathBuf::from(&self.download_location)
                        .join(format!("{}.mp4", sanitize_filename(&task.title)));
                    if path.exists() {
                        return self.open_path(path);
                    }
                    self.status_message =
                        format!("Could not find the downloaded file {}", path.display());
                }
                Command::none()
            }

            Message::OpenFailed(error) => {
                self.status_message = error;
                Command::none()
            }

            Message::OpenDownloadFolder(task_id) => {
                // Open the folder that actually contains the file (the organizer
                // moves it into a quality/date subfolder), falling back to the
                // configured download location.
                let folder = self
                    .active_downloads
                    .iter()
                    .find(|t| t.id == task_id)
                    .and_then(|t| t.file_path.as_ref())
                    .and_then(|p| PathBuf::from(p).parent().map(PathBuf::from))
                    .unwrap_or_else(|| PathBuf::from(&self.download_location));
                self.open_path(folder)
            }

            // View navigation
            Message::SwitchToQueue => {
                self.current_view = View::Queue;
                Command::none()
            }

            Message::ToggleAdvancedOptions => {
                self.show_advanced = !self.show_advanced;
                // The unsafe opt-in never stays on out of sight.
                if let Analysis::Ready(_, _, insecure_tls) = &mut self.analysis {
                    *insecure_tls &= self.show_advanced;
                }
                let db = Arc::clone(&self.db_manager);
                let value = if self.show_advanced { "true" } else { "false" };
                Command::perform(
                    async move {
                        if let Err(e) = db.save_setting(SHOW_ADVANCED_KEY, value).await {
                            tracing::warn!("Could not save {}: {e}", SHOW_ADVANCED_KEY);
                        }
                    },
                    |_| Message::Tick,
                )
            }

            Message::ToggleErrorDetails => {
                self.show_error_details = !self.show_error_details;
                Command::none()
            }

            Message::OpenSignInSettings => {
                self.current_view = View::Settings;
                self.settings_section = SettingsSection::Privacy;
                Command::none()
            }

            Message::SettingsSectionSelected(section) => {
                self.settings_section = section;
                Command::none()
            }

            Message::AppearanceChanged(light) => {
                crate::gui::theme::set_light(light);
                let db = Arc::clone(&self.db_manager);
                let value = if light { "light" } else { "dark" };
                Command::perform(
                    async move {
                        if let Err(e) = db.save_setting(APPEARANCE_KEY, value).await {
                            tracing::warn!("Could not save {}: {e}", APPEARANCE_KEY);
                        }
                    },
                    |_| Message::Tick,
                )
            }

            Message::SwitchToMain => {
                self.current_view = View::Main;
                Command::none()
            }

            Message::SwitchToSettings => {
                self.current_view = View::Settings;
                Command::none()
            }

            Message::SwitchToHistory => {
                self.current_view = View::History;
                self.history_loading = true;
                self.history_error = None;
                reload_history_command(&self.db_manager)
            }

            // Download history (Shape-3 PR-2)
            Message::RefreshHistory => {
                self.history_loading = true;
                self.history_error = None;
                reload_history_command(&self.db_manager)
            }

            Message::HistoryLoaded(result) => {
                self.history_loading = false;
                match result {
                    Ok(records) => {
                        self.history = records;
                        self.history_error = None;
                    }
                    Err(e) => {
                        self.history_error = Some(e);
                    }
                }
                Command::none()
            }

            Message::RemoveFromHistory(id) => {
                // Optimistic UI update, mirroring RemoveCompleted/CancelDownload
                // above. This deletes the DB record only — not the downloaded
                // file.
                self.history.retain(|r| r.id != id);
                let db_manager = Arc::clone(&self.db_manager);
                Command::perform(
                    async move {
                        db_manager
                            .delete_download(&id)
                            .await
                            .map(|_| id.clone())
                            .map_err(|e| e.to_string())
                    },
                    Message::HistoryRecordRemoved,
                )
            }

            Message::HistoryRecordRemoved(result) => {
                if let Err(e) = result {
                    // The optimistic removal above may now disagree with the
                    // database; reload to reconcile and surface the failure.
                    self.status_message = format!("Failed to remove history record: {e}");
                    return reload_history_command(&self.db_manager);
                }
                Command::none()
            }

            Message::OpenHistoryFolder(id) => {
                if let Some(record) = self.history.iter().find(|r| r.id == id) {
                    let folder = record
                        .output_path
                        .parent()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from(&self.download_location));
                    // A download that never finished was in its own temporary
                    // folder, which Cancel and Remove delete: show its library.
                    let folder =
                        match crate::utils::staged_library_root(&record.output_path, &record.id) {
                            Some(library) if !folder.exists() => library,
                            _ => folder,
                        };
                    return self.open_path(folder);
                }
                Command::none()
            }

            // Settings
            Message::DownloadLocationChanged(location) => {
                self.download_location = location;
                self.location_error = None;
                Command::none()
            }

            Message::BrowseDownloadLocation => {
                // `pick_folder()` blocks until the dialog closes. Called here,
                // it blocks `update()` — and with it the whole iced event
                // loop: the window stops repainting, and no BackendEvent is
                // processed, so the 100-slot event channel fills at the
                // monitor's polling rate and the actor then blocks on `send`.
                // The async dialog hands the choice back as a normal message.
                Command::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .pick_folder()
                            .await
                            .map(|folder| folder.path().to_string_lossy().to_string())
                    },
                    Message::DownloadLocationPicked,
                )
            }

            Message::DownloadLocationPicked(picked) => {
                if let Some(path) = picked {
                    self.location_error = download_location_conflict(Path::new(&path));
                    if self.location_error.is_none() {
                        self.download_location = path;
                    }
                }
                Command::none()
            }

            Message::MaxConcurrentChanged(value) => {
                self.max_concurrent = value;
                Command::none()
            }

            Message::SegmentsChanged(value) => {
                self.segments_per_download = value;
                Command::none()
            }

            // UI-02: the backend used to read these only at launch.
            Message::ApplyLimits => {
                self.send_command(BackendCommand::UpdateLimits {
                    max_concurrent: self.max_concurrent,
                    segments: self.segments_per_download,
                });
                Command::none()
            }

            Message::QualityChanged(quality) => {
                self.quality = match quality.as_str() {
                    "Best Available" => VideoQuality::Best,
                    "Worst Available" => VideoQuality::Worst,
                    // "720p" and the like: any height a format really has.
                    other => other
                        .strip_suffix('p')
                        .filter(|h| h.parse::<u32>().is_ok())
                        .map(|h| VideoQuality::Specific(h.to_string()))
                        .unwrap_or(VideoQuality::Best),
                };
                Command::none()
            }

            Message::OutputFormatChanged(label) => {
                // Unknown labels can't come from the pick_list, but degrade
                // to Best rather than panicking if they somehow do.
                self.output_format = OutputFormat::from_label(&label).unwrap_or(OutputFormat::Best);
                Command::none()
            }

            Message::InsecureTlsToggled(enabled) => {
                if let Analysis::Ready(_, _, insecure_tls) = &mut self.analysis {
                    *insecure_tls = enabled;
                }
                Command::none()
            }

            Message::CookiesFromBrowserChanged(value) => {
                self.cookies_from_browser = value;
                Command::none()
            }

            Message::ClipboardMonitoringToggled(enabled) => {
                self.clipboard_monitoring = enabled;
                if enabled {
                    // Fresh watch: the first poll tick only seeds it with
                    // whatever is already on the clipboard, so stale content
                    // copied before opting in never prompts.
                    self.clipboard_watch = ClipboardWatch::new();
                } else {
                    // OFF disables monitoring fully: drop any pending prompt.
                    self.detected_url = None;
                }
                Command::none()
            }

            Message::BrowserBridgeToggled(enabled) => {
                self.browser_bridge = enabled;
                if enabled {
                    // First enable ever: mint the pairing token. It persists
                    // via Save Settings so the extension stays paired.
                    if self.bridge_token.is_none() {
                        self.bridge_token = Some(bridge::generate_token());
                    }
                    self.status_message =
                        "Browser bridge starting — pair the extension with the token below"
                            .to_string();
                } else {
                    // The subscription (and with it the listener) is dropped
                    // by the next `subscription()` pass; nothing is reachable
                    // on the port after that.
                    self.bridge_port = None;
                    self.bridge_error = None;
                    // Drop what the extension queued but that has not started
                    // yet. Without this, a request waiting behind an in-flight
                    // extraction is picked up by `finish_bridge_request` once
                    // that finishes, so a browser-initiated download begins
                    // AFTER the user switched browser integration off.
                    let dropped = self.bridge_pending.len();
                    for request in self.bridge_pending.drain(..) {
                        if let Some(cookies) = request.cookies_file.as_deref() {
                            let _ = std::fs::remove_file(cookies);
                        }
                    }
                    self.status_message = if dropped > 0 {
                        format!("Browser bridge stopped — {dropped} queued request(s) discarded")
                    } else {
                        "Browser bridge stopped".to_string()
                    };
                }
                Command::none()
            }

            Message::CopyBridgeToken => {
                if let Some(token) = &self.bridge_token {
                    match clipboard::set_clipboard_content(token) {
                        Ok(()) => self.status_message = "Pairing token copied".to_string(),
                        Err(e) => {
                            self.status_message = format!("Could not copy token: {e}");
                        }
                    }
                }
                Command::none()
            }

            Message::ArmBridgePairing => {
                // Only meaningful while the bridge is up: with the toggle OFF
                // there is no listener, so arming would just confuse (the
                // Settings view only shows the button when ON, this guards
                // the message itself).
                if self.browser_bridge && self.bridge_token.is_some() {
                    self.bridge_pairing.arm();
                    self.status_message = format!(
                        "Pairing window open for {}s — click “Pair automatically” in the \
                         extension's options page",
                        bridge::PAIRING_WINDOW.as_secs()
                    );
                }
                Command::none()
            }

            Message::BridgeEventReceived(event) => {
                match event {
                    BridgeEvent::Started(port) => {
                        self.bridge_port = Some(port);
                        self.bridge_error = None;
                    }
                    BridgeEvent::Failed(e) => {
                        self.bridge_port = None;
                        self.bridge_error = Some(e);
                    }
                    BridgeEvent::Request(req) => {
                        // Non-intrusive: a status-bar note, and the normal
                        // extract → auto-download path (I-2). If an
                        // extraction is already running, queue it.
                        self.status_message =
                            format!("URL received from browser extension: {}", req.url);
                        if self.is_extracting || self.bridge_active.is_some() {
                            self.bridge_pending.push_back(req);
                        } else {
                            self.start_bridge_request(req);
                        }
                    }
                }
                Command::none()
            }

            Message::ClipboardTick => {
                if self.clipboard_monitoring {
                    // Read errors are ignored silently: a transient clipboard
                    // failure is not actionable, and logging could leak
                    // clipboard-adjacent details.
                    if let Ok(content) = clipboard::get_clipboard_content() {
                        if let Some(url) = self.clipboard_watch.observe(&content) {
                            // Don't re-offer what's already in the URL input
                            // (e.g. the user copied it out of the app).
                            if url != self.url_input {
                                self.detected_url = Some(url);
                            }
                        }
                    }
                }
                Command::none()
            }

            Message::ConfirmDetectedUrl => {
                if let Some(url) = self.detected_url.take() {
                    // Same path as a pasted link: checked, then started from
                    // the New Download screen (I-2: GUI never drives the
                    // engine directly).
                    self.url_input = url;
                    self.url_error = None;
                    self.analysis = Analysis::Idle;
                    self.current_view = View::Main;
                    self.check_link();
                }
                Command::none()
            }

            Message::DismissDetectedUrl => {
                self.detected_url = None;
                Command::none()
            }

            Message::UpdateCheckCompleted(result) => {
                // Settings shows what was found; the banner only offers a
                // version the user hasn't skipped. Nothing else speaks up.
                let at = chrono::Local::now().format("%H:%M").to_string();
                self.update_status = match result {
                    Ok(Some(info)) => {
                        let (version, page) = (info.version.clone(), info.html_url.clone());
                        if self.update_skip_version.as_deref() != Some(info.version.as_str()) {
                            self.update_available = Some(info);
                        }
                        UpdateStatus::Available { version, page, at }
                    }
                    Ok(None) => UpdateStatus::UpToDate { at },
                    Err(reason) => UpdateStatus::Failed { reason, at },
                };
                Command::none()
            }

            Message::CheckForUpdatesNow => {
                // Both checks, each at most once a minute.
                let now = Instant::now();
                let app_check = self.update_status != UpdateStatus::Checking
                    && !checked_too_recently(self.update_checked_at, now);
                let engine_check = cfg!(target_os = "macos")
                    && !matches!(
                        self.engine_status,
                        EngineStatus::Checking | EngineStatus::Installing { .. }
                    )
                    && !checked_too_recently(self.engine_checked_at, now);
                if !app_check && !engine_check {
                    self.status_message =
                        "Checked less than a minute ago; try again in a moment".to_string();
                    return Command::none();
                }
                let mut commands = Vec::new();
                if app_check {
                    self.update_status = UpdateStatus::Checking;
                    self.update_checked_at = Some(now);
                    commands.push(update_check_command(
                        Arc::clone(&self.db_manager),
                        self.update_etag.clone(),
                    ));
                }
                if engine_check {
                    self.engine_status = EngineStatus::Checking;
                    self.engine_checked_at = Some(now);
                    commands.push(Command::perform(check_engine(), Message::EngineChecked));
                }
                Command::batch(commands)
            }

            Message::RunDiagnostics => {
                if self.diagnostics_running {
                    return Command::none();
                }
                self.diagnostics_running = true;
                Command::perform(
                    crate::utils::diagnostics::report(),
                    Message::DiagnosticsReady,
                )
            }

            Message::DiagnosticsReady(report) => {
                self.diagnostics_running = false;
                self.diagnostics = Some(report);
                Command::none()
            }

            Message::EngineChecked(result) => {
                self.engine_status = match result {
                    // Already installed for the next launch: not news again.
                    Ok((_, latest)) if chosen_engine().as_deref() == Some(latest.as_str()) => {
                        EngineStatus::Installed { version: latest }
                    }
                    Ok((in_use, latest)) => engine_status_after_check(in_use, latest),
                    Err(reason) => {
                        tracing::warn!("download-compatibility check: {reason}");
                        EngineStatus::Failed {
                            reason,
                            retry: None,
                        }
                    }
                };
                // New Download offers it; a failed check stays in Settings.
                self.engine_banner = matches!(self.engine_status, EngineStatus::Available { .. });
                Command::none()
            }

            Message::InstallEngineUpdate => {
                let latest = match &self.engine_status {
                    EngineStatus::Available { latest, .. } => latest.clone(),
                    EngineStatus::Failed {
                        retry: Some(latest),
                        ..
                    } => latest.clone(),
                    _ => return Command::none(),
                };
                self.engine_banner = true;
                install_engine_command(&mut self.engine_status, latest)
            }

            Message::EngineInstalled(result) => {
                let retry = match &self.engine_status {
                    EngineStatus::Installing { latest } => Some(latest.clone()),
                    _ => None,
                };
                self.engine_status = match result {
                    Ok(version) => EngineStatus::Installed { version },
                    Err(reason) => {
                        tracing::warn!("download-compatibility update: {reason}");
                        EngineStatus::Failed { reason, retry }
                    }
                };
                Command::none()
            }

            Message::DismissEngineBanner => {
                self.engine_banner = false;
                Command::none()
            }

            Message::UseIncludedEngine => {
                self.engine_status = match use_included_engine() {
                    Ok(()) => EngineStatus::IncludedNextLaunch,
                    Err(reason) => EngineStatus::Failed {
                        reason,
                        retry: None,
                    },
                };
                Command::none()
            }

            Message::CopyDiagnostics => {
                if let Some(report) = &self.diagnostics {
                    self.status_message = match clipboard::set_clipboard_content(report) {
                        Ok(()) => "Diagnostics copied".to_string(),
                        Err(e) => format!("Could not copy the diagnostics: {e}"),
                    };
                }
                Command::none()
            }

            Message::OpenUpdateDownloadPage => {
                // The release page in the browser. Its address comes from
                // GitHub's answer, so only this project's releases open.
                let page = match (&self.update_available, &self.update_status) {
                    (Some(info), _) => Some(info.html_url.clone()),
                    (None, UpdateStatus::Available { page, .. }) => Some(page.clone()),
                    _ => None,
                };
                match page.as_deref().and_then(release_address) {
                    Some(page) => {
                        return open_in_background(
                            page.into(),
                            "Could not open the release page".to_string(),
                        );
                    }
                    None if page.is_some() => self.status_message = NOT_OURS.to_string(),
                    None => {}
                }
                Command::none()
            }

            Message::DownloadUpdate => {
                // The browser downloads the new version's file for this
                // platform (see `update_target`); installing it stays the
                // user's step.
                if let Some(info) = &self.update_available {
                    match update_target(info, std::env::consts::OS, std::env::consts::ARCH) {
                        Some(target) => {
                            return open_in_background(
                                target.into(),
                                "Could not start the download".to_string(),
                            );
                        }
                        None => self.status_message = NOT_OURS.to_string(),
                    }
                }
                Command::none()
            }

            Message::DismissUpdateBanner => {
                self.update_available = None;
                Command::none()
            }

            Message::SkipUpdateVersion => {
                // From the banner or, after Later, from Settings.
                let version = match (&self.update_available, &self.update_status) {
                    (Some(info), _) => Some(info.version.clone()),
                    (None, UpdateStatus::Available { version, .. }) => Some(version.clone()),
                    _ => None,
                };
                if let Some(version) = version {
                    self.update_available = None;
                    self.update_skip_version = Some(version.clone());
                    let db_manager = Arc::clone(&self.db_manager);
                    return Command::perform(
                        async move {
                            db_manager
                                .save_setting("update_skip_version", &version)
                                .await
                                .map_err(|e| e.to_string())
                        },
                        Message::UpdateSkipSaved,
                    );
                }
                Command::none()
            }

            Message::UpdateSkipSaved(result) => {
                // Worst case the skip only lasts this run; never a user-facing
                // error for a background nicety.
                if let Err(e) = result {
                    tracing::debug!("failed to persist skipped update version: {e}");
                }
                Command::none()
            }

            Message::CheckUpdatesToggled(enabled) => {
                // The check runs at launch, so the new value applies from the
                // next start; Save Settings persists it.
                self.check_updates_on_launch = enabled;
                Command::none()
            }

            Message::SaveSettings => {
                self.location_error =
                    download_location_conflict(Path::new(&self.download_location));
                if self.location_error.is_some() {
                    return Command::none();
                }
                let settings = AppSettings {
                    download_location: PathBuf::from(&self.download_location),
                    segments: self.segments_per_download,
                    max_concurrent: self.max_concurrent,
                    quality: self.quality.clone(),
                    chunk_size: 8192,
                    retry_attempts: 3,
                    enable_resume: true,
                    cookies_from_browser: {
                        let t = self.cookies_from_browser.trim();
                        if t.is_empty() {
                            None
                        } else {
                            Some(t.to_string())
                        }
                    },
                    cookies_file: None,
                    clipboard_monitoring: self.clipboard_monitoring,
                    output_format: self.output_format.clone(),
                    check_updates_on_launch: self.check_updates_on_launch,
                    browser_bridge: self.browser_bridge,
                    bridge_token: self.bridge_token.clone(),
                };

                // Save settings to database. The result is surfaced (see
                // SettingsSaved) instead of being swallowed — previously the
                // closure ignored it and always switched to Main, so a failed
                // save looked successful.
                let db_manager = Arc::clone(&self.db_manager);
                Command::perform(
                    async move {
                        save_settings_to_db(&db_manager, &settings)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::SettingsSaved,
                )
            }

            Message::SettingsSaved(result) => {
                match result {
                    Ok(()) => {
                        self.status_message = "Settings saved".to_string();
                        self.url_error = None;
                        self.current_view = View::Main;
                    }
                    Err(e) => {
                        // Keep the user on Settings and show why it failed.
                        self.status_message = format!("Failed to save settings: {e}");
                    }
                }
                Command::none()
            }

            Message::Tick => Command::none(), // No polling needed
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        // Create a backend subscription using the receiver in self.
        // We use a wrapper struct to handle the Hash identity for unfold.
        struct BackendListener(Arc<Mutex<Option<mpsc::Receiver<BackendEvent>>>>);

        impl std::hash::Hash for BackendListener {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                // Hash the pointer address of the Arc to ensure identity stability
                (Arc::as_ptr(&self.0) as usize).hash(state);
            }
        }

        // We use unfold. State::Starting(Listener), State::Ready(Rx), State::Empty
        enum State {
            Starting(BackendListener),
            Ready(mpsc::Receiver<BackendEvent>),
            Empty,
        }

        let listener = BackendListener(self.backend_receiver.clone());

        let backend_events = iced::subscription::unfold(
            "backend-listener",
            State::Starting(listener),
            |state| async move {
                match state {
                    State::Starting(wrapper) => {
                        let rx_opt = wrapper.0.lock().unwrap().take();
                        if let Some(rx) = rx_opt {
                            let mut rx = rx;
                            match rx.recv().await {
                                Some(event) => (
                                    Message::BackendEventReceived(Box::new(event)),
                                    State::Ready(rx),
                                ),
                                None => std::future::pending().await,
                            }
                        } else {
                            std::future::pending().await
                        }
                    }
                    State::Ready(mut rx) => match rx.recv().await {
                        Some(event) => (
                            Message::BackendEventReceived(Box::new(event)),
                            State::Ready(rx),
                        ),
                        None => std::future::pending().await,
                    },
                    State::Empty => std::future::pending().await,
                }
            },
        );

        // Clipboard monitoring is a second, opt-in subscription: while the
        // toggle is ON, poll the clipboard every 2s (`iced::time::every`,
        // tokio backend). Turning the toggle OFF removes the subscription
        // entirely — no timer runs and the clipboard is never read.
        let mut subscriptions = vec![backend_events];
        if self.clipboard_monitoring {
            subscriptions.push(
                iced::time::every(std::time::Duration::from_secs(2))
                    .map(|_| Message::ClipboardTick),
            );
        }
        // Browser bridge (opt-in): while the toggle is ON, this subscription
        // owns the loopback listener; toggling OFF drops the future and with
        // it the listener — nothing stays bound to the port.
        if self.browser_bridge {
            if let Some(token) = self.bridge_token.clone() {
                subscriptions.push(
                    bridge_subscription(token, self.bridge_pairing.clone())
                        .map(Message::BridgeEventReceived),
                );
            }
            // While a pairing window is open, tick once a second so the
            // Settings countdown stays current (each message triggers a
            // re-render; `Tick` itself is a no-op). The subscription is
            // dropped as soon as the window closes or expires.
            if matches!(
                self.bridge_pairing.status(),
                bridge::PairingStatus::Armed { .. }
            ) {
                subscriptions.push(
                    iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::Tick),
                );
            }
        }
        Subscription::batch(subscriptions)
    }

    fn theme(&self) -> Self::Theme {
        crate::gui::theme::app_theme()
    }

    fn view(&self) -> Element<'_, Message> {
        use crate::gui::theme;
        use iced::widget::{button, column, container, row, text, Space};
        use iced::Length;

        // With the merged macOS titlebar (fullsize content view, see
        // `main.rs`) the native traffic lights float over the top-left of
        // the window; extra top padding keeps them clear of the wordmark.
        // Other platforms keep a real titlebar above the content, so the
        // original uniform padding stands.
        #[cfg(target_os = "macos")]
        let wordmark_padding = iced::Padding {
            top: 38.0,
            right: 20.0,
            bottom: 20.0,
            left: 20.0,
        };
        #[cfg(not(target_os = "macos"))]
        let wordmark_padding = iced::Padding::new(20.0);

        let nav = |kind: Icon, label: &str, view: View, message: Message, count: usize| {
            let selected = self.current_view == view;
            let mut entry = row![
                icons::icon(
                    kind,
                    18.0,
                    if selected {
                        theme::accent()
                    } else {
                        theme::fg_2()
                    }
                ),
                text(label.to_string()).size(14).font(if selected {
                    theme::FONT_UI_SEMIBOLD
                } else {
                    theme::FONT_UI
                }),
            ]
            .spacing(12)
            .align_items(Alignment::Center);
            if count > 0 {
                entry = entry.push(Space::with_width(Length::Fill)).push(
                    container(
                        text(count.to_string())
                            .size(11)
                            .font(theme::FONT_UI_SEMIBOLD)
                            .style(theme::fg_on_accent()),
                    )
                    .padding([1, 7])
                    .style(iced::theme::Container::Custom(Box::new(theme::Pill(
                        theme::accent(),
                    )))),
                );
            }
            button(entry)
                .style(iced::theme::Button::Custom(Box::new(if selected {
                    theme::SidebarButtonStyle::Active
                } else {
                    theme::SidebarButtonStyle::Inactive
                })))
                .width(Length::Fill)
                .padding([9, 12])
                .on_press(message)
        };
        let active = self
            .active_downloads
            .iter()
            .filter(|t| matches!(t.status.as_str(), "Downloading" | "Queued" | "Paused"))
            .count();

        // Sidebar: the app's icon and name, the four places, the version.
        let sidebar = container(
            column![
                container(
                    row![
                        iced::widget::image(iced::widget::image::Handle::from_memory(APP_ICON_PNG))
                            .width(Length::Fixed(28.0))
                            .height(Length::Fixed(28.0)),
                        text("Rustloader")
                            .size(17)
                            .font(theme::FONT_UI_SEMIBOLD)
                            .style(theme::fg_1()),
                    ]
                    .spacing(10)
                    .align_items(Alignment::Center),
                )
                .padding(wordmark_padding),
                nav(
                    Icon::NewDownload,
                    "New Download",
                    View::Main,
                    Message::SwitchToMain,
                    0
                ),
                nav(
                    Icon::Queue,
                    "Queue",
                    View::Queue,
                    Message::SwitchToQueue,
                    active
                ),
                nav(
                    Icon::History,
                    "History",
                    View::History,
                    Message::SwitchToHistory,
                    0
                ),
                nav(
                    Icon::Settings,
                    "Settings",
                    View::Settings,
                    Message::SwitchToSettings,
                    0
                ),
                Space::with_height(Length::Fill),
                container({
                    use crate::utils::version;
                    let mut lines = column![text(format!("Version {}", version::VERSION))
                        .size(11)
                        .style(theme::fg_3())];
                    if !version::COMMIT.is_empty() {
                        lines = lines.push(
                            text(format!("Development build {}", version::COMMIT))
                                .size(11)
                                .style(theme::fg_3()),
                        );
                    }
                    lines.spacing(2)
                })
                .padding([12, 12]),
            ]
            .spacing(2)
            .padding(8)
            .height(Length::Fill),
        )
        .width(Length::Fixed(196.0))
        .height(Length::Fill)
        .style(iced::theme::Container::Custom(Box::new(
            theme::SidebarContainer,
        )));

        let content = match self.current_view {
            View::Main => {
                use crate::gui::views::{main_view, MainProps};
                main_view(MainProps {
                    url: &self.url_input,
                    url_error: self.url_error.as_deref(),
                    analysis: &self.analysis,
                    starting: self.pending_start.is_some(),
                    show_advanced: self.show_advanced,
                    show_error_details: self.show_error_details,
                    quality: self.quality.display_label(),
                    output_format: self.output_format.label(),
                    segments: self.segments_per_download,
                    download_location: &self.download_location,
                    detected_url: self.detected_url.as_deref(),
                    update_available: self.update_available.as_ref().map(|u| u.version.as_str()),
                    component_update: if self.engine_banner {
                        use crate::gui::views::ComponentUpdate;
                        match &self.engine_status {
                            EngineStatus::Available { .. } => Some(ComponentUpdate::Available),
                            EngineStatus::Installing { .. } => Some(ComponentUpdate::Updating),
                            EngineStatus::Installed { .. } => Some(ComponentUpdate::Done),
                            EngineStatus::Failed {
                                reason,
                                retry: Some(_),
                            } => Some(ComponentUpdate::Failed(reason.clone())),
                            _ => None,
                        }
                    } else {
                        None
                    },
                    thumbnail: match &self.analysis {
                        Analysis::Ready(_, info, _) => self.thumbnails.get(&info.url).cloned(),
                        _ => None,
                    },
                })
            }
            View::Queue => crate::gui::views::queue_view(
                &self.active_downloads,
                self.show_advanced,
                &self.thumbnails,
            ),
            View::Settings => {
                use crate::gui::views::{settings_view, SettingsProps};
                settings_view(SettingsProps {
                    section: self.settings_section,
                    show_advanced: self.show_advanced,
                    light: crate::gui::theme::is_light(),
                    download_location: &self.download_location,
                    location_error: self.location_error.as_deref(),
                    max_concurrent: self.max_concurrent,
                    segments: self.segments_per_download,
                    quality: &self.quality.display_label(),
                    cookies_from_browser: &self.cookies_from_browser,
                    detected_browsers: &self.cookie_browser_options,
                    clipboard_monitoring: self.clipboard_monitoring,
                    check_updates_on_launch: self.check_updates_on_launch,
                    browser_bridge: self.browser_bridge,
                    bridge_token: self.bridge_token.as_deref(),
                    bridge_port: self.bridge_port,
                    bridge_error: self.bridge_error.as_deref(),
                    pairing_status: self.bridge_pairing.status(),
                    update_status: &self.update_status,
                    update_skipped: matches!(
                        &self.update_status,
                        UpdateStatus::Available { version, .. }
                            if self.update_skip_version.as_deref() == Some(version.as_str())
                    ),
                    diagnostics: self.diagnostics.as_deref(),
                    diagnostics_running: self.diagnostics_running,
                    engine_status: &self.engine_status,
                    engine_update_in_use: self.engine_update_in_use.as_deref(),
                })
            }
            View::History => {
                use crate::gui::views::history_view;
                history_view(
                    &self.history,
                    self.history_loading,
                    self.history_error.as_deref(),
                )
            }
        };

        // UI-01: one line of feedback under every page. It was set by many
        // handlers (failed saves, refused commands, startup warnings) but
        // never drawn.
        let mut page = column![container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(20)];
        if !self.status_message.is_empty() || active > 0 {
            page = page.push(
                // First line only: a multi-line error would squeeze the page.
                container(
                    row![
                        text(self.status_message.lines().next().unwrap_or_default())
                            .size(13)
                            .shaping(theme::SHAPING_CONTENT)
                            .style(theme::fg_2())
                            .width(Length::Fill),
                        text(match active {
                            0 => String::new(),
                            1 => "1 active download".to_string(),
                            n => format!("{n} active downloads"),
                        })
                        .size(13)
                        .style(theme::fg_3()),
                    ]
                    .spacing(12),
                )
                .padding(iced::Padding {
                    top: 0.0,
                    right: 20.0,
                    bottom: 12.0,
                    left: 20.0,
                }),
            );
        }

        // Combine Sidebar and Content
        let main_layout = row![sidebar, page];

        // Wrap in the flat near-black window background
        container(main_layout)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(iced::theme::Container::Custom(Box::new(
                theme::WindowContainer,
            )))
            .into()
    }
}

/// Ask GitHub whether a newer Rustloader exists, keeping the ETag that
/// `etag_to_store` allows.
fn update_check_command(db: Arc<DatabaseManager>, etag: Option<String>) -> Command<Message> {
    Command::perform(
        async move {
            let Some(result) = update_check::check_if_enabled(
                true,
                update_check::LATEST_RELEASE_URL,
                env!("CARGO_PKG_VERSION"),
                etag,
            )
            .await
            else {
                return Ok(None);
            };
            let outcome = result?;
            if let Some(etag) = update_check::etag_to_store(&outcome) {
                let _ = db.save_setting("update_check_etag", etag).await;
            }
            Ok(outcome.update)
        },
        Message::UpdateCheckCompleted,
    )
}

/// The engine update this launch uses: the one put on PATH at startup.
fn engine_update_in_use() -> Option<String> {
    #[cfg(target_os = "macos")]
    return crate::utils::engine_update::in_use().map(|a| a.version.clone());
    #[cfg(not(target_os = "macos"))]
    None
}

/// The engine update chosen for the next launch, if any.
fn chosen_engine() -> Option<String> {
    #[cfg(target_os = "macos")]
    return crate::utils::engine_update::chosen_version();
    #[cfg(not(target_os = "macos"))]
    None
}

/// A failure reason fit for the ordinary interface: the plain ones as they
/// are, anything technical (paths, versions, component names) as a general
/// sentence. The full reason is in the log and in Diagnostics.
pub fn plain_update_reason(reason: &str, installing: bool) -> String {
    const PLAIN: [&str; 7] = [
        "no internet connection",
        "GitHub didn't answer in time",
        "GitHub is limiting checks right now; try again later",
        "GitHub gave an unexpected answer",
        "the update couldn't be verified",
        "the download didn't match its published checksum",
        "Rustloader's data folder isn't ready",
    ];
    if PLAIN.contains(&reason) || reason.starts_with("GitHub answered ") {
        reason.to_string()
    } else if installing {
        "the update couldn't be installed".to_string()
    } else {
        "the check couldn't be completed".to_string()
    }
}

/// The version of the engine in use and of the latest official release.
async fn check_engine() -> Result<(String, String), String> {
    #[cfg(target_os = "macos")]
    {
        use crate::utils::engine_update;
        let path = crate::utils::platform::ytdlp_path()
            .ok_or_else(|| "no video engine was found".to_string())?;
        let in_use = engine_update::version_of(&path)
            .await
            .map_err(|e| format!("the engine in use didn't answer: {e}"))?;
        let latest = engine_update::latest_version(engine_update::RELEASES_API).await?;
        Ok((in_use, latest))
    }
    #[cfg(not(target_os = "macos"))]
    Err("on this system it is updated with Rustloader".to_string())
}

/// "Up to date" only when both versions are real and the release isn't newer.
fn engine_status_after_check(in_use: String, latest: String) -> EngineStatus {
    #[cfg(target_os = "macos")]
    {
        use crate::utils::engine_update::{is_newer, is_version};
        if !is_version(&in_use) {
            return EngineStatus::Failed {
                reason: format!("the engine in use reports an unexpected version ({in_use})"),
                retry: None,
            };
        }
        if is_newer(&latest, &in_use) {
            return EngineStatus::Available { in_use, latest };
        }
        EngineStatus::UpToDate { in_use }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = latest;
        EngineStatus::UpToDate { in_use }
    }
}

fn install_engine_command(status: &mut EngineStatus, latest: String) -> Command<Message> {
    #[cfg(target_os = "macos")]
    {
        use crate::utils::engine_update;
        let Some(root) = engine_update::components_dir() else {
            *status = EngineStatus::Failed {
                reason: "Rustloader's data folder isn't ready".to_string(),
                retry: None,
            };
            return Command::none();
        };
        *status = EngineStatus::Installing {
            latest: latest.clone(),
        };
        let running = engine_update::in_use().map(|a| a.version.clone());
        Command::perform(
            async move {
                engine_update::install(
                    engine_update::DOWNLOADS,
                    &latest,
                    &root,
                    running.as_deref(),
                    engine_update::yt_dlp_key(),
                )
                .await
                .map(|()| latest)
            },
            Message::EngineInstalled,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = latest;
        *status = EngineStatus::Failed {
            reason: "on this system it is updated with Rustloader".to_string(),
            retry: None,
        };
        Command::none()
    }
}

fn use_included_engine() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use crate::utils::engine_update;
        let root = engine_update::components_dir()
            .ok_or_else(|| "Rustloader's data folder isn't ready".to_string())?;
        engine_update::use_bundled(&root).map_err(|e| format!("couldn't switch back ({e})"))
    }
    #[cfg(not(target_os = "macos"))]
    Ok(())
}

/// A minute between checks keeps clicks well inside GitHub's limits for
/// unauthenticated requests.
fn checked_too_recently(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(60))
}

/// Shown instead of opening an update address that isn't this project's.
const NOT_OURS: &str =
    "The update's address isn't one of Rustloader's releases, so it wasn't opened";

/// `address` as one the update buttons may open: an
/// `https://github.com/ibra2000sd/rustloader/releases/…` address once parsed,
/// so dot segments are resolved, nothing else (port, user) rides along, and
/// quotes and spaces come back encoded. A text prefix isn't enough: `../`
/// after `releases/` lands in another repository.
fn release_address(address: &str) -> Option<String> {
    let url = reqwest::Url::parse(address).ok()?;
    let ours = url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path_segments().is_some_and(|mut segments| {
            ["ibra2000sd", "rustloader", "releases"]
                .iter()
                .all(|want| segments.next() == Some(*want))
        });
    ours.then(|| url.to_string())
}

/// What Download Update opens on `os`/`arch` (`std::env::consts`): the
/// release's file a person installs from — the disk image on macOS (both
/// architectures), `rustloader-<os>-<arch>.tar.gz` or `.zip` elsewhere — else
/// the release page; never an address that isn't this project's release.
fn update_target(info: &UpdateInfo, os: &str, arch: &str) -> Option<String> {
    let installable = |url: &&String| {
        let name = url.rsplit('/').next().unwrap_or("");
        match os {
            "macos" => name.to_ascii_lowercase().ends_with(".dmg"),
            _ => [".tar.gz", ".zip"]
                .iter()
                .any(|ext| name == format!("rustloader-{os}-{arch}{ext}")),
        }
    };
    info.asset_urls
        .iter()
        .filter(installable)
        .find_map(|url| release_address(url))
        .or_else(|| release_address(&info.html_url))
}

/// The app's icon, shown in the sidebar.
const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/icons/icon_128x128.png");

/// Settings key for whether New Download shows its advanced options.
const SHOW_ADVANCED_KEY: &str = "show_advanced_options";
/// "light" or "dark"; dark when unset.
const APPEARANCE_KEY: &str = "appearance";

/// The raw error for the Details panel: query strings dropped from links
/// (they can carry tokens), and kept short.
pub(crate) fn error_detail(raw: &str) -> String {
    // yt-dlp's advice to route around a block ("use a VPN or a proxy server")
    // is left out: Rustloader never suggests bypassing a site's restrictions.
    // Both of its phrasings name a VPN; a real proxy error stays.
    let kept: String = raw
        .lines()
        .flat_map(|line| line.split_inclusive(". ").chain([" "]))
        .filter(|sentence| !sentence.to_lowercase().contains("vpn"))
        .collect();
    let cleaned: Vec<&str> = kept
        .split_whitespace()
        .map(|word| match word.find("://") {
            Some(_) => word.split(['?', '#']).next().unwrap_or(word),
            None => word,
        })
        .collect();
    let joined = cleaned.join(" ");
    match joined.char_indices().nth(400) {
        Some((cut, _)) => format!("{}…", &joined[..cut]),
        None => joined,
    }
}

/// iced 0.12 wraps only between words, so a long link would run past its
/// container: a zero-width space after every 24 characters of an unbroken run.
pub(crate) fn breakable(detail: &str) -> String {
    let mut out = String::with_capacity(detail.len() + detail.len() / 8);
    let mut run = 0;
    for c in detail.chars() {
        out.push(c);
        run = if c.is_whitespace() { 0 } else { run + 1 };
        if run == 24 {
            out.push('\u{200B}');
            run = 0;
        }
    }
    out
}

/// The quality choices a checked video really has: its video heights, best
/// first, after "Best Available".
pub fn quality_choices(info: &VideoInfo) -> Vec<String> {
    let mut heights: Vec<u32> = info
        .formats
        .iter()
        .filter(|f| f.vcodec.as_deref().is_some_and(|v| v != "none"))
        .filter_map(|f| f.height)
        .filter(|h| *h > 0)
        .collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    std::iter::once("Best Available".to_string())
        .chain(heights.into_iter().map(|h| format!("{h}p")))
        .collect()
}

/// Build the `Command` that (re)loads download history from the `downloads`
/// table. Shared by `SwitchToHistory`, `RefreshHistory`, and the
/// terminal-event auto-refresh in `BackendEventReceived` below, so all three
/// paths stay in sync.
fn reload_history_command(db_manager: &Arc<DatabaseManager>) -> Command<Message> {
    let db_manager = Arc::clone(db_manager);
    Command::perform(
        async move {
            db_manager
                .get_all_downloads()
                .await
                .map_err(|e| e.to_string())
        },
        Message::HistoryLoaded,
    )
}

/// Load settings from database
async fn load_settings_from_db(db_manager: &DatabaseManager) -> Result<AppSettings> {
    let mut settings = AppSettings::default();

    // Load download location
    if let Some(location) = db_manager.get_setting("download_location").await? {
        settings.download_location = PathBuf::from(location);
    }

    // Load max concurrent
    if let Some(value) = db_manager.get_setting("max_concurrent").await? {
        if let Ok(val) = value.parse::<usize>() {
            settings.max_concurrent = val;
        }
    }

    // Load segments
    if let Some(value) = db_manager.get_setting("segments").await? {
        if let Ok(val) = value.parse::<usize>() {
            settings.segments = val;
        }
    }

    // Load quality. A numeric value is a saved `Specific` height (see
    // `save_settings_to_db`); anything else — including the legacy "Custom"
    // that older builds wrote for every `Specific` choice — falls back to Best.
    if let Some(value) = db_manager.get_setting("quality").await? {
        settings.quality = match value.as_str() {
            "Best" => VideoQuality::Best,
            "Worst" => VideoQuality::Worst,
            h if h.parse::<u32>().is_ok() => VideoQuality::Specific(h.to_string()),
            _ => VideoQuality::Best,
        };
    }

    // Load cookies-from-browser (empty string => unset)
    if let Some(value) = db_manager.get_setting("cookies_from_browser").await? {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            settings.cookies_from_browser = Some(trimmed.to_string());
        }
    }

    // Load clipboard monitoring (absent/unparsable => default OFF)
    if let Some(value) = db_manager.get_setting("clipboard_monitoring").await? {
        if let Ok(val) = value.parse::<bool>() {
            settings.clipboard_monitoring = val;
        }
    }

    // Load output format (absent/unknown => Best, i.e. no conversion)
    if let Some(value) = db_manager.get_setting("output_format").await? {
        settings.output_format = OutputFormat::from_key(&value);
    }

    // Load update-check opt-out (absent/unparsable => default ON)
    if let Some(value) = db_manager.get_setting("check_updates_on_launch").await? {
        if let Ok(val) = value.parse::<bool>() {
            settings.check_updates_on_launch = val;
        }
    }

    // Load browser-bridge toggle + pairing token (absent => default OFF)
    if let Some(value) = db_manager.get_setting("browser_bridge").await? {
        if let Ok(val) = value.parse::<bool>() {
            settings.browser_bridge = val;
        }
    }
    if let Some(value) = db_manager.get_setting("bridge_token").await? {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            settings.bridge_token = Some(trimmed.to_string());
        }
    }

    Ok(settings)
}

/// Save settings to database
async fn save_settings_to_db(db_manager: &DatabaseManager, settings: &AppSettings) -> Result<()> {
    db_manager
        .save_setting(
            "download_location",
            &settings.download_location.to_string_lossy(),
        )
        .await?;
    db_manager
        .save_setting("max_concurrent", &settings.max_concurrent.to_string())
        .await?;
    db_manager
        .save_setting("segments", &settings.segments.to_string())
        .await?;

    // `Specific` persists its height (e.g. "480") so it round-trips; it used
    // to be flattened to "Custom", which loaded back as Best.
    let quality_str = match &settings.quality {
        VideoQuality::Best => "Best".to_string(),
        VideoQuality::Worst => "Worst".to_string(),
        VideoQuality::Specific(h) => h.clone(),
    };
    db_manager.save_setting("quality", &quality_str).await?;

    db_manager
        .save_setting(
            "cookies_from_browser",
            settings.cookies_from_browser.as_deref().unwrap_or(""),
        )
        .await?;

    db_manager
        .save_setting(
            "clipboard_monitoring",
            &settings.clipboard_monitoring.to_string(),
        )
        .await?;

    db_manager
        .save_setting("output_format", settings.output_format.as_key())
        .await?;

    db_manager
        .save_setting(
            "check_updates_on_launch",
            &settings.check_updates_on_launch.to_string(),
        )
        .await?;

    db_manager
        .save_setting("browser_bridge", &settings.browser_bridge.to_string())
        .await?;

    db_manager
        .save_setting(
            "bridge_token",
            settings.bridge_token.as_deref().unwrap_or(""),
        )
        .await?;

    Ok(())
}

// `make_error_user_friendly` now lives in `crate::utils` so the CLI and GUI
// share one implementation (see `src/utils/error.rs`).
use crate::utils::make_error_user_friendly;

#[cfg(test)]
mod settings_tests {
    use super::{load_settings_from_db, save_settings_to_db};
    use crate::database::{initialize_database, DatabaseManager};
    use crate::utils::config::AppSettings;

    // Proves the settings save actually writes a row and round-trips. The GUI
    // bug was that the save's Result was swallowed; here we assert the
    // persistence layer used by SaveSettings genuinely writes and reloads.
    #[tokio::test]
    async fn save_settings_writes_and_reloads_from_db() {
        let dir = std::env::temp_dir().join(format!("rl-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("settings.db");
        let _ = std::fs::remove_file(&db_path);
        let db_url = format!("sqlite://{}?mode=rwc", db_path.display());

        let pool = initialize_database(&db_url).await.expect("init db");
        let db = DatabaseManager::new(pool);

        let settings = AppSettings {
            max_concurrent: 7,
            segments: 12,
            cookies_from_browser: Some("firefox".to_string()),
            clipboard_monitoring: true,
            // OFF is the non-default, so a successful reload proves the
            // opt-out actually persists.
            check_updates_on_launch: false,
            // ON + a token are the non-defaults for the browser bridge
            // (F-EXT-001): reloading them proves pairing survives a restart.
            browser_bridge: true,
            bridge_token: Some("deadbeefdeadbeefdeadbeefdeadbeef".to_string()),
            ..AppSettings::default()
        };

        save_settings_to_db(&db, &settings).await.expect("save");

        // A row must exist — the bug was that nothing got persisted at all.
        assert_eq!(
            db.get_setting("cookies_from_browser")
                .await
                .expect("get")
                .as_deref(),
            Some("firefox")
        );

        let loaded = load_settings_from_db(&db).await.expect("load");
        assert_eq!(loaded.cookies_from_browser.as_deref(), Some("firefox"));
        assert_eq!(loaded.max_concurrent, 7);
        assert_eq!(loaded.segments, 12);
        assert!(loaded.clipboard_monitoring);
        assert!(!loaded.check_updates_on_launch);
        assert!(loaded.browser_bridge);
        assert_eq!(
            loaded.bridge_token.as_deref(),
            Some("deadbeefdeadbeefdeadbeefdeadbeef")
        );

        std::fs::remove_file(&db_path).ok();
    }

    // B-GUI-003: a `Specific` quality must survive a save/load round-trip. It
    // used to be flattened to "Custom" on save and loaded back as Best.
    #[tokio::test]
    async fn specific_quality_round_trips_through_db() {
        use crate::utils::config::{OutputFormat, VideoQuality};

        let dir = std::env::temp_dir().join(format!("rl-quality-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("settings.db");
        let _ = std::fs::remove_file(&db_path);
        let db_url = format!("sqlite://{}?mode=rwc", db_path.display());

        let pool = initialize_database(&db_url).await.expect("init db");
        let db = DatabaseManager::new(pool);

        let settings = AppSettings {
            quality: VideoQuality::Specific("480".to_string()),
            ..AppSettings::default()
        };
        save_settings_to_db(&db, &settings).await.expect("save");
        assert_eq!(
            db.get_setting("quality").await.expect("get").as_deref(),
            Some("480")
        );
        let loaded = load_settings_from_db(&db).await.expect("load");
        assert!(
            matches!(&loaded.quality, VideoQuality::Specific(h) if h == "480"),
            "loaded {:?}",
            loaded.quality
        );

        // The legacy value older builds wrote must not wedge the load.
        db.save_setting("quality", "Custom").await.expect("save");
        let loaded = load_settings_from_db(&db).await.expect("load");
        assert!(matches!(loaded.quality, VideoQuality::Best));

        std::fs::remove_file(&db_path).ok();
    }
}

#[cfg(test)]
mod location_tests {
    use super::download_location_conflict;

    #[test]
    fn a_folder_whose_library_would_be_the_data_folder_is_refused() {
        let data = crate::utils::protected_data_dir().unwrap();
        // `<parent>/Rustloader` is where downloads from `<parent>` are kept.
        let parent = data.parent().unwrap();
        assert!(crate::utils::download_dir_conflict(parent).is_none());
        assert!(download_location_conflict(parent).is_some());
        assert!(download_location_conflict(&data).is_some());
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(download_location_conflict(elsewhere.path()).is_none());
    }
}

#[cfg(all(test, unix))]
mod launcher_tests {
    use super::run_launcher;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn sh(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[tokio::test]
    async fn a_launcher_that_hangs_is_stopped_at_the_limit() {
        let began = Instant::now();
        let result = run_launcher(vec![sh("sleep 30")], Duration::from_millis(200)).await;
        assert!(result.unwrap_err().contains("too long"));
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
    }

    #[tokio::test]
    async fn the_first_launcher_that_starts_decides() {
        let limit = Duration::from_secs(10);
        let missing = || Command::new("/nonexistent/launcher");
        assert!(run_launcher(vec![missing(), sh("exit 0")], limit)
            .await
            .is_ok());
        let refused = run_launcher(vec![sh("exit 3"), sh("exit 0")], limit).await;
        assert!(refused.unwrap_err().contains("refused"));
        assert!(run_launcher(vec![missing()], limit).await.is_err());
    }
}

#[cfg(test)]
mod command_delivery_tests {
    use super::{deliver_command, BackendCommand};
    use tokio::sync::mpsc;

    /// Every one of these carries a user action. `let _ = try_send(...)` used
    /// to discard the refusal, so a Pause, Cancel or Download click could do
    /// nothing at all with nothing said anywhere.
    #[tokio::test]
    async fn a_delivered_command_reports_success_and_arrives() {
        let (tx, mut rx) = mpsc::channel::<BackendCommand>(4);

        assert!(deliver_command(&tx, BackendCommand::ClearCompleted).is_ok());
        assert!(
            matches!(rx.try_recv(), Ok(BackendCommand::ClearCompleted)),
            "the command must actually reach the actor"
        );
    }

    #[tokio::test]
    async fn a_full_queue_is_reported_not_swallowed() {
        let (tx, _rx) = mpsc::channel::<BackendCommand>(1);
        deliver_command(&tx, BackendCommand::ClearCompleted).expect("first fits");

        let message = deliver_command(&tx, BackendCommand::ResumeAll)
            .expect_err("a full queue must not look like success");

        assert!(
            message.to_lowercase().contains("busy"),
            "the user needs to know it did not go through, got: {message}"
        );
    }

    #[tokio::test]
    async fn a_dead_backend_is_reported_not_swallowed() {
        let (tx, rx) = mpsc::channel::<BackendCommand>(4);
        drop(rx);

        let message = deliver_command(&tx, BackendCommand::ClearCompleted)
            .expect_err("a closed channel must not look like success");

        assert!(
            message.to_lowercase().contains("restart"),
            "the message must tell the user what to do, got: {message}"
        );
    }
}

#[cfg(test)]
mod progress_tests {
    use super::{DownloadProgressData, DownloadTaskUI};
    use std::time::{Duration, Instant};

    fn row(downloaded: u64, last_progress_at: Instant) -> DownloadTaskUI {
        DownloadTaskUI {
            id: "t".to_string(),
            title: "t".to_string(),
            url: "https://example.com/v".to_string(),
            progress: 0.4,
            speed: 1024.0,
            status: "Downloading".to_string(),
            downloaded_mb: downloaded as f64 / (1024.0 * 1024.0),
            total_mb: 10.0,
            eta_seconds: Some(30),
            file_path: None,
            error_message: None,
            downloaded_bytes: downloaded,
            last_progress_at,
            was_resumed_after_failure: false,
            details_open: false,
        }
    }

    fn snapshot(downloaded: u64) -> DownloadProgressData {
        DownloadProgressData {
            progress: 0.4,
            speed: 1024.0,
            downloaded,
            total: 10 * 1024 * 1024,
            eta: Some(30),
        }
    }

    /// The regression: the monitor re-sends the task's last snapshot on every
    /// poll, so a frozen download still delivers a steady stream of identical
    /// progress events. Treating each arrival as progress kept the stall clock
    /// permanently fresh and made the Stalled state unreachable.
    #[test]
    fn repeated_identical_snapshots_do_not_refresh_the_stall_clock() {
        let stalled_since = Instant::now() - Duration::from_secs(45);
        let mut task = row(5_000, stalled_since);

        for _ in 0..50 {
            task.apply_progress(&snapshot(5_000));
        }

        assert_eq!(
            task.last_progress_at, stalled_since,
            "an unchanged snapshot must not count as progress"
        );
        assert!(
            task.last_progress_at.elapsed() > Duration::from_secs(30),
            "the row must still read as stalled"
        );
    }

    #[test]
    fn advancing_bytes_refresh_the_stall_clock() {
        let stalled_since = Instant::now() - Duration::from_secs(45);
        let mut task = row(5_000, stalled_since);

        task.apply_progress(&snapshot(6_000));

        assert!(
            task.last_progress_at > stalled_since,
            "real progress must reset the stall clock"
        );
        assert!(task.last_progress_at.elapsed() < Duration::from_secs(5));
        assert_eq!(task.downloaded_bytes, 6_000);
    }

    /// AUD-09: a download paused for longer than the stall threshold used to
    /// read as Stalled the moment it resumed.
    #[test]
    fn resuming_restarts_the_stall_clock() {
        let paused_since = Instant::now() - Duration::from_secs(45);
        let mut task = row(5_000, paused_since);
        task.status = "Paused".to_string();

        task.set_status("Downloading".to_string());

        assert_eq!(task.status, "Downloading");
        assert!(task.last_progress_at.elapsed() < Duration::from_secs(5));
    }

    /// yt-dlp reports nothing while it extracts, or while ffmpeg merges or
    /// remuxes after 100%; Restart would kill that work.
    #[test]
    fn extraction_and_post_processing_are_not_stalls() {
        let quiet_since = Instant::now() - Duration::from_secs(45);
        let mut task = row(5_000, quiet_since);
        assert!(task.is_stalled(), "mid-transfer silence is a stall");

        task.downloaded_bytes = 0;
        task.progress = 0.0;
        assert!(!task.is_stalled(), "nothing received yet");

        task.downloaded_bytes = 10 * 1024 * 1024;
        task.progress = 1.0;
        assert!(!task.is_stalled(), "transfer finished, post-processing");
    }

    #[test]
    fn a_repeated_downloading_status_keeps_the_stall_clock() {
        let stalled_since = Instant::now() - Duration::from_secs(45);
        let mut task = row(5_000, stalled_since);

        task.set_status("Downloading".to_string());

        assert_eq!(task.last_progress_at, stalled_since);
    }

    /// A resumed download re-reports from a lower offset; that is movement,
    /// but not forward movement, so it must not mask a stall on its own.
    #[test]
    fn a_regressing_snapshot_does_not_refresh_the_stall_clock() {
        let stalled_since = Instant::now() - Duration::from_secs(45);
        let mut task = row(5_000, stalled_since);

        task.apply_progress(&snapshot(1_000));

        assert_eq!(task.last_progress_at, stalled_since);
        assert_eq!(
            task.downloaded_bytes, 1_000,
            "the displayed byte count still follows the engine"
        );
    }
}

#[cfg(test)]
mod error_detail_tests {
    use super::{breakable, error_detail};

    #[test]
    fn long_runs_get_break_opportunities() {
        let url = format!("http://a/{}", "x".repeat(60));
        let out = breakable(&format!("failed for {url}"));
        assert_eq!(out.replace('\u{200B}', ""), format!("failed for {url}"));
        assert!(out
            .split(|c: char| c.is_whitespace() || c == '\u{200B}')
            .all(|word| word.chars().count() <= 24));
        assert_eq!(breakable("short words stay"), "short words stay");
    }

    /// yt-dlp 2026.11.23 appends route-around advice to geo errors
    /// (YoutubeDL.py) and to one block page (extractor/common.py).
    #[test]
    fn details_leave_out_advice_to_bypass_a_block() {
        let geo = "ERROR: [youtube] abc: This video is not available from your location due to \
                   geo restriction\nThis video is available in Germany.\nYou might want to use \
                   a VPN or a proxy server (with --proxy) to workaround.";
        let detail = error_detail(geo);
        assert!(
            detail.contains("due to geo restriction") && detail.contains("available in Germany"),
            "{detail}"
        );
        assert!(
            !detail.contains("VPN") && !detail.contains("proxy"),
            "{detail}"
        );

        let blocked = "ERROR: [generic] abc: Access to this webpage has been blocked by Indian \
                       censorship. Use a VPN or proxy server (with --proxy) to route around it.";
        let detail = error_detail(blocked);
        assert!(detail.contains("blocked by Indian censorship."), "{detail}");
        assert!(!detail.contains("VPN"), "{detail}");

        let own_proxy = "Unable to connect to proxy server 10.0.0.1:8080";
        assert_eq!(error_detail(own_proxy), own_proxy);
    }

    #[test]
    fn details_drop_query_strings_and_stay_short() {
        let detail = error_detail("failed for https://a.example/v?token=secret#t=1 now");
        assert_eq!(detail, "failed for https://a.example/v now");
        let long = "x ".repeat(500);
        assert!(error_detail(&long).chars().count() <= 401);
    }
}

#[cfg(test)]
mod update_check_pacing_tests {
    use super::checked_too_recently;
    use std::time::{Duration, Instant};

    #[test]
    fn checks_are_a_minute_apart() {
        let now = Instant::now();
        assert!(!checked_too_recently(None, now), "the first check may run");
        assert!(checked_too_recently(
            Some(now),
            now + Duration::from_secs(59)
        ));
        assert!(!checked_too_recently(
            Some(now),
            now + Duration::from_secs(60)
        ));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod engine_status_tests {
    use super::{engine_status_after_check, EngineStatus};

    #[test]
    fn up_to_date_only_when_both_versions_are_real() {
        assert_eq!(
            engine_status_after_check("2026.11.23".into(), "2026.12.01".into()),
            EngineStatus::Available {
                in_use: "2026.11.23".into(),
                latest: "2026.12.01".into()
            }
        );
        assert_eq!(
            engine_status_after_check("2026.12.01".into(), "2026.12.01".into()),
            EngineStatus::UpToDate {
                in_use: "2026.12.01".into()
            }
        );
        assert!(matches!(
            engine_status_after_check("stable@2026".into(), "2026.12.01".into()),
            EngineStatus::Failed { .. }
        ));
    }
}

#[cfg(test)]
mod torrent_tests {
    use super::{torrent_summary, TorrentSummary};

    #[test]
    fn magnet_links_are_summarised_and_torrent_files_are_files() {
        assert_eq!(
            torrent_summary(
                "magnet:?xt=urn:btih:ABCDEF0123&dn=Some+Name&tr=udp%3A%2F%2Fa&tr=udp%3A%2F%2Fb"
            ),
            Some(TorrentSummary {
                name: Some("Some Name".to_string()),
                hash: Some("abcdef0123".to_string()),
                trackers: 2,
            })
        );
        assert_eq!(
            torrent_summary("magnet:?xt=urn:sha1:XYZ"),
            Some(TorrentSummary {
                name: None,
                hash: None,
                trackers: 0,
            })
        );
        // The .torrent file itself downloads like any other file.
        assert_eq!(
            torrent_summary("https://example.org/ubuntu.iso.torrent"),
            None
        );
        assert_eq!(torrent_summary("https://www.youtube.com/watch?v=x"), None);
        assert_eq!(torrent_summary("not a link"), None);
    }
}

#[cfg(test)]
mod update_reason_tests {
    use super::plain_update_reason;

    #[test]
    fn technical_reasons_stay_out_of_the_ordinary_interface() {
        for plain in [
            "no internet connection",
            "the update couldn't be verified",
            "GitHub answered 404 Not Found",
        ] {
            assert_eq!(plain_update_reason(plain, true), plain);
        }
        assert_eq!(
            plain_update_reason("the new engine reports 2026.11.22, not 2026.11.23", true),
            "the update couldn't be installed"
        );
        assert_eq!(
            plain_update_reason(
                "couldn't create /Users/x/Library/Application Support/Rustloader/components/yt-dlp (denied)",
                true
            ),
            "the update couldn't be installed"
        );
        assert_eq!(
            plain_update_reason("the engine in use didn't answer: it exited with 1", false),
            "the check couldn't be completed"
        );
    }
}

#[cfg(test)]
mod update_target_tests {
    use super::{release_address, update_target};
    use crate::utils::update_check::UpdateInfo;

    const PAGE: &str = "https://github.com/ibra2000sd/rustloader/releases/tag/v0.11.0";

    /// The assets of the published v0.11.0 release (GitHub API, 2026-12-03).
    fn v0_11_0(names: &[&str]) -> UpdateInfo {
        UpdateInfo {
            version: "0.11.0".to_string(),
            html_url: PAGE.to_string(),
            asset_urls: names
                .iter()
                .map(|name| {
                    format!(
                        "https://github.com/ibra2000sd/rustloader/releases/download/v0.11.0/{name}"
                    )
                })
                .collect(),
        }
    }

    const PUBLISHED: [&str; 7] = [
        "Rustloader-0.11.0.dmg",
        "rustloader-chrome-extension-v0.11.0.zip",
        "rustloader-linux-x86_64.tar.gz",
        "rustloader-macos-arm64.tar.gz",
        "rustloader-macos-x86_64.tar.gz",
        "rustloader-windows-x86_64.zip",
        "SHA256SUMS.txt",
    ];

    /// Download Update fetches the file a person installs from: the disk
    /// image on any Mac, the archive named for the system and processor
    /// elsewhere, and the release page when there is none.
    #[test]
    fn download_update_picks_the_installable_file_for_this_platform() {
        let info = v0_11_0(&PUBLISHED);
        let picked = |os, arch| update_target(&info, os, arch).expect("an address");
        let file = |name: &str| {
            format!("https://github.com/ibra2000sd/rustloader/releases/download/v0.11.0/{name}")
        };
        assert_eq!(picked("macos", "x86_64"), file("Rustloader-0.11.0.dmg"));
        assert_eq!(picked("macos", "aarch64"), file("Rustloader-0.11.0.dmg"));
        assert_eq!(
            picked("windows", "x86_64"),
            file("rustloader-windows-x86_64.zip")
        );
        assert_eq!(
            picked("linux", "x86_64"),
            file("rustloader-linux-x86_64.tar.gz")
        );
        // No archive for these: the page, not a near miss.
        assert_eq!(picked("linux", "aarch64"), PAGE);
        assert_eq!(picked("windows", "x86"), PAGE);
        assert_eq!(
            update_target(&v0_11_0(&[]), "macos", "x86_64").as_deref(),
            Some(PAGE)
        );
    }

    /// Only this project's release addresses open, whatever GitHub's answer
    /// held: a file outside them is passed over for the page, and with no
    /// good page nothing opens.
    #[test]
    fn an_address_outside_this_projects_releases_never_opens() {
        for hostile in [
            "https://github.com/ibra2000sd/rustloader/releases/../../../evil/repo/releases/download/v1/Rustloader.dmg",
            "https://github.com/ibra2000sd/rustloader/releases/%2e%2e/%2e%2e/%2e%2e/evil/repo/x.dmg",
            "https://evil@github.com/ibra2000sd/rustloader/releases/download/v1/Rustloader.dmg",
            "http://github.com/ibra2000sd/rustloader/releases/download/v1/Rustloader.dmg",
            "https://github.com.evil.example/ibra2000sd/rustloader/releases/download/v1/Rustloader.dmg",
            "https://github.com:8443/ibra2000sd/rustloader/releases/download/v1/Rustloader.dmg",
            "https://github.com/ibra2000sd/rustloader-evil/releases/download/v1/Rustloader.dmg",
            "https://github.com/ibra2000sd/rustloader/releasesX/download/v1/Rustloader.dmg",
            "file:///Applications/Rustloader.app",
            "not a url",
        ] {
            assert_eq!(release_address(hostile), None, "{hostile}");
            let info = UpdateInfo {
                version: "9.9.9".to_string(),
                html_url: PAGE.to_string(),
                asset_urls: vec![hostile.to_string()],
            };
            assert_eq!(update_target(&info, "macos", "x86_64").as_deref(), Some(PAGE), "{hostile}");
            let info = UpdateInfo {
                html_url: hostile.to_string(),
                asset_urls: Vec::new(),
                ..info
            };
            assert_eq!(update_target(&info, "macos", "x86_64"), None, "{hostile}");
        }
        // A quote can't close the command line `open` builds on Windows.
        let quoted = release_address(
            "https://github.com/ibra2000sd/rustloader/releases/x\" & calc & \".dmg",
        )
        .expect("still this project's releases");
        assert!(!quoted.contains('"') && !quoted.contains(' '), "{quoted}");
        assert_eq!(release_address(PAGE).as_deref(), Some(PAGE));
    }
}
