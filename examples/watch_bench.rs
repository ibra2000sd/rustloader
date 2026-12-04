//! Measures watching a file while its torrent downloads, on this Mac alone:
//! a seed on loopback uploads the file at a set rate, Rustloader's engine
//! downloads it, and a player reads it through the stream server as it
//! arrives. Nothing touches the network or the user's folders.
//!
//! `cargo run --example watch_bench -- <media file> <bytes per second> <player> [player arguments…]`
//!
//! The player is run with the watch address as its last argument, and its
//! output is printed with what the stream server and the download saw. With
//! `tools/measure_playback.swift` as the player, that is the time to the
//! first frame and the rebuffering: the numbers in
//! `docs/engineering/m2/WATCH_WHILE_DOWNLOADING.md`.

use librqbit::{
    create_torrent, limits::LimitsConfig, spawn_utils::BlockingSpawner, AddTorrent,
    AddTorrentOptions, CreateTorrentOptions, ListenerMode, ListenerOptions, Session,
    SessionOptions,
};
use rustloader::stream::StreamServer;
use rustloader::torrent::{library::into_library, EngineConfig, TorrentEngine, TorrentSpec};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;

/// What real torrents of films use, give or take: one piece is the least
/// that can be verified, so the least a player can be given.
const PIECE: u32 = 256 * 1024;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(media), Some(rate), Some(player)) = (
        args.next(),
        args.next().and_then(|rate| rate.parse::<NonZeroU32>().ok()),
        args.next(),
    ) else {
        eprintln!("usage: watch_bench <media file> <bytes per second> <player> [arguments…]");
        std::process::exit(2);
    };
    let player_args: Vec<String> = args.collect();

    let root = tempfile::tempdir()?;
    let name = Path::new(&media)
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("{media} is not a file"))?;
    let seeded = root.path().join("seed");
    std::fs::create_dir_all(&seeded)?;
    let size = std::fs::copy(&media, seeded.join(name))?;
    let created = create_torrent(
        &seeded.join(name),
        CreateTorrentOptions {
            piece_length: Some(PIECE),
            ..Default::default()
        },
        &BlockingSpawner::new(1),
    )
    .await?;
    let torrent = created.as_bytes()?.to_vec();
    let seed = Session::new_with_opts(
        seeded.clone(),
        SessionOptions {
            dht: None,
            disable_trackers: true,
            disable_local_service_discovery: true,
            persistence: None,
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpOnly,
                listen_addr: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
                ..Default::default()
            }),
            ratelimits: LimitsConfig {
                upload_bps: Some(rate),
                download_bps: None,
            },
            ..Default::default()
        },
    )
    .await?;
    let seeding = seed
        .add_torrent(
            AddTorrent::from_bytes(torrent.clone()),
            Some(AddTorrentOptions {
                overwrite: true,
                output_folder: Some(seeded.to_string_lossy().to_string()),
                ..Default::default()
            }),
        )
        .await?
        .into_handle()
        .ok_or_else(|| anyhow::anyhow!("the seed did not start"))?;
    seeding.wait_until_initialized().await?;

    let engine = TorrentEngine::new(EngineConfig {
        state_dir: root.path().join("state"),
        discovery: false,
        listen: None,
        initial_peers: vec![seed
            .listen_addr()
            .ok_or_else(|| anyhow::anyhow!("the seed does not listen"))?],
    });
    let preview = engine.open_file(&torrent).await?;
    let spec = TorrentSpec {
        info_hash: preview.info_hash.clone(),
        magnet: None,
        selected: None,
        seeding: false,
        uploaded: 0,
    };
    // A task's staging folder, as the queue lays it out (I-13).
    let staged = root.path().join("Library/Temp/bench").join(&preview.name);
    let server = StreamServer::new(Arc::clone(&engine));
    let (reports, mut reported) = mpsc::channel(1000);
    // The seed's limiter starts with a second's allowance saved up. Spent
    // here, so the first second is no faster than the ones after it.
    seed.ratelimits.prepare_for_upload(rate).await?;
    let started = Instant::now();
    let download = tokio::spawn({
        let (engine, server, name) = (
            Arc::clone(&engine),
            Arc::clone(&server),
            preview.name.clone(),
        );
        async move {
            let done = engine.download(&spec, &staged, reports).await?;
            let took = started.elapsed();
            // What the app does when a torrent finishes: the files go to the
            // library, and a player in mid-film goes on from there.
            let placed = into_library(&staged, "bench", &name, &done).await?;
            server.finished("bench", &placed).await;
            anyhow::Ok(took)
        }
    });
    // Seconds since the start, and the bytes verified by then.
    let progress = Arc::new(Mutex::new(Vec::<(f64, u64)>::new()));
    let first = reported
        .recv()
        .await
        .ok_or_else(|| anyhow::anyhow!("the download did not start"))?;
    tokio::spawn({
        let progress = Arc::clone(&progress);
        async move {
            let mut report = Some(first);
            while let Some(now) = report {
                let at = started.elapsed().as_secs_f64();
                progress
                    .lock()
                    .expect("progress")
                    .push((at, now.downloaded_bytes));
                report = reported.recv().await;
            }
        }
    });

    let file = &preview.files[0];
    let address = server
        .open(
            "bench",
            &preview.info_hash,
            file.index,
            &file.path,
            file.length,
        )
        .await?;
    let player_started = started.elapsed();
    // Bounded, and killed if it is not done by then (I-1).
    let playing = tokio::process::Command::new(&player)
        .args(&player_args)
        .arg(&address)
        .kill_on_drop(true)
        .output();
    let played = tokio::time::timeout(std::time::Duration::from_secs(900), playing).await??;
    let player_ended = started.elapsed();
    let stats = server.stats("bench").await.pop().unwrap_or_default();
    let had = |at: f64| {
        let progress = progress.lock().expect("progress");
        let seen = progress.iter().take_while(|(when, _)| *when <= at).last();
        seen.map_or(0, |(_, bytes)| *bytes)
    };
    let at_end = had(player_ended.as_secs_f64());
    let took = tokio::time::timeout(std::time::Duration::from_secs(1800), download).await???;

    println!("file            {} ({size} bytes)", name.to_string_lossy());
    println!("seed rate       {rate} bytes/s, pieces of {PIECE} bytes");
    println!(
        "player started  {:.2} s after the download",
        player_started.as_secs_f64()
    );
    println!(
        "player output   {}",
        String::from_utf8_lossy(&played.stdout).trim()
    );
    if !played.status.success() {
        println!(
            "player failed   {}",
            String::from_utf8_lossy(&played.stderr).trim()
        );
    }
    println!(
        "server          {} bytes served, first byte {:.2} s after the address was made, \
         {} reads waited for a piece ({:.2} s in all)",
        stats.served_bytes,
        stats.first_byte.unwrap_or_default().as_secs_f64(),
        stats.waits,
        stats.waited.as_secs_f64()
    );
    println!(
        "download        {at_end} of {size} bytes verified when the player stopped \
         ({:.2} s); all of it after {:.2} s",
        player_ended.as_secs_f64(),
        took.as_secs_f64()
    );
    server.stopped("bench").await;
    engine.shutdown().await;
    seed.stop().await;
    Ok(())
}
