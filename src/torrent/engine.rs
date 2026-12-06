//! The app's one BitTorrent session, and the downloads that run in it.
//!
//! A queue task that names a torrent awaits [`TorrentEngine::download`] like
//! any other download. Dropping that future (Pause, Cancel, Remove, Quit)
//! takes the torrent out of the session and closes its files. Its data and
//! its kept file list stay, and the next call hashes every piece of that
//! data before it downloads the rest. A finished torrent's file list is kept
//! too, for [`TorrentEngine::check`] and [`TorrentEngine::seed`], which read
//! its files where the library holds them and never write to them.
//! [`TorrentEngine::forget`] drops the kept file list.
//!
//! The engine has a pause of its own, and Rustloader doesn't use it: in
//! librqbit 9.1.0 a pause that lands as a piece completes leaves that piece
//! neither held nor asked for again, so the resumed torrent stays one piece
//! short for good; and a pause that lands as the check of existing data
//! ends is lost, so the torrent goes on downloading with nobody watching.

use super::{
    input, placed::Placed, preview::RawFile, MagnetLink, TorrentError, TorrentPhase,
    TorrentPreview, TorrentProgress,
};
use crate::downloader::{DownloadProgress, DownloadStatus};
use librqbit::{
    api::TorrentIdOrHash, dht::DhtPersistenceConfig, limits::LimitsConfig,
    storage::StorageFactoryExt, AddTorrent, AddTorrentOptions, AddTorrentResponse,
    DhtSessionConfig, ListenerMode, ListenerOptions, ManagedTorrent, Session, SessionOptions,
    TorrentStats, TorrentStatsState,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::warn;

/// How long a magnet link may wait for a peer to send the file list.
const METADATA_TIMEOUT: Duration = Duration::from_secs(120);

/// I-3: progress about once a second.
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

/// Open files left to the rest of the app: its own downloads, the database,
/// and a socket for every peer (128 a torrent at most).
const RESERVED_OPEN_FILES: usize = 2048;

/// What a queue task keeps to find its torrent again. It is written to the
/// event log, so it stays small: the metadata itself is kept by the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentSpec {
    /// The v1 info-hash: 40 lowercase hex digits.
    pub info_hash: String,
    /// The magnet link it came from: the way back to the file list if the
    /// kept copy is gone.
    #[serde(default)]
    pub magnet: Option<String>,
    /// The files to download, by their place in the torrent. `None`: all.
    #[serde(default)]
    pub selected: Option<Vec<usize>>,
    /// Its finished files are shared with other peers, and will be again
    /// after a restart.
    #[serde(default)]
    pub seeding: bool,
    /// Bytes uploaded while sharing, up to the last time sharing ended in
    /// order.
    #[serde(default)]
    pub uploaded: u64,
}

/// What a finished download left in its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    /// One file and no folder of its own.
    pub single_file: bool,
    /// The selected files, complete and verified, by their path inside the
    /// folder. Anything else in the folder is a stub of a file left out.
    pub files: Vec<String>,
}

/// What a second look at a finished torrent's files found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// Downloaded files that are whole and match the torrent.
    pub intact: usize,
    /// Downloaded files that do not: gone, another length, or holding a
    /// piece whose hash is wrong. By their path inside the torrent.
    pub changed: Vec<String>,
    /// Pieces that could not be checked: they reach into a file that is not
    /// there (one that was not downloaded, or one of `changed` that is gone).
    /// The downloaded bytes in them are neither confirmed nor refuted.
    pub unchecked_pieces: u32,
}

/// A finished torrent in the session, uploaded from where its files are.
#[derive(Debug, Clone, PartialEq)]
pub struct Seeding {
    /// What the check of its files found. `None` while the check runs.
    pub checked: Option<Checked>,
    /// Bytes hashed so far, of `total_bytes`.
    pub checked_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    /// Bytes per second.
    pub upload_speed: f64,
    /// Peers connected now.
    pub peers: u32,
}

/// How the session reaches the network, and where it keeps its state.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// A folder of the app's own for the metadata of queued torrents and the
    /// DHT's list of nodes. Never a download folder (I-12).
    pub state_dir: PathBuf,
    /// DHT, trackers and local peer discovery. Tests turn them off.
    pub discovery: bool,
    /// Where peers can connect to. `None`: outgoing connections only.
    pub listen: Option<SocketAddr>,
    /// Peers every torrent starts with. Tests build a loopback swarm with it.
    pub initial_peers: Vec<SocketAddr>,
}

impl EngineConfig {
    /// The public network: discovery on, a port of the system's choice.
    pub fn new(state_dir: PathBuf) -> Self {
        Self {
            state_dir,
            discovery: true,
            listen: Some((Ipv6Addr::UNSPECIFIED, 0).into()),
            initial_peers: Vec::new(),
        }
    }
}

/// The verified bytes of one file of a running torrent
/// ([`TorrentEngine::stream`]).
pub struct FileReader(Box<dyn ReadSeek>);

// The engine does not export the name of its reader's type.
trait ReadSeek: tokio::io::AsyncRead + tokio::io::AsyncSeek + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncSeek + Send + Unpin> ReadSeek for T {}

impl tokio::io::AsyncRead for FileReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.0).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncSeek for FileReader {
    fn start_seek(
        mut self: std::pin::Pin<&mut Self>,
        position: std::io::SeekFrom,
    ) -> std::io::Result<()> {
        std::pin::Pin::new(&mut *self.0).start_seek(position)
    }

    fn poll_complete(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        std::pin::Pin::new(&mut *self.0).poll_complete(cx)
    }
}

struct Entry {
    handle: Arc<ManagedTorrent>,
    /// Which `download` call owns the torrent. A later call takes it over,
    /// and the pause an earlier one left behind then does nothing.
    epoch: u64,
    folder: PathBuf,
    selected: HashSet<usize>,
    files: usize,
    /// A finished torrent read from the library (`check`, `seed`), not a
    /// download. A download of the same torrent takes its place.
    placed: bool,
}

pub struct TorrentEngine {
    config: EngineConfig,
    /// Started by the first torrent, not by the app: no port is opened and
    /// no node is contacted until the user adds one.
    session: tokio::sync::OnceCell<Arc<Session>>,
    /// One at a time: start, stop, forget.
    ops: tokio::sync::Mutex<()>,
    torrents: Mutex<HashMap<String, Entry>>,
    epochs: AtomicU64,
    /// Bytes per second for all uploads together. 0: no limit.
    upload_limit: AtomicU32,
}

impl TorrentEngine {
    pub fn new(config: EngineConfig) -> Arc<Self> {
        Arc::new(Self {
            config,
            session: tokio::sync::OnceCell::new(),
            ops: tokio::sync::Mutex::new(()),
            torrents: Mutex::new(HashMap::new()),
            epochs: AtomicU64::new(0),
            upload_limit: AtomicU32::new(0),
        })
    }

    /// Describe a `.torrent` file's bytes. No network, nothing kept. Peer
    /// supplied metadata goes through here too, so both get the same checks.
    pub fn inspect(bytes: &[u8]) -> Result<TorrentPreview, TorrentError> {
        Self::read(bytes).map(|(preview, _)| preview)
    }

    /// The checked description of a torrent, and the torrent written again
    /// with only what Rustloader keeps of it: the trackers the description
    /// lists, and the info dictionary byte for byte (so the same info-hash).
    /// The session is given this form alone: it announces to no tracker the
    /// preview didn't show.
    fn read(bytes: &[u8]) -> Result<(TorrentPreview, Vec<u8>), TorrentError> {
        if bytes.len() as u64 > input::MAX_TORRENT_FILE_BYTES {
            return Err(TorrentError::TorrentFileTooLarge(bytes.len() as u64));
        }
        let info = input::dict_value(bytes, b"info");
        let has = |key: &[u8]| info.and_then(|info| input::dict_value(info, key));
        let v2 = has(b"meta version") == Some(b"i2e");
        if v2 && has(b"pieces").is_none() {
            return Err(TorrentError::V2Only);
        }
        let meta = librqbit::torrent_from_bytes(bytes)
            .map_err(|e| TorrentError::BadTorrentFile(e.to_string()))?;
        let info_hash = meta.info_hash.as_string();
        let trackers = meta
            .iter_announce()
            .filter_map(|tracker| std::str::from_utf8(tracker.as_ref()).ok())
            .filter(|tracker| input::is_tracker(tracker))
            .take(input::MAX_TRACKERS)
            .map(str::to_string)
            .collect();
        let info = meta
            .info
            .data
            .validate()
            .map_err(|e| TorrentError::BadTorrentFile(e.to_string()))?;
        // One hash for each piece its size needs. Without this a few bytes
        // could claim a large file in pieces of one byte, and the check
        // after Download would count millions of them.
        let hashes = info.info().pieces.as_ref().len() as u64;
        if hashes != 20 * u64::from(info.lengths().total_pieces()) {
            return Err(TorrentError::BadTorrentFile(
                "its list of pieces doesn't match its size".into(),
            ));
        }
        // The engine counts 16 KiB blocks in 32 bits, piece by piece
        // (`Lengths::total_chunks`). From 64 TiB, or a little less in pieces
        // that are not whole blocks, the count wraps, and the engine panics
        // on a block it then can't find.
        let lengths = info.lengths();
        let blocks = u64::from(lengths.total_pieces() - 1)
            * u64::from(lengths.default_chunks_per_piece())
            + u64::from(lengths.chunks_per_piece(lengths.last_piece_id()));
        if blocks > u64::from(u32::MAX) {
            return Err(TorrentError::BadTorrentFile(
                "it is larger than Rustloader can download".into(),
            ));
        }
        let raw: Vec<RawFile> = info
            .iter_file_details()
            .map(|file| RawFile {
                components: file.filename.to_vec(),
                length: file.len,
                padding: file.attrs().padding,
            })
            .collect();
        let mut preview = TorrentPreview::new(
            info_hash,
            info.name().as_deref(),
            info.info().files.is_none(),
            &raw,
            info.info().piece_length,
            trackers,
            info.info().private,
        )?;
        preview.hybrid = v2;

        let info: &[u8] = meta.info.raw_bytes.as_ref();
        let mut kept = Vec::with_capacity(info.len() + 4096);
        kept.push(b'd');
        if !preview.trackers.is_empty() {
            kept.extend_from_slice(b"13:announce-listl");
            for tracker in &preview.trackers {
                kept.extend_from_slice(format!("l{}:{tracker}e", tracker.len()).as_bytes());
            }
            kept.push(b'e');
        }
        kept.extend_from_slice(b"4:info");
        kept.extend_from_slice(info);
        kept.push(b'e');
        Ok((preview, kept))
    }

    /// Describe a `.torrent` file and keep it for the download that follows.
    pub async fn open_file(&self, bytes: &[u8]) -> Result<TorrentPreview, TorrentError> {
        let (preview, kept) = Self::read(bytes)?;
        self.keep(&preview.info_hash, &kept).await?;
        Ok(preview)
    }

    /// The kept description of a torrent a queue task still names.
    pub async fn kept_preview(&self, info_hash: &str) -> Result<TorrentPreview, TorrentError> {
        let bytes = self
            .kept(info_hash)
            .await?
            .ok_or(TorrentError::MetadataGone)?;
        // A file under this name that describes another torrent is not it.
        Self::inspect(&bytes).and_then(|preview| {
            if preview.info_hash.eq_ignore_ascii_case(info_hash) {
                Ok(preview)
            } else {
                Err(TorrentError::MetadataGone)
            }
        })
    }

    /// Ask peers for a magnet link's file list, and keep it. Dropping the
    /// future stops the search.
    pub async fn resolve_magnet(
        &self,
        magnet: &MagnetLink,
    ) -> Result<TorrentPreview, TorrentError> {
        let session = self.session().await?;
        let options = AddTorrentOptions {
            list_only: true,
            initial_peers: self.initial_peers(),
            ..Default::default()
        };
        let listed = tokio::time::timeout(
            METADATA_TIMEOUT,
            session.add_torrent(AddTorrent::from_url(magnet.link.as_str()), Some(options)),
        )
        .await
        .map_err(|_| TorrentError::NoMetadata(METADATA_TIMEOUT.as_secs()))?
        .map_err(|e| TorrentError::BadTorrentFile(root_cause(&e)))?;
        let AddTorrentResponse::ListOnly(listed) = listed else {
            return Err(TorrentError::AlreadyActive);
        };
        let (preview, kept) = Self::read(&listed.torrent_bytes)?;
        if preview.info_hash != magnet.info_hash {
            return Err(TorrentError::BadTorrentFile(
                "the file list a peer sent is for another torrent".into(),
            ));
        }
        self.keep(&preview.info_hash, &kept).await?;
        Ok(preview)
    }

    /// Download the torrent's selected files into `folder`, reporting about
    /// once a second, until every selected piece is there and verified.
    /// The torrent then leaves the session; `folder` holds the files, and
    /// stubs of the files that were not selected.
    pub async fn download(
        self: &Arc<Self>,
        spec: &TorrentSpec,
        folder: &Path,
        progress: mpsc::Sender<DownloadProgress>,
    ) -> Result<Downloaded, TorrentError> {
        let bytes = match self.kept(&spec.info_hash).await? {
            Some(bytes) => bytes,
            None => {
                let link = spec.magnet.as_deref().ok_or(TorrentError::MetadataGone)?;
                let _ =
                    progress.try_send(report(0, 0, 0.0, phase(TorrentPhase::ResolvingMetadata)));
                self.resolve_magnet(&input::parse_magnet(link)?).await?;
                self.kept(&spec.info_hash)
                    .await?
                    .ok_or(TorrentError::MetadataGone)?
            }
        };
        // Read again, not trusted as kept: the file sat on disk in between.
        let (preview, bytes) = Self::read(&bytes)?;
        if preview.info_hash != spec.info_hash {
            return Err(TorrentError::MetadataGone);
        }
        let selected = selection(&preview, spec.selected.as_deref())?;
        let done = Downloaded {
            single_file: preview.single_file,
            files: preview
                .files
                .iter()
                .filter(|file| selected.contains(&file.index))
                .map(|file| file.path.clone())
                .collect(),
        };

        // Armed before the torrent is in the session: from here on, dropping
        // this future at any point takes the torrent out again.
        let mut stop = StopOnDrop {
            engine: Arc::clone(self),
            info_hash: preview.info_hash.clone(),
            epoch: self.epochs.fetch_add(1, Ordering::Relaxed) + 1,
            stopped: Arc::new(AtomicBool::new(false)),
            armed: true,
        };
        // In a task of its own, which runs to its end: the engine's add,
        // dropped half-way, can leave a torrent in the session that nothing
        // here knows of.
        let handle = tokio::spawn({
            let (engine, folder) = (Arc::clone(self), folder.to_path_buf());
            let (epoch, stopped) = (stop.epoch, Arc::clone(&stop.stopped));
            async move {
                engine
                    .start(&preview, bytes, &selected, &folder, epoch, &stopped)
                    .await
            }
        })
        .await
        .map_err(|e| TorrentError::Engine(e.to_string()))??;
        Self::follow(&handle, &progress).await?;
        // Out of the session before the guard is let go: a finished torrent
        // left there would upload with nobody watching. Its file list is
        // kept for as long as its task is listed: `check` and `seed` read it.
        self.leave(&stop.info_hash, stop.epoch).await;
        stop.armed = false;
        Ok(done)
    }

    /// Hash a finished torrent's files where they are and say which still
    /// match. `root` is what the download left in the library: the
    /// torrent's folder, or its one file. Nothing is written, and no peer,
    /// tracker or DHT node is contacted. `report` gets the bytes hashed so
    /// far about once a second.
    pub async fn check(
        self: &Arc<Self>,
        spec: &TorrentSpec,
        root: &Path,
        report: mpsc::Sender<Seeding>,
    ) -> Result<Checked, TorrentError> {
        self.placed(spec, root, false, report).await
    }

    /// Upload a finished torrent's files from where they are, until this
    /// future is dropped. Only pieces that passed the check at the start are
    /// uploaded; the files are never written to, and a file that changes
    /// while it is shared ends the sharing with [`TorrentError::Changed`].
    /// It ends with `Ok` if a download, a check or another share of the same
    /// torrent takes its place.
    pub async fn seed(
        self: &Arc<Self>,
        spec: &TorrentSpec,
        root: &Path,
        report: mpsc::Sender<Seeding>,
    ) -> Result<(), TorrentError> {
        self.placed(spec, root, true, report).await.map(|_| ())
    }

    /// All uploads together, in bytes per second. `None`: no limit.
    pub fn set_upload_limit(&self, bytes_per_second: Option<u32>) {
        let limit = bytes_per_second.unwrap_or(0);
        self.upload_limit.store(limit, Ordering::Relaxed);
        if let Some(session) = self.session.get() {
            session.ratelimits.set_upload_bps(NonZeroU32::new(limit));
        }
    }

    async fn placed(
        self: &Arc<Self>,
        spec: &TorrentSpec,
        root: &Path,
        seed: bool,
        report: mpsc::Sender<Seeding>,
    ) -> Result<Checked, TorrentError> {
        let bytes = self
            .kept(&spec.info_hash)
            .await?
            .ok_or(TorrentError::MetadataGone)?;
        let (preview, bytes) = Self::read(&bytes)?;
        if preview.info_hash != spec.info_hash {
            return Err(TorrentError::MetadataGone);
        }
        let selected = selection(&preview, spec.selected.as_deref())?;
        let places = preview.files.iter().map(|file| file.index + 1).max();
        let mut files: Vec<Option<(PathBuf, u64)>> = vec![None; places.unwrap_or(0)];
        for file in preview
            .files
            .iter()
            .filter(|file| selected.contains(&file.index))
        {
            let path = match preview.single_file {
                true => root.to_path_buf(),
                false => root.join(&file.path),
            };
            files[file.index] = Some((path, file.length));
        }
        let open: Vec<bool> = files.iter().map(Option::is_some).collect();
        let placed = tokio::task::spawn_blocking(move || Placed::open(&files))
            .await
            .map_err(|e| TorrentError::Engine(e.to_string()))?;

        let mut stop = StopOnDrop {
            engine: Arc::clone(self),
            info_hash: preview.info_hash.clone(),
            epoch: self.epochs.fetch_add(1, Ordering::Relaxed) + 1,
            stopped: Arc::new(AtomicBool::new(false)),
            armed: true,
        };
        let handle = tokio::spawn({
            let (engine, root, placed) = (Arc::clone(self), root.to_path_buf(), placed.clone());
            let (hash, epoch, stopped) = (
                preview.info_hash.clone(),
                stop.epoch,
                Arc::clone(&stop.stopped),
            );
            async move {
                engine
                    .start_placed(&hash, bytes, placed, &root, seed, epoch, &stopped)
                    .await
            }
        })
        .await
        .map_err(|e| TorrentError::Engine(e.to_string()))??;

        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        let mut checked: Option<Checked> = None;
        loop {
            tick.tick().await;
            // A download of the same torrent has taken its place.
            if !self.owns(&stop.info_hash, stop.epoch) {
                stop.armed = false;
                return gave_way(seed, checked);
            }
            if placed.changed() {
                return Err(TorrentError::Changed);
            }
            let stats = handle.stats();
            let mut seeding = Seeding {
                checked: checked.clone(),
                checked_bytes: stats.progress_bytes.min(stats.total_bytes),
                total_bytes: stats.total_bytes,
                uploaded_bytes: stats.uploaded_bytes,
                upload_speed: 0.0,
                peers: 0,
            };
            match stats.state {
                TorrentStatsState::Error => {
                    return Err(TorrentError::Engine(
                        stats.error.unwrap_or_else(|| "unknown error".into()),
                    ));
                }
                TorrentStatsState::Initializing { .. } => {}
                TorrentStatsState::Paused | TorrentStatsState::Live => {
                    if checked.is_none() {
                        let layout = handle
                            .with_metadata(|metadata| {
                                let files = metadata.file_infos.iter();
                                files
                                    .map(|file| {
                                        (file.offset_in_torrent, file.len, file.attrs.padding)
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .map_err(|e| TorrentError::Engine(root_cause(&e)))?;
                        let found =
                            compare(&preview, &layout, &open, &placed, &stats.file_progress);
                        if !seed {
                            self.leave(&stop.info_hash, stop.epoch).await;
                            stop.armed = false;
                            return Ok(found);
                        }
                        // Nothing of it is as it was downloaded.
                        if found.intact == 0 {
                            return Err(TorrentError::Changed);
                        }
                        checked = Some(found);
                        seeding.checked = checked.clone();
                    }
                    if let Some(live) = &stats.live {
                        seeding.upload_speed = live.upload_speed.mbps * 1024.0 * 1024.0;
                        seeding.peers = live.snapshot.peer_stats.live;
                    }
                }
            }
            if checked.is_some() {
                seeding.checked_bytes = seeding.total_bytes;
            }
            let _ = report.try_send(seeding);
        }
    }

    /// A reader over one selected file of a torrent that is downloading. It
    /// gives only bytes of pieces that have been verified: a read of a piece
    /// that is not there yet waits for it, and the engine fetches the pieces
    /// after the reader's place before the rest. It ends with an error when
    /// the torrent leaves the session.
    pub async fn stream(&self, info_hash: &str, file: usize) -> Result<FileReader, TorrentError> {
        let handle = {
            let running = self.lock();
            let entry = running.get(info_hash).ok_or(TorrentError::NotRunning)?;
            if !entry.selected.contains(&file) {
                return Err(TorrentError::NotSelected);
            }
            Arc::clone(&entry.handle)
        };
        handle
            .stream(file)
            .await
            .map(|reader| FileReader(Box::new(reader)))
            .map_err(|e| TorrentError::Engine(root_cause(&e)))
    }

    /// Take a torrent out of the session and drop its kept metadata. Its
    /// files stay. For a task that finished, was cancelled or was removed.
    pub async fn forget(&self, info_hash: &str) {
        let _one = self.ops.lock().await;
        self.take_out(info_hash).await;
        if let Ok(path) = self.kept_path(info_hash) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    /// Take the download of a torrent into `folder` out of the session,
    /// waiting until its files are closed. Its kept metadata stays, and so
    /// does anything else the session holds of the torrent: for an
    /// unfinished task that leaves while another task of the same torrent is
    /// listed.
    pub async fn stop_download(&self, info_hash: &str, folder: &Path) {
        let _one = self.ops.lock().await;
        let its_own = self
            .lock()
            .get(info_hash)
            .is_some_and(|entry| !entry.placed && entry.folder == folder);
        if its_own {
            self.take_out(info_hash).await;
        }
    }

    /// For a finished torrent whose task is gone: out of the session if it is
    /// shared or checked there, and its kept metadata dropped. A download of
    /// the same torrent that is running is left alone, with its metadata.
    pub async fn forget_finished(&self, info_hash: &str) {
        let _one = self.ops.lock().await;
        if self
            .lock()
            .get(info_hash)
            .is_some_and(|entry| !entry.placed)
        {
            return;
        }
        self.take_out(info_hash).await;
        if let Ok(path) = self.kept_path(info_hash) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }

    /// Delete kept metadata no task names any more: what a preview that was
    /// never started left behind.
    pub async fn sweep(&self, in_use: &HashSet<String>) {
        let Ok(mut entries) = tokio::fs::read_dir(&self.config.state_dir).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let kept = path.extension().is_some_and(|ext| ext == "torrent");
            let named = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| in_use.contains(stem));
            if kept && !named {
                let _ = tokio::fs::remove_file(path).await;
            }
        }
    }

    /// Stop the session: peers, trackers, DHT. For the app's quit.
    pub async fn shutdown(&self) {
        if let Some(session) = self.session.get() {
            session.stop().await;
        }
    }

    /// Where peers can reach this session, once it runs.
    pub fn listen_addr(&self) -> Option<SocketAddr> {
        self.session.get().and_then(|session| session.listen_addr())
    }

    async fn session(&self) -> Result<&Arc<Session>, TorrentError> {
        self.session
            .get_or_try_init(|| async {
                tokio::fs::create_dir_all(&self.config.state_dir)
                    .await
                    .map_err(|e| disk("Rustloader's torrent folder can't be made", &e))?;
                let discovery = self.config.discovery;
                let options = SessionOptions {
                    dht: discovery.then(|| DhtSessionConfig {
                        bootstrap_addrs: None,
                        port: None,
                        persistence: Some(DhtPersistenceConfig {
                            dump_interval: None,
                            config_filename: Some(self.config.state_dir.join("dht.json")),
                        }),
                    }),
                    disable_trackers: !discovery,
                    disable_local_service_discovery: !discovery,
                    // The queue's event log is the record of what to download (I-4, I-6).
                    persistence: None,
                    // TCP only, as the engine's own default: its uTP is not yet called stable.
                    listen: self.config.listen.map(|listen_addr| ListenerOptions {
                        mode: ListenerMode::TcpOnly,
                        listen_addr,
                        ..Default::default()
                    }),
                    client_name_and_version: Some(
                        concat!("Rustloader ", env!("CARGO_PKG_VERSION")).to_string(),
                    ),
                    // No proxy and no bind device: the patched tracker client
                    // would not use them (patches/librqbit-tracker-comms/PATCHED.md).
                    ratelimits: LimitsConfig {
                        upload_bps: NonZeroU32::new(self.upload_limit.load(Ordering::Relaxed)),
                        download_bps: None,
                    },
                    ..Default::default()
                };
                // Every torrent names its own folder; this one is never written to.
                Session::new_with_opts(self.config.state_dir.join("unused"), options)
                    .await
                    .map_err(|e| TorrentError::Engine(root_cause(&e)))
            })
            .await
    }

    /// Put a finished torrent in the session over its files in the library,
    /// wanting nothing: paused once it is checked (`seed` false), or live.
    #[allow(clippy::too_many_arguments)]
    async fn start_placed(
        &self,
        info_hash: &str,
        bytes: Vec<u8>,
        placed: Placed,
        root: &Path,
        seed: bool,
        epoch: u64,
        stopped: &AtomicBool,
    ) -> Result<Arc<ManagedTorrent>, TorrentError> {
        let _one = self.ops.lock().await;
        if stopped.load(Ordering::Relaxed) {
            return Err(TorrentError::Engine("it was stopped as it started".into()));
        }
        // A download of it owns the torrent; an older check or share gives
        // way to this one.
        let downloading = self
            .lock()
            .get(info_hash)
            .is_some_and(|entry| !entry.placed);
        if downloading {
            return Err(TorrentError::AlreadyActive);
        }
        self.take_out(info_hash).await;
        let session = self.session().await?;
        let open: usize = self.lock().values().map(|entry| entry.files).sum();
        let files = placed.open_files();
        if open + files > open_file_budget() {
            return Err(TorrentError::TooManyOpenFiles {
                open,
                wanted: files,
            });
        }
        let unused = self.config.state_dir.join("unused");
        let options = AddTorrentOptions {
            paused: !seed,
            // Nothing is wanted, so nothing is ever asked of a peer; and the
            // storage refuses every write (`Placed`).
            only_files: Some(Vec::new()),
            overwrite: true,
            output_folder: Some(unused.to_string_lossy().into_owned()),
            storage_factory: Some(placed.boxed()),
            initial_peers: self.initial_peers().filter(|_| seed),
            ..Default::default()
        };
        let added = session
            .add_torrent(AddTorrent::from_bytes(bytes), Some(options))
            .await
            .map_err(|e| TorrentError::Engine(root_cause(&e)))?;
        let handle = match added {
            AddTorrentResponse::Added(_, handle)
            | AddTorrentResponse::AlreadyManaged(_, handle) => handle,
            AddTorrentResponse::ListOnly(_) => {
                return Err(TorrentError::Engine("the torrent was only listed".into()))
            }
        };
        self.lock().insert(
            info_hash.to_string(),
            Entry {
                handle: Arc::clone(&handle),
                epoch,
                folder: root.to_path_buf(),
                selected: HashSet::new(),
                files,
                placed: true,
            },
        );
        Ok(handle)
    }

    /// Put the torrent in the session for the run `epoch`, or take over the
    /// one that a run of the same task, dropped a moment ago, still has there.
    async fn start(
        &self,
        preview: &TorrentPreview,
        bytes: Vec<u8>,
        selected: &HashSet<usize>,
        folder: &Path,
        epoch: u64,
        stopped: &AtomicBool,
    ) -> Result<Arc<ManagedTorrent>, TorrentError> {
        let _one = self.ops.lock().await;
        // Read under the lock: the stop of this run waits for the same lock,
        // so it either finds the torrent here or keeps it from being added.
        if stopped.load(Ordering::Relaxed) {
            return Err(TorrentError::Engine("it was stopped as it started".into()));
        }
        let session = self.session().await?;
        let existing = match self.lock().get_mut(&preview.info_hash) {
            // A download takes the place of a check or of sharing.
            Some(entry) if entry.placed => None,
            Some(entry) if entry.folder != folder => return Err(TorrentError::AlreadyActive),
            Some(entry) if entry.selected == *selected => {
                entry.epoch = epoch;
                Some(Arc::clone(&entry.handle))
            }
            // The same task with another selection: added again below. The
            // engine can change a selection in place, but not while it
            // checks the data, and not once the torrent has finished.
            _ => None,
        };
        if let Some(handle) = existing {
            return Ok(handle);
        }
        self.take_out(&preview.info_hash).await;
        let open: usize = self.lock().values().map(|entry| entry.files).sum();

        if open + preview.files.len() > open_file_budget() {
            return Err(TorrentError::TooManyOpenFiles {
                open,
                wanted: preview.files.len(),
            });
        }
        if let Some(conflict) = crate::utils::bundle_paths::download_dir_conflict(folder) {
            return Err(TorrentError::Disk(conflict));
        }
        let Some(folder_text) = folder.to_str() else {
            return Err(TorrentError::Disk(format!(
                "The download folder {} has a name that isn't text",
                folder.display()
            )));
        };
        tokio::fs::create_dir_all(folder)
            .await
            .map_err(|e| disk("The torrent's folder can't be made", &e))?;
        let mut only_files: Vec<usize> = selected.iter().copied().collect();
        only_files.sort_unstable();
        let options = AddTorrentOptions {
            // The folder is this task's own: what is in it is this torrent's
            // earlier data, and the engine hashes all of it before using it.
            overwrite: true,
            only_files: Some(only_files),
            output_folder: Some(folder_text.to_string()),
            initial_peers: self.initial_peers(),
            ..Default::default()
        };
        let added = session
            .add_torrent(AddTorrent::from_bytes(bytes), Some(options))
            .await
            .map_err(|e| TorrentError::Engine(root_cause(&e)))?;
        let (id, handle) = match added {
            AddTorrentResponse::Added(id, handle)
            | AddTorrentResponse::AlreadyManaged(id, handle) => (id, handle),
            AddTorrentResponse::ListOnly(_) => {
                return Err(TorrentError::Engine("the torrent was only listed".into()))
            }
        };
        if let Err(clash) = distinct_files(folder, preview) {
            let _ = session.delete(TorrentIdOrHash::Id(id), false).await;
            return Err(clash);
        }
        self.lock().insert(
            preview.info_hash.clone(),
            Entry {
                handle: Arc::clone(&handle),
                epoch,
                folder: folder.to_path_buf(),
                selected: selected.clone(),
                files: preview.files.len(),
                placed: false,
            },
        );
        Ok(handle)
    }

    /// Report the torrent's progress until its selected files are complete.
    /// The engine is looked at once per `PROGRESS_EVERY`, so a state that
    /// lasts less (a quick check of what is on disk) may never be reported.
    async fn follow(
        handle: &ManagedTorrent,
        progress: &mpsc::Sender<DownloadProgress>,
    ) -> Result<(), TorrentError> {
        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        loop {
            tick.tick().await;
            let (update, complete) = Self::progress_of(handle.stats())?;
            // A full channel loses one report, not the download.
            let _ = progress.try_send(update);
            if complete {
                return Ok(());
            }
        }
    }

    /// One report from the engine's figures, and whether the selected files
    /// are complete.
    fn progress_of(stats: TorrentStats) -> Result<(DownloadProgress, bool), TorrentError> {
        let mut torrent = TorrentProgress {
            uploaded_bytes: stats.uploaded_bytes,
            file_bytes: stats.file_progress.clone(),
            ..phase(TorrentPhase::Verifying)
        };
        let mut speed = 0.0;
        match stats.state {
            TorrentStatsState::Error => {
                return Err(TorrentError::Engine(
                    stats.error.unwrap_or_else(|| "unknown error".into()),
                ));
            }
            TorrentStatsState::Live => {
                if let Some(live) = &stats.live {
                    speed = live.download_speed.mbps * 1024.0 * 1024.0;
                    torrent.upload_speed = live.upload_speed.mbps * 1024.0 * 1024.0;
                    torrent.peers = live.snapshot.peer_stats.live;
                    torrent.known_peers = live.snapshot.peer_stats.seen;
                }
                torrent.phase = if torrent.peers == 0 && !stats.finished {
                    TorrentPhase::WaitingForPeers
                } else {
                    TorrentPhase::Downloading
                };
            }
            // Hashing what is on disk.
            TorrentStatsState::Initializing { .. } => {}
            // Rustloader never pauses a torrent inside the session.
            TorrentStatsState::Paused => {
                return Err(TorrentError::Engine(
                    "it was paused inside the engine".into(),
                ));
            }
        }
        let live = matches!(stats.state, TorrentStatsState::Live);
        let mut update = report(stats.total_bytes, stats.progress_bytes, speed, torrent);
        if live {
            update.status = DownloadStatus::Downloading;
        }
        Ok((update, live && stats.finished))
    }

    /// Take the torrent out of the session if the run `epoch` still owns
    /// it. Its data and its kept file list stay.
    async fn leave(&self, info_hash: &str, epoch: u64) {
        let _one = self.ops.lock().await;
        if self.owns(info_hash, epoch) {
            self.take_out(info_hash).await;
        }
    }

    /// For a caller that holds `ops`.
    async fn take_out(&self, info_hash: &str) {
        let entry = self.lock().remove(info_hash);
        if let (Some(entry), Some(session)) = (entry, self.session.get()) {
            if let Err(e) = session
                .delete(TorrentIdOrHash::Id(entry.handle.id()), false)
                .await
            {
                warn!("Torrent {info_hash} did not leave the session cleanly: {e:#}");
            }
        }
    }

    fn owns(&self, info_hash: &str, epoch: u64) -> bool {
        self.lock()
            .get(info_hash)
            .is_some_and(|entry| entry.epoch == epoch)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.torrents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn initial_peers(&self) -> Option<Vec<SocketAddr>> {
        (!self.config.initial_peers.is_empty()).then(|| self.config.initial_peers.clone())
    }

    fn kept_path(&self, info_hash: &str) -> Result<PathBuf, TorrentError> {
        let hex = info_hash.len() == 40 && info_hash.bytes().all(|b| b.is_ascii_hexdigit());
        if !hex {
            return Err(TorrentError::MetadataGone);
        }
        Ok(self
            .config
            .state_dir
            .join(format!("{}.torrent", info_hash.to_ascii_lowercase())))
    }

    async fn keep(&self, info_hash: &str, bytes: &[u8]) -> Result<(), TorrentError> {
        let path = self.kept_path(info_hash)?;
        let failed = |e: std::io::Error| disk("The torrent's file list can't be saved", &e);
        tokio::fs::create_dir_all(&self.config.state_dir)
            .await
            .map_err(failed)?;
        // Whole or not at all: a cut file would fail every later start.
        let part = path.with_extension("part");
        tokio::fs::write(&part, bytes).await.map_err(failed)?;
        tokio::fs::rename(&part, &path).await.map_err(failed)
    }

    async fn kept(&self, info_hash: &str) -> Result<Option<Vec<u8>>, TorrentError> {
        let path = self.kept_path(info_hash)?;
        match tokio::task::spawn_blocking(move || input::read_torrent_file(&path)).await {
            Ok(Ok(bytes)) => Ok(Some(bytes)),
            Ok(Err(TorrentError::TorrentFileTooLarge(size))) => {
                Err(TorrentError::TorrentFileTooLarge(size))
            }
            _ => Ok(None),
        }
    }
}

/// Takes the torrent out of the session when the download's future is
/// dropped unfinished.
struct StopOnDrop {
    engine: Arc<TorrentEngine>,
    info_hash: String,
    epoch: u64,
    /// Set first, so a start that hasn't reached the session yet never does.
    stopped: Arc<AtomicBool>,
    armed: bool,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.stopped.store(true, Ordering::Relaxed);
        // No runtime: the process is ending, and the session with it.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let engine = Arc::clone(&self.engine);
            let info_hash = std::mem::take(&mut self.info_hash);
            let epoch = self.epoch;
            runtime.spawn(async move { engine.leave(&info_hash, epoch).await });
        }
    }
}

/// What a check or a share answers when a download of the same torrent took
/// its place. A share ends quietly. A check that had not finished has found
/// nothing, and must not be read as "nothing is wrong".
fn gave_way(seed: bool, checked: Option<Checked>) -> Result<Checked, TorrentError> {
    match checked {
        None if !seed => Err(TorrentError::AlreadyActive),
        found => Ok(found.unwrap_or_default()),
    }
}

/// Which of a finished torrent's downloaded files still match it. `layout`
/// is every file of the torrent (where it starts, its length, whether it is
/// padding), `open` the ones that were downloaded, `have` the verified bytes
/// of each after the engine's check.
fn compare(
    preview: &TorrentPreview,
    layout: &[(u64, u64, bool)],
    open: &[bool],
    placed: &Placed,
    have: &[u64],
) -> Checked {
    let there = placed.present();
    let is = |flags: &[bool], file: usize| flags.get(file).copied().unwrap_or(false);
    let (expected, unchecked_pieces) = checkable(layout, u64::from(preview.piece_length), &there);
    let mut found = Checked {
        unchecked_pieces,
        ..Checked::default()
    };
    for file in preview.files.iter().filter(|file| is(open, file.index)) {
        let whole = is(&there, file.index)
            && have.get(file.index).copied().unwrap_or(0) >= expected[file.index];
        match whole {
            true => found.intact += 1,
            false => found.changed.push(file.path.clone()),
        }
    }
    found
}

/// For each file, the bytes of it in pieces a check can verify: pieces that
/// touch no file missing from disk. And how many pieces touch both a file
/// that is there and one that is not.
fn checkable(layout: &[(u64, u64, bool)], piece: u64, there: &[bool]) -> (Vec<u64>, u32) {
    let mut expected = vec![0u64; layout.len()];
    let total = layout.last().map_or(0, |(at, len, _)| at + len);
    let is_there = |file: usize| there.get(file).copied().unwrap_or(false);
    let (mut unchecked, mut first, mut start) = (0, 0, 0);
    while piece > 0 && start < total {
        let end = (start + piece).min(total);
        while first < layout.len() && layout[first].0 + layout[first].1 <= start {
            first += 1;
        }
        let touching = || {
            (first..layout.len())
                .take_while(|&file| layout[file].0 < end)
                .filter(|&file| layout[file].1 > 0)
        };
        if touching().all(|file| layout[file].2 || is_there(file)) {
            for file in touching() {
                let (at, len, _) = layout[file];
                expected[file] += end.min(at + len) - start.max(at);
            }
        } else if touching().any(is_there) {
            unchecked += 1;
        }
        start = end;
    }
    (expected, unchecked)
}

fn phase(phase: TorrentPhase) -> TorrentProgress {
    TorrentProgress {
        phase,
        peers: 0,
        known_peers: 0,
        upload_speed: 0.0,
        uploaded_bytes: 0,
        file_bytes: Vec::new(),
    }
}

fn report(total: u64, done: u64, speed: f64, torrent: TorrentProgress) -> DownloadProgress {
    let mut progress = DownloadProgress::new(total, 0);
    progress.update(done, speed);
    progress.torrent = Some(torrent);
    progress
}

/// The files to download: the ones asked for that the torrent has.
fn selection(
    preview: &TorrentPreview,
    wanted: Option<&[usize]>,
) -> Result<HashSet<usize>, TorrentError> {
    let all: HashSet<usize> = preview.files.iter().map(|file| file.index).collect();
    let selected = match wanted {
        None => all,
        Some(wanted) => wanted
            .iter()
            .copied()
            .filter(|index| all.contains(index))
            .collect(),
    };
    if selected.is_empty() {
        return Err(TorrentError::NothingSelected);
    }
    Ok(selected)
}

/// Every file of the torrent must be its own plain file on this disk. Two
/// names the volume holds as one (letter case, or two spellings of one
/// accented letter) would have the torrent write over itself.
fn distinct_files(folder: &Path, preview: &TorrentPreview) -> Result<(), TorrentError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mut seen: HashMap<(u64, u64), &str> = HashMap::new();
        for file in &preview.files {
            let Ok(meta) = std::fs::symlink_metadata(folder.join(&file.path)) else {
                continue;
            };
            if !meta.is_file() {
                return Err(TorrentError::UnsafePath(format!(
                    "\"{}\" is not a plain file in the download folder",
                    file.path
                )));
            }
            if let Some(other) = seen.insert((meta.dev(), meta.ino()), &file.path) {
                return Err(TorrentError::UnsafePath(format!(
                    "\"{other}\" and \"{}\" are one file on this disk",
                    file.path
                )));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (folder, preview);
    Ok(())
}

/// How many files torrents may hold open, after raising the process's limit
/// as far as macOS lets it go. A Mac app starts with 256, and the engine
/// keeps one file open for every file of every torrent in the session.
fn open_file_budget() -> usize {
    #[cfg(unix)]
    let limit = {
        // The most macOS grants through setrlimit (OPEN_MAX).
        const WANTED: libc::rlim_t = 10_240;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: both calls only read or write the struct they are given.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
                limit.rlim_cur = 256;
            } else if limit.rlim_cur < WANTED {
                let raised = libc::rlimit {
                    rlim_cur: WANTED.min(limit.rlim_max),
                    rlim_max: limit.rlim_max,
                };
                if libc::setrlimit(libc::RLIMIT_NOFILE, &raised) == 0 {
                    limit = raised;
                }
            }
        }
        usize::try_from(limit.rlim_cur).unwrap_or(usize::MAX)
    };
    #[cfg(not(unix))]
    let limit = 8192usize;
    limit.saturating_sub(RESERVED_OPEN_FILES).max(limit / 4)
}

fn disk(what: &str, error: &std::io::Error) -> TorrentError {
    TorrentError::Disk(format!("{what}: {error}"))
}

/// The innermost message of an engine error: the part that names the fault.
fn root_cause(error: &anyhow::Error) -> String {
    error.root_cause().to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_hybrid_torrent_is_read_by_its_v1_part_and_a_v2_only_one_is_named() {
        let mut hybrid =
            b"d4:infod6:lengthi1e12:meta versioni2e4:name1:a12:piece lengthi16384e6:pieces20:"
                .to_vec();
        hybrid.extend_from_slice(&[7; 20]);
        hybrid.extend_from_slice(b"ee");
        let preview = TorrentEngine::inspect(&hybrid).expect("hybrid");
        assert!(preview.hybrid);
        assert_eq!((preview.name.as_str(), preview.total_bytes), ("a", 1));

        let plain = String::from_utf8_lossy(&hybrid).replace("12:meta versioni2e", "");
        // Lossy text would mangle real hashes; these are all the byte 7.
        let preview = TorrentEngine::inspect(plain.as_bytes()).expect("v1");
        assert!(!preview.hybrid);

        let mut v2 = b"d4:infod9:file treed1:ad0:d6:lengthi1e11:pieces root32:".to_vec();
        v2.extend_from_slice(&[7; 32]);
        v2.extend_from_slice(b"eee12:meta versioni2e4:name1:a12:piece lengthi16384eee");
        assert_eq!(TorrentEngine::inspect(&v2), Err(TorrentError::V2Only));
    }

    #[test]
    fn a_selection_keeps_only_files_the_torrent_has_and_is_never_empty() {
        let raw = [
            RawFile {
                components: vec!["a".into()],
                length: 1,
                padding: false,
            },
            RawFile {
                components: vec![".pad".into(), "1".into()],
                length: 1,
                padding: true,
            },
            RawFile {
                components: vec!["b".into()],
                length: 1,
                padding: false,
            },
        ];
        let preview =
            TorrentPreview::new("ab".repeat(20), Some("t"), false, &raw, 1, vec![], false)
                .expect("preview");
        assert_eq!(selection(&preview, None), Ok(HashSet::from([0, 2])));
        // 1 is padding, 7 isn't there.
        assert_eq!(
            selection(&preview, Some(&[2, 1, 7])),
            Ok(HashSet::from([2]))
        );
        assert_eq!(
            selection(&preview, Some(&[1, 7])),
            Err(TorrentError::NothingSelected)
        );
    }

    #[test]
    fn the_open_file_budget_leaves_room_for_the_rest_of_the_app() {
        let budget = open_file_budget();
        assert!(budget >= 64, "{budget}");
        // Twice gives the same answer: raising the limit is idempotent.
        assert_eq!(budget, open_file_budget());
    }

    #[test]
    fn the_session_is_given_only_the_trackers_the_preview_lists() {
        let mut torrent = b"d8:announce20:ws://socket.example/13:announce-listl".to_vec();
        for tracker in [
            "ws://socket.example/",
            "http://192.168.1.1/apply.cgi?reboot=1",
            "udp://127.0.0.1:6969",
        ] {
            torrent.extend_from_slice(format!("l{}:{tracker}e", tracker.len()).as_bytes());
        }
        for i in 0..150 {
            let tracker = format!("udp://t{i}.example:6969/announce");
            torrent.extend_from_slice(format!("l{}:{tracker}e", tracker.len()).as_bytes());
        }
        let info =
            b"d6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaae";
        torrent.extend_from_slice(b"e7:comment4:spam4:info");
        torrent.extend_from_slice(info);
        torrent.extend_from_slice(b"8:url-listl23:http://10.0.0.1/a.txt?xee");

        let (preview, kept) = TorrentEngine::read(&torrent).expect("read");
        assert_eq!(preview.trackers.len(), input::MAX_TRACKERS);
        assert_eq!(preview.trackers[0], "udp://t0.example:6969/announce");

        let given = librqbit::torrent_from_bytes(&kept).expect("the kept form parses");
        let announced: Vec<&str> = given
            .iter_announce()
            .map(|tracker| std::str::from_utf8(tracker.as_ref()).expect("utf-8"))
            .collect();
        assert_eq!(announced, preview.trackers);
        assert_eq!(given.info_hash.as_string(), preview.info_hash);
        assert_eq!(
            given.info_hash,
            librqbit::torrent_from_bytes(&torrent)
                .expect("parse")
                .info_hash
        );
        // Kept again, it is the same file: nothing is added on the way.
        assert_eq!(TorrentEngine::read(&kept).expect("again"), (preview, kept));

        // No tracker at all leaves the info dictionary alone in the file.
        let mut bare = b"d4:info".to_vec();
        bare.extend_from_slice(info);
        bare.push(b'e');
        assert_eq!(TorrentEngine::read(&bare).expect("bare").1, bare);
    }

    // ---- A loopback swarm: no tracker, no DHT, no public peer. ----

    use librqbit::{
        create_torrent, limits::LimitsConfig, spawn_utils::BlockingSpawner, CreateTorrentOptions,
    };
    use std::net::Ipv4Addr;
    use std::num::NonZeroU32;

    pub(crate) const BIG: usize = 6 * 1024 * 1024;
    pub(crate) const FILES: [(&str, usize); 3] = [
        ("video.bin", BIG),
        ("notes.txt", 70_000),
        ("sub/extra.bin", 300_123),
    ];

    /// Bytes that don't repeat, from a fixed seed.
    fn noise(len: usize, mut state: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(len + 8);
        while out.len() < len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.extend_from_slice(&state.to_le_bytes());
        }
        out.truncate(len);
        out
    }

    /// A folder of files and a session that seeds it on 127.0.0.1: `swarm`,
    /// holding `video.bin` (6 MiB), `notes.txt` and `sub/extra.bin`.
    pub(crate) struct Seed {
        dir: tempfile::TempDir,
        pub(crate) session: Arc<Session>,
        pub(crate) torrent: Vec<u8>,
        pub(crate) magnet: MagnetLink,
    }

    impl Seed {
        pub(crate) async fn new(upload_bps: Option<u32>) -> Self {
            Self::of(&FILES, None, upload_bps).await
        }

        /// `single`: the one of `files` to seed alone, as a single-file torrent.
        pub(crate) async fn of(
            files: &[(&str, usize)],
            single: Option<&str>,
            upload_bps: Option<u32>,
        ) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            for (seed, (name, len)) in files.iter().enumerate() {
                let path = dir.path().join(name);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
                std::fs::write(path, noise(*len, seed as u64 + 1)).expect("write");
            }
            let created = create_torrent(
                &single.map_or_else(|| dir.path().to_path_buf(), |file| dir.path().join(file)),
                CreateTorrentOptions {
                    name: single.is_none().then_some("swarm"),
                    piece_length: Some(16384),
                    ..Default::default()
                },
                &BlockingSpawner::new(1),
            )
            .await
            .expect("create torrent");
            let torrent = created.as_bytes().expect("bytes").to_vec();
            let magnet = input::parse_magnet(&created.as_magnet().to_string()).expect("magnet");
            Self::sharing(dir, torrent, magnet, upload_bps).await
        }

        /// `HYBRID_FILES` as a hybrid torrent.
        async fn hybrid() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let files: Vec<(&str, Vec<u8>)> = HYBRID_FILES
                .iter()
                .enumerate()
                .map(|(seed, (name, len))| (*name, noise(*len, seed as u64 + 1)))
                .collect();
            for (name, bytes) in &files {
                std::fs::write(dir.path().join(name), bytes).expect("write");
            }
            let (torrent, magnet) = hybrid_torrent(&files);
            let magnet = input::parse_magnet(&magnet).expect("magnet");
            Self::sharing(dir, torrent, magnet, None).await
        }

        /// A session that seeds the files in `dir` as `torrent` describes them.
        async fn sharing(
            dir: tempfile::TempDir,
            torrent: Vec<u8>,
            magnet: MagnetLink,
            upload_bps: Option<u32>,
        ) -> Self {
            let session = Session::new_with_opts(
                dir.path().to_path_buf(),
                SessionOptions {
                    dht: None,
                    disable_trackers: true,
                    disable_local_service_discovery: true,
                    persistence: None,
                    listen: Some(ListenerOptions {
                        mode: ListenerMode::TcpOnly,
                        listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                        ..Default::default()
                    }),
                    ratelimits: LimitsConfig {
                        upload_bps: upload_bps.and_then(NonZeroU32::new),
                        download_bps: None,
                    },
                    ..Default::default()
                },
            )
            .await
            .expect("seed session");
            let seeding = session
                .add_torrent(
                    AddTorrent::from_bytes(torrent.clone()),
                    Some(AddTorrentOptions {
                        overwrite: true,
                        output_folder: Some(dir.path().to_str().expect("utf-8").to_string()),
                        ..Default::default()
                    }),
                )
                .await
                .expect("seed add")
                .into_handle()
                .expect("seed handle");
            seeding.wait_until_initialized().await.expect("seed check");
            assert!(seeding.stats().finished, "the seed has every piece");
            Self {
                dir,
                session,
                torrent,
                magnet,
            }
        }

        /// An engine whose only peer is this seed, with its state in `root`.
        pub(crate) fn engine(&self, root: &Path) -> Arc<TorrentEngine> {
            TorrentEngine::new(EngineConfig {
                state_dir: root.join("state"),
                discovery: false,
                listen: None,
                initial_peers: vec![self.session.listen_addr().expect("the seed listens")],
            })
        }

        pub(crate) fn same(&self, folder: &Path, name: &str) -> bool {
            std::fs::read(folder.join(name)).ok() == std::fs::read(self.path(name)).ok()
        }

        /// The bytes of its files this seed has sent so far. It counts a
        /// block after writing it, so a peer can hold a block not counted yet.
        fn sent(&self) -> u64 {
            self.session.with_torrents(|torrents| {
                torrents
                    .map(|(_, torrent)| torrent.stats().uploaded_bytes)
                    .sum()
            })
        }

        /// The seed's own copy of a file.
        pub(crate) fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }
    }

    // ---- A hybrid torrent: BitTorrent v1 and v2 in one (BEP 52). ----

    const HYBRID_PIECE: usize = 32768;
    /// In a v2 file tree's order, by name. None ends on a piece.
    const HYBRID_FILES: [(&str, usize); 3] = [
        ("film.bin", 300_123),
        ("notes.txt", 70_000),
        ("readme.txt", 5_000),
    ];

    /// The root of a file's BitTorrent v2 hash tree: the SHA-256 of each
    /// 16 KiB block, zero for the leaves the file doesn't reach, and pairs
    /// hashed together up to one.
    fn pieces_root(bytes: &[u8]) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut layer: Vec<[u8; 32]> = bytes
            .chunks(16384)
            .map(|block| Sha256::digest(block).into())
            .collect();
        layer.resize(layer.len().next_power_of_two(), [0; 32]);
        while layer.len() > 1 {
            layer = layer
                .chunks(2)
                .map(|pair| Sha256::digest(pair.concat()).into())
                .collect();
        }
        layer[0]
    }

    fn hex(hash: &[u8]) -> String {
        hash.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A hybrid torrent of `files` (sorted by name) named `hybrid`, and its
    /// magnet link with both hashes. The info dictionary is laid out as
    /// BEP 52 asks: the v2 file tree with each file's hash root, and for v1
    /// the same files in the same order, a padding file after each but the
    /// last so that every file begins on a piece. The `piece layers` are
    /// left out: they lie outside the info dictionary, which is all
    /// Rustloader keeps of a torrent.
    fn hybrid_torrent(files: &[(&str, Vec<u8>)]) -> (Vec<u8>, String) {
        use sha1::Sha1;
        use sha2::{Digest, Sha256};
        let (mut tree, mut list, mut stream) = (Vec::new(), Vec::new(), Vec::new());
        for (at, (name, bytes)) in files.iter().enumerate() {
            let (len, named) = (bytes.len(), name.len());
            tree.extend_from_slice(
                format!("{named}:{name}d0:d6:lengthi{len}e11:pieces root32:").as_bytes(),
            );
            tree.extend_from_slice(&pieces_root(bytes));
            tree.extend_from_slice(b"ee");
            list.extend_from_slice(format!("d6:lengthi{len}e4:pathl{named}:{name}ee").as_bytes());
            stream.extend_from_slice(bytes);
            let pad = stream.len().next_multiple_of(HYBRID_PIECE) - stream.len();
            if pad > 0 && at + 1 < files.len() {
                let digits = pad.to_string().len();
                list.extend_from_slice(
                    format!("d4:attr1:p6:lengthi{pad}e4:pathl4:.pad{digits}:{pad}ee").as_bytes(),
                );
                stream.resize(stream.len() + pad, 0);
            }
        }
        let mut info = b"d9:file treed".to_vec();
        info.extend_from_slice(&tree);
        info.extend_from_slice(b"e5:filesl");
        info.extend_from_slice(&list);
        let hashes = 20 * stream.len().div_ceil(HYBRID_PIECE);
        info.extend_from_slice(
            format!(
                "e12:meta versioni2e4:name6:hybrid12:piece lengthi{HYBRID_PIECE}e6:pieces{hashes}:"
            )
            .as_bytes(),
        );
        for piece in stream.chunks(HYBRID_PIECE) {
            info.extend_from_slice(&Sha1::digest(piece));
        }
        info.push(b'e');
        let magnet = format!(
            "magnet:?xt=urn:btih:{}&xt=urn:btmh:1220{}",
            hex(&Sha1::digest(&info)),
            hex(&Sha256::digest(&info))
        );
        let mut torrent = b"d4:info".to_vec();
        torrent.extend_from_slice(&info);
        torrent.push(b'e');
        (torrent, magnet)
    }

    /// How many torrents the engine's session holds.
    pub(crate) fn in_session(engine: &TorrentEngine) -> usize {
        engine.session.get().map_or(0, |session| {
            session.with_torrents(|torrents| torrents.count())
        })
    }

    pub(crate) fn spec(preview: &TorrentPreview, names: Option<&[&str]>) -> TorrentSpec {
        TorrentSpec {
            info_hash: preview.info_hash.clone(),
            magnet: None,
            selected: names.map(|names| {
                preview
                    .files
                    .iter()
                    .filter(|file| names.contains(&file.path.as_str()))
                    .map(|file| file.index)
                    .collect()
            }),
            seeding: false,
            uploaded: 0,
        }
    }

    fn drain(reports: &mut mpsc::Receiver<DownloadProgress>) -> Vec<DownloadProgress> {
        std::iter::from_fn(|| reports.try_recv().ok()).collect()
    }

    async fn within<T>(what: &str, work: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(90), work)
            .await
            .unwrap_or_else(|_| panic!("{what}: not done in 90 s"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn selected_files_arrive_whole_and_the_torrent_then_leaves_the_session() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        assert_eq!(preview.name, "swarm");
        assert!(!preview.single_file && !preview.private);
        assert_eq!(preview.total_bytes as usize, BIG + 70_000 + 300_123);
        assert_eq!(preview.info_hash, seed.magnet.info_hash);

        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let (tx, mut rx) = mpsc::channel(1000);
        let wanted = spec(&preview, Some(&["video.bin", "notes.txt"]));
        within("download", engine.download(&wanted, &folder, tx))
            .await
            .expect("download");

        assert!(seed.same(&folder, "video.bin") && seed.same(&folder, "notes.txt"));
        // Not selected: at most the pieces it shares with its neighbours.
        assert!(!seed.same(&folder, "sub/extra.bin"));
        let reports = drain(&mut rx);
        let last = reports.last().expect("a report");
        assert_eq!(last.status, DownloadStatus::Downloading);
        assert_eq!(last.downloaded_bytes, last.total_bytes);
        // The two files, plus the rest of the pieces they share with the
        // file that was left out: a piece is fetched whole or not at all.
        let overhead = last.total_bytes as usize - (BIG + 70_000);
        assert!(overhead > 0 && overhead < 2 * 16384, "{overhead}");
        let torrent = last.torrent.as_ref().expect("torrent progress");
        assert_eq!(torrent.phase, TorrentPhase::Downloading);
        assert_eq!(torrent.file_bytes.len(), 3);

        assert!(engine.lock().is_empty(), "still in the engine's list");
        let session = engine.session.get().expect("session");
        assert_eq!(session.with_torrents(|torrents| torrents.count()), 0);
        // Its file list stays for a later check or for sharing, until the
        // task is removed.
        assert!(engine.kept_path(&preview.info_hash).expect("path").exists());
        // Nothing holds the folder any more.
        std::fs::remove_dir_all(root.path().join("Temp")).expect("remove");
        engine.shutdown().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hybrid_torrent_arrives_whole_by_its_v1_part_and_no_padding_is_written() {
        let seed = Seed::hybrid().await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        // Its magnet link names both hashes; the peer is asked by the v1 one.
        let preview = within("metadata", engine.resolve_magnet(&seed.magnet))
            .await
            .expect("resolve");
        assert_eq!(
            preview,
            TorrentEngine::inspect(&seed.torrent).expect("inspect")
        );
        assert!(preview.hybrid);
        let listed: Vec<(&str, usize)> = preview
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.length as usize))
            .collect();
        assert_eq!(listed, HYBRID_FILES);
        let real: usize = HYBRID_FILES.iter().map(|(_, len)| len).sum();
        assert_eq!(preview.total_bytes as usize, real);

        let folder = root.path().join("Temp").join("task-1").join("hybrid");
        let (tx, mut rx) = mpsc::channel(1000);
        within(
            "download",
            engine.download(&spec(&preview, None), &folder, tx),
        )
        .await
        .expect("download");
        for (name, _) in HYBRID_FILES {
            assert!(seed.same(&folder, name), "{name}");
        }
        let mut written: Vec<String> = std::fs::read_dir(&folder)
            .expect("folder")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .into_string()
                    .expect("name")
            })
            .collect();
        written.sort();
        assert_eq!(written, ["film.bin", "notes.txt", "readme.txt"]);
        let reports = drain(&mut rx);
        let last = reports.last().expect("a report");
        assert_eq!(last.downloaded_bytes, last.total_bytes);
        // The padding between the files is counted with their pieces: less
        // than a piece for each file but the last.
        let padding = last.total_bytes as usize - real;
        assert!(padding < 2 * HYBRID_PIECE, "{padding}");
        engine.shutdown().await;
        seed.session.stop().await;
    }

    /// libtorrent's own hybrid test torrent, from its public swarm: its
    /// smallest file of several pieces is downloaded by the v1 part, then its BitTorrent v2
    /// hash root is worked out here and compared with the one the torrent
    /// names. Prints what it saw. Run by hand:
    /// `cargo test --lib torrent::engine::tests::a_public_hybrid -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs the network and a public swarm"]
    async fn a_public_hybrid_torrent_matches_its_v2_hashes() {
        const ADDRESS: &str = "https://libtorrent.org/bittorrent-v2-hybrid-test.torrent";
        let bytes = input::fetch_torrent_file(ADDRESS).await.expect("its file");
        let root = tempfile::tempdir().expect("tempdir");
        let engine = TorrentEngine::new(EngineConfig::new(root.path().join("state")));
        let preview = engine.open_file(&bytes).await.expect("open");
        assert!(preview.hybrid);
        println!(
            "\"{}\": {} files, {} bytes, {} trackers, pieces of {}",
            preview.name,
            preview.files.len(),
            preview.total_bytes,
            preview.trackers.len(),
            preview.piece_length
        );
        // Of several pieces, so that its hash root is a tree and not one hash.
        let small = preview
            .files
            .iter()
            .filter(|file| file.length > 4 * u64::from(preview.piece_length))
            .min_by_key(|file| file.length)
            .expect("a file of several pieces");
        println!(
            "the smallest of several pieces: \"{}\", {} bytes",
            small.path, small.length
        );
        assert!(!small.path.contains('/'), "it lies in a folder");
        let tree = input::dict_value(&bytes, b"info")
            .and_then(|info| input::dict_value(info, b"file tree"))
            .and_then(|tree| input::dict_value(tree, small.path.as_bytes()))
            .and_then(|file| input::dict_value(file, b""))
            .and_then(|file| input::dict_value(file, b"pieces root"))
            .expect("its v2 hash root");
        let named = tree.strip_prefix(b"32:").expect("32 bytes");

        let folder = root.path().join("Temp").join("task-1").join(&preview.name);
        let wanted = spec(&preview, Some(&[small.path.as_str()]));
        let (tx, mut rx) = mpsc::channel(1000);
        let started = std::time::Instant::now();
        let give_up = tokio::time::Instant::now() + Duration::from_secs(600);
        {
            let download = engine.download(&wanted, &folder, tx);
            tokio::pin!(download);
            let mut said = std::time::Instant::now();
            loop {
                tokio::select! {
                    done = &mut download => { done.expect("the download"); break }
                    Some(report) = rx.recv() => {
                        if said.elapsed() > Duration::from_secs(5) {
                            said = std::time::Instant::now();
                            let torrent = report.torrent.expect("a torrent's report");
                            println!(
                                "  {:?}: {} of {} bytes, {:.0} B/s, {} of {} peers",
                                torrent.phase, report.downloaded_bytes, report.total_bytes,
                                report.speed, torrent.peers, torrent.known_peers
                            );
                        }
                    }
                    () = tokio::time::sleep_until(give_up) => panic!("not downloaded in 10 minutes"),
                }
            }
        }
        println!("downloaded and verified by v1 in {:.1?}", started.elapsed());
        let file = std::fs::read(folder.join(&small.path)).expect("the file");
        assert_eq!(file.len() as u64, small.length);
        let found = pieces_root(&file);
        println!("v2 hash root named {}, found {}", hex(named), hex(&found));
        assert_eq!(named, found);
        engine.shutdown().await;
    }

    #[test]
    fn a_check_that_gave_way_is_not_an_all_clear() {
        let found = Checked {
            intact: 2,
            ..Default::default()
        };
        assert_eq!(gave_way(false, None), Err(TorrentError::AlreadyActive));
        assert_eq!(gave_way(false, Some(found.clone())), Ok(found));
        // A share that gave way has nothing to report.
        assert_eq!(gave_way(true, None), Ok(Checked::default()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_that_sends_damaged_bytes_is_not_believed() {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        // The seed checked its files, then one changed on its disk: it sends
        // what lies there now, which no longer matches the torrent.
        let seed = Seed::new(None).await;
        let honest = std::fs::read(seed.path("notes.txt")).expect("read");
        let mut damaged = honest.clone();
        // Wherever the file's pieces begin, the piece that holds these bytes
        // holds none of the file's first 8 KiB.
        for byte in &mut damaged[35_000..35_016] {
            *byte ^= 0xff;
        }
        std::fs::write(seed.path("notes.txt"), &damaged).expect("damage");

        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let wanted = spec(&preview, Some(&["notes.txt"]));
        let notes = wanted.selected.as_ref().expect("one file")[0];
        {
            let (tx, _rx) = mpsc::channel(1000);
            let download = engine.download(&wanted, &folder, tx);
            tokio::pin!(download);
            // A player reads the file meanwhile: the honest pieces reach it,
            // the damaged one never does, however often the peer sends it.
            let playing = async {
                let mut reader = loop {
                    match engine.stream(&preview.info_hash, notes).await {
                        Ok(reader) => break reader,
                        Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                    }
                };
                let mut start = vec![0; 8192];
                reader.read_exact(&mut start).await.expect("the start");
                assert_eq!(start, honest[..8192]);
                reader
                    .seek(std::io::SeekFrom::Start(35_000))
                    .await
                    .expect("seek");
                let mut there = [0; 16];
                let read = reader.read_exact(&mut there);
                let given = tokio::time::timeout(Duration::from_secs(6), read).await;
                assert!(given.is_err(), "damaged bytes reached a player: {there:?}");
            };
            tokio::select! {
                ended = &mut download => panic!("finished from damaged bytes: {ended:?}"),
                () = within("the player's reads", playing) => {}
            }
        }

        // The seed's file is put right. The next call trusts nothing that
        // was written: it hashes the folder, fetches the piece again and
        // finishes with the torrent's own bytes.
        std::fs::write(seed.path("notes.txt"), &honest).expect("repair");
        let (tx, _rx) = mpsc::channel(1000);
        within("the download", engine.download(&wanted, &folder, tx))
            .await
            .expect("finished");
        assert_eq!(
            std::fs::read(folder.join("notes.txt")).expect("read"),
            honest
        );
        engine.shutdown().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_single_file_torrent_arrives_as_its_file() {
        let seed = Seed::of(&[("only.bin", 200_000)], Some("only.bin"), None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        assert!(preview.single_file);
        assert_eq!(
            (preview.name.as_str(), preview.total_bytes),
            ("only.bin", 200_000)
        );

        let folder = root.path().join("Temp").join("task-1").join("only.bin");
        let (tx, _rx) = mpsc::channel(1000);
        let done = within(
            "download",
            engine.download(&spec(&preview, None), &folder, tx),
        )
        .await
        .expect("download");
        assert!(done.single_file);
        assert_eq!(done.files, ["only.bin"]);
        assert!(seed.same(&folder, "only.bin"));

        // In the library it is the file itself, not a folder around it.
        let placed = super::super::library::into_library(&folder, "task-1", &preview.name, &done)
            .await
            .expect("placed");
        assert_eq!(placed, root.path().join("Torrents").join("only.bin"));
        assert!(seed.same(&root.path().join("Torrents"), "only.bin"));
        assert!(!root.path().join("Temp").join("task-1").exists());
        engine.shutdown().await;
        seed.session.stop().await;
    }

    /// Turn over one byte of `path`: its length stays, its time moves on.
    fn damage(path: &Path, at: u64) {
        use std::io::{Read, Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .expect("open");
        let mut byte = [0u8];
        file.seek(SeekFrom::Start(at)).expect("seek");
        file.read_exact(&mut byte).expect("read");
        file.seek(SeekFrom::Start(at)).expect("seek");
        file.write_all(&[!byte[0]]).expect("write");
        let later = std::time::SystemTime::now() + Duration::from_secs(2);
        file.set_modified(later).expect("time");
    }

    /// Every file under `dir` with its length, sorted.
    fn listing(dir: &Path) -> Vec<(PathBuf, u64)> {
        let mut found = Vec::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("read_dir").flatten() {
                let meta = entry.metadata().expect("metadata");
                match meta.is_dir() {
                    true => folders.push(entry.path()),
                    false => found.push((entry.path(), meta.len())),
                }
            }
        }
        found.sort();
        found
    }

    /// Download `names` (all for `None`) and move them to the library.
    async fn in_library(
        seed: &Seed,
        engine: &Arc<TorrentEngine>,
        root: &Path,
        names: Option<&[&str]>,
    ) -> (TorrentSpec, PathBuf) {
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let folder = root.join("Temp").join("task-1").join("swarm");
        let wanted = spec(&preview, names);
        let (tx, _rx) = mpsc::channel(1000);
        let done = within("download", engine.download(&wanted, &folder, tx))
            .await
            .expect("download");
        let placed = super::super::library::into_library(&folder, "task-1", &preview.name, &done)
            .await
            .expect("placed");
        (wanted, placed)
    }

    async fn check(engine: &Arc<TorrentEngine>, spec: &TorrentSpec, placed: &Path) -> Checked {
        let (tx, _rx) = mpsc::channel(1000);
        let found = within("check", engine.check(spec, placed, tx)).await;
        assert_eq!(in_session(engine), 0, "a check leaves nothing behind");
        found.expect("check")
    }

    #[tokio::test(flavor = "multi_thread")]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    async fn a_finished_torrent_is_checked_where_it_lies_and_nothing_is_written() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let (whole, placed) = in_library(&seed, &engine, root.path(), None).await;
        // From here on there is nobody to fetch anything from.
        seed.session.stop().await;
        let before = listing(&placed);
        assert_eq!(before.len(), 3);

        let found = check(&engine, &whole, &placed).await;
        assert_eq!(
            found,
            Checked {
                intact: 3,
                changed: Vec::new(),
                unchecked_pieces: 0
            }
        );

        // One byte in the middle of the film.
        damage(&placed.join("video.bin"), 3_000_000);
        let found = check(&engine, &whole, &placed).await;
        assert_eq!(
            (found.intact, found.changed.as_slice()),
            (2, &["video.bin".to_string()][..])
        );

        // A file cut short: it is named, and the files beside it are judged
        // by the pieces they don't share with it.
        let notes = std::fs::OpenOptions::new()
            .write(true)
            .open(placed.join("notes.txt"))
            .expect("open");
        notes.set_len(10).expect("cut");
        let found = check(&engine, &whole, &placed).await;
        assert_eq!(found.intact, 1);
        // In the torrent's own order of files, which is the order its folder
        // was listed in when it was made: that differs between file systems.
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let in_order: Vec<&str> = preview
            .files
            .iter()
            .map(|file| file.path.as_str())
            .filter(|path| *path != "sub/extra.bin")
            .collect();
        assert_eq!(found.changed, in_order);
        assert!((1..=2).contains(&found.unchecked_pieces), "{found:?}");

        // A file that is gone.
        std::fs::remove_file(placed.join("sub/extra.bin")).expect("rm");
        let found = check(&engine, &whole, &placed).await;
        assert_eq!((found.intact, found.changed.len()), (0, 3));

        // The checks repaired nothing and made nothing: one byte differs
        // from the seed's film, the cut file is 10 bytes, the third is gone.
        let mut after = before.clone();
        after.retain(|(path, _)| !path.ends_with("sub/extra.bin"));
        for (path, len) in &mut after {
            if path.ends_with("notes.txt") {
                *len = 10;
            }
        }
        assert_eq!(listing(&placed), after);
        assert!(!seed.same(&placed, "video.bin"));
        engine.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    async fn a_part_of_a_torrent_is_checked_by_the_pieces_that_lie_in_it() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let (part, placed) = in_library(&seed, &engine, root.path(), Some(&["notes.txt"])).await;
        seed.session.stop().await;
        assert_eq!(listing(&placed).len(), 1, "only the chosen file is there");

        // Whole, though the pieces at its two ends can't be hashed without
        // the files beside it.
        let found = check(&engine, &part, &placed).await;
        assert_eq!((found.intact, found.changed.len()), (1, 0));
        assert!((1..=2).contains(&found.unchecked_pieces), "{found:?}");

        // 35,000 bytes in is inside a piece that lies wholly in this file.
        damage(&placed.join("notes.txt"), 35_000);
        let found = check(&engine, &part, &placed).await;
        assert_eq!(
            (found.intact, found.changed.as_slice()),
            (0, &["notes.txt".to_string()][..])
        );
        assert_eq!(listing(&placed).len(), 1, "no file was made for the others");
        engine.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    async fn a_finished_torrent_is_shared_from_the_library_until_it_is_stopped_or_changes() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let peer = |state: PathBuf, listen: bool, peers: SocketAddr| {
            TorrentEngine::new(EngineConfig {
                state_dir: state,
                discovery: false,
                listen: listen.then(|| (Ipv4Addr::LOCALHOST, 0).into()),
                initial_peers: vec![peers],
            })
        };
        let seeds = seed.session.listen_addr().expect("the seed listens");
        let first = peer(root.path().join("state"), true, seeds);
        let (whole, placed) = in_library(&seed, &first, root.path(), None).await;
        seed.session.stop().await;
        let before = listing(&placed);

        let (tx, mut rx) = mpsc::channel(1000);
        let sharing = tokio::spawn({
            let (first, whole, placed) = (Arc::clone(&first), whole.clone(), placed.clone());
            async move { first.seed(&whole, &placed, tx).await }
        });
        let checked = within("the check before sharing", async {
            loop {
                match rx.recv().await.expect("a report") {
                    Seeding {
                        checked: Some(found),
                        ..
                    } => break found,
                    _ => continue,
                }
            }
        })
        .await;
        assert_eq!((checked.intact, checked.changed.len()), (3, 0));

        // A second peer, who knows only the first, gets every file from it.
        let shares = first.listen_addr().expect("the first peer listens");
        let other = tempfile::tempdir().expect("tempdir");
        let second = peer(other.path().join("state"), false, shares);
        let preview = second.open_file(&seed.torrent).await.expect("open");
        let copy = other.path().join("copy");
        let (quiet, _rx) = mpsc::channel(1000);
        within(
            "the second peer's download",
            second.download(&whole, &copy, quiet),
        )
        .await
        .expect("download");
        for file in &preview.files {
            assert_eq!(
                std::fs::read(copy.join(&file.path)).ok(),
                std::fs::read(placed.join(&file.path)).ok(),
                "{}",
                file.path
            );
        }
        let last = within("a report of the upload", async {
            loop {
                let report = rx.recv().await.expect("a report");
                if report.uploaded_bytes >= preview.total_bytes {
                    break report;
                }
            }
        })
        .await;
        assert_eq!(last.checked_bytes, last.total_bytes);
        assert_eq!(listing(&placed), before, "sharing wrote nothing");

        // The film changes while it is shared; a third peer asks for it.
        damage(&placed.join("video.bin"), 1_000_000);
        let third_root = tempfile::tempdir().expect("tempdir");
        let third = peer(third_root.path().join("state"), false, shares);
        third.open_file(&seed.torrent).await.expect("open");
        let asking = tokio::spawn({
            let (third, whole, into) = (
                Arc::clone(&third),
                whole.clone(),
                third_root.path().join("copy"),
            );
            let (quiet, _rx) = mpsc::channel(1000);
            async move { third.download(&whole, &into, quiet).await }
        });
        let ended = within("the end of sharing", sharing).await.expect("join");
        assert_eq!(ended, Err(TorrentError::Changed));
        within("the torrent to leave the session", async {
            while in_session(&first) > 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        asking.abort();
        // What the third peer got of the film is not the changed byte.
        let got = std::fs::read(third_root.path().join("copy/video.bin")).unwrap_or_default();
        let changed = std::fs::read(placed.join("video.bin")).expect("the film");
        assert!(got.get(1_000_000) != Some(&changed[1_000_000]) || got.is_empty());

        // Shared again, it is what still matches that is shared; and a
        // check takes the share's place: the newer of the two has the torrent.
        let (tx, mut rx) = mpsc::channel(1000);
        let sharing = tokio::spawn({
            let (first, whole, placed) = (Arc::clone(&first), whole.clone(), placed.clone());
            async move { first.seed(&whole, &placed, tx).await }
        });
        within("the second share's check", async {
            while rx.recv().await.expect("a report").checked.is_none() {}
        })
        .await;
        let found = check(&first, &whole, &placed).await;
        assert_eq!(
            (found.intact, found.changed.as_slice()),
            (2, &["video.bin".to_string()][..])
        );
        let ended = within("the end of the second share", sharing).await;
        assert_eq!(ended.expect("join"), Ok(()));
        for engine in [first, second, third] {
            engine.shutdown().await;
        }
    }

    /// The upload limit of Settings holds a share to its rate: shared at
    /// 1 MiB a second, the torrent's 6.4 MiB take a peer the seconds that
    /// rate needs. (The engine's limiter lets the first second's worth go
    /// at once.)
    #[tokio::test(flavor = "multi_thread")]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    async fn a_share_is_no_faster_than_its_upload_limit() {
        const LIMIT: u32 = 1024 * 1024;
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let peer = |state: PathBuf, listen: bool, peers: SocketAddr| {
            TorrentEngine::new(EngineConfig {
                state_dir: state,
                discovery: false,
                listen: listen.then(|| (Ipv4Addr::LOCALHOST, 0).into()),
                initial_peers: vec![peers],
            })
        };
        let seeds = seed.session.listen_addr().expect("the seed listens");
        let first = peer(root.path().join("state"), true, seeds);
        let (whole, placed) = in_library(&seed, &first, root.path(), None).await;
        seed.session.stop().await;

        first.set_upload_limit(Some(LIMIT));
        let (tx, mut rx) = mpsc::channel(1000);
        let sharing = tokio::spawn({
            let (first, whole, placed) = (Arc::clone(&first), whole.clone(), placed.clone());
            async move { first.seed(&whole, &placed, tx).await }
        });
        within("the check before sharing", async {
            while rx.recv().await.expect("a report").checked.is_none() {}
        })
        .await;

        let shares = first.listen_addr().expect("the first peer listens");
        let other = tempfile::tempdir().expect("tempdir");
        let second = peer(other.path().join("state"), false, shares);
        second.open_file(&seed.torrent).await.expect("open");
        let (quiet, _rx) = mpsc::channel(1000);
        let started = std::time::Instant::now();
        within(
            "the second peer's download",
            second.download(&whole, &other.path().join("copy"), quiet),
        )
        .await
        .expect("download");
        let took = started.elapsed();
        let total: usize = FILES.iter().map(|(_, size)| size).sum();
        let least = Duration::from_secs_f64(total as f64 / f64::from(LIMIT) - 1.5);
        assert!(
            took >= least,
            "{total} bytes at {LIMIT} bytes a second took {took:?}, less than {least:?}"
        );
        sharing.abort();
        for engine in [first, second] {
            engine.shutdown().await;
        }
    }

    #[test]
    fn a_piece_counts_for_a_file_only_if_every_file_it_touches_is_there() {
        // Four files of 10, 0, 25 and 5 bytes, then 4 of padding, pieces of 8:
        // [0,8) a  [8,16) a+c  [16,24) c  [24,32) c  [32,40) c+d  [40,44) pad
        let layout = [
            (0, 10, false),
            (10, 0, false),
            (10, 25, false),
            (35, 5, false),
            (40, 4, true),
        ];
        let all = [true, true, true, true, false];
        assert_eq!(checkable(&layout, 8, &all), (vec![10, 0, 25, 5, 4], 0));
        // Without the third file, the pieces it shares are left unchecked.
        let (expected, unchecked) = checkable(&layout, 8, &[true, true, false, true, false]);
        assert_eq!((expected, unchecked), (vec![8, 0, 0, 0, 4], 2));
        // Nothing there: nothing to check, nothing left unchecked.
        assert_eq!(checkable(&layout, 8, &[false; 5]), (vec![0, 0, 0, 0, 4], 0));
        assert_eq!(checkable(&[], 8, &[]), (vec![], 0));
        assert_eq!(checkable(&layout, 0, &all).1, 0);
    }

    #[test]
    fn a_private_torrent_is_read_as_one() {
        let private = b"d4:infod6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaa7:privatei1eee";
        assert!(TorrentEngine::inspect(private).expect("read").private);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_magnet_link_gets_its_file_list_from_a_peer_before_anything_is_written() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = within("metadata", engine.resolve_magnet(&seed.magnet))
            .await
            .expect("resolve");
        assert_eq!(
            preview,
            TorrentEngine::inspect(&seed.torrent).expect("inspect")
        );
        assert!(!root.path().join("state").join("unused").exists());

        // The kept copy is gone (say, a cleared data folder): the link is the way back.
        std::fs::remove_file(engine.kept_path(&preview.info_hash).expect("path")).expect("rm");
        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let (tx, mut rx) = mpsc::channel(1000);
        let mut wanted = spec(&preview, Some(&["notes.txt"]));
        assert_eq!(
            engine.download(&wanted, &folder, tx.clone()).await,
            Err(TorrentError::MetadataGone)
        );
        wanted.magnet = Some(seed.magnet.link.clone());
        within("download", engine.download(&wanted, &folder, tx))
            .await
            .expect("download");
        assert!(seed.same(&folder, "notes.txt"));
        let phases: Vec<_> = drain(&mut rx)
            .iter()
            .filter_map(|report| report.torrent.as_ref().map(|t| t.phase))
            .collect();
        assert_eq!(phases.first(), Some(&TorrentPhase::ResolvingMetadata));
        engine.shutdown().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn metadata_a_peer_sends_out_of_turn_is_refused_without_a_panic() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // A peer that answers the handshake, then sends a piece of the file
        // list before it has said how long the list is.
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let peer = listener.local_addr().expect("address");
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut hello = [0u8; 68];
            socket.read_exact(&mut hello).await.expect("handshake");
            hello[25] |= 0x10;
            hello[48..].copy_from_slice(&[b'x'; 20]);
            socket.write_all(&hello).await.expect("answer");
            let piece = b"d8:msg_typei1e5:piecei0e10:total_sizei1eex";
            let mut message = (piece.len() as u32 + 2).to_be_bytes().to_vec();
            message.extend_from_slice(&[20, 3]);
            message.extend_from_slice(piece);
            socket.write_all(&message).await.expect("send");
            // Until the engine hangs up.
            let _ = socket.read_to_end(&mut Vec::new()).await;
        });

        let root = tempfile::tempdir().expect("tempdir");
        let engine = TorrentEngine::new(EngineConfig {
            state_dir: root.path().join("state"),
            discovery: false,
            listen: None,
            initial_peers: vec![peer],
        });
        let link = format!("magnet:?xt=urn:btih:{}", "ab".repeat(20));
        let magnet = input::parse_magnet(&link).expect("magnet");
        let answer =
            tokio::time::timeout(Duration::from_secs(20), engine.resolve_magnet(&magnet)).await;
        assert!(!matches!(answer, Ok(Ok(_))), "{answer:?}");
        within("the peer", served).await.expect("the peer");
        engine.shutdown().await;
    }

    /// How many peers `torrent` comes to know from one peer that answers
    /// the handshake, then names 8000 others in four peer-exchange messages.
    /// Their addresses are of a reserved range that nothing is sent to.
    async fn peers_known_after_a_peer_names_8000(torrent: &[u8]) -> u32 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let peer = listener.local_addr().expect("address");
        let (told, all_told) = tokio::sync::oneshot::channel();
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut hello = [0u8; 68];
            socket.read_exact(&mut hello).await.expect("handshake");
            hello[25] |= 0x10;
            hello[48..].copy_from_slice(&[b'x'; 20]);
            socket.write_all(&hello).await.expect("answer");
            for batch in 0..4u16 {
                let mut list = b"d5:added12000:".to_vec();
                for port in 1..=2000u16 {
                    list.extend_from_slice(&[240, 0, 0, 1]);
                    list.extend_from_slice(&(batch * 2000 + port).to_be_bytes());
                }
                list.push(b'e');
                let mut message = (list.len() as u32 + 2).to_be_bytes().to_vec();
                message.extend_from_slice(&[20, 1]);
                message.extend_from_slice(&list);
                socket.write_all(&message).await.expect("send");
            }
            let _ = told.send(());
            // Until the engine hangs up.
            let _ = socket.read_to_end(&mut Vec::new()).await;
        });

        let root = tempfile::tempdir().expect("tempdir");
        let engine = TorrentEngine::new(EngineConfig {
            state_dir: root.path().join("state"),
            discovery: false,
            listen: None,
            initial_peers: vec![peer],
        });
        let preview = engine.open_file(torrent).await.expect("open");
        let folder = root.path().join("Temp").join("task-1").join("a.txt");
        let (tx, mut rx) = mpsc::channel(1000);
        let wanted = spec(&preview, None);
        let mut known = 0;
        {
            let download = engine.download(&wanted, &folder, tx);
            tokio::pin!(download);
            within("the lists", async {
                tokio::select! {
                    ended = &mut download => panic!("the download ended: {ended:?}"),
                    told = all_told => told.expect("the peer"),
                }
            })
            .await;
            // Time for the last list to be read and for a report of it.
            let until = tokio::time::Instant::now() + Duration::from_secs(4);
            loop {
                tokio::select! {
                    ended = &mut download => panic!("the download ended: {ended:?}"),
                    Some(report) = rx.recv() => {
                        if let Some(torrent) = report.torrent {
                            known = known.max(torrent.known_peers);
                        }
                    }
                    () = tokio::time::sleep_until(until) => break,
                }
            }
        }
        engine.shutdown().await;
        served.abort();
        known
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_peers_lists_of_other_peers_are_taken_up_to_a_limit() {
        let known = peers_known_after_a_peer_names_8000(
            b"d4:infod6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee",
        )
        .await;
        // The peer itself, and the lists up to the limit: not all 8000.
        assert!((4096..=4097).contains(&known), "{known} peers known");
    }

    /// BEP 27: a private torrent's peers come from its tracker alone. The
    /// engine drops what other peers name (and leaves the DHT and local
    /// discovery out, which this test does not reach).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_private_torrent_takes_no_peers_from_other_peers() {
        let known = peers_known_after_a_peer_names_8000(
            b"d4:infod6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaa7:privatei1eee",
        )
        .await;
        assert_eq!(known, 1, "the peer it was given, and none of those named");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_at_any_moment_of_a_start_holds() {
        // The engine's own pause loses a piece or loses itself when it lands
        // at the wrong moment (see the top of this file). Stop a start after
        // waits that straddle the first check and the first pieces.
        let seed = Seed::new(Some(1024 * 1024)).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let wanted = spec(&preview, None);
        let session = Arc::clone(engine.session().await.expect("session"));
        let in_session = || session.with_torrents(|torrents| torrents.count());

        for wait_ms in [0, 0, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233] {
            let (tx, _rx) = mpsc::channel(1000);
            let running = tokio::spawn({
                let (engine, wanted, folder) =
                    (Arc::clone(&engine), wanted.clone(), folder.clone());
                async move { engine.download(&wanted, &folder, tx).await }
            });
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            running.abort();
            let _ = running.await;
            // The stop itself runs after the abort: it may take a moment.
            within("the stop", async {
                while in_session() > 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(10)).await;
                assert_eq!(in_session(), 0, "back after a stop at {wait_ms} ms");
            }
            assert!(engine.lock().is_empty());
        }

        let (tx, _rx) = mpsc::channel(1000);
        within("the real run", engine.download(&wanted, &folder, tx))
            .await
            .expect("download");
        for (name, _) in FILES {
            assert!(seed.same(&folder, name), "{name} differs");
        }
        engine.shutdown().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dropped_download_leaves_the_session_and_the_next_call_finishes_it() {
        // 1 MiB/s: the 6 MiB file takes seconds, so the stop lands mid-way.
        let seed = Seed::new(Some(1024 * 1024)).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let wanted = spec(&preview, None);

        let (tx, mut rx) = mpsc::channel(1000);
        let running = tokio::spawn({
            let (engine, wanted, folder) = (Arc::clone(&engine), wanted.clone(), folder.clone());
            async move { engine.download(&wanted, &folder, tx).await }
        });
        within("some progress", async {
            loop {
                match rx.recv().await {
                    // Downloading: during the check before it, the count is
                    // of bytes checked.
                    Some(report)
                        if report.status == DownloadStatus::Downloading
                            && report.downloaded_bytes > 256 * 1024 =>
                    {
                        break
                    }
                    Some(_) => {}
                    None => panic!("the download ended early"),
                }
            }
        })
        .await;

        // The same torrent for another task's folder is a duplicate.
        let (other, _rx) = mpsc::channel(1000);
        let elsewhere = root.path().join("Temp").join("task-2").join("swarm");
        assert_eq!(
            engine.download(&wanted, &elsewhere, other).await,
            Err(TorrentError::AlreadyActive)
        );
        assert!(!elsewhere.exists());

        running.abort();
        let _ = running.await;
        let session = Arc::clone(engine.session.get().expect("session"));
        within("the stop", async {
            while session.with_torrents(|torrents| torrents.count()) > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(engine.lock().is_empty());
        assert!(engine.kept_path(&preview.info_hash).expect("path").exists());
        let at_stop = std::fs::read(folder.join("video.bin")).expect("read");
        assert!(
            !seed.same(&folder, "video.bin"),
            "it finished before the stop"
        );
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(
            std::fs::read(folder.join("video.bin")).expect("read") == at_stop,
            "a stopped torrent wrote"
        );

        let (tx, mut rx) = mpsc::channel(1000);
        within("resume", engine.download(&wanted, &folder, tx))
            .await
            .expect("resume");
        for (name, _) in FILES {
            assert!(seed.same(&folder, name), "{name} differs");
        }
        // What was on disk was hashed and kept, not fetched again.
        let first = drain(&mut rx)
            .into_iter()
            .find(|report| report.status == DownloadStatus::Downloading)
            .expect("a report");
        assert!(first.downloaded_bytes > 256 * 1024, "{first:?}");
        engine.shutdown().await;
        seed.session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn forgetting_a_torrent_frees_its_folder_and_damage_is_fetched_again() {
        let seed = Seed::new(None).await;
        let root = tempfile::tempdir().expect("tempdir");
        let engine = seed.engine(root.path());
        let preview = engine.open_file(&seed.torrent).await.expect("open");
        let folder = root.path().join("Temp").join("task-1").join("swarm");
        let wanted = spec(&preview, None);
        let (tx, _rx) = mpsc::channel(1000);
        within("download", engine.download(&wanted, &folder, tx.clone()))
            .await
            .expect("download");

        // A finished file loses a megabyte; the next start must find it.
        let path = folder.join("video.bin");
        let mut bytes = std::fs::read(&path).expect("read");
        bytes[2_000_000..3_000_000].fill(0);
        std::fs::write(&path, &bytes).expect("damage");
        engine.open_file(&seed.torrent).await.expect("open again");
        let sent = seed.sent();
        let (tx2, _rx2) = mpsc::channel(1000);
        within("repair", engine.download(&wanted, &folder, tx2))
            .await
            .expect("repair");
        assert!(seed.same(&folder, "video.bin"));
        // What was on disk was hashed: the seed sent the damaged megabyte
        // again and not the files. How long the hashing takes, and so
        // whether a report shows it (`reports_follow_the_engine`), is the
        // disk's affair; what was fetched is not.
        within("the seed's count of the repair", async {
            while seed.sent() - sent < 1_000_000 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let again = seed.sent() - sent;
        assert!(again < preview.total_bytes / 2, "{again}");

        // Cancel or Remove: the run is dropped, then the torrent forgotten.
        engine
            .open_file(&seed.torrent)
            .await
            .expect("open a third time");
        std::fs::write(&path, b"cut").expect("damage");
        let running = tokio::spawn({
            let (engine, wanted, folder) = (Arc::clone(&engine), wanted.clone(), folder.clone());
            async move { engine.download(&wanted, &folder, tx).await }
        });
        within("in the session", async {
            while engine.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        running.abort();
        let _ = running.await;
        engine.forget(&preview.info_hash).await;
        assert!(engine.lock().is_empty());
        let session = engine.session.get().expect("session");
        assert_eq!(session.with_torrents(|torrents| torrents.count()), 0);
        std::fs::remove_dir_all(&folder).expect("the folder is free");
        // The stop the dropped run left behind finds nothing to take out.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(engine.lock().is_empty());
        engine.shutdown().await;
        seed.session.stop().await;
    }

    /// What one look at the engine becomes. Hashing is `Verifying`, and it
    /// never ends the download, whatever is already on disk.
    #[test]
    fn reports_follow_the_engine() {
        let figures = |state, finished, error: Option<&str>| TorrentStats {
            state,
            file_progress: vec![7],
            error: error.map(String::from),
            progress_bytes: 7,
            uploaded_bytes: 3,
            total_bytes: 10,
            finished,
            live: None,
        };
        let look =
            |state, finished, error| TorrentEngine::progress_of(figures(state, finished, error));
        let seen = |state, finished| {
            let (report, complete) = look(state, finished, None).expect("a report");
            assert_eq!((report.total_bytes, report.downloaded_bytes), (10, 7));
            let torrent = report.torrent.expect("the torrent's part");
            assert_eq!(
                (torrent.uploaded_bytes, &torrent.file_bytes[..]),
                (3, &[7][..])
            );
            (torrent.phase, report.status, complete)
        };
        let hashing = || TorrentStatsState::Initializing { paused: false };
        for finished in [false, true] {
            assert_eq!(
                seen(hashing(), finished),
                (TorrentPhase::Verifying, DownloadStatus::Initializing, false)
            );
        }
        assert_eq!(
            seen(TorrentStatsState::Live, false),
            (
                TorrentPhase::WaitingForPeers,
                DownloadStatus::Downloading,
                false
            )
        );
        assert_eq!(
            seen(TorrentStatsState::Live, true),
            (TorrentPhase::Downloading, DownloadStatus::Downloading, true)
        );
        // With a peer, an unfinished torrent is downloading, at the
        // engine's speeds in bytes.
        let mut with_peers = figures(TorrentStatsState::Live, false, None);
        let live = with_peers.live.insert(Default::default());
        live.download_speed.mbps = 2.0;
        live.upload_speed.mbps = 0.5;
        live.snapshot.peer_stats.live = 3;
        live.snapshot.peer_stats.seen = 9;
        let (report, complete) = TorrentEngine::progress_of(with_peers).expect("a report");
        let torrent = report.torrent.expect("the torrent's part");
        assert_eq!(
            (torrent.phase, torrent.peers, torrent.known_peers, complete),
            (TorrentPhase::Downloading, 3, 9, false)
        );
        assert_eq!(
            (report.speed, torrent.upload_speed),
            (2.0 * 1024.0 * 1024.0, 0.5 * 1024.0 * 1024.0)
        );
        for (state, error, said) in [
            (TorrentStatsState::Error, Some("disk full"), "disk full"),
            (TorrentStatsState::Error, None, "unknown error"),
            (TorrentStatsState::Paused, None, "paused inside the engine"),
        ] {
            match look(state, true, error) {
                Err(TorrentError::Engine(why)) => assert!(why.contains(said), "{why}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn two_names_that_are_one_file_on_this_disk_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        // "é" as one character and as "e" plus an accent: APFS keeps one file
        // for both, a case- and form-sensitive volume keeps two.
        let (one, two) = ("caf\u{e9}.txt", "cafe\u{301}.txt");
        std::fs::write(dir.path().join(one), b"x").expect("write");
        let raw = [one, two].map(|name| RawFile {
            components: vec![name.to_string()],
            length: 1,
            padding: false,
        });
        let preview =
            TorrentPreview::new("ab".repeat(20), Some("t"), false, &raw, 1, vec![], false)
                .expect("the names differ as text");
        let checked = distinct_files(dir.path(), &preview);
        if dir.path().join(two).exists() {
            assert!(
                matches!(checked, Err(TorrentError::UnsafePath(_))),
                "{checked:?}"
            );
        } else {
            assert_eq!(checked, Ok(()));
        }

        // A link where a file should be is never written through.
        #[cfg(unix)]
        {
            let linked = tempfile::tempdir().expect("tempdir");
            std::os::unix::fs::symlink("/etc/hosts", linked.path().join(one)).expect("symlink");
            assert!(matches!(
                distinct_files(linked.path(), &preview),
                Err(TorrentError::UnsafePath(_))
            ));
        }
    }

    #[test]
    fn bytes_that_are_not_a_safe_torrent_are_refused_without_a_panic() {
        /// A bencoded multi-file torrent with these paths and no real data.
        fn torrent(paths: &[&[&str]]) -> Vec<u8> {
            let mut out = b"d4:infod5:filesl".to_vec();
            for path in paths {
                out.extend_from_slice(b"d6:lengthi1e4:pathl");
                for part in *path {
                    out.extend_from_slice(format!("{}:{part}", part.len()).as_bytes());
                }
                out.extend_from_slice(b"ee");
            }
            out.extend_from_slice(b"e4:name1:t12:piece lengthi16384e6:pieces20:");
            out.extend_from_slice(&[0u8; 20]);
            out.extend_from_slice(b"ee");
            out
        }
        let fine = TorrentEngine::inspect(&torrent(&[&["a", "b.txt"], &["c.txt"]])).expect("fine");
        assert_eq!(fine.files.len(), 2);
        assert_eq!(fine.files[0].path, "a/b.txt");

        for paths in [
            &[&["..", "x"][..]][..],
            &[&["a", "..", "..", "x"][..]][..],
            &[&["a/b"][..]][..],
            &[&["line\nbreak"][..]][..],
            &[&["evil\u{202E}4pm.exe"][..]][..],
            &[&["A.txt"][..], &["a.TXT"][..]][..],
            &[&["a"][..], &["a", "b"][..]][..],
            &[&[][..]][..],
        ] {
            let refused = TorrentEngine::inspect(&torrent(paths));
            assert!(
                matches!(
                    refused,
                    Err(TorrentError::UnsafePath(_) | TorrentError::BadTorrentFile(_))
                ),
                "{paths:?} gave {refused:?}"
            );
        }
        for junk in [
            &b""[..],
            b"not bencode",
            b"d4:infoi1ee",
            b"le",
            &[b'l'; 100_000],
        ] {
            assert!(matches!(
                TorrentEngine::inspect(junk),
                Err(TorrentError::BadTorrentFile(_))
            ));
        }
    }

    proptest::proptest! {
        /// Whatever a file or a peer hands over, reading it never panics.
        #[test]
        fn reading_arbitrary_bytes_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let _ = TorrentEngine::inspect(&bytes);
        }

        /// The same for bytes that start like a torrent.
        #[test]
        fn reading_a_cut_or_mangled_torrent_never_panics(cut in 0usize..200, flip in 0usize..200, with in proptest::num::u8::ANY) {
            let mut bytes = b"d8:announce15:udp://t.test:804:infod5:filesld6:lengthi5e4:pathl1:a1:beee4:name1:t12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee".to_vec();
            if let Some(byte) = bytes.get_mut(flip) {
                *byte = with;
            }
            bytes.truncate(bytes.len().saturating_sub(cut));
            let _ = TorrentEngine::inspect(&bytes);
        }
    }

    #[test]
    fn a_torrent_whose_piece_length_cannot_be_right_is_refused() {
        let torrent = |length: u64, piece_length: u64, hashes: usize| {
            let mut out = format!(
                "d4:infod6:lengthi{length}e4:name1:a12:piece lengthi{piece_length}e6:pieces{}:",
                20 * hashes
            )
            .into_bytes();
            out.extend(std::iter::repeat_n(7u8, 20 * hashes));
            out.extend_from_slice(b"ee");
            out
        };
        TorrentEngine::inspect(&torrent(40_000, 16384, 3)).expect("three pieces of 16 KiB");
        for (what, bytes) in [
            // librqbit divided by this (patches/librqbit-core/PATCHED.md).
            ("a piece length of 0", torrent(1, 0, 1)),
            ("more pieces than a u32 counts", torrent(u64::MAX / 2, 1, 1)),
            (
                "a large file in one-byte pieces",
                torrent(700_000_000, 1, 1),
            ),
            // 64 TiB in pieces of 2 GiB: the engine counts 16 KiB blocks
            // in 32 bits, and here there is one more than that holds.
            (
                "more blocks than a u32 counts",
                torrent(1 << 46, 1 << 31, 1 << 15),
            ),
            // 16 KiB less than that, in pieces one byte short of 4 GiB: as
            // bytes it fits, but each piece's last block counts as a whole.
            (
                "more blocks than a u32 counts, piece by piece",
                torrent(((1 << 32) - 1) << 14, (1 << 32) - 1, 1 << 14),
            ),
            ("a hash too few", torrent(40_000, 16384, 2)),
            ("a hash too many", torrent(40_000, 16384, 4)),
        ] {
            assert!(
                matches!(
                    TorrentEngine::inspect(&bytes),
                    Err(TorrentError::BadTorrentFile(_))
                ),
                "{what} was accepted"
            );
        }
    }

    /// The patched tracker client (patches/librqbit-tracker-comms): a reply
    /// with no end is dropped at its limit, not read for ever.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tracker_that_never_stops_answering_is_hung_up_on() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        const GIVE_UP: usize = 64 * 1024 * 1024;
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let tracker = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut asked = [0u8; 4096];
            let _ = socket.read(&mut asked).await;
            let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n";
            socket.write_all(head).await.expect("head");
            let block = [b'x'; 65536];
            let mut sent = 0;
            while sent < GIVE_UP && socket.write_all(&block).await.is_ok() {
                sent += block.len();
            }
            sent
        });

        let announce = format!("http://127.0.0.1:{port}/announce");
        let mut torrent = format!("d8:announce{}:{announce}4:info", announce.len()).into_bytes();
        torrent.extend_from_slice(
            b"d6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee",
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let session = Session::new_with_opts(
            dir.path().to_path_buf(),
            SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                persistence: None,
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpOnly,
                    listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .expect("session");
        session
            .add_torrent(
                AddTorrent::from_bytes(torrent),
                Some(AddTorrentOptions {
                    overwrite: true,
                    output_folder: Some(dir.path().to_str().expect("utf-8").to_string()),
                    ..Default::default()
                }),
            )
            .await
            .expect("add");
        let sent = within("the tracker to be hung up on", tracker)
            .await
            .expect("the tracker");
        assert!(
            sent < GIVE_UP / 4,
            "{sent} bytes of a tracker's reply were taken"
        );
        session.stop().await;
    }

    /// The patched tracker client (patches/librqbit-tracker-comms): a tracker
    /// can't pass an announce on to this Mac or its network by a redirect,
    /// and a name that resolves here is not called, over HTTP or UDP.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tracker_cannot_send_an_announce_into_this_network() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let local = (Ipv4Addr::LOCALHOST, 0);
        let redirecting = tokio::net::TcpListener::bind(local).await.expect("bind");
        let target = tokio::net::TcpListener::bind(local).await.expect("bind");
        let by_name = tokio::net::TcpListener::bind(local).await.expect("bind");
        let by_name_udp = tokio::net::UdpSocket::bind(local).await.expect("bind");
        let port = |l: &tokio::net::TcpListener| l.local_addr().expect("addr").port();
        let (to, named, named_udp) = (
            port(&target),
            port(&by_name),
            by_name_udp.local_addr().expect("addr").port(),
        );

        let (asked, mut was_asked) = mpsc::unbounded_channel();
        let first = format!("http://127.0.0.1:{}/announce", port(&redirecting));
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = redirecting.accept().await.expect("accept");
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                let reply = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{to}/hit\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = asked.send(());
            }
        });
        let reached = Arc::new(Mutex::new(Vec::new()));
        for (what, listener) in [("the redirect's target", target), ("a local name", by_name)] {
            let reached = reached.clone();
            tokio::spawn(async move {
                let _ = listener.accept().await;
                reached.lock().expect("lock").push(what);
            });
        }
        let reached_udp = reached.clone();
        tokio::spawn(async move {
            let _ = by_name_udp.recv_from(&mut [0u8; 2048]).await;
            reached_udp.lock().expect("lock").push("a local name, UDP");
        });

        let mut torrent = b"d13:announce-listl".to_vec();
        for tracker in [
            first,
            format!("http://localhost:{named}/announce"),
            format!("udp://localhost:{named_udp}/announce"),
        ] {
            torrent.extend_from_slice(format!("l{}:{tracker}e", tracker.len()).as_bytes());
        }
        torrent.extend_from_slice(
            b"e4:infod6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee",
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let session = Session::new_with_opts(
            dir.path().to_path_buf(),
            SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                persistence: None,
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpOnly,
                    listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .expect("session");
        session
            .add_torrent(
                AddTorrent::from_bytes(torrent),
                Some(AddTorrentOptions {
                    overwrite: true,
                    output_folder: Some(dir.path().to_str().expect("utf-8").to_string()),
                    ..Default::default()
                }),
            )
            .await
            .expect("add");
        within("the first tracker to be asked", was_asked.recv()).await;
        // Time for a followed redirect and the two other trackers' calls.
        tokio::time::sleep(Duration::from_secs(3)).await;
        let reached = reached.lock().expect("lock").clone();
        assert!(reached.is_empty(), "an announce reached {reached:?}");
        session.stop().await;
    }

    #[tokio::test]
    async fn a_kept_file_list_of_another_torrent_is_not_used() {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = TorrentEngine::new(EngineConfig::new(dir.path().to_path_buf()));
        let torrent =
            b"d4:infod6:lengthi5e4:name5:a.txt12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
        let its_own = engine.open_file(torrent).await.expect("open").info_hash;
        assert!(engine.kept_preview(&its_own).await.is_ok());
        let another = "ab".repeat(20);
        engine.keep(&another, torrent).await.expect("keep");
        assert_eq!(
            engine.kept_preview(&another).await,
            Err(TorrentError::MetadataGone)
        );
    }

    /// The public network, from Rustloader's own search to verified files.
    /// A result of each source is read as New Download reads it; the
    /// smallest dataset found is downloaded from its swarm, checked again
    /// where the library holds it and shared for a minute; and a Linux
    /// image's magnet link gets its file list from peers. Prints what it
    /// saw. Run by hand:
    /// `cargo test --lib torrent::engine::tests::the_public_network -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs the network and public swarms"]
    async fn the_public_network_from_a_search_result_to_verified_files() {
        use crate::search::{
            ProviderRegistry, SearchCoordinator, SearchQuery, SearchResult, TorrentLink,
        };
        use std::time::Instant;
        async fn results(
            search: &SearchCoordinator,
            source: &str,
            words: &str,
        ) -> Vec<SearchResult> {
            let query = SearchQuery {
                text: words.to_string(),
                kind: None,
                open_licence_only: false,
                page: 1,
            };
            search.search(source, &query).await.expect(source).results
        }
        fn file_of(result: &SearchResult) -> Option<&str> {
            match &result.link {
                TorrentLink::File(address) => Some(address),
                TorrentLink::Magnet(_) => None,
            }
        }
        let search = SearchCoordinator::new(ProviderRegistry::built_in());

        for (source, words) in [
            ("internet-archive", "night of the living dead"),
            ("linux-distributions", "debian netinst"),
        ] {
            let found = results(&search, source, words).await;
            let (first, address) = found
                .iter()
                .find_map(|result| Some((result, file_of(result)?)))
                .expect("a result with a .torrent file");
            let bytes = input::fetch_torrent_file(address).await.expect("its file");
            let preview = TorrentEngine::inspect(&bytes).expect("a torrent Rustloader reads");
            println!(
                "{source}: \"{}\" is {} files, {} bytes, {} trackers, pieces of {}",
                first.title,
                preview.files.len(),
                preview.total_bytes,
                preview.trackers.len(),
                preview.piece_length
            );
        }

        let root = tempfile::tempdir().expect("tempdir");
        let engine = TorrentEngine::new(EngineConfig::new(root.path().join("state")));
        let datasets = results(&search, "academic-torrents", "mnist").await;
        let (_, small, address) = datasets
            .iter()
            .filter_map(|result| Some((result.size?, result, file_of(result)?)))
            .min_by_key(|(size, ..)| *size)
            .expect("a dataset with a size");
        let bytes = input::fetch_torrent_file(address).await.expect("its file");
        let preview = engine.open_file(&bytes).await.expect("open");
        println!(
            "academic-torrents: \"{}\" is {} files, {} bytes, {} trackers",
            small.title,
            preview.files.len(),
            preview.total_bytes,
            preview.trackers.len()
        );
        let folder = root.path().join("Temp").join("task-1").join(&preview.name);
        let wanted = spec(&preview, None);
        let (tx, mut rx) = mpsc::channel(1000);
        let started = Instant::now();
        let give_up = tokio::time::Instant::now() + Duration::from_secs(600);
        let done = {
            let download = engine.download(&wanted, &folder, tx);
            tokio::pin!(download);
            let mut said = Instant::now();
            loop {
                tokio::select! {
                    done = &mut download => break done.expect("the download"),
                    Some(report) = rx.recv() => {
                        if said.elapsed() > Duration::from_secs(5) {
                            said = Instant::now();
                            let torrent = report.torrent.expect("a torrent's report");
                            println!(
                                "  {:?}: {} of {} bytes, {:.0} B/s, {} of {} peers",
                                torrent.phase, report.downloaded_bytes, report.total_bytes,
                                report.speed, torrent.peers, torrent.known_peers
                            );
                        }
                    }
                    () = tokio::time::sleep_until(give_up) => panic!("not downloaded in 10 minutes"),
                }
            }
        };
        let took = started.elapsed();
        println!(
            "downloaded and verified in {took:.1?}: {:.0} B/s on average",
            preview.total_bytes as f64 / took.as_secs_f64()
        );
        let placed = super::super::library::into_library(&folder, "task-1", &preview.name, &done)
            .await
            .expect("placed");
        let found = check(&engine, &wanted, &placed).await;
        println!("checked again in the library: {found:?}");
        assert_eq!(
            (found.intact, found.changed.len()),
            (preview.files.len(), 0)
        );

        let (tx, mut rx) = mpsc::channel(1000);
        let until = tokio::time::Instant::now() + Duration::from_secs(60);
        let mut last = None;
        {
            let share = engine.seed(&wanted, &placed, tx);
            tokio::pin!(share);
            loop {
                tokio::select! {
                    ended = &mut share => panic!("sharing ended: {ended:?}"),
                    Some(report) = rx.recv() => last = Some(report),
                    () = tokio::time::sleep_until(until) => break,
                }
            }
        }
        let last = last.expect("a report of the share");
        println!(
            "shared for a minute: {} peers, {} bytes uploaded, check {:?}",
            last.peers, last.uploaded_bytes, last.checked
        );
        assert!(last.checked.is_some_and(|found| found.changed.is_empty()));

        let images = results(&search, "linux-distributions", "archlinux").await;
        let (link, title, size) = images
            .iter()
            .find_map(|result| match &result.link {
                TorrentLink::Magnet(link) => Some((link, &result.title, result.size)),
                TorrentLink::File(_) => None,
            })
            .expect("a result with a magnet link");
        let started = Instant::now();
        let preview = engine
            .resolve_magnet(&input::parse_magnet(link).expect("a magnet link"))
            .await
            .expect("the file list from peers");
        println!(
            "linux-distributions: the magnet link of \"{title}\" gave \"{}\", {} bytes, in {:.1?}",
            preview.name,
            preview.total_bytes,
            started.elapsed()
        );
        assert_eq!(Some(preview.total_bytes), size);
        engine.shutdown().await;
    }

    #[test]
    fn metadata_is_kept_only_under_a_real_info_hash() {
        let engine = TorrentEngine::new(EngineConfig::new(PathBuf::from("/state")));
        assert_eq!(
            engine.kept_path(&"AB".repeat(20)),
            Ok(PathBuf::from(format!("/state/{}.torrent", "ab".repeat(20))))
        );
        for bad in [
            "",
            "abc",
            "../../etc/passwd",
            &"zz".repeat(20),
            &"ab".repeat(21),
        ] {
            assert_eq!(engine.kept_path(bad), Err(TorrentError::MetadataGone));
        }
    }
}
