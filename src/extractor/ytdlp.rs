//! yt-dlp wrapper for video extraction
//!
//! This module handles video information extraction using yt-dlp.
//! It supports both bundled yt-dlp (in macOS .app bundles) and system-installed yt-dlp.

use crate::extractor::models::{Format, VideoInfo};
use crate::extractor::traits::Extractor;
use crate::utils::error::RustloaderError;
use anyhow::Result;
use async_trait::async_trait;
use serde_json;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use tokio::process::Command as AsyncCommand;
use tracing::{debug, error, info, warn};

/// Upper bound for a single yt-dlp extraction subprocess. Generous so slow but
/// legitimate extractions (playlists, slow sites) don't false-fail — a
/// standalone YouTube extraction is ~6s, so this leaves ~10x headroom. A
/// constant for now; could be made configurable later.
const EXTRACTION_TIMEOUT: tokio::time::Duration = tokio::time::Duration::from_secs(60);

/// A private, empty directory created for this process, which every yt-dlp
/// run uses as its working directory.
///
/// yt-dlp loads `yt-dlp.conf` from its working directory, so starting it
/// wherever Rustloader was started (`cd ~/Downloads && rustloader <url>`) let
/// a downloaded file add options such as `--exec`. The user's own and the
/// system's yt-dlp configuration are not affected.
///
/// It is checked before every use: a temp cleaner may delete it while
/// Rustloader runs, and in a shared `/tmp` another user could then create a
/// directory with the same name. Anything that isn't the directory created
/// here is replaced by a new one.
fn ytdlp_work_dir() -> Option<PathBuf> {
    static DIR: Mutex<Option<WorkDir>> = Mutex::new(None);
    let mut dir = DIR.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if !dir.as_ref().is_some_and(WorkDir::is_intact) {
        *dir = WorkDir::create();
    }
    dir.as_ref().map(|d| d.path.clone())
}

struct WorkDir {
    path: PathBuf,
    /// Device and inode at creation, so a look-alike is told apart.
    #[cfg(unix)]
    id: (u64, u64),
}

impl WorkDir {
    fn create() -> Option<Self> {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).ok()?;
        let name: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("rustloader-yt-dlp-{name}"));
        // Only Unix sets a mode on it.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // `create` fails if anything already exists there, so the directory
        // is new and only ours.
        builder.create(&path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(&path).ok()?;
            Some(Self {
                path,
                id: (meta.dev(), meta.ino()),
            })
        }
        #[cfg(not(unix))]
        Some(Self { path })
    }

    fn is_intact(&self) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(&self.path) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            meta.is_dir()
                && (meta.dev(), meta.ino()) == self.id
                && meta.permissions().mode() & 0o777 == 0o700
        }
        #[cfg(not(unix))]
        meta.is_dir()
    }
}

/// Keep `cmd`, a yt-dlp invocation, away from configuration files other
/// people's content could have placed: run it from [`ytdlp_work_dir`], or,
/// if that can't be created, skip every config file (`--ignore-config`).
/// Call before adding any other argument.
pub fn isolate_ytdlp(cmd: &mut AsyncCommand) {
    match ytdlp_work_dir() {
        Some(dir) => {
            cmd.current_dir(dir);
        }
        None => {
            cmd.arg("--ignore-config");
        }
    }
}

/// Run a prepared yt-dlp command and capture its output, bounded by
/// [`EXTRACTION_TIMEOUT`]. See [`run_bounded`] for the mechanism.
async fn run_ytdlp_bounded(cmd: AsyncCommand) -> Result<std::process::Output> {
    run_bounded(cmd, EXTRACTION_TIMEOUT).await
}

/// Run `cmd` to completion capturing its output, but no longer than `limit`. On
/// overrun the child is killed (`kill_on_drop` fires when the timed-out future
/// is dropped) and a clear error is returned — so a stalled extraction (e.g. a
/// contended browser-cookie read that never returns) fails cleanly and
/// recoverably instead of hanging the extraction task forever and letting
/// retries pile up orphaned processes.
async fn run_bounded(
    mut cmd: AsyncCommand,
    limit: tokio::time::Duration,
) -> Result<std::process::Output> {
    cmd.kill_on_drop(true);
    match tokio::time::timeout(limit, cmd.output()).await {
        Ok(result) => result.map_err(|e| anyhow::anyhow!("could not start yt-dlp: {e}")),
        Err(_) => {
            // Log it: the error otherwise only surfaces to the GUI, so a timeout
            // would be invisible to anyone reading the logs.
            warn!(
                "yt-dlp extraction exceeded {}s — killing the subprocess",
                limit.as_secs()
            );
            Err(anyhow::anyhow!(
                "yt-dlp extraction timed out after {}s (subprocess killed)",
                limit.as_secs()
            ))
        }
    }
}

/// Main video extractor using yt-dlp
pub struct YtDlpExtractor {
    ytdlp_path: PathBuf,
    cookies: crate::utils::CookieConfig,
}

impl YtDlpExtractor {
    /// Initialize extractor and verify yt-dlp availability
    ///
    /// Search order:
    /// 1. Bundled yt-dlp (inside .app bundle for macOS)
    /// 2. System PATH
    /// 3. Common installation paths (Homebrew, etc.)
    pub fn new() -> Result<Self> {
        let ytdlp_path = match find_ytdlp() {
            Some(path) => {
                info!("Found yt-dlp at: {}", path.display());
                path
            }
            None => {
                error!("yt-dlp not found anywhere!");
                return Err(RustloaderError::YtDlpNotFound.into());
            }
        };

        Ok(Self {
            ytdlp_path,
            cookies: crate::utils::CookieConfig::default(),
        })
    }

    /// Point the extractor at a stub binary, so tests can drive the real
    /// subprocess path without a yt-dlp install. Mirrors the engine's
    /// `with_ytdlp_program` seam.
    ///
    /// unix-gated with its callers: the stubs are shell scripts, and on
    /// Windows an unused `#[cfg(test)]` item is a dead_code warning, which
    /// `clippy -D warnings` turns into a CI failure.
    #[cfg(all(test, unix))]
    fn with_ytdlp_path(path: PathBuf) -> Self {
        Self {
            ytdlp_path: path,
            cookies: crate::utils::CookieConfig::default(),
        }
    }

    /// Set the cookie source applied to every yt-dlp invocation (extraction,
    /// playlist, search, direct-URL). Used so authenticated sites like YouTube
    /// can extract when configured via CLI flag, GUI setting, or config.
    pub fn with_cookies(mut self, cookies: crate::utils::CookieConfig) -> Self {
        self.cookies = cookies;
        self
    }

    /// Extract video information without downloading
    /// Uses: yt-dlp --dump-json --no-download
    pub async fn extract_info_impl(&self, url: &str) -> Result<VideoInfo> {
        debug!("Extracting video info for URL: {}", url);

        let mut cmd = AsyncCommand::new(&self.ytdlp_path);
        isolate_ytdlp(&mut cmd);
        cmd.args(self.cookies.to_args())
            .arg("--dump-json")
            .arg("--no-download")
            // A URL that names both a video and a playlist (the shape you get
            // from copying the address bar while watching from a playlist) is
            // a request for THAT video. Without this, yt-dlp walks the whole
            // playlist: it emits one JSON object per entry — which this
            // function cannot parse — after spending the extraction timeout
            // resolving every one of them.
            .arg("--no-playlist")
            .arg("--no-warnings")
            // Everything after `--` is a URL, never an option.
            .arg("--")
            .arg(url);
        let output = run_ytdlp_bounded(cmd).await?;

        if !output.status.success() {
            let error_msg = String::from_utf8_lossy(&output.stderr);
            error!("yt-dlp extraction failed: {}", error_msg);
            return Err(RustloaderError::ExtractionError(error_msg.to_string()).into());
        }

        // `--dump-json` is one JSON object PER LINE, so the whole buffer is
        // only valid JSON when there is exactly one entry. Parsing it wholesale
        // turned a pure-playlist URL into a serde "trailing characters" error,
        // which the friendly-error mapper could only render as the generic
        // "Unable to process this URL".
        let json_str = String::from_utf8(output.stdout)?;
        let mut entries = json_str.lines().filter(|line| !line.trim().is_empty());

        let Some(first) = entries.next() else {
            return Err(RustloaderError::ExtractionError(
                "yt-dlp returned no video information for this URL".to_string(),
            )
            .into());
        };
        if entries.next().is_some() {
            return Err(RustloaderError::ExtractionError(
                "This URL is a playlist, not a single video".to_string(),
            )
            .into());
        }

        let mut video_info: VideoInfo = serde_json::from_str(first)?;
        video_info.normalize_url();

        Ok(video_info)
    }

    /// Extract playlist information
    /// Uses: yt-dlp --flat-playlist --dump-json
    pub async fn extract_playlist_impl(&self, url: &str) -> Result<Vec<VideoInfo>> {
        debug!("Extracting playlist info for URL: {}", url);

        let mut cmd = AsyncCommand::new(&self.ytdlp_path);
        isolate_ytdlp(&mut cmd);
        cmd.args(self.cookies.to_args())
            .arg("--flat-playlist")
            .arg("--dump-json")
            .arg("--no-warnings")
            .arg("--")
            .arg(url);
        let output = run_ytdlp_bounded(cmd).await?;

        if !output.status.success() {
            let error_msg = String::from_utf8_lossy(&output.stderr);
            error!("yt-dlp playlist extraction failed: {}", error_msg);
            return Err(RustloaderError::ExtractionError(error_msg.to_string()).into());
        }

        let json_str = String::from_utf8(output.stdout)?;
        let lines = json_str.lines();
        let mut videos = Vec::new();

        for line in lines {
            if line.trim().is_empty() {
                continue;
            }

            match serde_json::from_str::<VideoInfo>(line) {
                Ok(mut video) => {
                    video.normalize_url();
                    videos.push(video);
                }
                Err(e) => {
                    error!("Failed to parse video info: {}", e);
                    // Continue with other videos
                }
            }
        }

        Ok(videos)
    }

    /// Get available formats for a video
    pub async fn get_formats_impl(&self, url: &str) -> Result<Vec<Format>> {
        let video_info = self.extract_info_impl(url).await?;
        Ok(video_info.formats)
    }

    /// Search videos (YouTube)
    /// Uses: yt-dlp "ytsearch{count}:{query}"
    pub async fn search(&self, query: &str, count: usize) -> Result<Vec<VideoInfo>> {
        debug!("Searching for: {} (count: {})", query, count);

        let search_query = format!("ytsearch{}:{}", count, query);

        let mut cmd = AsyncCommand::new(&self.ytdlp_path);
        isolate_ytdlp(&mut cmd);
        cmd.args(self.cookies.to_args())
            .arg("--dump-json")
            .arg("--no-warnings")
            .arg("--")
            .arg(search_query);
        let output = run_ytdlp_bounded(cmd).await?;

        if !output.status.success() {
            let error_msg = String::from_utf8_lossy(&output.stderr);
            error!("yt-dlp search failed: {}", error_msg);
            return Err(RustloaderError::ExtractionError(error_msg.to_string()).into());
        }

        let json_str = String::from_utf8(output.stdout)?;
        let mut video_info: VideoInfo = serde_json::from_str(&json_str)?;
        video_info.normalize_url();

        Ok(vec![video_info])
    }

    /// Get direct download URL for a video with specific format
    pub async fn get_direct_url_impl(&self, url: &str, format_id: &str) -> Result<String> {
        debug!("Getting direct URL for format {} from {}", format_id, url);

        let mut cmd = AsyncCommand::new(&self.ytdlp_path);
        isolate_ytdlp(&mut cmd);
        cmd.args(self.cookies.to_args())
            .arg("-f")
            .arg(format_id)
            .arg("-g")
            .arg("--no-warnings")
            .arg("--")
            .arg(url);
        let output = run_ytdlp_bounded(cmd).await?;

        if !output.status.success() {
            let error_msg = String::from_utf8_lossy(&output.stderr);
            error!("Failed to get direct URL: {}", error_msg);
            return Err(RustloaderError::ExtractionError(error_msg.to_string()).into());
        }

        let url_str = String::from_utf8(output.stdout)?.trim().to_string();
        Ok(url_str)
    }

    pub fn ytdlp_path(&self) -> &PathBuf {
        &self.ytdlp_path
    }
}

#[async_trait]
impl Extractor for YtDlpExtractor {
    fn id(&self) -> &'static str {
        "yt-dlp"
    }

    fn supports(&self, _url: &str) -> bool {
        // yt-dlp supports almost everything, so we return true as a fallback
        // The HybridExtractor will prioritize other extractors first
        true
    }

    async fn extract_info(&self, url: &str) -> Result<VideoInfo> {
        self.extract_info_impl(url).await
    }

    async fn extract_playlist(&self, url: &str) -> Result<Vec<VideoInfo>> {
        self.extract_playlist_impl(url).await
    }

    async fn get_formats(&self, url: &str) -> Result<Vec<Format>> {
        self.get_formats_impl(url).await
    }

    async fn get_direct_url(&self, url: &str, format_id: &str) -> Result<String> {
        self.get_direct_url_impl(url, format_id).await
    }
}

impl Default for YtDlpExtractor {
    fn default() -> Self {
        Self::new().expect("Failed to initialize YtDlpExtractor")
    }
}

// ============================================================
// yt-dlp Detection Functions
// ============================================================

// ============================================================
// yt-dlp Detection Functions
// ============================================================

/// Find yt-dlp binary using platform abstraction
pub fn find_ytdlp() -> Option<PathBuf> {
    if let Some(path) = crate::utils::platform::ytdlp_path() {
        // yt-dlp runs from a private working directory, so a relative path
        // (from a relative PATH entry) is resolved against ours first.
        if path.is_relative() && path.components().count() > 1 {
            return Some(std::path::absolute(&path).unwrap_or(path));
        }
        return Some(path);
    }

    // Fallback: Check common paths (legacy/development support)
    // Only keeping platform-agnostic or strictly necessary fallbacks if "which" fails
    // but typically platform::ytdlp_path covering 'which' is sufficient.
    // We can keep a minimal fallback if desired, or just return None.

    // Attempt manual common paths check if system PATH lookup failed via 'which'
    find_in_common_paths()
}

/// Find yt-dlp in common installation paths as a last resort
fn find_in_common_paths() -> Option<PathBuf> {
    let common_paths = if cfg!(target_os = "macos") {
        vec![
            "/opt/homebrew/bin/yt-dlp",
            "/usr/local/bin/yt-dlp",
            "/usr/bin/yt-dlp",
            "~/.local/bin/yt-dlp",
        ]
    } else if cfg!(target_os = "linux") {
        vec![
            "/usr/bin/yt-dlp",
            "/usr/local/bin/yt-dlp",
            "~/.local/bin/yt-dlp",
            "/snap/bin/yt-dlp",
        ]
    } else {
        vec![]
    };

    for path_str in common_paths {
        // Expand ~ to home directory
        let expanded = if path_str.starts_with("~") {
            if let Some(home) = dirs::home_dir() {
                home.join(&path_str[2..])
            } else {
                PathBuf::from(path_str)
            }
        } else {
            PathBuf::from(path_str)
        };

        if expanded.exists() {
            return Some(expanded);
        }
    }

    None
}

/// Create a Command for yt-dlp with the correct path
pub fn ytdlp_command() -> Option<Command> {
    let ytdlp_path = find_ytdlp()?;
    Some(Command::new(ytdlp_path))
}

/// Find an externally-installed `aria2c` binary (system `PATH`, then common
/// install locations). Unlike `find_ytdlp`, this deliberately has **no**
/// bundled/adjacent-to-executable/app-bundle check — aria2c is GPL-2.0 and
/// must never be bundled with the distribution (I-9 /
/// `adr/0002-external-subprocess-no-gpl-bundling.md`). This only ever finds
/// an aria2c the user installed themselves.
pub fn find_aria2c() -> Option<PathBuf> {
    if let Ok(path) = which::which("aria2c") {
        return Some(path);
    }

    find_aria2c_in_common_paths()
}

/// Find aria2c in common installation paths as a last resort, mirroring
/// [`find_in_common_paths`] for yt-dlp.
fn find_aria2c_in_common_paths() -> Option<PathBuf> {
    let common_paths = if cfg!(target_os = "macos") {
        vec![
            "/opt/homebrew/bin/aria2c",
            "/usr/local/bin/aria2c",
            "/usr/bin/aria2c",
        ]
    } else if cfg!(target_os = "linux") {
        vec![
            "/usr/bin/aria2c",
            "/usr/local/bin/aria2c",
            "/snap/bin/aria2c",
        ]
    } else {
        vec![]
    };

    for path_str in common_paths {
        let path = PathBuf::from(path_str);
        if path.exists() {
            return Some(path);
        }
    }

    None
}

// ============================================================
// Tests
// ============================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_ytdlp() {
        let result = find_ytdlp();
        println!("yt-dlp found at: {:?}", result);
        // Don't assert - yt-dlp might not be installed in CI
    }

    // The timeout tests use unix shell tools (`sh`/`sleep`) that aren't present
    // on the Windows runner. The bounded-run mechanism itself (tokio timeout +
    // kill_on_drop) is platform-agnostic; these just exercise it on unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn run_bounded_times_out_and_kills_child() {
        use tokio::time::Duration;
        // The child would create a marker after 2s; with a 300ms bound it must
        // be killed first, so the marker is never created (proves no orphan
        // completed its work) and we return promptly with a timeout error.
        let marker =
            std::env::temp_dir().join(format!("rl-timeout-test-{}.marker", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let mut cmd = AsyncCommand::new("sh");
        cmd.arg("-c")
            .arg(format!("sleep 2; : > '{}'", marker.display()));

        let start = std::time::Instant::now();
        let res = run_bounded(cmd, Duration::from_millis(300)).await;
        let elapsed = start.elapsed();

        assert!(res.is_err(), "a stalled command must return an error");
        assert!(
            res.unwrap_err().to_string().contains("timed out"),
            "error should say it timed out"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "must return promptly, not wait for the child (took {elapsed:?})"
        );
        // Allow time for any (wrongly-surviving) child to reach its marker write.
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert!(
            !marker.exists(),
            "child must have been killed before creating the marker (no orphan)"
        );
        let _ = std::fs::remove_file(&marker);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_bounded_returns_fast_command_output() {
        use tokio::time::Duration;
        // A quick command completes normally well within the bound.
        let mut cmd = AsyncCommand::new("echo");
        cmd.arg("hello");
        let out = run_bounded(cmd, Duration::from_secs(5))
            .await
            .expect("a fast command must succeed within the timeout");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
    }

    #[test]
    fn test_find_in_common_paths() {
        let result = find_in_common_paths();
        println!("Common path yt-dlp: {:?}", result);
    }

    #[test]
    fn test_find_aria2c() {
        let result = find_aria2c();
        println!("aria2c found at: {:?}", result);
        // Don't assert - aria2c might not be installed in CI.
    }

    #[test]
    fn test_ytdlp_command() {
        if let Some(mut cmd) = ytdlp_command() {
            let output = cmd.arg("--version").output();
            if let Ok(out) = output {
                println!("yt-dlp version: {}", String::from_utf8_lossy(&out.stdout));
            }
        }
    }
}

// ============================================================
// PLAYLIST-URL EXTRACTION
// `--dump-json` prints one JSON object PER LINE. extract_info
// parsed the whole buffer as a single object, so any URL that
// resolved to more than one entry died with a serde error that
// surfaced as the generic "Unable to process this URL".
// ============================================================

#[cfg(all(test, unix))]
mod playlist_tests {
    use super::*;

    /// Stub yt-dlp: prints `stdout_body`, plus the args it was given to a
    /// side file so a test can assert on the command line.
    fn stub(dir: &std::path::Path, name: &str, stdout_body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        let args_file = dir.join("args.txt");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > {args}\ncat <<'JSON'\n{body}\nJSON\n",
                args = args_file.display(),
                body = stdout_body
            ),
        )
        .expect("write stub");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    const ONE_VIDEO: &str =
        r#"{"id":"abc","title":"Single video","webpage_url":"https://example.com/watch?v=abc"}"#;

    #[tokio::test]
    async fn a_single_video_still_extracts() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let extractor = YtDlpExtractor::with_ytdlp_path(stub(tmp.path(), "one.sh", ONE_VIDEO));

        let info = extractor
            .extract_info_impl("https://example.com/watch?v=abc")
            .await
            .expect("a single-entry dump must parse");

        assert_eq!(info.title, "Single video");
    }

    #[tokio::test]
    async fn a_multi_entry_dump_says_playlist_instead_of_failing_to_parse() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let two = format!(
            "{ONE_VIDEO}\n{}",
            r#"{"id":"def","title":"Second video","webpage_url":"https://example.com/watch?v=def"}"#
        );
        let extractor = YtDlpExtractor::with_ytdlp_path(stub(tmp.path(), "many.sh", &two));

        let err = extractor
            .extract_info_impl("https://example.com/playlist?list=xyz")
            .await
            .expect_err("a playlist must not be silently treated as one video")
            .to_string();

        assert!(
            err.to_lowercase().contains("playlist"),
            "the error must name the real cause, got: {err}"
        );
        assert!(
            crate::utils::make_error_user_friendly(&err)
                .to_lowercase()
                .contains("playlist"),
            "and it must survive the friendly-error mapper"
        );
    }

    #[tokio::test]
    async fn extraction_asks_yt_dlp_for_the_single_video() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let extractor = YtDlpExtractor::with_ytdlp_path(stub(tmp.path(), "args.sh", ONE_VIDEO));

        extractor
            .extract_info_impl("https://example.com/watch?v=abc&list=xyz")
            .await
            .expect("stub always succeeds");

        let args = std::fs::read_to_string(tmp.path().join("args.txt")).expect("args recorded");
        assert!(
            args.lines().any(|a| a == "--no-playlist"),
            "a video+playlist URL must be extracted as the video, got: {args:?}"
        );
    }
}

// ============================================================
// yt-dlp ISOLATION
// yt-dlp loads `yt-dlp.conf` from its working directory and reads anything
// before `--` as options. Rustloader used to start it in its own working
// directory and to pass the URL without `--`.
// ============================================================

#[cfg(all(test, unix))]
mod isolation_tests {
    use super::*;
    use std::path::Path;

    const ONE_VIDEO: &str =
        r#"{"id":"abc","title":"Single video","webpage_url":"https://example.com/watch?v=abc"}"#;

    /// Stub yt-dlp that records its working directory, what that directory
    /// contains and its arguments, then prints one video.
    fn recording_stub(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("recording-yt-dlp.sh");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\npwd -P > {d}/cwd.txt\nls -A > {d}/listing.txt\n\
                 printf '%s\\n' \"$@\" > {d}/args.txt\ncat <<'JSON'\n{ONE_VIDEO}\nJSON\n",
                d = dir.display()
            ),
        )
        .expect("write stub");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    fn recorded(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).expect("stub ran")
    }

    #[tokio::test]
    async fn ytdlp_runs_in_a_private_empty_directory() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let extractor = YtDlpExtractor::with_ytdlp_path(recording_stub(tmp.path()));

        extractor
            .extract_info_impl("https://example.com/watch?v=abc")
            .await
            .expect("extract");

        let cwd = PathBuf::from(recorded(tmp.path(), "cwd.txt").trim());
        let ours = std::env::current_dir()
            .expect("cwd")
            .canonicalize()
            .expect("canon");
        assert_ne!(
            cwd, ours,
            "yt-dlp must not run in Rustloader's working directory"
        );
        assert!(
            cwd.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rustloader-yt-dlp-")),
            "{cwd:?}"
        );
        assert_eq!(
            recorded(tmp.path(), "listing.txt").trim(),
            "",
            "nothing in yt-dlp's working directory can be loaded as config"
        );
        let mode = std::fs::metadata(&cwd).expect("stat").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    /// A temp cleaner removes the directory and something else takes its
    /// name: the next yt-dlp run must get a fresh directory of its own.
    #[test]
    fn a_replaced_work_directory_is_not_reused() {
        // A WorkDir of its own: the shared one is in use by other tests.
        let dir = WorkDir::create().expect("work dir");
        assert!(dir.is_intact());

        std::fs::remove_dir(&dir.path).expect("remove");
        std::fs::create_dir(&dir.path).expect("look-alike with the same name");
        assert!(
            !dir.is_intact(),
            "a directory created by someone else is not ours"
        );

        std::fs::remove_dir(&dir.path).expect("clean up");
        assert!(!dir.is_intact(), "a missing directory is not reused");
    }

    /// Whatever the user pastes, yt-dlp reads it as a URL, not as options.
    #[tokio::test]
    async fn an_option_shaped_url_reaches_ytdlp_after_the_end_of_options() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let extractor = YtDlpExtractor::with_ytdlp_path(recording_stub(tmp.path()));
        let hostile = "--exec=touch pwned";

        let _ = extractor.extract_info_impl(hostile).await;

        let args = recorded(tmp.path(), "args.txt");
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args[args.len() - 2..], ["--", hostile]);
    }
}
