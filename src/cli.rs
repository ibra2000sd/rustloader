//! Command-line interface for headless downloads.
//!
//! The CLI is a thin front-end over Rustloader's existing engine: it parses
//! ergonomic flags (ported from the legacy `rustloader2` CLI surface,
//! `src/cli.rs` in that repo) and drives the same [`DownloadEngine`] /
//! [`HybridExtractor`] the GUI uses. It deliberately does **not** implement its
//! own download logic — every flag maps onto options consumed by the existing
//! engine yt-dlp path (see [`crate::downloader::build_ytdlp_args`]).
//!
//! With no URL the binary launches the GUI (see `main.rs`); when a URL is
//! supplied it runs a single headless download.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;

use crate::downloader::{
    build_ytdlp_args, ytdlp_output_template, DownloadEngine, DownloadProgress, YtDlpOptions,
};
use crate::extractor::ytdlp::find_aria2c;
use crate::extractor::{HybridExtractor, YtDlpExtractor};
use crate::utils;

/// Rustloader entry arguments (GUI by default, CLI when a URL is given).
#[derive(Parser, Debug, Default)]
#[command(
    name = "rustloader",
    version = crate::utils::version::describe_static(),
    about = "High-performance video downloader (GUI by default; CLI when a URL is given)"
)]
pub struct Cli {
    /// URL of the video to download. If omitted, the GUI is launched.
    pub url: Option<String>,

    /// Maximum video quality / height.
    #[arg(short = 'q', long, value_parser = ["480", "720", "1080"])]
    pub quality: Option<String>,

    /// Output type: `mp4` (video remuxed into MP4; needs ffmpeg) or `mp3`
    /// (audio only). Without it, video keeps the source's container.
    #[arg(short = 'f', long, value_parser = ["mp4", "mp3"])]
    pub format: Option<String>,

    /// Start time of a clip section (e.g. 00:01:00).
    #[arg(short = 's', long)]
    pub start_time: Option<String>,

    /// End time of a clip section (e.g. 00:02:00).
    #[arg(short = 'e', long)]
    pub end_time: Option<String>,

    /// Download subtitles if available.
    #[arg(long = "subs")]
    pub subs: bool,

    /// Download the entire playlist instead of a single video.
    #[arg(short = 'p', long)]
    pub playlist: bool,

    /// Directory to save into (defaults to the system Downloads folder).
    #[arg(short = 'o', long)]
    pub output_dir: Option<PathBuf>,

    /// Audio bitrate for extracted audio (e.g. 128K).
    #[arg(long)]
    pub bitrate: Option<String>,

    /// Print the resolved download plan (engine + yt-dlp args) and exit without
    /// downloading. Useful for scripting and tests; performs no network I/O.
    #[arg(long)]
    pub dry_run: bool,

    /// Legacy alias for a single headless download (kept for backwards compat).
    #[arg(long, hide = true)]
    pub test_download: Option<String>,

    /// Read cookies from this browser for sites that require authentication
    /// (e.g. YouTube's "Sign in to confirm you're not a bot"). One of:
    /// chrome, firefox, safari, edge, brave, chromium, opera, vivaldi.
    #[arg(long = "cookies-from-browser", value_name = "BROWSER")]
    pub cookies_from_browser: Option<String>,

    /// Path to a Netscape-format cookies.txt file passed to yt-dlp via
    /// `--cookies`.
    #[arg(long = "cookies", value_name = "FILE")]
    pub cookies_file: Option<PathBuf>,

    /// DISABLED (has no effect): every released `aria2c`, 1.37.0 and
    /// earlier, accepts TLS certificates issued for other purposes
    /// (CVE-2026-8367), so downloads always use yt-dlp's own downloader.
    /// Accepted so existing scripts keep working; a warning is printed.
    #[arg(long = "experimental-aria2c")]
    pub experimental_aria2c: bool,
}

impl Cli {
    /// The URL to download, if the binary was invoked in CLI mode.
    pub fn target_url(&self) -> Option<&str> {
        self.url.as_deref().or(self.test_download.as_deref())
    }

    /// Cookie configuration derived from `--cookies-from-browser` / `--cookies`.
    pub fn cookie_config(&self) -> crate::utils::CookieConfig {
        crate::utils::CookieConfig::new(
            self.cookies_from_browser.clone(),
            self.cookies_file.clone(),
        )
    }

    /// True when the binary should run a headless download rather than the GUI.
    pub fn is_cli_mode(&self) -> bool {
        self.target_url().is_some()
    }

    /// Translate the parsed flags into engine-level yt-dlp options.
    pub fn to_ytdlp_options(&self) -> YtDlpOptions {
        let audio_only = self.format.as_deref() == Some("mp3");
        YtDlpOptions {
            quality: self.quality.as_deref().and_then(|q| q.parse::<u32>().ok()),
            // The CLI's format choice is the `quality`/`audio_only` knobs;
            // the verbatim selector override is the queue path's (PageFallback).
            format_spec: None,
            // AUD-07: `-f mp4` asks for an MP4 file, so remux into one, as
            // the GUI's MP4 choice does; otherwise sites often deliver WebM.
            remux_video: (self.format.as_deref() == Some("mp4")).then(|| "mp4".to_string()),
            audio_only,
            audio_format: if audio_only {
                Some("mp3".to_string())
            } else {
                None
            },
            subtitles: self.subs,
            playlist: self.playlist,
            start_time: self.start_time.clone(),
            end_time: self.end_time.clone(),
            audio_bitrate: self.bitrate.clone(),
            cookies: self.cookie_config(),
            // AUD-10: --experimental-aria2c is ignored until an aria2 release
            // fixes CVE-2026-8367; `run` warns when it is given.
            use_aria2c: false,
            // The per-download unsafe-TLS opt-in is a GUI surface only in
            // this PR; the CLI has no flag for it.
            no_check_certificates: false,
        }
    }

    /// Compute the output path for a download given a resolved title.
    ///
    /// Playlists are handed a yt-dlp output template so each entry is named by
    /// yt-dlp; single videos get a sanitized `<title>.<ext>` file.
    ///
    /// The extension here is **provisional** — a mode-derived guess made
    /// before anything is fetched. The engine finalizes it from the actual
    /// content (probe `Content-Type` / URL extension on the native path,
    /// yt-dlp's real container on the yt-dlp path) and
    /// [`DownloadEngine::download`] returns the path the file was really
    /// saved under.
    pub fn output_path(&self, title: &str) -> PathBuf {
        let dir = self
            .output_dir
            .clone()
            .unwrap_or_else(utils::get_downloads_dir);
        if self.playlist {
            return dir.join("%(title)s.%(ext)s");
        }
        let ext = if self.format.as_deref() == Some("mp3") {
            "mp3"
        } else {
            "mp4"
        };
        dir.join(format!("{}.{}", sanitize_filename(title), ext))
    }

    /// A heads-up note when yt-dlp-only options (`-q`, `-f mp3`, `--subs`, clip
    /// section) are set but `url` is a direct media file — which the engine
    /// downloads as-is, ignoring those options. Returns `None` when the URL
    /// routes through yt-dlp (which honors them) or no such options are set.
    pub fn ignored_options_note(&self, url: &str) -> Option<String> {
        let has_ytdlp_only = self.quality.is_some()
            || self.format.as_deref() == Some("mp3")
            || self.subs
            || self.start_time.is_some()
            || self.end_time.is_some();
        if !has_ytdlp_only {
            return None;
        }

        let lower = url.to_lowercase();
        // The engine routes these through yt-dlp, which honors the options.
        if lower.contains("youtube.com/watch")
            || lower.contains("youtu.be/")
            || lower.contains(".m3u8")
            || lower.contains("/manifest")
            || lower.contains("playlist")
        {
            return None;
        }

        // A direct media-file URL is downloaded as-is by the engine.
        const MEDIA_EXTS: [&str; 9] = [
            ".mp4", ".mkv", ".webm", ".m4a", ".mp3", ".mov", ".avi", ".flv", ".ogg",
        ];
        let path = lower.split(['?', '#']).next().unwrap_or(&lower);
        if MEDIA_EXTS.iter().any(|e| path.ends_with(e)) {
            Some(
                "-q/-f/--subs/section flags apply to streaming-site downloads (yt-dlp); this \
                 looks like a direct file URL, which is downloaded as-is and ignores them."
                    .to_string(),
            )
        } else {
            None
        }
    }
}

/// Sanitize a video title into a safe single-path-component filename.
pub fn sanitize_filename(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if c.is_control() => '_',
            // yt-dlp expands `%(field)s`, `%VAR%` and `$VAR` in the literal
            // part of its output template, where this title ends up; the
            // full-width forms look the same and mean nothing to it.
            '%' => '％',
            '$' => '＄',
            c => c,
        })
        .collect();
    // Dots and spaces together, so ". .zshrc" can't come out as ".zshrc".
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        "rustloader_download".to_string()
    } else {
        trimmed.chars().take(180).collect()
    }
}

/// Whether a download error string denotes a LOCAL filesystem/output problem
/// (a missing or unwritable output directory, a write failure) rather than a
/// network or site problem. Such errors are shown to the user verbatim instead
/// of being flattened to the generic "Unable to process this URL" (B-DL-007).
fn is_local_output_error(raw: &str) -> bool {
    let e = raw.to_ascii_lowercase();
    e.contains("output directory")
        || e.contains("could not write")
        || e.contains("permission denied")
        || e.contains("no such file or directory")
        || e.contains("read-only file system")
        || e.contains("no space left")
        || e.contains("not enough disk space")
}

/// Run a single headless download (or print the plan when `--dry-run`).
///
/// This drives A's existing engine: it builds the same [`HybridExtractor`] the
/// backend uses and calls [`DownloadEngine::download`].
pub async fn run(cli: &Cli) -> Result<()> {
    let url = cli
        .target_url()
        .context("no URL provided for CLI download")?
        .to_string();
    // Torrents need the window: what they hold is shown before anything is
    // fetched, and the command line has no such step.
    if crate::gui::app::torrent_source(&url).is_some() {
        anyhow::bail!(
            "Magnet links and .torrent files are downloaded in the Rustloader window: open \
             Rustloader and paste the link, or open the file with it. The command line \
             downloads web links only."
        );
    }
    let options = cli.to_ytdlp_options();
    if cli.experimental_aria2c {
        eprintln!(
            "warning: --experimental-aria2c is disabled and has no effect: every released \
             aria2c (1.37.0 and earlier) accepts TLS certificates issued for other purposes \
             (CVE-2026-8367). Downloading with yt-dlp's own downloader."
        );
    }

    // `--dry-run` resolves the plan without any network I/O. It uses the same
    // argument builder the engine uses, proving the flags reach A's engine path.
    if cli.dry_run {
        let output_path = cli.output_path("video");
        // Same decisions the real download path (`download_via_ytdlp`) makes
        // — including the `%(ext)s` output template that lets yt-dlp name the
        // file by its real container — so the printed plan is honest about
        // what will actually run.
        let aria2c_available = options.use_aria2c && find_aria2c().is_some();
        let output_template = ytdlp_output_template(&output_path);
        let args = build_ytdlp_args(&options, &url, &output_template, aria2c_available);
        println!("rustloader dry-run plan:");
        println!("  url:    {url}");
        println!("  output: {output_template}");
        println!("  engine: DownloadEngine::download (yt-dlp path)");
        println!("  yt-dlp: yt-dlp {}", args.join(" "));
        return Ok(());
    }

    // Build the same hybrid extractor the backend uses: native extractors with
    // a yt-dlp fallback.
    let ytdlp = Arc::new(
        YtDlpExtractor::new()
            .context("failed to initialise yt-dlp extractor")?
            .with_cookies(cli.cookie_config()),
    );
    let extractor = HybridExtractor::new(Vec::new(), ytdlp);

    // Configure the existing engine with the CLI-derived options.
    let engine = DownloadEngine::default().with_ytdlp_options(options);

    // Resolve a title for the output filename (best-effort; playlists skip this
    // and let yt-dlp name each entry via the output template). A direct file
    // is named from its URL: starting yt-dlp only to learn that costs seconds.
    let title = if cli.playlist {
        "playlist".to_string()
    } else if let Some(title) = engine.direct_download_title(&url).await {
        title
    } else {
        match extractor.extract_info(&url).await {
            Ok(info) => info.title,
            Err(e) => {
                tracing::warn!("Could not extract video info ({e}); using a generic filename");
                "rustloader_download".to_string()
            }
        }
    };
    let output_path = cli.output_path(&title);

    // Heads-up rather than silent no-op: -q/-f/--subs/section flags only affect
    // the yt-dlp (streaming-site) path; a direct media-file URL is downloaded
    // as-is and ignores them.
    if let Some(note) = cli.ignored_options_note(&url) {
        eprintln!("⚠️  {note}");
    }

    let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel::<DownloadProgress>(100);
    tokio::spawn(async move {
        while let Some(p) = progress_rx.recv().await {
            println!(
                "Progress: {:.1}%  {:.2} MB/s  [{:?}]",
                p.percentage() * 100.0,
                p.speed / 1024.0 / 1024.0,
                p.status
            );
        }
    });

    println!("Downloading {url} -> {}", output_path.display());
    let final_path = engine
        .download(&url, &output_path, progress_tx)
        .await
        .map_err(|e| {
            // Keep the raw error in the logs; show the user a friendly message.
            tracing::debug!("download failed (raw): {e:#}");
            let raw = e.to_string();
            // A local filesystem/output problem is the user's environment, not a
            // bad URL — surface it truthfully instead of "Unable to process this
            // URL" (B-DL-007). The generic mapper still handles network/site errors.
            if is_local_output_error(&raw) {
                anyhow::anyhow!("{raw}")
            } else {
                anyhow::anyhow!("{}", crate::utils::make_error_user_friendly(&raw))
            }
        })?;
    // The engine finalizes the extension from the actual content, so the
    // saved path can differ from the provisional one printed above.
    println!("Done. Saved to {}", final_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_output_errors_bypass_the_generic_url_mapper() {
        // B-DL-007: filesystem problems are surfaced truthfully, not as "bad URL".
        assert!(is_local_output_error(
            "could not create output directory /nope/x: Permission denied (os error 13)"
        ));
        assert!(is_local_output_error(
            "No such file or directory (os error 2)"
        ));
        assert!(is_local_output_error("Read-only file system (os error 30)"));
        // Network/site errors still go through the friendly mapper.
        assert!(!is_local_output_error("dns error: failed to resolve host"));
        assert!(!is_local_output_error("HTTP error: 404 Not Found"));
    }

    #[tokio::test]
    async fn a_torrent_on_the_command_line_is_sent_to_the_window() {
        for link in [
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
            "/tmp/some.torrent",
            "https://example.org/some.torrent",
        ] {
            let cli = Cli::try_parse_from(["rustloader", link]).unwrap();
            let refused = run(&cli).await.expect_err("not downloaded here");
            assert!(
                refused.to_string().contains("Rustloader window"),
                "{refused}"
            );
        }
    }

    #[test]
    fn no_url_is_gui_mode() {
        let cli = Cli::try_parse_from(["rustloader"]).unwrap();
        assert!(!cli.is_cli_mode());
    }

    #[test]
    fn ignored_options_note_fires_for_direct_file() {
        // -q set + a direct media-file URL -> note.
        let cli = Cli::try_parse_from(["rustloader", "URL", "-q", "720"]).unwrap();
        assert!(cli
            .ignored_options_note("https://h/clip.mp4?token=1")
            .is_some());
        // Same options but a YouTube URL (yt-dlp honors them) -> no note.
        assert!(cli
            .ignored_options_note("https://www.youtube.com/watch?v=x")
            .is_none());
    }

    #[test]
    fn ignored_options_note_silent_without_options() {
        // No yt-dlp-only options set -> never a note, even for a direct file.
        let cli = Cli::try_parse_from(["rustloader", "URL"]).unwrap();
        assert!(cli.ignored_options_note("https://h/clip.mp4").is_none());
    }

    #[test]
    fn url_is_cli_mode() {
        let cli = Cli::try_parse_from(["rustloader", "https://youtu.be/abc"]).unwrap();
        assert_eq!(cli.target_url(), Some("https://youtu.be/abc"));
        assert!(cli.is_cli_mode());
    }

    #[test]
    fn flags_map_to_options() {
        let cli = Cli::try_parse_from([
            "rustloader",
            "URL",
            "-q",
            "720",
            "-f",
            "mp3",
            "-s",
            "00:00:10",
            "-e",
            "00:00:20",
            "--subs",
            "-p",
            "-o",
            "/tmp/out",
            "--bitrate",
            "128K",
        ])
        .unwrap();
        let opts = cli.to_ytdlp_options();
        assert_eq!(opts.quality, Some(720));
        assert!(opts.audio_only);
        assert_eq!(opts.audio_format.as_deref(), Some("mp3"));
        assert!(opts.subtitles);
        assert!(opts.playlist);
        assert_eq!(opts.start_time.as_deref(), Some("00:00:10"));
        assert_eq!(opts.end_time.as_deref(), Some("00:00:20"));
        assert_eq!(opts.audio_bitrate.as_deref(), Some("128K"));
    }

    #[test]
    fn format_mp4_remuxes_into_mp4_and_only_then() {
        let mp4 = Cli::try_parse_from(["rustloader", "URL", "-f", "mp4"]).unwrap();
        assert_eq!(mp4.to_ytdlp_options().remux_video.as_deref(), Some("mp4"));
        for args in [
            &["rustloader", "URL"][..],
            &["rustloader", "URL", "-f", "mp3"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(cli.to_ytdlp_options().remux_video, None, "{args:?}");
        }
    }

    #[test]
    fn use_aria2c_defaults_false_without_the_flag() {
        let cli = Cli::try_parse_from(["rustloader", "URL"]).unwrap();
        assert!(!cli.experimental_aria2c);
        assert!(!cli.to_ytdlp_options().use_aria2c);
    }

    #[test]
    fn experimental_aria2c_flag_is_accepted_but_ignored() {
        let cli = Cli::try_parse_from(["rustloader", "URL", "--experimental-aria2c"]).unwrap();
        assert!(cli.experimental_aria2c);
        assert!(!cli.to_ytdlp_options().use_aria2c);
    }

    #[test]
    fn rejects_invalid_quality() {
        assert!(Cli::try_parse_from(["rustloader", "URL", "-q", "4000"]).is_err());
    }

    #[test]
    fn rejects_invalid_format() {
        assert!(Cli::try_parse_from(["rustloader", "URL", "-f", "avi"]).is_err());
    }

    #[test]
    fn sanitize_filename_strips_separators() {
        assert_eq!(sanitize_filename("a/b:c?"), "a_b_c_");
        assert_eq!(sanitize_filename("   "), "rustloader_download");
        // Never a dotfile, however dots and spaces are mixed.
        assert_eq!(sanitize_filename(". .zshrc"), "zshrc");
        assert_eq!(sanitize_filename(" ..x. ."), "x");
        // Nothing yt-dlp's output template would expand.
        assert_eq!(
            sanitize_filename("100% $HOME %(id)s %APPDATA%"),
            "100％ ＄HOME ％(id)s ％APPDATA％"
        );
    }

    #[test]
    fn output_path_extension_is_provisional_only() {
        // Replaces `output_path_uses_extension_for_format`, which locked in
        // the audit's finding-3 bug (extension chosen from the mode flag
        // before anything is fetched). The mode-derived extension is now a
        // provisional guess only: the engine finalizes it from the actual
        // content and returns the real saved path — see engine.rs's
        // `test_simple_download_audio_mpeg_saves_as_mp3`,
        // `test_simple_download_octet_stream_uses_url_extension`,
        // `test_segmented_download_adopts_url_extension_for_octet_stream`,
        // and `test_ytdlp_output_template_swaps_extension` for the
        // content-derived assertions.
        // Expected values are built with the same `join` the code uses, so
        // the assertions hold under Windows' `\` separator too.
        let cli = Cli::try_parse_from(["rustloader", "URL", "-o", "/tmp", "-f", "mp3"]).unwrap();
        assert_eq!(
            cli.output_path("My Song"),
            PathBuf::from("/tmp").join("My Song.mp3")
        );
        let cli = Cli::try_parse_from(["rustloader", "URL", "-o", "/tmp"]).unwrap();
        assert_eq!(
            cli.output_path("My Vid"),
            PathBuf::from("/tmp").join("My Vid.mp4")
        );
        // The yt-dlp path never receives that provisional extension as a
        // literal filename: it is swapped for %(ext)s so yt-dlp names the
        // file by the container it actually produces.
        assert_eq!(
            ytdlp_output_template(&cli.output_path("My Vid")),
            PathBuf::from("/tmp")
                .join("My Vid.%(ext)s")
                .to_string_lossy()
                .into_owned()
        );
    }

    #[test]
    fn output_path_playlist_uses_template() {
        let cli = Cli::try_parse_from(["rustloader", "URL", "-o", "/tmp", "-p"]).unwrap();
        assert_eq!(
            cli.output_path("ignored"),
            PathBuf::from("/tmp/%(title)s.%(ext)s")
        );
    }
}

#[cfg(test)]
mod shared_sanitizer_tests {
    use super::sanitize_filename;

    /// The GUI used to carry its own stripped-down copy: no NUL, no control
    /// characters, no trim, no length cap and — the visible one — no
    /// empty-title fallback, so a blank title produced `format!("{}.mp4", "")`
    /// = `.mp4`, a hidden dotfile in the user's Downloads folder.
    #[test]
    fn a_blank_title_never_produces_a_hidden_dotfile() {
        for blank in ["", "   ", "...", " . "] {
            let name = format!("{}.mp4", sanitize_filename(blank));
            assert!(
                !name.starts_with('.'),
                "{blank:?} produced the hidden file {name:?}"
            );
        }
    }

    #[test]
    fn control_characters_and_separators_are_replaced() {
        let out = sanitize_filename("a/b\\c:d\0e\nf");
        assert!(
            !out.contains(['/', '\\', ':', '\0', '\n']),
            "unsafe characters survived: {out:?}"
        );
    }

    /// A component over the filesystem's 255-byte limit fails the write with
    /// ENAMETOOLONG, which no error mapper recognises — so the user is told
    /// the URL is bad.
    #[test]
    fn a_very_long_title_is_capped() {
        let out = sanitize_filename(&"a".repeat(1_000));
        assert!(out.len() <= 180, "expected a cap, got {} chars", out.len());
    }

    /// The cap counts characters, so it can never split a multi-byte one.
    #[test]
    fn a_long_non_ascii_title_stays_valid() {
        let out = sanitize_filename(&"مرحبا".repeat(100));
        assert!(out.chars().count() <= 180);
        assert!(out.chars().all(|c| "مرحبا".contains(c)));
    }
}
