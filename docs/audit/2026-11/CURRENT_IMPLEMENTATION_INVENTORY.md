# Current implementation inventory

State of `main` at `0e3d23c` (2026-11-28).

## Size

| Area | Lines | Notes |
|---|---:|---|
| `src/downloader/` | 6,268 | probe, segmented engine, single-stream path, merge, progress, resume sidecar |
| `src/gui/` | 4,466 | Iced 0.12 app, three views (main, history, settings), components, theme |
| `src/utils/` | 2,677 | settings, organizer, sanitizer, cookies, dependency check, update check, platform paths |
| `src/queue/` | 1,819 | queue manager, append-only event log |
| `src/backend/` | 1,173 | actor between GUI and queue; commands and events |
| `src/bridge/` | 1,082 | loopback HTTP server for the browser extension |
| `src/extractor/` | 944 | yt-dlp wrapper (the native YouTube extractor is an unregistered stub) |
| `src/database/` | 517 | SQLite schema and operations (sqlx 0.8.6) |
| `src/main.rs`, `cli.rs`, `lib.rs` | 886 | entry point, CLI mode |
| **Rust total** | **19,832** | plus 1,586 lines of integration tests in `tests/` |
| `extension/chrome/` | 1,768 | Manifest V3 extension (JS, JSON, HTML) |

- **Tests:** 339 run by `cargo test --all` (macOS, today).
- **Dependencies:** 663 crates in `Cargo.lock`.

## Capability status

**Ratings**
- **A:** works, verified end to end today.
- **B:** works, covered by tests or an earlier verification.
- **C:** partial.
- **D:** missing.

| Capability | Status | Evidence / limits |
|---|---|---|
| Direct HTTP, segmented (up to 16 connections) | **A** | 200 MiB benchmark, sha256 matched; see `PERFORMANCE_BASELINE.md` |
| Range correctness (206 required, short-206 rejected) | **A/B** | #29, #81 tests |
| Pause / resume / cancel (native and yt-dlp) | **B** | #77, #82, #92 tests |
| Resume after an app restart | **C** | Byte-level resume on the segmented path only (ISSUE-001). Tasks come back paused (I-6). No change detection (AUD-01) |
| Atomic output (no partial file under the final name) | **B** | #82 merge temp, B-DL-005, #83 collision |
| YouTube, via yt-dlp | **A** | "Me at the zoo", ffprobe-checked |
| HLS | **A** | Apple test stream, 1800 s, H.264 + AAC |
| Quality cap / output format / audio extraction | **B** | B-GUI-003/004/005 acceptance (ffprobe) |
| Playlists | **C** | single video from a `watch?v=…&list=…` URL; a pure playlist URL gets a clear message (#88); CLI `--playlist` |
| Subtitles | **C** | CLI `--subs` only |
| Queue with a concurrency limit | **B** | limit applies only after a restart (AUD-04) |
| Download history | **B** | F-HIST-001/002 |
| Browser extension (Chrome) + bridge | **B** | opt-in, token pairing; #86, #93, #95 tests |
| Clipboard URL detection | **B** | opt-in |
| Update check | **B** | notify only, nothing installs |
| Authenticated sites (cookies) | **B** | browser cookies or a cookies file (I-7) |
| CLI mode | **B** | `tests/cli_test.rs`; `-f mp4` saves `.webm` (AUD-07) |
| BitTorrent / magnet | **D** | no code; see `TORRENT_ENGINE_AUDIT.md` |
| Bandwidth limit, scheduler, checksum, proxy setting, FTP | **D** | `grep` over `src/` finds none |
| System tray, notifications, keyboard shortcuts | **D** | F-GUI-004; no tray or notify crate; no keyboard handling |
| Localisation / RTL | **D** | no i18n code (AUD-17) |

## Build and release

- **CI** (`ci.yml`) runs on ubuntu, macOS and Windows:
  - `cargo test --all`
  - `clippy -D warnings`
  - `fmt --check`
  - a runtime smoke job that builds the release binary, runs `--version`, and performs one real segmented CLI download
  - plus `cargo audit` on ubuntu
- **Release** (`release.yml`) builds four targets: macOS arm64 and x86_64, Windows x86_64, Linux x86_64. Each ships as a `tar.gz`/`zip` of one bare binary, with a `SHA256SUMS.txt`.
- The macOS `.dmg` (bundling yt-dlp, ffmpeg, ffprobe and Deno) is built by hand with `scripts/build-macos-app.sh`.
- Nothing is signed (AUD-18).
