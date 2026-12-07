//! High-performance multi-threaded download engine
#![allow(
    dead_code,
    unused_imports,
    unused_variables,
    unused_mut,
    unused_assignments
)]

use crate::downloader::merger::{cleanup_segments, merging_temp_path};
// progress types already imported above
use crate::downloader::host_slots::{HostSlots, MAX_CONNECTIONS_PER_HOST};
use crate::downloader::progress::{
    DownloadProgress, DownloadStatus, StallDetector, STALL_ABORT_TIMEOUT, STALL_DETECTION_SECONDS,
};
use crate::downloader::resume_guard::{
    read_sidecar, remove_sidecar, sidecar_path, write_sidecar, ResumeIdentity,
};
use crate::downloader::segment::{
    calculate_segments, download_segment, jittered, throttled, SegmentProgress, SegmentTarget,
    Throttled, MAX_THROTTLE_WAIT,
};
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
    // Byte offsets: a line can hold any text (an address, a title).
    for (i, c) in before.char_indices().rev() {
        if c.is_ascii_digit() || c == '.' {
            num_start = i;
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
        // An MP4 is asked for to play anywhere: H.264 video and AAC audio
        // first (Apple's players reject AV1 on Macs without an AV1 decoder),
        // then whatever the site has.
        let mp4 = opts.remux_video.as_deref() == Some("mp4");
        let selector = match (&opts.format_spec, opts.quality) {
            // A caller-supplied selector (the queue path's PageFallback) is
            // the user's already-made choice — it outranks the quality knob.
            (Some(spec), _) => spec.clone(),
            (None, Some(h)) if mp4 => format!(
                "bestvideo[height<={h}][vcodec^=avc1]+bestaudio[acodec^=mp4a]/\
                 bestvideo[height<={h}][vcodec^=avc1]+bestaudio/\
                 bestvideo[height<={h}]+bestaudio/best[height<={h}]/best"
            ),
            (None, Some(h)) => {
                format!("bestvideo[height<={h}]+bestaudio/best[height<={h}]/best")
            }
            // `bestvideo` (no `*`): a site's progressive H.264 (YouTube's
            // 360p) must not outrank its whole DASH ladder.
            (None, None) if mp4 => "bestvideo[vcodec^=avc1]+bestaudio[acodec^=mp4a]/\
                 bestvideo[vcodec^=avc1]+bestaudio/bestvideo*+bestaudio/best"
                .to_string(),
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
    /// `aac` (MP4 output) asks for AAC audio first: Apple's players read it in
    /// an MP4 everywhere.
    pub fn new(page_url: String, format_id: &str, video_only: bool, aac: bool) -> Self {
        let format_spec = match (video_only, aac) {
            (true, true) => {
                format!(
                    "{format_id}+bestaudio[acodec^=mp4a]/{format_id}+bestaudio/{format_id}/best"
                )
            }
            (true, false) => format!("{format_id}+bestaudio/{format_id}/best"),
            (false, _) => format!("{format_id}/best"),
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
    /// Spawn yt-dlp in its own process group and kill that group when the
    /// download stops (see [`YtDlpChild`]). Only the queue sets it: the CLI's
    /// yt-dlp must stay in the terminal's group, where Ctrl+C reaches it.
    ytdlp_process_group: bool,
    /// Directory no download may be written into. `None` means Rustloader's
    /// own data directory; tests substitute a temporary one.
    protected_dir: Option<PathBuf>,
    /// Connections per host, shared by this engine and every copy of it.
    host_slots: Arc<HostSlots>,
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

/// Bytes this user can still write on the volume holding `dir`.
// shortcut: unix only; elsewhere None, so the free-space check is skipped, until Windows runs in CI.
fn available_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // macOS: statfs (its statvfs block counts are only 32-bit), and what
        // Apple says to check before storing data the user asked for, which
        // also counts space the system can purge.
        #[cfg(target_os = "macos")]
        {
            // SAFETY: `path` is NUL-terminated and `stats` is a writable statfs.
            let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statfs(path.as_ptr(), &mut stats) } != 0 || stats.f_blocks == 0 {
                return None;
            }
            let free = stats.f_bavail.saturating_mul(u64::from(stats.f_bsize));
            Some(larger_free(important_usage_capacity(dir), free))
        }
        #[cfg(not(target_os = "macos"))]
        {
            // SAFETY: `path` is NUL-terminated and `stats` is a writable statvfs.
            let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
            // A filesystem reporting no size at all (some FUSE mounts) is unknown, not full.
            if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 || stats.f_blocks == 0 {
                return None;
            }
            #[allow(clippy::unnecessary_cast)] // field widths differ between platforms
            let free = (stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64);
            Some(free)
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// The free space to go by on macOS. The figure for important usage adds
/// purgeable space to the free space, so it can't be the smaller one: when it
/// is (macOS has given almost nothing for a volume with room), it is wrong.
#[cfg(any(target_os = "macos", test))]
fn larger_free(important: Option<u64>, free: u64) -> u64 {
    match important {
        Some(important) if important < free => {
            warn!(
                "macOS reports {important} bytes for important usage where {free} are free; going by the free space"
            );
            free
        }
        Some(important) => important,
        None => free,
    }
}

/// `volumeAvailableCapacityForImportantUsage` for the volume holding `dir`.
#[cfg(target_os = "macos")]
fn important_usage_capacity(dir: &Path) -> Option<u64> {
    use core_foundation::base::{Boolean, CFType, CFTypeRef, TCFType};
    use core_foundation::error::CFErrorRef;
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFStringRef;
    use core_foundation::url::{CFURLRef, CFURL};

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFURLVolumeAvailableCapacityForImportantUsageKey: CFStringRef;
        fn CFURLCopyResourcePropertyForKey(
            url: CFURLRef,
            key: CFStringRef,
            value: *mut CFTypeRef,
            error: *mut CFErrorRef,
        ) -> Boolean;
    }

    let url = CFURL::from_path(dir, true)?;
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: `url` and the key are valid CF objects, `value` is a writable
    // out-pointer, and a null error pointer is allowed.
    let found = unsafe {
        CFURLCopyResourcePropertyForKey(
            url.as_concrete_TypeRef(),
            kCFURLVolumeAvailableCapacityForImportantUsageKey,
            &mut value,
            std::ptr::null_mut(),
        )
    };
    if found == 0 || value.is_null() {
        return None;
    }
    // SAFETY: a CF "Copy" function hands over one owned reference.
    let value = unsafe { CFType::wrap_under_create_rule(value) };
    value
        .downcast::<CFNumber>()?
        .to_i64()
        .and_then(|bytes| u64::try_from(bytes).ok())
}

/// Err when the volume that will hold `output_path` has less than `needed`
/// bytes free (AUD-02). Unknown free space never blocks a download.
/// Concurrent downloads don't reserve space for each other, so this catches
/// one download that can't fit, not several that together won't.
fn ensure_free_space(output_path: &Path, needed: u64) -> Result<()> {
    let dir = match output_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let gb = |bytes: u64| format!("{:.2} GB", bytes as f64 / 1_000_000_000.0);
    match available_space(dir) {
        Some(free) if free < needed => Err(anyhow::anyhow!(
            "Not enough disk space for this download: it needs {} more, and {} is free in {}",
            gb(needed),
            gb(free),
            dir.display()
        )),
        _ => Ok(()),
    }
}

/// Size of `path` on disk, 0 when it doesn't exist.
async fn len_on_disk(path: &Path) -> u64 {
    tokio::fs::metadata(path).await.map_or(0, |m| m.len())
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

/// Retries of a throttled probe, and their waits: short, because a person
/// may be watching the URL being checked.
const PROBE_THROTTLE_RETRIES: usize = 2;
const PROBE_RETRY_BASE: Duration = Duration::from_secs(1);
const PROBE_MAX_WAIT: Duration = Duration::from_secs(10);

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
            ytdlp_process_group: false,
            protected_dir: None,
            host_slots: Arc::new(HostSlots::new(MAX_CONNECTIONS_PER_HOST)),
        }
    }

    /// Configure the yt-dlp options used by the yt-dlp download path
    /// (builder-style). Defaults preserve the engine's historical behaviour.
    pub fn with_ytdlp_options(mut self, options: YtDlpOptions) -> Self {
        self.ytdlp_options = options;
        self
    }

    /// Run each yt-dlp as the leader of its own process group, so stopping
    /// a download also stops the ffmpeg it started (builder-style). For the
    /// queue only; see `ytdlp_process_group`.
    pub fn with_ytdlp_process_group(mut self) -> Self {
        self.ytdlp_process_group = true;
        self
    }

    /// How many segments a segmented download is split into.
    pub fn segments(&self) -> usize {
        self.config.segments
    }

    /// A copy of this engine that splits downloads into `segments` parts; it
    /// shares the HTTP client and every other setting.
    pub fn with_segments(&self, segments: usize) -> Self {
        Self {
            client: self.client.clone(),
            config: DownloadConfig {
                segments,
                ..self.config.clone()
            },
            ytdlp_options: self.ytdlp_options.clone(),
            ytdlp_program: self.ytdlp_program.clone(),
            ytdlp_process_group: self.ytdlp_process_group,
            protected_dir: self.protected_dir.clone(),
            host_slots: Arc::clone(&self.host_slots),
        }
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
            ytdlp_process_group: self.ytdlp_process_group,
            protected_dir: self.protected_dir.clone(),
            host_slots: Arc::clone(&self.host_slots),
        }
    }

    /// Test-only: swap the spawned yt-dlp program for a stub so the yt-dlp
    /// path's process handling can be exercised without a real yt-dlp or
    /// PATH mutation.
    #[cfg(test)]
    pub(crate) fn with_ytdlp_program(mut self, program: &str) -> Self {
        self.ytdlp_program = program.to_string();
        self
    }

    /// Test-only: guard a temporary directory instead of the real data
    /// directory, so tests never write next to the user's database.
    #[cfg(test)]
    pub(crate) fn with_protected_dir(mut self, dir: &Path) -> Self {
        self.protected_dir = Some(dir.to_path_buf());
        self
    }

    /// Test-only: a smaller per-host connection cap.
    #[cfg(test)]
    fn with_host_connection_cap(mut self, per_host: usize) -> Self {
        self.host_slots = Arc::new(HostSlots::new(per_host));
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
            // The temp is recreated from empty, so its current bytes are freed first.
            let have = len_on_disk(&simple_temp_path(output_path)).await;
            ensure_free_space(output_path, file_size.saturating_sub(have))?;
            return self
                .download_simple(url, output_path, &final_path, file_size, progress_tx)
                .await;
        }

        info!("📦 [ENGINE] Using segmented download path (ranges supported and file large enough)");

        // Calculate segments
        let segments = calculate_segments(file_size, self.config.segments, output_path);
        progress.total_segments = segments.len();

        // PERF-2: every segment writes at its own offset of one download file
        // (`<output>.merging`), which is renamed into place when complete, so
        // nothing is copied afterwards. Its sidecar records how much of each
        // segment is in it. Both are trusted only together, and only for this
        // exact download (URL, size, segment plan, validators): anything else
        // starts over instead of resuming onto foreign bytes (F-DL-003).
        let download_file = merging_temp_path(output_path);
        let resume_sidecar = sidecar_path(output_path);
        let identity = ResumeIdentity::new(url, file_size, self.config.segments)
            .with_validators(probe.etag.clone(), probe.last_modified.clone());
        let resumed: Option<Vec<u64>> = match self.config.enable_resume {
            true => match read_sidecar(&resume_sidecar).await {
                Some(saved)
                    if saved.same_download(&identity)
                        && saved.written().len() == segments.len()
                        // A count past its segment's end was never written
                        // by this code: the record is damaged.
                        && saved.written().iter().zip(&segments).all(|(&w, s)| w <= s.size)
                        && len_on_disk(&download_file).await == file_size =>
                {
                    Some(saved.written().to_vec())
                }
                _ => None,
            },
            false => None,
        };

        // Room for what is still to come. Checked before anything is written,
        // so a refused download changes nothing on disk.
        let already: u64 = resumed.iter().flatten().sum();
        ensure_free_space(output_path, file_size.saturating_sub(already))?;

        // Parts in the old layout (one file per segment) can't be resumed into
        // the download file.
        let old_parts: Vec<PathBuf> = segments.iter().map(|s| s.path.clone()).collect();
        if let Err(e) = cleanup_segments(&old_parts).await {
            warn!("Failed to remove old segment parts: {}", e);
        }
        if resumed.is_none() {
            // An old sidecar beside a fresh full-length file would read as
            // progress if the download stopped right here.
            remove_sidecar(&resume_sidecar).await;
            // Sparse where the filesystem allows; the length is part of what a
            // resume checks.
            let file = File::create(&download_file).await?;
            file.set_len(file_size).await?;
        }
        let written: Arc<Vec<Arc<std::sync::atomic::AtomicU64>>> = Arc::new(
            match &resumed {
                Some(bytes) => bytes.clone(),
                None => vec![0; segments.len()],
            }
            .into_iter()
            .map(|b| Arc::new(std::sync::atomic::AtomicU64::new(b)))
            .collect(),
        );
        let snapshot = |written: &[Arc<std::sync::atomic::AtomicU64>]| -> Vec<u64> {
            written
                .iter()
                .map(|w| w.load(std::sync::atomic::Ordering::SeqCst))
                .collect()
        };
        if self.config.enable_resume {
            if let Err(e) = write_sidecar(
                &resume_sidecar,
                &identity.clone().with_written(snapshot(&written)),
            )
            .await
            {
                warn!("Failed to write resume sidecar: {}", e);
            }
        } else {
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
        let host_slots = Arc::clone(&self.host_slots);
        // Segments holding a connection; while none does, every segment is
        // waiting for one (the host's cap), which is not a stall.
        let connected = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        // Download all segments in parallel
        let segments_for_tasks = segments.clone();
        let download_tasks = stream::iter(segments_for_tasks.into_iter().enumerate())
            .map(|(i, segment)| {
                let client = client.clone();
                let segment_progress_tx = segment_progress_tx.clone();
                let segment_progress = Arc::clone(&segment_progress_clone);
                let if_range = if_range.clone();
                let host_slots = Arc::clone(&host_slots);
                let connected = Arc::clone(&connected);
                let target = SegmentTarget {
                    file: download_file.clone(),
                    written: Arc::clone(&written[i]),
                    total: file_size,
                };

                async move {
                    // Add delay between segment requests to avoid server throttling
                    if i > 0 {
                        sleep(request_delay).await;
                        debug!("✅ [ENGINE] Sleep before starting segment {} completed", i);
                    }

                    let _slot = host_slots.acquire(url).await;
                    connected.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    // Download segment
                    let result = download_segment(
                        &client,
                        url,
                        &segment,
                        &target,
                        segment_progress_tx,
                        retry_attempts,
                        retry_delay,
                        if_range.as_deref(),
                    )
                    .await;
                    connected.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);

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
        let stall_connected = Arc::clone(&connected);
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
                if stall_connected.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                    // Waiting for a connection to the host; measure from when one opens.
                    detector = StallDetector::new();
                    continue;
                }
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

        // Wait for all segments to complete, saving their progress once a
        // second so a resume re-fetches at most about a second of data. Saved
        // here rather than in a task of its own, so no save can land after
        // the sidecar is removed.
        tokio::pin!(download_tasks);
        let save_progress = || {
            let (sidecar, file) = (resume_sidecar.clone(), download_file.clone());
            // Counted before the flush below, so the flush covers every byte
            // the saved counts claim: after a power loss the sidecar may be
            // older than the file, never ahead of it.
            let saved = identity.clone().with_written(snapshot(&written));
            let enabled = self.config.enable_resume;
            async move {
                if !enabled {
                    return;
                }
                let flushed = async {
                    let file = tokio::fs::OpenOptions::new()
                        .write(true)
                        .open(&file)
                        .await?;
                    file.sync_data().await
                }
                .await;
                if let Err(e) = flushed {
                    warn!(
                        "Failed to flush the download file; progress not saved: {}",
                        e
                    );
                    return;
                }
                if let Err(e) = write_sidecar(&sidecar, &saved).await {
                    warn!("Failed to save resume progress: {}", e);
                }
            }
        };
        let mut save_tick = tokio::time::interval(Duration::from_secs(1));
        // After a slow save, wait a full second instead of catching up.
        save_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        save_tick.tick().await; // the first tick is immediate
                                // A save in progress runs alongside the segments (its flush can take
                                // a while) and is always finished before the next one or the end.
        let mut saving = None;

        loop {
            let next = tokio::select! {
                next = download_tasks.next() => next,
                _ = save_tick.tick(), if saving.is_none() => {
                    saving = Some(Box::pin(save_progress()));
                    continue;
                }
                _ = async {
                    match saving.as_mut() {
                        Some(save) => save.await,
                        None => std::future::pending().await,
                    }
                }, if saving.is_some() => {
                    saving = None;
                    continue;
                }
            };
            match next {
                None => break,
                Some((segment_id, Ok(()))) => {
                    completed_segments += 1;
                    debug!("Segment {} completed", segment_id);
                }
                Some((segment_id, Err(e))) => {
                    error!("Segment {} failed: {}", segment_id, e);
                    download_error = Some(e);
                    break;
                }
            }
        }

        // Abort the progress + stall-watchdog tasks
        segment_progress_task.abort();
        stall_watchdog.abort();
        if let Some(save) = saving.take() {
            save.await;
        }

        // Check if download failed
        if let Some(error) = download_error {
            save_progress().await;
            let mut failed_progress = progress.clone();
            failed_progress.failed(error.to_string());

            if let Err(e) = progress_tx.send(failed_progress).await {
                warn!("Failed to send failed progress: {}", e);
            }

            return Err(error);
        }
        progress.update_segment(completed_segments);

        // Every byte is in place: publish with a rename, so the real name never
        // holds a partial file (B-DL-005). On failure the download file and
        // its sidecar stay for a resume.
        if let Err(e) = tokio::fs::rename(&download_file, output_path).await {
            error!("Failed to publish the downloaded file: {}", e);
            save_progress().await;
            let mut failed_progress = progress.clone();
            failed_progress.failed(e.to_string());

            if let Err(e) = progress_tx.send(failed_progress).await {
                warn!("Failed to send failed progress: {}", e);
            }

            return Err(e.into());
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
        // That kills yt-dlp only; for the queue, `YtDlpChild` also kills the
        // ffmpeg it started.
        cmd.kill_on_drop(true);
        #[cfg(unix)]
        if self.ytdlp_process_group {
            cmd.process_group(0);
        }
        // Combine stderr and stdout to capture all output
        cmd.stderr(Stdio::piped());
        cmd.stdout(Stdio::piped());

        // The queue's yt-dlp puts its own group on the list that the app's
        // end goes through, before it is executed (`GroupPlace`).
        #[cfg(unix)]
        let mut place = None;
        #[cfg(unix)]
        if self.ytdlp_process_group {
            let Some(taken) = GroupPlace::take() else {
                // Not started, rather than started where the app's end
                // would not find it.
                return Err(anyhow::anyhow!(
                    "could not start yt-dlp: no place left on the list of running downloads"
                ));
            };
            unsafe { cmd.pre_exec(taken.in_child()) };
            place = Some(taken);
        }
        debug!("🚀 [YT-DLP] About to spawn yt-dlp command...");
        let spawned = cmd.spawn();
        #[cfg(unix)]
        if spawned.is_err() && place.is_some() && app_is_ending() {
            // The forked yt-dlp found the app ending and went no further.
            // Not an error: the queue would write one into its history as
            // this download's end, and the download only never began.
            drop(place);
            info!("⏹️ [YT-DLP] The app is ending: yt-dlp is not started");
            return std::future::pending().await;
        }
        // An error leaves `place` to its drop, which stops a yt-dlp that
        // runs all the same.
        let spawned = spawned.map_err(|e| anyhow::anyhow!("could not start yt-dlp: {e}"))?;
        let mut child = YtDlpChild {
            child: spawned,
            group: self.ytdlp_process_group,
            #[cfg(unix)]
            place: place.map(|mut place| {
                place.adopted = true;
                place
            }),
        };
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
        #[cfg(unix)]
        if child.group
            && app_is_ending()
            && !matches!(&wait_result, Ok(Ok(status)) if status.success())
        {
            // The app's end has stopped this yt-dlp, and goes on for some
            // milliseconds. Not a failed download: the queue would write
            // that into its history, and the download would come back as
            // failed, not as paused (I-6). Its group stays on the list.
            info!("⏹️ [YT-DLP] The app is ending: its end has stopped yt-dlp");
            return std::future::pending().await;
        }
        // Reaped: its pid may now belong to another process.
        #[cfg(unix)]
        if let Ok(Ok(_)) = &wait_result {
            child.place = None;
        }

        let status = match wait_result {
            Ok(Ok(status)) => status,
            Ok(Err(e)) => return Err(anyhow::anyhow!("Failed to wait for yt-dlp process: {}", e)),
            Err(_) => {
                child.kill_group();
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
        probed_size: u64,
        progress_tx: mpsc::Sender<DownloadProgress>,
    ) -> Result<PathBuf> {
        debug!("Using simple download for URL: {}", url);
        let _slot = self.host_slots.acquire(url).await;

        // Send request. The connect is bounded by `CONNECT_TIMEOUT`; the wait
        // for response headers is bounded here so a peer that accepts the
        // connection but never answers can't hang the download forever (I-1's
        // bound-the-wait rule; there is no total request timeout any more).
        let mut attempt = 0;
        let response = loop {
            let response = timeout(STALL_ABORT_TIMEOUT, self.client.get(url).send())
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "no response headers within {}s; aborting",
                        STALL_ABORT_TIMEOUT.as_secs()
                    )
                })??;
            // A throttled request is retried as the server asks (AUD-03).
            let Some(throttled) = throttled(&response) else {
                break response;
            };
            let wait = (attempt < self.config.retry_attempts)
                .then(|| throttled.wait(attempt, self.config.retry_delay, MAX_THROTTLE_WAIT))
                .flatten();
            let Some(wait) = wait else {
                return Err(throttled.into());
            };
            attempt += 1;
            warn!("{throttled}; retrying in {wait:?}");
            sleep(jittered(wait)).await;
        };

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

                    // Nobody listening doesn't make the file complete: keep
                    // downloading, as the segmented path does.
                    if let Err(e) = progress_tx.send(progress.clone()).await {
                        warn!("Failed to send progress update: {}", e);
                    }

                    last_update_time = now;
                    last_downloaded = downloaded;
                }
            }

            // A reply without a length ends when the connection closes, cut
            // short or not. Where the probe learned the size, it is checked.
            if total_size == 0 && probed_size > 0 && downloaded != probed_size {
                anyhow::bail!("the download ended at {downloaded} of {probed_size} bytes");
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
        let mut attempt = 0;
        loop {
            let error = match self.probe_once(url).await {
                Ok(probe) => return Ok(probe),
                Err(error) => error,
            };
            // A throttled probe would otherwise send a direct file to yt-dlp.
            let wait = match error.downcast_ref::<Throttled>() {
                Some(throttled) if attempt < PROBE_THROTTLE_RETRIES => {
                    throttled.wait(attempt, PROBE_RETRY_BASE, PROBE_MAX_WAIT)
                }
                _ => None,
            };
            let Some(wait) = wait else {
                return Err(error);
            };
            attempt += 1;
            warn!("Probe: {error}; retrying in {wait:?}");
            sleep(jittered(wait)).await;
        }
    }

    async fn probe_once(&self, url: &str) -> Result<ProbeResult> {
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.client.get(url).header("Range", "bytes=0-0").send(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("probe request timeout (10s)"))?
        .map_err(|e| anyhow::anyhow!("probe request failed: {}", e))?;

        if let Some(throttled) = throttled(&response) {
            return Err(throttled.into());
        }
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
        let date = header_string(reqwest::header::DATE);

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
                date,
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
                date,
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
    /// `ETag`, `Last-Modified` and `Date` of the probed response.
    etag: Option<String>,
    last_modified: Option<String>,
    date: Option<String>,
}

impl ProbeResult {
    /// The validator for `If-Range` (RFC 9110 sections 13.1.5 and 8.8.2.2):
    /// a strong `ETag`, which is a quoted string, otherwise the
    /// `Last-Modified` date. Not a date the server made for this very reply
    /// (within a second of its `Date`): the next reply carries another one,
    /// and every segment would read as a changed file. A date well ahead of
    /// `Date` is a clock that disagrees, and still names a version.
    fn if_range(&self) -> Option<&str> {
        let made_for_this_reply = |modified: &str| {
            let time = |text: &str| chrono::DateTime::parse_from_rfc2822(text).ok();
            match (time(modified), self.date.as_deref().and_then(time)) {
                (Some(modified), Some(sent)) => {
                    let age = (sent - modified).num_seconds();
                    (-1..1).contains(&age)
                }
                _ => false,
            }
        };
        self.etag
            .as_deref()
            .filter(|tag| tag.starts_with('"'))
            .or(self
                .last_modified
                .as_deref()
                .filter(|modified| !made_for_this_reply(modified)))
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

/// How long stopping a yt-dlp process group waits for it to exit after
/// `SIGKILL` (I-1). A killed process is gone within milliseconds.
#[cfg(unix)]
const YTDLP_GROUP_EXIT_WAIT: Duration = Duration::from_secs(2);

/// What the app shares with the yt-dlp of each queue download, for
/// [`stop_downloads_at_exit`]: a mark that the app is ending (the first
/// `i32`), and then the list of those downloads' process groups, one place
/// each. It is memory mapped once and shared, so that the app and a yt-dlp it
/// has forked see what the other writes there; a `static` is copied by the
/// fork. Lock-free: a signal handler and a forked yt-dlp read and write it.
#[cfg(unix)]
static GROUPS: std::sync::atomic::AtomicPtr<std::sync::atomic::AtomicI32> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// The places on the list: what 4096 bytes hold after the mark. A download
/// that finds none free is not started (`GroupPlace::take`).
#[cfg(unix)]
const GROUP_PLACES: usize = 1023;

/// How far a forked yt-dlp looks for descriptors that are not its own
/// (`GroupPlace::in_child`): the most the app asks macOS for
/// (`torrent::engine`'s `open_file_budget`).
#[cfg(target_os = "macos")]
const DESCRIPTORS: libc::c_int = 10_240;

/// In a place: a download has taken it, and its yt-dlp has not written its
/// group there yet. No group has this id: 1 is the system's first process.
#[cfg(unix)]
const TAKEN: libc::pid_t = 1;

/// In the mark: an end has been through the list and has left nobody on it.
/// Any other value but 0: an end has begun.
#[cfg(unix)]
const ENDED: i32 = 2;

/// For how long the app's end goes through its list again at most
/// (`stop_groups`): until the clock's seconds have moved on by this many,
/// so for one to two seconds.
#[cfg(unix)]
const GROUP_SECONDS: libc::time_t = 2;

/// Whether an end that began at `begun` gives up at `now`, both by the
/// clock's seconds: after `GROUP_SECONDS`, and when the clock was set back
/// meanwhile.
#[cfg(unix)]
fn end_gives_up(begun: libc::time_t, now: libc::time_t) -> bool {
    !(0..GROUP_SECONDS).contains(&(now - begun))
}

/// The app's pid, by which a signal handler tells the app from a yt-dlp
/// that is forked and not yet executed.
#[cfg(unix)]
static APP_PID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The mark and the list, if they are mapped. An atomic load and nothing
/// else: a signal handler and a forked yt-dlp call it.
#[cfg(unix)]
fn mapped_groups() -> Option<&'static [std::sync::atomic::AtomicI32]> {
    let groups = GROUPS.load(std::sync::atomic::Ordering::SeqCst);
    // Mapped once, zeroed by the system, never unmapped.
    (!groups.is_null()).then(|| unsafe { std::slice::from_raw_parts(groups, 1 + GROUP_PLACES) })
}

/// The mark and the list, mapped on first use. `None` if the system has no
/// memory for them.
#[cfg(unix)]
fn groups() -> Option<&'static [std::sync::atomic::AtomicI32]> {
    use std::sync::atomic::Ordering::SeqCst;
    if GROUPS.load(SeqCst).is_null() {
        let len = (1 + GROUP_PLACES) * std::mem::size_of::<std::sync::atomic::AtomicI32>();
        let mapped = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return None;
        }
        // Two threads may come here at once: the first one's mapping stays.
        let first = GROUPS.compare_exchange(std::ptr::null_mut(), mapped.cast(), SeqCst, SeqCst);
        if first.is_err() {
            unsafe { libc::munmap(mapped, len) };
        }
    }
    mapped_groups()
}

/// Whether an end of the app has begun.
#[cfg(unix)]
fn app_is_ending() -> bool {
    mapped_groups().is_some_and(|groups| groups[0].load(std::sync::atomic::Ordering::SeqCst) != 0)
}

/// A queue download's place on the list, from before its yt-dlp is started
/// until that yt-dlp is gone.
///
/// The app learns a yt-dlp's pid, which is its group's id, when `spawn()`
/// returns, and may end before that. So the yt-dlp writes its group into its
/// place by itself, forked and not yet executed (`in_child`), and then looks
/// at the mark; an end sets the mark and then goes through the list
/// (`stop_groups`). Of the two, whichever comes second sees the first: the
/// end stops that yt-dlp, or that yt-dlp goes no further. Neither waits for
/// the other, so it does not matter how long a yt-dlp takes to start.
#[cfg(unix)]
struct GroupPlace {
    place: &'static std::sync::atomic::AtomicI32,
    ending: &'static std::sync::atomic::AtomicI32,
    /// Whether tokio has the yt-dlp of this place as its child. Until it
    /// has, nobody but this place stops that yt-dlp or waits for it.
    adopted: bool,
}

#[cfg(unix)]
impl GroupPlace {
    /// `None` when every place is taken, or the list could not be mapped.
    fn take() -> Option<Self> {
        use std::sync::atomic::Ordering::SeqCst;
        let (ending, places) = groups()?.split_first()?;
        let place = places
            .iter()
            .find(|place| place.compare_exchange(0, TAKEN, SeqCst, SeqCst).is_ok())?;
        Some(Self {
            place,
            ending,
            adopted: false,
        })
    }

    /// What the yt-dlp of this place runs once it is forked, before it is
    /// executed: it makes itself the leader of its own group, so that its
    /// pid is the group's id, writes that into its place, and looks at the
    /// mark. On macOS it first marks the descriptors from 3 up to
    /// `DESCRIPTORS` close-on-exec. Only async-signal-safe calls.
    fn in_child(&self) -> impl FnMut() -> std::io::Result<()> + Send + Sync + 'static {
        use std::sync::atomic::Ordering::SeqCst;
        let (place, ending) = (self.place, self.ending);
        #[cfg(test)]
        let nth = (std::ptr::from_ref(place) as usize - std::ptr::from_ref(ending) as usize)
            / std::mem::size_of_val(place)
            - 1;
        move || {
            // On macOS std makes a pipe and marks its ends close-on-exec in
            // a call after that. Forked in between, this yt-dlp has such a
            // pipe of another start, and that `spawn()` waits for its last
            // write end to be closed: for as long as this yt-dlp runs.
            #[cfg(target_os = "macos")]
            for fd in 3..DESCRIPTORS {
                // The tests tell by this one what an end has left.
                #[cfg(test)]
                {
                    if fd == tests::ALIVE_LOCK.load(SeqCst) {
                        continue;
                    }
                }
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
            // std does this as well (`process_group(0)`), and nothing says
            // that it has by now. The list must hold no group that does not
            // exist yet: an end would stop nothing by that id.
            if unsafe { libc::setpgid(0, 0) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(test)]
            tests::in_child(1, nth);
            place.store(unsafe { libc::getpid() }, SeqCst);
            #[cfg(test)]
            tests::in_child(2, nth);
            if ending.load(SeqCst) != 0 {
                // The end may have been through the list already.
                place.store(TAKEN, SeqCst);
                return Err(std::io::Error::from_raw_os_error(libc::ECANCELED));
            }
            #[cfg(test)]
            tests::in_child(3, nth);
            Ok(())
        }
    }
}

#[cfg(unix)]
impl Drop for GroupPlace {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        let pid = self.place.load(SeqCst);
        let mut gone = true;
        if !self.adopted && pid > TAKEN {
            // `spawn()` gave no child, and a yt-dlp may run all the same:
            // tokio starts it and then sets up its pipes, and that can
            // fail. Only a child of this process that nobody has waited for
            // is stopped. std has waited for one that could not be
            // executed, and its pid may be another process's by now.
            let mut status = 0;
            if unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } == 0 {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                // A killed process is gone within milliseconds. One that is
                // not is not waited for (I-1).
                let deadline = std::time::Instant::now() + YTDLP_GROUP_EXIT_WAIT;
                while unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } == 0 {
                    if std::time::Instant::now() >= deadline {
                        gone = false;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        // A group stays on the list of an app that is ending. The end goes
        // through the list more than once, and a download whose yt-dlp it
        // has stopped comes here in between. And one whose yt-dlp could not
        // be stopped here stays for the app's end.
        if pid <= TAKEN || (gone && self.ending.load(SeqCst) == 0) {
            self.place.store(0, SeqCst);
        }
    }
}

/// Mark the app as ending, then `SIGKILL` every group on the list, until
/// none has a process left, and mark that (`ENDED`). In that order, for a
/// yt-dlp that is writing itself onto the list meanwhile (`GroupPlace`).
/// Besides atomic loads and stores, only calls that macOS lists as safe in
/// a signal handler (sigaction(2)): `kill` and `time`. `killpg` is not on
/// that list, and no call that pauses for less than a second is.
#[cfg(unix)]
fn stop_groups() {
    use std::sync::atomic::Ordering::SeqCst;
    let Some((ending, places)) = mapped_groups().and_then(<[_]>::split_first) else {
        return;
    };
    // No second time for an end that left nobody. A signal can come long
    // after it, while the exit hangs somewhere else, and an id on the list
    // may be another group's by then.
    if ending.load(SeqCst) == ENDED {
        return;
    }
    ending.store(1, SeqCst);
    #[cfg(test)]
    tests::in_end();
    // Once is not enough on macOS. Its kernel notes a group's processes and
    // then signals each one it can still get hold of: a process that one of
    // them is forking just then is passed over, and lives on (ffmpeg, with
    // its yt-dlp gone). So again, with no pause in between, until no group
    // has a process left to stop: a process that is forking is not gone
    // before what it forks is in its group. And for `GROUP_SECONDS` at most:
    // an end does not wait for a process that cannot die. Once on Linux,
    // whose fork makes a signal for a group that comes meanwhile reach the
    // new process as well.
    let begun = unsafe { libc::time(std::ptr::null_mut()) };
    #[cfg(test)]
    let mut first = true;
    loop {
        let mut found = false;
        for place in places {
            let pgid = place.load(SeqCst);
            if pgid > TAKEN && unsafe { libc::kill(-pgid, libc::SIGKILL) } == 0 {
                found = true;
            }
        }
        if !found || cfg!(target_os = "linux") {
            ending.store(ENDED, SeqCst);
            break;
        }
        if end_gives_up(begun, unsafe { libc::time(std::ptr::null_mut()) }) {
            break;
        }
        #[cfg(test)]
        if std::mem::take(&mut first) {
            tests::after_first_pass();
        }
    }
}

/// SIGTERM, SIGINT or SIGHUP: stop the groups and end the process as the
/// signal asked, at once. Only async-signal-safe calls.
#[cfg(unix)]
extern "C" fn end_on_signal(signal: libc::c_int) {
    // A yt-dlp that is forked and not yet executed still has this handler,
    // and the app's list. A signal that comes to it is for it alone.
    if unsafe { libc::getpid() } == APP_PID.load(std::sync::atomic::Ordering::SeqCst) {
        stop_groups();
    }
    unsafe { libc::_exit(128 + signal) }
}

/// A normal exit of the app. A copy of it that something has forked has
/// this handler too, and the app's list: its exit is not the app's.
#[cfg(unix)]
extern "C" fn end_at_exit() {
    if unsafe { libc::getpid() } == APP_PID.load(std::sync::atomic::Ordering::SeqCst) {
        stop_groups();
    }
}

/// Stop the queue's yt-dlp process groups when this process ends: on a
/// normal exit (Quit, the window closing) and on SIGTERM, SIGINT and SIGHUP.
/// They lead their own groups, so nothing else would stop them, and they
/// would keep downloading with no app to show it. That holds for a yt-dlp at
/// any point of its start, however long the start takes, and once an end has
/// begun none is started (`GroupPlace`). An end that runs neither the exit
/// handlers nor these three signal handlers still leaves them: a crash, a
/// forced quit (SIGKILL), any other signal that ends the process.
pub fn stop_downloads_at_exit() {
    #[cfg(unix)]
    unsafe {
        // Mapped before a handler can run: an end that found no list would
        // set no mark for a yt-dlp that is being started just then.
        let _ = groups();
        APP_PID.store(libc::getpid(), std::sync::atomic::Ordering::SeqCst);
        libc::atexit(end_at_exit);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(signal, end_on_signal as *const () as libc::sighandler_t);
        }
    }
}

/// yt-dlp's `Child`. When yt-dlp leads its own process group (the queue's
/// downloads), dropping this — Cancel, Remove and Pause abort the task that
/// awaits it — kills the whole group, so an ffmpeg yt-dlp started for a
/// merge, fixup or remux stops writing into the task folder too.
struct YtDlpChild {
    child: tokio::process::Child,
    group: bool,
    /// The group's place on the list of [`stop_downloads_at_exit`], until
    /// yt-dlp is reaped: its pid may be another process's after that.
    #[cfg(unix)]
    place: Option<GroupPlace>,
}

impl YtDlpChild {
    /// `SIGKILL` the group, then wait, bounded, until it has no member left.
    /// Only while yt-dlp is unreaped (`id()` is `Some`): until then its pid
    /// is the group's id and cannot have been reused.
    ///
    /// Whoever drops the download learns from that drop that the group is
    /// gone (`QueueManager::wait_stopped`), so the wait happens here. It
    /// must not hold up the runtime's other tasks meanwhile (R-2).
    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let (true, Some(pid)) = (self.group, self.child.id()) {
            let pgid = pid as libc::pid_t;
            unsafe { libc::killpg(pgid, libc::SIGKILL) };
            let child = &mut self.child;
            let mut wait_for_exit = move || {
                let deadline = std::time::Instant::now() + YTDLP_GROUP_EXIT_WAIT;
                loop {
                    // Reap yt-dlp: its zombie would keep the group alive.
                    let _ = child.try_wait();
                    // Signal 0 only asks whether the group still has a member.
                    if unsafe { libc::killpg(pgid, 0) } != 0
                        || std::time::Instant::now() >= deadline
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            // A drop runs on one of the runtime's threads. `block_in_place`
            // moves that thread's other tasks to another one first; it
            // panics on a current-thread runtime (tests), which has no
            // other thread, and simply runs the closure outside a runtime.
            let multi_thread = tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
                runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
            });
            if multi_thread {
                tokio::task::block_in_place(wait_for_exit);
            } else {
                wait_for_exit();
            }
            self.place = None;
        }
        // shortcut: on Windows a Job Object would do this; until then an
        // ffmpeg outlives Cancel there (not verified anyway, BLK-4).
    }
}

impl Drop for YtDlpChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

impl std::ops::Deref for YtDlpChild {
    type Target = tokio::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl std::ops::DerefMut for YtDlpChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

/// Remove a converted file that an earlier run of yt-dlp was stopped while
/// writing. yt-dlp's ffmpeg writes a conversion (`-x --audio-format`,
/// `--remux-video`) straight to its final name, and the next run takes a file
/// of that name as finished and exits 0. A cut one still has its source beside
/// it, because yt-dlp deletes the source only after the conversion succeeded;
/// with the cut file gone, the next run converts the source again.
///
/// For a folder that holds this download's files only (the queue's staging
/// folder): elsewhere the two files may be unrelated ones of the user's.
pub(crate) async fn remove_cut_conversion(output_path: &Path, output_format: &OutputFormat) {
    let Some(target_ext) = output_format.remux_ext().or(output_format.audio_ext()) else {
        return;
    };
    if let Some(source) = find_ytdlp_output(output_path, Some(target_ext)).await {
        let cut = source.with_extension(target_ext);
        if tokio::fs::remove_file(&cut).await.is_ok() {
            warn!("Removed {:?}: a conversion that was stopped part-way", cut);
        }
    }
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

    /// A line with a `%` after text that is not ASCII (an address yt-dlp
    /// echoes, say) is not progress, and must not stop the app.
    #[test]
    fn a_percent_sign_after_non_ascii_text_is_not_progress() {
        for line in [
            "[generic] Extracting URL: https://example.com/مقاطع-فيديو/clip%20one.mp4",
            "ERROR: [generic] 1.5 فيديو% غير متاح",
            "[download] 12.5é%",
        ] {
            assert_eq!(parse_yt_dlp_progress(line), None, "{line}");
        }
        let (pct, _, _) = parse_yt_dlp_progress("[download] عنوان  42.5% of 10.00MiB").unwrap();
        assert!((pct - 42.5).abs() < 0.01);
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

    /// An MP4 is asked for to play on any Mac: H.264 and AAC first, then
    /// the old choice.
    #[test]
    fn mp4_output_asks_for_h264_and_aac_first() {
        let mp4 = YtDlpOptions {
            remux_video: Some("mp4".to_string()),
            quality: Some(480),
            ..Default::default()
        };
        let args = build_ytdlp_args(&mp4, "u", "o", false);
        assert_eq!(
            args[1],
            "bestvideo[height<=480][vcodec^=avc1]+bestaudio[acodec^=mp4a]/\
             bestvideo[height<=480][vcodec^=avc1]+bestaudio/\
             bestvideo[height<=480]+bestaudio/best[height<=480]/best"
        );
        let any = YtDlpOptions {
            remux_video: Some("mp4".to_string()),
            ..Default::default()
        };
        assert_eq!(
            build_ytdlp_args(&any, "u", "o", false)[1],
            "bestvideo[vcodec^=avc1]+bestaudio[acodec^=mp4a]/\
             bestvideo[vcodec^=avc1]+bestaudio/bestvideo*+bestaudio/best"
        );
        // Other containers are unchanged.
        let mkv = YtDlpOptions {
            remux_video: Some("mkv".to_string()),
            ..Default::default()
        };
        assert_eq!(
            build_ytdlp_args(&mkv, "u", "o", false)[1],
            "bestvideo*+bestaudio/best"
        );
        // The queue's fallback asks for AAC first for an MP4.
        let f = PageFallback::new("https://example.com/watch".to_string(), "137", true, true);
        assert_eq!(
            f.format_spec.as_deref(),
            Some("137+bestaudio[acodec^=mp4a]/137+bestaudio/137/best")
        );
    }

    #[test]
    fn test_page_fallback_new_video_only_merges_audio() {
        let f = PageFallback::new("https://example.com/watch".to_string(), "137", true, false);
        assert_eq!(f.page_url, "https://example.com/watch");
        assert_eq!(f.format_spec.as_deref(), Some("137+bestaudio/137/best"));
    }

    #[test]
    fn test_page_fallback_new_complete_format_selects_by_id() {
        let f = PageFallback::new("https://example.com/watch".to_string(), "18", false, false);
        assert_eq!(f.format_spec.as_deref(), Some("18/best"));
    }

    #[test]
    fn test_ytdlp_fallback_target_prefers_page_url() {
        // Queue path: the direct URL is dead to yt-dlp; the page URL + chosen
        // format spec must be what the fallback runs with (B-DL-008).
        let fallback = PageFallback::new("https://page.example/v".to_string(), "137", true, false);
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

    /// AUD-02: a file that can't fit is refused before anything is written.
    #[test]
    fn the_free_space_check_refuses_only_what_cannot_fit() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = tmp.path().join("x.bin");
        ensure_free_space(&out, 0).expect("nothing needed always fits");
        if cfg!(unix) {
            let err = ensure_free_space(&out, u64::MAX).expect_err("no disk is that big");
            assert!(err.to_string().contains("Not enough disk space"), "{err}");
        }
    }

    /// A figure for important usage below the free space is not believed: a
    /// download was refused for "0.00 GB free" on a volume with room.
    #[test]
    fn a_smaller_important_usage_figure_loses_to_the_free_space() {
        assert_eq!(larger_free(Some(0), 10), 10);
        assert_eq!(larger_free(Some(20), 10), 20);
        assert_eq!(larger_free(None, 10), 10);
    }

    /// Answers every request as a ranged server for a file of `total` bytes,
    /// sending only its first byte. Counts requests.
    #[cfg(unix)]
    async fn spawn_sized_file_server(total: u64) -> (String, Arc<AtomicU64>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base_url = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&requests);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/{total}\r\n\
                     Content-Length: 1\r\nContent-Type: application/octet-stream\r\n\
                     Accept-Ranges: bytes\r\nConnection: close\r\n\r\nx"
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        (base_url, requests)
    }

    /// Downloads `total` advertised bytes into an empty folder; expects the
    /// free-space refusal after the probe alone, with nothing written.
    #[cfg(unix)]
    async fn assert_refused_before_writing(total: u64) {
        let (base_url, requests) = spawn_sized_file_server(total).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let err = DownloadEngine::default()
            .download(
                &format!("{base_url}/big.bin"),
                &tmp.path().join("big.bin"),
                tx,
            )
            .await
            .expect_err("does not fit");

        assert!(err.to_string().contains("Not enough disk space"), "{err:#}");
        assert_eq!(
            requests.load(Ordering::SeqCst),
            1,
            "only the probe was sent"
        );
        let left: Vec<_> = std::fs::read_dir(tmp.path()).expect("read_dir").collect();
        assert!(left.is_empty(), "nothing may be written: {left:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_download_too_big_for_the_disk_fails_before_writing_anything() {
        assert_refused_before_writing(1 << 50).await;
    }

    /// Only that macOS answers with a number: it can be wrong, even 0, on a
    /// volume with room (`larger_free`).
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_reports_capacity_for_important_usage() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert!(important_usage_capacity(tmp.path()).is_some());
    }

    fn write_stub_part(path: &Path, data: &[u8]) {
        std::fs::write(path, data).expect("write stub part file");
    }

    /// What an earlier session leaves: the full-length download file holding
    /// `bytes`, and a sidecar for `identity` saying each segment of this
    /// session's 4-segment plan is half written. Only the check under test
    /// may refuse it.
    pub(super) async fn leave_earlier_session(
        output: &Path,
        bytes: &[u8],
        identity: ResumeIdentity,
    ) {
        let segments = calculate_segments(bytes.len() as u64, 4, output);
        std::fs::write(merging_temp_path(output), bytes).expect("download file");
        let written = segments.iter().map(|s| s.size / 2).collect();
        write_sidecar(&sidecar_path(output), &identity.with_written(written))
            .await
            .expect("write sidecar");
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
        // before being interrupted (pause or app-close): the download file
        // holds each segment's first half, and the sidecar says so.
        let segments = calculate_segments(body.len() as u64, 4, &output_path);
        let mut on_disk = vec![0u8; body.len()];
        let mut written = Vec::new();
        for seg in &segments {
            let (start, half) = (seg.start as usize, (seg.size / 2) as usize);
            on_disk[start..start + half].copy_from_slice(&body[start..start + half]);
            written.push(half as u64);
        }
        std::fs::write(merging_temp_path(&output_path), &on_disk).expect("download file");
        let identity = ResumeIdentity::new(&base_url, body.len() as u64, 4).with_written(written);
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
        let body: Vec<u8> = (0..(12 * 1024 * 1024) as u32)
            .map(|i| (i % 256) as u8)
            .collect();
        let (base_url, served, _server) = spawn_ranged_media_server(body.clone()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let output_path = tmp.path().join("out.mp4");

        // A PRIOR session configured for 8 segments (same url/file_size);
        // its progress must not be read against this session's plan.
        leave_earlier_session(
            &output_path,
            &vec![0xEE; body.len()],
            ResumeIdentity::new(&base_url, body.len() as u64, 8),
        )
        .await;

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

        // A DIFFERENT, unrelated download of the same size left its file and
        // progress at this exact output_path; its bytes must never end up in
        // this download's output.
        let foreign_body: Vec<u8> = vec![0xEE; body.len()];
        leave_earlier_session(
            &output_path,
            &foreign_body,
            ResumeIdentity::new(
                "https://example.com/a-completely-different-video.mp4",
                body.len() as u64,
                4,
            ),
        )
        .await;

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

        // A fully matching sidecar and download file — the "everything lines
        // up" case that would otherwise resume — whose bytes are wrong, so
        // trusting them would show.
        leave_earlier_session(
            &output_path,
            &vec![0xEE; body.len()],
            ResumeIdentity::new(&base_url, body.len() as u64, 4),
        )
        .await;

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

        // Either path appearing marks the download as under way: the
        // download file exists from its start (PERF-2), and the pre-fix
        // merge wrote straight to the output.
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

    /// The pid a stub wrote into `file`, once its line is whole. The shell
    /// makes the file before it writes the number, so a file that exists
    /// may still be empty.
    #[cfg(unix)]
    fn pid_in(file: &Path) -> Option<libc::pid_t> {
        let text = std::fs::read_to_string(file).ok()?;
        text.strip_suffix('\n')?.parse().ok()
    }

    /// Ask `ready` until it has an answer, for at most `limit`.
    #[cfg(unix)]
    fn wait_for<T>(what: &str, limit: Duration, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + limit;
        loop {
            if let Some(answer) = ready() {
                return answer;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{what}: not within {limit:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_pid_file_holds_a_pid_once_its_line_is_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("pid");
        assert_eq!(pid_in(&file), None, "no file");
        for (written, pid) in [("", None), ("41", None), ("412\n", Some(412))] {
            std::fs::write(&file, written).expect("write");
            assert_eq!(pid_in(&file), pid, "{written:?}");
        }
    }

    // What the tests of the app's end tell their helper processes (this test
    // binary again): where the stub is, how the app ends, and when.
    const EXIT_HELPER: &str = "RUSTLOADER_TEST_EXIT_HELPER";
    const EXIT_HOW: &str = "RUSTLOADER_TEST_EXIT_HOW";
    const EXIT_WHEN: &str = "RUSTLOADER_TEST_EXIT_WHEN";
    // The helper's wait is the shorter: when it gives up, the test is most
    // often still there to say what the helper left.
    const EXIT_HELPER_WAIT: Duration = Duration::from_secs(60);
    const EXIT_TEST_WAIT: Duration = Duration::from_secs(90);
    // How long a yt-dlp that is held before it is executed stays there, and
    // an exit that hangs: far longer than an end may take.
    const EXIT_STUCK: Duration = Duration::from_secs(60);
    // How long what an ended app had started may take to be gone. Nothing in
    // these tests ends by itself that soon: what is gone by then was stopped.
    const GONE_WAIT: Duration = Duration::from_secs(15);
    // A helper's exit codes for "it held" and "it did not". Not 0: that is
    // also a test binary that found no test by the name it was given.
    const HELD: i32 = 5;
    const NOT_HELD: i32 = 4;
    // Set for a stub's first run, which does nothing (`stub`).
    const STUB_ONCE: &str = "RUSTLOADER_TEST_STUB_ONCE";
    // yt-dlp with an ffmpeg under it, for ten minutes. It writes its pid
    // files into the folder of the name it is started by. `child-pid` is
    // there, and empty, for a while before its number: a helper that took
    // the file for the number ended the app before the shell wrote it.
    const LONG_STUB: &str = "#!/bin/sh\n[ -n \"$RUSTLOADER_TEST_STUB_ONCE\" ] && exit 0\n\
                             cd \"${0%/*}\" || exit 9\necho $$ > pid\nsleep 600 &\n\
                             { sleep 0.3; echo $!; } > child-pid\nwait\n";
    // A yt-dlp that fails at once: started, it ends the download.
    const FAILING_STUB: &str = "#!/bin/sh\n[ -n \"$RUSTLOADER_TEST_STUB_ONCE\" ] && exit 0\n\
                                echo $$ > \"${0%/*}/pid\"\nexit 1\n";
    // A yt-dlp that starts forty processes one after the other, once `go` is
    // there. It writes its pid when it waits for that, and a line into
    // `forking` when it has started three. It does not wait for good: it
    // gives up when the test that would write `go` has long given up.
    const FORKING_STUB: &str = "#!/bin/sh\n[ -n \"$RUSTLOADER_TEST_STUB_ONCE\" ] && exit 0\n\
                                cd \"${0%/*}\" || exit 9\necho $$ >> pids\n\
                                n=0\nlate=$(($(date +%s) + 150))\nuntil [ -e go ]; do\nn=$((n+1))\n\
                                [ $((n % 100000)) -eq 0 ] && [ $(date +%s) -gt $late ] && exit 8\ndone\n\
                                i=0\nwhile [ $i -lt 40 ]; do\nsleep 600 &\ni=$((i+1))\n\
                                [ $i -eq 3 ] && echo >> forking\ndone\nwait\n";

    /// Where the forked yt-dlp of each of the list's first places is held
    /// before it is executed, by the names below; 0 is nowhere. A helper
    /// sets it before it starts a download; the fork copies it.
    #[cfg(unix)]
    static HOLD: [std::sync::atomic::AtomicU8; 4] =
        [const { std::sync::atomic::AtomicU8::new(0) }; 4];
    // Before it puts itself on the list, until the app is gone.
    const UNLISTED: u8 = 1;
    // On the list and past its look at the mark, for `EXIT_STUCK`.
    const UNEXECUTED: u8 = 2;
    // Before it puts itself on the list, until the app's end has begun.
    const UNLISTED_TILL_THE_END_BEGINS: u8 = 3;
    // On the list and before its look at the mark, until the app is gone.
    const LISTED_UNSEEN: u8 = 4;
    // Before it puts itself on the list, until the app's end is between its
    // two steps (`in_end`).
    const UNLISTED_TILL_MID_END: u8 = 5;
    /// The pipe a held yt-dlp writes its place's number into, and the one
    /// `in_end` writes into.
    #[cfg(unix)]
    static HOLD_PIPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
    #[cfg(unix)]
    static MID_END_PIPE: [std::sync::atomic::AtomicI32; 2] =
        [const { std::sync::atomic::AtomicI32::new(-1) }; 2];
    #[cfg(unix)]
    static HELPER_PID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

    /// Runs in the forked yt-dlp at the three places of
    /// `GroupPlace::in_child`: before it puts itself on the list (1),
    /// between that and its look at the mark (2), and after (3). It does
    /// nothing but where a helper below has set `HOLD`. No lock and no
    /// allocation, as everything between a fork and an exec; it pauses with
    /// `poll`, which sigaction(2) does not list as safe in a handler, and
    /// which the app itself does not call there.
    #[cfg(unix)]
    pub(super) fn in_child(at: u8, nth: usize) {
        use std::sync::atomic::Ordering::SeqCst;
        let hold = HOLD.get(nth).map_or(0, |hold| hold.load(SeqCst));
        let held_at = match hold {
            0 => return,
            UNEXECUTED => 3,
            LISTED_UNSEEN => 2,
            _ => 1,
        };
        if at != held_at {
            return;
        }
        let told = [nth as u8];
        unsafe {
            libc::write(HOLD_PIPE.load(SeqCst), told.as_ptr().cast(), 1);
            match hold {
                UNEXECUTED => {
                    libc::sleep(EXIT_STUCK.as_secs() as libc::c_uint);
                }
                UNLISTED_TILL_MID_END => {
                    let mut end = libc::pollfd {
                        fd: MID_END_PIPE[0].load(SeqCst),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    libc::poll(&mut end, 1, EXIT_STUCK.as_millis() as libc::c_int);
                }
                _ => {
                    // Once the app is gone, its end has been through the
                    // list.
                    let mut waited = 0;
                    while waited < EXIT_STUCK.as_millis()
                        && if hold == UNLISTED_TILL_THE_END_BEGINS {
                            !app_is_ending()
                        } else {
                            libc::getppid() == HELPER_PID.load(SeqCst)
                        }
                    {
                        libc::poll(std::ptr::null_mut(), 0, 2);
                        waited += 2;
                    }
                }
            }
        }
    }

    /// Runs in the app's end between its two steps: the mark is set, and the
    /// list not gone through yet. It does nothing but in a helper that holds
    /// a yt-dlp for this (`UNLISTED_TILL_MID_END`): that yt-dlp goes on now,
    /// and the end waits until it has put itself on the list, and a moment
    /// more for its look at the mark. No lock and no allocation: a signal's
    /// handler comes here. It pauses with `poll`, as `in_child` does.
    #[cfg(unix)]
    pub(super) fn in_end() {
        use std::sync::atomic::Ordering::SeqCst;
        let pipe = MID_END_PIPE[1].load(SeqCst);
        let Some(place) = mapped_groups().and_then(|groups| groups.get(1)) else {
            return;
        };
        if pipe < 0 {
            return;
        }
        unsafe {
            libc::write(pipe, [0u8].as_ptr().cast(), 1);
            // The place is `TAKEN` until that yt-dlp has written its group
            // there; it is free once the download has given it back.
            let mut waited = 0;
            while place.load(SeqCst) == TAKEN && waited < 2000 {
                libc::poll(std::ptr::null_mut(), 0, 2);
                waited += 2;
            }
            libc::poll(std::ptr::null_mut(), 0, 100);
        }
    }

    /// Set in a helper whose end is to wait after its first pass.
    #[cfg(unix)]
    static SLOW_END: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Runs in the app's end after its first pass through the list, when
    /// that found processes to stop. It does nothing but in a helper that
    /// has set `SLOW_END`: there the end waits until no place holds a group
    /// any more, or for 300 ms. The app is still running meanwhile: it sees
    /// that its yt-dlps have ended, and an app that gave their places back
    /// then took their groups from the passes that follow. No lock and no
    /// allocation: a signal's handler comes here. It pauses with `poll`, as
    /// `in_child` does.
    #[cfg(unix)]
    pub(super) fn after_first_pass() {
        use std::sync::atomic::Ordering::SeqCst;
        let Some(places) = mapped_groups().filter(|_| SLOW_END.load(SeqCst)) else {
            return;
        };
        let mut waited = 0;
        while waited < 300 && places[1..].iter().any(|place| place.load(SeqCst) > TAKEN) {
            unsafe { libc::poll(std::ptr::null_mut(), 0, 2) };
            waited += 2;
        }
    }

    /// In a helper: make `HOLD_PIPE`, and write `held-N` into `dir` when the
    /// yt-dlp of place N says that it is held.
    #[cfg(unix)]
    fn tell_when_held(dir: &Path) {
        use std::sync::atomic::Ordering::SeqCst;
        let mut ends = [0; 2];
        assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0, "pipe");
        HOLD_PIPE.store(ends[1], SeqCst);
        HELPER_PID.store(unsafe { libc::getpid() }, SeqCst);
        let dir = dir.to_path_buf();
        std::thread::spawn(move || {
            let mut nth = 0u8;
            while unsafe { libc::read(ends[0], std::ptr::from_mut(&mut nth).cast(), 1) } == 1 {
                std::fs::write(dir.join(format!("held-{nth}")), "").expect("tell the test");
            }
        });
    }

    /// The descriptor of `hold_alive_lock`: the one that a forked yt-dlp
    /// does not mark close-on-exec (`GroupPlace::in_child`).
    #[cfg(target_os = "macos")]
    pub(super) static ALIVE_LOCK: std::sync::atomic::AtomicI32 =
        std::sync::atomic::AtomicI32::new(-1);

    /// In a helper: take a lock on `dir/alive` that everything the helper
    /// starts inherits, so that the test can tell when all of it is gone.
    #[cfg(unix)]
    fn hold_alive_lock(dir: &Path) {
        use std::os::fd::IntoRawFd;
        let alive = std::fs::File::create(dir.join("alive"))
            .expect("alive")
            .into_raw_fd();
        assert_eq!(unsafe { libc::flock(alive, libc::LOCK_EX) }, 0, "lock");
        // Rust opens files close-on-exec; this one is for the children.
        assert_eq!(unsafe { libc::fcntl(alive, libc::F_SETFD, 0) }, 0, "keep");
        #[cfg(target_os = "macos")]
        ALIVE_LOCK.store(alive, std::sync::atomic::Ordering::SeqCst);
    }

    /// In a test: whether the helper and everything it started are gone.
    /// They all held the helper's lock: flock(2) locks the open file, which
    /// a fork shares and an exec keeps.
    #[cfg(unix)]
    fn all_gone(dir: &Path) -> bool {
        gone_within(dir, GONE_WAIT)
    }

    /// `all_gone`, with the time it waits for that.
    #[cfg(unix)]
    fn gone_within(dir: &Path, limit: Duration) -> bool {
        use std::os::fd::AsRawFd;
        let alive = std::fs::File::open(dir.join("alive")).expect("alive");
        let deadline = std::time::Instant::now() + limit;
        loop {
            if unsafe { libc::flock(alive.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The groups on the list.
    #[cfg(unix)]
    fn listed() -> Vec<libc::pid_t> {
        let places = groups().expect("the list")[1..].iter();
        places
            .map(|place| place.load(std::sync::atomic::Ordering::SeqCst))
            .filter(|&pgid| pgid > 1)
            .collect()
    }

    /// How many of the list's places are taken, by a group or for one.
    #[cfg(unix)]
    fn places_taken() -> usize {
        let places = groups().expect("the list")[1..].iter();
        places
            .filter(|place| place.load(std::sync::atomic::Ordering::SeqCst) != 0)
            .count()
    }

    /// The stub yt-dlp with this script: one file next to the test binary,
    /// written once and left there, and run once to its end before a test
    /// uses it.
    ///
    /// macOS assesses a script when it is first executed (Gatekeeper), for
    /// about a second, and holds the new process meanwhile. These tests stop
    /// a yt-dlp sooner than that. With a new stub in every round, each run
    /// of them left the system dozens of assessments whose process was gone
    /// and whose file was deleted; once its assessing stopped answering, for
    /// every program, until the Mac was restarted.
    #[cfg(unix)]
    fn stub(script: &str) -> PathBuf {
        use std::hash::{Hash, Hasher};
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        static READY: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        script.hash(&mut hasher);
        let name = format!("rustloader-test-yt-dlp-{:016x}.sh", hasher.finish());
        let stub = std::env::current_exe().expect("exe").with_file_name(name);
        // One test at a time: no two first runs at once.
        let mut ready = READY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if ready.contains(&stub) {
            return stub;
        }
        if !stub.exists() {
            // Whole or not there, for another process of these tests.
            let new = stub.with_extension(format!("{}.new", std::process::id()));
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o755)
                .open(&new)
                .and_then(|mut new| new.write_all(script.as_bytes()))
                .expect("write stub");
            let _ = std::fs::hard_link(&new, &stub);
            std::fs::remove_file(&new).expect("stub");
        }
        if cfg!(target_os = "macos") {
            let first = std::process::Command::new(&stub)
                .env(STUB_ONCE, "1")
                .status();
            assert!(
                first.as_ref().is_ok_and(|status| status.success()),
                "the stub's first run: {first:?}"
            );
        }
        ready.push(stub.clone());
        stub
    }

    /// Put the stub yt-dlp with this script into `dir`, as a link. Started
    /// by that name, it writes its pid files there.
    #[cfg(unix)]
    fn write_stub(dir: &Path, script: &str) {
        std::os::unix::fs::symlink(stub(script), dir.join("fake-yt-dlp.sh")).expect("link stub");
    }

    /// A queue's download of the stub in `dir`.
    #[cfg(unix)]
    async fn stub_download(dir: PathBuf) -> Result<PathBuf> {
        let engine = DownloadEngine::default()
            .with_ytdlp_process_group()
            .with_ytdlp_program(dir.join("fake-yt-dlp.sh").to_str().expect("utf-8"));
        let (tx, _rx) = mpsc::channel::<DownloadProgress>(64);
        engine
            .download_via_ytdlp(
                "https://example.com/watch?v=test123",
                None,
                &OutputFormat::Best,
                &dir.join("out.mp4"),
                tx,
            )
            .await
    }

    /// In a helper: start a download whose yt-dlp is held as `hold` says.
    /// The list's places are taken in order, so it gets the first free one.
    #[cfg(unix)]
    fn start_held(runtime: &tokio::runtime::Runtime, dir: &Path, hold: u8) {
        HOLD[places_taken()].store(hold, std::sync::atomic::Ordering::SeqCst);
        runtime.spawn(stub_download(dir.to_path_buf()));
    }

    /// A runtime for a helper. A held yt-dlp keeps the thread that started
    /// it, so there are threads for several.
    #[cfg(unix)]
    fn helper_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(8)
            .enable_all()
            .build()
            .expect("runtime")
    }

    /// This test binary again, to run `test` as a helper that finds `dir`
    /// in the variable `var`.
    #[cfg(unix)]
    fn helper(test: &str, var: &str, dir: &Path) -> std::process::Command {
        let mut helper = std::process::Command::new(std::env::current_exe().expect("exe"));
        helper
            .args(["--exact", &format!("downloader::engine::tests::{test}")])
            .env(var, dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        helper
    }

    /// The app ending must not leave a download's yt-dlp and ffmpeg running
    /// with no app to show or stop them. A helper process starts queue-style
    /// downloads and then ends as the app does (Quit, SIGTERM, SIGINT,
    /// SIGHUP), with a download in each state an end can find one in:
    /// running; its yt-dlp forked, on the list, and not executed for a
    /// minute ("unexecuted"); on the list and not yet past its look at the
    /// mark ("unseen"); forked and not on the list until the app is gone
    /// ("unlisted"), or until the end is between its two steps ("mid-end");
    /// and three of these at once. Then a signal that comes while a normal
    /// exit hangs.
    #[cfg(unix)]
    #[test]
    fn ending_the_process_stops_its_download_process_groups() {
        // The helper's exit code when no signal came for it.
        const ENDED_BY_ITSELF: i32 = 3;

        if let Some(dir) = std::env::var_os(EXIT_HELPER) {
            let dir = PathBuf::from(dir);
            let how = std::env::var(EXIT_HOW).expect("how");
            let when = std::env::var(EXIT_WHEN).expect("when");
            // An exit that goes no further than this, like one that hangs
            // in another handler. It runs after the engine's own handler:
            // the one registered last runs first.
            extern "C" fn hang() {
                if let Some(dir) = std::env::var_os(EXIT_HELPER) {
                    let _ = std::fs::write(PathBuf::from(dir).join("exiting"), "");
                }
                std::thread::sleep(EXIT_STUCK);
            }
            if how == "sigterm-in-exit" {
                unsafe { libc::atexit(hang) };
            }
            stop_downloads_at_exit();
            hold_alive_lock(&dir);
            tell_when_held(&dir);
            let runtime = helper_runtime();
            // yt-dlp and its ffmpeg run, and the group is on the list.
            let running = || {
                pid_in(&dir.join("child-pid"))?;
                listed().contains(&pid_in(&dir.join("pid"))?).then_some(())
            };
            let held = |nth: usize| dir.join(format!("held-{nth}")).exists().then_some(());
            match when.as_str() {
                "running" => {
                    start_held(&runtime, &dir, 0);
                    wait_for("a running download", EXIT_HELPER_WAIT, running);
                }
                "unexecuted" => {
                    start_held(&runtime, &dir, UNEXECUTED);
                    wait_for("a yt-dlp not executed", EXIT_HELPER_WAIT, || held(0));
                }
                "unseen" => {
                    start_held(&runtime, &dir, LISTED_UNSEEN);
                    wait_for("a yt-dlp listed", EXIT_HELPER_WAIT, || held(0));
                }
                "unlisted" => {
                    start_held(&runtime, &dir, UNLISTED);
                    wait_for("a yt-dlp not listed", EXIT_HELPER_WAIT, || held(0));
                }
                "mid-end" => {
                    let mut ends = [0; 2];
                    assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0, "pipe");
                    for (end, fd) in MID_END_PIPE.iter().zip(ends) {
                        end.store(fd, std::sync::atomic::Ordering::SeqCst);
                    }
                    start_held(&runtime, &dir, UNLISTED_TILL_MID_END);
                    wait_for("a yt-dlp not listed", EXIT_HELPER_WAIT, || held(0));
                }
                "several" => {
                    start_held(&runtime, &dir, 0);
                    wait_for("a running download", EXIT_HELPER_WAIT, running);
                    start_held(&runtime, &dir, UNEXECUTED);
                    wait_for("a yt-dlp not executed", EXIT_HELPER_WAIT, || held(1));
                    start_held(&runtime, &dir, UNLISTED);
                    wait_for("a yt-dlp not listed", EXIT_HELPER_WAIT, || held(2));
                }
                other => panic!("when: {other}"),
            }
            // With how many groups the list has: the test checks that each
            // yt-dlp was held where this round wants it.
            std::fs::write(dir.join("ready"), listed().len().to_string()).expect("tell the test");
            if how == "exit" || how == "sigterm-in-exit" {
                // What Quit and a closed window come to.
                std::process::exit(0);
            }
            // A signal ends this process; a test that died does not leave
            // it behind for good.
            std::thread::sleep(EXIT_TEST_WAIT);
            std::process::exit(ENDED_BY_ITSELF);
        }

        let round = |how: &str, when: &str| -> Result<(), String> {
            let tmp = tempfile::tempdir().expect("tempdir");
            write_stub(tmp.path(), LONG_STUB);
            let mut helper = helper(
                "ending_the_process_stops_its_download_process_groups",
                EXIT_HELPER,
                tmp.path(),
            )
            .env(EXIT_HOW, how)
            .env(EXIT_WHEN, when)
            .spawn()
            .expect("helper");
            let ready = tmp.path().join("ready");
            wait_for("the helper's downloads", EXIT_TEST_WAIT, || {
                (ready.exists() || helper.try_wait().expect("helper").is_some()).then_some(())
            });
            if !ready.exists() {
                let status = helper.wait().expect("helper ended");
                return Err(format!(
                    "the helper ended before its downloads were there ({status})"
                ));
            }
            let asked = std::time::Instant::now();
            if how == "sigterm-in-exit" {
                // The helper's exit has stopped the groups and hangs.
                let exiting = tmp.path().join("exiting");
                wait_for("the helper's exit", EXIT_TEST_WAIT, || {
                    (exiting.exists() || helper.try_wait().expect("helper").is_some()).then_some(())
                });
            }
            let signal = match how {
                "sigterm" | "sigterm-in-exit" => Some(libc::SIGTERM),
                "sigint" => Some(libc::SIGINT),
                "sighup" => Some(libc::SIGHUP),
                _ => None,
            };
            // Not for a helper that has been waited for: its pid may be
            // another process's.
            if let (Some(signal), None) = (signal, helper.try_wait().expect("helper")) {
                unsafe { libc::kill(helper.id() as libc::pid_t, signal) };
            }
            let status = helper.wait().expect("helper ended");
            // The end that was asked for, and no other: one the helper came
            // to by itself stops the downloads as well, and says nothing
            // about the signal.
            let asked_for = signal.map_or(0, |signal| 128 + signal);
            if status.code() != Some(asked_for) {
                return Err(format!(
                    "the helper ended with {status}, not with {asked_for}"
                ));
            }
            // No end waits for a download: not for one whose yt-dlp is not
            // executed for a minute, nor behind an exit that hangs.
            if asked.elapsed() >= EXIT_STUCK / 2 {
                return Err(format!("the end took {:?}", asked.elapsed()));
            }
            if !all_gone(tmp.path()) {
                return Err(format!(
                    "something a download had started outlived the app; \
                     the pids of yt-dlp and its ffmpeg: {:?}",
                    ["pid", "child-pid"].map(|file| pid_in(&tmp.path().join(file)))
                ));
            }
            // A yt-dlp that was held is never executed: the end stops it
            // where it is, or it ends itself when it goes on. Executed, the
            // stub would have written its pid.
            if !matches!(when, "running" | "several") && tmp.path().join("pid").exists() {
                return Err(
                    "yt-dlp was executed: it was not held, or it went on after the end had begun"
                        .into(),
                );
            }
            // A yt-dlp that is forked and not executed is on the list in
            // some of these states and not yet in the others.
            let on_list = std::fs::read_to_string(&ready).expect("ready");
            let expected = match when {
                "unlisted" | "mid-end" => "0",
                "several" => "2",
                _ => "1",
            };
            if on_list != expected {
                return Err(format!(
                    "{on_list} groups were on the list when the end came, not {expected}"
                ));
            }
            Ok(())
        };
        let mut rounds = Vec::new();
        for when in [
            "running",
            "unexecuted",
            "unseen",
            "unlisted",
            "mid-end",
            "several",
        ] {
            for how in ["exit", "sigterm", "sigint", "sighup"] {
                rounds.push((how, when));
            }
        }
        rounds.extend([
            ("sigterm-in-exit", "unexecuted"),
            ("sigterm-in-exit", "unlisted"),
        ]);
        let failed: Vec<String> = rounds
            .into_iter()
            .filter_map(|(how, when)| Some(format!("{how}, {when}: {}", round(how, when).err()?)))
            .collect();
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// Several downloads start at once and a signal comes while they do:
    /// whatever each had got to, none is left. No yt-dlp is held anywhere
    /// here; from one run to the next the signal comes a little later.
    #[cfg(unix)]
    #[test]
    fn a_signal_while_downloads_start_leaves_none_running() {
        const HELPER: &str = "RUSTLOADER_TEST_BURST_HELPER";

        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            stop_downloads_at_exit();
            hold_alive_lock(&dir);
            let runtime = helper_runtime();
            std::fs::write(dir.join("ready"), "").expect("tell the test");
            for _ in 0..8 {
                runtime.spawn(stub_download(dir.clone()));
            }
            std::thread::sleep(EXIT_TEST_WAIT);
            std::process::exit(NOT_HELD);
        }

        let mut failed = Vec::new();
        for late_ms in [0, 1, 2, 5, 10, 20, 50, 100, 200] {
            let tmp = tempfile::tempdir().expect("tempdir");
            write_stub(tmp.path(), LONG_STUB);
            let mut helper = helper(
                "a_signal_while_downloads_start_leaves_none_running",
                HELPER,
                tmp.path(),
            )
            .spawn()
            .expect("helper");
            let ready = tmp.path().join("ready");
            wait_for("the helper", EXIT_TEST_WAIT, || {
                (ready.exists() || helper.try_wait().expect("helper").is_some()).then_some(())
            });
            // Not a wait for anything: where in the eight starts the signal
            // falls.
            std::thread::sleep(Duration::from_millis(late_ms));
            // Not for a helper that has been waited for: its pid may be
            // another process's.
            if helper.try_wait().expect("helper").is_none() {
                unsafe { libc::kill(helper.id() as libc::pid_t, libc::SIGTERM) };
            }
            let status = helper.wait().expect("helper ended");
            if status.code() != Some(128 + libc::SIGTERM) {
                failed.push(format!("{late_ms} ms: the helper ended with {status}"));
            } else if !all_gone(tmp.path()) {
                failed.push(format!("{late_ms} ms: something outlived the app"));
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// yt-dlp starts processes of its own, ffmpeg for one, and the app may
    /// end just as it does. Four yt-dlps here are each in the middle of
    /// forty forks when the app ends, in each of its ways. One kill of a
    /// group does not reach a process that is being forked at that instant
    /// (macOS): it lived on, with the yt-dlp that forked it gone. Each end
    /// comes twice. Once as the app has it, its passes one after the other
    /// with no pause, while the yt-dlps it has stopped are still coming out
    /// of their forks. And once slowly: it waits after its first pass, for
    /// the app to see that its yt-dlps have ended, and their groups must
    /// still be on the list then.
    #[cfg(unix)]
    #[test]
    fn what_a_ytdlp_forks_as_the_app_ends_is_stopped_too() {
        const HELPER: &str = "RUSTLOADER_TEST_FORKING_HELPER";
        const SLOWLY: &str = "RUSTLOADER_TEST_FORKING_SLOWLY";
        const STUBS: usize = 4;
        fn lines(file: &Path) -> usize {
            std::fs::read(file).map_or(0, |said| said.iter().filter(|&&b| b == b'\n').count())
        }

        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            stop_downloads_at_exit();
            hold_alive_lock(&dir);
            SLOW_END.store(
                std::env::var_os(SLOWLY).is_some(),
                std::sync::atomic::Ordering::SeqCst,
            );
            let runtime = helper_runtime();
            for _ in 0..STUBS {
                runtime.spawn(stub_download(dir.clone()));
            }
            wait_for("the yt-dlps", EXIT_HELPER_WAIT, || {
                (lines(&dir.join("pids")) == STUBS).then_some(())
            });
            std::fs::write(dir.join("go"), "").expect("go");
            if std::env::var(EXIT_HOW).expect("how") == "exit" {
                // No pause between two looks: the forking is over sooner
                // than `wait_for` looks again.
                let deadline = std::time::Instant::now() + EXIT_HELPER_WAIT;
                while lines(&dir.join("forking")) < STUBS {
                    assert!(std::time::Instant::now() < deadline, "no yt-dlp forks");
                }
                std::process::exit(0);
            }
            std::thread::sleep(EXIT_TEST_WAIT);
            std::process::exit(NOT_HELD);
        }

        let mut failed = Vec::new();
        let ends = [
            ("exit", None),
            ("sigterm", Some(libc::SIGTERM)),
            ("sigint", Some(libc::SIGINT)),
            ("sighup", Some(libc::SIGHUP)),
        ];
        for (slowly, (how, signal)) in [false, true]
            .into_iter()
            .flat_map(|slowly| ends.map(|end| (slowly, end)))
        {
            let name = if slowly {
                format!("{how}, slowly")
            } else {
                how.to_string()
            };
            let tmp = tempfile::tempdir().expect("tempdir");
            write_stub(tmp.path(), FORKING_STUB);
            let mut helper = helper(
                "what_a_ytdlp_forks_as_the_app_ends_is_stopped_too",
                HELPER,
                tmp.path(),
            );
            helper.env(EXIT_HOW, how);
            if slowly {
                helper.env(SLOWLY, "1");
            }
            let mut helper = helper.spawn().expect("helper");
            // An exit's helper looks by itself, and does not exit otherwise.
            let mut forking = true;
            if let Some(signal) = signal {
                // No pause here either.
                let deadline = std::time::Instant::now() + EXIT_TEST_WAIT;
                let mut ended = false;
                while lines(&tmp.path().join("forking")) < STUBS
                    && !ended
                    && std::time::Instant::now() < deadline
                {
                    ended = helper.try_wait().expect("helper").is_some();
                }
                forking = lines(&tmp.path().join("forking")) >= STUBS;
                // Not for a helper that has been waited for: its pid may be
                // another process's.
                if helper.try_wait().expect("helper").is_none() {
                    unsafe { libc::kill(helper.id() as libc::pid_t, signal) };
                }
            }
            let status = helper.wait().expect("helper ended");
            let asked_for = signal.map_or(0, |signal| 128 + signal);
            let failed_before = failed.len();
            if status.code() != Some(asked_for) {
                failed.push(format!(
                    "{name}: the helper ended with {status}, not with {asked_for}"
                ));
            } else if !forking {
                // An end that came to yt-dlps at rest says nothing here.
                failed.push(format!(
                    "{name}: the yt-dlps were not forking when the end came"
                ));
            } else if !all_gone(tmp.path()) {
                failed.push(format!(
                    "{name}: something a yt-dlp had forked outlived the app"
                ));
            }
            if failed.len() > failed_before {
                // Not left there for ten minutes.
                let pids = std::fs::read_to_string(tmp.path().join("pids")).unwrap_or_default();
                for group in pids
                    .lines()
                    .filter_map(|pid| pid.parse::<libc::pid_t>().ok())
                {
                    for _ in 0..1000 {
                        if unsafe { libc::kill(-group, libc::SIGKILL) } != 0 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// Once the app is ending, no yt-dlp is started: the end has been
    /// through its list and would not find it. That holds for an end that
    /// began before the download came to start its yt-dlp, and for one that
    /// began while the yt-dlp was forked and not yet on the list. The
    /// download does not fail either time. A failure would go into the
    /// queue's history, where a download the app was closed on belongs as
    /// one to resume.
    #[cfg(unix)]
    #[test]
    fn no_ytdlp_is_started_once_the_app_is_ending() {
        const HELPER: &str = "RUSTLOADER_TEST_LATE_START_HELPER";
        const WHEN: &str = "RUSTLOADER_TEST_LATE_START_WHEN";

        // The list and its mark are the whole process's, so a process of
        // its own.
        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            stop_downloads_at_exit();
            hold_alive_lock(&dir);
            tell_when_held(&dir);
            let runtime = helper_runtime();
            let download = if std::env::var(WHEN).expect("when") == "before" {
                // What a normal exit does first.
                end_at_exit();
                runtime.spawn(stub_download(dir.clone()))
            } else {
                HOLD[0].store(
                    UNLISTED_TILL_THE_END_BEGINS,
                    std::sync::atomic::Ordering::SeqCst,
                );
                let download = runtime.spawn(stub_download(dir.clone()));
                wait_for("a yt-dlp not listed", EXIT_HELPER_WAIT, || {
                    dir.join("held-0").exists().then_some(())
                });
                end_at_exit();
                download
            };
            // The start has come to its end when its place is free again.
            wait_for("the place given back", EXIT_HELPER_WAIT, || {
                (places_taken() == 0).then_some(())
            });
            let ended = runtime.block_on(async { timeout(Duration::from_secs(3), download).await });
            let held = ended.is_err() && !dir.join("pid").exists();
            // Not `exit`: its handler would stop what this left running.
            unsafe { libc::_exit(if held { HELD } else { NOT_HELD }) };
        }

        for when in ["before", "during"] {
            let tmp = tempfile::tempdir().expect("tempdir");
            write_stub(tmp.path(), FAILING_STUB);
            let status = helper(
                "no_ytdlp_is_started_once_the_app_is_ending",
                HELPER,
                tmp.path(),
            )
            .env(WHEN, when)
            .status()
            .expect("helper");
            assert_eq!(
                status.code(),
                Some(HELD),
                "a download started or ended while the app was ending ({when} the start)"
            );
            assert!(
                all_gone(tmp.path()) && !tmp.path().join("pid").exists(),
                "a yt-dlp was started, or still being started, after the end ({when} the start)"
            );
        }
    }

    /// The end stops a download's yt-dlp while the app is still running, for
    /// some milliseconds at least. The download does not fail meanwhile: a
    /// failure would go into the queue's history, as in
    /// `no_ytdlp_is_started_once_the_app_is_ending`.
    #[cfg(unix)]
    #[test]
    fn a_download_the_end_has_stopped_does_not_fail() {
        const HELPER: &str = "RUSTLOADER_TEST_STOPPED_HELPER";

        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            stop_downloads_at_exit();
            hold_alive_lock(&dir);
            let runtime = helper_runtime();
            let download = runtime.spawn(stub_download(dir.clone()));
            wait_for("a running download", EXIT_HELPER_WAIT, || {
                pid_in(&dir.join("child-pid"))?;
                listed().contains(&pid_in(&dir.join("pid"))?).then_some(())
            });
            // What a normal exit does first.
            end_at_exit();
            let ended = runtime.block_on(async { timeout(Duration::from_secs(3), download).await });
            // Not `exit`: this says what the download did, not the end.
            unsafe { libc::_exit(if ended.is_err() { HELD } else { NOT_HELD }) };
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        write_stub(tmp.path(), LONG_STUB);
        let status = helper(
            "a_download_the_end_has_stopped_does_not_fail",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "a download whose yt-dlp the app's end had stopped came to an end, as a failed one does"
        );
        assert!(all_gone(tmp.path()), "the end left the yt-dlp running");
    }

    /// A place that holds a group is given back when its download is done
    /// with it, and not while the app is ending: the end goes through the
    /// list more than once, and what that group's yt-dlp was forking when
    /// the end stopped it is still to stop.
    #[cfg(unix)]
    #[test]
    fn a_group_stays_on_the_list_of_an_app_that_is_ending() {
        const HELPER: &str = "RUSTLOADER_TEST_KEPT_PLACE_HELPER";
        // No process has this pid, so no group this id: nothing is stopped.
        const NOBODY: libc::pid_t = libc::pid_t::MAX;

        // The list and its mark are the whole process's, so a process of
        // its own.
        if std::env::var_os(HELPER).is_some() {
            let on_the_list_after = |ending: bool| {
                let mut place = GroupPlace::take().expect("a place");
                place.adopted = true;
                place
                    .place
                    .store(NOBODY, std::sync::atomic::Ordering::SeqCst);
                if ending {
                    stop_groups();
                }
                drop(place);
                listed()
            };
            let given_back = on_the_list_after(false).is_empty();
            let kept = on_the_list_after(true) == [NOBODY];
            unsafe { libc::_exit(if given_back && kept { HELD } else { NOT_HELD }) };
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let status = helper(
            "a_group_stays_on_the_list_of_an_app_that_is_ending",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "a place was not given back by a running app, or was by an ending one"
        );
    }

    /// An end that has found nobody left on its list goes through it no
    /// second time. A signal may come long after that end, while the exit
    /// hangs somewhere else, and an id the list still holds may be another
    /// group's by then: here it is the group of a process that is no
    /// download's.
    #[cfg(unix)]
    #[test]
    fn an_end_that_left_nobody_goes_through_its_list_once() {
        const HELPER: &str = "RUSTLOADER_TEST_ENDED_HELPER";

        // The list and its mark are the whole process's, so a process of
        // its own.
        if std::env::var_os(HELPER).is_some() {
            use std::os::unix::process::CommandExt;
            stop_downloads_at_exit();
            let mut other = std::process::Command::new("sleep")
                .arg("600")
                .process_group(0)
                .spawn()
                .expect("sleep");
            let mut place = GroupPlace::take().expect("a place");
            place.adopted = true;
            // What a normal exit does first: nobody is on the list.
            end_at_exit();
            place.place.store(
                other.id() as libc::pid_t,
                std::sync::atomic::Ordering::SeqCst,
            );
            // What a signal's handler does, after that exit.
            stop_groups();
            // A killed process is gone within milliseconds.
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            let mut spared = true;
            while spared && std::time::Instant::now() < deadline {
                spared = other.try_wait().expect("sleep").is_none();
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = other.kill();
            let _ = other.wait();
            unsafe { libc::_exit(if spared { HELD } else { NOT_HELD }) };
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let status = helper(
            "an_end_that_left_nobody_goes_through_its_list_once",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "a second end stopped a group by an id the first one had left on the list"
        );
    }

    /// Something in the app may fork a copy of it that comes to a normal
    /// exit. The copy has the app's exit handler, and the app's list and
    /// mark, which are shared memory: its exit is not an end of the app, and
    /// stops none of the app's downloads.
    #[cfg(unix)]
    #[test]
    fn the_exit_of_a_forked_copy_is_no_end_of_the_app() {
        const HELPER: &str = "RUSTLOADER_TEST_FORKED_COPY_HELPER";

        if std::env::var_os(HELPER).is_some() {
            stop_downloads_at_exit();
            let copy = unsafe { libc::fork() };
            if copy == 0 {
                // What a normal exit does first, and nothing else of it:
                // the copy has one thread of the helper's.
                end_at_exit();
                unsafe { libc::_exit(0) };
            }
            let mut status = 0;
            let waited = unsafe { libc::waitpid(copy, &mut status, 0) } == copy;
            unsafe {
                libc::_exit(if waited && !app_is_ending() {
                    HELD
                } else {
                    NOT_HELD
                })
            };
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let status = helper(
            "the_exit_of_a_forked_copy_is_no_end_of_the_app",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "the exit of a forked copy marked the app as ending"
        );
    }

    /// The end goes through its list with no pause for as long as a group
    /// has a process left, so it has to give up by itself: a process that
    /// cannot die would keep the app from ending.
    #[cfg(unix)]
    #[test]
    fn an_end_gives_up_after_its_seconds() {
        assert!(!end_gives_up(100, 100));
        assert!(!end_gives_up(100, 100 + GROUP_SECONDS - 1));
        assert!(end_gives_up(100, 100 + GROUP_SECONDS));
        // The clock was set back meanwhile.
        assert!(end_gives_up(100, 99));
    }

    /// With every place on the list taken, a download is refused before its
    /// yt-dlp is started: the app's end would not find that yt-dlp. With the
    /// places free again, the same download starts its yt-dlp.
    #[cfg(unix)]
    #[test]
    fn a_full_group_list_refuses_a_download() {
        const HELPER: &str = "RUSTLOADER_TEST_FULL_LIST_HELPER";

        // The list is the whole process's, so a process of its own.
        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            let runtime = helper_runtime();
            let all: Vec<GroupPlace> = std::iter::from_fn(GroupPlace::take).collect();
            assert_eq!(all.len(), GROUP_PLACES, "every place");
            let refused = runtime
                .block_on(stub_download(dir.clone()))
                .is_err_and(|error| error.to_string().contains("no place left"))
                && !dir.join("pid").exists();
            drop(all);
            let _ = runtime.block_on(stub_download(dir.clone()));
            let started = dir.join("pid").exists();
            std::process::exit(if refused && started { HELD } else { NOT_HELD });
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        write_stub(tmp.path(), FAILING_STUB);
        let status = helper("a_full_group_list_refuses_a_download", HELPER, tmp.path())
            .status()
            .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "a yt-dlp was started with no place on the list, or none with every place free"
        );
    }

    /// A yt-dlp that could not be executed leaves its place free. It was
    /// forked, and had put itself on the list, before that was known.
    #[cfg(unix)]
    #[test]
    fn a_ytdlp_that_cannot_be_executed_frees_its_place() {
        const HELPER: &str = "RUSTLOADER_TEST_NO_PROGRAM_HELPER";

        if let Some(dir) = std::env::var_os(HELPER) {
            // No stub in `dir`: there is nothing to execute.
            let failed = helper_runtime()
                .block_on(stub_download(PathBuf::from(dir)))
                .is_err();
            std::process::exit(if failed && places_taken() == 0 {
                HELD
            } else {
                NOT_HELD
            });
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let status = helper(
            "a_ytdlp_that_cannot_be_executed_frees_its_place",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "the download ran, or its place stayed taken"
        );
    }

    /// On macOS std makes a pipe and marks its ends close-on-exec in a call
    /// after that. A yt-dlp forked in between has the ends, and would keep
    /// them for as long as it runs. The start they belong to waits for the
    /// last write end to be closed: with a `pre_exec`, `spawn()` reads such
    /// a pipe to learn whether the new process was executed. So a forked
    /// yt-dlp marks what it was left with. Here the pipe is the helper's
    /// own, made as std's is between its two calls, and the helper waits
    /// for its end, for which `spawn()` reads.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_ytdlp_keeps_no_pipe_of_another_start() {
        const HELPER: &str = "RUSTLOADER_TEST_STRAY_PIPE_HELPER";

        // A process of its own: no other test starts a process in it, which
        // would have the pipe as well.
        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            // The helper's exit stops the stub.
            stop_downloads_at_exit();
            let runtime = helper_runtime();
            let mut ends = [0; 2];
            assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0, "pipe");
            runtime.spawn(stub_download(dir.clone()));
            // Forked with the pipe there, and executed.
            wait_for("a running download", EXIT_HELPER_WAIT, || {
                pid_in(&dir.join("pid"))
            });
            unsafe { libc::close(ends[1]) };
            let mut read_end = libc::pollfd {
                fd: ends[0],
                events: libc::POLLIN,
                revents: 0,
            };
            let closed = unsafe { libc::poll(&mut read_end, 1, 5_000) } == 1;
            std::process::exit(if closed { HELD } else { NOT_HELD });
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        write_stub(tmp.path(), LONG_STUB);
        let status = helper("a_ytdlp_keeps_no_pipe_of_another_start", HELPER, tmp.path())
            .status()
            .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "a running yt-dlp kept the write end of a pipe that was not its own"
        );
    }

    /// The tests here tell by `all_gone` that an app that ended left
    /// nothing. It must see a yt-dlp that runs, and what that has started: on
    /// macOS a forked yt-dlp marks its descriptors close-on-exec, and would
    /// give up the helper's lock with them. Here a helper leaves with no end
    /// of the app, and its download stays.
    #[cfg(unix)]
    #[test]
    fn a_ytdlp_that_was_left_running_is_seen() {
        const HELPER: &str = "RUSTLOADER_TEST_LEFT_RUNNING_HELPER";

        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            hold_alive_lock(&dir);
            let runtime = helper_runtime();
            runtime.spawn(stub_download(dir.clone()));
            // The stub forks nothing more once this is written.
            wait_for("a running download", EXIT_HELPER_WAIT, || {
                pid_in(&dir.join("child-pid"))
            });
            // Not an exit: nothing stops the download.
            unsafe { libc::_exit(HELD) };
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        write_stub(tmp.path(), LONG_STUB);
        let status = helper("a_ytdlp_that_was_left_running_is_seen", HELPER, tmp.path())
            .status()
            .expect("helper");
        let stub = pid_in(&tmp.path().join("pid"));
        let seen = stub.is_some() && !gone_within(tmp.path(), Duration::ZERO);
        // The stub leads its group.
        if let Some(stub) = stub {
            unsafe { libc::kill(-stub, libc::SIGKILL) };
        }
        assert_eq!(status.code(), Some(HELD), "the helper started no download");
        assert!(seen, "a yt-dlp that runs was taken for gone");
        assert!(all_gone(tmp.path()), "the stub was not stopped");
    }

    /// tokio starts yt-dlp and then sets up its pipes, and that second step
    /// can fail with yt-dlp running. Such a yt-dlp is stopped, with what it
    /// started, and its place is free. Here the runtime has no I/O driver,
    /// and tokio panics at that step.
    #[cfg(unix)]
    #[test]
    fn a_ytdlp_that_tokio_could_not_take_is_stopped() {
        const HELPER: &str = "RUSTLOADER_TEST_NOT_TAKEN_HELPER";

        if let Some(dir) = std::env::var_os(HELPER) {
            // The size of the largest child this process has waited for: 0
            // until it has waited for one.
            fn waited_for() -> libc::c_long {
                let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
                unsafe {
                    libc::getrusage(libc::RUSAGE_CHILDREN, usage.as_mut_ptr());
                    usage.assume_init().ru_maxrss
                }
            }
            let dir = PathBuf::from(dir);
            hold_alive_lock(&dir);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("runtime");
            let none_before = waited_for() == 0;
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runtime.block_on(stub_download(dir.clone()))
            }));
            // A yt-dlp was there to stop, and was waited for: a tokio that
            // failed before it started one would leave nothing to check.
            let stopped_one = none_before && waited_for() > 0;
            // tokio's own words: it is its step that failed, after the start.
            let after_the_start = ended.is_err_and(|panic| {
                let said = panic.downcast_ref::<&str>().copied();
                said.or(panic.downcast_ref::<String>().map(String::as_str))
                    .is_some_and(|said| said.contains("IO is disabled"))
            });
            std::process::exit(if after_the_start && stopped_one && places_taken() == 0 {
                HELD
            } else {
                NOT_HELD
            });
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        write_stub(tmp.path(), LONG_STUB);
        let status = helper(
            "a_ytdlp_that_tokio_could_not_take_is_stopped",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "the start did not fail in tokio's second step, or no yt-dlp was there to stop, \
             or the place stayed taken"
        );
        assert!(
            all_gone(tmp.path()),
            "the yt-dlp tokio could not take was left running"
        );
    }

    /// A yt-dlp that is forked and not yet executed still has the app's
    /// signal handlers. A signal that comes to it ends it alone: the app's
    /// other downloads run on, and the app does not take itself for ending.
    #[cfg(unix)]
    #[test]
    fn a_signal_for_a_ytdlp_not_yet_executed_ends_only_it() {
        const HELPER: &str = "RUSTLOADER_TEST_CHILD_SIGNAL_HELPER";

        if let Some(dir) = std::env::var_os(HELPER) {
            let dir = PathBuf::from(dir);
            stop_downloads_at_exit();
            hold_alive_lock(&dir);
            tell_when_held(&dir);
            let runtime = helper_runtime();
            start_held(&runtime, &dir, 0);
            let first = wait_for("a running download", EXIT_HELPER_WAIT, || {
                pid_in(&dir.join("child-pid"))?;
                pid_in(&dir.join("pid")).filter(|first| listed().contains(first))
            });
            start_held(&runtime, &dir, UNEXECUTED);
            wait_for("a yt-dlp not executed", EXIT_HELPER_WAIT, || {
                dir.join("held-1").exists().then_some(())
            });
            let listed_now = listed();
            let second = *listed_now
                .iter()
                .find(|&&pgid| pgid != first)
                .expect("the second, on the list");
            unsafe { libc::kill(second, libc::SIGTERM) };
            wait_for("the second's end", EXIT_HELPER_WAIT, || {
                (!listed().contains(&second)).then_some(())
            });
            let only_it =
                !app_is_ending() && listed() == [first] && unsafe { libc::kill(first, 0) } == 0;
            // The exit stops the first.
            std::process::exit(if only_it { HELD } else { NOT_HELD });
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        write_stub(tmp.path(), LONG_STUB);
        let status = helper(
            "a_signal_for_a_ytdlp_not_yet_executed_ends_only_it",
            HELPER,
            tmp.path(),
        )
        .status()
        .expect("helper");
        assert_eq!(
            status.code(),
            Some(HELD),
            "the signal ended more than the yt-dlp it came to"
        );
        assert!(all_gone(tmp.path()), "something outlived the helper");
    }

    /// The CLI's engine (the default) leaves yt-dlp in the caller's process
    /// group, where a terminal's Ctrl+C reaches it; only the queue's
    /// (`with_ytdlp_process_group`) makes it lead a group of its own.
    #[cfg(unix)]
    #[tokio::test]
    async fn only_the_queue_engine_gives_ytdlp_its_own_process_group() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().expect("tempdir");
        let pid_file = tmp.path().join("pid");
        let stub = tmp.path().join("fake-yt-dlp.sh");
        std::fs::write(
            &stub,
            format!("#!/bin/sh\necho $$ > {}\nsleep 5\n", pid_file.display()),
        )
        .expect("write stub");
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
            .expect("chmod stub");

        for (engine, own_group) in [
            (DownloadEngine::default(), false),
            (DownloadEngine::default().with_ytdlp_process_group(), true),
        ] {
            let _ = std::fs::remove_file(&pid_file);
            let engine = engine.with_ytdlp_program(stub.to_str().expect("utf-8 stub path"));
            let output_path = tmp.path().join("out.mp4");
            let (tx, _rx) = mpsc::channel::<DownloadProgress>(64);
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
            let pid = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let read = std::fs::read_to_string(&pid_file).unwrap_or_default();
                    if let Ok(pid) = read.trim().parse::<libc::pid_t>() {
                        return pid;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("stub yt-dlp never started");

            let group = unsafe { libc::getpgid(pid) };
            handle.abort();
            if own_group {
                assert_eq!(group, pid, "yt-dlp doesn't lead its own group");
            } else {
                assert_eq!(group, unsafe { libc::getpgrp() }, "yt-dlp left our group");
            }
        }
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

        // The earlier session: the OLD file, half of every segment counted
        // as written, under the identity it had (no validators known).
        super::tests::leave_earlier_session(
            &out,
            &old,
            ResumeIdentity::new(&url, old.len() as u64, 4),
        )
        .await;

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

    #[test]
    fn only_a_validator_that_identifies_a_version_is_sent_as_if_range() {
        let probe = |etag: Option<&str>, modified: Option<&str>, date: Option<&str>| ProbeResult {
            supports_ranges: true,
            size: 1,
            content_type: None,
            final_url: None,
            content_disposition: None,
            etag: etag.map(str::to_string),
            last_modified: modified.map(str::to_string),
            date: date.map(str::to_string),
        };
        let (old, now) = (
            "Mon, 05 Jan 2026 00:00:00 GMT",
            "Fri, 04 Dec 2026 10:00:00 GMT",
        );
        let strong = probe(Some("\"v1\""), Some(old), Some(now));
        assert_eq!(strong.if_range(), Some("\"v1\""));
        // Not an entity tag: replies would be compared with it as a date.
        assert_eq!(
            probe(Some("v1"), Some(old), Some(now)).if_range(),
            Some(old)
        );
        assert_eq!(probe(Some("W/\"v1\""), None, Some(now)).if_range(), None);
        // A date made for the reply that carries it names no version.
        assert_eq!(probe(None, Some(now), Some(now)).if_range(), None);
        assert_eq!(probe(None, Some(old), None).if_range(), Some(old));
        // A clock ahead of the reply's `Date` still names a version.
        let ahead = "Fri, 04 Dec 2026 13:00:00 GMT";
        assert_eq!(probe(None, Some(ahead), Some(now)).if_range(), Some(ahead));
    }
}

#[cfg(test)]
mod throttle_and_cap_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// Serves `body` as `video/mp4` after `delay`, honouring `Range` when
    /// `ranges`. Request `n` (from 0) gets a `429` with the extra header
    /// lines `throttle(n)` instead, when that is `Some`. Returns the URL and
    /// the most requests ever in flight at once.
    async fn spawn_server(
        body: Vec<u8>,
        delay: Duration,
        ranges: bool,
        throttle: fn(usize) -> Option<&'static str>,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let body = Arc::new(body);
        let (count, active, peak) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        let peak_out = Arc::clone(&peak);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (body, count, active, peak) = (
                    Arc::clone(&body),
                    Arc::clone(&count),
                    Arc::clone(&active),
                    Arc::clone(&peak),
                );
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let n = count.fetch_add(1, Ordering::SeqCst);
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(delay).await;
                    let last = body.len() - 1;
                    let range = String::from_utf8_lossy(&request)
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range: bytes="))
                        .and_then(|l| {
                            let (a, b) = l[13..].trim().split_once('-')?;
                            Some((a.parse().ok()?, b.parse().unwrap_or(last).min(last)))
                        });
                    let (head, slice) = match (throttle(n), range) {
                        (Some(extra), _) => (
                            format!("HTTP/1.1 429 Too Many Requests\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n"),
                            &body[0..0],
                        ),
                        (None, Some((start, end))) if ranges => (
                            format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
                                body.len(),
                                end - start + 1
                            ),
                            &body[start..=end],
                        ),
                        _ => (
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
                                body.len()
                            ),
                            &body[..],
                        ),
                    };
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(slice).await;
                    let _ = socket.flush().await;
                    active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        (format!("http://{addr}/clip.mp4"), peak_out)
    }

    fn engine(segments: usize) -> DownloadEngine {
        DownloadEngine::new(DownloadConfig {
            segments,
            retry_attempts: 2,
            retry_delay: Duration::from_millis(5),
            request_delay: Duration::from_millis(1),
            ..Default::default()
        })
    }

    async fn run(engine: DownloadEngine, url: &str, dir: &Path) -> Result<PathBuf> {
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        engine
            .with_protected_dir(&dir.join("data"))
            .download(url, &dir.join("out.mp4"), tx)
            .await
    }

    #[tokio::test]
    async fn segments_never_exceed_the_hosts_connection_cap() {
        // 12 MiB: calculate_segments' 4-segment bracket.
        let body: Vec<u8> = (0..12 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
        let (url, peak) =
            spawn_server(body.clone(), Duration::from_millis(300), true, |_| None).await;
        let dir = tempfile::tempdir().expect("tempdir");

        let saved = run(engine(4).with_host_connection_cap(2), &url, dir.path())
            .await
            .expect("download");

        assert_eq!(std::fs::read(saved).expect("output"), body);
        assert_eq!(peak.load(Ordering::SeqCst), 2, "four segments, cap two");
    }

    #[tokio::test]
    async fn a_throttled_probe_is_retried_instead_of_handed_to_ytdlp() {
        let (url, _) = spawn_server(vec![1; 64], Duration::ZERO, true, |n| {
            (n == 0).then_some("Retry-After: 0\r\n")
        })
        .await;
        let title = engine(4).direct_download_title(&url).await;
        assert_eq!(title.as_deref(), Some("clip"));
    }

    #[tokio::test]
    async fn a_throttled_single_connection_download_waits_and_finishes() {
        let body = vec![9u8; 4096];
        // Request 0 is the probe; request 1 is the download itself.
        let (url, _) = spawn_server(body.clone(), Duration::ZERO, false, |n| {
            (n == 1).then_some("")
        })
        .await;
        let dir = tempfile::tempdir().expect("tempdir");

        let saved = run(engine(4), &url, dir.path()).await.expect("download");

        assert_eq!(std::fs::read(saved).expect("output"), body);
    }

    #[test]
    fn jitter_adds_at_most_a_quarter() {
        let base = Duration::from_millis(800);
        for _ in 0..100 {
            let wait = jittered(base);
            assert!(base <= wait && wait <= base + base / 4, "{wait:?}");
        }
    }
}

#[cfg(test)]
mod download_file_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// Serves `body` with `Range` support, in 32 KiB pieces `pause` apart.
    /// Counts the bytes requested (the ranges asked for).
    async fn spawn_slow_server(body: Vec<u8>, pause: Duration) -> (String, Arc<AtomicU64>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (body, sent) = (Arc::new(body), Arc::new(AtomicU64::new(0)));
        let sent_out = Arc::clone(&sent);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (body, sent) = (Arc::clone(&body), Arc::clone(&sent));
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let last = body.len() - 1;
                    let (start, end) = String::from_utf8_lossy(&request)
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range: bytes="))
                        .and_then(|l| {
                            let (a, b) = l[13..].trim().split_once('-')?;
                            Some((a.parse().ok()?, b.parse().unwrap_or(last).min(last)))
                        })
                        .unwrap_or((0, last));
                    sent.fetch_add((end - start + 1) as u64, Ordering::SeqCst);
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
                        body.len(),
                        end - start + 1
                    );
                    if socket.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    for piece in body[start..=end].chunks(32 * 1024) {
                        if socket.write_all(piece).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(pause).await;
                    }
                });
            }
        });
        (format!("http://{addr}/clip.mp4"), sent_out)
    }

    fn body() -> Vec<u8> {
        // 12 MiB: four segments.
        (0..12 * 1024 * 1024u32).map(|i| (i % 253) as u8).collect()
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

    async fn download(url: &str, output: &Path) -> Result<PathBuf> {
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        engine().download(url, output, tx).await
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read_dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// PERF-2: segments write into one full-size file; nothing is merged.
    #[tokio::test]
    async fn segments_write_into_one_file_without_part_files() {
        let body = body();
        // About 2 s per segment.
        let (url, _) = spawn_slow_server(body.clone(), Duration::from_millis(20)).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let output = tmp.path().join("out.mp4");

        let run = tokio::spawn({
            let (url, output) = (url.clone(), output.clone());
            async move { download(&url, &output).await }
        });
        while !merging_temp_path(&output).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            names(tmp.path()),
            vec!["out.mp4.merging", "out.mp4.rustloader-resume"],
            "mid-download"
        );
        assert_eq!(
            std::fs::metadata(merging_temp_path(&output))
                .expect("download file")
                .len(),
            body.len() as u64
        );

        let saved = run.await.expect("join").expect("download");
        assert_eq!(std::fs::read(&saved).expect("output"), body);
        assert_eq!(names(tmp.path()), vec!["out.mp4"]);
    }

    /// A paused download (its future dropped) keeps the progress saved in
    /// the sidecar, and the next run fetches only the rest.
    #[tokio::test]
    async fn a_paused_download_resumes_from_its_saved_progress() {
        let body = body();
        // About 4 s per segment; paused after 2.5 s, past two progress saves.
        let (url, sent) = spawn_slow_server(body.clone(), Duration::from_millis(40)).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let output = tmp.path().join("out.mp4");

        let paused =
            tokio::time::timeout(Duration::from_millis(2500), download(&url, &output)).await;
        assert!(paused.is_err(), "still running when paused");
        let saved = read_sidecar(&sidecar_path(&output)).await.expect("sidecar");
        let kept: u64 = saved.written().iter().sum();
        assert!(kept > 0, "progress was saved");

        let before = sent.load(Ordering::SeqCst);
        let done = download(&url, &output).await.expect("resumed download");
        assert_eq!(std::fs::read(&done).expect("output"), body);
        let asked = sent.load(Ordering::SeqCst) - before;
        assert_eq!(
            asked,
            body.len() as u64 - kept + 1,
            "asked for the rest, plus the probe's byte, after keeping {kept}"
        );
    }

    /// Part files from a version that kept one file per segment are not
    /// mistaken for progress: the download starts over and comes out whole.
    #[tokio::test]
    async fn part_files_from_an_older_version_are_discarded() {
        let body = body();
        let (url, _) = spawn_slow_server(body.clone(), Duration::ZERO).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let output = tmp.path().join("out.mp4");
        for segment in calculate_segments(body.len() as u64, 4, &output) {
            std::fs::write(&segment.path, vec![0xEE; (segment.size / 2) as usize]).expect("part");
        }
        let v3 =
            serde_json::to_string(&ResumeIdentity::new(&url, body.len() as u64, 4)).expect("json");
        let v2 = v3
            .replace("\"schema_version\":3", "\"schema_version\":2")
            .replace(",\"written\":[]", "");
        assert_ne!(v2, v3, "made a schema 2 sidecar");
        std::fs::write(sidecar_path(&output), v2).expect("old sidecar");

        let done = download(&url, &output).await.expect("download");
        assert_eq!(std::fs::read(&done).expect("output"), body);
        assert_eq!(names(tmp.path()), vec!["out.mp4"]);
    }
}

/// R-8: the scenarios the other modules don't reach, each checked against the
/// exact bytes served.
#[cfg(test)]
mod scenario_tests {
    use super::*;
    use crate::downloader::resume_guard::sidecar_path;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Answers every request with what `reply` makes of its head, then closes
    /// the connection. `None` keeps it open and silent.
    async fn serve(reply: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static) -> String {
        serve_paced(reply, Duration::ZERO, false).await
    }

    /// The same, sent in eight pieces `gap` apart; `hold` keeps the
    /// connection open afterwards instead of closing it.
    async fn serve_paced(
        reply: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static,
        gap: Duration,
        hold: bool,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let reply = Arc::clone(&reply);
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    let Some(bytes) = reply(&String::from_utf8_lossy(&head)) else {
                        return std::future::pending().await;
                    };
                    for piece in bytes.chunks(bytes.len().div_ceil(8).max(1)) {
                        let _ = socket.write_all(piece).await;
                        let _ = socket.flush().await;
                        tokio::time::sleep(gap).await;
                    }
                    if hold {
                        std::future::pending::<()>().await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });
        format!("http://{addr}/clip.mp4")
    }

    fn body(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    /// A whole-file answer from a server without Range support.
    fn whole(body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// The same without a length: chunked, `finished` or cut off mid-way.
    fn chunked(body: &[u8], finished: bool) -> Vec<u8> {
        let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n".to_vec();
        for piece in body.chunks(1000) {
            out.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
            out.extend_from_slice(piece);
            out.extend_from_slice(b"\r\n");
        }
        if finished {
            out.extend_from_slice(b"0\r\n\r\n");
        }
        out
    }

    /// The range `head` asks for, from a server that supports them.
    fn ranged(head: &str, body: &[u8]) -> Vec<u8> {
        let last = body.len() - 1;
        let (start, end) = head
            .lines()
            .find_map(|line| {
                let line = line.to_ascii_lowercase();
                let spec = line.strip_prefix("range: bytes=")?.trim().to_string();
                let (start, end) = spec.split_once('-')?;
                Some((start.parse().ok()?, end.parse().unwrap_or(last).min(last)))
            })
            .unwrap_or((0, last));
        let mut out = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            body.len(),
            end - start + 1
        )
        .into_bytes();
        out.extend_from_slice(&body[start..=end]);
        out
    }

    fn engine() -> DownloadEngine {
        DownloadEngine::new(DownloadConfig {
            segments: 4,
            retry_attempts: 1,
            retry_delay: Duration::from_millis(10),
            request_delay: Duration::ZERO,
            ..Default::default()
        })
    }

    /// A progress channel that is always read, as the queue reads it.
    fn progress() -> mpsc::Sender<DownloadProgress> {
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        tx
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn an_empty_file_is_saved_empty() {
        let url = serve(|_| Some(whole(b""))).await;
        let dir = tempfile::tempdir().unwrap();
        let saved = engine()
            .download(&url, &dir.path().join("clip.mp4"), progress())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"");
        assert_eq!(names(dir.path()), ["clip.mp4"]);
    }

    #[tokio::test]
    async fn a_chunked_file_is_saved_whole_or_not_at_all() {
        let served = body(300_000);
        let dir = tempfile::tempdir().unwrap();

        let all = served.clone();
        let url = serve(move |_| Some(chunked(&all, true))).await;
        let saved = engine()
            .download(&url, &dir.path().join("whole.mp4"), progress())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), served);

        // The same transfer ending early is a failure, not a shorter file.
        let cut = served.clone();
        let url = serve(move |_| Some(chunked(&cut[..150_000], false))).await;
        let result = engine()
            .download(&url, &dir.path().join("cut.mp4"), progress())
            .await;
        assert!(result.is_err(), "a cut transfer was reported complete");
        assert_eq!(names(dir.path()), ["whole.mp4"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_that_cannot_be_written_is_named_as_the_problem() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // root may write anywhere
        }
        let served = body(4096);
        let url = serve(move |_| Some(whole(&served))).await;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = engine()
            .download(&url, &locked.join("clip.mp4"), progress())
            .await;

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = format!("{:#}", result.unwrap_err());
        assert_eq!(
            crate::utils::classify_error(&error),
            crate::utils::ErrorKind::CannotWrite,
            "{error}"
        );
        assert!(names(&locked).is_empty(), "{:?}", names(&locked));
    }

    #[tokio::test]
    async fn a_damaged_resume_record_starts_the_download_over() {
        let served = body(2 * 1024 * 1024);
        let answer = served.clone();
        let url = serve(move |head| Some(ranged(head, &answer))).await;
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("clip.mp4");
        // What a crash while saving progress could leave: a download file of
        // the right size holding other bytes, and a record that can't be read.
        std::fs::write(merging_temp_path(&output), vec![0xEE; served.len()]).unwrap();
        std::fs::write(sidecar_path(&output), b"{\"url\": \"http").unwrap();

        let saved = engine().download(&url, &output, progress()).await.unwrap();

        assert!(std::fs::read(&saved).unwrap() == served, "bytes differ");
        assert_eq!(names(dir.path()), ["clip.mp4"]);
    }

    /// A reply that states no length ends when the connection closes, cut
    /// short or not. Where the first answer gave the size, it is held to it.
    #[tokio::test]
    async fn a_reply_without_a_length_is_held_to_the_size_first_given() {
        let served = body(300_000);
        let dir = tempfile::tempdir().unwrap();
        for (name, sent, whole_file) in [("whole.mp4", 300_000, true), ("cut.mp4", 150_000, false)]
        {
            let all = served.clone();
            let url = serve(move |head| {
                // The first request asks for one byte; this server ignores that.
                if head.to_ascii_lowercase().contains("range: bytes=0-0") {
                    return Some(whole(&all));
                }
                let mut reply =
                    b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nConnection: close\r\n\r\n"
                        .to_vec();
                reply.extend_from_slice(&all[..sent]);
                Some(reply)
            })
            .await;
            let result = engine()
                .download(&url, &dir.path().join(name), progress())
                .await;
            assert_eq!(result.is_ok(), whole_file, "{name}: {result:?}");
        }
        assert_eq!(std::fs::read(dir.path().join("whole.mp4")).unwrap(), served);
        assert_eq!(names(dir.path()), ["whole.mp4"]);
    }

    /// Nobody reading the progress must not end the transfer early and call
    /// what arrived so far the file.
    #[tokio::test]
    async fn a_download_whose_progress_nobody_reads_is_still_whole() {
        let served = body(300_000);
        let all = served.clone();
        let url = serve_paced(
            move |_| Some(whole(&all)),
            Duration::from_millis(300),
            false,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel(64);
        drop(rx);
        let saved = engine()
            .download(&url, &dir.path().join("clip.mp4"), tx)
            .await
            .unwrap();
        assert!(std::fs::read(&saved).unwrap() == served, "bytes differ");
    }

    /// A resume record whose counts run past their segments was not written
    /// by a download: trusting it would publish whatever the file holds.
    #[tokio::test]
    async fn a_resume_record_with_impossible_counts_starts_the_download_over() {
        let served = body(2 * 1024 * 1024);
        let answer = served.clone();
        let url = serve(move |head| Some(ranged(head, &answer))).await;
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("clip.mp4");
        let plan = calculate_segments(served.len() as u64, 4, &output);
        std::fs::write(merging_temp_path(&output), vec![0xEE; served.len()]).unwrap();
        write_sidecar(
            &sidecar_path(&output),
            &ResumeIdentity::new(&url, served.len() as u64, 4)
                .with_written(vec![u64::MAX; plan.len()]),
        )
        .await
        .unwrap();

        let saved = engine().download(&url, &output, progress()).await.unwrap();

        assert!(std::fs::read(&saved).unwrap() == served, "bytes differ");
        assert_eq!(names(dir.path()), ["clip.mp4"]);
    }

    /// Cancelling while bytes are arriving leaves the unfinished download
    /// file and its record, and nothing under the finished name.
    #[tokio::test]
    async fn a_download_cancelled_mid_transfer_leaves_no_finished_file() {
        let served = body(2 * 1024 * 1024);
        let answer = served.clone();
        let url = serve_paced(
            move |head| {
                let mut reply = ranged(head, &answer);
                if !head.to_ascii_lowercase().contains("range: bytes=0-0") {
                    // Half of what was promised, then silence.
                    reply.truncate(reply.len() - answer.len() / 2);
                }
                Some(reply)
            },
            Duration::ZERO,
            true,
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("clip.mp4");
        let engine = engine();
        let download = engine.download(&url, &output, progress());
        assert!(tokio::time::timeout(Duration::from_millis(2500), download)
            .await
            .is_err());
        let unfinished = [merging_temp_path(&output), sidecar_path(&output)]
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string());
        let left = names(dir.path());
        assert!(!left.is_empty(), "nothing had been written yet");
        assert!(
            left.iter().all(|name| unfinished.contains(name)),
            "{left:?}"
        );
    }

    #[tokio::test]
    async fn a_download_cancelled_before_the_server_answers_leaves_nothing() {
        let url = serve(|_| None).await;
        let dir = tempfile::tempdir().unwrap();
        let engine = engine();
        // Dropping the future is how the queue cancels.
        let output = dir.path().join("clip.mp4");
        let download = engine.download(&url, &output, progress());
        assert!(tokio::time::timeout(Duration::from_millis(300), download)
            .await
            .is_err());
        assert!(names(dir.path()).is_empty(), "{:?}", names(dir.path()));
    }
}
