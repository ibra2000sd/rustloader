//! Main GUI application
#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use crate::backend::{BackendActor, BackendCommand, BackendEvent};
use crate::bridge::{self, BridgeEvent, BridgeRequest};
use crate::database::{initialize_database, DatabaseManager, DownloadRecord};
use crate::extractor::VideoInfo;
use crate::gui::clipboard;
use crate::gui::clipboard_monitor::ClipboardWatch;
use std::time::Instant;
// DownloadProgressData defined below
use crate::cli::sanitize_filename;
use crate::queue::TaskStatus;
use crate::utils::config::{AppSettings, OutputFormat, VideoQuality};
use crate::utils::update_check::{self, UpdateInfo};

use anyhow::Result;
use iced::{executor, Application, Command, Element, Subscription, Theme};
use std::collections::VecDeque;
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
    /// Per-download "Ignore certificate errors (unsafe)" opt-in. In-memory
    /// only (never persisted — no global setting by design) and one-shot: it
    /// applies to the next manually started download, then resets to false.
    /// Bridge-initiated downloads never use it.
    insecure_tls: bool,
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
    // `update_available` drives a dismissible banner whose Download button
    // opens the release page in the browser — the app never self-updates.
    check_updates_on_launch: bool,
    update_available: Option<UpdateInfo>,
    /// Version the user chose "Skip this version" for (persisted); a check
    /// result matching it stays silent.
    update_skip_version: Option<String>,

    // Flags
    is_extracting: bool,
    url_error: Option<String>,
    /// Why the chosen download folder was refused (shown in Settings).
    location_error: Option<String>,
}

/// Application view
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    Main,
    Settings,
    History,
}

/// v0.7.0: Failure category for UI display and recovery hints
#[derive(Debug, Clone, PartialEq)]
pub enum FailureCategory {
    NetworkError,
    AuthError,
    DiskError,
    ParseError,
    UnknownError,
}

impl FailureCategory {
    /// Classify error string into category (pure UI logic)
    pub fn from_error(error: &str) -> Self {
        let lower = error.to_lowercase();
        if lower.contains("timeout")
            || lower.contains("connection")
            || lower.contains("dns")
            || lower.contains("503")
            || lower.contains("network")
            || lower.contains("reset")
        {
            FailureCategory::NetworkError
        } else if lower.contains("401")
            || lower.contains("403")
            || lower.contains("cookie")
            || lower.contains("auth")
            || lower.contains("forbidden")
            || lower.contains("unauthorized")
        {
            FailureCategory::AuthError
        } else if lower.contains("disk")
            || lower.contains("permission")
            || lower.contains("space")
            || lower.contains("full")
        {
            FailureCategory::DiskError
        } else if lower.contains("extractor")
            || lower.contains("format")
            || lower.contains("parse")
            || lower.contains("unsupported")
            || lower.contains("yt-dlp")
        {
            FailureCategory::ParseError
        } else {
            FailureCategory::UnknownError
        }
    }

    /// Get recovery hint for this category
    pub fn recovery_hint(&self) -> &'static str {
        match self {
            FailureCategory::NetworkError => "Check your internet connection or VPN, then retry.",
            FailureCategory::AuthError => {
                "This may require refreshing cookies or login credentials."
            }
            FailureCategory::DiskError => "Free up disk space or change the download directory.",
            FailureCategory::ParseError => "Try a different format or re-add the URL.",
            FailureCategory::UnknownError => "Try again or remove and re-add this download.",
        }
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
    pub error_dismissed: bool,           // v0.7.0: User dismissed error display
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

    // v0.7.0: Recovery actions
    ResetTask(String),      // Cancel + Delete + Re-add as new task
    DismissError(String),   // Hide error display, keep Failed
    RestartStalled(String), // Pause + Resume for stalled tasks

    // View navigation
    SwitchToMain,
    SwitchToSettings,
    SwitchToHistory,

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
    UpdateCheckCompleted(Option<UpdateInfo>), // None covers every no-op case
    OpenUpdateDownloadPage,                   // Open the release page in the browser
    DismissUpdateBanner,                      // Hide the banner for this run
    SkipUpdateVersion,                        // Never offer this version again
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
        if !self.send_command(BackendCommand::ExtractInfo {
            url: req.url.clone(),
            cookies_file: req.cookies_file.clone(),
        }) {
            return;
        }
        self.is_extracting = true;
        self.bridge_active = Some(req);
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

        let db_pool = rt
            .block_on(initialize_database(&db_url))
            .expect("Failed to initialize database");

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
        let location_conflict = crate::utils::download_dir_conflict(&settings.download_location);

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
                .map(|w| format!("⚠️  {w}"))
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
            insecure_tls: false,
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
            is_extracting: false,
            url_error: location_conflict.clone(),
            location_error: location_conflict,
        };

        // Fire the once-per-launch update check as an async Command so
        // startup never waits on the network; when the toggle is OFF,
        // `check_if_enabled` returns immediately without any request. Every
        // failure resolves to None (silent, debug-logged in the module).
        let enabled = settings.check_updates_on_launch;
        let db_for_etag = Arc::clone(&app.db_manager);
        let update_check_cmd = Command::perform(
            async move {
                let outcome = update_check::check_if_enabled(
                    enabled,
                    update_check::LATEST_RELEASE_URL,
                    env!("CARGO_PKG_VERSION"),
                    update_etag,
                )
                .await?;
                // Persist the validator only for up-to-date answers, so a
                // pending update keeps re-fetching a full 200 (and re-offers
                // the banner) on later launches; up-to-date launches get a
                // free 304 instead.
                if outcome.update.is_none() {
                    if let Some(etag) = &outcome.etag {
                        let _ = db_for_etag.save_setting("update_check_etag", etag).await;
                    }
                }
                outcome.update
            },
            Message::UpdateCheckCompleted,
        );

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
                self.url_error = None; // Clear error when user types
                Command::none()
            }

            Message::DownloadButtonPressed => {
                if !self.url_input.is_empty() && !self.is_extracting {
                    self.status_message = "Extracting video information...".to_string();

                    // Send extract command to backend
                    let url = self.url_input.clone();
                    // The flag is cleared only by `ExtractionCompleted`, so it
                    // must not be raised for a command the backend never got.
                    if self.send_command(BackendCommand::ExtractInfo {
                        url,
                        cookies_file: None,
                    }) {
                        self.is_extracting = true;
                    }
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
                        self.status_message = "URL pasted from clipboard".to_string();
                    }
                    Err(e) => {
                        self.status_message = format!("Failed to paste from clipboard: {}", e);
                    }
                }
                Command::none()
            }

            Message::ClearUrlInput => {
                self.url_input.clear();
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
                match *event {
                    BackendEvent::ExtractionStarted => {
                        self.is_extracting = true;
                        self.status_message = "Extracting video information...".to_string();
                    }
                    BackendEvent::ExtractionCompleted(result) => {
                        self.is_extracting = false;
                        match result {
                            Ok(video_info) => {
                                if let Some(reason) = crate::utils::download_dir_conflict(
                                    Path::new(&self.download_location),
                                ) {
                                    // Refused before anything is queued; the
                                    // engine refuses this directory as well.
                                    // The one-shot unsafe-TLS opt-in ends here
                                    // too, so it can't carry over.
                                    self.url_error = Some(reason);
                                    self.status_message = "Download not started".to_string();
                                    self.insecure_tls = false;
                                } else {
                                    // Auto-start download logic
                                    let output_path = PathBuf::from(&self.download_location).join(
                                        format!("{}.mp4", sanitize_filename(&video_info.title)),
                                    );

                                    self.url_input.clear();
                                    self.url_error = None;
                                    self.status_message =
                                        format!("Starting download: {}", video_info.title);

                                    // A bridge-initiated extraction may carry its
                                    // own quality/format choice; anything absent
                                    // or unparsable falls back to the settings.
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

                                    // The unsafe-TLS opt-in is one-shot and
                                    // manual-only: bridge-initiated downloads
                                    // never inherit the checkbox (a webpage-
                                    // adjacent surface must not request insecure
                                    // TLS), and the checkbox resets after use so
                                    // it can't linger as a de-facto global.
                                    let insecure_tls =
                                        self.insecure_tls && self.bridge_active.is_none();
                                    self.insecure_tls = false;

                                    // Send start command
                                    self.send_command(BackendCommand::StartDownload {
                                        video_info: Box::new(video_info),
                                        output_path,
                                        // No explicit format: the backend picks
                                        // one honouring the quality choice
                                        // (B-GUI-003 — it used to be ignored).
                                        format_id: None,
                                        quality,
                                        output_format,
                                        insecure_tls,
                                    });
                                }
                            }
                            Err(e) => {
                                self.url_error = Some(make_error_user_friendly(&e));
                                self.status_message = "Extraction failed".to_string();
                            }
                        }
                        // Extraction over (either way): the bridge request's
                        // temp cookie file is no longer needed — the download
                        // stage uses the engine's settings-derived cookies
                        // (Phase-1 limit, see the design doc). Then serve the
                        // next queued bridge request, if any.
                        self.finish_bridge_request();
                    }
                    BackendEvent::DownloadStarted {
                        task_id,
                        video_info,
                    } => {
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
                            error_dismissed: false,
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
                                error_dismissed: false,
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
                        self.status_message = format!("Failed: {}", error);
                        should_refresh_history = true;
                    }
                    BackendEvent::TaskStatusUpdated { task_id, status } => {
                        if status == "Cancelled" {
                            should_refresh_history = true;
                        }
                        if let Some(task) =
                            self.active_downloads.iter_mut().find(|t| t.id == task_id)
                        {
                            task.status = status;
                        }
                    }
                    BackendEvent::Error(e) => {
                        self.status_message = format!("Error: {}", e);
                    }
                }
                if should_refresh_history && self.current_view == View::History {
                    self.history_loading = true;
                    reload_history_command(&self.db_manager)
                } else {
                    Command::none()
                }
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
                        task.error_dismissed = false; // Reset dismissed state on retry
                    }
                }
                self.send_command(BackendCommand::ResumeDownload(task_id));
                Command::none()
            }

            // v0.7.0: Reset Task - Cancel, Delete, Re-add as new task
            Message::ResetTask(task_id) => {
                // Find the task and capture URL before removal
                if let Some(task) = self.active_downloads.iter().find(|t| t.id == task_id) {
                    let url = task.url.clone();

                    // Cancel and remove from backend
                    self.send_command(BackendCommand::CancelDownload(task_id.clone()));
                    self.send_command(BackendCommand::RemoveTask(task_id.clone()));

                    // Remove from UI
                    self.active_downloads.retain(|t| t.id != task_id);

                    // Re-add the URL (will trigger extraction and new task creation)
                    self.url_input = url;
                    self.status_message = "Task reset - re-adding...".to_string();

                    // Trigger extraction for the URL
                    self.send_command(BackendCommand::ExtractInfo {
                        url: self.url_input.clone(),
                        cookies_file: None,
                    });
                }
                Command::none()
            }

            // v0.7.0: Dismiss Error - Hide error display, keep Failed state
            Message::DismissError(task_id) => {
                if let Some(task) = self.active_downloads.iter_mut().find(|t| t.id == task_id) {
                    task.error_dismissed = true;
                }
                Command::none()
            }

            // v0.7.0: Restart Stalled - Pause + Resume to restart engine
            Message::RestartStalled(task_id) => {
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
                        let path = std::path::PathBuf::from(file_path);
                        let _ = open::that(&path);
                    } else {
                        // Fallback guess
                        let path = PathBuf::from(&self.download_location)
                            .join(format!("{}.mp4", sanitize_filename(&task.title)));
                        if path.exists() {
                            let _ = open::that(&path);
                        }
                    }
                }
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
                let _ = open::that(&folder);
                Command::none()
            }

            // View navigation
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
                    let _ = open::that(&folder);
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
                    self.location_error = crate::utils::download_dir_conflict(Path::new(&path));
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

            Message::QualityChanged(quality) => {
                self.quality = match quality.as_str() {
                    "Best Available" => VideoQuality::Best,
                    "1080p" => VideoQuality::Specific("1080".to_string()),
                    "720p" => VideoQuality::Specific("720".to_string()),
                    "480p" => VideoQuality::Specific("480".to_string()),
                    "Worst Available" => VideoQuality::Worst,
                    _ => VideoQuality::Best,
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
                self.insecure_tls = enabled;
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
                    // Same add path as DownloadButtonPressed: extraction via
                    // the backend actor, which then auto-starts the download
                    // (I-2: GUI never drives the engine directly).
                    self.status_message = "Extracting video information...".to_string();
                    if self.send_command(BackendCommand::ExtractInfo {
                        url,
                        cookies_file: None,
                    }) {
                        self.is_extracting = true;
                    }
                }
                Command::none()
            }

            Message::DismissDetectedUrl => {
                self.detected_url = None;
                Command::none()
            }

            Message::UpdateCheckCompleted(update) => {
                // None (failure, 304, up to date, opted out) stays silent —
                // no status message, no banner. A version the user skipped
                // stays silent too.
                if let Some(info) = update {
                    if self.update_skip_version.as_deref() != Some(info.version.as_str()) {
                        self.update_available = Some(info);
                    }
                }
                Command::none()
            }

            Message::OpenUpdateDownloadPage => {
                // Deliberately just the release page in the browser — the
                // app never fetches or replaces its own binary.
                if let Some(info) = &self.update_available {
                    let _ = open::that(&info.html_url);
                }
                Command::none()
            }

            Message::DismissUpdateBanner => {
                self.update_available = None;
                Command::none()
            }

            Message::SkipUpdateVersion => {
                if let Some(info) = self.update_available.take() {
                    self.update_skip_version = Some(info.version.clone());
                    let db_manager = Arc::clone(&self.db_manager);
                    return Command::perform(
                        async move {
                            db_manager
                                .save_setting("update_skip_version", &info.version)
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
                    crate::utils::download_dir_conflict(Path::new(&self.download_location));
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

        // Sidebar
        let sidebar = container(
            column![
                // App Title / Logo Area
                // Brand lockup: "Rustloader" wordmark in Geist SemiBold (the
                // maintainer's capital-R override of the design-system
                // readme's lowercase suggestion; there is no logo asset
                // beyond the app icon).
                container(
                    text("Rustloader")
                        .size(24)
                        .font(theme::FONT_UI_SEMIBOLD)
                        .style(theme::TEXT_PRIMARY),
                )
                .padding(wordmark_padding),
                Space::with_height(20),
                // Navigation Items
                button(text("Downloads").size(16))
                    .style(iced::theme::Button::Custom(Box::new(
                        if self.current_view == View::Main {
                            theme::SidebarButtonStyle::Active
                        } else {
                            theme::SidebarButtonStyle::Inactive
                        }
                    )))
                    .width(Length::Fill)
                    .padding(12)
                    .on_press(Message::SwitchToMain),
                button(text("History").size(16))
                    .style(iced::theme::Button::Custom(Box::new(
                        if self.current_view == View::History {
                            theme::SidebarButtonStyle::Active
                        } else {
                            theme::SidebarButtonStyle::Inactive
                        }
                    )))
                    .width(Length::Fill)
                    .padding(12)
                    .on_press(Message::SwitchToHistory),
                button(text("Settings").size(16))
                    .style(iced::theme::Button::Custom(Box::new(
                        if self.current_view == View::Settings {
                            theme::SidebarButtonStyle::Active
                        } else {
                            theme::SidebarButtonStyle::Inactive
                        }
                    )))
                    .width(Length::Fill)
                    .padding(12)
                    .on_press(Message::SwitchToSettings),
            ]
            .spacing(10)
            .padding(10),
        )
        .width(Length::Fixed(250.0))
        .height(Length::Fill)
        .style(iced::theme::Container::Custom(Box::new(
            theme::SidebarContainer,
        )));

        // Main Content Area
        let content = match self.current_view {
            View::Main => {
                use crate::gui::views::main_view;
                let quality_str = self.quality.display_label();
                main_view(
                    &self.url_input,
                    &self.active_downloads,
                    &self.status_message,
                    self.is_extracting,
                    self.url_error.as_deref(),
                    &quality_str,
                    self.output_format.label(),
                    self.insecure_tls,
                    self.segments_per_download,
                    self.detected_url.as_deref(),
                    self.update_available.as_ref().map(|u| u.version.as_str()),
                )
            }
            View::Settings => {
                use crate::gui::views::settings_view;
                settings_view(
                    &self.download_location,
                    self.max_concurrent,
                    self.segments_per_download,
                    &self.cookies_from_browser,
                    &self.cookie_browser_options,
                    self.clipboard_monitoring,
                    self.check_updates_on_launch,
                    self.browser_bridge,
                    self.bridge_token.as_deref(),
                    self.bridge_port,
                    self.bridge_error.as_deref(),
                    self.bridge_pairing.status(),
                    &self.quality.display_label(),
                    self.location_error.as_deref(),
                )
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

        // Combine Sidebar and Content
        let main_layout = row![
            sidebar,
            container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(20)
        ];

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
            error_dismissed: false,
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
