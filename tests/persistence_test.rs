use chrono::Utc;
use rustloader::downloader::{DownloadConfig, DownloadEngine};
use rustloader::extractor::{Format, VideoInfo};
use rustloader::queue::{EventLog, QueueEvent, QueueManager, TaskStatus};
use rustloader::utils::{FileOrganizer, MetadataManager, OrganizationSettings};
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::tempdir;
use tokio::io::AsyncWriteExt; // Fix E0599 // Fix PathBuf not found

#[tokio::test]
async fn test_persistence_rehydration() {
    // 1. Setup temporary directory
    let temp_dir = tempdir().expect("Failed to create temp dir");
    let base_dir = temp_dir.path().to_path_buf();

    // 2. Setup EventLog
    let event_log = EventLog::new(&base_dir)
        .await
        .expect("Failed to create EventLog");
    let event_log = Arc::new(event_log);

    // 3. Simulate existing events (Previous session)
    let task_id = "task-123".to_string();
    let events = vec![
        QueueEvent::TaskAdded {
            task_id: task_id.clone(),
            video_info: Box::new(VideoInfo {
                id: "video-id".to_string(),
                title: "Test Video".to_string(),
                url: "https://example.com/video".to_string(),
                ..Default::default()
            }),
            format: Box::new(Format {
                format_id: "best".to_string(),
                ext: "mp4".to_string(),
                ..Default::default()
            }),
            output_path: base_dir.join("test.mp4"),
            timestamp: Utc::now(),
            output_format: Default::default(),
            insecure_tls: false,
            torrent: None,
        },
        QueueEvent::TaskStarted {
            task_id: task_id.clone(),
            timestamp: Utc::now(),
        },
    ];

    for event in events {
        event_log.log(event).await.expect("Failed to log event");
    }

    // 4. Create QueueManager (New session)
    let config = DownloadConfig {
        segments: 1,
        connections_per_segment: 1,
        chunk_size: 1024,
        retry_attempts: 1,
        retry_delay: std::time::Duration::from_millis(100),
        enable_resume: false,
        request_delay: std::time::Duration::from_millis(100),
    };
    let engine = DownloadEngine::new(config);
    let org_settings = OrganizationSettings::default();
    let file_organizer = FileOrganizer {
        base_dir: base_dir.join("library"),
        settings: org_settings,
    };
    let metadata_manager = MetadataManager::new(&base_dir);

    let queue_manager = QueueManager::new(
        2,
        engine,
        file_organizer,
        metadata_manager,
        event_log, // Inject the log with pre-written events
    );

    // 5. Rehydrate
    queue_manager
        .rehydrate()
        .await
        .expect("Failed to rehydrate");

    // 6. Assertions
    let tasks = queue_manager.get_all_tasks().await;
    assert_eq!(tasks.len(), 1, "Should have 1 task rehydrated");
    let task = &tasks[0];
    assert_eq!(task.id, task_id);
    assert_eq!(task.video_info.title, "Test Video");
    // Verify status was reset to Default (Paused/Queued) logic from rehydrate
    // Logic: TaskStarted -> rehydrate -> Paused
    assert_eq!(
        task.status,
        TaskStatus::Paused,
        "Started task should be Paused on rehydration"
    );

    println!("persistence_test PASSED");
}

#[tokio::test]
async fn test_persistence_corruption_resilience() {
    let temp_dir = tempdir().expect("Failed to create temp dir");
    let base_dir = temp_dir.path().to_path_buf();

    // Create pre-existing corrupt log
    let log_path = base_dir.join("events.jsonl");
    tokio::fs::create_dir_all(&base_dir).await.unwrap();

    let mut file = tokio::fs::File::create(&log_path).await.unwrap();
    file.write_all(b"{\"TaskAdded\": ... valid json ...}\n")
        .await
        .unwrap(); // Fake valid line 1 (if we wanted)

    // Let's write a mix of valid and invalid
    let task_id_valid = "valid-task-1";
    let valid_event = QueueEvent::TaskAdded {
        task_id: task_id_valid.to_string(),
        video_info: Box::new(VideoInfo {
            title: "Valid Video".into(),
            ..Default::default()
        }),
        format: Box::new(Format::default()),
        output_path: PathBuf::from("/tmp/video.mp4"),
        timestamp: Utc::now(),
        output_format: Default::default(),
        insecure_tls: false,
        torrent: None,
    };

    let valid_json = serde_json::to_string(&valid_event).unwrap();

    // WRITE: Garbage -> Valid -> Garbage
    file.write_all(b"this is not json\n").await.unwrap();
    file.write_all(valid_json.as_bytes()).await.unwrap();
    file.write_all(b"\n").await.unwrap();
    file.write_all(b"{ broken json \n").await.unwrap();
    file.flush().await.unwrap();
    drop(file);

    // Initialize system
    let event_log = Arc::new(EventLog::new(&base_dir).await.expect("Failed to open log"));

    // Mock dependencies
    let config = DownloadConfig {
        segments: 1,
        ..Default::default()
    };
    let engine = DownloadEngine::new(config);
    let org = FileOrganizer {
        base_dir: base_dir.join("library"),
        settings: OrganizationSettings::default(),
    };
    let meta = MetadataManager::new(&base_dir);

    let qm = QueueManager::new(1, engine, org, meta, event_log);

    // REHYDRATE
    qm.rehydrate()
        .await
        .expect("Rehydration should not fail on corrupt lines");

    // VERIFY
    let tasks = qm.get_all_tasks().await;
    assert_eq!(tasks.len(), 1, "Should have recovered the 1 valid task");
    assert_eq!(tasks[0].id, task_id_valid);

    println!("corruption_test PASSED");
}

/// The per-download `insecure_tls` flag (like `output_format` before it) is
/// an additive, `serde(default)` field on `TaskAdded`: an event-log line
/// written by an app version that predates the field must still parse, and
/// must rehydrate with certificate validation ON (`insecure_tls == false`).
/// A flagged task must round-trip as flagged so retry/restart keeps it.
#[tokio::test]
async fn test_persistence_insecure_tls_backward_compat() {
    let temp_dir = tempdir().expect("Failed to create temp dir");
    let base_dir = temp_dir.path().to_path_buf();
    let log_path = base_dir.join("events.jsonl");
    tokio::fs::create_dir_all(&base_dir).await.unwrap();

    // A "new" flagged event, verbatim.
    let flagged = QueueEvent::TaskAdded {
        task_id: "flagged-task".to_string(),
        video_info: Box::new(VideoInfo {
            title: "Flagged".into(),
            ..Default::default()
        }),
        format: Box::new(Format::default()),
        output_path: PathBuf::from("/tmp/flagged.mp4"),
        timestamp: Utc::now(),
        output_format: Default::default(),
        insecure_tls: true,
        torrent: None,
    };
    let flagged_json = serde_json::to_string(&flagged).unwrap();
    assert!(
        flagged_json.contains("\"insecure_tls\":true"),
        "flag must serialize: {flagged_json}"
    );

    // An "old" line: the same event with the field REMOVED from its JSON —
    // byte-for-byte what a pre-field app version wrote.
    let old = QueueEvent::TaskAdded {
        task_id: "old-task".to_string(),
        video_info: Box::new(VideoInfo {
            title: "Old".into(),
            ..Default::default()
        }),
        format: Box::new(Format::default()),
        output_path: PathBuf::from("/tmp/old.mp4"),
        timestamp: Utc::now(),
        output_format: Default::default(),
        insecure_tls: false,
        torrent: None,
    };
    let mut old_value: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
    let removed = old_value["TaskAdded"]
        .as_object_mut()
        .unwrap()
        .remove("insecure_tls");
    assert!(removed.is_some(), "test must actually strip the field");
    let old_json = serde_json::to_string(&old_value).unwrap();

    let mut file = tokio::fs::File::create(&log_path).await.unwrap();
    file.write_all(old_json.as_bytes()).await.unwrap();
    file.write_all(b"\n").await.unwrap();
    file.write_all(flagged_json.as_bytes()).await.unwrap();
    file.write_all(b"\n").await.unwrap();
    file.flush().await.unwrap();
    drop(file);

    let event_log = Arc::new(EventLog::new(&base_dir).await.expect("Failed to open log"));
    let engine = DownloadEngine::new(DownloadConfig {
        segments: 1,
        ..Default::default()
    });
    let org = FileOrganizer {
        base_dir: base_dir.join("library"),
        settings: OrganizationSettings::default(),
    };
    let meta = MetadataManager::new(&base_dir);
    let qm = QueueManager::new(1, engine, org, meta, event_log);

    qm.rehydrate().await.expect("old lines must still parse");

    let tasks = qm.get_all_tasks().await;
    assert_eq!(tasks.len(), 2, "both lines must rehydrate");
    let old_task = tasks.iter().find(|t| t.id == "old-task").unwrap();
    assert!(
        !old_task.insecure_tls,
        "pre-field line must default to validation ON"
    );
    let flagged_task = tasks.iter().find(|t| t.id == "flagged-task").unwrap();
    assert!(
        flagged_task.insecure_tls,
        "flagged task must stay flagged across restart"
    );

    println!("insecure_tls_backward_compat PASSED");
}
