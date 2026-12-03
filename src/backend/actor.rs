use super::messages::{BackendCommand, BackendEvent, RestoredTask};
use crate::database::{DatabaseManager, DownloadRecord};
use crate::downloader::{DownloadConfig, DownloadEngine};
use crate::extractor::{Extractor, Format, HybridExtractor, VideoInfo, YtDlpExtractor};
use crate::gui::DownloadProgressData;
use crate::queue::{DownloadTask, EventLog, QueueManager, TaskStatus};
use crate::utils::config::{AppSettings, OutputFormat, VideoQuality};
use crate::utils::{get_app_support_dir, FileOrganizer, MetadataManager, OrganizationSettings};
use anyhow::Result;
use chrono::{DateTime, Utc};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{info, warn};
use uuid::Uuid;

/// Map a queue `TaskStatus` to the `downloads` table's `(status, completed_at,
/// error_message)` columns. The single source of truth for that mapping, used
/// both for the DB history writes and the GUI's `TaskStatusUpdated` event, so
/// the two never drift apart.
fn task_status_db_fields(status: &TaskStatus) -> (String, Option<DateTime<Utc>>, Option<String>) {
    match status {
        TaskStatus::Queued => ("Queued".to_string(), None, None),
        TaskStatus::Downloading => ("Downloading".to_string(), None, None),
        TaskStatus::Paused => ("Paused".to_string(), None, None),
        TaskStatus::Completed => ("Completed".to_string(), Some(Utc::now()), None),
        TaskStatus::Failed(e) => ("Failed".to_string(), Some(Utc::now()), Some(e.clone())),
        TaskStatus::Cancelled => ("Cancelled".to_string(), Some(Utc::now()), None),
    }
}

/// The format id of a direct file's only format (PERF-1c): its `url` is the
/// file itself, so there is nothing for yt-dlp to resolve.
pub const DIRECT_FORMAT_ID: &str = "direct";

/// What extraction would report for `url` when it is a direct file, from the
/// engine's probe alone (PERF-1c). yt-dlp would only read the name from the
/// URL, at the cost of two process starts (`extract_info`, then `get_direct_url`).
async fn direct_file_info(engine: &DownloadEngine, url: &str) -> Option<VideoInfo> {
    let title = engine.direct_download_title(url).await?;
    Some(VideoInfo {
        id: title.clone(),
        title,
        url: url.to_string(),
        formats: vec![Format {
            format_id: DIRECT_FORMAT_ID.to_string(),
            url: url.to_string(),
            ..Default::default()
        }],
        ..Default::default()
    })
}

/// The rows the Downloads view needs for tasks recovered from the event log:
/// the ones the user can still act on. Terminal tasks are deliberately left
/// out — those belong to the History view, not the live queue list.
fn restored_tasks(tasks: Vec<DownloadTask>) -> Vec<RestoredTask> {
    tasks
        .into_iter()
        .filter(|task| {
            matches!(
                task.status,
                TaskStatus::Queued | TaskStatus::Paused | TaskStatus::Downloading
            )
        })
        .map(|task| RestoredTask {
            task_id: task.id,
            // A row with a blank label is unusable; the URL is what the user
            // pasted, so it is the honest fallback.
            title: if task.video_info.title.trim().is_empty() {
                task.video_info.url.clone()
            } else {
                task.video_info.title
            },
            url: task.video_info.url,
            status: task_status_db_fields(&task.status).0,
        })
        .collect()
}

pub struct BackendActor {
    receiver: mpsc::Receiver<BackendCommand>,
    sender: mpsc::Sender<BackendEvent>,

    // Components
    extractor: Arc<HybridExtractor>,
    queue_manager: Arc<QueueManager>,
    db_manager: Arc<DatabaseManager>,
}

impl BackendActor {
    pub async fn new(
        settings: AppSettings,
        receiver: mpsc::Receiver<BackendCommand>,
        sender: mpsc::Sender<BackendEvent>,
        db_manager: Arc<DatabaseManager>,
    ) -> Result<Self> {
        // Cookie source from settings, applied to both extraction and download
        // so authenticated sites (e.g. YouTube) work from the GUI.
        let cookies = crate::utils::CookieConfig::new(
            settings.cookies_from_browser.clone(),
            settings.cookies_file.clone(),
        );

        // Initialize components
        // 1. Initialize Extractors
        let ytdlp = Arc::new(YtDlpExtractor::new()?.with_cookies(cookies.clone()));

        // 2. Build Hybrid Registry
        //
        // Empty native registry, same as the CLI (`cli.rs`). The native
        // YouTube extractor is an unimplemented stub; registering it made
        // every GUI YouTube download fail at `get_direct_url` (which routes
        // by `supports()` and, unlike `extract_info`, used to have no
        // fallback). Re-register it here once it actually extracts.
        let extractors: Vec<Arc<dyn Extractor>> = Vec::new();
        let fallback = ytdlp;
        let hybrid_extractor = Arc::new(HybridExtractor::new(extractors, fallback));
        let extractor = hybrid_extractor;

        let download_config = DownloadConfig {
            segments: settings.segments,
            connections_per_segment: 1,
            chunk_size: settings.chunk_size,
            retry_attempts: settings.retry_attempts,
            retry_delay: std::time::Duration::from_secs(2),
            enable_resume: settings.enable_resume,
            request_delay: std::time::Duration::from_millis(100),
        };

        let engine = DownloadEngine::new(download_config).with_ytdlp_options(
            crate::downloader::YtDlpOptions {
                cookies: cookies.clone(),
                ..Default::default()
            },
        );

        let org_settings = OrganizationSettings::default();
        let file_organizer = FileOrganizer::new(org_settings)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to initialize file organizer: {}", e))?;

        let metadata_manager = MetadataManager::new(&file_organizer.base_dir);
        let file_organizer = Arc::new(file_organizer);
        let metadata_manager = Arc::new(metadata_manager);

        // 3. Initialize Event Log
        let app_support_dir = get_app_support_dir();
        let event_log = Arc::new(
            EventLog::new(&app_support_dir)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to initialize event log: {}", e))?,
        );

        let queue_manager = Arc::new(QueueManager::new(
            settings.max_concurrent,
            engine,
            (*file_organizer).clone(),
            (*metadata_manager).clone(),
            event_log,
        ));

        Ok(Self {
            receiver,
            sender,
            extractor,
            queue_manager,
            db_manager,
        })
    }

    /// All persisted download history (all-time, including completed/failed/
    /// cancelled downloads that may no longer be in the live queue),
    /// most-recent-first. Nothing renders this yet — the GUI history list is
    /// a follow-up (Shape-3 PR-2) — but the data is live and durable now.
    pub async fn download_history(&self) -> Result<Vec<DownloadRecord>> {
        self.db_manager.get_all_downloads().await
    }

    pub async fn run(mut self) {
        info!("BackendActor started");

        // Rehydrate persistence state
        if let Err(e) = self.queue_manager.rehydrate().await {
            tracing::error!("Failed to rehydrate queue state: {}", e);
        }

        // Load persisted download history (Shape-3 PR-1). This is separate
        // from the queue rehydrate above: rehydrate reconstructs the LIVE
        // queue's runtime state from the EventLog; this reads the `downloads`
        // table, the durable history of every download ever started,
        // including ones long since cleared from the live queue. Nothing
        // consumes it yet (that's the GUI history list, PR-2) — this just
        // proves it's live and durable across restarts.
        match self.db_manager.get_all_downloads().await {
            Ok(history) => info!(
                "Loaded {} historical download record(s) from the downloads table",
                history.len()
            ),
            Err(e) => warn!("Failed to load download history: {}", e),
        }

        // Hand the GUI the tasks that came back from the event log. Terminal
        // ones are the History view's business; these are the ones the user
        // can still act on, and without a row they can be neither resumed nor
        // cancelled — which made cross-session resume (F-DL-003) unreachable
        // from the UI even though the queue and the `.partN` files were intact.
        let restored = restored_tasks(self.queue_manager.get_all_tasks().await);
        if !restored.is_empty() {
            info!(
                "Restoring {} unfinished task(s) to the queue view",
                restored.len()
            );
            let _ = self
                .sender
                .send(BackendEvent::TasksRestored { tasks: restored })
                .await;
        }

        // Spawn Queue Processor (independent loop)
        let qm_clone = self.queue_manager.clone();
        tokio::spawn(async move {
            qm_clone.start().await;
        });

        // Spawn Monitor (polls queue and sends events)
        // In a future refactor, QueueManager should push events directly.
        // For now, we port the polling logic to keep changes scoped.
        let qm_monitor = self.queue_manager.clone();
        let sender_monitor = self.sender.clone();
        let db_monitor = Arc::clone(&self.db_manager);
        tokio::spawn(async move {
            Self::monitor_loop(qm_monitor, sender_monitor, db_monitor).await;
        });

        while let Some(cmd) = self.receiver.recv().await {
            match cmd {
                BackendCommand::ExtractInfo { url, cookies_file } => {
                    self.handle_extract_info(url, cookies_file).await;
                }
                BackendCommand::StartDownload {
                    video_info,
                    output_path,
                    format_id,
                    quality,
                    output_format,
                    insecure_tls,
                } => {
                    self.handle_start_download(
                        *video_info,
                        output_path,
                        format_id,
                        quality,
                        output_format,
                        insecure_tls,
                    )
                    .await;
                }
                BackendCommand::PauseDownload(id) => {
                    let _ = self.queue_manager.pause_task(&id).await;
                    // confirmation sent via monitor loop
                }
                BackendCommand::ResumeDownload(id) => {
                    let _ = self.queue_manager.resume_task(&id).await;
                }
                BackendCommand::CancelDownload(id) => {
                    let _ = self.queue_manager.cancel_task(&id).await;
                }
                BackendCommand::RemoveTask(id) => {
                    let _ = self.queue_manager.remove_task(&id).await;
                }
                BackendCommand::ClearCompleted => {
                    let _ = self.queue_manager.clear_completed().await;
                }
                BackendCommand::ResumeAll => {
                    let _ = self.queue_manager.resume_all().await;
                }
                BackendCommand::UpdateLimits {
                    max_concurrent,
                    segments,
                } => {
                    self.queue_manager
                        .set_limits(max_concurrent, segments)
                        .await;
                }
                BackendCommand::Shutdown => {
                    info!("BackendActor shutting down");
                    break;
                }
            }
        }
    }

    async fn handle_extract_info(&self, url: String, cookies_file: Option<PathBuf>) {
        let _ = self.sender.send(BackendEvent::ExtractionStarted).await;

        if let Some(info) = direct_file_info(self.queue_manager.engine(), &url).await {
            info!("Direct file, no yt-dlp extraction: {}", url);
            let _ = self
                .sender
                .send(BackendEvent::ExtractionCompleted(Ok(info)))
                .await;
            return;
        }

        // A per-request cookies file (browser-bridge, F-EXT-001) gets a
        // one-off extractor carrying exactly those cookies; everything else
        // uses the settings-derived extractor built at startup. Construction
        // is cheap (a yt-dlp path probe); the cookie flags still come only
        // from `CookieConfig` (I-7).
        let extractor: Arc<HybridExtractor> = match cookies_file {
            Some(file) => match YtDlpExtractor::new() {
                Ok(ytdlp) => {
                    let cookies = crate::utils::CookieConfig::new(None, Some(file));
                    Arc::new(HybridExtractor::new(
                        Vec::new(),
                        Arc::new(ytdlp.with_cookies(cookies)),
                    ))
                }
                Err(e) => {
                    warn!("bridge extraction: yt-dlp unavailable ({e}); using default extractor");
                    self.extractor.clone()
                }
            },
            None => self.extractor.clone(),
        };

        match extractor.extract_info(&url).await {
            Ok(info) => {
                let _ = self
                    .sender
                    .send(BackendEvent::ExtractionCompleted(Ok(info)))
                    .await;
            }
            Err(e) => {
                // Log it: the error otherwise only surfaces to the GUI, so a
                // non-timeout failure would be invisible to anyone reading the logs.
                warn!("Extraction failed for {}: {}", url, e);
                let _ = self
                    .sender
                    .send(BackendEvent::ExtractionCompleted(Err(e.to_string())))
                    .await;
            }
        }
    }

    async fn handle_start_download(
        &self,
        video_info: VideoInfo,
        output_path: PathBuf,
        format_id: Option<String>,
        quality: VideoQuality,
        output_format: OutputFormat,
        insecure_tls: bool,
    ) {
        // Validation and setup logic ported from BackendBridge

        // 1. Format Selection
        let format = match Self::select_format(&video_info, format_id, &quality, &output_format) {
            Ok(f) => f,
            Err(e) => {
                // Log it: the error otherwise only surfaces to the GUI status
                // bar, so a failed download start would be invisible to anyone
                // reading the logs.
                warn!("Format selection failed for {}: {}", video_info.url, e);
                let _ = self.sender.send(BackendEvent::Error(e)).await;
                return;
            }
        };

        // 2. Get Direct URL
        let download_url = match self
            .get_download_url(&video_info, &format, &output_format)
            .await
        {
            Ok(url) => url,
            Err(e) => {
                // Log it: same reasoning as the format-selection arm above.
                warn!("Direct URL resolution failed for {}: {}", video_info.url, e);
                let _ = self.sender.send(BackendEvent::Error(e)).await;
                return;
            }
        };

        // 3. Create Task
        let task_id = Uuid::new_v4().to_string();
        // Downloaded in `<library>/Temp/<task id>/` and moved into the
        // library when finished, so nothing unfinished lands in the chosen
        // folder (see `staged_output_path`).
        let Some(output_path) = crate::utils::staged_output_path(&output_path, &task_id) else {
            let reason = format!("Cannot download to {}: no file name", output_path.display());
            warn!("{reason}");
            let _ = self.sender.send(BackendEvent::Error(reason)).await;
            return;
        };
        let mut updated_format = format.clone();
        updated_format.url = download_url;

        let task = DownloadTask {
            id: task_id.clone(),
            video_info: video_info.clone(),
            output_path: output_path.clone(), // Note: caller should handle path logic? Or we duplicate it here?
            // The original code did path fixing here. Let's do a basic fix if needed.
            format: updated_format,
            status: TaskStatus::Queued,
            progress: None,
            added_at: Utc::now(),
            output_format,
            insecure_tls,
        };

        // 4. Add to Queue
        if let Err(e) = self.queue_manager.add_task(task).await {
            let _ = self
                .sender
                .send(BackendEvent::DownloadFailed {
                    task_id,
                    error: e.to_string(),
                })
                .await;
            return;
        }

        // Persist the initial history row now that the task is actually
        // queued. Best-effort: a write failure here must not fail the
        // download — the queue (added above) is already the runtime source
        // of truth for this task; this is a durable log of it, not a second
        // one.
        let record = DownloadRecord {
            id: task_id.clone(),
            url: video_info.url.clone(),
            title: video_info.title.clone(),
            output_path: output_path.clone(),
            file_size: format.filesize,
            status: "Queued".to_string(),
            created_at: Utc::now(),
            completed_at: None,
            error_message: None,
        };
        if let Err(e) = self.db_manager.save_download(&record).await {
            warn!("Failed to persist download history for {}: {}", task_id, e);
        }

        let _ = self
            .sender
            .send(BackendEvent::DownloadStarted {
                task_id,
                video_info,
            })
            .await;
    }

    /// Choose the format to download.
    ///
    /// With an explicit `format_id`, returns that exact format. Otherwise the
    /// user's `quality` choice decides (B-GUI-003 — it used to be ignored and
    /// the maximum resolution always won):
    ///
    /// - `Best`: the highest-resolution format across ALL formats — DASH-split
    ///   video included — i.e. `Specific` with no height cap, mirroring
    ///   yt-dlp's default `bv*+ba/b`. (It used to prefer the best progressive
    ///   format, but YouTube offers no progressive above 360p, so "Best
    ///   Available" delivered WORSE quality than picking 1080p.) A video-only
    ///   pick is made sound by the queue's `PageFallback` exactly as for
    ///   `Specific`. At equal resolution a progressive format still wins, and
    ///   sources with no resolution data (direct files, audio-only) remain
    ///   pickable — never an error where the old `Best` succeeded.
    /// - `Specific(h)`: the best format with `height <= h` across ALL formats
    ///   (DASH-split video included — a video-only pick is made sound by the
    ///   queue's `PageFallback`, which appends `+bestaudio` to the yt-dlp
    ///   `-f` spec it rebuilds from the chosen id). If nothing fits under the
    ///   cap, the nearest format above it (smallest height) — never an error
    ///   where `Best` would have succeeded.
    /// - `Worst`: the smallest format that still has a video track.
    ///
    /// Either way the choice travels as a concrete format: a complete format's
    /// resolved URL feeds the native engine, while a video-only pick travels
    /// as the page URL + its id so the yt-dlp path can merge in audio (see
    /// [`Self::get_download_url`]).
    fn select_format(
        video_info: &VideoInfo,
        format_id: Option<String>,
        quality: &VideoQuality,
        output_format: &OutputFormat,
    ) -> Result<Format, String> {
        // Logic from BackendBridge::start_download
        if let Some(id) = format_id {
            return video_info
                .formats
                .iter()
                .find(|f| f.format_id == id)
                .cloned()
                .ok_or_else(|| "Format not found".to_string());
        }

        fn has_video(f: &Format) -> bool {
            f.vcodec.as_deref().unwrap_or("none") != "none"
        }
        fn has_audio(f: &Format) -> bool {
            f.acodec.as_deref().unwrap_or("none") != "none"
        }
        fn area(f: &Format) -> u64 {
            f.width.unwrap_or(0) as u64 * f.height.unwrap_or(0) as u64
        }

        fn is_h264(f: &Format) -> bool {
            f.vcodec
                .as_deref()
                .is_some_and(|v| v.starts_with("avc1") || v.starts_with("h264"))
        }

        // Storyboards are never downloadable content.
        let pool: Vec<&Format> = video_info
            .formats
            .iter()
            .filter(|f| !f.format_id.starts_with("sb"))
            .collect();

        let picked: Option<&Format> = match quality {
            VideoQuality::Specific(h) if h.parse::<u32>().is_ok() => {
                let cap: u32 = h.parse().expect("guarded by the match arm");
                pool.iter()
                    .copied()
                    .filter(|f| f.height.unwrap_or(0) <= cap)
                    // Prefer a progressive format over a video-only one of the
                    // same resolution; area decides otherwise.
                    .max_by_key(|f| (area(f), has_audio(f) && has_video(f)))
                    .or_else(|| {
                        // Nothing at or below the cap: nearest above it.
                        pool.iter()
                            .copied()
                            .filter(|f| has_video(f))
                            .min_by_key(|f| f.height.unwrap_or(u32::MAX))
                    })
            }
            VideoQuality::Worst => pool
                .iter()
                .copied()
                .filter(|f| has_video(f))
                .min_by_key(|f| (area(f), !has_audio(f))),
            // `Best`, and `Specific` values that aren't a pixel height (the
            // GUI only produces numeric ones): the true best — the highest
            // resolution across ALL formats, the same selection as
            // `Specific` with no height cap. A video-only winner (YouTube's
            // DASH ladder) gets audio from `PageFallback`'s `+bestaudio`;
            // formats without resolution data (direct files, audio-only)
            // have area 0 and are still picked when they are all there is.
            _ => pool
                .iter()
                .copied()
                .max_by_key(|f| (area(f), has_audio(f) && has_video(f))),
        };

        // An MP4 is asked for to play anywhere: the best H.264 video within
        // the quality wins over a sharper AV1 or VP9, which Apple's players
        // reject on Macs without that decoder, unless it is under half the
        // height of the best there is (a lone 360p beside a 4K ladder).
        if *output_format == OutputFormat::Mp4 && !matches!(quality, VideoQuality::Worst) {
            let cap = match quality {
                VideoQuality::Specific(h) => h.parse::<u32>().ok(),
                _ => None,
            };
            let h264 = pool
                .iter()
                .copied()
                .filter(|f| is_h264(f) && cap.is_none_or(|c| f.height.unwrap_or(0) <= c))
                .max_by_key(|f| (area(f), has_audio(f)));
            let best_height = picked.and_then(|f| f.height).unwrap_or(0);
            if let Some(f) = h264.filter(|f| f.height.unwrap_or(0) * 2 >= best_height) {
                return Ok(f.clone());
            }
        }

        picked
            .or_else(|| video_info.formats.first())
            .cloned()
            .ok_or_else(|| "No downloadable format found".to_string())
    }

    async fn get_download_url(
        &self,
        video_info: &VideoInfo,
        format: &Format,
        output_format: &OutputFormat,
    ) -> Result<String, String> {
        // A video-only pick (DASH-split video, acodec "none") can never be
        // made whole by the native path — its direct URL serves exactly one,
        // silent, stream, and YouTube's IP-bound URLs probe fine so the
        // engine happily downloads it. Hand back the page URL instead (the
        // same move as the HLS check below): the engine's probe then routes
        // to yt-dlp, where the queue's `PageFallback` spec
        // (`{id}+bestaudio/{id}/best`) downloads video + audio and ffmpeg
        // merges them.
        let video_only = format.vcodec.as_deref().unwrap_or("none") != "none"
            && format.acodec.as_deref().unwrap_or("none") == "none";
        if video_only && !video_info.url.is_empty() {
            return Ok(video_info.url.clone());
        }

        // An explicit output format (B-GUI-005) needs ffmpeg post-processing
        // (remux or audio extraction), which only the yt-dlp path performs —
        // the native engine would download the direct URL bytes and skip the
        // conversion entirely. Same page-URL move as the video-only branch:
        // the engine's probe sees HTML and routes to yt-dlp.
        if !output_format.is_best() && !video_info.url.is_empty() {
            return Ok(video_info.url.clone());
        }

        if format.format_id == DIRECT_FORMAT_ID {
            return Ok(format.url.clone());
        }

        let direct_url = self
            .extractor
            .get_direct_url(&video_info.url, &format.format_id)
            .await
            .map_err(|e| e.to_string())?;

        // HLS Check
        if direct_url.contains(".m3u8") || direct_url.contains("/manifest") {
            Ok(video_info.url.clone())
        } else {
            Ok(direct_url)
        }
    }

    async fn monitor_loop(
        qm: Arc<QueueManager>,
        sender: mpsc::Sender<BackendEvent>,
        db_manager: Arc<DatabaseManager>,
    ) {
        let mut last_statuses = std::collections::HashMap::new();

        // Seed from the rehydrated queue (`rehydrate` has already run by the
        // time this is spawned). Those statuses are history, not transitions
        // that just happened: without the baseline, the first poll diffs every
        // rehydrated task against the `Queued` default and re-fires
        // DownloadCompleted/DownloadFailed for downloads that finished
        // sessions ago — announcing them in the status bar and, worse,
        // rewriting each history row's `completed_at` with the launch time on
        // every start. Tasks created later are deliberately NOT seeded, so
        // their real transitions still fire, however fast they arrive.
        for task in qm.get_all_tasks().await {
            last_statuses.insert(task.id.clone(), task.status.clone());
        }

        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await; // Faster updates?

            let tasks = qm.get_all_tasks().await;

            for task in tasks {
                // Check status change
                let last_status = last_statuses
                    .get(&task.id)
                    .cloned()
                    .unwrap_or(TaskStatus::Queued);

                if task.status != last_status {
                    let (status_str, completed_at, error_message) =
                        task_status_db_fields(&task.status);

                    let _ = sender
                        .send(BackendEvent::TaskStatusUpdated {
                            task_id: task.id.clone(),
                            status: status_str.clone(),
                        })
                        .await;

                    if matches!(task.status, TaskStatus::Completed) {
                        let _ = sender
                            .send(BackendEvent::DownloadCompleted {
                                task_id: task.id.clone(),
                                file_path: Some(task.output_path.to_string_lossy().to_string()),
                            })
                            .await;
                    }
                    if let TaskStatus::Failed(e) = &task.status {
                        let _ = sender
                            .send(BackendEvent::DownloadFailed {
                                task_id: task.id.clone(),
                                error: e.clone(),
                            })
                            .await;
                    }

                    // Persist the transition to the `downloads` history table.
                    // Best-effort: the live queue (via `last_statuses`/`qm`)
                    // remains the runtime authority for this task's state
                    // regardless of whether this write succeeds — a failure
                    // here must never affect the download itself.
                    let record = DownloadRecord {
                        id: task.id.clone(),
                        url: task.video_info.url.clone(),
                        title: task.video_info.title.clone(),
                        output_path: task.output_path.clone(),
                        // Extractors rarely know the size (direct files never
                        // do); a finished file does.
                        file_size: match task.status {
                            TaskStatus::Completed => tokio::fs::metadata(&task.output_path)
                                .await
                                .ok()
                                .map(|m| m.len())
                                .or(task.format.filesize),
                            _ => task.format.filesize,
                        },
                        status: status_str,
                        created_at: task.added_at,
                        completed_at,
                        error_message,
                    };
                    if let Err(e) = db_manager.save_download(&record).await {
                        warn!(
                            "Failed to persist download history update for {}: {}",
                            task.id, e
                        );
                    }

                    last_statuses.insert(task.id.clone(), task.status.clone());
                }

                // Send Progress only while the task is actually active — never
                // for terminal states (Completed/Failed/Cancelled), otherwise a
                // late progress event would flip a finished row back to
                // "Downloading" in the GUI.
                let active = matches!(
                    task.status,
                    TaskStatus::Downloading | TaskStatus::Queued | TaskStatus::Paused
                );
                if active {
                    if let Some(progress) = &task.progress {
                        let data = DownloadProgressData {
                            progress: progress.percentage() as f32,
                            speed: progress.speed,
                            downloaded: progress.downloaded_bytes,
                            total: progress.total_bytes,
                            eta: progress.eta.map(|d| d.as_secs()),
                        };

                        let _ = sender
                            .send(BackendEvent::DownloadProgress {
                                task_id: task.id.clone(),
                                data,
                            })
                            .await;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PERF-1c: a direct file is described from the probe alone, and every
    /// quality choice picks its one format.
    #[tokio::test]
    async fn a_direct_file_reaches_no_extractor_and_is_always_selectable() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let path = String::from_utf8_lossy(&buf).to_string();
                let reply = if path.starts_with("GET /clip.mp4") {
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/2048\r\n\
                     Content-Length: 1\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\nx"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 13\r\nContent-Type: text/html\r\n\
                     Connection: close\r\n\r\n<html></html>"
                };
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        // An extractor that counts calls: yt-dlp, if anything reached it.
        struct Counting(std::sync::atomic::AtomicUsize);
        #[async_trait::async_trait]
        impl Extractor for Counting {
            fn id(&self) -> &'static str {
                "counting"
            }
            fn supports(&self, _url: &str) -> bool {
                true
            }
            async fn extract_info(&self, _url: &str) -> Result<VideoInfo> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                anyhow::bail!("stub extractor")
            }
            async fn get_direct_url(&self, _url: &str, _format_id: &str) -> Result<String> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                anyhow::bail!("stub extractor")
            }
        }
        let counting = Arc::new(Counting(std::sync::atomic::AtomicUsize::new(0)));
        let calls = || counting.0.load(std::sync::atomic::Ordering::SeqCst);

        let tmp = tempfile::tempdir().expect("tempdir");
        let event_log = Arc::new(EventLog::new(tmp.path()).await.expect("event log"));
        let pool = crate::database::initialize_database(&format!(
            "sqlite://{}?mode=rwc",
            tmp.path().join("history.db").display()
        ))
        .await
        .expect("db");
        let (sender, mut events) = mpsc::channel(16);
        let (_commands, receiver) = mpsc::channel(1);
        let actor = BackendActor {
            receiver,
            sender,
            extractor: Arc::new(HybridExtractor::new(Vec::new(), counting.clone())),
            queue_manager: Arc::new(QueueManager::new(
                1,
                DownloadEngine::new(DownloadConfig::default()),
                FileOrganizer {
                    base_dir: tmp.path().join("organized"),
                    settings: OrganizationSettings::default(),
                },
                MetadataManager::new(tmp.path()),
                event_log,
            )),
            db_manager: Arc::new(DatabaseManager::new(pool)),
        };

        let url = format!("{base}/clip.mp4");
        actor.handle_extract_info(url.clone(), None).await;
        let info = loop {
            if let BackendEvent::ExtractionCompleted(result) = events.recv().await.expect("event") {
                break result.expect("a direct file is described");
            }
        };
        assert_eq!(info.title, "clip");
        let format =
            BackendActor::select_format(&info, None, &VideoQuality::Best, &OutputFormat::Best)
                .expect("format");
        let resolved = actor
            .get_download_url(&info, &format, &OutputFormat::Best)
            .await
            .expect("resolved");
        assert_eq!(resolved, url);
        assert_eq!(calls(), 0, "no extractor ran for a direct file");
        for quality in [
            VideoQuality::Worst,
            VideoQuality::Specific("720".to_string()),
        ] {
            let picked = BackendActor::select_format(&info, None, &quality, &OutputFormat::Best)
                .expect("picked");
            assert_eq!(picked.format_id, DIRECT_FORMAT_ID, "{quality:?}");
        }

        actor
            .handle_extract_info(format!("{base}/watch"), None)
            .await;
        assert_eq!(calls(), 1, "a page still goes to the extractor");
    }

    /// Requirement 1: every download the backend queues is staged in
    /// `<library>/Temp/<task id>/` — in the queue, the event log a restart
    /// rebuilds it from, and its history row — while the folder the user
    /// chose is left alone until something is finished.
    #[tokio::test]
    async fn a_queued_download_is_staged_in_its_own_temp_folder() {
        struct NoExtractor;
        #[async_trait::async_trait]
        impl Extractor for NoExtractor {
            fn id(&self) -> &'static str {
                "none"
            }
            fn supports(&self, _url: &str) -> bool {
                true
            }
            async fn extract_info(&self, _url: &str) -> Result<VideoInfo> {
                anyhow::bail!("not used")
            }
            async fn get_direct_url(&self, _url: &str, _format_id: &str) -> Result<String> {
                anyhow::bail!("not used")
            }
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let event_log = Arc::new(EventLog::new(tmp.path()).await.expect("event log"));
        let pool = crate::database::initialize_database(&format!(
            "sqlite://{}?mode=rwc",
            tmp.path().join("history.db").display()
        ))
        .await
        .expect("db");
        let db_manager = Arc::new(DatabaseManager::new(pool));
        let (sender, _events) = mpsc::channel(16);
        let (_commands, receiver) = mpsc::channel(1);
        let actor = BackendActor {
            receiver,
            sender,
            extractor: Arc::new(HybridExtractor::new(Vec::new(), Arc::new(NoExtractor))),
            queue_manager: Arc::new(QueueManager::new(
                1,
                DownloadEngine::new(DownloadConfig::default()),
                FileOrganizer {
                    base_dir: tmp.path().join("not-used"),
                    settings: OrganizationSettings::default(),
                },
                MetadataManager::new(tmp.path()),
                Arc::clone(&event_log),
            )),
            db_manager: Arc::clone(&db_manager),
        };
        let url = "http://127.0.0.1:1/clip.mp4".to_string();
        let info = VideoInfo {
            id: "clip".to_string(),
            title: "clip".to_string(),
            url: url.clone(),
            formats: vec![Format {
                format_id: DIRECT_FORMAT_ID.to_string(),
                url,
                ..Default::default()
            }],
            ..Default::default()
        };

        actor
            .handle_start_download(
                info,
                chosen.join("clip.mp4"),
                None,
                VideoQuality::Best,
                OutputFormat::Best,
                false,
            )
            .await;

        let tasks = actor.queue_manager.get_all_tasks().await;
        let [task] = tasks.as_slice() else {
            panic!("expected one queued task, got {}", tasks.len());
        };
        let staged = chosen
            .join("Rustloader")
            .join("Temp")
            .join(&task.id)
            .join("clip.mp4");
        assert_eq!(task.output_path, staged);
        let logged = event_log.read_events().await.expect("events");
        assert!(
            logged.iter().any(|event| matches!(
                event,
                crate::queue::QueueEvent::TaskAdded { output_path, .. } if *output_path == staged
            )),
            "the event log must carry the staged path, or a restart loses it"
        );
        let rows = db_manager.get_all_downloads().await.expect("history");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].output_path, staged);
        assert!(
            std::fs::read_dir(&chosen).expect("chosen").next().is_none(),
            "nothing is written before the download starts"
        );
    }

    #[test]
    fn task_status_db_fields_sets_completed_at_only_for_terminal_states() {
        let (status, completed_at, error) = task_status_db_fields(&TaskStatus::Queued);
        assert_eq!(status, "Queued");
        assert!(completed_at.is_none());
        assert!(error.is_none());

        let (status, completed_at, error) = task_status_db_fields(&TaskStatus::Downloading);
        assert_eq!(status, "Downloading");
        assert!(completed_at.is_none());
        assert!(error.is_none());

        let (status, completed_at, error) = task_status_db_fields(&TaskStatus::Paused);
        assert_eq!(status, "Paused");
        assert!(completed_at.is_none());
        assert!(error.is_none());

        let (status, completed_at, error) = task_status_db_fields(&TaskStatus::Completed);
        assert_eq!(status, "Completed");
        assert!(completed_at.is_some());
        assert!(error.is_none());

        let (status, completed_at, error) = task_status_db_fields(&TaskStatus::Cancelled);
        assert_eq!(status, "Cancelled");
        assert!(completed_at.is_some());
        assert!(error.is_none());
    }

    fn queued_task(id: &str, title: &str, status: TaskStatus) -> DownloadTask {
        DownloadTask {
            id: id.to_string(),
            video_info: VideoInfo {
                title: title.to_string(),
                url: format!("https://example.com/{id}"),
                ..Default::default()
            },
            format: Format::default(),
            output_path: PathBuf::from(format!("/tmp/{id}.mp4")),
            status,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
        }
    }

    /// The regression: the Downloads view builds rows only from
    /// DownloadStarted, which fires only for downloads started in the current
    /// session, so a task paused before a restart came back into the queue
    /// with no row — invisible, unresumable, uncancellable.
    #[test]
    fn restored_tasks_covers_everything_the_user_can_still_act_on() {
        let restored = restored_tasks(vec![
            queued_task("paused", "Paused video", TaskStatus::Paused),
            queued_task("queued", "Queued video", TaskStatus::Queued),
            queued_task("running", "Running video", TaskStatus::Downloading),
        ]);

        assert_eq!(restored.len(), 3);
        assert_eq!(
            restored
                .iter()
                .map(|t| t.status.as_str())
                .collect::<Vec<_>>(),
            vec!["Paused", "Queued", "Downloading"],
            "a restored row must carry its real status, not a default"
        );
    }

    #[test]
    fn restored_tasks_leaves_terminal_tasks_to_the_history_view() {
        let restored = restored_tasks(vec![
            queued_task("done", "Done", TaskStatus::Completed),
            queued_task("failed", "Failed", TaskStatus::Failed("boom".to_string())),
            queued_task("cancelled", "Cancelled", TaskStatus::Cancelled),
            queued_task("paused", "Paused", TaskStatus::Paused),
        ]);

        assert_eq!(
            restored
                .iter()
                .map(|t| t.task_id.as_str())
                .collect::<Vec<_>>(),
            vec!["paused"],
            "finished downloads must not reappear in the live queue"
        );
    }

    #[test]
    fn a_restored_task_without_a_title_falls_back_to_its_url() {
        let restored = restored_tasks(vec![queued_task("blank", "   ", TaskStatus::Paused)]);

        assert_eq!(restored[0].title, "https://example.com/blank");
    }

    #[test]
    fn task_status_db_fields_carries_the_failure_message() {
        let (status, completed_at, error) =
            task_status_db_fields(&TaskStatus::Failed("boom".to_string()));
        assert_eq!(status, "Failed");
        assert!(completed_at.is_some());
        assert_eq!(error.as_deref(), Some("boom"));
    }

    fn fmt(id: &str, vcodec: Option<&str>, acodec: Option<&str>, w: u32, h: u32) -> Format {
        Format {
            format_id: id.to_string(),
            vcodec: vcodec.map(str::to_string),
            acodec: acodec.map(str::to_string),
            width: Some(w),
            height: Some(h),
            url: format!("https://example.com/{id}"),
            ..Default::default()
        }
    }

    fn info(formats: Vec<Format>) -> VideoInfo {
        VideoInfo {
            title: "t".to_string(),
            url: "https://example.com/page".to_string(),
            formats,
            ..Default::default()
        }
    }

    #[test]
    fn explicit_format_id_is_returned() {
        let vi = info(vec![fmt("18", Some("h264"), Some("aac"), 640, 360)]);
        let f = BackendActor::select_format(
            &vi,
            Some("18".to_string()),
            &VideoQuality::Best,
            &OutputFormat::Best,
        )
        .unwrap();
        assert_eq!(f.format_id, "18");
    }

    #[test]
    fn best_picks_highest_resolution_across_all_formats() {
        // Deliberate behaviour change: Best used to prefer the best
        // *progressive* format ("high", 1080p), but YouTube offers no
        // progressive above 360p, so that made "Best Available" worse than
        // Specific(1080). Best now means TRUE best: the highest resolution,
        // video-only DASH included (PageFallback adds `+bestaudio`).
        let vi = info(vec![
            fmt("low", Some("h264"), Some("aac"), 640, 360),
            fmt("high", Some("h264"), Some("aac"), 1920, 1080),
            fmt("videoonly", Some("vp9"), Some("none"), 3840, 2160),
        ]);
        let f = BackendActor::select_format(&vi, None, &VideoQuality::Best, &OutputFormat::Best)
            .unwrap();
        assert_eq!(f.format_id, "videoonly"); // the 4k, not the 1080p progressive
    }

    #[test]
    fn best_on_youtube_shaped_ladder_picks_top_dash_rung() {
        // The B-GUI-00x regression itself: on a YouTube-shaped list Best used
        // to pick "18" (360p progressive); it must pick the 1080p DASH rung.
        let f = BackendActor::select_format(
            &youtube_like(),
            None,
            &VideoQuality::Best,
            &OutputFormat::Best,
        )
        .unwrap();
        assert_eq!(f.format_id, "137");
    }

    #[test]
    fn best_prefers_progressive_at_equal_resolution() {
        // No pointless DASH split where a complete format is just as good.
        let vi = info(vec![
            fmt("videoonly", Some("h264"), Some("none"), 1280, 720),
            fmt("progressive", Some("h264"), Some("aac"), 1280, 720),
        ]);
        let f = BackendActor::select_format(&vi, None, &VideoQuality::Best, &OutputFormat::Best)
            .unwrap();
        assert_eq!(f.format_id, "progressive");
    }

    #[test]
    fn direct_file_single_format_no_codecs_now_selectable() {
        // A direct .mp4 yields one format with no codec info — previously this
        // returned Err("No combined format found") and the GUI never downloaded.
        let vi = info(vec![Format {
            format_id: "0".to_string(),
            url: "https://example.com/video.mp4".to_string(),
            ..Default::default()
        }]);
        let f = BackendActor::select_format(&vi, None, &VideoQuality::Best, &OutputFormat::Best)
            .expect("must pick a format, not error");
        assert_eq!(f.format_id, "0");
    }

    #[test]
    fn dash_split_picks_the_video_track_not_an_error() {
        // No single progressive format (video-only + audio-only). Must pick
        // the video track rather than fail (never-fail property).
        let vi = info(vec![
            fmt("video", Some("vp9"), Some("none"), 1920, 1080),
            fmt("audio", Some("none"), Some("mp4a"), 0, 0),
        ]);
        let f = BackendActor::select_format(&vi, None, &VideoQuality::Best, &OutputFormat::Best)
            .expect("must pick a format, not error");
        assert_eq!(f.format_id, "video"); // best by resolution
    }

    #[test]
    fn empty_formats_is_an_error() {
        let vi = info(vec![]);
        assert!(
            BackendActor::select_format(&vi, None, &VideoQuality::Best, &OutputFormat::Best)
                .is_err()
        );
    }

    // B-GUI-003 — the quality choice must constrain the selection.

    fn specific(h: &str) -> VideoQuality {
        VideoQuality::Specific(h.to_string())
    }

    /// A YouTube-shaped format list: one low progressive format plus a DASH
    /// ladder of video-only formats and an audio-only track.
    /// YouTube's real codec names: AV1 and VP9 beside H.264, audio as Opus
    /// or AAC.
    fn codec_mix() -> VideoInfo {
        info(vec![
            fmt("401", Some("av01.0.12M.08"), Some("none"), 3840, 2160),
            fmt("399", Some("av01.0.08M.08"), Some("none"), 1920, 1080),
            fmt("248", Some("vp09.00.40.08"), Some("none"), 1920, 1080),
            fmt("137", Some("avc1.640028"), Some("none"), 1920, 1080),
            fmt("135", Some("avc1.4d401e"), Some("none"), 854, 480),
            fmt("251", Some("none"), Some("opus"), 0, 0),
            fmt("140", Some("none"), Some("mp4a.40.2"), 0, 0),
        ])
    }

    #[test]
    fn an_mp4_gets_h264_when_the_site_has_it() {
        let vi = codec_mix();
        let mp4 = |q: &VideoQuality| {
            BackendActor::select_format(&vi, None, q, &OutputFormat::Mp4)
                .unwrap()
                .format_id
        };
        assert_eq!(mp4(&VideoQuality::Best), "137", "best H.264 over 4K AV1");
        assert_eq!(mp4(&specific("1080")), "137");
        assert_eq!(mp4(&specific("480")), "135");
        // Other containers keep the sharpest format.
        let best = BackendActor::select_format(&vi, None, &VideoQuality::Best, &OutputFormat::Best)
            .unwrap();
        assert_eq!(best.format_id, "401");
        // No H.264 at all: an MP4 still gets the best there is.
        let no_h264 = info(vec![fmt(
            "399",
            Some("av01.0.08M.08"),
            Some("none"),
            1920,
            1080,
        )]);
        let f =
            BackendActor::select_format(&no_h264, None, &VideoQuality::Best, &OutputFormat::Mp4)
                .unwrap();
        assert_eq!(f.format_id, "399");
    }

    #[test]
    fn an_mp4_never_trades_video_for_much_less() {
        let pick = |vi: &VideoInfo, q: &VideoQuality| {
            BackendActor::select_format(vi, None, q, &OutputFormat::Mp4)
                .unwrap()
                .format_id
        };
        // H.264 only above the cap: the VP9 under it, never the audio track.
        let above_cap = info(vec![
            fmt("244", Some("vp09.00.30.08"), Some("none"), 854, 480),
            fmt("136", Some("avc1.4d401f"), Some("none"), 1280, 720),
            fmt("140", Some("none"), Some("mp4a.40.2"), 0, 0),
        ]);
        assert_eq!(pick(&above_cap, &specific("480")), "244");
        // A lone 360p H.264 beside a 4K AV1 ladder: keep the 4K.
        let lone = info(vec![
            fmt("18", Some("avc1.42001E"), Some("mp4a.40.2"), 640, 360),
            fmt("401", Some("av01.0.12M.08"), Some("none"), 3840, 2160),
            fmt("251", Some("none"), Some("opus"), 0, 0),
        ]);
        assert_eq!(pick(&lone, &VideoQuality::Best), "401");
    }

    fn youtube_like() -> VideoInfo {
        info(vec![
            fmt("18", Some("h264"), Some("aac"), 640, 360),
            fmt("135", Some("h264"), Some("none"), 854, 480),
            fmt("136", Some("h264"), Some("none"), 1280, 720),
            fmt("137", Some("h264"), Some("none"), 1920, 1080),
            fmt("audio", Some("none"), Some("mp4a"), 0, 0),
        ])
    }

    #[test]
    fn specific_height_picks_best_format_within_cap() {
        let vi = youtube_like();
        for (cap, expected) in [("480", "135"), ("720", "136"), ("1080", "137")] {
            let f = BackendActor::select_format(&vi, None, &specific(cap), &OutputFormat::Best)
                .unwrap();
            assert_eq!(f.format_id, expected, "cap {cap} must pick {expected}");
        }
    }

    #[test]
    fn specific_height_prefers_progressive_at_equal_resolution() {
        let vi = info(vec![
            fmt("progressive", Some("h264"), Some("aac"), 854, 480),
            fmt("videoonly", Some("h264"), Some("none"), 854, 480),
        ]);
        let f =
            BackendActor::select_format(&vi, None, &specific("480"), &OutputFormat::Best).unwrap();
        assert_eq!(f.format_id, "progressive");
    }

    #[test]
    fn specific_height_below_everything_picks_nearest_above() {
        let vi = info(vec![
            fmt("720", Some("h264"), Some("aac"), 1280, 720),
            fmt("1080", Some("h264"), Some("aac"), 1920, 1080),
        ]);
        let f =
            BackendActor::select_format(&vi, None, &specific("480"), &OutputFormat::Best).unwrap();
        assert_eq!(f.format_id, "720"); // nothing <= 480: nearest above, not max
    }

    #[test]
    fn specific_height_still_selects_a_heightless_direct_file() {
        // Direct files carry no height; the cap must not make them unreachable.
        let vi = info(vec![Format {
            format_id: "0".to_string(),
            url: "https://example.com/video.mp4".to_string(),
            ..Default::default()
        }]);
        let f = BackendActor::select_format(&vi, None, &specific("480"), &OutputFormat::Best)
            .expect("must pick a format, not error");
        assert_eq!(f.format_id, "0");
    }

    #[test]
    fn non_numeric_specific_behaves_like_best() {
        let vi = youtube_like();
        let f = BackendActor::select_format(&vi, None, &specific("Custom"), &OutputFormat::Best)
            .unwrap();
        assert_eq!(f.format_id, "137"); // same pick as Best: the true best
    }

    #[test]
    fn worst_picks_smallest_video_format_not_audio() {
        let vi = youtube_like();
        let f = BackendActor::select_format(&vi, None, &VideoQuality::Worst, &OutputFormat::Best)
            .unwrap();
        assert_eq!(f.format_id, "18"); // smallest with a video track, not "audio"
    }

    #[test]
    fn explicit_format_id_outranks_quality() {
        let vi = youtube_like();
        let f = BackendActor::select_format(
            &vi,
            Some("137".to_string()),
            &specific("480"),
            &OutputFormat::Best,
        )
        .unwrap();
        assert_eq!(f.format_id, "137");
    }

    // ============================================================
    // MONITOR BASELINE ON RESTART
    // `last_statuses` started empty, so the first poll diffed every
    // rehydrated task against the `Queued` default and treated a
    // download that finished sessions ago as a transition that had
    // just happened.
    // ============================================================

    #[tokio::test]
    async fn rehydrated_terminal_tasks_neither_refire_events_nor_rewrite_history() {
        use crate::database::initialize_database;
        use crate::queue::QueueEvent;

        let tmp = tempfile::tempdir().expect("tempdir");
        let task_id = "finished-last-week";
        let output_path = tmp.path().join("video.mp4");

        // A download that completed in an earlier session, as the event log
        // records it.
        let event_log = Arc::new(EventLog::new(tmp.path()).await.expect("event log"));
        event_log
            .log(QueueEvent::TaskAdded {
                task_id: task_id.to_string(),
                video_info: Box::new(VideoInfo {
                    title: "old download".to_string(),
                    url: "https://example.com/page".to_string(),
                    ..Default::default()
                }),
                format: Box::new(Format::default()),
                output_path: output_path.clone(),
                timestamp: Utc::now(),
                output_format: OutputFormat::Best,
                insecure_tls: false,
            })
            .await
            .expect("log TaskAdded");
        event_log
            .log(QueueEvent::TaskCompleted {
                task_id: task_id.to_string(),
                output_path: output_path.clone(),
                timestamp: Utc::now(),
            })
            .await
            .expect("log TaskCompleted");

        let organizer = FileOrganizer::new(OrganizationSettings::default())
            .await
            .expect("file organizer");
        let queue_manager = Arc::new(QueueManager::new(
            1,
            DownloadEngine::new(DownloadConfig::default()),
            organizer,
            MetadataManager::new(tmp.path()),
            Arc::clone(&event_log),
        ));
        queue_manager.rehydrate().await.expect("rehydrate");

        // Its history row, carrying the real completion time.
        let db_path = tmp.path().join("history.db");
        let pool = initialize_database(&format!("sqlite://{}?mode=rwc", db_path.display()))
            .await
            .expect("init db");
        let db_manager = Arc::new(DatabaseManager::new(pool));
        let finished_at = Utc::now() - chrono::Duration::days(7);
        db_manager
            .save_download(&DownloadRecord {
                id: task_id.to_string(),
                url: "https://example.com/page".to_string(),
                title: "old download".to_string(),
                output_path: output_path.clone(),
                file_size: Some(1_000_000),
                status: "Completed".to_string(),
                created_at: finished_at,
                completed_at: Some(finished_at),
                error_message: None,
            })
            .await
            .expect("seed history row");

        let (tx, mut rx) = mpsc::channel(64);
        let monitor = tokio::spawn(BackendActor::monitor_loop(
            Arc::clone(&queue_manager),
            tx,
            Arc::clone(&db_manager),
        ));

        // Several 100ms poll ticks.
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        monitor.abort();

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, BackendEvent::DownloadCompleted { .. })),
            "a download that finished in an earlier session must not be announced again, got {} event(s)",
            events.len()
        );

        let history = db_manager
            .get_all_downloads()
            .await
            .expect("get_all_downloads");
        let row = history
            .iter()
            .find(|r| r.id == task_id)
            .expect("history row present");
        assert_eq!(
            row.completed_at.map(|t| t.timestamp()),
            Some(finished_at.timestamp()),
            "the recorded completion time must survive a restart, not become the launch time"
        );
    }
}
