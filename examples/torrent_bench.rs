//! Measures Rustloader's torrent engine on this Mac alone: every peer is on
//! loopback, there is no rate limit, and nothing touches the network or the
//! user's folders. What it printed is in `docs/engineering/m2/PERFORMANCE.md`.
//!
//! `cargo run --release --example torrent_bench -- <megabytes> <small files> [folder]`
//!
//! One file of that many megabytes is downloaded, checked, shared and taken
//! up again after a restart; then a torrent of that many 16 KiB files is
//! downloaded and checked. Both ends of every transfer are in this one
//! process: the processor time, the memory and the open files it prints are
//! the two together.
//!
//! With `folder`, the large file is downloaded into it and the run ends
//! there: on a small volume, that shows what a full disk does.

use librqbit::{
    create_torrent, spawn_utils::BlockingSpawner, AddTorrent, AddTorrentOptions,
    CreateTorrentOptions, ListenerMode, ListenerOptions, Session, SessionOptions,
};
use rustloader::torrent::{
    input::parse_magnet, library::into_library, EngineConfig, TorrentEngine, TorrentSpec,
};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

const MIB: f64 = 1024.0 * 1024.0;
// One byte over, here and for the large file: for a size that is a whole
// number of pieces the library's `create_torrent` writes one hash too many,
// and Rustloader refuses that torrent.
const SMALL_FILE: usize = 16 * 1024 + 1;

/// Processor seconds used so far, and the most memory held so far, in MiB.
#[cfg(unix)]
fn used() -> (f64, f64) {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage fills the struct it is given, which is zeroed if it fails.
    let usage = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init()
    };
    // `as`: the fields' types differ between systems.
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    // macOS counts ru_maxrss in bytes, Linux in kilobytes.
    let unit = if cfg!(target_os = "macos") {
        MIB
    } else {
        1024.0
    };
    (
        seconds(usage.ru_utime) + seconds(usage.ru_stime),
        usage.ru_maxrss as f64 / unit,
    )
}

#[cfg(not(unix))]
fn used() -> (f64, f64) {
    (0.0, 0.0)
}

fn open_files() -> usize {
    std::fs::read_dir("/dev/fd").map_or(0, Iterator::count)
}

/// Bytes that do not compress and do not repeat.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut bytes = Vec::with_capacity(len + 8);
    while bytes.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

/// A plain session of the engine's library that has `source` and uploads it.
async fn seed(
    folder: &Path,
    source: &Path,
    piece: u32,
) -> anyhow::Result<(Arc<Session>, Vec<u8>, String)> {
    let created = create_torrent(
        source,
        CreateTorrentOptions {
            name: source.is_dir().then_some("many"),
            piece_length: Some(piece),
            ..Default::default()
        },
        &BlockingSpawner::new(1),
    )
    .await?;
    let torrent = created.as_bytes()?.to_vec();
    let session = Session::new_with_opts(
        folder.to_path_buf(),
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
            ..Default::default()
        },
    )
    .await?;
    session
        .add_torrent(
            AddTorrent::from_bytes(torrent.clone()),
            Some(AddTorrentOptions {
                overwrite: true,
                output_folder: Some(folder.to_string_lossy().to_string()),
                ..Default::default()
            }),
        )
        .await?
        .into_handle()
        .ok_or_else(|| anyhow::anyhow!("the seed did not start"))?
        .wait_until_initialized()
        .await?;
    Ok((session, torrent, created.as_magnet().to_string()))
}

fn engine(state: PathBuf, listen: bool, peer: SocketAddr) -> Arc<TorrentEngine> {
    TorrentEngine::new(EngineConfig {
        state_dir: state,
        discovery: false,
        listen: listen.then(|| (Ipv4Addr::LOCALHOST, 0).into()),
        initial_peers: vec![peer],
    })
}

/// One line of the result: what was timed, how long it took, how fast that
/// is for `bytes`, the processor time it used and the most files open.
struct Timed {
    started: Instant,
    cpu: f64,
    most_open: Arc<AtomicUsize>,
}

impl Timed {
    fn start(most_open: &Arc<AtomicUsize>) -> Self {
        most_open.store(open_files(), Ordering::Relaxed);
        Self {
            started: Instant::now(),
            cpu: used().0,
            most_open: Arc::clone(most_open),
        }
    }

    fn done(self, what: &str, bytes: u64) {
        let took = self.started.elapsed().as_secs_f64();
        let rate = if bytes == 0 {
            String::new()
        } else {
            format!("{:8.1} MiB/s", bytes as f64 / MIB / took)
        };
        println!(
            "{what:34} {took:8.3} s {rate:14} cpu {:6.2} s  open files {:5}",
            used().0 - self.cpu,
            self.most_open.load(Ordering::Relaxed),
        );
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut number = || args.next().and_then(|arg| arg.parse::<usize>().ok());
    let (Some(megabytes), Some(small)) = (number(), number()) else {
        eprintln!("usage: torrent_bench <megabytes> <small files> [folder]");
        std::process::exit(2);
    };
    let elsewhere = args.next().map(PathBuf::from);
    let root = tempfile::tempdir()?;
    let most_open = Arc::new(AtomicUsize::new(0));
    tokio::spawn({
        let most_open = Arc::clone(&most_open);
        async move {
            loop {
                most_open.fetch_max(open_files(), Ordering::Relaxed);
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    });
    let quiet = || mpsc::channel(1000).0;
    println!("open files before anything: {}", open_files());

    // One large file.
    let seeded = root.path().join("seed");
    std::fs::create_dir_all(&seeded)?;
    let size = (megabytes * 1024 * 1024 + 1) as u64;
    // Written a megabyte at a time: the memory printed at the end is the
    // engine's, not this file's.
    let mut large = std::fs::File::create(seeded.join("large.bin"))?;
    for megabyte in 0..megabytes {
        large.write_all(&noise(1024 * 1024, megabyte as u64 + 1))?;
    }
    large.write_all(&[0])?;
    drop(large);
    let (session, torrent, magnet) = seed(&seeded, &seeded.join("large.bin"), 1024 * 1024).await?;
    let seeds = session
        .listen_addr()
        .ok_or_else(|| anyhow::anyhow!("the seed does not listen"))?;
    println!("one file of {megabytes} MiB, pieces of 1 MiB");

    let asked = engine(root.path().join("asked"), false, seeds);
    let timed = Timed::start(&most_open);
    asked.resolve_magnet(&parse_magnet(&magnet)?).await?;
    timed.done("magnet link to file list", 0);
    asked.shutdown().await;

    let first = engine(root.path().join("state"), true, seeds);
    let timed = Timed::start(&most_open);
    let preview = first.open_file(&torrent).await?;
    timed.done(".torrent file to file list", 0);
    let spec = TorrentSpec {
        info_hash: preview.info_hash.clone(),
        magnet: None,
        selected: None,
        seeding: false,
        uploaded: 0,
    };
    // A task's staging folder, as the queue lays it out (I-13).
    let staged = root.path().join("Library/Temp/bench").join(&preview.name);
    if let Some(folder) = elsewhere {
        let timed = Timed::start(&most_open);
        let ended = first.download(&spec, &folder.join("bench"), quiet()).await;
        timed.done("download into the folder given", 0);
        println!("it ended with: {ended:?}");
        first.shutdown().await;
        session.stop().await;
        return Ok(());
    }
    let timed = Timed::start(&most_open);
    let done = first.download(&spec, &staged, quiet()).await?;
    timed.done("download", size);
    let placed = into_library(&staged, "bench", &preview.name, &done).await?;
    session.stop().await;

    let timed = Timed::start(&most_open);
    let found = first.check(&spec, &placed, mpsc::channel(1000).0).await?;
    timed.done("check of the finished file", size);
    anyhow::ensure!(
        found.changed.is_empty(),
        "the check found {:?}",
        found.changed
    );

    // Rustloader's engine at both ends.
    let share = |engine: &Arc<TorrentEngine>| {
        let (engine, spec, placed) = (Arc::clone(engine), spec.clone(), placed.clone());
        let (reports, mut reported) = mpsc::channel(1000);
        let sharing = tokio::spawn(async move { engine.seed(&spec, &placed, reports).await });
        async move {
            while let Some(report) = reported.recv().await {
                if report.checked.is_some() {
                    return Ok(sharing);
                }
            }
            anyhow::bail!("the share ended: {:?}", sharing.await)
        }
    };
    let sharing = share(&first).await?;
    let shares = first
        .listen_addr()
        .ok_or_else(|| anyhow::anyhow!("the first peer does not listen"))?;
    let second = engine(root.path().join("second"), false, shares);
    second.open_file(&torrent).await?;
    let timed = Timed::start(&most_open);
    second
        .download(&spec, &root.path().join("copy"), quiet())
        .await?;
    timed.done("upload to a second peer", size);
    second.shutdown().await;
    std::fs::remove_dir_all(root.path().join("copy"))?;
    sharing.abort();

    // The app quits and starts again: a new session, and the share is taken
    // up after the files are hashed again.
    let timed = Timed::start(&most_open);
    first.shutdown().await;
    let again = engine(root.path().join("state"), true, seeds);
    let sharing = share(&again).await?;
    timed.done("restart to sharing again", size);
    sharing.abort();
    again.shutdown().await;
    std::fs::remove_dir_all(&seeded)?;
    std::fs::remove_dir_all(root.path().join("Library"))?;

    // Many small files.
    let seeded = root.path().join("many");
    for index in 0..small {
        let folder = seeded.join(format!("folder {:03}", index / 100));
        std::fs::create_dir_all(&folder)?;
        std::fs::write(
            folder.join(format!("file {index:05}.bin")),
            noise(SMALL_FILE, index as u64 + 2),
        )?;
    }
    let size = (small * SMALL_FILE) as u64;
    let (session, torrent, _) = seed(&seeded, &seeded, 256 * 1024).await?;
    let seeds = session
        .listen_addr()
        .ok_or_else(|| anyhow::anyhow!("the seed does not listen"))?;
    println!("{small} files of 16 KiB, pieces of 256 KiB");
    let many = engine(root.path().join("many-state"), false, seeds);
    let timed = Timed::start(&most_open);
    let preview = many.open_file(&torrent).await?;
    timed.done(".torrent file to file list", 0);
    let spec = TorrentSpec {
        info_hash: preview.info_hash.clone(),
        magnet: None,
        selected: None,
        seeding: false,
        uploaded: 0,
    };
    let staged = root.path().join("Library/Temp/many").join(&preview.name);
    let timed = Timed::start(&most_open);
    let done = many.download(&spec, &staged, quiet()).await?;
    timed.done("download", size);
    let placed = into_library(&staged, "many", &preview.name, &done).await?;
    session.stop().await;
    let timed = Timed::start(&most_open);
    let found = many.check(&spec, &placed, mpsc::channel(1000).0).await?;
    timed.done("check of the finished files", size);
    anyhow::ensure!(
        found.changed.is_empty(),
        "the check found {:?}",
        found.changed
    );
    many.shutdown().await;

    let (cpu, memory) = used();
    println!("in all: cpu {cpu:.2} s, most memory held {memory:.0} MiB");
    Ok(())
}
