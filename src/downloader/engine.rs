//! High-performance multi-threaded download engine
#![allow(
    dead_code,
    unused_imports,
    unused_variables,
    unused_mut,
    unused_assignments
)]

use crate::downloader::merger::{
    cleanup_segments, merge_segments, merging_temp_path, MergeProgress,
};
// progress types already imported above
use crate::downloader::progress::{
    DownloadProgress, DownloadStatus, StallDetector, STALL_ABORT_TIMEOUT, STALL_DETECTION_SECONDS,
};
use crate::downloader::resume_guard::{
    read_sidecar, remove_sidecar, sidecar_path, write_sidecar, ResumeIdentity,
};
use crate::downloader::segment::{calculate_segments, download_segment, SegmentProgress};
use crate::extractor::ytdlp::{find_aria2c, isolate_ytdlp};
use crate::utils::OutputFormat;
use anyhow::Result;
use futures::stream::{self, StreamExt};
use reqwest::Client;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::process::Command as AsyncCommand;
use tokio::sync::{mpsc, Mutex};
use tokio::time::sleep;
use tokio::time::{timeout, Duration as TokioDuration};
use tracing::{debug, error, info, warn};

fn parse_yt_dlp_progress(line: &str) -> Option<(f64, f64, u64)> {
    // Expected format: [download]  42.5% of ~ 150.00MiB at  5.20MiB/s ETA 00:15
    if !line.contains('%') {
        return None;
    }

    // 1. Parse Percentage
    let pct_pos = line.find('%')?;
    let before = &line[..pct_pos];
    let mut num_start = before.len();
    for (i, c) in before.chars().rev().enumerate() {
        if c.is_ascii_digit() || c == '.' {
            num_start = before.len() - i - 1;
        } else if num_start != before.len() {
            break;
        }
    }
    if num_start >= before.len() {
        return None;
    }
    let num_str = &before[num_start..].trim();
    let pct = num_str.parse::<f64>().ok()?;

    // 2. Parse Total Size (look for "of " or "of ~ ")
    let mut total_bytes = 0;
    if let Some(of_idx) = line.find(" of ") {
        let after_of = &line[of_idx + 4..];
        // Check for "~" (approximate)
        let size_str_start = if after_of.trim_start().starts_with('~') {
            if let Some(tilde_pos) = after_of.find('~') {
                &after_of[tilde_pos + 1..]
            } else {
                after_of
            }
        } else {
            after_of
        };

        // Find the end of the size string (usually before " at ")
        let size_end = size_str_start.find(" at ").unwrap_or(size_str_start.len());
        let size_token = size_str_start[..size_end].trim();

        // Parse number and unit
        let mut idx = 0;
        for (i, ch) in size_token.chars().enumerate() {
            if ch.is_ascii_digit() || ch == '.' {
                idx = i + 1;
            } else {
                break;
            }
        }

        if idx > 0 {
            if let Ok(num) = size_token[..idx].parse::<f64>() {
                let unit = size_token[idx..].trim();
                total_bytes = match unit {
                    "KiB" => (num * 1024.0) as u64,
                    "MiB" => (num * 1024.0 * 1024.0) as u64,
                    "GiB" => (num * 1024.0 * 1024.0 * 1024.0) as u64,
                    "B" | "" => num as u64,
                    _ => num as u64,
                };
            }
        }
    }

    // 3. Parse Speed (look for ' at ' and '/s')
    let mut speed_bps = 0.0;
    if let Some(at_idx) = line.find(" at ") {
        let after = &line[at_idx + 4..];
        if let Some(slash_idx) = after.find("/s") {
            let token = &after[..slash_idx].trim();
            let mut idx = 0;
            for (i, ch) in token.chars().enumerate() {
                if ch.is_ascii_digit() || ch == '.' {
                    idx = i + 1;
                } else {
                    break;
                }
            }
            if idx > 0 {
                if let Ok(num) = token[..idx].parse::<f64>() {
                    let unit = token[idx..].trim();
                    speed_bps = match unit {
                        "KiB" => num * 1024.0,
                        "MiB" => num * 1024.0 * 1024.0,
                        "GiB" => num * 1024.0 * 1024.0 * 1024.0,
                        "B" | "" => num,
                        _ => num,
                    };
                }
            }
        }
    }

    Some((pct, speed_bps, total_bytes))
}

/// Options that tune the yt-dlp invocation used for YouTube / HLS / complex
/// sources.
///
/// Semantics ported from the legacy `rustloader2` CLI (`src/cli.rs`,
/// `src/downloader.rs`). These map the CLI's ergonomic flags onto the yt-dlp
/// arguments the engine already shells out with — they do **not** introduce a
/// second download code path. `YtDlpOptions::default()` reproduces the engine's
/// historical invocation exactly.
#[derive(Debug, Clone, Default)]
pub struct YtDlpOptions {
    /// Maximum video height (e.g. 480/720/1080). `None` => best available.
    pub quality: Option<u32>,
    /// Verbatim yt-dlp `-f` selector that overrides the `quality`-derived one
    /// (video mode only; `audio_only` still wins). Set per-download by the
    /// queue path via [`PageFallback`] so a fallback re-extraction honours the
    /// format the user actually picked instead of re-deciding from scratch.
    pub format_spec: Option<String>,
    /// Extract audio only (maps to yt-dlp `-x`).
    pub audio_only: bool,
    /// Audio format when extracting audio (e.g. "mp3").
    pub audio_format: Option<String>,
    /// Remux the downloaded video into this container (yt-dlp
    /// `--remux-video`, e.g. "mp4"/"webm"/"mkv") — a lossless container
    /// change, not a re-encode. Ignored when `audio_only` is set. `None`
    /// (the default) keeps the source container.
    pub remux_video: Option<String>,
    /// Download subtitles (`--write-subs --sub-langs all`).
    pub subtitles: bool,
    /// Download the whole playlist (`--yes-playlist`).
    pub playlist: bool,
    /// Clip start time (e.g. 00:01:00).
    pub start_time: Option<String>,
    /// Clip end time (e.g. 00:02:00).
    pub end_time: Option<String>,
    /// Audio bitrate passed to the ffmpeg postprocessor (e.g. "128K").
    pub audio_bitrate: Option<String>,
    /// Cookie source for sites that require authentication (e.g. YouTube's
    /// anti-bot check). Default (empty) emits no cookie arguments.
    pub cookies: crate::utils::CookieConfig,
    /// Opt in to `--downloader aria2c` when an external `aria2c` is detected
    /// (F-DL-001, Shape A). Defaults to `false`: yt-dlp only delegates to an
    /// external downloader for plain `http`/`https`/`ftp`/`ftps` transfers —
    /// HLS/DASH (the primary reason `download_via_ytdlp` exists) always stays
    /// on yt-dlp's native downloader regardless of this flag, since aria2c
    /// doesn't support those protocols. For the transfers it does apply to,
    /// yt-dlp does not forward aria2c's own progress into its usual
    /// `[download] X%` lines until the transfer completes (verified against
    /// yt-dlp's `ExternalFD` — see `build_ytdlp_args`'s doc comment), so this
    /// stays opt-in until that's addressed.
    pub use_aria2c: bool,
    /// Emit `--no-check-certificates` (verified against yt-dlp 2026.07.04's
    /// own `--help`): suppress HTTPS certificate validation. Per-download
    /// opt-in escape hatch for hosts with broken certs (hostname-mismatch
    /// CDNs); NEVER a global default — see the unsafe-labelled checkbox and
    /// `DownloadEngine::with_insecure_tls`.
    pub no_check_certificates: bool,
}

/// Build the yt-dlp argument vector for the given options, URL and output path.
///
/// With [`YtDlpOptions::default()`] this returns exactly the engine's historical
/// argument list (`-f best --newline --no-warnings --progress -o <out> <url>`),
/// so the GUI download path is unchanged. Extra arguments are only emitted when
/// the corresponding option is set, which is how the CLI flags become real
/// behaviour instead of cosmetics.
///
/// `aria2c_available` is the caller's already-resolved decision (opt-in
/// `YtDlpOptions::use_aria2c` AND a live [`find_aria2c`] detection) to add
/// `--downloader aria2c` (F-DL-001, Shape A) — this function only decides
/// whether to emit the flag, not whether aria2c should be used at all.
///
/// This never bundles or depends on aria2c (I-9 / ADR-0002): `--downloader
/// aria2c` just tells yt-dlp the *name* of an external downloader to look for
/// on its own `PATH`, the same way `-f`/`ffmpeg` postprocessing already
/// relies on an external `ffmpeg`. Confirmed via yt-dlp's own `--help`
/// (`--downloader [PROTO:]NAME`, alias `--external-downloader`) and its
/// `downloader/external.py` source: `Aria2cFD.SUPPORTED_PROTOCOLS = ('http',
/// 'https', 'ftp', 'ftps')` — HLS/DASH transfers silently keep using yt-dlp's
/// native downloader either way, and `ExternalFD.real_download` only calls
/// yt-dlp's progress hook once, on completion, for protocols aria2c *does*
/// take over — hence `YtDlpOptions::use_aria2c` defaulting to `false`.
pub fn build_ytdlp_args(
    opts: &YtDlpOptions,
    url: &str,
    output: &str,
    aria2c_available: bool,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();

    if opts.audio_only {
        args.push("-x".to_string());
        if let Some(fmt) = &opts.audio_format {
            args.push("--audio-format".to_string());
            args.push(fmt.clone());
        }
    } else {
        let selector = match (&opts.format_spec, opts.quality) {
            // A caller-supplied selector (the queue path's PageFallback) is
            // the user's already-made choice — it outranks the quality knob.
            (Some(spec), _) => spec.clone(),
            (None, Some(h)) => {
                format!("bestvideo[height<={h}]+bestaudio/best[height<={h}]/best")
            }
            // A bare `best` makes yt-dlp reject HLS master playlists with
            // "Requested format is not available". `bestvideo*+bestaudio/best`
            // resolves HLS/DASH variants (merging video+audio when split) and
            // still falls back to a single progressive stream via `/best`.
            (None, None) => "bestvideo*+bestaudio/best".to_string(),
        };
        args.push("-f".to_string());
        args.push(selector);
    }

    if !opts.audio_only {
        if let Some(container) = &opts.remux_video {
            args.push("--remux-video".to_string());
            args.push(container.clone());
        }
    }

    if let Some(bitrate) = &opts.audio_bitrate {
        args.push("--postprocessor-args".to_string());
        args.push(format!("ffmpeg:-b:a {bitrate}"));
    }

    if opts.subtitles {
        args.push("--write-subs".to_string());
        args.push("--sub-langs".to_string());
        args.push("all".to_string());
    }

    if opts.playlist {
        args.push("--yes-playlist".to_string());
    }

    if opts.start_time.is_some() || opts.end_time.is_some() {
        let start = opts.start_time.clone().unwrap_or_else(|| "0".to_string());
        let end = opts.end_time.clone().unwrap_or_else(|| "inf".to_string());
        args.push("--download-sections".to_string());
        args.push(format!("*{start}-{end}"));
    }

    // Cookie source (if configured) for authenticated sites. Default config
    // appends nothing, so the historical argument list is unchanged.
    opts.cookies.append_args(&mut args);

    if aria2c_available {
        args.push("--downloader".to_string());
        args.push("aria2c".to_string());
    }

    if opts.no_check_certificates {
        args.push("--no-check-certificates".to_string());
    }

    args.push("--newline".to_string());
    args.push("--no-warnings".to_string());
    args.push("--progress".to_string());
    args.push("-o".to_string());
    args.push(output.to_string());
    // Everything after `--` is a URL, never an option.
    args.push("--".to_string());
    args.push(url.to_string());

    args
}

/// The original page URL (and the yt-dlp `-f` selector for the format chosen
/// from it) behind a resolved direct media URL.
///
/// The queue path hands the engine a *direct* URL that the extractor resolved
/// from a page. When the native path can't serve that URL (probe failure,
/// non-media Content-Type), the yt-dlp fallback must NOT retry the direct URL:
/// sites with signed/session-bound URLs (TikTok, YouTube DASH) 403 yt-dlp's
/// `[generic]` extractor exactly like they 403'd the probe (B-DL-008). yt-dlp
/// needs the page URL it has an extractor for, plus the format the user chose.
#[derive(Debug, Clone)]
pub struct PageFallback {
    /// The original page URL the direct URL was extracted from.
    pub page_url: String,
    /// Ready-made yt-dlp `-f` value reproducing the chosen format.
    pub format_spec: Option<String>,
}

impl PageFallback {
    /// Build a fallback from the chosen format's identity.
    ///
    /// `video_only` (vcodec present, acodec "none" — DASH-split video) needs
    /// `+bestaudio` so the fallback download isn't silent; a complete format
    /// re-selects itself by id. Both end in `/best` so the fallback still
    /// degrades to *a* download if the id no longer exists on re-extraction.
    pub fn new(page_url: String, format_id: &str, video_only: bool) -> Self {
        let format_spec = if video_only {
            format!("{format_id}+bestaudio/{format_id}/best")
        } else {
            format!("{format_id}/best")
        };
        Self {
            page_url,
            format_spec: Some(format_spec),
        }
    }
}

/// Pick the URL and `-f` override the yt-dlp fallback should run with:
/// the original page URL + chosen-format spec when the caller supplied them,
/// otherwise the URL the engine was driving (the CLI path, where `url` already
/// IS the page URL).
fn ytdlp_fallback_target<'a>(
    url: &'a str,
    fallback: Option<&'a PageFallback>,
) -> (&'a str, Option<&'a str>) {
    match fallback {
        Some(f) => (f.page_url.as_str(), f.format_spec.as_deref()),
        None => (url, None),
    }
}

/// Download configuration
#[derive(Debug, Clone)]
pub struct DownloadConfig {
    pub segments: usize,                // Number of parallel segments (default: 16)
    pub connections_per_segment: usize, // Connections per segment (default: 1)
    pub chunk_size: usize,              // Chunk size for streaming (default: 8192)
    pub retry_attempts: usize,          // Retry attempts per segment (default: 3)
    pub retry_delay: Duration,          // Delay between retries
    pub enable_resume: bool,            // Enable resume capability
    pub request_delay: Duration,        // Delay between segment requests
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            segments: 16,
            connections_per_segment: 1,
            chunk_size: 8192,
            retry_attempts: 3,
            retry_delay: Duration::from_secs(2),
            enable_resume: true,
            request_delay: Duration::from_millis(100),
        }
    }
}

/// High-performance multi-threaded download engine
pub struct DownloadEngine {
    client: Client,
    config: DownloadConfig,
    ytdlp_options: YtDlpOptions,
    /// Program the yt-dlp path spawns. Always `"yt-dlp"` (resolved via PATH,
    /// unchanged behaviour) except in tests, which point it at a stub script.
    ytdlp_program: String,
    /// Directory no download may be written into. `None` means Rustloader's
    /// own data directory; tests substitute a temporary one.
    protected_dir: Option<PathBuf>,
}

/// Upper bound on establishing a connection (TCP + TLS handshake) for the
/// native download client. Deliberately a *connect* timeout, not a total
/// request timeout: reqwest's `ClientBuilder::timeout` covers the entire
/// request INCLUDING the body read, which made every native transfer whose
/// body took >30s fail (slow links could never complete `download_simple`,
/// and segmented downloads churned through forced retries every 30s).
/// Body-read liveness is bounded separately by `STALL_ABORT_TIMEOUT`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Temp path for `download_simple`'s in-flight bytes: `<file_name>.part0`
/// next to the output. Deliberately the same naming `calculate_segments`
/// gives segment 0, so everything that already cleans up part files (the
/// queue's cancel/remove artifact cleanup, the resume-guard's stale-part
/// discard) covers this file without learning a new pattern. The two paths
/// never run concurrently for the same output, so the shared name is safe.
/// Bytes per second between two cumulative readings.
///
/// The aggregate can go DOWN: a resume whose `Range` the server ignored
/// truncates that part file, so the segment's next reading restarts near zero
/// while the sum was captured a second earlier. A plain `a - b` underflows
/// there — a debug-build panic that kills the progress task (freezing progress
/// for the rest of the download and making the stall watchdog fire on a
/// transfer that is fine), and in release a wrapped ~1.8e19 B/s reported to the
/// GUI.
fn throughput(total_downloaded: u64, last_downloaded: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs <= 0.0 {
        return 0.0;
    }
    total_downloaded.saturating_sub(last_downloaded) as f64 / elapsed_secs
}

fn simple_temp_path(output_path: &Path) -> PathBuf {
    let mut name = output_path.file_name().unwrap_or_default().to_os_string();
    name.push(".part0");
    match output_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(&name),
        _ => PathBuf::from(name),
    }
}

/// The first free name at or after `desired`: `clip.bin`, then
/// `clip (1).bin`, `clip (2).bin`, …
///
/// Only ever applied to a *content-derived* name — one taken from
/// `Content-Disposition` or the URL basename rather than chosen by the caller.
/// Hosts hand out the same suggested name routinely (`export.bin` for every
/// export, `/download?id=N` all resolving to one basename), and `rename`
/// replaces the destination silently on unix, so publishing straight onto it
/// destroys an earlier completed download with no error anywhere.
async fn non_colliding_path(desired: &Path) -> PathBuf {
    if !tokio::fs::try_exists(desired).await.unwrap_or(false) {
        return desired.to_path_buf();
    }

    let parent = desired.parent();
    let stem = desired.file_stem().unwrap_or_default().to_os_string();
    let extension = desired.extension().map(|ext| ext.to_os_string());

    for suffix in 1..=MAX_NAME_COLLISION_SUFFIX {
        let mut name = stem.clone();
        name.push(format!(" ({suffix})"));
        if let Some(extension) = &extension {
            name.push(".");
            name.push(extension);
        }
        let candidate = match parent {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(&name),
            _ => PathBuf::from(&name),
        };
        if !tokio::fs::try_exists(&candidate).await.unwrap_or(false) {
            return candidate;
        }
    }

    // Every candidate taken: fall back to the caller's name rather than
    // failing a finished transfer.
    warn!(
        "No free name near {:?} after {} attempts; publishing over it",
        desired, MAX_NAME_COLLISION_SUFFIX
    );
    desired.to_path_buf()
}

/// How many `name (N).ext` candidates to try before giving up.
const MAX_NAME_COLLISION_SUFFIX: u32 = 999;

impl DownloadEngine {
    /// Create new download engine with configuration
    pub fn new(config: DownloadConfig) -> Self {
        let client = Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/91.0.4472.124 Safari/537.36")
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .expect("Failed to create HTTP client");

        Self {
            client,
            config,
            ytdlp_options: YtDlpOptions::default(),
            ytdlp_program: "yt-dlp".to_string(),
            protected_dir: None,
        }
    }

    /// Configure the yt-dlp options used by the yt-dlp download path
    /// (builder-style). Defaults preserve the engine's historical behaviour.
    pub fn with_ytdlp_options(mut self, options: YtDlpOptions) -> Self {
        self.ytdlp_options = options;
        self
    }

    /// A per-task copy of this engine that skips TLS certificate validation
    /// on BOTH download paths: the native client accepts invalid certs
    /// (`danger_accept_invalid_certs`, reqwest 0.12) and the yt-dlp path adds
    /// `--no-check-certificates`. The user's per-download "Ignore certificate
    /// errors (unsafe)" opt-in — the shared engine is never mutated, so every
    /// unflagged task keeps full validation.
    pub fn with_insecure_tls(&self) -> Self {
        let client = Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/91.0.4472.124 Safari/537.36")
            .connect_timeout(CONNECT_TIMEOUT)
            .danger_accept_invalid_certs(true)
            .build()
            .expect("Failed to create HTTP client");

        Self {
            client,
            config: self.config.clone(),
            ytdlp_options: YtDlpOptions {
                no_check_certificates: true,
                ..self.ytdlp_options.clone()
            },
            ytdlp_program: self.ytdlp_program.clone(),
            protected_dir: self.protected_dir.clone(),
        }
    }

    /// Test-only: swap the spawned yt-dlp program for a stub so the yt-dlp
    /// path's process handling can be exercised without a real yt-dlp or
    /// PATH mutation.
    #[cfg(test)]
    fn with_ytdlp_program(mut self, program: &str) -> Self {
        self.ytdlp_program = program.to_string();
        self
    }

    /// A provisional title for a URL the native engine downloads directly
    /// (the probe's `Content-Type` is media or a generic binary): the URL's
    /// own file name, which is also what yt-dlp's generic extractor reports.
    /// Callers use it to skip yt-dlp extraction (seconds of start-up) for
    /// plain files. `None` when the probe fails or the content needs yt-dlp.
    pub async fn direct_download_title(&self, url: &str) -> Option<String> {
        let probe = self.probe(url).await.ok()?;
        if !is_direct_media(probe.content_type.as_deref()) {
            return None;
        }
        let name = probe.final_url.as_deref().and_then(url_basename);
        let stem = name
            .as_deref()
            .and_then(|n| Path::new(n).file_stem())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Some(stem.unwrap_or_else(|| "download".to_string()))
    }

    /// Test-only: guard a temporary directory instead of the real data
    /// directory, so tests never write next to the user's database.
    #[cfg(test)]
    fn with_protected_dir(mut self, dir: &Path) -> Self {
        self.protected_dir = Some(dir.to_path_buf());
        self
    }

    /// Download file with progress tracking.
    ///
    /// `output_path`'s extension is treated as **provisional** (callers derive
    /// it from the requested mode/UI before anything is fetched): the engine
    /// finalizes the extension from what is actually downloaded — the probe's
    /// `Content-Type` (falling back to the redirect-resolved URL path's
    /// extension) on the native path, and yt-dlp's own chosen container on
    /// the yt-dlp path — and returns the path the file was really saved
    /// under. In-flight artifacts (`.partN`, the resume sidecar) stay keyed
    /// to the caller's `output_path`, so cancel/remove cleanup and the
    /// cross-session resume identity guard are unaffected; only the final
    /// rename adopts the corrected name.
    pub async fn download(
        &self,
        url: &str,
        output_path: &Path,
        progress_tx: mpsc::Sender<DownloadProgress>,
    ) -> Result<PathBuf> {
        self.download_with_fallback(url, None, OutputFormat::Best, output_path, progress_tx)
            .await
    }

    /// [`download`](Self::download), plus the page-URL identity the yt-dlp
    /// fallback should use instead of `url` (see [`PageFallback`]). Callers
    /// whose `url` is already a page URL (the CLI) use `download`; the queue
    /// path, whose `url` is a resolved direct URL, passes the original page
    /// URL here so a probe failure doesn't retry a dead direct URL (B-DL-008).
    /// `output_format` is the user's container/audio choice (B-GUI-005). It
    /// only affects the yt-dlp path (remux/extract-audio are ffmpeg
    /// post-steps); `Best` is a strict no-op and callers that force a
    /// conversion route to yt-dlp by handing the engine a page URL (the
    /// actor's `get_download_url` does this), the same move as HLS and
    /// video-only picks.
    pub async fn download_with_fallback(
        &self,
        url: &str,
        fallback: Option<PageFallback>,
        output_format: OutputFormat,
        output_path: &Path,
        progress_tx: mpsc::Sender<DownloadProgress>,
    ) -> Result<PathBuf> {
        debug!("🚀🚀🚀 [ENGINE-ENTRY] download() ENTERED - First line executed!");
        debug!("    URL: {}", url);
        debug!("    Output: {:?}", output_path);

        // Ensure the destination directory exists before any writer (the segmented
        // `.partN` files, the simple `.part0`, or yt-dlp's own output) touches it.
        // A missing `-o` directory otherwise surfaced as a per-segment
        // "No such file or directory (os error 2)" that the friendly-error mapper
        // then reported as the misleading "Unable to process this URL" — a
        // filesystem problem masquerading as a bad URL (B-DL-007).
        let protected = match &self.protected_dir {
            Some(dir) => Some(dir.clone()),
            None => crate::utils::protected_data_dir(),
        };
        ensure_output_dir(output_path, protected.as_deref())?;

        // Send a conservative initial progress so GUI can show a task entry immediately
        debug!("📤 [ENGINE] Sending initial progress (Initializing)...");
        let mut initial = DownloadProgress::new(0, 1);
        initial.status = DownloadStatus::Initializing;
        if let Err(e) = progress_tx.send(initial.clone()).await {
            error!("⚠️ [ENGINE] Failed to send initial progress: {}", e);
            warn!("Failed to send initial progress: {}", e);
        } else {
            debug!("✅ [ENGINE] Initial progress sent");
        }

        // Route on WHAT THE URL ACTUALLY IS, not its site name. Probe the URL
        // with a SINGLE ranged GET (`Range: bytes=0-0`) and let the response's
        // Content-Type decide the path:
        //   • a direct media stream (video/*, audio/*, octet-stream) → native
        //     engine (segmented or simple);
        //   • anything else — HTML pages, HLS/DASH manifests, unknown types — or
        //     a probe failure → yt-dlp, which resolves and muxes the real streams.
        // yt-dlp runs on the page URL itself, so every yt-dlp-supported site (and
        // HLS/DASH) is handled here with NO per-site special-casing, and a 200
        // HTML body is never mistaken for a media file.
        //
        // The ranged GET is also HEAD-independent: HEAD-based probing was
        // unreliable (reqwest's `content_length()` on a HEAD response reflects the
        // empty body, not the `Content-Length` header, so size came back 0 and the
        // segmented path was never taken).
        debug!(
            "🔍 [ENGINE] Probing server (ranged GET) for range support, size, and content type..."
        );
        let probe = match self.probe(url).await {
            Ok(p) => {
                debug!(
                    "   - supports_ranges={}, file_size={}, content_type={:?}",
                    p.supports_ranges, p.size, p.content_type
                );
                p
            }
            Err(e) => {
                info!("🔀 [ENGINE] Taking path: yt-dlp fallback (probe failed)");
                warn!("⚠️ [ENGINE] Probe failed, falling back to yt-dlp: {}", e);
                let (ytdlp_url, format_spec) = ytdlp_fallback_target(url, fallback.as_ref());
                if ytdlp_url != url {
                    info!(
                        "🔀 [ENGINE] yt-dlp fallback runs on the original page URL {} (format spec {:?}), not the direct URL",
                        ytdlp_url, format_spec
                    );
                }
                return self
                    .download_via_ytdlp(
                        ytdlp_url,
                        format_spec,
                        &output_format,
                        output_path,
                        progress_tx,
                    )
                    .await;
            }
        };

        // Content-Type-based routing: anything that isn't a direct media stream
        // (HTML pages, HLS/DASH manifests, unknown types) goes to yt-dlp.
        if !is_direct_media(probe.content_type.as_deref()) {
            info!(
                "🔀 [ENGINE] Taking path: yt-dlp (not a direct media URL; content_type={:?})",
                probe.content_type
            );
            let (ytdlp_url, format_spec) = ytdlp_fallback_target(url, fallback.as_ref());
            if ytdlp_url != url {
                info!(
                    "🔀 [ENGINE] yt-dlp fallback runs on the original page URL {} (format spec {:?}), not the direct URL",
                    ytdlp_url, format_spec
                );
            }
            return self
                .download_via_ytdlp(
                    ytdlp_url,
                    format_spec,
                    &output_format,
                    output_path,
                    progress_tx,
                )
                .await;
        }

        info!(
            "🔀 [ENGINE] Direct media URL (content_type={:?}) - using native engine",
            probe.content_type
        );
        let (supports_ranges, file_size) = (probe.supports_ranges, probe.size);

        // Finding 3: the probe just told us what this URL actually serves, so
        // derive the real extension now (Content-Type → URL path → keep the
        // caller's). Only the completed file is renamed to this — everything
        // in flight stays on the caller's provisional name.
        let final_path = content_derived_output_path(
            output_path,
            probe.content_type.as_deref(),
            probe.final_url.as_deref(),
            probe.content_disposition.as_deref(),
        );

        // Initialize progress
        info!(
            "📊 [ENGINE] Initializing progress with file_size={} and segments={}",
            file_size, self.config.segments
        );
        let mut progress = DownloadProgress::new(file_size, self.config.segments);

        // Send initial progress
        debug!("📤 [ENGINE] Sending initial progress (based on probed file size)...");
        if let Err(e) = progress_tx.send(progress.clone()).await {
            warn!(
                "⚠️ [ENGINE] Failed to send initial progress (probed): {}",
                e
            );
            warn!("Failed to send initial progress: {}", e);
        }

        // Determine download strategy
        if !supports_ranges || file_size < 1024 * 1024 {
            // < 1MB or no range support
            info!("🔀 [ENGINE] Taking path: simple download (no ranges or small file). supports_ranges={}, file_size={}", supports_ranges, file_size);
            info!("📥 [ENGINE] Using simple download (no ranges or small file). supports_ranges={}, file_size={}", supports_ranges, file_size);
            return self
                .download_simple(url, output_path, &final_path, progress_tx)
                .await;
        }

        info!("📦 [ENGINE] Using segmented download path (ranges supported and file large enough)");

        // Calculate segments
        let segments = calculate_segments(file_size, self.config.segments, output_path);
        progress.total_segments = segments.len();

        // Cross-session resume identity guard (F-DL-003): #28/#29 made a
        // segment's resume-from-written-bytes safe against a range that's
        // silently ignored by the server, but say nothing about whether the
        // `.partN` files on disk actually belong to *this* download's plan —
        // a segment-count change between sessions, or a different download
        // reusing this same `output_path`, would otherwise get silently
        // appended into (wrong offsets, or a foreign file's bytes spliced
        // in). Require a sidecar identity match (URL + file_size +
        // segment_count) before trusting any existing part; on any mismatch,
        // or when resume is disabled, discard this plan's parts so the
        // segment loop below starts clean instead of corrupting silently.
        let resume_sidecar = sidecar_path(output_path);
        if self.config.enable_resume {
            let current_identity = ResumeIdentity::new(url, file_size, self.config.segments)
                .with_validators(probe.etag.clone(), probe.last_modified.clone());
            let trusted = read_sidecar(&resume_sidecar).await.as_ref() == Some(&current_identity);
            if !trusted {
                let stale_paths: Vec<PathBuf> = segments.iter().map(|s| s.path.clone()).collect();
                if let Err(e) = cleanup_segments(&stale_paths).await {
                    warn!("Failed to discard stale/foreign segment parts: {}", e);
                }
            }
            if let Err(e) = write_sidecar(&resume_sidecar, &current_identity).await {
                warn!("Failed to write resume identity sidecar: {}", e);
            }
        } else {
            let stale_paths: Vec<PathBuf> = segments.iter().map(|s| s.path.clone()).collect();
            if let Err(e) = cleanup_segments(&stale_paths).await {
                warn!("Failed to discard segment parts (resume disabled): {}", e);
            }
            remove_sidecar(&resume_sidecar).await;
        }

        // Create channels for segment progress
        let (segment_progress_tx, mut segment_progress_rx) = mpsc::channel::<SegmentProgress>(100);

        // Track segment completion
        let segment_progress = Arc::new(Mutex::new(vec![0u64; segments.len()]));

        // Clone for task closures
        let client = self.client.clone();
        let retry_attempts = self.config.retry_attempts;
        let retry_delay = self.config.retry_delay;
        let request_delay = self.config.request_delay;
        let segment_progress_clone = Arc::clone(&segment_progress);
        let if_range = probe.if_range().map(str::to_string);

        // Download all segments in parallel
        let segments_for_tasks = segments.clone();
        let download_tasks = stream::iter(segments_for_tasks.into_iter().enumerate())
            .map(|(i, segment)| {
                let client = client.clone();
                let segment_progress_tx = segment_progress_tx.clone();
                let segment_progress = Arc::clone(&segment_progress_clone);
                let if_range = if_range.clone();

                async move {
                    // Add delay between segment requests to avoid server throttling
                    if i > 0 {
                        sleep(request_delay).await;
                        debug!("✅ [ENGINE] Sleep before starting segment {} completed", i);
                    }

                    // Download segment
                    let result = download_segment(
                        &client,
                        url,
                        &segment,
                        segment_progress_tx,
                        retry_attempts,
                        retry_delay,
                        if_range.as_deref(),
                    )
                    .await;

                    debug!(
                        "✅ [ENGINE] download_segment completed for segment {}: success={}",
                        i,
                        result.is_ok()
                    );

                    // Update segment progress
                    if result.is_ok() {
                        let mut progress = segment_progress.lock().await;
                        progress[i] = segment.size;
                    }

                    (i, result)
                }
            })
            .buffer_unordered(self.config.segments);

        // Process segment downloads
        let mut completed_segments = 0;
        let mut download_error = None;

        // Create a task to handle segment progress updates
        let progress_tx_clone = progress_tx.clone();
        let segment_progress_clone_for_task = Arc::clone(&segment_progress_clone);
        let segments_count = segments.len();
        let segment_progress_task = tokio::spawn(async move {
            let mut total_downloaded = 0u64;
            let mut last_update_time = std::time::Instant::now();
            let mut last_downloaded = 0u64;

            while let Some(segment_progress) = segment_progress_rx.recv().await {
                // Update segment progress
                let mut progress_vec = segment_progress_clone_for_task.lock().await;
                progress_vec[segment_progress.segment_id] = segment_progress.downloaded_bytes;

                // Calculate total progress
                total_downloaded = progress_vec.iter().sum();

                // Update overall progress every second
                let now = std::time::Instant::now();
                if now.duration_since(last_update_time) >= Duration::from_secs(1) {
                    let elapsed = now.duration_since(last_update_time).as_secs_f64();
                    let speed = throughput(total_downloaded, last_downloaded, elapsed);

                    // Send progress update
                    let mut progress = DownloadProgress::new(file_size, segments_count);
                    progress.update(total_downloaded, speed);
                    progress.status = DownloadStatus::Downloading;

                    if let Err(e) = progress_tx_clone.send(progress).await {
                        warn!("⚠️ [ENGINE] Failed to send aggregated progress: {}", e);
                        warn!("Failed to send progress update: {}", e);
                        break;
                    } else {
                        debug!("✅ [ENGINE] Sent aggregated progress to progress_tx_clone");
                    }

                    last_update_time = now;
                    last_downloaded = total_downloaded;
                }
            }
        });

        // Stall watchdog: classify the download as stalled and surface a
        // `DownloadStatus::Stalled` event if no forward progress is observed
        // within the stall threshold (`STALL_DETECTION_SECONDS`). This is the
        // automatic stall detection the engine previously lacked; it flows
        // through the same `progress_tx` the GUI and CLI already consume.
        let stall_progress = Arc::clone(&segment_progress_clone);
        let stall_tx = progress_tx.clone();
        let stall_watchdog = tokio::spawn(async move {
            let mut detector = StallDetector::new();
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            ticker.tick().await; // consume the immediate first tick
            let mut reported = false;
            loop {
                ticker.tick().await;
                // The only other way out is a failed send, and a send is only
                // attempted on a fresh stall transition — so once a stall has
                // been reported and progress stays frozen, nothing ever ends
                // this loop. Its `.abort()` lives in the download future, which
                // pause/cancel kills, so pausing an already-stalled download
                // (the natural reaction) leaked this task, its progress sender
                // and its Arc for the life of the process.
                if stall_tx.is_closed() {
                    break;
                }
                let downloaded: u64 = { stall_progress.lock().await.iter().sum() };
                if detector.record(downloaded) {
                    // Progress resumed; allow a fresh stall report later.
                    reported = false;
                } else if detector.is_stalled() && !reported {
                    reported = true;
                    warn!(
                        "⏱️ [ENGINE] Download stalled (no progress for {STALL_DETECTION_SECONDS}s)"
                    );
                    let mut progress = DownloadProgress::new(file_size, segments_count);
                    progress.downloaded_bytes = downloaded;
                    progress.stalled();
                    if stall_tx.send(progress).await.is_err() {
                        break;
                    }
                }
            }
        });

        // Wait for all segments to complete
        tokio::pin!(download_tasks);

        while let Some((segment_id, result)) = download_tasks.next().await {
            match result {
                Ok(()) => {
                    completed_segments += 1;
                    debug!("Segment {} completed", segment_id);
                }
                Err(e) => {
                    error!("Segment {} failed: {}", segment_id, e);
                    download_error = Some(e);
                    break;
                }
            }
        }

        // Abort the progress + stall-watchdog tasks
        segment_progress_task.abort();
        stall_watchdog.abort();

        // Check if download failed
        if let Some(error) = download_error {
            let mut failed_progress = progress.clone();
            failed_progress.failed(error.to_string());

            if let Err(e) = progress_tx.send(failed_progress).await {
                warn!("Failed to send failed progress: {}", e);
            }

            return Err(error);
        }

        // Update progress to merging state
        progress.update_segment(completed_segments);
        progress.status = DownloadStatus::Merging;
        if let Err(e) = progress_tx.send(progress.clone()).await {
            warn!("Failed to send merging progress: {}", e);
        }

        // Create channel for merge progress
        let (merge_progress_tx, mut merge_progress_rx) = mpsc::channel::<MergeProgress>(10);

        let segments_paths: Vec<PathBuf> = segments.iter().map(|s| s.path.clone()).collect();

        // Merge into a temp beside the output and publish with a rename, so an
        // interrupted merge can never leave a truncated file under the real
        // name — the same shape `download_simple` uses (B-DL-005). Merging in
        // place meant a cancel mid-merge left a plausible-looking, corrupt
        // media file that no cleanup removes.
        let merge_target = merging_temp_path(output_path);

        // Deliberately NOT a `tokio::spawn`: the merge must not outlive this
        // future. Pause/cancel abort the task awaiting it, and a detached
        // merge would keep writing — racing the queue's artifact cleanup, and
        // letting a prompt resume start a second merge over the first.
        let merge_fut = merge_segments(&segments_paths, &merge_target, Some(merge_progress_tx));
        tokio::pin!(merge_fut);

        let merge_result = loop {
            tokio::select! {
                result = &mut merge_fut => break result,
                Some(merge_progress) = merge_progress_rx.recv() => {
                    progress.downloaded_bytes = merge_progress.total_bytes;
                    progress.segments_completed = merge_progress.segment_index + 1;

                    if let Err(e) = progress_tx.send(progress.clone()).await {
                        warn!("Failed to send merge progress: {}", e);
                    }
                }
            }
        };

        if let Err(e) = merge_result {
            error!("Merge failed: {}", e);
            let _ = tokio::fs::remove_file(&merge_target).await;

            let mut failed_progress = progress.clone();
            failed_progress.failed(e.to_string());

            if let Err(e) = progress_tx.send(failed_progress).await {
                warn!("Failed to send merge failed progress: {}", e);
            }

            return Err(e);
        }

        if let Err(e) = tokio::fs::rename(&merge_target, output_path).await {
            error!("Failed to publish the merged file: {}", e);
            let _ = tokio::fs::remove_file(&merge_target).await;

            let mut failed_progress = progress.clone();
            failed_progress.failed(e.to_string());

            if let Err(e) = progress_tx.send(failed_progress).await {
                warn!("Failed to send merge failed progress: {}", e);
            }

            return Err(e.into());
        }

        // Clean up segment files
        if let Err(e) = cleanup_segments(&segments_paths).await {
            warn!("Failed to clean up segments: {}", e);
        }
        remove_sidecar(&resume_sidecar).await;

        // Publish under the content-derived name (finding 3). Best-effort:
        // if the rename fails, the download is still complete under the
        // caller's provisional name, so degrade to that rather than failing
        // a finished transfer.
        let final_path = if final_path != output_path {
            let final_path = non_colliding_path(&final_path).await;
            match tokio::fs::rename(output_path, &final_path).await {
                Ok(()) => final_path,
                Err(e) => {
                    warn!(
                        "Failed to rename {:?} to content-derived {:?}: {}",
                        output_path, final_path, e
                    );
                    output_path.to_path_buf()
                }
            }
        } else {
            final_path
        };

        // Mark as completed
        progress.complete();
        if let Err(e) = progress_tx.send(progress).await {
            warn!("Failed to send completed progress: {}", e);
        }

        Ok(final_path)
    }

    /// Fallback downloader using yt-dlp for HLS / complex streams.
    ///
    /// The caller's `output_path` extension is provisional: yt-dlp gets a
    /// `%(ext)s` output template so it names the file by the container it
    /// actually produces (finding 3), and the path of the file it wrote is
    /// what's returned.
    async fn download_via_ytdlp(
        &self,
        url: &str,
        format_spec: Option<&str>,
        output_format: &OutputFormat,
        output_path: &Path,
        progress_tx: mpsc::Sender<DownloadProgress>,
    ) -> Result<PathBuf> {
        debug!("download_via_ytdlp called for URL: {}", url);

        // Clone the sender before spawning any background tasks and
        // use a best-effort initial send so a dropped receiver doesn't fail us.
        let progress_tx_for_spawn = progress_tx.clone();

        debug!("📤 [YT-DLP] Sending initial 0% progress (best-effort)");
        let mut initial = DownloadProgress::new(0, 1);
        initial.status = DownloadStatus::Downloading;
        initial.downloaded_bytes = 0;
        initial.speed = 0.0;
        // Best-effort: don't propagate an error if receiver was dropped.
        let _ = progress_tx_for_spawn.send(initial.clone()).await;

        // Prepare command: yt-dlp with explicit progress flags. Arguments are
        // built from the configured options; with default options this is the
        // historical `-f best --newline --no-warnings --progress -o <out> <url>`.
        debug!("🔧 [YT-DLP] Spawning yt-dlp process...");
        // Absolute: yt-dlp runs from a private working directory, not ours.
        let out = ytdlp_output_template(
            &std::path::absolute(output_path).unwrap_or_else(|_| output_path.to_path_buf()),
        );
        // aria2c is only ever engaged when the caller opted in AND an
        // external aria2c is actually present (I-9: never bundled, detected
        // like any other external tool).
        let aria2c_available = self.ytdlp_options.use_aria2c && find_aria2c().is_some();
        debug!("🔧 [YT-DLP] aria2c_available={}", aria2c_available);
        // Per-download `-f` override (the PageFallback's chosen-format spec)
        // over the engine-wide options. The engine is shared across downloads
        // (Arc in QueueManager), so this must not mutate `self`.
        let mut opts = match format_spec {
            Some(spec) => YtDlpOptions {
                format_spec: Some(spec.to_string()),
                ..self.ytdlp_options.clone()
            },
            None => self.ytdlp_options.clone(),
        };
        // The user's output-format choice (B-GUI-005), applied on top:
        // a video container becomes a lossless `--remux-video`; an audio
        // format becomes `-x --audio-format` via the existing audio path;
        // `Best` changes nothing.
        if let Some(ext) = output_format.remux_ext() {
            opts.remux_video = Some(ext.to_string());
        } else if let Some(fmt) = output_format.audio_ext() {
            opts.audio_only = true;
            opts.audio_format = Some(fmt.to_string());
        }
        let args = build_ytdlp_args(&opts, url, &out, aria2c_available);
        debug!("🔧 [YT-DLP] Args: {:?}", args);
        let mut cmd = AsyncCommand::new(&self.ytdlp_program);
        isolate_ytdlp(&mut cmd);
        cmd.args(&args);
        // Pause/cancel stops a download by aborting the task that awaits this
        // future (`queue::manager`'s `join_handle.abort()`); without
        // `kill_on_drop` the dropped `Child` leaves yt-dlp running, so the
        // transfer continues to completion behind a UI that says "Paused".
        cmd.kill_on_drop(true);
        // Combine stderr and stdout to capture all output
        cmd.stderr(Stdio::piped());
        cmd.stdout(Stdio::piped());

        debug!("🚀 [YT-DLP] About to spawn yt-dlp command...");
        let mut child = cmd.spawn()?;
        debug!("✅ [YT-DLP] Command spawned successfully, checking stderr pipe...");

        // Read stderr for progress lines — spawn a task that holds a clone of the sender
        // Use a handle to track the reader task so we can detect if it completes
        let reader_handle = if let Some(stderr) = child.stderr.take() {
            debug!("✅ [YT-DLP] Stderr pipe available, spawning reader task...");
            let progress_for_reader = progress_tx_for_spawn.clone();

            debug!("🎬 [YT-DLP] About to call tokio::spawn for stderr reader...");
            let handle = tokio::spawn(async move {
                debug!("📖 [YT-DLP] INSIDE SPAWNED TASK - stderr reader starting!");
                use tokio::io::AsyncBufReadExt;
                let reader = tokio::io::BufReader::new(stderr);
                let mut lines = reader.lines();

                debug!("📖 [YT-DLP] Starting stderr reader...");
                let mut line_count = 0;
                // The detected ERROR line, returned to the caller so the
                // engine's failure `Err` carries yt-dlp's real message
                // instead of a flattened "yt-dlp download failed"
                // (B-DL-007/B-DL-009 error-surfacing).
                let mut error_line: Option<String> = None;

                while let Ok(Some(line)) = lines.next_line().await {
                    line_count += 1;
                    debug!("📄 [YT-DLP] stderr #{}: {}", line_count, line);

                    // Detect errors from yt-dlp
                    if line.contains("ERROR:") || line.contains("error:") {
                        error!("❌ [YT-DLP] Error detected: {}", line);
                        let mut p = DownloadProgress::new(100, 1);
                        p.status = DownloadStatus::Failed(line.clone());
                        let _ = progress_for_reader.send(p).await;
                        error_line = Some(line);
                        break;
                    }

                    // Try to parse percentage and speed from lines like:
                    // [download]  12.5% of ~10.50MiB at 1.23MiB/s ETA 00:07
                    if let Some((pct, speed_bps, total_bytes)) = parse_yt_dlp_progress(&line) {
                        debug!(
                            "🔁 [YT-DLP] Parsed progress: {}% speed={} B/s total={} B",
                            pct, speed_bps, total_bytes
                        );
                        let mut p = DownloadProgress::new(100, 1);
                        p.status = DownloadStatus::Downloading;
                        // Calculate downloaded bytes from percentage and total
                        p.downloaded_bytes = if total_bytes > 0 {
                            (pct / 100.0 * total_bytes as f64) as u64
                        } else {
                            pct.round() as u64
                        };
                        p.total_bytes = total_bytes;
                        p.speed = speed_bps;
                        p.segments_completed = 0;

                        // Best-effort send: don't treat a closed receiver as fatal here
                        if let Err(e) = progress_for_reader.send(p).await {
                            warn!("⚠️ [YT-DLP] Failed to send parsed progress: {}", e);
                            break;
                        }
                    }
                }

                debug!(
                    "📖 [YT-DLP] Stderr reader finished. Read {} lines total",
                    line_count
                );
                error_line
            });
            debug!("✅ [YT-DLP] tokio::spawn returned, reader task is now running");
            Some(handle)
        } else {
            error!(
                "❌ [YT-DLP] ERROR: No stderr pipe available - child.stderr.take() returned None!"
            );
            error!("   This means stderr was not properly set up or was already taken");
            None
        };

        // Also consume stdout and parse progress
        if let Some(stdout) = child.stdout.take() {
            let progress_for_stdout = progress_tx_for_spawn.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let reader = tokio::io::BufReader::new(stdout);
                let mut lines = reader.lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    // Try to parse percentage and speed from stdout
                    if let Some((pct, speed_bps, total_bytes)) = parse_yt_dlp_progress(&line) {
                        let mut p = DownloadProgress::new(100, 1);
                        p.status = DownloadStatus::Downloading;
                        p.downloaded_bytes = if total_bytes > 0 {
                            (pct / 100.0 * total_bytes as f64) as u64
                        } else {
                            pct.round() as u64
                        };
                        p.total_bytes = total_bytes;
                        p.speed = speed_bps;
                        p.segments_completed = 0;

                        let _ = progress_for_stdout.send(p).await;
                    }
                }
            });
        }

        // Wait for child to finish with 30-minute timeout
        // Yield to allow spawned tasks to start
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let wait_result = timeout(TokioDuration::from_secs(1800), child.wait()).await;

        let status = match wait_result {
            Ok(Ok(status)) => status,
            Ok(Err(e)) => return Err(anyhow::anyhow!("Failed to wait for yt-dlp process: {}", e)),
            Err(_) => {
                let _ = child.kill().await;
                return Err(anyhow::anyhow!("yt-dlp process timed out after 30 minutes"));
            }
        };

        // Give the reader task a moment to finish reading any buffered output,
        // and collect the ERROR line it detected (if any) for the failure arm.
        let ytdlp_error_line = if let Some(handle) = reader_handle {
            debug!("⏳ [YT-DLP] Waiting for stderr reader to finish...");
            match tokio::time::timeout(std::time::Duration::from_secs(2), handle).await {
                Ok(Ok(line)) => line,
                _ => None,
            }
        } else {
            None
        };
        debug!("🔚 [YT-DLP] Process exited with: {:?}", status.code());
        if status.success() {
            info!("✅ [YT-DLP] Download successful");
            let mut done = DownloadProgress::new(0, 1);
            done.status = DownloadStatus::Completed;
            done.downloaded_bytes = 0;
            done.speed = 0.0;
            done.complete();
            let _ = progress_tx.send(done).await;
            // Adopt the file yt-dlp actually wrote (its real container may
            // differ from the caller's provisional extension). Best-effort:
            // fall back to the caller's path if discovery finds nothing
            // (e.g. playlist templates, where yt-dlp names each entry).
            let final_path = find_ytdlp_output(output_path, None)
                .await
                .unwrap_or_else(|| output_path.to_path_buf());
            Ok(final_path)
        } else {
            // Carry yt-dlp's own ERROR line (already captured by the stderr
            // reader) so callers — and the friendly-error mapper downstream —
            // see the real cause, not a flattened "yt-dlp download failed"
            // (B-DL-007/B-DL-009). The terminal Failed progress event is still
            // emitted with the same detail (I-3: progress contract unchanged).
            let detail = ytdlp_error_line
                .unwrap_or_else(|| "yt-dlp download failed (no error output captured)".to_string());

            // Remux failure fallback (B-GUI-005): `--remux-video` fails at the
            // POST-processing stage when ffmpeg can't fit the source codecs
            // into the requested container (e.g. H.264 into WebM). The media
            // itself downloaded fine and is on disk in its original container
            // — keep it instead of failing the whole download. Scoped to
            // remux requests + a Postprocessing error + an actual file, so
            // genuine download failures still fail.
            if let (Some(target_ext), true) =
                (output_format.remux_ext(), detail.contains("Postprocessing"))
            {
                // Exclude the requested container: the failed remux leaves a
                // half-written stub with exactly that extension, and it must
                // not shadow the original file.
                if let Some(kept) = find_ytdlp_output(output_path, Some(target_ext)).await {
                    let stub = kept.with_extension(target_ext);
                    if stub != kept && tokio::fs::remove_file(&stub).await.is_ok() {
                        debug!("🧹 [YT-DLP] Removed failed remux stub {:?}", stub);
                    }
                    warn!(
                        "⚠️ [YT-DLP] Remux to {} failed ({}); keeping the original container: {:?}",
                        target_ext, detail, kept
                    );
                    let mut done = DownloadProgress::new(0, 1);
                    done.status = DownloadStatus::Completed;
                    done.complete();
                    let _ = progress_tx.send(done).await;
                    return Ok(kept);
                }
            }
            error!("❌ [YT-DLP] Download failed: {}", detail);
            let mut failed = DownloadProgress::new(0, 1);
            failed.failed(detail.clone());
            let _ = progress_tx.send(failed).await;
            Err(anyhow::anyhow!("{}", detail))
        }
    }

    /// Simple download without segments (for servers that don't support range
    /// requests). The temp part stays keyed to `output_path` (the #36/#37
    /// cleanup contract); the success rename targets `final_path`, the
    /// content-derived name `download()` resolved from the probe (finding 3).
    async fn download_simple(
        &self,
        url: &str,
        output_path: &Path,
        final_path: &Path,
        progress_tx: mpsc::Sender<DownloadProgress>,
    ) -> Result<PathBuf> {
        debug!("Using simple download for URL: {}", url);

        // Send request. The connect is bounded by `CONNECT_TIMEOUT`; the wait
        // for response headers is bounded here so a peer that accepts the
        // connection but never answers can't hang the download forever (I-1's
        // bound-the-wait rule; there is no total request timeout any more).
        let response = timeout(STALL_ABORT_TIMEOUT, self.client.get(url).send())
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "no response headers within {}s; aborting",
                    STALL_ABORT_TIMEOUT.as_secs()
                )
            })??;

        if !response.status().is_success() {
            return Err(anyhow::anyhow!("HTTP error: {}", response.status()));
        }

        // Defensive Content-Type guard: never write a non-media response (e.g. an
        // HTML error/interstitial page returned with 200) as the output media
        // file. Routing already filters non-media URLs to yt-dlp, but this is the
        // last line of defence against silent corruption.
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        if !is_direct_media(content_type.as_deref()) {
            return Err(anyhow::anyhow!(
                "refusing to write non-media response as a media file (content_type={:?})",
                content_type
            ));
        }

        // Get file size
        let total_size = response.content_length().unwrap_or(0);

        // Initialize progress
        let mut progress = DownloadProgress::new(total_size, 1);
        progress.status = DownloadStatus::Downloading;

        // Send initial progress
        if let Err(e) = progress_tx.send(progress.clone()).await {
            warn!("Failed to send initial progress: {}", e);
        }

        // Stream into a temp part file next to the output and rename into
        // place only on success, so a failed simple download never leaves a
        // partial under the final name looking like a completed file. The
        // temp reuses `calculate_segments`' `<file_name>.part0` naming, so the
        // existing artifact cleanup (queue cancel/remove, B-DL-002/#36, and
        // the resume-guard's stale-part discard) already covers it — no new
        // scan pattern anywhere.
        let temp_path = simple_temp_path(output_path);
        let mut file = File::create(&temp_path).await?;
        let mut downloaded = 0u64;

        // Track download speed
        let start_time = std::time::Instant::now();
        let mut last_update_time = start_time;
        let mut last_downloaded = 0u64;

        // Stream response to file
        let mut stream = response.bytes_stream();

        let streamed: Result<()> = async {
            loop {
                // Bound each wait for the next body chunk: a transfer that
                // keeps delivering bytes (however slowly) never trips this,
                // while a dead/idle connection is aborted within the window
                // instead of hanging forever.
                let next_chunk =
                    timeout(STALL_ABORT_TIMEOUT, stream.next())
                        .await
                        .map_err(|_| {
                            anyhow::anyhow!(
                                "download stalled: no bytes received for {}s; aborting",
                                STALL_ABORT_TIMEOUT.as_secs()
                            )
                        })?;
                let Some(chunk_result) = next_chunk else {
                    break;
                };
                let chunk = chunk_result?;
                file.write_all(&chunk).await?;

                downloaded += chunk.len() as u64;

                // Update progress every second
                let now = std::time::Instant::now();
                if now.duration_since(last_update_time) >= Duration::from_secs(1) {
                    let elapsed = now.duration_since(start_time).as_secs_f64();
                    let speed = if elapsed > 0.0 {
                        downloaded as f64 / elapsed
                    } else {
                        0.0
                    };

                    // Update progress
                    progress.downloaded_bytes = downloaded;
                    progress.speed = speed;

                    if let Err(e) = progress_tx.send(progress.clone()).await {
                        warn!("Failed to send progress update: {}", e);
                        break;
                    }

                    last_update_time = now;
                    last_downloaded = downloaded;
                }
            }

            // Ensure file is flushed
            file.flush().await?;
            Ok(())
        }
        .await;

        if let Err(e) = streamed {
            // Best-effort: a failed simple download keeps nothing under the
            // final name and removes its own temp part.
            if let Err(remove_err) = tokio::fs::remove_file(&temp_path).await {
                warn!(
                    "Failed to remove temp part file {:?} after failed download: {}",
                    temp_path, remove_err
                );
            }
            return Err(e);
        }

        // Atomically publish the completed file under the final
        // (content-derived) name — the #37 temp→rename is exactly where the
        // corrected extension takes effect.
        let final_path = &if final_path != output_path {
            non_colliding_path(final_path).await
        } else {
            final_path.to_path_buf()
        };
        tokio::fs::rename(&temp_path, final_path).await?;

        // Final progress update
        let elapsed = start_time.elapsed().as_secs_f64();
        let speed = if elapsed > 0.0 {
            downloaded as f64 / elapsed
        } else {
            0.0
        };

        progress.downloaded_bytes = downloaded;
        progress.speed = speed;
        progress.complete();

        if let Err(e) = progress_tx.send(progress).await {
            warn!("Failed to send final progress: {}", e);
        }

        Ok(final_path.to_path_buf())
    }

    /// Probe a URL for range support and total size in a single request.
    ///
    /// Sends a ranged `GET` (`Range: bytes=0-0`) and interprets the response:
    /// - `206 Partial Content` → ranges supported; the total size is the value
    ///   after `/` in the `Content-Range` header (`bytes 0-0/<total>`).
    /// - `200 OK` (server ignored `Range`) → ranges not supported; the size is
    ///   read from the `Content-Length` **header** (not `Response::content_length`,
    ///   which would be the body length).
    ///
    /// Returns a [`ProbeResult`] carrying range support, total size, and the
    /// response `Content-Type`. `size` is `0` when the server didn't advertise a
    /// usable length, which makes the caller fall back to the simple
    /// (non-segmented) download path; `content_type` drives media-vs-yt-dlp
    /// routing (see [`is_direct_media`]).
    async fn probe(&self, url: &str) -> Result<ProbeResult> {
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.client.get(url).header("Range", "bytes=0-0").send(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("probe request timeout (10s)"))?
        .map_err(|e| anyhow::anyhow!("probe request failed: {}", e))?;

        let status = response.status();
        // The redirect-resolved URL: its path extension is the extension
        // fallback for `application/octet-stream` responses (finding 3).
        let final_url = Some(response.url().to_string());
        let headers = response.headers();

        // Capture the Content-Type for routing (independent of range support).
        let content_type = headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        // Capture a server-suggested filename for generic-binary naming.
        let content_disposition = headers
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_disposition_filename);

        // Validators identify this version of the file across requests.
        let header_string = |name| {
            headers
                .get(name)
                .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
                .map(str::to_string)
        };
        let etag = header_string(reqwest::header::ETAG);
        let last_modified = header_string(reqwest::header::LAST_MODIFIED);

        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            // 206: ranges supported. Parse the total from `bytes 0-0/<total>`.
            let total = headers
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit('/').next())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(0);
            debug!(
                "Probe: ranges supported (206), total_size={} (from Content-Range), content_type={:?}",
                total, content_type
            );
            Ok(ProbeResult {
                supports_ranges: true,
                size: total,
                content_type,
                final_url,
                content_disposition,
                etag,
                last_modified,
            })
        } else if status.is_success() {
            // 200: server ignored Range. Read the header directly.
            let size = headers
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            debug!(
                "Probe: server ignored Range (200), size={} (from Content-Length header), content_type={:?}",
                size, content_type
            );
            Ok(ProbeResult {
                supports_ranges: false,
                size,
                content_type,
                final_url,
                content_disposition,
                etag,
                last_modified,
            })
        } else {
            Err(anyhow::anyhow!("probe got unexpected status {}", status))
        }
    }
}

/// Outcome of probing a URL with a single ranged GET: whether the server
/// supports byte ranges, the total size (`0` if unknown), and the response
/// `Content-Type` (used by [`is_direct_media`] to route media vs yt-dlp).
#[derive(Debug, Clone)]
struct ProbeResult {
    supports_ranges: bool,
    size: u64,
    content_type: Option<String>,
    /// The URL the response actually came from (after redirects); its path
    /// extension is the fallback for `application/octet-stream` responses.
    final_url: Option<String>,
    /// The filename the server suggested via `Content-Disposition`, if any. For a
    /// generic `application/octet-stream` response this is the best source of a
    /// correct name + extension (better than the mode-default provisional name).
    content_disposition: Option<String>,
    /// `ETag` and `Last-Modified` of the probed response.
    etag: Option<String>,
    last_modified: Option<String>,
}

impl ProbeResult {
    /// The validator for `If-Range`: a strong `ETag` (RFC 9110 forbids weak
    /// ones there), otherwise the `Last-Modified` date.
    fn if_range(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|tag| !tag.starts_with("W/"))
            .or(self.last_modified.as_deref())
    }
}

/// Decide whether a `Content-Type` denotes a directly-downloadable media stream
/// the native engine can fetch.
///
/// Returns `true` only for `video/*`, `audio/*`, and `application/octet-stream`
/// (a generic binary commonly used for direct media files). Everything else —
/// HTML pages, HLS/DASH manifests (`application/x-mpegURL`,
/// `application/vnd.apple.mpegurl`, `application/dash+xml`), any other type, or a
/// missing header — is treated as "not a direct media file" and routed to yt-dlp,
/// which resolves the real streams. This is what makes engine coverage equal
/// yt-dlp's without any per-site logic.
fn is_direct_media(content_type: Option<&str>) -> bool {
    match content_type {
        Some(ct) => {
            // Strip any `; charset=...`/parameters and normalise case.
            let main = ct
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            // HLS/DASH manifests are NOT direct media and must go to yt-dlp — even
            // when served with an `audio/...` mpegurl type (e.g. `audio/mpegurl`,
            // `audio/x-mpegurl`) that would otherwise match the `audio/` prefix
            // below. Catch every mpegurl spelling and DASH manifests explicitly.
            if main.contains("mpegurl") || main.contains("dash+xml") {
                return false;
            }
            main.starts_with("video/")
                || main.starts_with("audio/")
                || main == "application/octet-stream"
        }
        None => false,
    }
}

/// Map a media `Content-Type` to the canonical file extension for that
/// container (finding 3: the saved extension must reflect the fetched
/// content, not the requested mode). Returns `None` for
/// `application/octet-stream` — a generic binary says nothing about the
/// container, so the caller falls back to the URL path's extension — and for
/// any type not in the map.
fn extension_for_content_type(content_type: &str) -> Option<&'static str> {
    let main = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let ext = match main.as_str() {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/aac" | "audio/aacp" => "aac",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/webm" => "webm",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-msvideo" => "avi",
        "video/x-flv" => "flv",
        "video/mpeg" => "mpg",
        "video/3gpp" => "3gp",
        "video/ogg" => "ogv",
        _ => return None,
    };
    Some(ext)
}

/// Extension of the (redirect-resolved) URL's path, when it has a sane one:
/// 1–5 ASCII alphanumeric characters after the last dot of the last path
/// segment. Query string and fragment never leak in because the URL is
/// actually parsed, not string-split.
fn extension_from_url(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    // A trailing-slash URL yields an empty last segment, which has no dot and
    // so correctly produces no extension below.
    let file = parsed.path_segments()?.next_back()?;
    let (_, ext) = file.rsplit_once('.')?;
    if (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        Some(ext.to_ascii_lowercase())
    } else {
        None
    }
}

/// Create the parent directory of `output_path` if it does not already exist,
/// so downloads into a not-yet-existing `-o` directory succeed instead of
/// failing per-segment with a bare `No such file or directory` (B-DL-007). A
/// filesystem failure is surfaced truthfully (the directory path + io error),
/// not flattened into a "bad URL" message.
///
/// Refuses, before anything is created or written, a directory that is
/// `protected` (Rustloader's data directory) or inside it: every writer on
/// both download paths works in this directory, and a file there named like
/// the database's WAL or journal would be read back as part of the database.
fn ensure_output_dir(output_path: &Path, protected: Option<&Path>) -> Result<()> {
    if let Some(protected) = protected {
        let dir = output_path.parent().unwrap_or_else(|| Path::new(""));
        if let Some(reason) = crate::utils::download_dir_conflict_with(dir, protected) {
            anyhow::bail!(reason);
        }
    }
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent).map_err(|e| {
                anyhow::anyhow!(
                    "could not create output directory {}: {e}",
                    parent.display()
                )
            })?;
        }
    }
    Ok(())
}

/// The final on-disk path for a native-path download, derived from what was
/// actually fetched rather than the caller's provisional (mode/UI-derived)
/// guess. In priority order:
/// 1. A media `Content-Type` → keep the caller's name, swap to the correct
///    container extension (the #39 media behaviour, unchanged).
/// 2. A sane extension on the redirect-resolved URL path → keep the caller's
///    name with that extension (the prior generic-binary behaviour).
/// 3. A `Content-Disposition` filename → use it verbatim (the server's own name,
///    which usually carries the correct name and extension).
/// 4. The URL's basename → use it, appending `.bin` when it has no extension.
/// 5. Nothing better → keep the caller's stem but force `.bin`.
///
/// Steps 3–5 only run for a genuinely unknown binary (an `application/octet-stream`
/// or typeless response whose URL also lacks an extension). This is what stops an
/// arbitrary binary — e.g. a checksum file from a release asset — being saved as
/// `<uuid>.mp4`: the media/`.mp3` mode default is reserved for real media paths,
/// and a truly-unknown binary falls back to `.bin`, never a video extension.
fn content_derived_output_path(
    output_path: &Path,
    content_type: Option<&str>,
    final_url: Option<&str>,
    cd_filename: Option<&str>,
) -> PathBuf {
    let path = pick_output_path(output_path, content_type, final_url, cd_filename);
    // Whichever step chose the name (the caller's stem comes from a site
    // title), it must not be one that other programs load by name.
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return path;
    };
    match inert_file_name(name.to_string()) {
        Some(inert) if inert == name => path,
        Some(inert) => path.with_file_name(inert),
        None => path.with_file_name("download.bin"),
    }
}

fn pick_output_path(
    output_path: &Path,
    content_type: Option<&str>,
    final_url: Option<&str>,
    cd_filename: Option<&str>,
) -> PathBuf {
    // 1. Real media container from the Content-Type: keep the caller's name.
    if let Some(ext) = content_type.and_then(extension_for_content_type) {
        return output_path.with_extension(ext);
    }
    // 2. A sane extension on the URL path: keep the caller's name with it.
    if let Some(ext) = final_url.and_then(extension_from_url) {
        return output_path.with_extension(ext);
    }

    // --- Generic binary with no extension hint from type or URL. ---
    let dir = output_path.parent().unwrap_or_else(|| Path::new("."));

    // 3. Server-suggested filename (Content-Disposition), used verbatim
    //    unless other programs would pick it up by name.
    if let Some(name) = cd_filename
        .and_then(safe_file_component)
        .and_then(inert_file_name)
    {
        return dir.join(name);
    }
    // 4. URL basename, with a `.bin` extension when it carries none.
    if let Some(name) = final_url
        .and_then(url_basename)
        .as_deref()
        .and_then(safe_file_component)
        .and_then(inert_file_name)
    {
        return dir.join(with_bin_extension(&name));
    }
    // 5. Last resort: keep the caller's stem but force `.bin` (never `.mp4`).
    output_path.with_extension("bin")
}

/// The last path segment of a URL, percent-decoded, as a candidate filename.
/// Query string and fragment are dropped because the URL is actually parsed.
fn url_basename(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let last = parsed.path_segments()?.next_back()?;
    if last.is_empty() {
        return None;
    }
    // `path_segments` yields percent-encoded segments; decode for the on-disk name.
    Some(percent_decode_lossy(last))
}

/// Minimal `%XX` percent-decoder (dependency-free): decodes hex escapes into
/// bytes and interprets the result as UTF-8 (lossily). Non-escape bytes pass
/// through unchanged.
fn percent_decode_lossy(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reduce an untrusted filename (from a header or URL) to a single, safe path
/// component: strip any directory parts (defends against `../` traversal and
/// absolute paths) and reject empty / `.` / `..` results.
fn safe_file_component(name: &str) -> Option<String> {
    let base = Path::new(name.trim()).file_name()?.to_str()?.trim();
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    Some(base.to_string())
}

/// A saved name that no other program picks up by name: without leading
/// dots (shell and tool dotfiles such as `.zshenv`), and never one of the
/// names yt-dlp loads as configuration — `yt-dlp.conf` from the directory it
/// runs in or next to its executable, `yt-dlp.conf.txt` from the home folder
/// — compared the way Windows resolves names (case, trailing dots and
/// spaces, and a `:stream` suffix all ignored). `None` when nothing is left.
fn inert_file_name(name: String) -> Option<String> {
    let name = name.trim_start_matches('.');
    if name.is_empty() {
        return None;
    }
    let base = name
        .split(':')
        .next()
        .unwrap_or(name)
        .trim_end_matches(['.', ' ']);
    for config in ["yt-dlp.conf", "yt-dlp.conf.txt"] {
        if base.eq_ignore_ascii_case(config) {
            return Some(format!("{config}.bin"));
        }
    }
    Some(name.to_string())
}

/// Append `.bin` unless the name already has a sane (1–5 char alphanumeric)
/// extension.
fn with_bin_extension(name: &str) -> String {
    let has_ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or(false);
    if has_ext {
        name.to_string()
    } else {
        format!("{name}.bin")
    }
}

/// Parse a `filename` out of a `Content-Disposition` header value. Handles the
/// RFC 5987 extended form (`filename*=UTF-8''foo%20bar.bin`, preferred when
/// present) and the plain form (`filename="foo.bin"` / `filename=foo.bin`).
/// Returns only a safe single path component.
fn parse_content_disposition_filename(value: &str) -> Option<String> {
    // Prefer the extended `filename*=charset'lang'pct-encoded` form.
    if let Some(idx) = value.to_ascii_lowercase().find("filename*=") {
        let raw = &value[idx + "filename*=".len()..];
        let raw = raw.split(';').next().unwrap_or("").trim();
        // Strip the `charset'lang'` prefix if present, then percent-decode.
        let encoded = raw.rsplit('\'').next().unwrap_or(raw);
        let decoded = percent_decode_lossy(encoded);
        if let Some(name) = safe_file_component(&decoded) {
            return Some(name);
        }
    }
    // Plain `filename=` (optionally quoted).
    let lower = value.to_ascii_lowercase();
    let idx = lower.find("filename=")?;
    let raw = &value[idx + "filename=".len()..];
    let raw = raw.split(';').next().unwrap_or("").trim();
    let unquoted = raw.trim_matches('"');
    safe_file_component(unquoted)
}

/// yt-dlp `-o` template for a single-file download: the caller's path with
/// the provisional extension swapped for `%(ext)s`, so yt-dlp names the file
/// by the container it actually produces (finding 3 — a forced literal
/// `.mp4` mislabels audio extractions and every non-mp4 container, including
/// non-media files fetched through the yt-dlp fallback). A path that already
/// contains a yt-dlp template field (the playlist case) passes through
/// untouched.
pub fn ytdlp_output_template(output_path: &Path) -> String {
    let raw = output_path.to_string_lossy();
    if raw.contains("%(") {
        return raw.into_owned();
    }
    output_path
        .with_extension("%(ext)s")
        .to_string_lossy()
        .into_owned()
}

/// Locate the file yt-dlp actually produced for a single-file download: the
/// regular file in the output directory whose stem matches the requested
/// stem, newest first, skipping yt-dlp's own in-flight artifacts
/// (`.part`/`.ytdl`/temp files). Returns `None` for playlist templates
/// (yt-dlp names each entry itself) or when nothing matches.
/// `exclude_ext` skips files with that extension — the remux-failure
/// fallback uses it so the half-written product of the FAILED remux (ffmpeg
/// leaves a stub in the target container) can never shadow the original,
/// which would otherwise win the newest-mtime pick below.
async fn find_ytdlp_output(output_path: &Path, exclude_ext: Option<&str>) -> Option<PathBuf> {
    let name = output_path.file_name()?.to_str()?;
    if name.contains("%(") {
        return None;
    }
    let stem = output_path.file_stem()?.to_str()?.to_string();
    let dir = match output_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut entries = tokio::fs::read_dir(&dir).await.ok()?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.file_stem().and_then(|s| s.to_str()) != Some(stem.as_str()) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "part" | "ytdl" | "temp" | "tmp") {
            continue;
        }
        if exclude_ext.is_some_and(|x| x.eq_ignore_ascii_case(&ext)) {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata
            .modified()
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| modified >= *t) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
}

impl Default for DownloadEngine {
    fn default() -> Self {
        Self::new(DownloadConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ============================================================
    // CONFIGURATION TESTS
    // ============================================================

    #[test]
    fn test_download_config_defaults() {
        let config = DownloadConfig::default();
        assert_eq!(config.segments, 16, "Default should be 16 segments");
        assert_eq!(
            config.connections_per_segment, 1,
            "Default connections per segment should be 1"
        );
        assert_eq!(config.chunk_size, 8192, "Default chunk size should be 8KB");
        assert_eq!(
            config.retry_attempts, 3,
            "Default retry attempts should be 3"
        );
        assert!(config.enable_resume, "Resume should be enabled by default");
    }

    #[test]
    fn test_download_config_custom() {
        let config = DownloadConfig {
            segments: 8,
            connections_per_segment: 2,
            chunk_size: 16384,
            retry_attempts: 5,
            retry_delay: Duration::from_secs(5),
            enable_resume: false,
            request_delay: Duration::from_millis(200),
        };

        assert_eq!(config.segments, 8);
        assert_eq!(config.connections_per_segment, 2);
        assert_eq!(config.chunk_size, 16384);
        assert_eq!(config.retry_attempts, 5);
        assert!(!config.enable_resume);
    }

    // ============================================================
    // ENGINE INITIALIZATION TESTS
    // ============================================================

    #[test]
    fn test_download_engine_creation() {
        let config = DownloadConfig::default();
        let engine = DownloadEngine::new(config);
        assert_eq!(engine.config.segments, 16);
    }

    #[test]
    fn test_download_engine_default() {
        let engine = DownloadEngine::default();
        assert_eq!(engine.config.segments, 16);
        assert!(engine.config.enable_resume);
    }

    #[test]
    fn test_download_engine_with_custom_config() {
        let config = DownloadConfig {
            segments: 4,
            retry_attempts: 10,
            ..Default::default()
        };
        let engine = DownloadEngine::new(config);
        assert_eq!(engine.config.segments, 4);
        assert_eq!(engine.config.retry_attempts, 10);
    }

    // ============================================================
    // YT-DLP PROGRESS PARSING TESTS
    // ============================================================

    #[test]
    fn test_parse_yt_dlp_progress_typical() {
        let line = "[download]  42.5% of ~ 150.00MiB at  5.20MiB/s ETA 00:15";
        let result = parse_yt_dlp_progress(line);
        assert!(result.is_some());

        let (pct, speed, total) = result.unwrap();
        assert!((pct - 42.5).abs() < 0.1, "Percentage should be ~42.5");
        assert!(speed > 5_000_000.0, "Speed should be ~5.2 MiB/s");
        assert!(total > 150_000_000, "Total should be ~150 MiB");
    }

    #[test]
    fn test_parse_yt_dlp_progress_no_percentage() {
        let line = "[download] Downloading video...";
        let result = parse_yt_dlp_progress(line);
        assert!(result.is_none(), "Should return None for lines without %");
    }

    #[test]
    fn test_parse_yt_dlp_progress_with_kilobytes() {
        let line = "[download]  10.0% of 500.00KiB at  50.00KiB/s";
        let result = parse_yt_dlp_progress(line);
        assert!(result.is_some());

        let (pct, speed, total) = result.unwrap();
        assert!((pct - 10.0).abs() < 0.1);
        assert!(speed > 50_000.0, "Speed should be ~50 KiB/s");
        assert!(total > 500_000, "Total should be ~500 KiB");
    }

    #[test]
    fn test_parse_yt_dlp_progress_with_gigabytes() {
        let line = "[download]  75.0% of 2.00GiB at  10.00MiB/s";
        let result = parse_yt_dlp_progress(line);
        assert!(result.is_some());

        let (pct, speed, total) = result.unwrap();
        assert!((pct - 75.0).abs() < 0.1);
        assert!(speed > 10_000_000.0, "Speed should be ~10 MiB/s");
        assert!(total > 2_000_000_000, "Total should be ~2 GiB");
    }

    #[test]
    fn test_parse_yt_dlp_progress_approximate_size() {
        let line = "[download]  50.0% of ~ 100.00MiB at  2.00MiB/s";
        let result = parse_yt_dlp_progress(line);
        assert!(result.is_some(), "Should handle approximate sizes with ~");
    }

    #[test]
    fn test_parse_yt_dlp_progress_malformed() {
        let line = "[download] Something % weird";
        let result = parse_yt_dlp_progress(line);
        // May return None or Some with zeroed values - either is acceptable
        // The important thing is it doesn't panic
    }

    // ============================================================
    // DOWNLOAD ENGINE FUNCTIONAL TESTS
    // ============================================================

    // ============================================================
    // CONTENT-TYPE ROUTING CLASSIFIER TESTS
    // ============================================================

    /// A direct file is named from its URL without starting yt-dlp; a page
    /// (anything the engine hands to yt-dlp) gets no title, so the caller
    /// still extracts.
    #[tokio::test]
    async fn direct_download_title_names_direct_files_only() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn serve(content_type: &'static str) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind");
            let addr = listener.local_addr().expect("addr");
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\n\
                         Content-Range: bytes 0-0/2048\r\nContent-Length: 1\r\n\
                         Connection: close\r\n\r\nx"
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                }
            });
            format!("http://{addr}")
        }
        let engine = DownloadEngine::new(DownloadConfig::default());

        let video = serve("video/mp4").await;
        assert_eq!(
            engine
                .direct_download_title(&format!("{video}/clips/My%20Clip.mp4"))
                .await
                .as_deref(),
            Some("My Clip")
        );
        let binary = serve("application/octet-stream").await;
        assert_eq!(
            engine
                .direct_download_title(&format!("{binary}/"))
                .await
                .as_deref(),
            Some("download")
        );
        for needs_ytdlp in ["text/html; charset=utf-8", "application/vnd.apple.mpegurl"] {
            let page = serve(needs_ytdlp).await;
            assert_eq!(
                engine.direct_download_title(&format!("{page}/watch")).await,
                None,
                "{needs_ytdlp}"
            );
        }
        assert_eq!(
            engine
                .direct_download_title("http://127.0.0.1:9/unreachable")
                .await,
            None
        );
    }

    #[test]
    fn test_is_direct_media_accepts_media_types() {
        assert!(is_direct_media(Some("video/mp4")));
        assert!(is_direct_media(Some("video/webm")));
        assert!(is_direct_media(Some("audio/mpeg")));
        assert!(is_direct_media(Some("audio/mp4")));
        assert!(is_direct_media(Some("application/octet-stream")));
        // Parameters and odd casing must not defeat the match.
        assert!(is_direct_media(Some("video/mp4; charset=binary")));
        assert!(is_direct_media(Some("Video/MP4")));
        assert!(is_direct_media(Some("  audio/ogg  ")));
    }

    #[test]
    fn test_is_direct_media_rejects_non_media_types() {
        // HTML pages (the silent-corruption case).
        assert!(!is_direct_media(Some("text/html")));
        assert!(!is_direct_media(Some("text/html; charset=utf-8")));
        // HLS / DASH manifests must go to yt-dlp, not the native engine —
        // including the `audio/...` mpegurl spellings that start with `audio/`.
        assert!(!is_direct_media(Some("application/x-mpegURL")));
        assert!(!is_direct_media(Some("application/vnd.apple.mpegurl")));
        assert!(!is_direct_media(Some("application/dash+xml")));
        assert!(!is_direct_media(Some("audio/mpegurl")));
        assert!(!is_direct_media(Some("audio/x-mpegurl")));
        assert!(!is_direct_media(Some("application/mpegurl")));
        assert!(!is_direct_media(Some("audio/mpegurl; charset=utf-8")));
        // Other / unknown / missing.
        assert!(!is_direct_media(Some("application/json")));
        assert!(!is_direct_media(Some("application/xml")));
        assert!(!is_direct_media(Some("")));
        assert!(!is_direct_media(None));
    }

    #[tokio::test]
    async fn test_engine_supports_ranges_mock() {
        // This test would require a mock server
        // For now, we test that the function exists and has proper signature
        let engine = DownloadEngine::default();
        // In a real test environment, you'd use a mock server
        // For unit testing, we verify the structure exists
        assert_eq!(engine.config.segments, 16);
    }

    #[tokio::test]
    async fn test_engine_get_file_size_mock() {
        // Similar to above - would require mock server
        let engine = DownloadEngine::default();
        assert!(engine.config.retry_attempts > 0);
    }

    // ============================================================
    // INTEGRATION-STYLE TESTS (requires real resources)
    // ============================================================

    // Note: Full download tests are in integration tests
    // These are structure and configuration validation tests

    #[test]
    fn test_download_config_validation() {
        let config = DownloadConfig {
            segments: 32,
            chunk_size: 1024,
            retry_attempts: 0, // Edge case: no retries
            ..Default::default()
        };

        assert_eq!(config.segments, 32);
        assert_eq!(config.retry_attempts, 0, "Should allow 0 retry attempts");
    }

    // ============================================================
    // YT-DLP ARGUMENT BUILDER TESTS
    // ============================================================

    #[test]
    fn test_build_ytdlp_args_default_selector() {
        // The no-quality default must use a robust selector that also resolves
        // HLS/DASH variants — a bare `best` makes yt-dlp reject HLS master
        // playlists ("Requested format is not available").
        let opts = YtDlpOptions::default();
        let args = build_ytdlp_args(&opts, "https://example.com/v", "/tmp/out.mp4", false);
        assert_eq!(
            args,
            vec![
                "-f",
                "bestvideo*+bestaudio/best",
                "--newline",
                "--no-warnings",
                "--progress",
                "-o",
                "/tmp/out.mp4",
                "--",
                "https://example.com/v",
            ]
        );
        // `-f` is still present and the selector is the robust chain (not bare best).
        assert!(args.iter().any(|a| a == "-f"));
        assert_eq!(args[1], "bestvideo*+bestaudio/best");
    }

    #[test]
    fn test_build_ytdlp_args_format_spec_overrides_quality() {
        // A caller-supplied selector (PageFallback's chosen format) must win
        // over the quality knob — it's the user's already-made choice.
        let opts = YtDlpOptions {
            quality: Some(720),
            format_spec: Some("137+bestaudio/137/best".to_string()),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", false);
        assert_eq!(args[0], "-f");
        assert_eq!(args[1], "137+bestaudio/137/best");
        assert!(
            !args.iter().any(|a| a.contains("height<=720")),
            "format_spec must replace the quality-derived selector: {args:?}"
        );
    }

    #[test]
    fn test_build_ytdlp_args_audio_only_ignores_format_spec() {
        // audio_only still wins: `-x` extraction, no `-f` selector.
        let opts = YtDlpOptions {
            audio_only: true,
            format_spec: Some("137+bestaudio/137/best".to_string()),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp3", false);
        assert!(args.iter().any(|a| a == "-x"));
        assert!(!args.iter().any(|a| a == "-f"));
    }

    #[test]
    fn test_page_fallback_new_video_only_merges_audio() {
        let f = PageFallback::new("https://example.com/watch".to_string(), "137", true);
        assert_eq!(f.page_url, "https://example.com/watch");
        assert_eq!(f.format_spec.as_deref(), Some("137+bestaudio/137/best"));
    }

    #[test]
    fn test_page_fallback_new_complete_format_selects_by_id() {
        let f = PageFallback::new("https://example.com/watch".to_string(), "18", false);
        assert_eq!(f.format_spec.as_deref(), Some("18/best"));
    }

    #[test]
    fn test_ytdlp_fallback_target_prefers_page_url() {
        // Queue path: the direct URL is dead to yt-dlp; the page URL + chosen
        // format spec must be what the fallback runs with (B-DL-008).
        let fallback = PageFallback::new("https://page.example/v".to_string(), "137", true);
        let (url, spec) = ytdlp_fallback_target("https://cdn.example/signed.mp4", Some(&fallback));
        assert_eq!(url, "https://page.example/v");
        assert_eq!(spec, Some("137+bestaudio/137/best"));
    }

    #[test]
    fn test_ytdlp_fallback_target_without_fallback_keeps_url() {
        // CLI path: `url` already IS the page URL.
        let (url, spec) = ytdlp_fallback_target("https://page.example/v", None);
        assert_eq!(url, "https://page.example/v");
        assert_eq!(spec, None);
    }

    #[test]
    fn test_build_ytdlp_args_quality_selector() {
        let opts = YtDlpOptions {
            quality: Some(720),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", false);
        assert!(args.iter().any(|a| a == "-f"));
        assert!(
            args.iter().any(|a| a.contains("height<=720")),
            "quality must produce a height-capped selector: {args:?}"
        );
    }

    #[test]
    fn test_build_ytdlp_args_audio_only() {
        let opts = YtDlpOptions {
            audio_only: true,
            audio_format: Some("mp3".to_string()),
            audio_bitrate: Some("128K".to_string()),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp3", false);
        assert!(args.iter().any(|a| a == "-x"));
        assert!(args.windows(2).any(|w| w == ["--audio-format", "mp3"]));
        assert!(args.iter().any(|a| a.contains("ffmpeg:-b:a 128K")));
        // No video format selector when extracting audio.
        assert!(!args.iter().any(|a| a == "-f"));
    }

    #[test]
    fn test_build_ytdlp_args_subs_and_playlist() {
        let opts = YtDlpOptions {
            subtitles: true,
            playlist: true,
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", false);
        assert!(args.iter().any(|a| a == "--write-subs"));
        assert!(args.windows(2).any(|w| w == ["--sub-langs", "all"]));
        assert!(args.iter().any(|a| a == "--yes-playlist"));
    }

    #[test]
    fn test_build_ytdlp_args_sections() {
        let opts = YtDlpOptions {
            start_time: Some("00:00:10".to_string()),
            end_time: Some("00:00:20".to_string()),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", false);
        assert!(args
            .windows(2)
            .any(|w| w == ["--download-sections", "*00:00:10-00:00:20"]));
    }

    #[test]
    fn test_build_ytdlp_args_adds_downloader_when_aria2c_available() {
        // build_ytdlp_args itself just trusts the caller's already-resolved
        // decision — this doesn't depend on aria2c actually being installed,
        // so it's safe to run in CI regardless of the runner's environment.
        let opts = YtDlpOptions::default();
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", true);
        assert!(
            args.windows(2).any(|w| w == ["--downloader", "aria2c"]),
            "expected --downloader aria2c when aria2c_available=true: {args:?}"
        );
    }

    #[test]
    fn test_build_ytdlp_args_no_check_certificates_flag() {
        // Flagged: the per-download unsafe-TLS opt-in emits exactly
        // `--no-check-certificates` (verified against yt-dlp 2026.07.04).
        let opts = YtDlpOptions {
            no_check_certificates: true,
            ..YtDlpOptions::default()
        };
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", false);
        assert!(
            args.iter().any(|a| a == "--no-check-certificates"),
            "expected --no-check-certificates when opted in: {args:?}"
        );

        // Default: certificate validation stays ON — no such argument.
        let args = build_ytdlp_args(&YtDlpOptions::default(), "URL", "/out.mp4", false);
        assert!(
            !args.iter().any(|a| a == "--no-check-certificates"),
            "must not disable cert checks by default: {args:?}"
        );
    }

    #[test]
    fn test_with_insecure_tls_is_a_copy_not_a_mutation() {
        // The insecure engine is a per-task COPY: the original engine's
        // yt-dlp options must keep validating certificates.
        let engine = DownloadEngine::new(DownloadConfig::default());
        let insecure = engine.with_insecure_tls();
        assert!(insecure.ytdlp_options.no_check_certificates);
        assert!(!engine.ytdlp_options.no_check_certificates);
    }

    #[test]
    fn test_build_ytdlp_args_omits_downloader_when_aria2c_unavailable() {
        let opts = YtDlpOptions::default();
        let args = build_ytdlp_args(&opts, "URL", "/out.mp4", false);
        assert!(
            !args.iter().any(|a| a == "--downloader"),
            "must not add --downloader when aria2c_available=false: {args:?}"
        );
        // Default options must still produce byte-for-byte the historical
        // argument list when aria2c isn't available, plus the `--` that
        // keeps the URL from being read as options.
        assert_eq!(
            args,
            vec![
                "-f",
                "bestvideo*+bestaudio/best",
                "--newline",
                "--no-warnings",
                "--progress",
                "-o",
                "/out.mp4",
                "--",
                "URL",
            ]
        );
    }

    #[test]
    fn test_ytdlp_options_default_has_aria2c_disabled() {
        // enable_resume-style dead-flag mistake avoided: this must default to
        // false so shipping F-DL-001 changes nothing for anyone who hasn't
        // explicitly opted in.
        assert!(!YtDlpOptions::default().use_aria2c);
    }

    #[test]
    fn test_engine_with_ytdlp_options_builder() {
        let opts = YtDlpOptions {
            quality: Some(1080),
            ..Default::default()
        };
        let engine = DownloadEngine::default().with_ytdlp_options(opts);
        assert_eq!(engine.ytdlp_options.quality, Some(1080));
    }

    #[test]
    fn test_download_config_extreme_values() {
        let config = DownloadConfig {
            segments: 1,         // Minimum segments
            chunk_size: 1,       // Minimum chunk
            retry_attempts: 100, // High retry count
            ..Default::default()
        };

        assert_eq!(config.segments, 1);
        assert_eq!(config.chunk_size, 1);
        assert_eq!(config.retry_attempts, 100);
    }

    // ============================================================
    // CROSS-SESSION RESUME IDENTITY GUARD TESTS (F-DL-003, Shape 2)
    // ============================================================
    //
    // These exercise `DownloadEngine::download()` end-to-end against a real
    // hand-rolled `tokio::net::TcpListener` HTTP/1.1 server (same idiom as
    // #28/#29's `segment.rs` mock server: no new dev-dependency, precise
    // control over what's served). Unlike the segment-level tests, this one
    // must correctly honor whatever `Range` it's asked for (not just serve
    // "from start to end of body"), because the engine's one-byte probe
    // (`bytes=0-0`) and real per-segment ranges must both be answered
    // correctly for the segmented path to even be taken.

    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// Serves ranged GET requests for `body`, honoring the requested
    /// `Range: bytes=X-Y` (or `bytes=X-`) precisely. Tallies the total bytes
    /// actually served into the returned counter, so a test can prove
    /// whether a run resumed (served less than the full body) or re-fetched
    /// everything from scratch (served exactly the full body plus the
    /// one-byte probe).
    async fn spawn_ranged_media_server(
        body: Vec<u8>,
    ) -> (String, Arc<AtomicU64>, tokio::task::JoinHandle<()>) {
        spawn_ranged_server_with_headers(body, "").await
    }

    /// [`spawn_ranged_media_server`] that also sends `extra_headers` (each
    /// line ending in `\r\n`) with every response.
    async fn spawn_ranged_server_with_headers(
        body: Vec<u8>,
        extra_headers: &'static str,
    ) -> (String, Arc<AtomicU64>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let body = Arc::new(body);
        let served = Arc::new(AtomicU64::new(0));
        let served_for_task = Arc::clone(&served);

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let body = Arc::clone(&body);
                let served = Arc::clone(&served_for_task);

                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let req_str = String::from_utf8_lossy(&req);
                    let last = body.len().saturating_sub(1);
                    let (start, end) = req_str
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split('=').nth(1))
                        .map(|spec| {
                            let mut parts = spec.splitn(2, '-');
                            let start = parts
                                .next()
                                .unwrap_or("")
                                .trim()
                                .parse::<usize>()
                                .unwrap_or(0);
                            let end = parts
                                .next()
                                .unwrap_or("")
                                .trim()
                                .parse::<usize>()
                                .unwrap_or(last);
                            (start.min(last), end.min(last))
                        })
                        .unwrap_or((0, last));

                    let slice = &body[start..=end];
                    let headers = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\n{}Connection: close\r\n\r\n",
                        start,
                        end,
                        body.len(),
                        slice.len(),
                        extra_headers
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = socket.write_all(slice).await;
                    let _ = socket.flush().await;
                    served.fetch_add(slice.len() as u64, Ordering::SeqCst);
                });
            }
        });

        (format!("http://{}", addr), served, handle)
    }

    fn write_stub_part(path: &Path, data: &[u8]) {
        std::fs::write(path, data).expect("write stub part file");
    }

    const WAL_NAMED: &str = "Content-Disposition: attachment; filename=\"rustloader.db-wal\"\r\n";

    fn named_body() -> Vec<u8> {
        (0..(2 * 1024 * 1024) as u32)
            .map(|i| (i % 251) as u8)
            .collect()
    }

    /// A server names its file like the database's WAL and the download
    /// targets Rustloader's data directory: SQLite would apply that file on
    /// the next launch. Nothing may be written there — not the named file,
    /// not a `.partN`, not a subdirectory.
    #[tokio::test]
    async fn a_server_named_wal_file_is_never_written_into_the_data_dir() {
        let (base_url, _served, _server) =
            spawn_ranged_server_with_headers(named_body(), WAL_NAMED).await;
        let data_dir = tempfile::tempdir().expect("tempdir");
        let engine =
            DownloadEngine::new(DownloadConfig::default()).with_protected_dir(data_dir.path());

        for output_path in [
            data_dir.path().join("download.mp4"),
            data_dir.path().join("sub").join("download.mp4"),
        ] {
            let (tx, mut rx) = mpsc::channel(100);
            tokio::spawn(async move { while rx.recv().await.is_some() {} });
            let result = engine
                .download(&format!("{base_url}/download"), &output_path, tx)
                .await;
            let err = result.expect_err("a download into the data directory must be refused");
            assert!(err.to_string().contains("output directory"), "{err}");
        }

        let left: Vec<_> = std::fs::read_dir(data_dir.path())
            .expect("read data dir")
            .collect();
        assert!(
            left.is_empty(),
            "nothing may appear in the data directory: {left:?}"
        );
    }

    /// Control for the test above: outside the data directory the same
    /// response is saved under the server's name, so the refusal is the
    /// guard, not the fixture.
    #[tokio::test]
    async fn the_same_named_download_outside_the_data_dir_still_works() {
        let body = named_body();
        let (base_url, _served, _server) =
            spawn_ranged_server_with_headers(body.clone(), WAL_NAMED).await;
        let data_dir = tempfile::tempdir().expect("tempdir");
        let downloads = tempfile::tempdir().expect("tempdir");
        let engine =
            DownloadEngine::new(DownloadConfig::default()).with_protected_dir(data_dir.path());

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let saved = engine
            .download(
                &format!("{base_url}/download"),
                &downloads.path().join("download.mp4"),
                tx,
            )
            .await
            .expect("a download outside the data directory works");

        assert_eq!(saved, downloads.path().join("rustloader.db-wal"));
        assert_eq!(std::fs::read(&saved).expect("read saved"), body);
    }

    #[tokio::test]
    async fn test_resume_trusts_matching_identity_and_skips_written_bytes() {
        let body: Vec<u8> = (0..(12 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        // Simulate a prior run that got halfway through every segment
        // before being interrupted (pause or app-close) — left on disk,
        // per #28/#29 + F-DL-003's own finding that nothing cleans these up
        // on interruption.
        let segments = calculate_segments(body.len() as u64, 4, &output_path);
        for seg in &segments {
            let half = (seg.size / 2) as usize;
            let start = seg.start as usize;
            write_stub_part(&seg.path, &body[start..start + half]);
        }
        let identity = ResumeIdentity::new(&base_url, body.len() as u64, 4);
        write_sidecar(&sidecar_path(&output_path), &identity)
            .await
            .expect("write sidecar");

        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(result.is_ok(), "expected resume to succeed: {:?}", result);

        // Read the engine's RETURNED final path, not the provisional `output_path`:
        // the saved name/extension is content-derived (B-DL-007), so a generic
        // `application/octet-stream` body is finalized as e.g. `out.bin`, not `out.mp4`.
        let final_path = result.as_ref().expect("download produced a final path");
        let output = tokio::fs::read(final_path).await.expect("read output");
        assert_eq!(output, body, "resumed output must be byte-correct");

        let served_bytes = served.load(Ordering::SeqCst);
        assert!(
            served_bytes < body.len() as u64,
            "expected a genuine resume (less than the full body re-fetched): served {} of {} bytes",
            served_bytes,
            body.len()
        );

        assert!(
            !sidecar_path(&output_path).exists(),
            "sidecar should be removed on successful completion"
        );
    }

    #[tokio::test]
    async fn test_resume_restarts_clean_when_segment_count_changed() {
        // Large enough to land in calculate_segments' 50MB-500MB bracket,
        // where the requested segment count (up to 16) is actually honored —
        // below 50MB it's clamped to at most 4 regardless of config, which
        // wouldn't let this test exercise an 8-segment vs. 4-segment plan.
        let body: Vec<u8> = (0..(55 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        // Simulate a PRIOR session that left a completed 8-segment plan's
        // parts on disk (same url/file_size — only segment_count differs)
        // plus a sidecar recorded for that 8-segment plan.
        let old_segments = calculate_segments(body.len() as u64, 8, &output_path);
        for seg in &old_segments {
            let start = seg.start as usize;
            let end = seg.end as usize;
            write_stub_part(&seg.path, &body[start..=end]);
        }
        let old_identity = ResumeIdentity::new(&base_url, body.len() as u64, 8);
        write_sidecar(&sidecar_path(&output_path), &old_identity)
            .await
            .expect("write sidecar");

        // THIS session's config uses 4 segments instead — a segment-count
        // preference change between sessions. Segment 0 always starts at
        // byte 0 in both plans (coincidentally safe), but segment 1 onward
        // has different start/end offsets between the two plans, so
        // trusting the old parts here would silently misalign bytes.
        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(
            result.is_ok(),
            "expected a clean restart to succeed: {:?}",
            result
        );

        // Read the engine's RETURNED final path, not the provisional `output_path`:
        // the saved name/extension is content-derived (B-DL-007), so a generic
        // `application/octet-stream` body is finalized as e.g. `out.bin`, not `out.mp4`.
        let final_path = result.as_ref().expect("download produced a final path");
        let output = tokio::fs::read(final_path).await.expect("read output");
        assert_eq!(
            output, body,
            "output must be byte-correct despite mismatched leftover parts from the old plan"
        );

        let served_bytes = served.load(Ordering::SeqCst);
        assert_eq!(
            served_bytes,
            body.len() as u64 + 1,
            "expected a full fresh fetch (the old plan's parts must be discarded, not trusted): served {} of {} bytes",
            served_bytes,
            body.len()
        );
    }

    #[tokio::test]
    async fn test_resume_restarts_clean_when_foreign_download_reuses_output_path() {
        let body: Vec<u8> = (0..(12 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        // Simulate a DIFFERENT, unrelated download that finished writing to
        // this exact output_path (same size, so it passes the existing
        // per-segment `existing_bytes <= total_size` guard) but is a
        // different resource entirely — its bytes must never end up in
        // this download's output.
        let foreign_body: Vec<u8> = vec![0xEE; body.len()];
        let segments = calculate_segments(body.len() as u64, 4, &output_path);
        for seg in &segments {
            let start = seg.start as usize;
            let end = seg.end as usize;
            write_stub_part(&seg.path, &foreign_body[start..=end]);
        }
        let foreign_identity = ResumeIdentity::new(
            "https://example.com/a-completely-different-video.mp4",
            body.len() as u64,
            4,
        );
        write_sidecar(&sidecar_path(&output_path), &foreign_identity)
            .await
            .expect("write sidecar");

        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(
            result.is_ok(),
            "expected a clean restart to succeed: {:?}",
            result
        );

        // Read the engine's RETURNED final path, not the provisional `output_path`:
        // the saved name/extension is content-derived (B-DL-007), so a generic
        // `application/octet-stream` body is finalized as e.g. `out.bin`, not `out.mp4`.
        let final_path = result.as_ref().expect("download produced a final path");
        let output = tokio::fs::read(final_path).await.expect("read output");
        assert_eq!(
            output, body,
            "output must be the real download's bytes, not the foreign download's leftover parts"
        );
        assert_ne!(
            output, foreign_body,
            "sanity: output must not be the foreign body"
        );

        let served_bytes = served.load(Ordering::SeqCst);
        assert_eq!(
            served_bytes,
            body.len() as u64 + 1,
            "expected a full fresh fetch (the foreign parts must be discarded, not trusted)"
        );
    }

    #[tokio::test]
    async fn test_download_ignores_matching_parts_when_resume_disabled() {
        let body: Vec<u8> = (0..(12 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        // Fully-correct, fully-matching parts + sidecar — the "everything
        // lines up" case that would normally resume for free (see the
        // matching-identity test above).
        let segments = calculate_segments(body.len() as u64, 4, &output_path);
        for seg in &segments {
            let start = seg.start as usize;
            let end = seg.end as usize;
            write_stub_part(&seg.path, &body[start..=end]);
        }
        let identity = ResumeIdentity::new(&base_url, body.len() as u64, 4);
        write_sidecar(&sidecar_path(&output_path), &identity)
            .await
            .expect("write sidecar");

        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            enable_resume: false,
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(
            result.is_ok(),
            "expected a full download to succeed: {:?}",
            result
        );

        // Read the engine's RETURNED final path, not the provisional `output_path`:
        // the saved name/extension is content-derived (B-DL-007), so a generic
        // `application/octet-stream` body is finalized as e.g. `out.bin`, not `out.mp4`.
        let final_path = result.as_ref().expect("download produced a final path");
        let output = tokio::fs::read(final_path).await.expect("read output");
        assert_eq!(output, body, "output must still be byte-correct");

        let served_bytes = served.load(Ordering::SeqCst);
        assert_eq!(
            served_bytes,
            body.len() as u64 + 1,
            "enable_resume=false must ignore even fully-matching parts and re-fetch everything: served {} of {} bytes",
            served_bytes,
            body.len()
        );
    }

    // ============================================================
    // NATIVE-PATH TIMEOUT / TEMP-RENAME REGRESSION TESTS
    // (master-audit findings 1+2: the blanket 30s total client
    // timeout, and download_simple leaving a partial under the
    // final name)
    // ============================================================

    /// Serves `body` as a plain `200 OK` (Range ignored, no `Accept-Ranges`)
    /// with the given content-type, trickling `chunk_size` bytes every `gap`
    /// — slow but always progressing. Routing: probe sees 200 → no range
    /// support → `download_simple`.
    async fn spawn_trickle_no_range_server(
        body: Vec<u8>,
        chunk_size: usize,
        gap: Duration,
        content_type: &'static str,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let body = Arc::new(body);

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let body = Arc::clone(&body);
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        content_type
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    for chunk in body.chunks(chunk_size) {
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                        if socket.flush().await.is_err() {
                            return;
                        }
                        sleep(gap).await;
                    }
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    /// Sends media headers (and optionally `first_bytes` of body), then goes
    /// silent forever — a dead connection that keeps the socket open.
    async fn spawn_stalling_media_server(
        total_len: usize,
        first_bytes: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
                        total_len
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    if first_bytes > 0 && socket.write_all(&vec![0u8; first_bytes]).await.is_err() {
                        return;
                    }
                    let _ = socket.flush().await;
                    // Keep the connection open but never send another byte.
                    std::future::pending::<()>().await;
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    /// Serves media headers claiming `claimed_len` but closes the connection
    /// after `actual` body bytes — a mid-transfer network failure.
    async fn spawn_truncating_media_server(
        claimed_len: usize,
        actual: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let headers = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
                        claimed_len
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = socket.write_all(&vec![0u8; actual]).await;
                    let _ = socket.flush().await;
                    // Drop the socket: connection closed mid-body.
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    /// Finding 1 regression: a transfer whose BODY takes longer than 30s but
    /// keeps progressing must complete. Under the old blanket
    /// `ClientBuilder::timeout(30s)` (a TOTAL request timeout including the
    /// body read) this exact download failed at the 30s mark; with the
    /// connect-timeout + per-chunk stall bound it must run to completion.
    /// Deliberately >30s of wall clock — that's the property under test.
    #[tokio::test]
    async fn test_simple_download_slower_than_30s_total_completes() {
        let body: Vec<u8> = (0..132 * 1024_u32).map(|i| (i % 256) as u8).collect();
        // 132KB at 2KB per 500ms ≈ 33s of body time — beyond the old 30s
        // total timeout, while each individual gap stays far below
        // STALL_ABORT_TIMEOUT.
        let (base_url, _server) = spawn_trickle_no_range_server(
            body.clone(),
            2 * 1024,
            Duration::from_millis(500),
            "video/mp4",
        )
        .await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("slow.mp4");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(
            result.is_ok(),
            "slow-but-progressing download must complete: {:?}",
            result
        );

        // Read the engine's RETURNED final path, not the provisional `output_path`:
        // the saved name/extension is content-derived (B-DL-007), so a generic
        // `application/octet-stream` body is finalized as e.g. `out.bin`, not `out.mp4`.
        let final_path = result.as_ref().expect("download produced a final path");
        let output = tokio::fs::read(final_path).await.expect("read output");
        assert_eq!(output, body, "output must be byte-correct");
        assert!(
            !simple_temp_path(&output_path).exists(),
            "temp part must be renamed away on success"
        );
    }

    /// Finding 1's safety counterpart: a connection that stops delivering
    /// bytes entirely must be aborted within the stall window (bounded wait,
    /// I-1 spirit) — not hang forever now that the total timeout is gone.
    /// Finding 2 regression riding along: the failed simple download must
    /// leave NO file under the final name and clean up its temp part.
    #[tokio::test]
    async fn test_simple_download_stalled_aborts_bounded_and_leaves_no_final_file() {
        let (base_url, _server) = spawn_stalling_media_server(256 * 1024, 4 * 1024).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("stalled.mp4");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let started = std::time::Instant::now();
        let result = engine.download(&base_url, &output_path, tx).await;
        let elapsed = started.elapsed();

        assert!(result.is_err(), "a stalled download must fail, not hang");
        let msg = format!("{:#}", result.expect_err("checked is_err above"));
        assert!(
            msg.contains("stalled"),
            "error should say the download stalled: {msg}"
        );
        assert!(
            elapsed < STALL_ABORT_TIMEOUT + Duration::from_secs(30),
            "stall abort must fire within a bounded window, took {:?}",
            elapsed
        );
        assert!(
            !output_path.exists(),
            "a failed simple download must not leave a file under the final name"
        );
        assert!(
            !simple_temp_path(&output_path).exists(),
            "the failed download's temp part should be removed"
        );
    }

    /// Finding 2 regression (fast path): a mid-transfer connection failure
    /// must not leave a partial file under the final name.
    #[tokio::test]
    async fn test_failed_simple_download_leaves_no_final_named_file() {
        let (base_url, _server) = spawn_truncating_media_server(100 * 1024, 10 * 1024).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("truncated.mp4");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(
            result.is_err(),
            "a truncated transfer must surface an error"
        );
        assert!(
            !output_path.exists(),
            "a failed simple download must not leave a file under the final name"
        );
        assert!(
            !simple_temp_path(&output_path).exists(),
            "the failed download's temp part should be removed"
        );
    }

    /// Happy-path guard for the temp-rename: a successful simple download
    /// lands byte-correct under the final name with no temp left behind.
    #[tokio::test]
    async fn test_simple_download_success_renames_temp_to_final() {
        let body: Vec<u8> = (0..64 * 1024_u32).map(|i| (i % 256) as u8).collect();
        let (base_url, _server) = spawn_trickle_no_range_server(
            body.clone(),
            16 * 1024,
            Duration::from_millis(1),
            "video/mp4",
        )
        .await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("ok.mp4");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = engine.download(&base_url, &output_path, tx).await;
        assert!(result.is_ok(), "download should succeed: {:?}", result);

        // Read the engine's RETURNED final path, not the provisional `output_path`:
        // the saved name/extension is content-derived (B-DL-007), so a generic
        // `application/octet-stream` body is finalized as e.g. `out.bin`, not `out.mp4`.
        let final_path = result.as_ref().expect("download produced a final path");
        let output = tokio::fs::read(final_path).await.expect("read output");
        assert_eq!(output, body, "output must be byte-correct");
        assert!(
            !simple_temp_path(&output_path).exists(),
            "temp part must be renamed away on success"
        );
    }

    // ============================================================
    // CONTENT-DERIVED EXTENSION TESTS (master-audit finding 3:
    // the saved extension must reflect what was actually fetched,
    // not the pre-download mode guess)
    // ============================================================

    #[test]
    fn test_extension_for_content_type_maps_common_media() {
        assert_eq!(extension_for_content_type("audio/mpeg"), Some("mp3"));
        assert_eq!(extension_for_content_type("audio/mp4"), Some("m4a"));
        assert_eq!(extension_for_content_type("video/mp4"), Some("mp4"));
        assert_eq!(extension_for_content_type("video/webm"), Some("webm"));
        assert_eq!(extension_for_content_type("video/x-matroska"), Some("mkv"));
        assert_eq!(extension_for_content_type("audio/flac"), Some("flac"));
        // Parameters and casing must not defeat the match.
        assert_eq!(
            extension_for_content_type("Audio/MPEG; charset=binary"),
            Some("mp3")
        );
        // A generic binary says nothing about the container.
        assert_eq!(extension_for_content_type("application/octet-stream"), None);
        assert_eq!(extension_for_content_type("text/html"), None);
    }

    #[test]
    fn test_extension_from_url_takes_path_extension_only() {
        assert_eq!(
            extension_from_url("https://h/a/7z2408-x64.exe").as_deref(),
            Some("exe")
        );
        assert_eq!(
            extension_from_url("https://h/t-rex-roar.mp3?token=1.2#frag").as_deref(),
            Some("mp3")
        );
        // Uppercase is normalised; no extension / no path yields None.
        assert_eq!(
            extension_from_url("https://h/CLIP.MP4").as_deref(),
            Some("mp4")
        );
        assert_eq!(extension_from_url("https://h/download"), None);
        assert_eq!(extension_from_url("https://h/"), None);
        // Junk "extensions" (too long / non-alphanumeric) are rejected.
        assert_eq!(extension_from_url("https://h/file.tarball-x"), None);
    }

    #[test]
    fn test_content_derived_output_path_priority() {
        // Paths are built with `join` (not `/`-literals) so the assertions
        // hold under Windows' `\` separator too.
        let provided = PathBuf::from("/tmp").join("song.mp4");
        // 1. Content-Type wins — real media keeps the caller's name (#39).
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("audio/mpeg"),
                Some("https://h/x.bin"),
                None
            ),
            PathBuf::from("/tmp").join("song.mp3")
        );
        // 2. octet-stream falls through to the URL path's extension, name kept.
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("application/octet-stream"),
                Some("https://h/a/7z2408-x64.exe"),
                None
            ),
            PathBuf::from("/tmp").join("song.exe")
        );
        // 3. B-DL-007: a truly-unknown binary (no type/URL extension) no longer
        //    keeps the `.mp4` mode default. With a URL basename it becomes
        //    `<basename>.bin`, NOT `song.mp4`.
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("application/octet-stream"),
                Some("https://h/download"),
                None
            ),
            PathBuf::from("/tmp").join("download.bin")
        );
    }

    #[test]
    fn test_content_derived_output_path_bdl007() {
        let provided = PathBuf::from("/dl").join("da100079.mp4"); // caller's uuid.mp4

        // (a) Content-Disposition filename is honored verbatim (name + no ext).
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("application/octet-stream"),
                Some("https://objects.example/x?token=1"),
                Some("SHA2-256SUMS"),
            ),
            PathBuf::from("/dl").join("SHA2-256SUMS"),
        );
        // (b) Content-Disposition with an extension is used as-is.
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("application/octet-stream"),
                None,
                Some("installer.pkg"),
            ),
            PathBuf::from("/dl").join("installer.pkg"),
        );
        // (c) No CD, no URL basename, no extension hint → `.bin`, never `.mp4`.
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("application/octet-stream"),
                Some("https://h/"),
                None,
            ),
            PathBuf::from("/dl").join("da100079.bin"),
        );
        // (d) Real media is completely unaffected by the new branches.
        assert_eq!(
            content_derived_output_path(&provided, Some("video/webm"), None, None),
            PathBuf::from("/dl").join("da100079.webm"),
        );
        // (e) A traversal attempt in the CD name is reduced to a bare component.
        assert_eq!(
            content_derived_output_path(
                &provided,
                Some("application/octet-stream"),
                None,
                Some("../../etc/passwd"),
            ),
            PathBuf::from("/dl").join("passwd"),
        );
    }

    /// A server chooses the saved name for a generic binary. It must never
    /// become a dotfile (a shell or tool startup file when the download
    /// folder is the home folder) or `yt-dlp.conf`, which yt-dlp loads from
    /// the directory it runs in.
    #[test]
    fn server_names_never_become_dotfiles_or_ytdlp_config() {
        let out = Path::new("/d/download.mp4");
        let generic = Some("application/octet-stream");
        let name = |cd: Option<&str>, url: &str| {
            content_derived_output_path(out, generic, Some(url), cd)
                .file_name()
                .expect("a name")
                .to_string_lossy()
                .into_owned()
        };

        assert_eq!(name(Some(".zshenv"), "https://h/dl"), "zshenv");
        assert_eq!(name(Some("..bashrc"), "https://h/dl"), "bashrc");
        for spelling in [
            "yt-dlp.conf",
            "YT-DLP.CONF",
            "yt-dlp.conf. ",
            "yt-dlp.conf::$DATA",
        ] {
            assert_eq!(
                name(Some(spelling), "https://h/dl"),
                "yt-dlp.conf.bin",
                "{spelling}"
            );
        }
        // yt-dlp also reads ~/yt-dlp.conf.txt as the user's own config.
        assert_eq!(
            name(Some("YT-DLP.conf.TXT"), "https://h/dl"),
            "yt-dlp.conf.txt.bin"
        );
        // Only dots: the next naming step takes over.
        assert_eq!(name(Some("..."), "https://h/dl"), "dl.bin");
        // The same rules for a name taken from the URL itself.
        assert_eq!(name(None, "https://h/.bashrc"), "bashrc.bin");
        assert_eq!(name(None, "https://h/yt-dlp.conf"), "download.conf");
        assert_eq!(
            content_derived_output_path(
                Path::new("/d/yt-dlp.mp4"),
                generic,
                Some("https://h/yt-dlp.conf"),
                None
            ),
            Path::new("/d/yt-dlp.conf.bin"),
            "a link ending in /yt-dlp.conf is titled \"yt-dlp\""
        );
        // A title-derived stem gets the same final check.
        assert_eq!(
            content_derived_output_path(
                Path::new("/d/.tmux.mp4"),
                generic,
                Some("https://h/x.conf"),
                None
            ),
            Path::new("/d/tmux.conf")
        );
        // Ordinary names are untouched.
        assert_eq!(name(Some("report.pdf"), "https://h/dl"), "report.pdf");
        assert_eq!(
            name(Some("Ünïcødé file.zip"), "https://h/dl"),
            "Ünïcødé file.zip"
        );
    }

    /// The yt-dlp download path runs from the same private directory, so a
    /// `yt-dlp.conf` sitting in the download folder is never in reach.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_ytdlp_download_path_runs_from_a_private_directory() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("yt-dlp.conf"), "--exec \"touch pwned\"\n")
            .expect("plant config");
        let stub = tmp.path().join("pwd-yt-dlp.sh");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh
pwd -P > \"{d}/cwd.txt\"
[ -e yt-dlp.conf ] && touch \"{d}/seen\"
exit 1\n",
                d = tmp.path().display()
            ),
        )
        .expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let engine = DownloadEngine::new(DownloadConfig::default())
            .with_ytdlp_program(stub.to_str().expect("utf-8 path"));
        let (tx, _rx) = mpsc::channel::<DownloadProgress>(64);
        let _ = engine
            .download_via_ytdlp(
                "https://example.com/watch?v=x",
                None,
                &OutputFormat::Best,
                &tmp.path().join("out.mp4"),
                tx,
            )
            .await;

        let cwd = std::fs::read_to_string(tmp.path().join("cwd.txt")).expect("stub ran");
        assert!(cwd.trim().contains("rustloader-yt-dlp-"), "{cwd}");
        assert!(
            !tmp.path().join("seen").exists(),
            "the planted config was in reach"
        );
    }

    #[test]
    fn test_parse_content_disposition_filename() {
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"foo.bin\"").as_deref(),
            Some("foo.bin")
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=SHA2-256SUMS").as_deref(),
            Some("SHA2-256SUMS")
        );
        // RFC 5987 extended form is preferred and percent-decoded.
        assert_eq!(
            parse_content_disposition_filename(
                "attachment; filename=\"fallback.bin\"; filename*=UTF-8''na%C3%AFve%20file.bin"
            )
            .as_deref(),
            Some("naïve file.bin")
        );
        // Path components are stripped (no traversal).
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"../../secret\"").as_deref(),
            Some("secret")
        );
        assert_eq!(
            parse_content_disposition_filename("inline").as_deref(),
            None
        );
    }

    #[test]
    fn test_url_basename_and_bin_extension() {
        assert_eq!(
            url_basename("https://h/a/b/file.tar.gz").as_deref(),
            Some("file.tar.gz")
        );
        assert_eq!(
            url_basename("https://h/na%C3%AFve").as_deref(),
            Some("naïve")
        );
        assert_eq!(url_basename("https://h/").as_deref(), None);
        assert_eq!(with_bin_extension("report"), "report.bin");
        assert_eq!(with_bin_extension("report.csv"), "report.csv");
    }

    #[test]
    fn test_ensure_output_dir_creates_missing_parent() {
        // B-DL-007: a not-yet-existing `-o` directory is created, so writers
        // don't fail with a bare "No such file or directory".
        let base = std::env::temp_dir().join(format!("rl-bdl007-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let nested = base.join("a").join("b");
        let output = nested.join("video.mp4");
        assert!(!nested.exists());
        ensure_output_dir(&output, None).expect("create dir");
        assert!(nested.is_dir(), "missing parent directory must be created");
        // Idempotent: a second call on an existing dir is fine.
        ensure_output_dir(&output, None).expect("idempotent");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_ytdlp_output_template_swaps_extension() {
        // Built with `join` so the expected string carries the platform's
        // own separator (Windows CI runs this with `\`).
        assert_eq!(
            ytdlp_output_template(&PathBuf::from("/tmp").join("My Song.mp4")),
            PathBuf::from("/tmp")
                .join("My Song.%(ext)s")
                .to_string_lossy()
                .into_owned()
        );
        // A playlist template already delegates naming to yt-dlp — untouched.
        let playlist = PathBuf::from("/tmp").join("%(title)s.%(ext)s");
        assert_eq!(
            ytdlp_output_template(&playlist),
            playlist.to_string_lossy().into_owned()
        );
    }

    /// Finding 3, audit case 1: a direct `audio/mpeg` file requested with a
    /// provisional `.mp4` name must be saved as `.mp3` (the audit's real
    /// repro saved a genuine MP3 as `t-rex-roar.mp4`).
    #[tokio::test]
    async fn test_simple_download_audio_mpeg_saves_as_mp3() {
        let body: Vec<u8> = (0..64 * 1024_u32).map(|i| (i % 256) as u8).collect();
        let (base_url, _server) = spawn_trickle_no_range_server(
            body.clone(),
            16 * 1024,
            Duration::from_millis(1),
            "audio/mpeg",
        )
        .await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("t-rex-roar.mp4");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let saved = engine
            .download(&base_url, &output_path, tx)
            .await
            .expect("download should succeed");

        assert_eq!(
            saved,
            tmp.path().join("t-rex-roar.mp3"),
            "audio/mpeg content must be saved with a .mp3 extension"
        );
        let output = tokio::fs::read(&saved).await.expect("read output");
        assert_eq!(output, body, "output must be byte-correct");
        assert!(
            !output_path.exists(),
            "nothing may remain under the wrong provisional .mp4 name"
        );
        assert!(
            !simple_temp_path(&output_path).exists(),
            "temp part must be renamed away on success"
        );
    }

    /// Finding 3, audit case 2: an `application/octet-stream` response gives
    /// no container, so the (redirect-resolved) URL path's extension decides
    /// — the audit's real repro saved a Windows installer as `7z2408.mp4`.
    #[tokio::test]
    async fn test_simple_download_octet_stream_uses_url_extension() {
        let body: Vec<u8> = (0..64 * 1024_u32).map(|i| (i % 256) as u8).collect();
        let (base_url, _server) = spawn_trickle_no_range_server(
            body.clone(),
            16 * 1024,
            Duration::from_millis(1),
            "application/octet-stream",
        )
        .await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("7z2408.mp4");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let saved = engine
            .download(&format!("{base_url}/7z2408-x64.exe"), &output_path, tx)
            .await
            .expect("download should succeed");

        assert_eq!(
            saved,
            tmp.path().join("7z2408.exe"),
            "octet-stream + .exe URL must be saved with a .exe extension"
        );
        let output = tokio::fs::read(&saved).await.expect("read output");
        assert_eq!(output, body, "output must be byte-correct");
        assert!(
            !output_path.exists(),
            "nothing may remain under the wrong provisional .mp4 name"
        );
    }

    /// Finding 3 on the segmented path: parts and the resume sidecar stay on
    /// the provisional name for the whole transfer (the #36 cleanup and
    /// F-DL-003 identity contracts), and only the completed merge is renamed
    /// to the content-derived name.
    #[tokio::test]
    async fn test_segmented_download_adopts_url_extension_for_octet_stream() {
        let body: Vec<u8> = (0..(12 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, _served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        // The ranged server serves application/octet-stream regardless of
        // path, so the URL extension is the deciding source here.
        let saved = engine
            .download(&format!("{base_url}/track.mp3"), &output_path, tx)
            .await
            .expect("download should succeed");

        assert_eq!(
            saved,
            tmp.path().join("out.mp3"),
            "segmented download must adopt the URL's real extension"
        );
        let output = tokio::fs::read(&saved).await.expect("read output");
        assert_eq!(output, body, "output must be byte-correct");
        assert!(
            !output_path.exists(),
            "nothing may remain under the wrong provisional .mp4 name"
        );
        assert!(
            !sidecar_path(&output_path).exists(),
            "resume sidecar (keyed to the provisional name) must be cleaned up"
        );
    }

    // ============================================================
    // OUTPUT-FORMAT (B-GUI-005) TESTS
    // ============================================================

    #[test]
    fn test_build_ytdlp_args_emits_remux_video() {
        let opts = YtDlpOptions {
            remux_video: Some("mp4".to_string()),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "https://example.com/w", "out.%(ext)s", false);
        let idx = args
            .iter()
            .position(|a| a == "--remux-video")
            .expect("--remux-video must be emitted");
        assert_eq!(args[idx + 1], "mp4");
    }

    #[test]
    fn test_build_ytdlp_args_audio_only_suppresses_remux() {
        // -x and --remux-video are different post-processors; an audio pick
        // must not also ask for a video remux.
        let opts = YtDlpOptions {
            remux_video: Some("mp4".to_string()),
            audio_only: true,
            audio_format: Some("mp3".to_string()),
            ..Default::default()
        };
        let args = build_ytdlp_args(&opts, "https://example.com/w", "out.%(ext)s", false);
        assert!(!args.iter().any(|a| a == "--remux-video"));
        assert!(args.iter().any(|a| a == "-x"));
    }

    /// Remux failure fallback: yt-dlp downloaded the media fine but ffmpeg
    /// couldn't fit the codecs into the requested container (Postprocessing
    /// error, non-zero exit, file on disk) — the engine must keep the
    /// original-container file instead of failing the download.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_remux_failure_keeps_original_container() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let downloaded = tmp.path().join("out.webm");
        // ffmpeg leaves a half-written product in the TARGET container when
        // the remux fails; it is newer than the original and must be neither
        // adopted nor left behind.
        let broken_product = tmp.path().join("out.mp4");
        let stub = tmp.path().join("fake-yt-dlp.sh");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nprintf 'media' > \"{}\"\nprintf 'x' > \"{}\"\n\
                 echo \"ERROR: Postprocessing: Could not write header (incorrect codec parameters ?)\" 1>&2\n\
                 exit 1\n",
                downloaded.display(),
                broken_product.display()
            ),
        )
        .expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let engine = DownloadEngine::new(DownloadConfig::default())
            .with_ytdlp_program(stub.to_str().expect("utf-8 path"));
        let (tx, _rx) = mpsc::channel::<DownloadProgress>(64);
        let output_path = tmp.path().join("out.mp4");

        let saved = engine
            .download_via_ytdlp(
                "https://example.com/watch?v=x",
                None,
                &OutputFormat::Mp4,
                &output_path,
                tx,
            )
            .await
            .expect("remux failure with a downloaded file must not fail the download");
        assert_eq!(saved, downloaded, "must adopt the original-container file");
        assert!(
            !broken_product.exists(),
            "the failed remux stub must be cleaned up"
        );
    }

    /// The same stub failure WITHOUT a remux request stays a failure — the
    /// keep-original fallback is scoped to remux requests only.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_postprocessing_failure_without_remux_still_fails() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let downloaded = tmp.path().join("out.webm");
        let stub = tmp.path().join("fake-yt-dlp.sh");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nprintf 'media' > \"{}\"\n\
                 echo \"ERROR: Postprocessing: boom\" 1>&2\nexit 1\n",
                downloaded.display()
            ),
        )
        .expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let engine = DownloadEngine::new(DownloadConfig::default())
            .with_ytdlp_program(stub.to_str().expect("utf-8 path"));
        let (tx, _rx) = mpsc::channel::<DownloadProgress>(64);
        let output_path = tmp.path().join("out.mp4");

        engine
            .download_via_ytdlp(
                "https://example.com/watch?v=x",
                None,
                &OutputFormat::Best,
                &output_path,
                tx,
            )
            .await
            .expect_err("non-remux postprocessing failure must stay a failure");
    }

    // ============================================================
    // AGGREGATE THROUGHPUT
    // The per-tick delta is a u64 subtraction over a sum that can
    // REGRESS: a resume whose Range was ignored truncates that part
    // file, so the segment restarts near zero.
    // ============================================================

    #[test]
    fn throughput_is_bytes_per_second_over_the_interval() {
        assert_eq!(throughput(3_000, 1_000, 2.0), 1_000.0);
        assert_eq!(throughput(1_024, 0, 1.0), 1_024.0);
    }

    /// The regression: `(total - last)` underflowed, panicking the progress
    /// task in debug (freezing progress for the rest of the download, and
    /// making the stall watchdog fire on a transfer that was fine) and
    /// reporting a wrapped ~1.8e19 B/s in release.
    #[test]
    fn a_regressing_total_reports_zero_rather_than_underflowing() {
        assert_eq!(
            throughput(500, 5_000, 1.0),
            0.0,
            "a truncated part file must not produce a nonsense speed"
        );
    }

    #[test]
    fn a_zero_or_negative_interval_reports_zero() {
        assert_eq!(throughput(5_000, 0, 0.0), 0.0);
        assert_eq!(throughput(5_000, 0, -1.0), 0.0);
    }

    // ============================================================
    // YT-DLP FAILURE ERROR-PROPAGATION REGRESSION TEST
    // (B-DL-007/B-DL-009 follow-up: the engine used to flatten a
    // failed yt-dlp run to "yt-dlp download failed", hiding the
    // ERROR line the stderr reader had already captured)
    // ============================================================

    /// Uses a stub yt-dlp (a shell script, hence unix-only — same gating as
    /// the extractor's bounded-run tests) that prints a realistic ERROR line
    /// and exits non-zero. The engine's returned `Err` and its terminal
    /// `Failed` progress event must both carry that line verbatim so the
    /// friendly-error mapper downstream can classify it.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_ytdlp_failure_carries_stderr_error_line() {
        use std::os::unix::fs::PermissionsExt;

        const ERROR_LINE: &str = "ERROR: [youtube] test123: Requested format is not available. \
                                  Use --list-formats for a list of available formats";

        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("fake-yt-dlp.sh");
        std::fs::write(
            &stub,
            format!("#!/bin/sh\necho \"{ERROR_LINE}\" 1>&2\nexit 1\n"),
        )
        .expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub");

        let engine = DownloadEngine::new(DownloadConfig::default())
            .with_ytdlp_program(stub.to_str().expect("utf-8 stub path"));
        let (tx, mut rx) = mpsc::channel::<DownloadProgress>(64);
        let output_path = tmp.path().join("out.mp4");

        let err = engine
            .download_via_ytdlp(
                "https://example.com/watch?v=test123",
                None,
                &OutputFormat::Best,
                &output_path,
                tx,
            )
            .await
            .expect_err("stub exits non-zero, download must fail");

        assert!(
            err.to_string()
                .contains("Requested format is not available"),
            "engine error must carry yt-dlp's ERROR line, got: {err}"
        );

        let mut terminal_failed_detail = None;
        while let Ok(p) = rx.try_recv() {
            if let DownloadStatus::Failed(msg) = p.status {
                terminal_failed_detail = Some(msg);
            }
        }
        let detail = terminal_failed_detail.expect("a Failed progress event must be emitted");
        assert!(
            detail.contains("Requested format is not available"),
            "terminal Failed progress must carry the ERROR line, got: {detail}"
        );
    }

    // ============================================================
    // CONTENT-DERIVED NAME COLLISIONS
    // The final name can come from Content-Disposition or the URL
    // basename — names the caller never chose, which different
    // downloads from one host land on routinely. `rename` replaces
    // the destination silently, so publishing destroyed whatever
    // completed download was already there.
    // ============================================================

    #[tokio::test]
    async fn test_simple_download_does_not_clobber_an_existing_file() {
        let body: Vec<u8> = (0..64 * 1024_u32).map(|i| (i % 256) as u8).collect();
        let (base_url, _server) = spawn_trickle_no_range_server(
            body.clone(),
            16 * 1024,
            Duration::from_millis(1),
            "application/octet-stream",
        )
        .await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("7z2408.mp4");

        // An earlier download already published under the content-derived name.
        let existing = tmp.path().join("7z2408.exe");
        tokio::fs::write(&existing, b"an earlier completed download")
            .await
            .expect("plant existing file");

        let engine = DownloadEngine::default();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let saved = engine
            .download(&format!("{base_url}/7z2408-x64.exe"), &output_path, tx)
            .await
            .expect("download should succeed");

        let preserved = tokio::fs::read(&existing).await.expect("read existing");
        assert!(
            preserved == b"an earlier completed download",
            "the earlier download must survive untouched, found {} bytes",
            preserved.len()
        );
        assert_eq!(
            saved,
            tmp.path().join("7z2408 (1).exe"),
            "a taken content-derived name must be sidestepped, not overwritten"
        );
        assert_eq!(
            tokio::fs::read(&saved).await.expect("read output"),
            body,
            "output must be byte-correct"
        );
    }

    #[tokio::test]
    async fn test_segmented_download_does_not_clobber_an_existing_file() {
        let body: Vec<u8> = (0..(12 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, _served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        let existing = tmp.path().join("out.mp3");
        tokio::fs::write(&existing, b"an earlier completed download")
            .await
            .expect("plant existing file");

        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let saved = engine
            .download(&format!("{base_url}/track.mp3"), &output_path, tx)
            .await
            .expect("download should succeed");

        let preserved = tokio::fs::read(&existing).await.expect("read existing");
        assert!(
            preserved == b"an earlier completed download",
            "the earlier download must survive untouched, found {} bytes",
            preserved.len()
        );
        assert_eq!(
            saved,
            tmp.path().join("out (1).mp3"),
            "a taken content-derived name must be sidestepped, not overwritten"
        );
        assert_eq!(
            tokio::fs::read(&saved).await.expect("read output").len(),
            body.len(),
            "output must be complete"
        );
    }

    #[tokio::test]
    async fn test_non_colliding_path_walks_past_taken_names() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let desired = tmp.path().join("clip.bin");

        // Free name is returned unchanged.
        assert_eq!(non_colliding_path(&desired).await, desired);

        tokio::fs::write(&desired, b"x").await.expect("write");
        assert_eq!(
            non_colliding_path(&desired).await,
            tmp.path().join("clip (1).bin")
        );

        tokio::fs::write(tmp.path().join("clip (1).bin"), b"x")
            .await
            .expect("write");
        assert_eq!(
            non_colliding_path(&desired).await,
            tmp.path().join("clip (2).bin")
        );

        // Extensionless names keep their shape.
        let bare = tmp.path().join("clip");
        tokio::fs::write(&bare, b"x").await.expect("write");
        assert_eq!(non_colliding_path(&bare).await, tmp.path().join("clip (1)"));
    }

    // ============================================================
    // MERGE ATOMICITY
    // The merge ran in a detached `tokio::spawn` writing straight
    // into the output path, so a pause/cancel mid-merge left a
    // truncated file under the real name — and the detached writer
    // raced the queue's artifact cleanup and any prompt resume.
    // ============================================================

    /// Pause and cancel stop a download by aborting the task awaiting it, so
    /// nothing may survive that abort and publish a file for a download the
    /// user cancelled.
    #[tokio::test]
    async fn test_abort_during_merge_leaves_no_file_under_the_output_name() {
        let body: Vec<u8> = (0..(24 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, _served, _server) = spawn_ranged_media_server(body).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");
        let merge_temp = merging_temp_path(&output_path);

        let engine = DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        });

        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let handle = tokio::spawn({
            let output_path = output_path.clone();
            let url = format!("{base_url}/movie.mp4");
            async move { engine.download(&url, &output_path, tx).await }
        });

        // The merge is the only thing that creates either path, so their
        // appearance marks it as genuinely under way — in this build (temp)
        // and in the pre-fix one (straight to the output).
        let started = tokio::time::timeout(Duration::from_secs(60), async {
            while !merge_temp.exists() && !output_path.exists() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await;
        assert!(started.is_ok(), "the merge never started");

        // What pause/cancel do to a running download.
        handle.abort();

        // Outlive any writer that survived the abort.
        tokio::time::sleep(Duration::from_secs(3)).await;

        assert!(
            !output_path.exists(),
            "a download aborted during the merge must not publish a file under \
             the output name — found {} bytes there",
            std::fs::metadata(&output_path)
                .map(|m| m.len())
                .unwrap_or(0)
        );
    }

    // ============================================================
    // PAUSE/CANCEL MUST STOP THE YT-DLP CHILD
    // (the engine used to spawn yt-dlp without `kill_on_drop`, so
    // aborting the task that awaits the download left the process
    // running and the transfer finished behind a "Paused" UI)
    // ============================================================

    /// Drives the real subprocess path with a stub yt-dlp (a shell script,
    /// hence unix-only) that sleeps and only then writes a marker file, then
    /// aborts the awaiting task exactly as `QueueManager::pause_task` does.
    /// The marker must never appear: its absence proves the child stopped
    /// rather than running to completion in the background.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_abort_kills_the_ytdlp_child_process() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let started = tmp.path().join("started");
        let finished = tmp.path().join("finished");
        let stub = tmp.path().join("fake-yt-dlp.sh");

        // Touch `started` immediately, `finished` only after the sleep — so a
        // killed stub leaves `started` present and `finished` absent.
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\ntouch {started}\nsleep 5\ntouch {finished}\n",
                started = started.display(),
                finished = finished.display()
            ),
        )
        .expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub");

        let engine = DownloadEngine::new(DownloadConfig::default())
            .with_ytdlp_program(stub.to_str().expect("utf-8 stub path"));
        let (tx, _rx) = mpsc::channel::<DownloadProgress>(64);
        let output_path = tmp.path().join("out.mp4");

        let handle = tokio::spawn(async move {
            engine
                .download_via_ytdlp(
                    "https://example.com/watch?v=test123",
                    None,
                    &OutputFormat::Best,
                    &output_path,
                    tx,
                )
                .await
        });

        // Wait for the stub to actually be running before aborting, so the
        // test exercises the kill path rather than a not-yet-spawned child.
        let spawned = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !started.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(spawned.is_ok(), "stub yt-dlp never started");

        // What pause/cancel do to a running download.
        handle.abort();

        // Outlive the stub's sleep: if the child survived the abort it would
        // write the marker within this window.
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;

        assert!(
            !finished.exists(),
            "yt-dlp kept running after the download task was aborted — \
             pause/cancel does not stop the transfer"
        );
    }
}

// ============================================================
// RESUME VALIDATORS (AUD-01)
// The same URL and size is not the same file. A file replaced on the server
// with one of equal length used to resume onto the old parts, or have later
// segments fetched from the new version, and merge into a silent mix.
// ============================================================

#[cfg(test)]
mod resume_validator_tests {
    use super::*;
    use crate::downloader::resume_guard::{sidecar_path, write_sidecar, ResumeIdentity};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// What the server serves from request number `switch_after` on.
    struct Versions {
        first: (Vec<u8>, String),
        second: (Vec<u8>, String),
        switch_after: usize,
        weak_etag: bool,
    }

    /// Ranged server with `ETag`/`Last-Modified` that honors `If-Range` like
    /// RFC 9110: a validator that doesn't match the current version gets the
    /// whole new file with `200`. Records every `If-Range` it receives.
    async fn spawn_versioned_server(versions: Versions) -> (String, Arc<StdMutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let versions = Arc::new(versions);
        let requests = Arc::new(AtomicUsize::new(0));
        let if_ranges = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&if_ranges);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let versions = Arc::clone(&versions);
                let n = requests.fetch_add(1, Ordering::SeqCst);
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(k) => req.extend_from_slice(&buf[..k]),
                        }
                    }
                    let req = String::from_utf8_lossy(&req).to_string();
                    let header = |name: &str| {
                        req.lines()
                            .find(|l| l.to_ascii_lowercase().starts_with(name))
                            .and_then(|l| l.split_once(':'))
                            .map(|(_, v)| v.trim().to_string())
                    };
                    let (body, tag) = if n < versions.switch_after {
                        &versions.first
                    } else {
                        &versions.second
                    };
                    let etag = if versions.weak_etag {
                        format!("W/\"{tag}\"")
                    } else {
                        format!("\"{tag}\"")
                    };
                    let last_modified = format!("Mon, 0{} Jan 2026 00:00:00 GMT", tag.len() % 9);
                    let if_range = header("if-range:");
                    if let Some(v) = &if_range {
                        seen.lock().expect("lock").push(v.clone());
                    }
                    let current = if_range
                        .as_deref()
                        .is_none_or(|v| v == etag || v == last_modified);
                    let range = header("range:").and_then(|r| {
                        let spec = r.strip_prefix("bytes=")?;
                        let (a, b) = spec.split_once('-')?;
                        let a: usize = a.parse().ok()?;
                        let b: usize = b.parse().unwrap_or(body.len() - 1);
                        Some((a, b.min(body.len() - 1)))
                    });
                    let (status, slice, extra) = match range {
                        Some((a, b)) if current => (
                            "206 Partial Content",
                            &body[a..=b],
                            format!("Content-Range: bytes {a}-{b}/{}\r\n", body.len()),
                        ),
                        _ => ("200 OK", &body[..], String::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\n\
                         Accept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: {last_modified}\r\n\
                         {extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    if socket.write_all(head.as_bytes()).await.is_ok() {
                        let _ = socket.write_all(slice).await;
                    }
                });
            }
        });
        (format!("http://{addr}/file"), if_ranges)
    }

    fn body(seed: u8) -> Vec<u8> {
        (0..(12 * 1024 * 1024u32))
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    fn engine() -> DownloadEngine {
        DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        })
    }

    async fn download(engine: &DownloadEngine, url: &str, out: &Path) -> Result<PathBuf> {
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        engine.download(url, out, tx).await
    }

    /// Between sessions the server replaced the file with one of the same
    /// size. The parts and sidecar from the earlier session must not be
    /// trusted: the result is the new file, not a mix.
    #[tokio::test]
    async fn a_file_replaced_between_sessions_is_downloaded_fresh() {
        let (old, new) = (body(1), body(2));
        let (url, _) = spawn_versioned_server(Versions {
            first: (new.clone(), "v2".into()),
            second: (new.clone(), "v2".into()),
            switch_after: usize::MAX,
            weak_etag: false,
        })
        .await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = tmp.path().join("file.bin");

        // The earlier session: half of every part of the OLD file, and the
        // identity those parts were written under (no validators known).
        let segments = calculate_segments(old.len() as u64, 4, &out);
        for s in &segments {
            let half = (s.size / 2) as usize;
            let start = s.start as usize;
            std::fs::write(&s.path, &old[start..start + half]).expect("part");
        }
        write_sidecar(
            &sidecar_path(&out),
            &ResumeIdentity::new(&url, old.len() as u64, 4),
        )
        .await
        .expect("sidecar");

        let saved = download(&engine(), &url, &out).await.expect("download");

        assert!(
            std::fs::read(&saved).expect("read") == new,
            "the output must be exactly the new file"
        );
    }

    /// The server switches to a new version of the same size after the probe
    /// and the first segment request. Later segments must not take bytes of
    /// the new version: the download fails clearly instead of merging both.
    #[tokio::test]
    async fn a_file_replaced_mid_download_fails_instead_of_mixing() {
        let (url, if_ranges) = spawn_versioned_server(Versions {
            first: (body(1), "v1".into()),
            second: (body(2), "v2".into()),
            switch_after: 2,
            weak_etag: false,
        })
        .await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = tmp.path().join("file.bin");

        let result = download(&engine(), &url, &out).await;

        let err = result.expect_err("a mixed file must never be produced");
        assert!(
            format!("{err:#}").contains("changed"),
            "the reason must be clear: {err:#}"
        );
        assert!(
            if_ranges
                .lock()
                .expect("lock")
                .iter()
                .all(|v| v == "\"v1\""),
            "every segment request validates against the probed version"
        );
    }

    /// A weak `ETag` can't be used for `If-Range` (RFC 9110 §13.1.5); the
    /// `Last-Modified` date is sent instead.
    #[tokio::test]
    async fn a_weak_etag_is_never_sent_as_if_range() {
        let file = body(3);
        let (url, if_ranges) = spawn_versioned_server(Versions {
            first: (file.clone(), "w".into()),
            second: (file.clone(), "w".into()),
            switch_after: usize::MAX,
            weak_etag: true,
        })
        .await;
        let tmp = tempfile::tempdir().expect("tempdir");

        let saved = download(&engine(), &url, &tmp.path().join("file.bin"))
            .await
            .expect("download");

        assert!(std::fs::read(&saved).expect("read") == file);
        let sent = if_ranges.lock().expect("lock").clone();
        assert!(!sent.is_empty(), "If-Range is sent on segment requests");
        assert!(
            sent.iter()
                .all(|v| !v.starts_with("W/") && v.ends_with("GMT")),
            "{sent:?}"
        );
    }
}
