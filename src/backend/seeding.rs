//! Finished torrents: sharing their files with other peers, a second look
//! at them, and deleting them. The queue keeps what has to survive a restart
//! (which tasks are shared and how much each has uploaded, I-4); this holds
//! the work in progress and nothing else.

use super::messages::{BackendEvent, ShareState};
use crate::queue::{DownloadTask, QueueManager, TaskStatus};
use crate::torrent::{Seeding, SeedingRules, TorrentEngine, TorrentSpec};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// How often a shared torrent's upload count is written down.
// shortcut: the window never tells the backend it is closing, so a quit
// loses what was uploaded since the last note; write one at shutdown if the
// app ever gets an orderly one.
const NOTE_EVERY: Duration = Duration::from_secs(15 * 60);

struct Running {
    /// Which start of the task's work this is: an end that comes late does
    /// not take a newer start's place.
    run: u64,
    work: JoinHandle<()>,
    /// For a share: every byte uploaded for the task so far.
    uploaded: Option<Arc<AtomicU64>>,
}

pub(super) struct Seeder {
    queue: Arc<QueueManager>,
    torrents: Arc<TorrentEngine>,
    events: mpsc::Sender<BackendEvent>,
    running: Mutex<HashMap<String, Running>>,
    runs: AtomicU64,
    rules: Mutex<SeedingRules>,
}

impl Seeder {
    pub(super) fn new(
        queue: Arc<QueueManager>,
        torrents: Arc<TorrentEngine>,
        events: mpsc::Sender<BackendEvent>,
        rules: SeedingRules,
    ) -> Arc<Self> {
        torrents.set_upload_limit(rules.upload_limit);
        Arc::new(Self {
            queue,
            torrents,
            events,
            running: Mutex::new(HashMap::new()),
            runs: AtomicU64::new(0),
            rules: Mutex::new(rules),
        })
    }

    /// The upload limit takes effect now; the ratio at a shared torrent's
    /// next report.
    pub(super) fn set_rules(&self, rules: SeedingRules) {
        self.torrents.set_upload_limit(rules.upload_limit);
        *self.rules.lock().unwrap_or_else(PoisonError::into_inner) = rules;
    }

    fn rules(&self) -> SeedingRules {
        *self.rules.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Share again what was shared when the app last closed.
    pub(super) async fn restore(self: &Arc<Self>) {
        for task in self.queue.get_all_tasks().await {
            let Some(spec) = task.torrent.clone().filter(|spec| spec.seeding) else {
                continue;
            };
            if task.status != TaskStatus::Completed {
                continue;
            }
            let (task_id, uploaded) = (task.id.clone(), spec.uploaded);
            if let Err(why) = self.begin(task, spec).await {
                let _ = self.queue.set_seeding(&task_id, false, uploaded).await;
                self.say(&task_id, ShareState::Idle(Some(why))).await;
            }
        }
    }

    /// A download finished: its torrent is shared if the rules say so.
    pub(super) async fn finished(self: &Arc<Self>, task: &DownloadTask) {
        if task.torrent.is_none() || !self.rules().after_download {
            return;
        }
        if let Err(why) = self.share(&task.id).await {
            self.say(&task.id, ShareState::Idle(Some(why))).await;
        }
    }

    /// Share a finished torrent's files from where they are. They are
    /// checked first, and only what matches is shared.
    pub(super) async fn share(self: &Arc<Self>, task_id: &str) -> Result<(), String> {
        let (task, spec) = self.finished_torrent(task_id).await?;
        if self.lock().contains_key(task_id) {
            return Ok(());
        }
        // Written first: a share that ends at once writes its end after it.
        let uploaded = spec.uploaded;
        let noted = self.queue.set_seeding(task_id, true, uploaded).await;
        noted.map_err(|e| e.to_string())?;
        if let Err(why) = self.begin(task, spec).await {
            let _ = self.queue.set_seeding(task_id, false, uploaded).await;
            return Err(why);
        }
        Ok(())
    }

    async fn begin(self: &Arc<Self>, task: DownloadTask, spec: TorrentSpec) -> Result<(), String> {
        let preview = self.torrents.kept_preview(&spec.info_hash).await;
        let preview = preview.map_err(|e| e.to_string())?;
        let chosen = |index: usize| {
            spec.selected
                .as_ref()
                .is_none_or(|selected| selected.contains(&index))
        };
        let size = preview
            .files
            .iter()
            .filter(|file| chosen(file.index))
            .map(|file| file.length)
            .sum();

        let uploaded = Arc::new(AtomicU64::new(spec.uploaded));
        let run = self.runs.fetch_add(1, Ordering::Relaxed);
        let task_id = task.id.clone();
        // Held over the spawn: the work can't end before it is listed.
        let mut running = self.lock();
        let work = tokio::spawn({
            let (seeder, uploaded) = (Arc::clone(self), Arc::clone(&uploaded));
            async move {
                let why = seeder
                    .share_until_it_ends(&task, &spec, size, &uploaded)
                    .await;
                // On its own, so that a stop which arrives now can't cut a
                // line of the event log in half.
                tokio::spawn(async move {
                    if !seeder.ended(&task.id, run) {
                        return;
                    }
                    let uploaded = uploaded.load(Ordering::Relaxed);
                    let _ = seeder.queue.set_seeding(&task.id, false, uploaded).await;
                    seeder.say(&task.id, ShareState::Idle(Some(why))).await;
                });
            }
        });
        let uploaded = Some(uploaded);
        let listed = Running {
            run,
            work,
            uploaded,
        };
        running.insert(task_id, listed);
        Ok(())
    }

    /// Why the sharing ended, when nobody stopped it.
    async fn share_until_it_ends(
        &self,
        task: &DownloadTask,
        spec: &TorrentSpec,
        size: u64,
        uploaded: &AtomicU64,
    ) -> String {
        let before = spec.uploaded;
        let (reports, mut reported) = mpsc::channel(8);
        let sharing = self.torrents.seed(spec, &task.output_path, reports);
        tokio::pin!(sharing);
        let mut noted = (Instant::now(), before);
        loop {
            tokio::select! {
                ended = &mut sharing => return match ended {
                    Ok(()) => "This torrent was started again, so this copy of it is no longer shared".to_string(),
                    Err(e) => e.to_string(),
                },
                Some(report) = reported.recv() => {
                    let total = before.saturating_add(report.uploaded_bytes);
                    uploaded.store(total, Ordering::Relaxed);
                    self.say(&task.id, share_state(&report, total, size)).await;
                    // A ratio already passed when sharing was asked for is
                    // not a reason to refuse it.
                    let passed = self.rules().ratio.filter(|ratio| {
                        let stop_at = (size as f64 * f64::from(*ratio)) as u64;
                        before < stop_at && total >= stop_at
                    });
                    if let Some(ratio) = passed {
                        return format!(
                            "Uploaded {ratio} times its size: sharing stopped, as set in Settings"
                        );
                    }
                    if total > noted.1 && noted.0.elapsed() >= NOTE_EVERY {
                        noted = (Instant::now(), total);
                        let _ = self.queue.set_seeding(&task.id, true, total).await;
                    }
                }
            }
        }
    }

    /// Stop sharing a torrent, or checking it. Its files and its task stay.
    pub(super) async fn stop(&self, task_id: &str) {
        if let Some(uploaded) = self.halt(task_id).await {
            let _ = self.queue.set_seeding(task_id, false, uploaded).await;
        }
        self.say(task_id, ShareState::Idle(None)).await;
    }

    /// Hash a finished torrent's files again and say which still match.
    pub(super) async fn recheck(self: &Arc<Self>, task_id: &str) -> Result<(), String> {
        let (task, spec) = self.finished_torrent(task_id).await?;
        let run = self.runs.fetch_add(1, Ordering::Relaxed);
        let mut running = self.lock();
        match running.get(task_id) {
            Some(Running { uploaded: None, .. }) => return Ok(()),
            Some(_) => {
                return Err(
                    "Stop sharing this torrent first: sharing checks its files when it starts"
                        .to_string(),
                )
            }
            None => {}
        }
        let work = tokio::spawn({
            let seeder = Arc::clone(self);
            async move {
                let (reports, mut reported) = mpsc::channel(8);
                let checking = seeder.torrents.check(&spec, &task.output_path, reports);
                tokio::pin!(checking);
                let found = loop {
                    tokio::select! {
                        found = &mut checking => break found,
                        Some(report) = reported.recv() => {
                            let state = ShareState::Checking {
                                done: report.checked_bytes,
                                total: report.total_bytes,
                                sharing: false,
                            };
                            seeder.say(&task.id, state).await;
                        }
                    }
                };
                if !seeder.ended(&task.id, run) {
                    return;
                }
                let state = match found {
                    Ok(found) => ShareState::Checked(found),
                    // A download of the same torrent owns it, from before
                    // the check or since.
                    Err(crate::torrent::TorrentError::AlreadyActive) => ShareState::Idle(Some(
                        "This torrent is being downloaded again, so its files were not checked"
                            .to_string(),
                    )),
                    Err(e) => ShareState::Idle(Some(e.to_string())),
                };
                seeder.say(&task.id, state).await;
            }
        });
        let listed = Running {
            run,
            work,
            uploaded: None,
        };
        running.insert(task_id.to_string(), listed);
        Ok(())
    }

    /// Delete the files a finished torrent downloaded, then remove its task.
    /// Returns how many files were deleted. If one can't be deleted the
    /// task stays, not shared.
    pub(super) async fn delete_files(&self, task_id: &str) -> Result<usize, String> {
        let (task, spec) = self.finished_torrent(task_id).await?;
        // Which files are its own is in its file list and nowhere else.
        let preview = self
            .torrents
            .kept_preview(&spec.info_hash)
            .await
            .map_err(|_| {
                "Rustloader no longer has this torrent's file list, so it can't tell which files \
             are its own. Delete them in Finder"
                    .to_string()
            })?;
        let files: Vec<String> = preview
            .files
            .iter()
            .filter(|file| {
                spec.selected
                    .as_ref()
                    .is_none_or(|selected| selected.contains(&file.index))
            })
            .map(|file| file.path.clone())
            .collect();
        self.stop(task_id).await;
        let (root, single_file) = (task.output_path.clone(), preview.single_file);
        let deleted = tokio::task::spawn_blocking(move || {
            crate::torrent::library::delete_placed(&root, single_file, &files)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Couldn't delete this torrent's files: {e}"))?;
        // Out of the session and off the list; its file list goes with it.
        self.queue
            .remove_task(task_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(deleted)
    }

    /// A task left the list: its work ends with it, and nothing is written.
    pub(super) async fn removed(&self, task_id: &str) {
        self.halt(task_id).await;
    }

    /// Tasks left the list together.
    pub(super) async fn cleared(&self) {
        let tasks = self.queue.get_all_tasks().await;
        let listed: HashSet<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
        let gone: Vec<String> = self
            .lock()
            .keys()
            .filter(|task_id| !listed.contains(task_id.as_str()))
            .cloned()
            .collect();
        for task_id in gone {
            self.halt(&task_id).await;
        }
    }

    /// End a task's work and wait until it is gone. `Some`: it was a share,
    /// and this is what the task has uploaded.
    async fn halt(&self, task_id: &str) -> Option<u64> {
        let running = self.lock().remove(task_id)?;
        running.work.abort();
        let _ = running.work.await;
        running
            .uploaded
            .map(|uploaded| uploaded.load(Ordering::Relaxed))
    }

    /// Take a task's work off the list as it ends. `false`: it was stopped,
    /// or started again, and what follows an end is not this run's to do.
    fn ended(&self, task_id: &str, run: u64) -> bool {
        let mut running = self.lock();
        let this = running.get(task_id).is_some_and(|listed| listed.run == run);
        if this {
            running.remove(task_id);
        }
        this
    }

    async fn finished_torrent(&self, task_id: &str) -> Result<(DownloadTask, TorrentSpec), String> {
        let tasks = self.queue.get_all_tasks().await;
        let task = tasks
            .into_iter()
            .find(|task| task.id == task_id)
            .ok_or_else(|| "This torrent is no longer in the list".to_string())?;
        match (&task.status, task.torrent.clone()) {
            (TaskStatus::Completed, Some(spec)) => Ok((task, spec)),
            (_, Some(_)) => Err("This torrent has not finished downloading".to_string()),
            _ => Err("This download is not a torrent".to_string()),
        }
    }

    async fn say(&self, task_id: &str, state: ShareState) {
        let task_id = task_id.to_string();
        let _ = self
            .events
            .send(BackendEvent::TorrentShare { task_id, state })
            .await;
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn share_state(report: &Seeding, uploaded: u64, size: u64) -> ShareState {
    match &report.checked {
        None => ShareState::Checking {
            done: report.checked_bytes,
            total: report.total_bytes,
            sharing: true,
        },
        Some(checked) => ShareState::Seeding {
            uploaded,
            size,
            speed: report.upload_speed,
            peers: report.peers,
            changed: checked.changed.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::{DownloadConfig, DownloadEngine};
    use crate::queue::EventLog;
    use crate::torrent::engine::tests::{in_session, spec, Seed};
    use crate::torrent::EngineConfig;
    use crate::utils::{FileOrganizer, MetadataManager, OrganizationSettings};
    use std::net::Ipv4Addr;

    /// The first of a task's states that `pick` takes.
    async fn next<T>(
        said: &mut mpsc::Receiver<BackendEvent>,
        what: &str,
        mut pick: impl FnMut(ShareState) -> Option<T>,
    ) -> T {
        let found = async {
            loop {
                let BackendEvent::TorrentShare { state, .. } = said.recv().await.expect("event")
                else {
                    continue;
                };
                if let Some(found) = pick(state) {
                    return found;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(60), found)
            .await
            .unwrap_or_else(|_| panic!("{what}: not in 60 s"))
    }

    fn uploaded_when_shared(state: ShareState) -> Option<u64> {
        match state {
            ShareState::Seeding { uploaded, .. } => Some(uploaded),
            _ => None,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    async fn a_finished_torrent_is_shared_by_the_rules_and_again_after_a_restart() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = TorrentEngine::new(EngineConfig {
            state_dir: root.path().join("torrents"),
            discovery: false,
            listen: Some((Ipv4Addr::LOCALHOST, 0).into()),
            initial_peers: vec![seed.session.listen_addr().expect("the seed listens")],
        });
        let log = Arc::new(EventLog::new(root.path()).await.expect("event log"));
        let queue = QueueManager::new(
            2,
            DownloadEngine::new(DownloadConfig::default()),
            FileOrganizer {
                base_dir: root.path().join("not-used"),
                settings: OrganizationSettings::default(),
            },
            MetadataManager::new(root.path()),
            log,
        )
        .with_torrents(Arc::clone(&engine));
        let queue = Arc::new(queue);
        let scheduler = tokio::spawn({
            let queue = Arc::clone(&queue);
            async move { queue.start().await }
        });
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let whole = spec(&preview, None);
        let task = DownloadTask::for_torrent(&preview, whole.clone(), &root.path().join("Saved"));
        let id = task.id.clone();
        queue.add_task(task).await.expect("add");
        let listed = || async {
            let tasks = queue.get_all_tasks().await;
            tasks
                .into_iter()
                .find(|task| task.id == id)
                .expect("listed")
        };
        let mut done = listed().await;
        for _ in 0..1200 {
            if done.status == TaskStatus::Completed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            done = listed().await;
        }
        assert_eq!(done.status, TaskStatus::Completed);
        // From here on the only copy to download from is this one.
        seed.session.stop().await;

        // Unless the rules say so, a finished torrent is not shared.
        let (events, mut said) = mpsc::channel(1000);
        let rules = SeedingRules::default();
        let seeder = Seeder::new(Arc::clone(&queue), Arc::clone(&engine), events, rules);
        seeder.finished(&done).await;
        assert!(seeder.lock().is_empty());
        assert_eq!(in_session(&engine), 0);

        // With the rule on it is, until it has uploaded half its size.
        seeder.set_rules(SeedingRules {
            after_download: true,
            ratio: Some(0.5),
            upload_limit: None,
        });
        seeder.finished(&done).await;
        next(&mut said, "sharing", uploaded_when_shared).await;
        assert!(listed().await.torrent.is_some_and(|spec| spec.seeding));
        let other = tempfile::tempdir().expect("tempdir");
        let second = TorrentEngine::new(EngineConfig {
            state_dir: other.path().join("state"),
            discovery: false,
            listen: None,
            initial_peers: vec![engine.listen_addr().expect("this one listens")],
        });
        second.open_file(&seed.torrent).await.expect("open");
        let copying = tokio::spawn({
            let (second, whole, into) = (
                Arc::clone(&second),
                whole.clone(),
                other.path().join("copy"),
            );
            let (quiet, _rx) = mpsc::channel(1000);
            async move { second.download(&whole, &into, quiet).await }
        });
        let why = next(&mut said, "the stop at the ratio", |state| match state {
            ShareState::Idle(why) => why,
            _ => None,
        })
        .await;
        assert!(why.contains("0.5 times its size"), "{why}");
        copying.abort();
        let stopped = listed().await.torrent.expect("a torrent");
        assert!(!stopped.seeding);
        assert!(stopped.uploaded >= preview.total_bytes / 2, "{stopped:?}");
        assert!(seeder.lock().is_empty());

        // Marked as shared when the app closed, it is shared again when it
        // opens, counting on from what it had uploaded; the ratio it has
        // already passed does not stop it.
        queue
            .set_seeding(&id, true, stopped.uploaded)
            .await
            .expect("marked");
        let (events, mut said) = mpsc::channel(1000);
        let rules = SeedingRules {
            ratio: Some(0.5),
            ..Default::default()
        };
        let reopened = Seeder::new(Arc::clone(&queue), Arc::clone(&engine), events, rules);
        reopened.restore().await;
        let uploaded = next(&mut said, "sharing again", uploaded_when_shared).await;
        assert_eq!(uploaded, stopped.uploaded);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(listed().await.torrent.is_some_and(|spec| spec.seeding));

        // Stopped by hand: written down, and out of the session.
        reopened.stop(&id).await;
        assert!(listed().await.torrent.is_some_and(|spec| !spec.seeding));
        for _ in 0..200 {
            if in_session(&engine) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(in_session(&engine), 0);
        scheduler.abort();
        for engine in [engine, second] {
            engine.shutdown().await;
        }
    }
}
