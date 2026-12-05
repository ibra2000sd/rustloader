use crate::extractor::{Format, VideoInfo};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncWriteExt, BufWriter};
// use crate::queue::TaskStatus;
use anyhow::{Context, Result};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Events that describe changes in the download queue state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum QueueEvent {
    /// A new task was added to the queue
    TaskAdded {
        task_id: String,
        // Boxed: VideoInfo and Format are large; boxing keeps the enum
        // variants similar in size (clippy::large_enum_variant). Box<T>
        // serializes/deserializes transparently, so the event-log format is
        // unchanged.
        video_info: Box<VideoInfo>,
        format: Box<Format>,
        output_path: PathBuf,
        timestamp: DateTime<Utc>,
        /// The user's output-format choice (B-GUI-005). `serde(default)` so
        /// pre-existing event-log lines (which lack the field) rehydrate as
        /// `Best` — I-6's corruption tolerance is untouched.
        #[serde(default)]
        output_format: crate::utils::OutputFormat,
        /// Per-download "Ignore certificate errors (unsafe)" opt-in. Same
        /// additive pattern as `output_format`: `serde(default)` (= `false`)
        /// so pre-existing event-log lines rehydrate with validation ON.
        #[serde(default)]
        insecure_tls: bool,
        /// The torrent a torrent task downloads. Additive like the two
        /// above, and left out of every other task's line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        torrent: Option<crate::torrent::TorrentSpec>,
    },
    /// A task started downloading
    TaskStarted {
        task_id: String,
        timestamp: DateTime<Utc>,
    },
    /// A task was paused
    TaskPaused {
        task_id: String,
        timestamp: DateTime<Utc>,
    },
    /// A task was resumed
    TaskResumed {
        task_id: String,
        timestamp: DateTime<Utc>,
    },
    /// A task completed successfully
    TaskCompleted {
        task_id: String,
        output_path: PathBuf,
        timestamp: DateTime<Utc>,
    },
    /// A task failed
    TaskFailed {
        task_id: String,
        error: String,
        timestamp: DateTime<Utc>,
    },
    /// A task was cancelled/removed
    TaskRemoved {
        task_id: String,
        timestamp: DateTime<Utc>,
    },
    /// The files a torrent task downloads were chosen again. A build from
    /// before torrents skips the line, as it does any line it can't read.
    TorrentSelection {
        task_id: String,
        selected: Vec<usize>,
        timestamp: DateTime<Utc>,
    },
    /// A finished torrent's files began or stopped being shared; `uploaded`
    /// is every byte uploaded for the task so far. A build from before
    /// seeding skips the line.
    TorrentSharing {
        task_id: String,
        seeding: bool,
        uploaded: u64,
        timestamp: DateTime<Utc>,
    },
}

/// Helper to manage the persistent event log
#[derive(Debug, Clone)]
pub struct EventLog {
    file_path: PathBuf,
    writer: Arc<Mutex<Option<BufWriter<File>>>>,
}

impl EventLog {
    pub async fn new(base_dir: &Path) -> Result<Self> {
        let file_path = base_dir.join("events.jsonl");

        // Ensure directory exists
        if let Some(parent) = file_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // We open the file in append mode.
        // We defer opening the writer until the first write to avoid locking issues during rehydration?
        // No, rehydration is read-only. We can just open it.

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file_path)
            .await
            .context("Failed to open event log")?;

        // A write the last session didn't finish leaves a line without its
        // end. End it, so the next event isn't glued to it and lost too.
        let cut_short = tokio::fs::read(&file_path)
            .await
            .is_ok_and(|log| log.last().is_some_and(|byte| *byte != b'\n'));
        if cut_short {
            // Not fatal: the app has to start with a log it can't repair.
            if file.write_all(b"\n").await.is_err() || file.flush().await.is_err() {
                tracing::warn!("Could not end the event log's unfinished last line");
            }
        }

        Ok(Self {
            file_path,
            writer: Arc::new(Mutex::new(Some(BufWriter::new(file)))),
        })
    }

    /// Append an event to the log
    pub async fn log(&self, event: QueueEvent) -> Result<()> {
        let mut guard = self.writer.lock().await;
        if let Some(writer) = guard.as_mut() {
            let json = serde_json::to_string(&event)?;
            writer.write_all(json.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?; // Flush immediately for safety
        }
        Ok(())
    }

    /// Read all events from the log for rehydration
    pub async fn read_events(&self) -> Result<Vec<QueueEvent>> {
        if !self.file_path.exists() {
            return Ok(Vec::new());
        }

        // Bytes, not text: a line cut inside a character is one bad line,
        // not an unreadable log.
        let content = tokio::fs::read(&self.file_path).await?;
        let content = String::from_utf8_lossy(&content);
        let mut events = Vec::new();

        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<QueueEvent>(line) {
                Ok(event) => events.push(event),
                Err(e) => {
                    tracing::warn!("Failed to parse event log line: {}. Error: {}", line, e);
                    // continue, don't break the whole app for one bad line
                }
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removed(id: &str) -> QueueEvent {
        QueueEvent::TaskRemoved {
            task_id: id.to_string(),
            timestamp: Utc::now(),
        }
    }

    /// A crash or a power cut can end the log inside a line, even inside a
    /// character. That line is lost; the events before it, and the ones
    /// logged after it, are not.
    #[tokio::test]
    async fn a_last_line_cut_inside_a_character_costs_only_that_line() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut log = serde_json::to_vec(&removed("before")).expect("json");
        log.push(b'\n');
        // An Arabic title, cut after the first byte of its second letter.
        log.extend_from_slice(b"{\"type\":\"TaskAdded\",\"title\":\"\xd8\xb9\xd9");
        std::fs::write(dir.path().join("events.jsonl"), log).expect("write");

        let events = EventLog::new(dir.path()).await.expect("open");
        events.log(removed("after")).await.expect("log");

        let ids: Vec<String> = events
            .read_events()
            .await
            .expect("read")
            .into_iter()
            .map(|event| match event {
                QueueEvent::TaskRemoved { task_id, .. } => task_id,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(ids, ["before", "after"]);
    }
}
