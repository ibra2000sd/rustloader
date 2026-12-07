//! Download queue manager with concurrent download support
#![allow(
    dead_code,
    unused_variables,
    unused_assignments,
    unused_imports,
    unused_mut
)]

use super::{EventLog, QueueEvent};
use crate::downloader::merger::merging_temp_path;
use crate::downloader::resume_guard::{remove_sidecar, sidecar_path};
use crate::downloader::{DownloadEngine, DownloadProgress, PageFallback};
use crate::extractor::{Format, VideoInfo};
use crate::torrent::{TorrentEngine, TorrentPreview, TorrentSpec};
use crate::utils::error::RustloaderError;
use crate::utils::OutputFormat;
use crate::utils::{ContentType, FileOrganizer, MetadataManager, VideoMetadata};
use anyhow::Result;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};

/// Download queue manager with concurrent download support
pub struct QueueManager {
    queue: Arc<Mutex<VecDeque<DownloadTask>>>,
    active_downloads: Arc<Mutex<HashMap<String, DownloadHandle>>>,
    max_concurrent: AtomicUsize,
    /// Segments for downloads that start from now on; changed by
    /// [`QueueManager::set_limits`].
    segments: AtomicUsize,
    engine: Arc<DownloadEngine>,
    file_organizer: Arc<FileOrganizer>,
    metadata_manager: Arc<MetadataManager>,
    event_log: Arc<EventLog>,
    /// The torrent session, where there is one: a torrent task fails
    /// without it.
    torrents: Option<Arc<TorrentEngine>>,
}

/// The most segments a download is split into: the GUI sliders' upper bound.
const MAX_SEGMENTS: usize = 32;

/// Download task
#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub id: String,
    pub video_info: VideoInfo,
    pub output_path: PathBuf,
    pub format: Format,
    pub status: TaskStatus,
    pub progress: Option<DownloadProgress>,
    pub added_at: DateTime<Utc>,
    /// The user's output-format choice for this download (B-GUI-005).
    pub output_format: OutputFormat,
    /// Per-download "Ignore certificate errors (unsafe)" opt-in: this task
    /// (and any retry/resume of it) runs on an insecure-TLS engine copy.
    /// Never a global default; bridge requests never set it.
    pub insecure_tls: bool,
    /// The torrent this task downloads; `None` for every other download.
    /// `output_path` is then the torrent's own folder while it downloads,
    /// and where its files were put once it has finished.
    pub torrent: Option<TorrentSpec>,
}

/// Task status
#[derive(Debug, Clone, PartialEq, Default)]
pub enum TaskStatus {
    #[default]
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed(String),
    Cancelled,
}

/// Download handle for managing active downloads
struct DownloadHandle {
    task_id: String,
    join_handle: JoinHandle<()>,
    progress_handle: JoinHandle<()>,
    cancel_tx: mpsc::Sender<()>,
    // snapshot of the task for monitoring
    task: DownloadTask,
}

impl QueueManager {
    /// Create new queue manager
    pub fn new(
        max_concurrent: usize,
        engine: DownloadEngine,
        file_organizer: FileOrganizer,
        metadata_manager: MetadataManager,
        event_log: Arc<EventLog>,
    ) -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            active_downloads: Arc::new(Mutex::new(HashMap::new())),
            max_concurrent: AtomicUsize::new(max_concurrent),
            segments: AtomicUsize::new(engine.segments()),
            // Stopping a task stops the ffmpeg its yt-dlp started, too.
            engine: Arc::new(engine.with_ytdlp_process_group()),
            file_organizer: Arc::new(file_organizer),
            metadata_manager: Arc::new(metadata_manager),
            event_log,
            torrents: None,
        }
    }

    /// The same manager, with the session its torrent tasks download in.
    pub fn with_torrents(mut self, torrents: Arc<TorrentEngine>) -> Self {
        self.torrents = Some(torrents);
        self
    }

    /// New limits from the GUI (UI-02). They govern downloads that start from
    /// now on: running downloads keep their segments and are never stopped.
    pub async fn set_limits(&self, max_concurrent: usize, segments: usize) {
        self.max_concurrent
            .store(max_concurrent.max(1), Ordering::SeqCst);
        self.segments
            .store(segments.clamp(1, MAX_SEGMENTS), Ordering::SeqCst);
        info!(
            "[QUEUE] limits for new downloads: max_concurrent={} segments={}",
            self.max_concurrent.load(Ordering::SeqCst),
            self.segments.load(Ordering::SeqCst)
        );
        // A higher limit may let queued tasks start now.
        self.process_queue().await;
    }

    /// The shared download engine (its probe tells a direct file from a page).
    pub fn engine(&self) -> &DownloadEngine {
        &self.engine
    }

    /// The engine a task runs on: the shared one, or a copy with its own TLS
    /// opt-in and the current segment count.
    async fn engine_for(&self, task: &DownloadTask) -> Arc<DownloadEngine> {
        let engine = if task.insecure_tls {
            warn!(
                "⚠️ [QUEUE] Task {} runs with TLS certificate validation DISABLED (per-download opt-in)",
                task.id
            );
            Arc::new(self.engine.with_insecure_tls())
        } else {
            Arc::clone(&self.engine)
        };
        // A download with parts on disk keeps the plan they were written
        // with: a different segment count fails the resume identity check
        // and discards them. The sidecar is a file beside the download, so its
        // count is used only for this URL and within the usual range.
        let sidecar = crate::downloader::resume_guard::sidecar_path(&task.output_path);
        let segments = match crate::downloader::resume_guard::read_sidecar(&sidecar).await {
            Some(identity) if identity.is_for(&task.format.url) => {
                identity.segment_count().clamp(1, MAX_SEGMENTS)
            }
            _ => self.segments.load(Ordering::SeqCst),
        };
        if engine.segments() == segments {
            engine
        } else {
            Arc::new(engine.with_segments(segments))
        }
    }

    /// Move into the library the finished files an earlier attempt could not
    /// (R-4): completed tasks whose recorded file is still in their own
    /// `<library>/Temp/<task id>/` folder. Returns each task moved and where
    /// its file now is; one that still can't be moved stays where it is,
    /// completed, for the next start.
    ///
    /// Only the path recorded for a task is moved, and only out of that
    /// task's own staging folder: nothing is picked by what it is called.
    pub async fn organize_leftovers(&self) -> Vec<(String, PathBuf)> {
        let waiting: Vec<DownloadTask> = {
            let queue = self.queue.lock().await;
            queue
                .iter()
                .filter(|task| {
                    // shortcut: a finished torrent that could not be moved
                    // stays in its temporary folder; moving it later needs
                    // its list of selected files, which no log line holds.
                    task.status == TaskStatus::Completed
                        && task.torrent.is_none()
                        && crate::utils::staged_library_root(&task.output_path, &task.id).is_some()
                })
                .cloned()
                .collect()
        };
        let mut moved = Vec::new();
        for task in waiting {
            let organized = Self::organize_completed_file_static(
                Arc::clone(&self.file_organizer),
                Arc::clone(&self.metadata_manager),
                &task,
                &task.output_path,
            )
            .await;
            let final_path = match organized {
                Ok(path) => path,
                Err(e) => {
                    warn!(
                        "Task {}'s finished file is still at {}: {e}",
                        task.id,
                        task.output_path.display()
                    );
                    continue;
                }
            };
            Self::clear_task_temp_dir(&task.output_path, &task.id).await;
            {
                let mut queue = self.queue.lock().await;
                if let Some(queued) = queue.iter_mut().find(|t| t.id == task.id) {
                    queued.output_path = final_path.clone();
                }
            }
            // The log's last word on a task's path is where a restart looks.
            let _ = self
                .event_log
                .log(QueueEvent::TaskCompleted {
                    task_id: task.id.clone(),
                    output_path: final_path.clone(),
                    timestamp: Utc::now(),
                })
                .await;
            info!("Organized task {} into {}", task.id, final_path.display());
            moved.push((task.id, final_path));
        }
        moved
    }

    /// Rehydrate queue state from event log
    pub async fn rehydrate(&self) -> Result<()> {
        info!("Rehydrating queue state from event log...");
        let events = self.event_log.read_events().await?;

        // Reconstruct state
        // We use a map to track the latest state of each task
        let mut tasks: HashMap<String, DownloadTask> = HashMap::new();

        for event in events {
            match event {
                QueueEvent::TaskAdded {
                    task_id,
                    video_info,
                    format,
                    output_path,
                    timestamp,
                    output_format,
                    insecure_tls,
                    torrent,
                } => {
                    // Create task with fully restored format
                    tasks.insert(
                        task_id.clone(),
                        DownloadTask {
                            id: task_id,
                            video_info: *video_info,
                            output_path,
                            format: *format, // Use the persisted format
                            status: TaskStatus::Queued,
                            progress: None,
                            added_at: timestamp,
                            output_format,
                            insecure_tls,
                            torrent,
                        },
                    );
                }
                QueueEvent::TaskStarted { task_id, .. } => {
                    // If it was started, it might have been interrupted.
                    // On restart, we should treat it as 'Queued' to retry, or 'Paused' to let user decide?
                    // Let's set to Paused so we don't auto-blast downloads on startup.
                    if let Some(task) = tasks.get_mut(&task_id) {
                        task.status = TaskStatus::Paused;
                    }
                }
                QueueEvent::TaskPaused { task_id, .. } => {
                    if let Some(task) = tasks.get_mut(&task_id) {
                        task.status = TaskStatus::Paused;
                    }
                }
                QueueEvent::TaskResumed { task_id, .. } => {
                    if let Some(task) = tasks.get_mut(&task_id) {
                        task.status = TaskStatus::Paused; // See TaskStarted logic
                    }
                }
                QueueEvent::TaskCompleted {
                    task_id,
                    output_path,
                    ..
                } => {
                    if let Some(task) = tasks.get_mut(&task_id) {
                        task.status = TaskStatus::Completed;
                        task.output_path = output_path;
                    }
                }
                QueueEvent::TaskFailed { task_id, error, .. } => {
                    if let Some(task) = tasks.get_mut(&task_id) {
                        task.status = TaskStatus::Failed(error);
                    }
                }
                QueueEvent::TaskRemoved { task_id, .. } => {
                    tasks.remove(&task_id);
                }
                QueueEvent::TorrentSelection {
                    task_id, selected, ..
                } => {
                    if let Some(spec) = tasks.get_mut(&task_id).and_then(|t| t.torrent.as_mut()) {
                        spec.selected = Some(selected);
                    }
                }
                QueueEvent::TorrentSharing {
                    task_id,
                    seeding,
                    uploaded,
                    ..
                } => {
                    if let Some(spec) = tasks.get_mut(&task_id).and_then(|t| t.torrent.as_mut()) {
                        spec.seeding = seeding;
                        spec.uploaded = uploaded;
                    }
                }
            }
        }

        // Populate the live queue
        let mut queue = self.queue.lock().await;
        // Clear existing (though mostly empty on startup)
        queue.clear();

        // Sort by added_at to maintain order?
        // HashMap iteration is arbitrary.
        let mut sorted_tasks: Vec<DownloadTask> = tasks.into_values().collect();
        sorted_tasks.sort_by_key(|t| t.added_at);

        for task in sorted_tasks {
            // Only add tasks that are NOT completed/active?
            // Actually, we want to show completed tasks too if they persist in UI.
            // But if they are completed, they might just clutter.
            // Let's load everything for now, but `QueueManager` usually processes Queued tasks.
            queue.push_back(task);
        }

        info!("Rehydration complete. Loaded {} tasks.", queue.len());
        let in_use: HashSet<String> = queue
            .iter()
            .filter_map(|task| task.kept_torrent())
            .map(str::to_string)
            .collect();
        drop(queue);
        // What a preview that was never started left behind, and the file
        // lists of finished torrents that are not shared: their rows are
        // not shown again.
        if let Some(torrents) = &self.torrents {
            torrents.sweep(&in_use).await;
        }
        Ok(())
    }

    /// Add task to queue
    pub async fn add_task(&self, task: DownloadTask) -> Result<String> {
        let task_id = task.id.clone();

        debug!("📥 [QUEUE] add_task called for: {}", task_id);

        // One unfinished task a torrent: two would write the same pieces
        // into two folders, and the session holds a torrent once.
        if let Some(spec) = &task.torrent {
            let queue = self.queue.lock().await;
            let queued = queue
                .iter()
                .any(|other| other.unfinished_torrent() == Some(spec.info_hash.as_str()));
            if queued {
                return Err(RustloaderError::OperationFailed(
                    "This torrent is already in the queue".to_string(),
                )
                .into());
            }
        }

        // Capture fields for logging
        let log_video_info = task.video_info.clone();
        let log_format = task.format.clone();
        let log_output_path = task.output_path.clone();
        let task_output_format = task.output_format.clone();
        let task_insecure_tls = task.insecure_tls;

        // LOG EVENT — before the task is visible to the scheduler.
        //
        // `start()` polls the queue every 500ms and logs TaskStarted as soon
        // as it picks a task up. With the push first, that could reach the log
        // ahead of this line; a crash in that window leaves a log whose
        // TaskStarted names an id no TaskAdded ever introduced, which
        // `rehydrate` drops (get_mut on a missing entry is a no-op) — so the
        // task comes back as plain Queued and the next launch auto-starts it,
        // exactly what I-6 forbids.
        if let Err(e) = self
            .event_log
            .log(QueueEvent::TaskAdded {
                task_id: task_id.clone(),
                video_info: Box::new(log_video_info),
                format: Box::new(log_format),
                output_path: log_output_path,
                timestamp: Utc::now(),
                output_format: task_output_format,
                insecure_tls: task_insecure_tls,
                torrent: task.torrent.clone(),
            })
            .await
        {
            error!("Failed to log TaskAdded event: {}", e);
        }

        // Add to queue
        {
            let mut queue = self.queue.lock().await;
            queue.push_back(task);
            debug!("📋 [QUEUE] Task added, queue size: {}", queue.len());
        }

        info!("Added task {} to queue", task_id);
        debug!("📋 [QUEUE] Task added, waiting for persistent loop to pick it up...");

        // DO NOT call process_queue() here.
        // If we call it here, it runs in the caller's runtime context.
        // The GUI creates a temporary runtime for the add_task call, which is dropped immediately.
        // If we spawn the download task here, it dies with the temporary runtime.
        // We must let the persistent start() loop (running on the main app runtime) pick it up.

        debug!("✅ [QUEUE] add_task completed for: {}", task_id);

        debug!("✅ [QUEUE] add_task completed for: {}", task_id);

        debug!("✅ [QUEUE] add_task completed for: {}", task_id);

        Ok(task_id)
    }

    /// Start processing queue
    pub async fn start(&self) {
        info!("Starting queue processing (persistent loop)");

        loop {
            // Process available queued tasks
            self.process_queue().await;

            // Short sleep between iterations to avoid busy-loop
            tokio::time::sleep(Duration::from_millis(500)).await;

            // If no work present, sleep a bit longer
            let has_work = {
                let queue = self.queue.lock().await;
                let active = self.active_downloads.lock().await;
                !queue.is_empty() || !active.is_empty()
            };

            if !has_work {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    /// Pause specific task
    pub async fn pause_task(&self, task_id: &str) -> Result<()> {
        // LOCKING HIERARCHY: queue (Level 2) -> active (Level 1)
        // We need to update status in queue first (or at least hold the lock),
        // then remove from active.

        let mut queue = self.queue.lock().await;

        // 1. Find and update status in Master Store
        let task_opt = queue.iter_mut().find(|t| t.id == task_id);

        if let Some(task) = task_opt {
            let previous_status = task.status.clone();
            task.status = TaskStatus::Paused;
            info!(
                "Paused task {} (Status: {:?} -> Paused)",
                task_id, previous_status
            );

            // LOG EVENT
            let _ = self
                .event_log
                .log(QueueEvent::TaskPaused {
                    task_id: task_id.to_string(),
                    timestamp: Utc::now(),
                })
                .await;

            // 2. If it was Downloading, we must cancel the active handle
            let mut stopping = None;
            if previous_status == TaskStatus::Downloading {
                // We must drop queue lock before acquiring active lock?
                // The Hierarchy Rule says: Lock queue THEN active.
                // So we can hold queue lock while acquiring active.

                let mut active = self.active_downloads.lock().await;
                if let Some(handle) = active.remove(task_id) {
                    // Send cancel signal
                    if let Err(e) = handle.cancel_tx.send(()).await {
                        warn!("Failed to send pause signal to task {}: {}", task_id, e);
                    }
                    // Abort
                    handle.join_handle.abort();
                    handle.progress_handle.abort();
                    stopping = Some(handle.join_handle);
                }
            }

            // Return once the download has stopped (R-3): a Resume right
            // after this must not start beside a yt-dlp or ffmpeg that is
            // still writing the task's files. Outside the locks, bounded.
            drop(queue);
            Self::wait_stopped(stopping).await;

            return Ok(());
        }

        Err(RustloaderError::TaskNotFound(task_id.to_string()).into())
    }

    /// Resume specific task
    pub async fn resume_task(&self, task_id: &str) -> Result<()> {
        debug!("🔄 [RESUME] Attempting to resume task: {}", task_id);

        let mut queue = self.queue.lock().await;

        if let Some(task) = queue.iter_mut().find(|t| t.id == task_id) {
            // Resume logic: Just set to Queued
            if task.status == TaskStatus::Paused
                || task.status == TaskStatus::Failed("".to_string())
                || matches!(task.status, TaskStatus::Failed(_))
            {
                task.status = TaskStatus::Queued;
                info!("✅ [RESUME] Task {} set to Queued", task_id);

                // LOG EVENT
                let _ = self
                    .event_log
                    .log(QueueEvent::TaskResumed {
                        task_id: task_id.to_string(),
                        timestamp: Utc::now(),
                    })
                    .await;

                // Drop lock before triggering process_queue (cleaner, though not strictly required if process_queue handles its own locks correctly)
            } else {
                return Err(RustloaderError::OperationFailed(format!(
                    "Task {} is not in a resumable state (status: {:?})",
                    task_id, task.status
                ))
                .into());
            }
        } else {
            return Err(RustloaderError::TaskNotFound(task_id.to_string()).into());
        }

        drop(queue);

        // Trigger scheduler to see if it can pick it up immediately
        self.process_queue().await;

        Ok(())
    }

    /// Cancel task
    pub async fn cancel_task(&self, task_id: &str) -> Result<()> {
        // LOCKING HIERARCHY: queue (Level 2) -> active (Level 1)
        let mut queue = self.queue.lock().await;

        // 1. Update Status in Queue
        let task_opt = queue.iter_mut().find(|t| t.id == task_id);

        if let Some(task) = task_opt {
            let was_downloading = task.status == TaskStatus::Downloading;
            // Asked before the status changes: a finished torrent's files
            // are the user's, and are not touched below.
            let torrent = task.unfinished_torrent().map(str::to_string);
            let is_torrent = task.torrent.is_some();
            task.status = TaskStatus::Cancelled;
            let output_path = task.output_path.clone();

            // LOG EVENT
            self.log_cancellation(task_id).await;

            // 2. If active, cancel engine
            let mut stopping = None;
            if was_downloading {
                let mut active = self.active_downloads.lock().await;
                if let Some(handle) = active.remove(task_id) {
                    if let Err(e) = handle.cancel_tx.send(()).await {
                        warn!("Failed to send cancel signal to task {}: {}", task_id, e);
                    }
                    handle.join_handle.abort();
                    handle.progress_handle.abort();
                    stopping = Some(handle.join_handle);
                }
            }

            // 3. Orphan hygiene: a cancelled task's `.partN` files and resume
            // sidecar are litter, not resumable state — drop them. Done after
            // releasing the locks (filesystem I/O outside the critical
            // section); pause_task deliberately does NOT do this, so
            // cross-session resume keeps working.
            drop(queue);
            Self::wait_stopped(stopping).await;
            self.drop_torrent(torrent, &output_path, task_id).await;
            if !is_torrent {
                Self::cleanup_task_artifacts(&output_path).await;
                Self::clear_task_temp_dir(&output_path, task_id).await;
            }

            info!("Cancelled task {}", task_id);
            return Ok(());
        }

        Err(RustloaderError::TaskNotFound(task_id.to_string()).into())
    }

    /// Log cancellation (Helper called by cancel_task)
    async fn log_cancellation(&self, task_id: &str) {
        let _ = self
            .event_log
            .log(QueueEvent::TaskRemoved {
                task_id: task_id.to_string(),
                timestamp: Utc::now(),
            })
            .await;
    }

    /// Get all tasks
    pub async fn get_all_tasks(&self) -> Vec<DownloadTask> {
        let queue = self.queue.lock().await;
        queue.iter().cloned().collect()
    }

    /// Clear completed tasks
    pub async fn clear_completed(&self) -> Result<()> {
        let mut torrents = Vec::new();
        {
            let mut queue = self.queue.lock().await;
            queue.retain(|task| {
                // A finished torrent that is shared is not done with.
                let shared = task.torrent.as_ref().is_some_and(|spec| spec.seeding);
                let clear = task.status == TaskStatus::Completed && !shared;
                if let (true, Some(spec)) = (clear, &task.torrent) {
                    torrents.push((task.id.clone(), spec.info_hash.clone()));
                }
                !clear
            });

            let mut active = self.active_downloads.lock().await;
            active.retain(|_, handle| handle.task.status != TaskStatus::Completed);
        }

        info!("Cleared completed tasks from queue and active downloads");
        for (task_id, info_hash) in torrents {
            let _ = self
                .event_log
                .log(QueueEvent::TaskRemoved {
                    task_id,
                    timestamp: Utc::now(),
                })
                .await;
            self.forget_finished(&info_hash).await;
        }
        Ok(())
    }

    /// Resume all paused and failed tasks
    pub async fn resume_all(&self) -> Result<()> {
        info!("🔄 [RESUME ALL] Resuming all paused and failed tasks");

        {
            let mut queue = self.queue.lock().await;
            for task in queue.iter_mut() {
                if task.status == TaskStatus::Paused || matches!(task.status, TaskStatus::Failed(_))
                {
                    task.status = TaskStatus::Queued;
                    info!("✅ [RESUME ALL] Task {} set to Queued", task.id);

                    // Log event
                    let _ = self
                        .event_log
                        .log(QueueEvent::TaskResumed {
                            task_id: task.id.clone(),
                            timestamp: Utc::now(),
                        })
                        .await;
                }
            }
        }

        // Trigger scheduler once after all tasks are set to Queued
        self.process_queue().await;

        Ok(())
    }

    /// Remove a specific task (for Remove button on individual tasks)
    pub async fn remove_task(&self, task_id: &str) -> Result<()> {
        // Remove from queue, capturing the output path for artifact cleanup
        let removed = {
            let mut queue = self.queue.lock().await;
            let removed = queue.iter().find(|task| task.id == task_id).cloned();
            queue.retain(|task| task.id != task_id);
            removed
        };

        // Remove from active downloads, stopping the download the way
        // `cancel_task` does. Dropping the handle alone is not enough: the
        // progress handler keeps running, and its "no active entry yet" branch
        // re-inserts a placeholder on the next progress event — a phantom
        // `Downloading` entry for a task that no longer exists, which
        // `clear_completed` (Completed-only) can never remove.
        let mut stopping = None;
        {
            let mut active = self.active_downloads.lock().await;
            if let Some(handle) = active.remove(task_id) {
                if let Err(e) = handle.cancel_tx.send(()).await {
                    warn!(
                        "Failed to send cancel signal to removed task {}: {}",
                        task_id, e
                    );
                }
                handle.join_handle.abort();
                handle.progress_handle.abort();
                stopping = Some(handle.join_handle);
            }
        }
        Self::wait_stopped(stopping).await;

        info!("Removed task {} from queue and active downloads", task_id);

        let _ = self
            .event_log
            .log(QueueEvent::TaskRemoved {
                task_id: task_id.to_string(),
                timestamp: Utc::now(),
            })
            .await;

        // Orphan hygiene: drop the removed task's `.partN` files and resume
        // sidecar. A no-op for completed tasks (the engine already cleaned
        // both at merge time) and for tasks not found in the queue.
        match removed {
            Some(task) if task.torrent.is_some() => {
                let torrent = task.unfinished_torrent().map(str::to_string);
                self.drop_torrent(torrent, &task.output_path, task_id).await;
                if let (TaskStatus::Completed, Some(spec)) = (&task.status, &task.torrent) {
                    self.forget_finished(&spec.info_hash).await;
                }
            }
            Some(task) => {
                Self::cleanup_task_artifacts(&task.output_path).await;
                Self::clear_task_temp_dir(&task.output_path, task_id).await;
            }
            None => {}
        }

        Ok(())
    }

    /// For Cancel and Remove of an unfinished torrent task, `info_hash`
    /// being its torrent: out of the session, and its kept file list and
    /// the data it had downloaded deleted. `None` (a finished torrent, or
    /// one already cancelled) does nothing: finished files are the user's.
    async fn drop_torrent(&self, info_hash: Option<String>, output_path: &Path, task_id: &str) {
        let Some(info_hash) = info_hash else {
            return;
        };
        // First, and waited for: it closes the files deleted next.
        if let Some(torrents) = &self.torrents {
            if self.torrent_listed(&info_hash, task_id).await {
                // Another task holds the same torrent (a finished copy):
                // the file list and a share of it are that task's.
                torrents.stop_download(&info_hash, output_path).await;
            } else {
                torrents.forget(&info_hash).await;
            }
        }
        crate::torrent::library::discard_staged(output_path, task_id).await;
    }

    /// A listed task other than `but` is of this torrent.
    async fn torrent_listed(&self, info_hash: &str, but: &str) -> bool {
        self.queue.lock().await.iter().any(|task| {
            task.id != but
                && task.status != TaskStatus::Cancelled
                && task
                    .torrent
                    .as_ref()
                    .is_some_and(|spec| spec.info_hash == info_hash)
        })
    }

    /// A finished torrent's task has left the list: it stops being shared and
    /// its kept file list is deleted, unless another listed task is of the
    /// same torrent. Its files stay.
    async fn forget_finished(&self, info_hash: &str) {
        let Some(torrents) = &self.torrents else {
            return;
        };
        // The task that left is off the list already.
        if !self.torrent_listed(info_hash, "").await {
            torrents.forget_finished(info_hash).await;
        }
    }

    /// Write down that a finished torrent's files are shared, or no longer,
    /// and how much has been uploaded for it. Kept for a restart.
    pub async fn set_seeding(&self, task_id: &str, seeding: bool, uploaded: u64) -> Result<()> {
        let mut queue = self.queue.lock().await;
        let spec = queue
            .iter_mut()
            .find(|task| task.id == task_id && task.status == TaskStatus::Completed)
            .and_then(|task| task.torrent.as_mut())
            .ok_or_else(|| RustloaderError::TaskNotFound(task_id.to_string()))?;
        spec.seeding = seeding;
        spec.uploaded = uploaded;
        let _ = self
            .event_log
            .log(QueueEvent::TorrentSharing {
                task_id: task_id.to_string(),
                seeding,
                uploaded,
                timestamp: Utc::now(),
            })
            .await;
        Ok(())
    }

    /// Choose again which files an unfinished torrent task downloads. The
    /// choice is kept for a restart. A running download is stopped and
    /// queued again to take it up.
    pub async fn select_torrent_files(&self, task_id: &str, selected: Vec<usize>) -> Result<()> {
        if selected.is_empty() {
            return Err(crate::torrent::TorrentError::NothingSelected.into());
        }
        let mut queue = self.queue.lock().await;
        let Some(task) = queue.iter_mut().find(|t| t.id == task_id) else {
            return Err(RustloaderError::TaskNotFound(task_id.to_string()).into());
        };
        if task.unfinished_torrent().is_none() {
            return Err(RustloaderError::OperationFailed(
                "Only a torrent that has not finished can have its files chosen again".to_string(),
            )
            .into());
        }
        if let Some(spec) = task.torrent.as_mut() {
            spec.selected = Some(selected.clone());
        }
        let _ = self
            .event_log
            .log(QueueEvent::TorrentSelection {
                task_id: task_id.to_string(),
                selected,
                timestamp: Utc::now(),
            })
            .await;
        if task.status != TaskStatus::Downloading {
            return Ok(());
        }
        // shortcut: the torrent starts again and hashes its data once more.
        // The engine can change a selection in place, but refuses while it
        // checks the data and needs a pause once the torrent has finished.
        task.status = TaskStatus::Paused;
        let stopping = {
            let mut active = self.active_downloads.lock().await;
            active.remove(task_id).map(|handle| {
                let _ = handle.cancel_tx.try_send(());
                handle.join_handle.abort();
                handle.progress_handle.abort();
                handle.join_handle
            })
        };
        drop(queue);
        Self::wait_stopped(stopping).await;
        self.resume_task(task_id).await
    }

    /// Wait, briefly, until an aborted download has been dropped, so its
    /// yt-dlp and any ffmpeg it started have been killed and have exited
    /// (the engine's process group) before its files are deleted.
    async fn wait_stopped(download: Option<JoinHandle<()>>) {
        if let Some(download) = download {
            let _ = tokio::time::timeout(Duration::from_secs(5), download).await;
        }
    }

    /// Delete what a staged download left in its own folder,
    /// `<library>/Temp/<task id>/`: its in-flight files (see
    /// [`is_in_flight_file`]), then the folder once empty.
    ///
    /// For a download whose partial data is no longer wanted only — moved to
    /// the library, cancelled or removed — never on pause or failure, which
    /// resume from these files. Nothing else is touched: the finished output
    /// (`<stem>.<ext>`, say one that couldn't be organized) is kept whatever
    /// the task's status, a path that isn't this task's staging folder (a download
    /// queued before staging existed) or a folder that is a symlink is left
    /// alone, symlinks inside are removed rather than followed, and a folder
    /// still holding anything stays.
    async fn clear_task_temp_dir(output_path: &Path, task_id: &str) {
        if crate::utils::staged_library_root(output_path, task_id).is_none() {
            return;
        }
        let (Some(dir), Some(stem)) = (
            output_path.parent(),
            output_path.file_stem().and_then(|s| s.to_str()),
        ) else {
            return;
        };
        let real_dir = tokio::fs::symlink_metadata(dir)
            .await
            .is_ok_and(|meta| meta.is_dir());
        if !real_dir {
            return;
        }
        let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let owned = entry
                .file_name()
                .to_str()
                .is_some_and(|name| is_in_flight_file(name, stem));
            let is_dir = entry.file_type().await.map_or(true, |t| t.is_dir());
            if owned && !is_dir {
                if let Err(e) = tokio::fs::remove_file(entry.path()).await {
                    warn!(
                        "Failed to remove temporary file {}: {}",
                        entry.path().display(),
                        e
                    );
                }
            }
        }
        if let Err(e) = tokio::fs::remove_dir(dir).await {
            warn!(
                "Kept the temporary folder {} (not empty or not removable): {}",
                dir.display(),
                e
            );
        }
    }

    /// Best-effort removal of a task's on-disk download litter: the
    /// `<output>.partN` segment files and the `<output>.rustloader-resume`
    /// identity sidecar (F-DL-003). Called on cancel/remove ONLY — pause must
    /// leave both in place so cross-session resume keeps working. Failures
    /// are logged, never propagated: cleanup must not break cancel/remove.
    async fn cleanup_task_artifacts(output_path: &Path) {
        remove_sidecar(&sidecar_path(output_path)).await;

        // A cancel during the merge leaves the merge temp behind (the merge
        // writes there rather than the output, so it can't publish a
        // truncated file).
        let merge_temp = merging_temp_path(output_path);
        match tokio::fs::remove_file(&merge_temp).await {
            Ok(()) => debug!("Removed merge temp: {}", merge_temp.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn!(
                "Failed to remove merge temp {}: {}",
                merge_temp.display(),
                e
            ),
        }

        // The segment count isn't known at this layer (the engine derives it
        // from the probed file size + config), so match
        // `<file_name>.part<digits>` in the output's directory instead of
        // reconstructing the plan `calculate_segments` would produce.
        let Some(file_name) = output_path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let prefix = format!("{file_name}.part");
        let dir = match output_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let mut entries = match tokio::fs::read_dir(dir).await {
            Ok(entries) => entries,
            Err(e) => {
                warn!(
                    "Failed to scan {} for orphaned segment parts: {}",
                    dir.display(),
                    e
                );
                return;
            }
        };
        loop {
            match entries.next_entry().await {
                Ok(Some(entry)) => {
                    let name = entry.file_name();
                    let is_part = name.to_str().is_some_and(|name| {
                        name.strip_prefix(&prefix)
                            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    });
                    if !is_part {
                        continue;
                    }
                    if let Err(e) = tokio::fs::remove_file(entry.path()).await {
                        warn!(
                            "Failed to remove orphaned segment part {}: {}",
                            entry.path().display(),
                            e
                        );
                    } else {
                        debug!("Removed orphaned segment part: {}", entry.path().display());
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    warn!(
                        "Failed to scan {} for orphaned segment parts: {}",
                        dir.display(),
                        e
                    );
                    break;
                }
            }
        }
    }

    /// Process the queue
    /// Process the queue
    ///
    /// This is the heartbeat of the scheduler. It scans the queue for pending tasks
    /// and starts them if slots are available.
    async fn process_queue(&self) {
        debug!("⚙️  [QUEUE] process_queue heartbeat");

        // v0.5.1 ATOMIC PRE-REGISTRATION
        // Lock BOTH queue and active_downloads to ensure atomic state transitions.
        // This eliminates the race window where a task is Downloading but not in active.
        let mut queue = self.queue.lock().await;
        let mut active = self.active_downloads.lock().await;

        // Zombie Defense: Check for tasks that are Downloading but have no active handle
        // Since we now hold both locks, this check is safe.
        for task in queue.iter_mut() {
            if task.status == TaskStatus::Downloading && !active.contains_key(&task.id) {
                // This should never happen with atomic pre-registration
                // If it does, it's a critical bug - log and fail the task
                error!("🧟 [ZOMBIE] CRITICAL: Task {} is Downloading but not in active_downloads. This indicates a logic error.", task.id);
                task.status = TaskStatus::Failed("Internal error: task lost (zombie)".to_string());
            }
        }

        // Count active downloads from state
        let active_count = queue
            .iter()
            .filter(|t| t.status == TaskStatus::Downloading)
            .count();

        debug!("   - Active downloads (from state): {}", active_count);
        let max_concurrent = self.max_concurrent.load(Ordering::SeqCst);
        debug!("   - Max concurrent: {}", max_concurrent);

        if active_count >= max_concurrent {
            debug!("⚠️  [QUEUE] Max concurrent reached, skipping");
            return;
        }

        // Find candidates and ATOMICALLY pre-register them
        let mut tasks_to_start = Vec::new();
        let slots_available = max_concurrent - active_count;
        let mut started_count = 0;

        for task in queue.iter_mut() {
            if started_count >= slots_available {
                break;
            }

            if task.status == TaskStatus::Queued {
                // ATOMIC PRE-REGISTRATION:
                // Step 1: Create placeholder cancellation channel
                let (cancel_tx, _cancel_rx) = mpsc::channel::<()>(1);

                // Step 2: Insert placeholder into active_downloads FIRST
                let placeholder_handle = DownloadHandle {
                    task_id: task.id.clone(),
                    join_handle: tokio::spawn(async {}), // Dummy, will be replaced
                    progress_handle: tokio::spawn(async {}), // Dummy, will be replaced
                    cancel_tx,
                    task: task.clone(),
                };
                active.insert(task.id.clone(), placeholder_handle);

                // Step 3: NOW set status to Downloading (safe because already in active)
                task.status = TaskStatus::Downloading;
                info!(
                    "🚀 [SCHEDULER] Atomically reserved slot for task: {}",
                    task.id
                );

                tasks_to_start.push(task.clone());
                started_count += 1;
            }
        }

        // Drop locks before spawning to avoid blocking
        drop(active);
        drop(queue);

        if tasks_to_start.is_empty() {
            return;
        }

        // Spawn Engines - they will UPDATE the existing active_downloads entry
        for task in tasks_to_start {
            info!("🚀 [QUEUE] Spawning engine for: {}", task.id);

            // Log Started Event
            let _ = self
                .event_log
                .log(QueueEvent::TaskStarted {
                    task_id: task.id.clone(),
                    timestamp: Utc::now(),
                })
                .await;

            self.start_download(task).await;
        }
    }

    /// Spawn the task that folds engine progress into the queue — the only
    /// thing the monitor reads — and, while the download is still live, into
    /// its active-downloads snapshot.
    fn spawn_progress_handler(
        &self,
        task_id: String,
        mut progress_rx: mpsc::Receiver<DownloadProgress>,
    ) -> JoinHandle<()> {
        let queue = Arc::clone(&self.queue);
        let active_downloads = Arc::clone(&self.active_downloads);
        debug!("📡 [PROGRESS] Spawning progress receiver for: {}", task_id);
        tokio::spawn(async move {
            debug!("📡 [PROGRESS] Progress receiver started for: {}", task_id);
            loop {
                match progress_rx.recv().await {
                    Some(progress) => {
                        debug!(
                            "🔁 [PROGRESS] Received for {}: {:.2}%",
                            task_id,
                            progress.percentage() as f32
                        );

                        // Update task progress in the queued snapshot
                        // LOCKING: We need to update the Master List (Queue) with progress
                        let mut queue = queue.lock().await;
                        if let Some(t) = queue.iter_mut().find(|t| t.id == task_id) {
                            t.progress = Some(progress.clone());
                        }
                        drop(queue); // release queue lock immediately

                        // CRITICAL: Also update the active_downloads snapshot so the monitor
                        // (which reads active downloads) will see progress updates.
                        let mut active = active_downloads.lock().await;
                        if let Some(handle) = active.get_mut(&task_id) {
                            handle.task.progress = Some(progress.clone());
                            debug!("✅ [PROGRESS] Updated active_downloads for: {}", task_id);
                        } else {
                            // No entry: the task has been cancelled or removed,
                            // or its completion already tidied up. Inserting a
                            // placeholder here — as this used to — resurrects a
                            // handle with dummy tasks and a stale `Downloading`
                            // snapshot that nothing can ever clear
                            // (`clear_completed` retains on Completed), leaking
                            // it for the process lifetime and keeping
                            // `start()`'s has_work permanently true.
                            //
                            // Nothing needs it: the monitor reads the QUEUE via
                            // `get_all_tasks`, which the branch above already
                            // updated, and never looks at active_downloads.
                            debug!(
                                "📡 [PROGRESS] No active entry for {} (cancelled, removed, or already finished)",
                                task_id
                            );
                        }
                        // active lock dropped at end of scope
                    }
                    None => {
                        debug!("📡 [PROGRESS] progress_rx closed (None) for: {}", task_id);
                        break;
                    }
                }
            }
            debug!("📡 [PROGRESS] Progress receiver ended for: {}", task_id);
        })
    }

    /// Start downloading a task
    async fn start_download(&self, mut task: DownloadTask) {
        debug!("\n🎬 [QUEUE] ========== start_download CALLED ==========");
        debug!("   - Task ID: {}", task.id);
        debug!("   - Title: {}", task.video_info.title);
        debug!("   - Output: {:?}", task.output_path);
        debug!("   - Format: {}", task.format.format_id);
        debug!("   - Format URL: {}", task.format.url);

        let task_id = task.id.clone();
        let output_path = task.output_path.clone();
        let url = task.format.url.clone();
        let output_format = task.output_format.clone();

        // `url` above is the extractor-RESOLVED direct URL, not the page the
        // user pasted. If the native path can't serve it (signed/session-bound
        // URLs 403 the probe — TikTok, YouTube DASH), the engine's yt-dlp
        // fallback must re-run extraction on the original page URL with the
        // chosen format, not retry the dead direct URL (B-DL-008).
        let page_fallback = {
            let page_url = task.video_info.url.clone();
            (!page_url.is_empty()).then(|| {
                // DASH-split video (no audio track) needs `+bestaudio` on
                // re-extraction; a complete format re-selects itself by id.
                let video_only = task.format.vcodec.as_deref().unwrap_or("none") != "none"
                    && task.format.acodec.as_deref().unwrap_or("none") == "none";
                let aac = output_format == crate::utils::OutputFormat::Mp4;
                PageFallback::new(page_url, &task.format.format_id, video_only, aac)
            })
        };

        info!("💾 [DOWNLOAD] start_download called for: {}", task_id);
        debug!("   - URL: {}", url);
        debug!("   - Output: {:?}", output_path);

        // A Pause or Quit during yt-dlp's conversion leaves a cut file under
        // the final name, which yt-dlp would take as finished on this run.
        if task.torrent.is_none()
            && crate::utils::staged_library_root(&output_path, &task_id).is_some()
        {
            crate::downloader::engine::remove_cut_conversion(&output_path, &output_format).await;
        }

        // Create channels for progress updates and cancellation
        let (progress_tx, mut progress_rx) = mpsc::channel::<DownloadProgress>(100);
        let (cancel_tx, mut cancel_rx) = mpsc::channel::<()>(1);

        debug!("   - Created progress channel");
        debug!("   - Starting download engine...");

        // Update task status
        // Update task status - ALREADY DONE in process_queue via reservation
        // task.status = TaskStatus::Downloading;
        // self.update_task_in_queue(task.clone()).await;

        // A flagged task gets its own insecure-TLS engine copy (native client
        // + yt-dlp args) — the shared engine is never mutated, so unflagged
        // tasks keep full certificate validation.
        let engine = self.engine_for(&task).await;
        let torrents = self.torrents.clone();
        let torrent = task.torrent.clone();
        let active_downloads = Arc::clone(&self.active_downloads);
        let queue = Arc::clone(&self.queue);
        // Clone for progress handler to update active_downloads snapshot
        let active_downloads_clone = Arc::clone(&self.active_downloads);

        // Clone file organizer and metadata manager for the spawned task
        let file_organizer = Arc::clone(&self.file_organizer);
        let metadata_manager = Arc::clone(&self.metadata_manager);
        let event_log = Arc::clone(&self.event_log); // CLONE EVENT LOG

        // Clone a snapshot of the task to keep in the active map
        let task_for_handle = task.clone();

        // Handle progress updates - spawn the receiver FIRST so the channel is ready
        // before the engine attempts to send progress messages.
        let progress_handler = self.spawn_progress_handler(task_id.clone(), progress_rx);

        debug!("   - Progress receiver spawned and waiting");

        // Start download task (task moved into the spawned future)
        let task_id_for_spawn = task_id.clone();

        debug!(
            "🔧 [SPAWN] About to spawn download engine for: {}",
            task_id_for_spawn
        );

        // WATCHDOG: spawn a short monitor that will print if engine logs don't appear
        {
            let task_id_wd = task_id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                warn!("⏰ [WATCHDOG] 2 seconds passed for task: {}", task_id_wd);
                warn!(
                    "   - If no engine logs above, the engine task is blocked or not being polled"
                );
            });
        }

        // Prepare a clone of the task id for the spawned closure so we don't move the
        // original `task_id_for_spawn` (we need it later for a debug print).
        let task_id_for_closure = task_id_for_spawn.clone();

        let join_handle = tokio::spawn(async move {
            debug!(
                "👋 [SPAWN] Inside spawned task! Task: {}",
                task_id_for_closure
            );
            debug!("👋 [SPAWN] About to call engine.download()");

            let mut cancelled = false;

            // Create a future that completes when either the download finishes or is cancelled.
            // A torrent task runs in the torrent session and names the files
            // it finished; any other task runs in the download engine.
            let download_task = async {
                match (&torrent, &torrents) {
                    (Some(spec), Some(torrents)) => torrents
                        .download(spec, &output_path, progress_tx.clone())
                        .await
                        .map(|done| (output_path.clone(), Some(done)))
                        .map_err(anyhow::Error::from),
                    (Some(_), None) => Err(anyhow::anyhow!(
                        "Torrents can't be downloaded in this session"
                    )),
                    (None, _) => engine
                        .download_with_fallback(
                            &url,
                            page_fallback,
                            output_format,
                            &output_path,
                            progress_tx.clone(),
                        )
                        .await
                        .map(|saved_path| (saved_path, None)),
                }
            };
            let cancel_task = cancel_rx.recv();

            tokio::select! {
                result = download_task => {
                    match result {
                        // The engine returns the path the file was really
                        // saved under: its extension is derived from the
                        // actual content, so it can differ from the
                        // provisional `output_path` the task was created with.
                        Ok((saved_path, torrent_done)) => {
                            info!("✅ [ENGINE] Task {} download completed successfully", task_id_for_closure);

                            // Organize the downloaded file
                            info!("🎯 [ORGANIZE] Starting file organization for task {}", task_id_for_closure);

                            // ✅ DEBUG BUG-007: Log pre-organization state
                            debug!("🔍 [ORGANIZE DEBUG] Pre-organization checks:");
                            debug!("   - File exists: {}", saved_path.exists());
                            debug!("   - File path: {:?}", saved_path);
                            debug!("   - File size: {} bytes",
                                     std::fs::metadata(&saved_path).map(|m| m.len()).unwrap_or(0));
                            debug!("   - Video title: {}", task.video_info.title);
                            debug!("   - Base dir: {:?}", file_organizer.base_dir);

                            let organized = match &torrent_done {
                                Some(done) => crate::torrent::library::into_library(
                                    &saved_path,
                                    &task_id_for_closure,
                                    &task.video_info.title,
                                    done,
                                )
                                .await
                                .map_err(anyhow::Error::from),
                                None => Self::organize_completed_file_static(
                                    file_organizer.clone(),
                                    metadata_manager.clone(),
                                    &task,
                                    &saved_path,
                                )
                                .await,
                            };
                            match organized {
                                Ok(final_path) => {
                                    info!("✅ [ORGANIZE] File organized at: {:?}", final_path);
                                    Self::clear_task_temp_dir(&output_path, &task_id_for_closure).await;
                                    task.output_path = final_path.clone();
                                    task.status = TaskStatus::Completed;
                                    info!("Task {} completed and organized successfully", task_id_for_closure);

                                    // LOG EVENT
                                    let _ = event_log.log(QueueEvent::TaskCompleted {
                                        task_id: task_id_for_closure.clone(),
                                        output_path: final_path,
                                        timestamp: Utc::now()
                                    }).await;
                                }
                                Err(e) => {
                                    // ✅ DEBUG BUG-007: Enhanced error logging
                                    error!("❌ [ORGANIZE] Organization failed: {}", e);
                                    error!("❌ [ORGANIZE] Error details: {:?}", e);
                                    error!("❌ [ORGANIZE] File remains at: {:?}", saved_path);
                                    error!("❌ [ORGANIZE] File size: {} bytes",
                                             std::fs::metadata(&saved_path).map(|m| m.len()).unwrap_or(0));

                                    // Don't fail the task, file is still downloaded
                                    task.status = TaskStatus::Completed;
                                    task.output_path = saved_path.clone();  // Keep the engine's saved path

                                    // Logged too, so a restart shows the finished file
                                    // (in its temporary folder) rather than a Paused task.
                                    let _ = event_log.log(QueueEvent::TaskCompleted {
                                        task_id: task_id_for_closure.clone(),
                                        output_path: saved_path.clone(),
                                        timestamp: Utc::now()
                                    }).await;

                                    warn!("Task {} completed but organization failed: {}. File at: {:?}",
                                          task_id_for_closure, e, saved_path);
                                }
                            }
                            // Where it ends up, not before: a move to another
                            // volume would drop the mark. A torrent's files
                            // were each marked as they were moved.
                            if torrent_done.is_none() {
                                crate::utils::platform::mark_downloaded(&task.output_path);
                            }
                        }
                        Err(e) => {
                            // Update task status to failed
                            task.status = TaskStatus::Failed(e.to_string());
                            error!("❌ [ENGINE] Task {} failed: {}", task_id_for_closure, e);
                            error!("Task {} failed: {}", task_id_for_closure, e);

                            // LOG EVENT
                            let _ = event_log.log(QueueEvent::TaskFailed {
                                task_id: task_id_for_closure.clone(),
                                error: e.to_string(),
                                timestamp: Utc::now()
                            }).await;
                        }
                    }
                }
                _ = cancel_task => {
                    // Task was cancelled
                    cancelled = true;
                    task.status = TaskStatus::Cancelled;
                    warn!("🛑 [ENGINE] Task {} was cancelled", task_id_for_closure);
                    info!("Task {} was cancelled", task_id_for_closure);
                }
            }

            // Update task in queue (Master Store). Whoever stopped a download
            // (Pause, Cancel or Remove) has already set its state there:
            // writing Cancelled over it would turn a Pause into a Cancel.
            if !cancelled {
                let mut q = queue.lock().await;
                if let Some(t) = q.iter_mut().find(|t| t.id == task_id_for_closure) {
                    t.status = task.status.clone();
                    t.output_path = task.output_path.clone();
                }
            }

            // Update task in active downloads (for handles/cancellation only)
            // Remove if no longer downloading (Completed/Failed)
            // NOTE: The FSM says remove from active if Finished.
            {
                let mut active = active_downloads.lock().await;
                // If it's done (Completed/Failed), we should remove it from active map
                // to free up slots.
                // If we treat active_downloads purely as "Running Engines", then yes.

                // wait, if we remove it, we can't send cancel signals?
                // But it's done.

                if matches!(task.status, TaskStatus::Completed | TaskStatus::Failed(_)) {
                    active.remove(&task_id_for_closure);
                } else {
                    // Update snapshot just in case we need it for something
                    if let Some(handle) = active.get_mut(&task_id_for_closure) {
                        handle.task.status = task.status.clone();
                        handle.task.output_path = task.output_path.clone();

                        // If cancelled externally, it might be removed already
                    }
                }
            }

            // If not cancelled, continue processing the queue
            if !cancelled {
                drop(active_downloads);
                drop(queue);
            }
        });

        debug!(
            "✅ [SPAWN] Spawned download engine task, join_handle created for: {}",
            task_id_for_spawn
        );

        // v0.5.1: UPDATE the existing active_downloads entry (pre-registered in process_queue)
        // instead of inserting new. This completes the atomic transaction.
        let placeholder_missing = {
            let mut active = self.active_downloads.lock().await;

            if let Some(handle) = active.get_mut(&task_id) {
                // Update the placeholder with real handles
                handle.join_handle = join_handle;
                handle.progress_handle = progress_handler;
                handle.cancel_tx = cancel_tx;
                handle.task = task_for_handle.clone();
                debug!(
                    "✅ [DOWNLOAD] Updated active_downloads entry for: {}",
                    task_id
                );
                false
            } else {
                // The placeholder was inserted by process_queue, so it is gone
                // only if pause/cancel removed it in the window since — rare,
                // but reachable from the GUI. Dropping a JoinHandle detaches
                // the task, so stop the download that pause/cancel asked for.
                join_handle.abort();
                progress_handler.abort();
                true
            }
        };

        // I-5: the rollback needs the queue lock, so the active_downloads
        // guard above must be released first — taking queue while holding
        // active is the reverse order and deadlocks against every
        // queue-then-active caller (process_queue, pause_task, cancel_task).
        if placeholder_missing {
            error!(
                "❌ [DOWNLOAD] CRITICAL: Task {} not found in active_downloads! Placeholder missing.",
                task_id
            );

            // Rollback: mark the task failed, unless pause/cancel already set
            // the state the user asked for.
            let mut queue = self.queue.lock().await;
            if let Some(task_in_queue) = queue.iter_mut().find(|t| t.id == task_id) {
                if !matches!(
                    task_in_queue.status,
                    TaskStatus::Paused | TaskStatus::Cancelled
                ) {
                    task_in_queue.status =
                        TaskStatus::Failed("Internal error: pre-registration failed".to_string());
                }
            }
            return;
        }

        debug!(
            "✅ [DOWNLOAD] Task spawned and active_downloads updated: {}",
            task_id
        );

        // TaskStarted is logged by `process_queue`, the only caller, BEFORE it
        // gets here — deliberately, so a start that dies on the way in is
        // still recorded as started and rehydrates as Paused rather than
        // Queued (I-6's no-auto-blast rule). Logging it again here appended a
        // second identical event for every single start.
        info!("Started download for task {}", task_id);
    }

    /// Update task status in queue
    async fn update_task_status(&self, task_id: &str, status: TaskStatus) -> Result<()> {
        // First try to update active downloads
        {
            let mut active = self.active_downloads.lock().await;
            if let Some(handle) = active.get_mut(task_id) {
                handle.task.status = status;
                return Ok(());
            }
        }

        // Then try queued tasks
        let mut queue = self.queue.lock().await;
        for task in queue.iter_mut() {
            if task.id == task_id {
                task.status = status;
                return Ok(());
            }
        }

        Err(RustloaderError::TaskNotFound(task_id.to_string()).into())
    }

    /// Update entire task in queue
    async fn update_task_in_queue(&self, task: DownloadTask) {
        // Update queued task if present
        let mut found = false;
        {
            let mut queue = self.queue.lock().await;
            for t in queue.iter_mut() {
                if t.id == task.id {
                    *t = task.clone();
                    found = true;
                    break;
                }
            }
        }

        // If not found in queue, update active snapshot
        if !found {
            let mut active = self.active_downloads.lock().await;
            if let Some(handle) = active.get_mut(&task.id) {
                handle.task = task;
            }
        }
    }

    /// Organize completed file (static version for use in spawned tasks)
    async fn organize_completed_file_static(
        file_organizer: Arc<FileOrganizer>,
        metadata_manager: Arc<MetadataManager>,
        task: &DownloadTask,
        downloaded_file_path: &std::path::Path,
    ) -> Result<PathBuf> {
        debug!("🎯 [ORGANIZE] Starting file organization...");
        debug!("   - Downloaded file: {:?}", downloaded_file_path);
        debug!("   - Video: {}", task.video_info.title);
        debug!("   - Format: {}", task.format.format_id);

        // Check if file exists
        if !downloaded_file_path.exists() {
            error!("❌ [ORGANIZE] Downloaded file not found!");
            return Err(anyhow::anyhow!(
                "Downloaded file not found: {:?}",
                downloaded_file_path
            ));
        }

        // Determine quality string from format
        let quality = Self::determine_quality_string_static(&task.format);
        debug!("   - Detected quality: {}", quality);

        // Determine content type (default to Video for now)
        let content_type = ContentType::Video;

        // Organize the file (move to proper location), inside the folder the
        // user chose for it.
        let final_path = file_organizer
            .rooted_for(downloaded_file_path, &task.id)
            .organize_file(
                downloaded_file_path,
                &task.video_info,
                &quality,
                &content_type,
            )
            .await
            .map_err(|e| {
                error!("❌ [ORGANIZE] Failed to organize file: {}", e);
                anyhow::anyhow!("Failed to organize file: {}", e)
            })?;

        info!("✅ [ORGANIZE] File organized at: {:?}", final_path);

        // Get file size
        let file_size = tokio::fs::metadata(&final_path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);

        // Extract video ID
        let video_id = FileOrganizer::extract_video_id(&task.video_info.url)
            .unwrap_or(&task.video_info.id)
            .to_string();

        // Create and save metadata
        let metadata = VideoMetadata {
            video_id: video_id.clone(),
            title: task.video_info.title.clone(),
            url: task.video_info.url.clone(),
            source_platform: FileOrganizer::detect_source_platform(&task.video_info.url),
            duration: task.video_info.duration.map(|d| d as f64),
            resolution: quality.clone(),
            format: task.format.ext.clone(),
            file_size,
            download_date: chrono::Utc::now(),
            channel: task.video_info.uploader.clone(),
            uploader: task.video_info.uploader.clone(),
            description: task.video_info.description.clone(),
            thumbnail_url: task.video_info.thumbnail.clone(),
            quality_tier: format!("{:?}", FileOrganizer::determine_quality_tier(&quality)),
            content_type: format!("{:?}", content_type),
            tags: Vec::new(),
            favorite: false,
            watch_count: 0,
            last_accessed: chrono::Utc::now(),
        };

        match metadata_manager.save_metadata(&video_id, &metadata).await {
            Ok(_) => {
                eprintln!("💾 [ORGANIZE] Metadata saved successfully");
            }
            Err(e) => {
                eprintln!("⚠️  [ORGANIZE] Failed to save metadata (non-fatal): {}", e);
                // Don't fail the whole operation if metadata save fails
            }
        }

        eprintln!("🎉 [ORGANIZE] Organization complete!");
        Ok(final_path)
    }

    /// Extract quality string from format (static version)
    fn determine_quality_string_static(format: &Format) -> String {
        // Try height first
        if let Some(height) = format.height {
            return format!("{}p", height);
        }

        // Try format_note
        if let Some(ref note) = format.format_note {
            if !note.is_empty() {
                return note.clone();
            }
        }

        // Try resolution string
        if let Some(ref res) = format.resolution {
            if !res.is_empty() && res != "audio only" {
                return res.clone();
            }
        }

        // Try abr for audio
        if let Some(abr) = format.abr {
            return format!("{}kbps", abr as u32);
        }

        // Fallback
        "unknown".to_string()
    }
}

impl DownloadTask {
    /// Create a new download task
    pub fn new(video_info: VideoInfo, format: Format, output_path: PathBuf) -> Self {
        let id = uuid::Uuid::new_v4().to_string();

        Self {
            id,
            video_info,
            output_path,
            format,
            status: TaskStatus::Queued,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        }
    }

    /// A task that downloads the files `spec` selects of the torrent
    /// `preview` describes, for the folder `save_to`. Like every download it
    /// is written in its own `<library>/Temp/<task id>/` (I-13); its files
    /// are moved to `<library>/Torrents` when they are complete.
    pub fn for_torrent(preview: &TorrentPreview, spec: TorrentSpec, save_to: &Path) -> Self {
        let link = spec
            .magnet
            .clone()
            .unwrap_or_else(|| format!("magnet:?xt=urn:btih:{}", preview.info_hash));
        let bytes = match &spec.selected {
            Some(selected) => preview.selected_bytes(&selected.iter().copied().collect()),
            None => preview.total_bytes,
        };
        let mut task = Self::new(
            VideoInfo {
                id: preview.info_hash.clone(),
                title: preview.name.clone(),
                url: link.clone(),
                filesize: Some(bytes),
                extractor: Some("torrent".to_string()),
                ..Default::default()
            },
            Format {
                format_id: "torrent".to_string(),
                url: link,
                filesize: Some(bytes),
                ..Default::default()
            },
            PathBuf::new(),
        );
        let chosen = save_to.join(FileOrganizer::sanitize_filename(&preview.name));
        task.output_path = crate::utils::staged_output_path(&chosen, &task.id).unwrap_or(chosen);
        task.torrent = Some(spec);
        task
    }

    /// The info-hash of the torrent whose kept file list this task needs
    /// after a restart: one still to finish, or a finished one that is
    /// shared.
    pub fn kept_torrent(&self) -> Option<&str> {
        let spec = self.torrent.as_ref()?;
        let shared = self.status == TaskStatus::Completed && spec.seeding;
        (shared || self.unfinished_torrent().is_some()).then_some(spec.info_hash.as_str())
    }

    /// The info-hash of the torrent this task still has to finish: its data
    /// in the task's temporary folder is the task's. `None` once it has
    /// finished or was cancelled, and for every other download.
    pub fn unfinished_torrent(&self) -> Option<&str> {
        let unfinished = matches!(
            self.status,
            TaskStatus::Queued
                | TaskStatus::Downloading
                | TaskStatus::Paused
                | TaskStatus::Failed(_)
        );
        self.torrent
            .as_ref()
            .filter(|_| unfinished)
            .map(|spec| spec.info_hash.as_str())
    }
}

/// Whether `name` is one of the in-flight files of a download whose output
/// stem is `stem`: yt-dlp's `<stem>.<ext>.part`, `.ytdl`, `.part-FragN`,
/// format downloads `<stem>.f<id>.<ext>` and ffmpeg's `<stem>.temp.<ext>`;
/// the native engine's `<stem>.<ext>.part<N>`, `.merging` and
/// `.rustloader-resume`. The finished output, `<stem>.<ext>`, never
/// matches; a differently named file only when it looks like one of these
/// (`<stem>.f….<ext>`, `<stem>.temp.<ext>`).
fn is_in_flight_file(name: &str, stem: &str) -> bool {
    let Some(rest) = name.strip_prefix(stem).and_then(|r| r.strip_prefix('.')) else {
        return false;
    };
    let numbered_part = rest
        .rsplit_once(".part")
        .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    [".part", ".ytdl", ".merging", ".rustloader-resume"]
        .iter()
        .any(|suffix| rest.ends_with(suffix))
        || rest.contains(".part-Frag")
        || numbered_part
        || rest.starts_with("temp.")
        || rest
            .strip_prefix('f')
            .is_some_and(|format| format.contains('.'))
}

#[cfg(test)]
mod event_log_tests {
    use super::*;
    use crate::downloader::DownloadConfig;
    use crate::utils::OrganizationSettings;

    async fn make_manager(base_dir: &Path) -> (QueueManager, Arc<EventLog>) {
        let event_log = Arc::new(EventLog::new(base_dir).await.expect("event log"));
        let engine = DownloadEngine::new(DownloadConfig {
            segments: 1,
            ..Default::default()
        });
        let organizer = FileOrganizer {
            base_dir: base_dir.join("library"),
            settings: OrganizationSettings::default(),
        };
        let metadata = MetadataManager::new(base_dir);
        (
            QueueManager::new(1, engine, organizer, metadata, Arc::clone(&event_log)),
            event_log,
        )
    }

    fn probe_task(id: &str, output_path: PathBuf) -> DownloadTask {
        DownloadTask {
            id: id.to_string(),
            video_info: VideoInfo {
                title: "probe".to_string(),
                url: "https://example.com/page".to_string(),
                ..Default::default()
            },
            // Port 1 on loopback refuses instantly: the engine this spawns
            // must not need the network to finish.
            format: Format {
                url: "http://127.0.0.1:1/never.mp4".to_string(),
                ..Default::default()
            },
            output_path,
            status: TaskStatus::Queued,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        }
    }

    /// UI-02: limits changed in the GUI apply to the next download without a
    /// restart (the queue used to read them only at launch).
    #[tokio::test]
    async fn new_limits_apply_to_downloads_that_start_later() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (manager, _log) = make_manager(tmp.path()).await;
        let task = probe_task("t", tmp.path().join("out.mp4"));
        assert_eq!(manager.engine_for(&task).await.segments(), 1);

        manager.set_limits(3, 12).await;

        assert_eq!(manager.max_concurrent.load(Ordering::SeqCst), 3);
        assert_eq!(manager.engine_for(&task).await.segments(), 12);
        let insecure = DownloadTask {
            insecure_tls: true,
            torrent: None,
            ..task.clone()
        };
        assert_eq!(manager.engine_for(&insecure).await.segments(), 12);

        // A paused download with parts on disk keeps its plan, or resuming
        // it would throw the parts away.
        let paused = probe_task("p", tmp.path().join("paused.mp4"));
        crate::downloader::resume_guard::write_sidecar(
            &crate::downloader::resume_guard::sidecar_path(&paused.output_path),
            &crate::downloader::resume_guard::ResumeIdentity::new(&paused.format.url, 1 << 30, 4),
        )
        .await
        .expect("sidecar");
        assert_eq!(manager.engine_for(&paused).await.segments(), 4);

        // A planted sidecar can't pick the plan: another URL's is ignored,
        // and an absurd count is clamped.
        let planted = |url: &str, count| {
            crate::downloader::resume_guard::ResumeIdentity::new(url, 1 << 40, count)
        };
        let sidecar = crate::downloader::resume_guard::sidecar_path(&paused.output_path);
        crate::downloader::resume_guard::write_sidecar(&sidecar, &planted("http://other/", 7))
            .await
            .expect("sidecar");
        assert_eq!(manager.engine_for(&paused).await.segments(), 12);
        crate::downloader::resume_guard::write_sidecar(
            &sidecar,
            &planted(&paused.format.url, 1_000_000),
        )
        .await
        .expect("sidecar");
        assert_eq!(manager.engine_for(&paused).await.segments(), MAX_SEGMENTS);
        manager.set_limits(3, 1_000_000).await;
        assert_eq!(manager.engine_for(&task).await.segments(), MAX_SEGMENTS);
        manager.set_limits(3, 12).await;

        manager.set_limits(0, 0).await;
        assert_eq!(
            manager.max_concurrent.load(Ordering::SeqCst),
            1,
            "never below one"
        );
    }

    /// The regression: `process_queue` logged TaskStarted and then
    /// `start_download` — its only caller — logged an identical one, so the
    /// append-only log grew at twice the real rate and stopped being
    /// one-event-per-transition.
    #[tokio::test]
    async fn starting_a_task_appends_exactly_one_task_started() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (manager, event_log) = make_manager(tmp.path()).await;

        manager
            .add_task(probe_task("once", tmp.path().join("out.mp4")))
            .await
            .expect("add task");
        manager.process_queue().await;

        let events = event_log.read_events().await.expect("read events");
        let started = events
            .iter()
            .filter(|event| {
                matches!(event, QueueEvent::TaskStarted { task_id, .. } if task_id == "once")
            })
            .count();

        assert_eq!(started, 1, "one start must append one TaskStarted");
    }

    /// I-6: a TaskStarted whose id was never introduced by a TaskAdded is
    /// dropped by `rehydrate`, so the task returns as plain Queued and the
    /// next launch auto-starts it. TaskAdded must therefore be durable before
    /// the scheduler can ever see the task.
    #[tokio::test]
    async fn task_added_is_logged_before_task_started() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (manager, event_log) = make_manager(tmp.path()).await;

        manager
            .add_task(probe_task("ordered", tmp.path().join("out.mp4")))
            .await
            .expect("add task");
        manager.process_queue().await;

        let events = event_log.read_events().await.expect("read events");
        let position = |find: fn(&QueueEvent) -> bool| events.iter().position(find);

        let added = position(
            |e| matches!(e, QueueEvent::TaskAdded { task_id, .. } if task_id == "ordered"),
        )
        .expect("TaskAdded must be logged");
        let started = position(
            |e| matches!(e, QueueEvent::TaskStarted { task_id, .. } if task_id == "ordered"),
        )
        .expect("TaskStarted must be logged");

        assert!(
            added < started,
            "TaskAdded (at {added}) must precede TaskStarted (at {started})"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::DownloadConfig;
    use crate::utils::OrganizationSettings;

    async fn make_manager(base_dir: &Path) -> Arc<QueueManager> {
        let event_log = Arc::new(EventLog::new(base_dir).await.expect("event log"));
        let engine = DownloadEngine::new(DownloadConfig {
            segments: 1,
            ..Default::default()
        });
        let organizer = FileOrganizer {
            base_dir: base_dir.join("library"),
            settings: OrganizationSettings::default(),
        };
        let metadata = MetadataManager::new(base_dir);
        Arc::new(QueueManager::new(1, engine, organizer, metadata, event_log))
    }

    fn probe_task(id: &str, output_path: PathBuf) -> DownloadTask {
        DownloadTask {
            id: id.to_string(),
            video_info: VideoInfo {
                title: "deadlock probe".to_string(),
                ..Default::default()
            },
            // Port 1 on loopback refuses instantly: the engine task this
            // spawns must not depend on the network to fail.
            format: Format {
                url: "http://127.0.0.1:1/never.mp4".to_string(),
                ..Default::default()
            },
            output_path,
            status: TaskStatus::Queued,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        }
    }

    /// `start_download`'s rollback runs when the placeholder `process_queue`
    /// pre-registered is gone — i.e. pause/cancel removed it in the window
    /// since. It used to take the queue lock while still holding
    /// `active_downloads`, the reverse of I-5, which deadlocks against every
    /// queue-then-active caller. Both tasks hang forever on a regression, so
    /// the timeout is the assertion.
    #[tokio::test]
    async fn rollback_does_not_deadlock_against_a_queue_then_active_caller() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let manager = make_manager(tmp.path()).await;
        let task = probe_task("deadlock-probe", tmp.path().join("never.mp4"));

        // Deliberately NO placeholder in active_downloads, so start_download
        // takes the rollback path.
        manager.queue.lock().await.push_back(task.clone());

        let counterpart = tokio::spawn({
            let manager = Arc::clone(&manager);
            async move {
                let queue = manager.queue.lock().await;
                // Hold the queue lock until the rollback is observably holding
                // active_downloads — that interleaving is what deadlocks.
                for _ in 0..100 {
                    if manager.active_downloads.try_lock().is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let _active = manager.active_downloads.lock().await;
                drop(queue);
            }
        });

        let rollback = tokio::spawn({
            let manager = Arc::clone(&manager);
            async move { manager.start_download(task).await }
        });

        let finished = tokio::time::timeout(Duration::from_secs(20), async {
            let _ = rollback.await;
            let _ = counterpart.await;
        })
        .await;

        assert!(
            finished.is_ok(),
            "start_download's rollback deadlocked against a queue-then-active caller"
        );

        // The rollback writes `Failed`, but dropping its `cancel_tx` makes the
        // already-spawned download task take its cancel branch and overwrite
        // that with `Cancelled` — pre-existing, tracked separately. Either way
        // the task must not be left mid-flight.
        let queue = manager.queue.lock().await;
        let status = queue
            .iter()
            .find(|t| t.id == "deadlock-probe")
            .map(|t| t.status.clone());
        assert!(
            matches!(
                status,
                Some(TaskStatus::Failed(_)) | Some(TaskStatus::Cancelled)
            ),
            "rollback must leave the task in a terminal state, got {status:?}"
        );
    }
}

#[cfg(test)]
mod phantom_entry_tests {
    use super::*;
    use crate::downloader::DownloadConfig;
    use crate::utils::OrganizationSettings;

    async fn make_manager(base_dir: &Path) -> Arc<QueueManager> {
        let event_log = Arc::new(EventLog::new(base_dir).await.expect("event log"));
        let engine = DownloadEngine::new(DownloadConfig {
            segments: 1,
            ..Default::default()
        });
        let organizer = FileOrganizer {
            base_dir: base_dir.join("library"),
            settings: OrganizationSettings::default(),
        };
        let metadata = MetadataManager::new(base_dir);
        Arc::new(QueueManager::new(1, engine, organizer, metadata, event_log))
    }

    fn task(id: &str, output_path: PathBuf) -> DownloadTask {
        DownloadTask {
            id: id.to_string(),
            video_info: VideoInfo {
                title: "probe".to_string(),
                ..Default::default()
            },
            format: Format::default(),
            output_path,
            status: TaskStatus::Downloading,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        }
    }

    /// The progress handler's "no active entry yet (race)" branch inserted a
    /// placeholder holding dummy tasks and a stale Downloading snapshot.
    /// Nothing could ever remove it — `clear_completed` retains on Completed —
    /// so it leaked for the process lifetime and kept `start()`'s has_work
    /// permanently true. It is reached on an ordinary completion race and on
    /// every cancel/remove, not just at startup.
    #[tokio::test]
    async fn a_late_progress_event_does_not_resurrect_a_finished_task() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let manager = make_manager(tmp.path()).await;
        let finished = task("gone", tmp.path().join("out.mp4"));

        manager.queue.lock().await.push_back(finished.clone());

        let (progress_tx, progress_rx) = mpsc::channel::<DownloadProgress>(8);
        let handler = manager.spawn_progress_handler("gone".to_string(), progress_rx);

        // The engine emits one last update after the task left active_downloads.
        progress_tx
            .send(DownloadProgress::new(1_000, 1))
            .await
            .expect("send progress");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        assert!(
            manager.active_downloads.lock().await.is_empty(),
            "a late progress event must not put a finished task back into active_downloads"
        );

        // The queue — what the monitor actually reads — still got the update.
        let queue = manager.queue.lock().await;
        assert!(
            queue
                .iter()
                .find(|t| t.id == "gone")
                .expect("task still queued")
                .progress
                .is_some(),
            "the progress itself must still reach the queue"
        );
        drop(queue);
        handler.abort();
    }
}

#[cfg(test)]
mod remove_task_tests {
    use super::*;
    use crate::downloader::DownloadConfig;
    use crate::utils::OrganizationSettings;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn make_manager(base_dir: &Path) -> QueueManager {
        let event_log = Arc::new(EventLog::new(base_dir).await.expect("event log"));
        let engine = DownloadEngine::new(DownloadConfig {
            segments: 1,
            ..Default::default()
        });
        let organizer = FileOrganizer {
            base_dir: base_dir.join("library"),
            settings: OrganizationSettings::default(),
        };
        let metadata = MetadataManager::new(base_dir);
        QueueManager::new(1, engine, organizer, metadata, event_log)
    }

    fn task(id: &str, output_path: PathBuf) -> DownloadTask {
        DownloadTask {
            id: id.to_string(),
            video_info: VideoInfo {
                title: "t".to_string(),
                ..Default::default()
            },
            format: Format::default(),
            output_path,
            status: TaskStatus::Downloading,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        }
    }

    /// A handle whose two tasks tick a counter forever, standing in for the
    /// real download and progress-handler tasks: if they are still ticking
    /// after the removal, they were never aborted.
    fn ticking(counter: Arc<AtomicUsize>) -> JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }

    /// `remove_task` used to drop the handle without aborting anything, unlike
    /// its `cancel_task` sibling. The download only stopped as a side effect of
    /// `cancel_tx` dropping, while the progress handler kept running — and its
    /// placeholder-insert branch then resurrected a permanent phantom entry.
    #[tokio::test]
    async fn remove_stops_the_download_and_progress_tasks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let manager = make_manager(tmp.path()).await;
        let removed = task("remove-me", tmp.path().join("video.mp4"));

        manager.queue.lock().await.push_back(removed.clone());

        let download_ticks = Arc::new(AtomicUsize::new(0));
        let progress_ticks = Arc::new(AtomicUsize::new(0));
        let (cancel_tx, _cancel_rx) = mpsc::channel::<()>(1);
        manager.active_downloads.lock().await.insert(
            "remove-me".to_string(),
            DownloadHandle {
                task_id: "remove-me".to_string(),
                join_handle: ticking(Arc::clone(&download_ticks)),
                progress_handle: ticking(Arc::clone(&progress_ticks)),
                cancel_tx,
                task: removed,
            },
        );

        // Let both tasks actually get going, so a later freeze means "aborted"
        // rather than "never started".
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            download_ticks.load(Ordering::SeqCst) > 0 && progress_ticks.load(Ordering::SeqCst) > 0,
            "both stand-in tasks must be running before the removal"
        );

        manager.remove_task("remove-me").await.expect("remove task");

        tokio::time::sleep(Duration::from_millis(50)).await;
        let download_at_removal = download_ticks.load(Ordering::SeqCst);
        let progress_at_removal = progress_ticks.load(Ordering::SeqCst);

        tokio::time::sleep(Duration::from_millis(250)).await;

        assert_eq!(
            download_ticks.load(Ordering::SeqCst),
            download_at_removal,
            "removing a task must stop its download"
        );
        assert_eq!(
            progress_ticks.load(Ordering::SeqCst),
            progress_at_removal,
            "removing a task must stop its progress handler, or it re-inserts a phantom entry"
        );
        assert!(
            manager.active_downloads.lock().await.is_empty(),
            "the removed task must leave no active entry behind"
        );
    }
}

#[cfg(test)]
mod organize_tests {
    use super::*;
    use crate::utils::OrganizationSettings;

    /// UI-03: a completed download is organized inside the folder it was saved
    /// to (the user's Download Location), not the organizer's startup folder.
    #[tokio::test]
    async fn a_completed_download_is_organized_in_its_own_folder() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let startup_root = FileOrganizer {
            base_dir: tmp.path().join("startup-root"),
            settings: OrganizationSettings::default(),
        };
        let chosen = tmp.path().join("Media");
        tokio::fs::create_dir(&chosen).await.expect("mkdir");
        let saved = chosen.join("clip.mp4");
        tokio::fs::write(&saved, b"media").await.expect("write");
        let task = DownloadTask {
            id: "t".to_string(),
            video_info: VideoInfo {
                title: "clip".to_string(),
                url: "https://example.com/v".to_string(),
                ..Default::default()
            },
            format: Format::default(),
            output_path: saved.clone(),
            status: TaskStatus::Downloading,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        };

        let organized = QueueManager::organize_completed_file_static(
            Arc::new(startup_root),
            Arc::new(MetadataManager::new(tmp.path())),
            &task,
            &saved,
        )
        .await
        .expect("organize");

        assert!(
            organized.starts_with(chosen.join("Rustloader")),
            "{organized:?}"
        );
        assert!(!tmp.path().join("startup-root").exists());
    }
}

#[cfg(test)]
mod in_flight_name_tests {
    use super::is_in_flight_file;

    /// The cleanup deletes yt-dlp's and the native engine's in-flight files
    /// and never the finished output, `<stem>.<ext>`.
    #[test]
    fn only_in_flight_files_are_recognized() {
        for name in [
            "clip.mp4.part",
            "clip.mp4.ytdl",
            "clip.mp4.part-Frag12",
            "clip.mp4.part-Frag12.part",
            "clip.f137.mp4",
            "clip.fhls-720p.mp4.part",
            "clip.f1.m4a.ytdl",
            "clip.temp.mp4",
            "clip.mp4.part0",
            "clip.mp4.part15",
            "clip.mp4.merging",
            "clip.mp4.rustloader-resume",
        ] {
            assert!(is_in_flight_file(name, "clip"), "{name}");
        }
        for name in [
            "clip.mp4",
            "clip.flac",
            "clip.webm",
            "clip.tar.gz",
            "clip.mp4.evil",
            "clipper.mp4.part",
            "other.mp4.part",
            "clip",
        ] {
            assert!(!is_in_flight_file(name, "clip"), "{name}");
        }
        assert!(is_in_flight_file("a.b.mp4.part", "a.b"));
        assert!(!is_in_flight_file("a.b.mp4", "a.b"));
    }
}

/// The directory contract, end to end through the queue: a download is
/// written in `<library>/Temp/<task id>/`, lands in the library's `Videos`
/// tree when finished, and never puts an unfinished file in the folder the
/// user chose.
#[cfg(all(test, unix))]
mod staging_tests {
    use super::*;
    use crate::downloader::DownloadConfig;
    use crate::utils::{staged_output_path, OrganizationSettings};

    /// A stand-in for yt-dlp that writes what the real one writes, where the
    /// real one writes it — beside its `-o` (`<folder>/<stem>.%(ext)s`): the
    /// `.part`, `.ytdl` and a fragment, then two format files merged through
    /// an ffmpeg-style `.temp` file. While its partial files exist it records
    /// the `-o` it got and what `chosen` and its own folder hold, and notes a
    /// `.part` it continued from. The page URL steers it: `hold` waits to be
    /// killed (a resumed run finishes), `fail` exits with yt-dlp's error
    /// line (`failonce` only on a first run, so a Retry finishes), `pair`
    /// waits until two downloads are in flight at once and then until the
    /// other has seen that too (one that went on at once took its `.part`
    /// away before the other looked again), `ffmpeg` leaves a
    /// child (its pid in `logs/ffmpeg.<task id>`) re-creating the `.temp`
    /// file as fast as it can for as long as `logs` exists.
    fn stub_ytdlp(dir: &Path, chosen: &Path, logs: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(logs).expect("logs");
        let script = format!(
            r#"#!/bin/sh
for a; do [ "$prev" = "-o" ] && out=$a; prev=$a; last=$a; done
base=${{out%'.%(ext)s'}}
temp=$(dirname "$(dirname "$out")")
logs='{logs}'
printf '%s\n' "$out" >> "$logs/args"
resumed=
if [ -e "$base.mp4.part" ]; then printf '%s\n' "$out" >> "$logs/resumed"; resumed=1; fi
printf 'part' >> "$base.mp4.part"
printf '{{}}' > "$base.mp4.ytdl"
printf 'frag' > "$base.mp4.part-Frag1.part"
case $last in *pair*)
  i=0
  while [ $(( $(ls "$temp"/*/*.mp4.part 2>/dev/null | wc -l) )) -lt 2 ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done
  ls "$temp" > "$logs/temp-during.$$"
  : > "$logs/pair.$$"
  while [ $(( $(ls "$logs"/pair.* 2>/dev/null | wc -l) )) -lt 2 ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done ;;
esac
ls -A '{chosen}' > "$logs/chosen-during.$$"
ls -A "$(dirname "$out")" > "$logs/task-during.$$"
case $last in *ffmpeg*)
  ( i=0; while [ -d "$logs" ] && [ $i -lt 2000000 ]; do : >> "$base.temp.mp4"; i=$((i+1)); done ) >/dev/null 2>&1 &
  printf '%s' $! > "$logs/ffmpeg.$(basename "$(dirname "$out")")"
  wait ;;
esac
case $last in *hold*)
  i=0
  while [ -z "$resumed" ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done ;;
esac
case $last in
  *failonce*) [ -z "$resumed" ] && {{ echo "ERROR: [generic] stub: HTTP Error 500: Internal Server Error" >&2; exit 1; }} ;;
  *fail*) echo "ERROR: [generic] stub: HTTP Error 500: Internal Server Error" >&2; exit 1 ;;
esac
rm -f "$base.mp4.part-Frag1.part"
printf '%s' "$out" > "$base.f1.mp4"
printf 'audio' > "$base.f2.m4a"
cat "$base.f1.mp4" > "$base.temp.mp4"
mv "$base.temp.mp4" "$base.mp4"
rm -f "$base.f1.mp4" "$base.f2.m4a" "$base.mp4.part" "$base.mp4.ytdl"
"#,
            logs = logs.display(),
            chosen = chosen.display(),
        );
        let stub = dir.join("yt-dlp-stub");
        std::fs::write(&stub, script).expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        stub
    }

    async fn manager(
        state: &Path,
        stub: &Path,
        concurrent: usize,
        protected: Option<&Path>,
    ) -> Arc<QueueManager> {
        std::fs::create_dir_all(state).expect("state");
        let event_log = Arc::new(EventLog::new(state).await.expect("event log"));
        let mut engine = DownloadEngine::new(DownloadConfig {
            segments: 1,
            ..Default::default()
        })
        .with_ytdlp_program(stub.to_str().expect("utf-8 path"));
        if let Some(dir) = protected {
            engine = engine.with_protected_dir(dir);
        }
        // Never used: a staged download is organized into its own library.
        let organizer = FileOrganizer {
            base_dir: state.join("not-used"),
            settings: OrganizationSettings::default(),
        };
        Arc::new(QueueManager::new(
            concurrent,
            engine,
            organizer,
            MetadataManager::new(state),
            event_log,
        ))
    }

    async fn manager_at(state: &Path, stub: &Path) -> Arc<QueueManager> {
        manager(state, stub, 1, None).await
    }

    /// A task as the backend queues it: saving `clip.mp4` to `chosen`,
    /// staged in `chosen/Rustloader/Temp/<id>/`. The direct URL refuses at
    /// once, so the engine takes the yt-dlp path with the page URL.
    fn staged_task(id: &str, chosen: &Path, page: &str, direct: &str) -> DownloadTask {
        DownloadTask {
            id: id.to_string(),
            video_info: VideoInfo {
                title: "clip".to_string(),
                url: page.to_string(),
                ..Default::default()
            },
            format: Format {
                url: direct.to_string(),
                ..Default::default()
            },
            output_path: staged_output_path(&chosen.join("clip.mp4"), id).expect("staged"),
            status: TaskStatus::Queued,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        }
    }

    const REFUSED: &str = "http://127.0.0.1:1/never.mp4";

    fn task_dir(chosen: &Path, id: &str) -> PathBuf {
        chosen.join("Rustloader").join("Temp").join(id)
    }

    fn finished(status: &TaskStatus) -> bool {
        matches!(
            status,
            TaskStatus::Completed | TaskStatus::Failed(_) | TaskStatus::Cancelled
        )
    }

    async fn wait_for(manager: &QueueManager, id: &str) -> DownloadTask {
        for _ in 0..400 {
            if let Some(task) = manager
                .get_all_tasks()
                .await
                .into_iter()
                .find(|t| t.id == id)
            {
                if finished(&task.status) {
                    return task;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("task {id} never finished");
    }

    async fn wait_until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..400 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Every record the stub wrote under `prefix`, one per run.
    fn records(logs: &Path, prefix: &str) -> Vec<String> {
        names(logs)
            .into_iter()
            .filter(|name| name.starts_with(prefix))
            .map(|name| std::fs::read_to_string(logs.join(name)).expect("read record"))
            .collect()
    }

    fn template(chosen: &Path, id: &str) -> String {
        task_dir(chosen, id)
            .join("clip.%(ext)s")
            .to_string_lossy()
            .into_owned()
    }

    /// Requirements 1–4, 6 and 8: yt-dlp is pointed into the task's folder,
    /// its partial files, fragments and merge intermediates stay there, the
    /// chosen folder holds only the library meanwhile, and the finished file
    /// is in `Videos` with the temporary folder gone.
    #[tokio::test]
    async fn a_download_is_written_in_temp_and_lands_in_videos() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let state = tmp.path().join("state");
        let manager = manager(&state, &stub, 1, None).await;

        manager
            .add_task(staged_task(
                "task-1",
                &chosen,
                "https://example.com/clip",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-1").await;

        assert_eq!(done.status, TaskStatus::Completed);
        // Marked as downloaded, as a browser's downloads are.
        #[cfg(target_os = "macos")]
        {
            let mark = std::process::Command::new("/usr/bin/xattr")
                .args(["-p", "com.apple.quarantine"])
                .arg(&done.output_path)
                .output()
                .expect("xattr");
            let mark = String::from_utf8_lossy(&mark.stdout);
            assert!(
                mark.starts_with("0081;") && mark.trim_end().ends_with(";Rustloader;"),
                "{mark:?}"
            );
        }
        assert_eq!(
            records(&logs, "args"),
            [format!("{}\n", template(&chosen, "task-1"))]
        );
        let during = records(&logs, "task-during").concat();
        for partial in ["clip.mp4.part", "clip.mp4.ytdl", "clip.mp4.part-Frag1.part"] {
            assert!(
                during.contains(partial),
                "{partial} not in the task folder: {during}"
            );
        }
        assert_eq!(records(&logs, "chosen-during"), ["Rustloader\n"]);

        assert!(
            done.output_path
                .starts_with(chosen.join("Rustloader").join("Videos")),
            "{:?}",
            done.output_path
        );
        assert_eq!(
            std::fs::read_to_string(&done.output_path).expect("finished file"),
            template(&chosen, "task-1")
        );
        assert!(!task_dir(&chosen, "task-1").exists());
        assert!(names(&chosen.join("Rustloader").join("Temp")).is_empty());
        assert_eq!(names(&chosen), ["Rustloader"]);
        assert!(!state.join("not-used").exists());
    }

    /// Requirement 5: pause keeps the partial files; after a restart the
    /// queue comes back from the event log with the same staged path, and
    /// the resumed download continues from its own `.part`.
    #[tokio::test]
    async fn a_paused_download_resumes_from_its_temp_folder_after_a_restart() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let state = tmp.path().join("state");
        let staged = task_dir(&chosen, "task-r");

        let first = manager(&state, &stub, 1, None).await;
        first
            .add_task(staged_task(
                "task-r",
                &chosen,
                "https://example.com/clip-hold",
                REFUSED,
            ))
            .await
            .expect("add");
        first.process_queue().await;
        wait_until("the partial files", || {
            !records(&logs, "task-during").is_empty()
        })
        .await;
        first.pause_task("task-r").await.expect("pause");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            staged.join("clip.mp4.part").exists(),
            "{:?}",
            names(&staged)
        );
        assert!(
            staged.join("clip.mp4.ytdl").exists(),
            "{:?}",
            names(&staged)
        );
        drop(first);

        let second = manager(&state, &stub, 1, None).await;
        second.rehydrate().await.expect("rehydrate");
        let restored = second
            .get_all_tasks()
            .await
            .into_iter()
            .find(|t| t.id == "task-r")
            .expect("restored");
        assert_eq!(restored.status, TaskStatus::Paused);
        assert_eq!(restored.output_path, staged.join("clip.mp4"));

        second.resume_task("task-r").await.expect("resume");
        let done = wait_for(&second, "task-r").await;
        assert_eq!(done.status, TaskStatus::Completed);
        assert_eq!(
            records(&logs, "resumed"),
            [format!("{}\n", template(&chosen, "task-r"))]
        );
        assert!(done
            .output_path
            .starts_with(chosen.join("Rustloader").join("Videos")));
        assert!(!staged.exists());
        assert_eq!(names(&chosen), ["Rustloader"]);
    }

    /// Requirements 9 and 10: two downloads of one title at once each work
    /// in their own folder, and finish as two files, neither overwritten.
    #[tokio::test]
    async fn two_downloads_with_one_name_never_share_files() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 2, None).await;

        for id in ["task-a", "task-b"] {
            manager
                .add_task(staged_task(
                    id,
                    &chosen,
                    "https://example.com/clip-pair",
                    REFUSED,
                ))
                .await
                .expect("add");
        }
        manager.process_queue().await;
        let a = wait_for(&manager, "task-a").await;
        let b = wait_for(&manager, "task-b").await;

        assert!(
            records(&logs, "temp-during")
                .iter()
                .any(|seen| seen.contains("task-a") && seen.contains("task-b")),
            "the two downloads never ran at the same time"
        );
        assert_eq!(
            (&a.status, &b.status),
            (&TaskStatus::Completed, &TaskStatus::Completed)
        );
        assert_ne!(a.output_path, b.output_path);
        for (task, id) in [(&a, "task-a"), (&b, "task-b")] {
            assert_eq!(
                std::fs::read_to_string(&task.output_path).expect("finished file"),
                template(&chosen, id),
                "{id} holds another download's bytes"
            );
            assert!(!task_dir(&chosen, id).exists());
        }
        assert_eq!(names(&chosen), ["Rustloader"]);
    }

    /// Requirements 12 and 14: a failure keeps its partial files, and Retry
    /// continues from them; Cancel and Remove delete the task's own folder
    /// and nothing else — not a same-named file in the chosen folder, not
    /// another task's folder, and not what a symlink in the task's folder
    /// points at.
    #[tokio::test]
    async fn cancel_and_remove_clear_only_the_tasks_folder_and_a_failure_keeps_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        std::fs::write(chosen.join("notes.txt"), "mine").expect("notes");
        std::fs::write(chosen.join("clip.mp4.part"), "older download").expect("legacy");
        let other = task_dir(&chosen, "other-task");
        std::fs::create_dir_all(&other).expect("other");
        std::fs::write(other.join("clip.mp4.part"), "other").expect("other part");
        let outside = tmp.path().join("outside.txt");
        std::fs::write(&outside, "keep").expect("outside");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 3, None).await;

        for (id, page) in [
            ("task-r", "https://example.com/clip-failonce"),
            ("task-x", "https://example.com/clip-fail"),
            ("task-c", "https://example.com/clip-hold"),
        ] {
            manager
                .add_task(staged_task(id, &chosen, page, REFUSED))
                .await
                .expect("add");
        }
        manager.process_queue().await;

        for id in ["task-r", "task-x"] {
            let failed = wait_for(&manager, id).await;
            assert!(
                matches!(failed.status, TaskStatus::Failed(_)),
                "{id}: {:?}",
                failed.status
            );
            let kept = task_dir(&chosen, id);
            assert!(
                kept.join("clip.mp4.part").exists(),
                "{id}: {:?}",
                names(&kept)
            );
            assert!(
                kept.join("clip.mp4.ytdl").exists(),
                "{id}: {:?}",
                names(&kept)
            );
        }

        // Retry continues from the kept `.part` and finishes.
        manager.resume_task("task-r").await.expect("retry");
        let retried = wait_for(&manager, "task-r").await;
        assert_eq!(retried.status, TaskStatus::Completed);
        assert_eq!(
            records(&logs, "resumed"),
            [format!("{}\n", template(&chosen, "task-r"))]
        );
        assert!(!task_dir(&chosen, "task-r").exists());

        let cancelled = task_dir(&chosen, "task-c");
        wait_until("task-c's partial files", || {
            cancelled.join("clip.mp4.ytdl").exists()
        })
        .await;
        std::os::unix::fs::symlink(&outside, cancelled.join("clip.mp4.part-Frag9.part"))
            .expect("symlink");
        manager.cancel_task("task-c").await.expect("cancel");
        assert!(!cancelled.exists(), "{:?}", names(&cancelled));
        assert_eq!(std::fs::read_to_string(&outside).expect("outside"), "keep");

        // Remove discards a failed download's partial files.
        manager.remove_task("task-x").await.expect("remove");
        assert!(!task_dir(&chosen, "task-x").exists());

        assert_eq!(names(&chosen), ["Rustloader", "clip.mp4.part", "notes.txt"]);
        assert_eq!(
            names(&chosen.join("Rustloader").join("Temp")),
            ["other-task"]
        );
        assert_eq!(names(&other), ["clip.mp4.part"]);
    }

    /// Cancel, Remove and Pause stop the ffmpeg a download's yt-dlp started,
    /// not only yt-dlp, and return once it has exited: nothing re-creates a
    /// file in a cancelled or removed task's folder, and the folder goes.
    #[tokio::test]
    async fn stopping_a_download_stops_the_ffmpeg_its_ytdlp_started() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 3, None).await;
        let ids = ["task-c", "task-x", "task-p"];
        for id in ids {
            manager
                .add_task(staged_task(
                    id,
                    &chosen,
                    "https://example.com/clip-ffmpeg",
                    REFUSED,
                ))
                .await
                .expect("add");
        }
        manager.process_queue().await;
        let pid = |id: &str| -> Option<libc::pid_t> {
            std::fs::read_to_string(logs.join(format!("ffmpeg.{id}")))
                .ok()?
                .parse()
                .ok()
        };
        wait_until("three ffmpegs writing", || {
            ids.iter()
                .all(|id| pid(id).is_some() && task_dir(&chosen, id).join("clip.temp.mp4").exists())
        })
        .await;
        let alive = |id: &str| unsafe { libc::kill(pid(id).expect("pid"), 0) } == 0;

        manager.cancel_task("task-c").await.expect("cancel");
        manager.remove_task("task-x").await.expect("remove");
        for id in ["task-c", "task-x"] {
            let dir = task_dir(&chosen, id);
            assert!(!dir.exists(), "{id} kept its folder: {:?}", names(&dir));
            // Killed by now; a killed process is listed until it is reaped.
            wait_until("its ffmpeg to be gone", || !alive(id)).await;
        }

        // Pause stops it too; its files stay.
        manager.pause_task("task-p").await.expect("pause");
        wait_until("task-p's ffmpeg to exit", || !alive("task-p")).await;
        let paused = task_dir(&chosen, "task-p");
        assert!(
            paused.join("clip.mp4.part").exists(),
            "{:?}",
            names(&paused)
        );
    }

    /// R-2 and R-3 on the kind of runtime the app runs (several worker
    /// threads): Pause, a Resume right after it, then Cancel, on a download
    /// whose yt-dlp started an ffmpeg. Each stop returns with its process
    /// group gone, the resumed run starts its own, and none is left running.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_resume_right_after_pause_never_runs_beside_the_old_process_tree() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        manager
            .add_task(staged_task(
                "task-r",
                &chosen,
                "https://example.com/clip-ffmpeg",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let pid = || -> Option<libc::pid_t> {
            std::fs::read_to_string(logs.join("ffmpeg.task-r"))
                .ok()?
                .parse()
                .ok()
        };
        // Still in the process table. A killed process stays there until
        // it is reaped (`kill(pid, 0)` succeeds on it meanwhile), so this
        // says "gone" late, never early.
        let listed = |pid: libc::pid_t| unsafe { libc::kill(pid, 0) } == 0;
        let dir = task_dir(&chosen, "task-r");
        let temp = dir.join("clip.temp.mp4");
        wait_until("the first ffmpeg writing", || {
            pid().is_some() && temp.exists()
        })
        .await;
        let first = pid().expect("pid");

        let began = std::time::Instant::now();
        manager.pause_task("task-r").await.expect("pause");
        assert!(
            began.elapsed() < Duration::from_secs(4),
            "stopping took {:?}",
            began.elapsed()
        );
        assert_eq!(
            manager.get_all_tasks().await[0].status,
            TaskStatus::Paused,
            "the stopped download overwrote the pause"
        );
        // The ffmpeg re-creates this file as fast as it can while it runs.
        let _ = std::fs::remove_file(&temp);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!temp.exists(), "the paused run was still writing");

        manager.resume_task("task-r").await.expect("resume");
        manager.process_queue().await;
        wait_until("the resumed run's ffmpeg", || {
            pid().is_some_and(|second| second != first) && temp.exists()
        })
        .await;
        let second = pid().expect("pid");

        manager.cancel_task("task-r").await.expect("cancel");
        assert!(!dir.exists(), "cancel kept {:?}", names(&dir));
        wait_until("both ffmpegs to be gone", || {
            !listed(first) && !listed(second)
        })
        .await;
    }

    /// What a stopped download does last must leave the state its stopper
    /// set. Pause aborts the worker right after signalling it, so the worker
    /// rarely gets that far; here it is signalled and left to finish.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_download_leaves_the_state_its_stopper_set() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        manager
            .add_task(staged_task(
                "task-p",
                &chosen,
                "https://example.com/clip-ffmpeg",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let temp = task_dir(&chosen, "task-p").join("clip.temp.mp4");
        wait_until("the download running", || temp.exists()).await;

        manager.queue.lock().await[0].status = TaskStatus::Paused;
        let handle = manager
            .active_downloads
            .lock()
            .await
            .remove("task-p")
            .expect("running");
        handle.cancel_tx.send(()).await.expect("signal");
        handle.join_handle.await.expect("the worker ends");
        handle.progress_handle.abort();

        assert_eq!(manager.get_all_tasks().await[0].status, TaskStatus::Paused);
    }

    /// A task folder that is a symlink is not followed: cancelling the task
    /// leaves the files it points at alone.
    #[tokio::test]
    async fn a_task_folder_that_is_a_symlink_is_not_followed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(chosen.join("Rustloader").join("Temp")).expect("temp");
        std::fs::create_dir(&elsewhere).expect("elsewhere");
        std::fs::write(elsewhere.join("clip.mp4.part"), "not ours").expect("file");
        std::os::unix::fs::symlink(&elsewhere, task_dir(&chosen, "task-s")).expect("link");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;

        manager
            .add_task(staged_task(
                "task-s",
                &chosen,
                "https://example.com/clip",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.cancel_task("task-s").await.expect("cancel");

        assert_eq!(names(&elsewhere), ["clip.mp4.part"]);
    }

    /// yt-dlp as it behaves around a conversion to MP3: a `clip.mp3` already
    /// there is "already downloaded" (exit 0, nothing written); otherwise the
    /// source is fetched if missing, converted, and deleted.
    fn stub_ytdlp_converting(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = r#"#!/bin/sh
for a; do [ "$prev" = "-o" ] && out=$a; prev=$a; done
base=${out%'.%(ext)s'}
[ -e "$base.mp3" ] && exit 0
[ -e "$base.webm" ] || printf 'source' > "$base.webm"
printf 'converted from %s' "$(cat "$base.webm")" > "$base.mp3"
rm -f "$base.webm"
"#;
        let stub = dir.join("yt-dlp-converting");
        std::fs::write(&stub, script).expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        stub
    }

    /// Pause or Quit while yt-dlp's ffmpeg converts leaves the cut file under
    /// its final name, beside the source. Resume must not hand that file to
    /// the library as the finished download: it is converted again.
    #[tokio::test]
    async fn a_conversion_cut_short_is_done_again_on_resume() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let stub = stub_ytdlp_converting(tmp.path());
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        let mut task = staged_task("task-cut", &chosen, "https://example.com/clip", REFUSED);
        task.output_format = OutputFormat::Mp3;
        let dir = task_dir(&chosen, "task-cut");
        std::fs::create_dir_all(&dir).expect("task folder");
        std::fs::write(dir.join("clip.webm"), "the whole source").expect("source");
        std::fs::write(dir.join("clip.mp3"), "cut").expect("cut file");

        manager.add_task(task).await.expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-cut").await;

        assert_eq!(done.status, TaskStatus::Completed);
        assert_eq!(
            std::fs::read_to_string(&done.output_path).expect("finished file"),
            "converted from the whole source"
        );
        assert!(!dir.exists(), "{:?}", names(&dir));
    }

    /// A finished conversion has no source beside it (yt-dlp deleted it):
    /// that file is the download, and is kept.
    #[tokio::test]
    async fn a_finished_conversion_is_kept() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let stub = stub_ytdlp_converting(tmp.path());
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        let mut task = staged_task("task-whole", &chosen, "https://example.com/clip", REFUSED);
        task.output_format = OutputFormat::Mp3;
        let dir = task_dir(&chosen, "task-whole");
        std::fs::create_dir_all(&dir).expect("task folder");
        std::fs::write(dir.join("clip.mp3"), "converted before").expect("finished file");

        manager.add_task(task).await.expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-whole").await;

        assert_eq!(done.status, TaskStatus::Completed);
        assert_eq!(
            std::fs::read_to_string(&done.output_path).expect("finished file"),
            "converted before"
        );
    }

    /// A download queued before staging existed keeps its files where they
    /// are, so two files of one name there may be the user's own: nothing is
    /// removed.
    #[tokio::test]
    async fn outside_staging_no_converted_file_is_removed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let stub = stub_ytdlp_converting(tmp.path());
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        let mut task = staged_task("task-old", &chosen, "https://example.com/clip", REFUSED);
        task.output_format = OutputFormat::Mp3;
        task.output_path = chosen.join("clip.mp4");
        std::fs::write(chosen.join("clip.webm"), "the user's video").expect("video");
        std::fs::write(chosen.join("clip.mp3"), "the user's audio").expect("audio");

        manager.add_task(task).await.expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-old").await;

        assert_eq!(done.status, TaskStatus::Completed);
        let saved = std::fs::read_to_string(&done.output_path).expect("finished file");
        assert!(saved.starts_with("the user's"), "{saved}");
    }

    /// A download queued before staging existed (its output directly in the
    /// chosen folder) still finishes there and is organized into the
    /// library beside it, as before; Remove then leaves the folder alone.
    #[tokio::test]
    async fn a_download_queued_before_staging_keeps_its_old_path() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        std::fs::write(chosen.join("notes.txt"), "mine").expect("notes");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        let mut task = staged_task("task-old", &chosen, "https://example.com/clip", REFUSED);
        task.output_path = chosen.join("clip.mp4");

        manager.add_task(task).await.expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-old").await;

        assert_eq!(done.status, TaskStatus::Completed);
        assert_eq!(
            records(&logs, "args"),
            [format!("{}\n", chosen.join("clip.%(ext)s").display())]
        );
        assert!(done
            .output_path
            .starts_with(chosen.join("Rustloader").join("Videos")));
        manager.remove_task("task-old").await.expect("remove");
        assert_eq!(names(&chosen), ["Rustloader", "notes.txt"]);
        assert!(!chosen.join("Rustloader").join("Temp").exists());
    }

    /// A finished download that couldn't be organized stays where it was
    /// finished, in its temporary folder; the event log records it as
    /// finished there, and Cancel then Remove (which drop the task, not the
    /// user's file) leave it.
    #[tokio::test]
    async fn a_finished_file_that_could_not_be_organized_is_never_deleted() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir_all(chosen.join("Rustloader")).expect("library");
        std::fs::write(chosen.join("Rustloader").join("Videos"), "not a folder").expect("file");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;

        manager
            .add_task(staged_task(
                "task-o",
                &chosen,
                "https://example.com/clip",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-o").await;

        assert_eq!(done.status, TaskStatus::Completed);
        let kept = task_dir(&chosen, "task-o").join("clip.mp4");
        assert_eq!(done.output_path, kept);

        // A restart shows it finished, where it is — not as a Paused task.
        let restarted = manager_at(&tmp.path().join("state"), &stub).await;
        restarted.rehydrate().await.expect("rehydrate");
        let restored = restarted
            .get_all_tasks()
            .await
            .into_iter()
            .find(|t| t.id == "task-o")
            .expect("restored");
        assert_eq!(
            (restored.status, restored.output_path),
            (TaskStatus::Completed, kept.clone())
        );
        // Cancel first: the task is no longer Completed when it is removed.
        restarted.cancel_task("task-o").await.expect("cancel");
        restarted.remove_task("task-o").await.expect("remove");
        assert_eq!(
            std::fs::read_to_string(&kept).expect("the finished file"),
            template(&chosen, "task-o")
        );
    }

    /// R-4: a finished file that couldn't be organized is moved into the
    /// library at a later start, once whatever was in the way is gone; until
    /// then it stays where it is. The move is recorded, so the start after
    /// that finds it in the library.
    #[tokio::test]
    async fn a_file_that_could_not_be_organized_is_moved_at_a_later_start() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        let library = chosen.join("Rustloader");
        std::fs::create_dir_all(&library).expect("library");
        std::fs::write(library.join("Videos"), "not a folder").expect("file");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let state = tmp.path().join("state");
        let manager = manager(&state, &stub, 1, None).await;
        manager
            .add_task(staged_task(
                "task-o",
                &chosen,
                "https://example.com/clip",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let kept = task_dir(&chosen, "task-o").join("clip.mp4");
        assert_eq!(wait_for(&manager, "task-o").await.output_path, kept);
        // Something else in the staging folder that is not this task's file.
        let other = task_dir(&chosen, "task-o").join("notes.txt");
        std::fs::write(&other, "the user's").expect("other file");

        // Still in the way: nothing moves, nothing is lost.
        let restarted = manager_at(&state, &stub).await;
        restarted.rehydrate().await.expect("rehydrate");
        assert!(restarted.organize_leftovers().await.is_empty());
        assert!(kept.exists());

        std::fs::remove_file(library.join("Videos")).expect("clear the way");
        let moved = restarted.organize_leftovers().await;
        let [(id, organized)] = moved.as_slice() else {
            panic!("expected one file moved, got {moved:?}");
        };
        assert_eq!(id, "task-o");
        assert!(
            organized.starts_with(library.join("Videos")),
            "{organized:?}"
        );
        assert_eq!(
            std::fs::read_to_string(organized).expect("the organized file"),
            template(&chosen, "task-o")
        );
        assert!(!kept.exists(), "one file, in one place");
        assert_eq!(
            std::fs::read_to_string(&other).expect("the other file"),
            "the user's",
            "a file that isn't the task's was touched"
        );
        // Done once: a second pass has nothing left to move.
        assert!(restarted.organize_leftovers().await.is_empty());

        let later = manager_at(&state, &stub).await;
        later.rehydrate().await.expect("rehydrate");
        let restored = later
            .get_all_tasks()
            .await
            .into_iter()
            .find(|t| t.id == "task-o")
            .expect("restored");
        assert_eq!(
            (restored.status, &restored.output_path),
            (TaskStatus::Completed, organized)
        );
    }

    /// Requirement 13: a `Temp` that can't hold the task's folder fails the
    /// download before anything is written, and the chosen folder is left
    /// as it was.
    #[tokio::test]
    async fn a_temp_folder_that_cannot_be_made_fails_the_download_safely() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir_all(chosen.join("Rustloader")).expect("library");
        std::fs::write(chosen.join("Rustloader").join("Temp"), "not a folder").expect("file");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;

        manager
            .add_task(staged_task(
                "task-t",
                &chosen,
                "https://example.com/clip",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-t").await;

        let TaskStatus::Failed(reason) = &done.status else {
            panic!("expected a failure, got {:?}", done.status);
        };
        assert!(
            reason.contains("could not create output directory"),
            "{reason}"
        );
        assert!(
            records(&logs, "args").is_empty(),
            "yt-dlp must not have run"
        );
        assert_eq!(names(&chosen), ["Rustloader"]);
        assert_eq!(names(&chosen.join("Rustloader")), ["Temp"]);
    }

    /// Requirement 12: a `Temp` that is a symlink into Rustloader's data
    /// folder is refused, as the chosen folder itself would be.
    #[tokio::test]
    async fn a_temp_folder_leading_into_the_data_folder_is_refused() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data = tmp.path().join("data");
        std::fs::create_dir(&data).expect("data");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir_all(chosen.join("Rustloader")).expect("library");
        std::os::unix::fs::symlink(&data, chosen.join("Rustloader").join("Temp")).expect("link");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, Some(&data)).await;

        manager
            .add_task(staged_task(
                "task-d",
                &chosen,
                "https://example.com/clip",
                REFUSED,
            ))
            .await
            .expect("add");
        manager.process_queue().await;
        let done = wait_for(&manager, "task-d").await;

        let TaskStatus::Failed(reason) = &done.status else {
            panic!("expected a refusal, got {:?}", done.status);
        };
        assert!(reason.contains("refusing"), "{reason}");
        assert!(names(&data).is_empty(), "{:?}", names(&data));
        assert!(
            records(&logs, "args").is_empty(),
            "yt-dlp must not have run"
        );
    }

    /// Requirement 15: a direct file (the native engine) is staged the same
    /// way — its in-flight file sits in the task's folder while the chosen
    /// folder holds only the library — and lands in `Videos` intact.
    #[tokio::test]
    async fn a_direct_file_is_staged_then_organized_too() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}/clip.mp4", listener.local_addr().expect("addr"));
        let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
        let served = body.clone();
        tokio::spawn(async move {
            let mut go = Some(go_rx);
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let probe = String::from_utf8_lossy(&request[..n]).contains("bytes=0-0");
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    served.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let half = served.len() / 2;
                let _ = socket.write_all(&served[..half]).await;
                if !probe {
                    // Hold the transfer half-way until the test has looked.
                    if let Some(go) = go.take() {
                        let _ = go.await;
                    }
                }
                let _ = socket.write_all(&served[half..]).await;
            }
        });

        let tmp = tempfile::tempdir().expect("tempdir");
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let logs = tmp.path().join("logs");
        let stub = stub_ytdlp(tmp.path(), &chosen, &logs);
        let manager = manager(&tmp.path().join("state"), &stub, 1, None).await;
        manager
            .add_task(staged_task("task-n", &chosen, &url, &url))
            .await
            .expect("add");
        manager.process_queue().await;

        let staged = task_dir(&chosen, "task-n");
        wait_until("the in-flight file", || {
            staged.join("clip.mp4.part0").exists()
        })
        .await;
        assert_eq!(names(&chosen), ["Rustloader"]);
        let _ = go_tx.send(());
        let done = wait_for(&manager, "task-n").await;

        assert_eq!(done.status, TaskStatus::Completed);
        assert!(
            records(&logs, "args").is_empty(),
            "a direct file needs no yt-dlp"
        );
        assert!(done
            .output_path
            .starts_with(chosen.join("Rustloader").join("Videos")));
        assert_eq!(
            std::fs::read(&done.output_path).expect("finished file"),
            body
        );
        assert!(!staged.exists(), "{:?}", names(&staged));
        assert_eq!(names(&chosen), ["Rustloader"]);
    }

    /// Requirements 6–8 with the real tools: the bundled yt-dlp downloads an
    /// HLS stream (fragments) and a split DASH stream (two formats merged by
    /// ffmpeg) from local fixtures, served slowly enough to watch. Every file
    /// that appears while they run is inside the task's temporary folder,
    /// the finished files are in `Videos`, and nothing else is left. Opt-in:
    /// `RUSTLOADER_REAL_TOOLS=dist/Rustloader.app/Contents/Resources/bin \
    ///  cargo test --lib staging_tests::real_tools -- --ignored`
    #[tokio::test]
    #[ignore = "needs RUSTLOADER_REAL_TOOLS (yt-dlp and ffmpeg)"]
    async fn real_tools_keep_hls_and_dash_files_in_temp() {
        let tools = std::fs::canonicalize(
            std::env::var("RUSTLOADER_REAL_TOOLS").expect("RUSTLOADER_REAL_TOOLS"),
        )
        .expect("tools folder");
        let tmp = tempfile::tempdir().expect("tempdir");

        // Fixtures: 12 s of test picture and tone, as 1 s HLS segments and as
        // separate DASH video and audio representations.
        let fixtures = tmp.path().join("fixtures");
        for (dir, args) in [
            (
                "hls",
                vec![
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-g",
                    "25",
                    "-c:a",
                    "aac",
                    "-f",
                    "hls",
                    "-hls_time",
                    "1",
                    "-hls_list_size",
                    "0",
                    "index.m3u8",
                ],
            ),
            (
                "dash",
                vec![
                    "-map",
                    "0:v",
                    "-map",
                    "1:a",
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-g",
                    "25",
                    "-c:a",
                    "aac",
                    "-f",
                    "dash",
                    "-seg_duration",
                    "1",
                    "-adaptation_sets",
                    "id=0,streams=v id=1,streams=a",
                    "manifest.mpd",
                ],
            ),
        ] {
            let folder = fixtures.join(dir);
            std::fs::create_dir_all(&folder).expect("fixture folder");
            let made = std::process::Command::new(tools.join("ffmpeg"))
                .current_dir(&folder)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=320x180:rate=25",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=44100",
                    "-t",
                    "12",
                ])
                .args(args)
                .status()
                .expect("run ffmpeg");
            assert!(made.success(), "ffmpeg could not make the {dir} fixture");
        }

        let base = serve_fixtures(fixtures.clone()).await;
        let wrapper = real_ytdlp(tmp.path(), &tools);
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let manager = manager(&tmp.path().join("state"), &wrapper, 1, None).await;

        for (id, page, format_id, acodec) in [
            ("task-hls", format!("{base}/hls/index.m3u8"), "best", "mp4a"),
            (
                "task-dash",
                format!("{base}/dash/manifest.mpd"),
                "bv*",
                "none",
            ),
        ] {
            let mut task = staged_task(id, &chosen, &page, &page);
            task.format.format_id = format_id.to_string();
            task.format.vcodec = Some("avc1".to_string());
            task.format.acodec = Some(acodec.to_string());
            manager.add_task(task).await.expect("add");
            manager.process_queue().await;

            // Everything that appears under the chosen folder while it runs.
            let mut seen = std::collections::BTreeSet::new();
            let done = loop {
                let mut stack = vec![chosen.clone()];
                while let Some(dir) = stack.pop() {
                    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                        let path = entry.path();
                        if path.is_dir() {
                            stack.push(path);
                        } else if let Ok(rel) = path.strip_prefix(&chosen) {
                            seen.insert(rel.to_path_buf());
                        }
                    }
                }
                let task = manager
                    .get_all_tasks()
                    .await
                    .into_iter()
                    .find(|t| t.id == id);
                match task {
                    Some(task) if finished(&task.status) => break task,
                    _ => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            };

            assert_eq!(done.status, TaskStatus::Completed, "{id}");
            let temp = Path::new("Rustloader").join("Temp").join(id);
            let videos = Path::new("Rustloader").join("Videos");
            let stray: Vec<_> = seen
                .iter()
                .filter(|p| !p.starts_with(&temp) && !p.starts_with(&videos))
                .collect();
            assert!(
                stray.is_empty(),
                "{id}: files outside its temp folder: {stray:?}"
            );
            let in_flight: Vec<String> = seen
                .iter()
                .filter(|p| p.starts_with(&temp))
                .map(|p| {
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            println!("{id}: seen in {}: {in_flight:?}", temp.display());
            assert!(
                in_flight
                    .iter()
                    .any(|n| n.ends_with(".part") || n.ends_with(".ytdl")),
                "{id}: {in_flight:?}"
            );
            if id == "task-hls" {
                assert!(
                    in_flight.iter().any(|n| n.contains("-Frag")),
                    "{id}: {in_flight:?}"
                );
            } else {
                // Two formats downloaded separately, then merged by ffmpeg.
                let formats = in_flight
                    .iter()
                    .filter(|n| n.starts_with("clip.f") && !n.ends_with(".ytdl"))
                    .map(|n| n.split('.').nth(1).unwrap_or_default().to_string())
                    .collect::<std::collections::BTreeSet<_>>();
                assert!(formats.len() >= 2, "{id}: {in_flight:?}");
            }
            assert!(
                done.output_path.starts_with(chosen.join(&videos)),
                "{:?}",
                done.output_path
            );
            assert!(
                std::fs::metadata(&done.output_path)
                    .expect("finished")
                    .len()
                    > 10_000
            );
            assert!(!chosen.join(&temp).exists(), "{id}: temp folder left");
        }
        assert_eq!(names(&chosen), ["Rustloader"]);
        assert!(names(&chosen.join("Rustloader").join("Temp")).is_empty());
    }

    /// Serves the files under `root` with their media types, 150 ms per
    /// stream segment, and returns the server's address.
    async fn serve_fixtures(root: PathBuf) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let root = root.clone();
                tokio::spawn(async move {
                    let mut request = vec![0u8; 8192];
                    let n = socket.read(&mut request).await.unwrap_or(0);
                    let line = String::from_utf8_lossy(&request[..n]).to_string();
                    let path = line.split_whitespace().nth(1).unwrap_or("/");
                    let path = path.split('?').next().unwrap_or("").trim_start_matches('/');
                    let file = root.join(path);
                    let Ok(body) = (if path.contains("..") {
                        Err(std::io::ErrorKind::NotFound.into())
                    } else {
                        tokio::fs::read(&file).await
                    }) else {
                        let _ = socket
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    };
                    let kind = match file.extension().and_then(|e| e.to_str()) {
                        Some("m3u8") => "application/vnd.apple.mpegurl",
                        Some("mpd") => "application/dash+xml",
                        Some("ts") => "video/mp2t",
                        Some("m4s") => "video/iso.segment",
                        Some("webm") => "video/webm",
                        _ => "application/octet-stream",
                    };
                    if matches!(
                        file.extension().and_then(|e| e.to_str()),
                        Some("ts" | "m4s")
                    ) {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        base
    }

    /// yt-dlp from the bundle, with the bundle's ffmpeg on its PATH.
    fn real_ytdlp(dir: &Path, tools: &Path) -> PathBuf {
        let wrapper = dir.join("yt-dlp");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nPATH='{tools}':\"$PATH\"\nexec '{tools}/yt-dlp' \"$@\"\n",
                tools = tools.display()
            ),
        )
        .expect("wrapper");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
        wrapper
    }

    /// `a_conversion_cut_short_is_done_again_on_resume` with the real tools:
    /// the bundled yt-dlp fetches an hour of sound from a local server and
    /// its ffmpeg converts it to MP3. Pause lands while it converts; after
    /// Resume the library must hold the whole hour, not what was written
    /// before the Pause. Opt-in, like the test above.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "needs RUSTLOADER_REAL_TOOLS (yt-dlp and ffmpeg)"]
    async fn real_tools_convert_again_after_a_pause_during_conversion() {
        const SECONDS: f64 = 3600.0;
        let tools = std::fs::canonicalize(
            std::env::var("RUSTLOADER_REAL_TOOLS").expect("RUSTLOADER_REAL_TOOLS"),
        )
        .expect("tools folder");
        let tmp = tempfile::tempdir().expect("tempdir");
        let fixtures = tmp.path().join("fixtures");
        std::fs::create_dir_all(&fixtures).expect("fixture folder");
        let made = std::process::Command::new(tools.join("ffmpeg"))
            .current_dir(&fixtures)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg(format!("sine=frequency=440:duration={SECONDS}"))
            .args(["-c:a", "libopus", "-b:a", "16k", "long.webm"])
            .status()
            .expect("run ffmpeg");
        assert!(made.success(), "ffmpeg could not make the fixture");
        let base = serve_fixtures(fixtures).await;
        let wrapper = real_ytdlp(tmp.path(), &tools);
        let chosen = tmp.path().join("Downloads");
        std::fs::create_dir(&chosen).expect("chosen");
        let manager = manager(&tmp.path().join("state"), &wrapper, 1, None).await;
        let mut task = staged_task("task-mp3", &chosen, &format!("{base}/long.webm"), REFUSED);
        task.output_format = OutputFormat::Mp3;
        manager.add_task(task).await.expect("add");
        manager.process_queue().await;

        let dir = task_dir(&chosen, "task-mp3");
        let converting = dir.join("clip.mp3");
        for _ in 0..1200 {
            if converting.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(1500)).await;
        manager.pause_task("task-mp3").await.expect("pause");
        let cut = std::fs::metadata(&converting).expect("the cut file").len();
        assert!(
            dir.join("clip.webm").exists(),
            "the conversion was over before the Pause: {:?}",
            names(&dir)
        );

        manager.resume_task("task-mp3").await.expect("resume");
        let mut done = None;
        for _ in 0..6000 {
            let task = manager
                .get_all_tasks()
                .await
                .into_iter()
                .find(|t| t.id == "task-mp3")
                .expect("task");
            if finished(&task.status) {
                done = Some(task);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let done = done.expect("the resumed download never finished");
        assert_eq!(done.status, TaskStatus::Completed);

        let probe = std::process::Command::new(tools.join("ffprobe"))
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "csv=p=0",
            ])
            .arg(&done.output_path)
            .output()
            .expect("run ffprobe");
        let seconds: f64 = String::from_utf8_lossy(&probe.stdout)
            .trim()
            .parse()
            .expect("a duration");
        let whole = std::fs::metadata(&done.output_path)
            .expect("finished")
            .len();
        println!(
            "cut at {cut} bytes; saved {:?}: {whole} bytes, {seconds} s",
            done.output_path
        );
        assert!((seconds - SECONDS).abs() < 2.0, "{seconds} s");
        assert!(!dir.exists(), "{:?}", names(&dir));
    }
}

/// Torrent tasks through the queue, against a seed on 127.0.0.1: no tracker,
/// no DHT, no public peer.
#[cfg(test)]
mod torrent_tests {
    use super::*;
    use crate::downloader::DownloadConfig;
    use crate::torrent::engine::tests::{in_session, spec, Seed, FILES};
    use crate::torrent::{EngineConfig, TorrentPhase};
    use crate::utils::OrganizationSettings;

    /// What one launch of the app has: a queue rebuilt from the log in
    /// `root`, its scheduler running, and a torrent session fed by a seed.
    struct Launch {
        manager: Arc<QueueManager>,
        engine: Arc<TorrentEngine>,
        log: Arc<EventLog>,
        scheduler: JoinHandle<()>,
    }

    impl Launch {
        async fn new(seed: &Seed, root: &Path) -> Self {
            Self::with(seed.engine(root), root).await
        }

        async fn with(engine: Arc<TorrentEngine>, root: &Path) -> Self {
            let log = Arc::new(EventLog::new(root).await.expect("event log"));
            let manager = QueueManager::new(
                2,
                DownloadEngine::new(DownloadConfig::default()),
                FileOrganizer {
                    base_dir: root.join("not-used"),
                    settings: OrganizationSettings::default(),
                },
                MetadataManager::new(root),
                Arc::clone(&log),
            )
            .with_torrents(Arc::clone(&engine));
            let manager = Arc::new(manager);
            manager.rehydrate().await.expect("rehydrate");
            let scheduler = tokio::spawn({
                let manager = Arc::clone(&manager);
                async move { manager.start().await }
            });
            Self {
                manager,
                engine,
                log,
                scheduler,
            }
        }

        async fn task(&self, id: &str) -> DownloadTask {
            let tasks = self.manager.get_all_tasks().await;
            let found = tasks.into_iter().find(|task| task.id == id);
            found.unwrap_or_else(|| panic!("no task {id}"))
        }

        /// The task, once `done` holds for it. A failure it wasn't waiting
        /// for ends the wait at once.
        async fn until(
            &self,
            what: &str,
            id: &str,
            done: impl Fn(&DownloadTask) -> bool,
        ) -> DownloadTask {
            for _ in 0..1200 {
                let task = self.task(id).await;
                if done(&task) {
                    return task;
                }
                if let TaskStatus::Failed(why) = &task.status {
                    panic!("{what}: the task failed: {why}");
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("{what}: not in 60 s");
        }

        async fn quit(self) {
            self.scheduler.abort();
            self.engine.shutdown().await;
        }
    }

    /// Past the check of what is on disk, with pieces arriving.
    fn receiving(task: &DownloadTask) -> bool {
        task.progress.as_ref().is_some_and(|progress| {
            progress.downloaded_bytes > 256 * 1024
                && progress
                    .torrent
                    .as_ref()
                    .is_some_and(|torrent| torrent.phase == TorrentPhase::Downloading)
        })
    }

    fn completed(task: &DownloadTask) -> bool {
        task.status == TaskStatus::Completed
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_torrents_selected_files_land_in_the_library_and_nothing_else_does() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let app = Launch::new(&seed, root.path()).await;
        let preview = app.engine.open_file(&seed.torrent).await.expect("open");
        let chosen = root.path().join("Downloads");
        let wanted = spec(&preview, Some(&["notes.txt", "sub/extra.bin"]));
        let task = DownloadTask::for_torrent(&preview, wanted, &chosen);
        let id = task.id.clone();
        let staged = chosen.join("Rustloader/Temp").join(&id).join("swarm");
        assert_eq!(task.output_path, staged);
        assert_eq!(task.video_info.filesize, Some(70_000 + 300_123));
        assert_eq!(
            task.video_info.url,
            format!("magnet:?xt=urn:btih:{}", preview.info_hash)
        );
        app.manager.add_task(task).await.expect("add");

        let done = app.until("completion", &id, completed).await;
        let library = chosen.join("Rustloader/Torrents/swarm");
        assert_eq!(done.output_path, library);
        assert!(seed.same(&library, "notes.txt") && seed.same(&library, "sub/extra.bin"));
        assert!(
            !library.join("video.bin").exists(),
            "a file that was left out"
        );
        assert!(!chosen.join("Rustloader/Temp").join(&id).exists());
        assert_eq!(in_session(&app.engine), 0);
        let progress = done.progress.as_ref().expect("progress");
        assert!(progress.torrent.is_some());
        #[cfg(target_os = "macos")]
        {
            let mark = std::process::Command::new("/usr/bin/xattr")
                .args(["-p", "com.apple.quarantine"])
                .arg(library.join("sub/extra.bin"))
                .output()
                .expect("xattr");
            let mark = String::from_utf8_lossy(&mark.stdout);
            assert!(mark.starts_with("0081;"), "{mark:?}");
        }

        // What a restart reads: the torrent, then where its files are.
        let events = app.log.read_events().await.expect("events");
        assert!(events.iter().any(|event| matches!(
            event,
            QueueEvent::TaskAdded { torrent: Some(torrent), output_path, .. }
                if torrent.info_hash == preview.info_hash && *output_path == staged
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            QueueEvent::TaskCompleted { output_path, .. } if *output_path == library
        )));

        // Its task removed, a finished torrent's files stay.
        app.manager.remove_task(&id).await.expect("remove");
        assert!(seed.same(&library, "notes.txt") && seed.same(&library, "sub/extra.bin"));
        app.quit().await;
        seed.session.stop().await;
    }

    /// Two torrents and a file from the web in a queue of two places: the
    /// third waits its turn whatever it is, two torrents run side by side,
    /// and all three arrive whole.
    #[tokio::test(flavor = "multi_thread")]
    async fn torrents_and_a_file_from_the_web_share_the_queues_places() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // A web server that sends half its file and waits for the test.
        let body: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}/clip.mp4", listener.local_addr().expect("addr"));
        let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
        let served = body.clone();
        tokio::spawn(async move {
            let mut go = Some(go_rx);
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let probe = String::from_utf8_lossy(&request[..n]).contains("bytes=0-0");
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    served.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let half = served.len() / 2;
                let _ = socket.write_all(&served[..half]).await;
                if !probe {
                    if let Some(go) = go.take() {
                        let _ = go.await;
                    }
                }
                let _ = socket.write_all(&served[half..]).await;
            }
        });

        // Two torrents, each from its own seed, slow enough to overlap: the
        // first takes 12 seconds, the second 3. (The second is not a whole
        // number of pieces: the engine's torrent maker adds a hash too many
        // to one that is, and such a torrent is refused.)
        let first = Seed::new(Some(512 * 1024)).await;
        let second = Seed::of(
            &[("film.bin", 3_000_001)],
            Some("film.bin"),
            Some(1024 * 1024),
        )
        .await;
        let root = tempfile::tempdir().expect("tempdir");
        let chosen = root.path().join("Downloads");
        let engine = TorrentEngine::new(EngineConfig {
            state_dir: root.path().join("state"),
            discovery: false,
            listen: None,
            initial_peers: [&first, &second]
                .map(|seed| seed.session.listen_addr().expect("the seed listens"))
                .to_vec(),
        });
        let app = Launch::with(engine, root.path()).await;

        let web = DownloadTask {
            id: "web".to_string(),
            video_info: VideoInfo {
                title: "clip".to_string(),
                url: url.clone(),
                ..Default::default()
            },
            format: Format {
                url,
                ..Default::default()
            },
            output_path: crate::utils::staged_output_path(&chosen.join("clip.mp4"), "web")
                .expect("staged"),
            status: TaskStatus::Queued,
            progress: None,
            added_at: Utc::now(),
            output_format: OutputFormat::Best,
            insecure_tls: false,
            torrent: None,
        };
        let in_flight = web.output_path.with_file_name("clip.mp4.part0");
        app.manager.add_task(web).await.expect("add");
        for _ in 0..400 {
            if in_flight.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(in_flight.exists(), "the file from the web did not start");

        let mut ids = Vec::new();
        for seed in [&first, &second] {
            let preview = app.engine.open_file(&seed.torrent).await.expect("open");
            let task = DownloadTask::for_torrent(&preview, spec(&preview, None), &chosen);
            ids.push(task.id.clone());
            app.manager.add_task(task).await.expect("add");
        }
        app.until("the first torrent", &ids[0], receiving).await;
        // Both places are taken, by a file from the web and a torrent.
        assert_eq!(app.task("web").await.status, TaskStatus::Downloading);
        assert_eq!(app.task(&ids[1]).await.status, TaskStatus::Queued);

        let _ = go_tx.send(());
        let web = app.until("the file from the web", "web", completed).await;
        assert_eq!(std::fs::read(&web.output_path).expect("the file"), body);
        // Its place goes to the second torrent, beside the first.
        app.until("the second torrent", &ids[1], receiving).await;
        assert_eq!(app.task(&ids[0]).await.status, TaskStatus::Downloading);

        let one = app
            .until("the first torrent's end", &ids[0], completed)
            .await;
        let two = app
            .until("the second torrent's end", &ids[1], completed)
            .await;
        for (name, _) in FILES {
            assert!(first.same(&one.output_path, name), "{name}");
        }
        assert_eq!(
            std::fs::read(&two.output_path).ok(),
            std::fs::read(second.path("film.bin")).ok()
        );
        assert_eq!(in_session(&app.engine), 0);
        app.quit().await;
        first.session.stop().await;
        second.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    async fn a_second_task_of_a_finished_torrent_takes_nothing_from_the_first_when_it_goes() {
        // Slow enough for the second task to be caught unfinished.
        let seed = Seed::new(Some(256 * 1024)).await;
        let root = tempfile::tempdir().expect("tempdir");
        let chosen = root.path().join("Downloads");
        let app = Launch::new(&seed, root.path()).await;
        let preview = app.engine.open_file(&seed.torrent).await.expect("open");
        let small = spec(&preview, Some(&["notes.txt"]));
        let first = DownloadTask::for_torrent(&preview, small.clone(), &chosen);
        let first_id = first.id.clone();
        app.manager.add_task(first).await.expect("add");
        let done = app.until("completion", &first_id, completed).await;

        for remove in [false, true] {
            let big = spec(&preview, Some(&["video.bin"]));
            let second = DownloadTask::for_torrent(&preview, big, &chosen);
            let (second_id, staged) = (second.id.clone(), second.output_path.clone());
            app.manager
                .add_task(second)
                .await
                .expect("the same torrent");
            app.until("the second download", &second_id, receiving)
                .await;
            if remove {
                app.manager.remove_task(&second_id).await.expect("remove");
            } else {
                app.manager.cancel_task(&second_id).await.expect("cancel");
            }
            assert!(!staged.exists(), "its own data is deleted");
            assert_eq!(in_session(&app.engine), 0, "and it is out of the session");
            // The finished copy still has its file list: it can be checked.
            let (report, _reports) = mpsc::channel(8);
            let found = app
                .engine
                .check(&small, &done.output_path, report)
                .await
                .expect("the first task's file list is still kept");
            assert_eq!((found.intact, found.changed.len()), (1, 0));
        }
        assert!(seed.same(&done.output_path, "notes.txt"));

        // With no other task of it listed, removing the finished one forgets it.
        app.manager.remove_task(&first_id).await.expect("remove");
        assert!(app.engine.kept_preview(&preview.info_hash).await.is_err());
        app.quit().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_shared_torrent_keeps_its_row_and_file_list_over_a_restart_and_no_other_does() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let chosen = root.path().join("Downloads");
        let app = Launch::new(&seed, root.path()).await;
        let finish = |app: &Launch| {
            let (manager, engine, torrent) = (
                Arc::clone(&app.manager),
                Arc::clone(&app.engine),
                seed.torrent.clone(),
            );
            let chosen = chosen.clone();
            async move {
                let preview = engine.open_file(&torrent).await.expect("open");
                let task = DownloadTask::for_torrent(&preview, spec(&preview, None), &chosen);
                let id = task.id.clone();
                manager.add_task(task).await.expect("add");
                (id, preview.info_hash)
            }
        };

        // Finished and not shared: Clear completed takes its row, and its
        // file list with it. The files stay.
        let (id, hash) = finish(&app).await;
        let done = app.until("completion", &id, completed).await;
        app.engine
            .kept_preview(&hash)
            .await
            .expect("kept while listed");
        assert!(app
            .manager
            .set_seeding("no-such-task", true, 0)
            .await
            .is_err());
        app.manager.clear_completed().await.expect("clear");
        assert!(app.manager.get_all_tasks().await.is_empty());
        assert!(app.engine.kept_preview(&hash).await.is_err());
        assert!(seed.same(&done.output_path, "video.bin"));

        // Finished and shared: Clear completed leaves it.
        let (id, _) = finish(&app).await;
        app.until("completion", &id, completed).await;
        app.manager
            .set_seeding(&id, true, 1234)
            .await
            .expect("shared");
        app.manager.clear_completed().await.expect("clear");
        assert!(app.task(&id).await.torrent.is_some_and(|spec| spec.seeding));
        app.quit().await;

        // Reopened, it is still shared, with what it had uploaded.
        let app = Launch::new(&seed, root.path()).await;
        let spec = app.task(&id).await.torrent.expect("a torrent");
        assert_eq!((spec.seeding, spec.uploaded), (true, 1234));
        assert_eq!(app.task(&id).await.kept_torrent(), Some(hash.as_str()));
        app.engine
            .kept_preview(&hash)
            .await
            .expect("kept while shared");
        app.manager
            .set_seeding(&id, false, 5000)
            .await
            .expect("stopped");
        app.quit().await;

        // Reopened not shared, its row is not shown again and its file list
        // is not kept; what it uploaded is still known.
        let app = Launch::new(&seed, root.path()).await;
        let task = app.task(&id).await;
        let spec = task.torrent.clone().expect("a torrent");
        assert_eq!((spec.seeding, spec.uploaded), (false, 5000));
        assert_eq!(task.kept_torrent(), None);
        assert!(app.engine.kept_preview(&hash).await.is_err());
        assert!(seed.same(&task.output_path, "video.bin"));
        app.quit().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paused_torrent_survives_a_restart_and_a_cancelled_one_leaves_nothing() {
        // About six seconds for the whole of it.
        let seed = Seed::new(Some(1024 * 1024)).await;
        let root = tempfile::tempdir().expect("tempdir");
        let chosen = root.path().join("Downloads");
        let app = Launch::new(&seed, root.path()).await;
        let preview = app.engine.open_file(&seed.torrent).await.expect("open");
        let task = DownloadTask::for_torrent(&preview, spec(&preview, None), &chosen);
        let (id, staged) = (task.id.clone(), task.output_path.clone());
        app.manager.add_task(task).await.expect("add");

        // The same torrent twice is refused while the first is unfinished.
        let twin = DownloadTask::for_torrent(&preview, spec(&preview, None), &chosen);
        let refused = app.manager.add_task(twin).await.expect_err("a twin");
        assert!(
            refused.to_string().contains("already in the queue"),
            "{refused}"
        );

        app.until("the first pieces", &id, receiving).await;
        app.manager.pause_task(&id).await.expect("pause");
        for _ in 0..100 {
            if in_session(&app.engine) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(in_session(&app.engine), 0, "a paused torrent left running");
        assert!(staged.join("video.bin").exists());
        app.quit().await;

        // The next launch: paused, with its torrent, and nothing started.
        let app = Launch::new(&seed, root.path()).await;
        let restored = app.task(&id).await;
        assert_eq!(restored.status, TaskStatus::Paused);
        assert_eq!(
            restored.unfinished_torrent(),
            Some(preview.info_hash.as_str())
        );
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(in_session(&app.engine), 0, "a launch started a torrent");
        app.manager.resume_task(&id).await.expect("resume");
        let done = app.until("completion", &id, completed).await;
        let library = chosen.join("Rustloader/Torrents/swarm");
        assert_eq!(done.output_path, library);
        for name in ["video.bin", "notes.txt", "sub/extra.bin"] {
            assert!(seed.same(&library, name), "{name}");
        }

        // The same torrent once more, cancelled half-way: its partial data
        // goes; the finished copy and the file list kept for it do not.
        let preview = app.engine.open_file(&seed.torrent).await.expect("open");
        let again = DownloadTask::for_torrent(&preview, spec(&preview, None), &chosen);
        let (again_id, again_staged) = (again.id.clone(), again.output_path.clone());
        app.manager.add_task(again).await.expect("a finished twin");
        app.until("pieces again", &again_id, receiving).await;
        app.manager.cancel_task(&again_id).await.expect("cancel");
        assert!(!chosen.join("Rustloader/Temp").join(&again_id).exists());
        assert!(!again_staged.exists());
        assert_eq!(in_session(&app.engine), 0);
        let kept = root
            .path()
            .join("state")
            .join(format!("{}.torrent", preview.info_hash));
        assert!(kept.exists(), "the finished copy's file list went");
        // Removing either task afterwards deletes no file of the torrent;
        // the file list goes with the last of them.
        app.manager.remove_task(&again_id).await.expect("remove");
        assert!(kept.exists(), "the finished copy's file list went");
        app.manager.remove_task(&id).await.expect("remove");
        assert!(!kept.exists(), "a file list nothing names was kept");
        for name in ["video.bin", "notes.txt", "sub/extra.bin"] {
            assert!(seed.same(&library, name), "{name}");
        }
        assert!(!chosen.join("Rustloader/Torrents/swarm (2)").exists());
        app.quit().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_chosen_again_while_a_torrent_runs_arrive_and_the_choice_is_kept() {
        let seed = Seed::new(Some(2 * 1024 * 1024)).await;
        let root = tempfile::tempdir().expect("tempdir");
        let chosen = root.path().join("Downloads");
        let app = Launch::new(&seed, root.path()).await;
        let preview = app.engine.open_file(&seed.torrent).await.expect("open");
        let only_video = spec(&preview, Some(&["video.bin"]));
        let task = DownloadTask::for_torrent(&preview, only_video, &chosen);
        let id = task.id.clone();
        app.manager.add_task(task).await.expect("add");
        app.until("the first pieces", &id, receiving).await;

        let both = spec(&preview, Some(&["video.bin", "notes.txt"]))
            .selected
            .expect("two files");
        assert!(app
            .manager
            .select_torrent_files(&id, Vec::new())
            .await
            .is_err());
        app.manager
            .select_torrent_files(&id, both.clone())
            .await
            .expect("select");
        let done = app.until("completion", &id, completed).await;
        assert!(seed.same(&done.output_path, "video.bin"));
        assert!(seed.same(&done.output_path, "notes.txt"));
        assert!(!done.output_path.join("sub/extra.bin").exists());
        // Finished: there is nothing left to choose.
        assert!(app
            .manager
            .select_torrent_files(&id, both.clone())
            .await
            .is_err());
        app.quit().await;

        let app = Launch::new(&seed, root.path()).await;
        let restored = app.task(&id).await;
        assert_eq!(restored.status, TaskStatus::Completed);
        assert_eq!(
            restored.torrent.and_then(|torrent| torrent.selected),
            Some(both)
        );
        app.quit().await;
        seed.session.stop().await;
    }
}
