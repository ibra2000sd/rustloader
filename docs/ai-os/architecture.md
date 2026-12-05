# Architecture

Verified against `src/` at main `1c038e2` (v0.8.1). `file:line` anchors will
drift as code changes — re-confirm before relying on a specific line. Stage
history (v0.1–v0.5) is summarized from the project's own `ROADMAP.md`; the
current-code facts below were read directly.

## Module layout (`src/lib.rs`)

```
app        backend     cli        database   downloader
extractor  gui         queue      torrent    utils
```

- **`main.rs`** — entry point. Parses `Cli` (`src/cli.rs`); if `cli.is_cli_mode()`
  it runs the CLI on a temporary Tokio runtime and exits, otherwise it launches
  the Iced GUI (`gui::RustloaderApp::run`). Before the window opens, the GUI
  path takes the single-instance lock (I-14), clears what a cut-short engine
  update left an hour or more ago, checks that the database opens, and registers the exit hook
  that stops the queue's yt-dlp process groups (I-1).
- **`gui/`** — Iced 0.12 desktop UI: `app.rs` (state + update loop + the
  subscription that drains backend events), `views/`, `components/`, `theme.rs`,
  `clipboard.rs`, `icon.rs`.
- **`backend/`** — the actor that decouples the GUI from the work.
- **`extractor/`** — turns a URL into `VideoInfo`/`Format`s.
- **`downloader/`** — the engine that turns a `Format` into a file on disk.
- **`queue/`** — the task FSM, scheduler, and event log (single source of truth
  for task state).
- **`torrent/`** — magnet links and `.torrent` files: reading and checking
  them, the one BitTorrent session (librqbit), and moving finished files into
  the library. See "Torrents" below.
- **`stream/`** — watch while downloading: a server on `127.0.0.1` that hands
  a media player the verified bytes of one file of a running torrent (I-19).
- **`search/`** — search of sources that publish torrents of what they hold
  (the Internet Archive, Academic Torrents, Linux distributions' own lists).
  A provider names addresses on its own hosts and reads the answers;
  `SearchCoordinator` fetches, keeps and filters. It finds links and starts
  nothing (I-20).
- **`database/`** — SQLite persistence.
- **`utils/`** — cookies, config, platform/bundle paths, dependency checks,
  file organization, metadata, errors. `utils/public_fetch.rs` is the one
  way Rustloader fetches an address it was merely shown (a thumbnail, a
  `.torrent` file): public hosts only, checked again at every redirect and
  at DNS, no proxy, never from https down to http.

## The actor model (`backend/`)

The GUI never touches the engine directly. It sends **`BackendCommand`**
(`backend/messages.rs`) — `ExtractInfo`, `StartDownload{…}`, `PauseDownload(id)`,
`ResumeDownload(id)`, `CancelDownload(id)`, `ResumeAll`, … — over an `mpsc`
channel to the `BackendActor` (`backend/actor.rs`). The actor owns the
`HybridExtractor`, the `DownloadEngine`, the `QueueManager`, and the database, and
emits **`BackendEvent`** back to the GUI — `DownloadStarted`, `DownloadProgress
{ data }`, `DownloadCompleted`, `DownloadFailed`, and `TaskStatusUpdate { status:
"Paused"|"Cancelled"|"Queued" }`. The GUI consumes these via an Iced
subscription. (Roadmap stage v0.2.)

The actor's command loop never waits on a link check or a download start.
Pause, Cancel and Remove run in it, and each waits at most 5 s for the
download it stopped. A link check (`ExtractInfo { id, … }`) runs in its own task: a
newer check aborts the one before it (dropping its yt-dlp), and
`ExtractionStarted`/`ExtractionCompleted` carry the request's `id`, so the
GUI ignores an answer for a link it no longer shows. Download starts run
beside the loop too, one at a time and in the order they were asked for; a
start that queues nothing reports `StartFailed { url, error }` for its own
link. Pause, Cancel and Remove are therefore never queued behind a check or
a start.

Torrents use the same two paths. `InspectTorrent { id, source }` (a magnet
link, a `.torrent` file or its address) shares the link-check slot and
answers `TorrentInspected { id, result }` with a `TorrentPreview`;
`StartTorrent { preview, magnet, selected, save_to }` goes through the
ordered start path and answers `DownloadStarted` or `StartFailed`.
`TorrentFiles(task_id)` and `SelectTorrentFiles { task_id, selected }` read
and change which files an unfinished torrent task downloads; both answer
`TorrentFiles { task_id, result }`. `WatchTorrentFile { task_id, file }`
asks for an address a player on this Mac can read one file of a downloading
torrent from, and answers `WatchReady { task_id, result }`; the monitor loop
tells the stream server when the task finishes or stops. `DownloadCompleted`
carries the finished size on disk (`file_size`): a file's length, or
everything in a torrent's folder.

A finished torrent has four commands of its own, all handled by
`backend/seeding.rs` (I-21): `RecheckTorrent(task_id)`, `SeedTorrent(task_id)`
and `StopSeeding(task_id)` answer with `TorrentShare { task_id, state }`
(`ShareState`: checking, seeding with its peers and uploaded total, what a
check found, or idle with the reason); `RemoveTorrentAndData(task_id)`
answers `TorrentDataDeleted { task_id, result }`. `UpdateSeeding(rules)`
applies the Settings' sharing rules at once. `TasksRestored` also carries
the finished torrents that were being shared when the app closed.

`Search { id, source, query }` asks one search source and answers
`SearchAnswered { id, source, result }`; each runs in its own task. A
result's "Add" is the GUI putting its link in New Download's field and
sending `InspectTorrent` like for a pasted link.

## Extraction pipeline (`extractor/`)

`HybridExtractor` (`extractor/hybrid.rs`) tries registered extractors in order and
falls back to yt-dlp:

- **`NativeYoutubeExtractor`** (`extractor/native/`) — first-choice for YouTube.
- **`YtDlpExtractor`** (`extractor/ytdlp.rs`) — the universal fallback. It shells
  out to the `yt-dlp` binary (located via macOS `.app` bundle → system `PATH` →
  common paths, `find_ytdlp()`). All four extraction calls (`extract_info`,
  `extract_playlist`, `search`, `get_direct_url`) run through a single bounded
  helper `run_ytdlp_bounded` → `run_bounded(cmd, EXTRACTION_TIMEOUT=60s)`, which
  sets `kill_on_drop(true)` and wraps `cmd.output()` in `tokio::time::timeout`
  (added in PR #23 — see invariants). Cookie flags from a shared `CookieConfig`
  are prepended to every call.

## Download pipeline (`downloader/engine.rs`)

`DownloadEngine::download()` routes by a single ranged probe GET
(`Range: bytes=0-0`, 10s timeout) that returns `(supports_ranges, size,
content_type)`:

1. **Non-direct-media `Content-Type`** → `download_via_ytdlp` (the yt-dlp
   download path; HLS/DASH/HTML-hosted media). Bounded by
   `timeout(1800s, child.wait())` + `child.kill()`. yt-dlp progress is parsed
   from stderr. (A defensive guard refuses to save a non-media response as a
   media file — PR #14.)
2. **Direct media, no range support or `< 1 MB`** → `download_simple` (single
   stream).
3. **Direct media with range support** → **native segmented engine**:
   `calculate_segments()` splits the byte range; segments download in parallel
   (`buffer_unordered(config.segments)`), each issuing `Range: bytes=start-end`
   and writing at its own offset of one preallocated `<out>.merging` file
   (PERF-2, ADR 0005), with each segment's progress saved in the resume sidecar
   once a second; an aggregator emits `DownloadProgress` ~every 1s;
   a **stall watchdog** classifies no-forward-progress as `DownloadStatus::Stalled`
   (notify-only, no recovery); on success the file is renamed to `<out>`. Every
   connection takes a per-host slot first (AUD-03b, at most 32 per host).

**Progress contract** (`downloader/progress.rs`): `DownloadProgress { total_bytes,
downloaded_bytes, speed: f64, eta: Option<Duration>, status, segments_completed,
total_segments }`. `DownloadStatus = Initializing | Downloading | Merging |
Completed | Failed(String) | Paused | Stalled`.

## Queue / task FSM (`queue/`)

`QueueManager` (`queue/manager.rs`) is the **single source of truth** for task
state and the scheduler (`process_queue()` enforces max-concurrency over an
`active_downloads` map). `TaskStatus = Queued | Downloading | Paused | Completed |
Failed | Cancelled`. (Roadmap stages v0.4–v0.5.)

- **pause** = abort the in-flight join handle, wait (at most 5 s) until the
  download has been dropped and its process group has exited, + mark `Paused`.
- **resume** = set status `Queued` → `process_queue()` runs the download
  again. A segmented direct download continues from its `.merging` file and
  resume sidecar (see invariants); a small file and a yt-dlp download start
  again.
- **cancel** = abort + mark `Cancelled`.

**Event sourcing** (`queue/events.rs`, roadmap v0.3): every transition appends to
an `EventLog` (JSONL, append-only); `rehydrate()` reconstructs queue state from
the log on startup (malformed lines skipped); previously-`Started` tasks rehydrate
as `Paused` to avoid an auto-blast on restart.

**Locking hierarchy** (documented, roadmap v0.4): queue lock (L2) is acquired
before the `active_downloads` lock (L1). Preserve this order to avoid deadlock.

## Torrents (`torrent/`)

A torrent download is a queue task like any other (I-18):
`DownloadTask::for_torrent` builds it, the queue runs it by calling
`TorrentEngine::download(spec, staging folder, progress)` instead of
`DownloadEngine::download`, and Pause, Resume and Cancel are the queue's own.
`TorrentEngine` (`torrent/engine.rs`) owns the single librqbit `Session`
(made on first use; DHT, trackers and local discovery on; TCP only) and the
checked metadata of torrents a task still names, under the data folder's
`torrents/`. No librqbit type leaves the module.

- **Checked first (I-16).** `TorrentEngine::read` turns the bytes of a
  `.torrent` file, a fetched address or what peers sent for a magnet link
  into a `TorrentPreview` (`torrent/preview.rs`: names that stay inside the
  folder, bounded counts and sizes, no two files that are one file on this
  disk) and a rewritten torrent holding only the trackers the preview lists
  and the info dictionary byte for byte. The session is given that form only.
- **Stopped means gone (I-17).** Dropping the `download` future takes the
  torrent out of the session; the engine's own pause is never used. A resume
  adds it again and hashes what is in the staging folder.
- **Finished means moved.** `torrent/library.rs` moves the selected files
  from `<library>/Temp/<task id>/<name>` to `<library>/Torrents/<name>`
  without replacing anything, marks them as downloaded (I-15) and deletes
  the staging folder.
- **After it finishes (I-21).** `TorrentEngine::check` and `seed` put a
  finished torrent back in the session over the library's files through
  `torrent/placed.rs`, storage that can only read. A check hashes and
  leaves; a share uploads the pieces that matched, until it is stopped, the
  ratio in Settings is reached or a file changes. Sharing is off unless the
  user asks; the choice and the uploaded total are a `TorrentSharing` line
  in the event log, and the task stays `Completed`.
  `library::delete_placed` is the one place a finished download is deleted,
  behind the row's two-step "Delete files…".
- **Progress.** `DownloadProgress.torrent: Option<TorrentProgress>` adds the
  phase (`ResolvingMetadata`, `Verifying`, `WaitingForPeers`,
  `Downloading`), peers, upload and per-file verified bytes to the ordinary
  report (I-3 unchanged for everything else).
- **Watching (I-19).** `TorrentEngine::stream(info_hash, file)` gives a
  reader of one selected file that returns verified bytes only and makes the
  engine fetch from where it reads. `stream::StreamServer` puts it behind a
  token on `127.0.0.1`; the Queue row's Watch plays the address in a player
  window of Rustloader's own (`gui::player`: an AppKit window holding
  AVKit's player view, beside the Iced window, followed twice a second by
  `Message::PlayerTick`), or hands it on: to IINA or VLC for containers
  macOS does not read, and a film the window can't start to IINA or VLC if
  one is installed, otherwise to QuickTime Player.
  When the torrent finishes, the session goes on from the library's file.
- **Tests of the whole app** set `RUSTLOADER_TORRENT_PEERS` to give every
  torrent its peers and keep the session off the public network, and
  `RUSTLOADER_WATCH_WITH` to name a program that is handed the watch address
  in place of a media player, and `RUSTLOADER_SEARCH_ANSWERS` to name a
  folder Search reads its sources' answers from instead of the network.

The full record: `docs/engineering/m2/ARCHITECTURE.md` (ownership,
cancellation, what each action does), `PROTOCOL_MATRIX.md` (what is
supported, tested or not), `TORRENT_ENGINE_DECISION.md` and
`WATCH_WHILE_DOWNLOADING.md` (the server's rules and what was measured).

## Persistence (`database/`)

SQLite via `sqlx`. `initialize_database()` creates three tables
(`database/schema.rs`): **`downloads`**, **`download_segments`**, **`settings`**.
`database/operations.rs` reads/writes `download_segments`
(`INSERT OR REPLACE` / `SELECT … ORDER BY segment_number` / `DELETE … WHERE
download_id`). NOTE: the relationship between this `download_segments` persistence
and the engine's in-memory segment progress is not fully traced — relevant to the
resume work (see backlog `F-DL-003`).

## Cross-cutting

- **`utils/cookies.rs` — `CookieConfig`**: single source of truth for yt-dlp
  cookie args (`--cookies-from-browser <b>` and/or `--cookies <file>`), applied to
  **both** extraction and download. `default()` is empty and emits nothing.
- **`utils/config.rs` / settings table**: user settings (incl. the
  `enable_resume` flag, which the backend passes to the engine's config; no
  screen changes it).
- **`utils/platform.rs`, `utils/bundle_paths.rs`, `utils/depcheck.rs`**: locate
  bundled/system binaries (yt-dlp, ffprobe) per OS; this is the precedent any
  future external-binary integration (e.g. aria2) must mirror.
- **`utils/opened.rs`**: the magnet links and `.torrent` files macOS hands to
  the app (a click in a browser, a file opened from Finder). It adds
  `application:openURLs:` to winit 0.29's application delegate and queues
  each address as text; the GUI's subscription turns one into
  `Message::OpenedBySystem`, which puts it in New Download's field (I-22).
- **`utils/organizer.rs`, `utils/metadata.rs`**: quality-based file organization,
  and the download directory contract (I-13): a task is written in
  `<library>/Temp/<task id>/` (`staged_output_path`), then moved into the
  library's `Videos`/`Audio` tree without overwriting anything. On macOS
  the finished file is then marked as downloaded
  (`platform::mark_downloaded`, I-15).
- **`utils/error.rs` — `RustloaderError`**: `YtDlpNotFound`, `ExtractionError`,
  `DownloadError`, `NetworkError`, `IoError`, `DatabaseError`, `SerializationError`,
  `InvalidUrl`, `TaskNotFound`, `OperationFailed`.

## Build / CI

CI: `cargo test --all`, `cargo clippy --all-targets --all-features -- -D
warnings`, `cargo fmt --all -- --check`, `cargo audit`. macOS (Apple Silicon
and Intel runners) is the gate; ubuntu and Windows run as a non-blocking
portability check. The release workflow builds macOS files only (v0.12.0 was
the last release with Windows and Linux archives): the two command-line
binaries, and the universal `.app` and `.dmg`, which bundle yt-dlp, ffmpeg
and deno, with `scripts/build-macos-app.sh`. The script signs the app ad hoc
with the hardened runtime (no Developer ID): without it macOS asks for the
microphone when the player window starts a film. `tools/local-ci/check-bundle.sh`
checks the app on an Apple Silicon and an Intel runner before the draft
release is made (`RELEASING.md`); `tools/local-ci/check-player.sh` plays a
film in a bundle signed the same way.
