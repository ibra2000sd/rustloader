//! Error handling for Rustloader

use thiserror::Error;

/// Main error type for Rustloader
#[derive(Debug, Error)]
pub enum RustloaderError {
    #[error("yt-dlp not found. Please install yt-dlp")]
    YtDlpNotFound,

    #[error("Failed to extract video info: {0}")]
    ExtractionError(String),

    #[error("Download failed: {0}")]
    DownloadError(String),

    #[error("Network error: {0}")]
    NetworkError(#[from] reqwest::Error),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("Database error: {0}")]
    DatabaseError(#[from] sqlx::Error),

    #[error("Serialization error: {0}")]
    SerializationError(#[from] serde_json::Error),

    #[error("Invalid URL: {0}")]
    InvalidUrl(String),

    #[error("Task not found: {0}")]
    TaskNotFound(String),

    #[error("Operation failed: {0}")]
    OperationFailed(String),
}

/// Map a raw error string (from yt-dlp / reqwest / the engine) to a concise,
/// user-friendly message. Shared by the GUI and the CLI so both surface the
/// same human-readable text instead of raw internals.
pub fn make_error_user_friendly(error: &str) -> String {
    classify_error(error).message().to_string()
}

/// What stopped a link, read from the words of yt-dlp or the engine. The GUI
/// picks its recovery action from this; the message is the same either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    DiskFull,
    CannotWrite,
    NotMedia,
    ServerBusy,
    Playlist,
    IncompleteUrl,
    InvalidUrl,
    Unsupported,
    Network,
    NoFormats,
    Unavailable,
    AgeRestricted,
    SignInRequired,
    Private,
    Region,
    Copyright,
    Blocked,
    Unknown,
}

/// The order of these checks matters; each comment says why one comes first.
pub fn classify_error(error: &str) -> ErrorKind {
    // Only the wording counts: a link or a video id inside the message (yt-dlp
    // writes "[site] <id>: ...") could otherwise contain "playlist" or "403".
    let mut words = Vec::new();
    let mut after_site_tag = false;
    for word in error.split_whitespace() {
        let is_id = after_site_tag && word.ends_with(':');
        after_site_tag = word.starts_with('[') && word.ends_with(']');
        if !is_id && !word.contains("://") {
            words.push(word.to_lowercase());
        }
    }
    let text = words.join(" ");
    let has = |phrases: &[&str]| phrases.iter().any(|p| text.contains(p));
    let code = |status: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == status)
    };

    if has(&[
        "not enough disk space",
        "no space left on device",
        "disk quota exceeded",
    ]) {
        // First: the engine's message names the folder, which may contain any
        // word the later arms look for. The other two are the system's words
        // for a disk that filled up during the download.
        ErrorKind::DiskFull
    } else if has(&["could not start yt-dlp"]) {
        // The system's reason follows, in words the later arms would read as
        // the folder's or the site's ("Permission denied", "Resource
        // temporarily unavailable").
        ErrorKind::Unknown
    } else if has(&[
        "permission denied (os error",
        "operation not permitted (os error",
        "read-only file system (os error",
        "could not create output directory",
        "unable to open for writing",
    ]) {
        // The download folder can't be written: the engine's own file errors
        // ("(os error N)" is how Rust words them; "not permitted" is macOS
        // refusing a protected folder) and yt-dlp's for its output file.
        // yt-dlp failing to read a browser's cookies says "[Errno 13]
        // Permission denied" without these words, and is not this.
        ErrorKind::CannotWrite
    } else if has(&["non-media response"]) {
        // The engine refused to save a web page as the file.
        ErrorKind::NotMedia
    } else if has(&["playlist"]) {
        // A playlist link is a shape problem with the URL, not a fault with
        // any video, and every later arm would mis-explain it.
        ErrorKind::Playlist
    } else if has(&["looks truncated", "incomplete youtube id"]) {
        // yt-dlp's words for a cut-off link. Its "Incomplete data received"
        // is a bad response from the site, a network arm case.
        ErrorKind::IncompleteUrl
    } else if has(&["invalid url", "malformed"]) {
        ErrorKind::InvalidUrl
    } else if has(&["unsupported url"]) {
        ErrorKind::Unsupported
    } else if has(&[
        "network",
        "connection",
        "timeout",
        "timed out",
        "dns",
        "resolve",
        "incomplete data received",
    ]) {
        ErrorKind::Network
    } else if ["429", "500", "502", "503", "504"].iter().any(|c| code(c))
        || has(&["too many requests"])
    {
        // Before "unavailable", which "503 Service Unavailable" contains: the
        // site is busy, the file is not gone.
        ErrorKind::ServerBusy
    } else if (has(&["format"]) && has(&["not available"])) || has(&["no video formats"]) {
        // yt-dlp's "Requested format is not available": on YouTube this is
        // usually every real format having been skipped because the site's
        // challenge could not be solved, most often by a yt-dlp too old for
        // the site's current player, not a wrong quality choice.
        ErrorKind::NoFormats
    } else if has(&[
        "age-restricted",
        "age restricted",
        "confirm your age",
        "age-verification",
        "age verification",
    ]) {
        // Before sign-in, which "Sign in to confirm your age" also matches,
        // and before private/restricted: an age gate can work with a
        // signed-in browser, a private video cannot.
        ErrorKind::AgeRestricted
    } else if has(&[
        "geo restriction",
        "geo-restrict",
        "geo restricted",
        "available in your country",
        "from your location",
        "in your region",
    ]) {
        // Before the generic arms: yt-dlp's default geo message is "This
        // video is not available from your location due to geo restriction".
        ErrorKind::Region
    } else if has(&["copyright"]) {
        // YouTube: "Video unavailable. This video contains content from X,
        // who has blocked it on copyright grounds".
        ErrorKind::Copyright
    } else if has(&["private"]) {
        // Before sign-in: YouTube says "Private video. Sign in if you've
        // been granted access to this video".
        ErrorKind::Private
    } else if has(&[
        "logged-in",
        "logged in",
        "sign in",
        "login required",
        "registered users",
        "members-only",
        "unauthorized",
    ]) || code("401")
    {
        // Vimeo serves yt-dlp only to signed-in users since mid-2026 (yt-dlp
        // #17290); YouTube's bot check reads "Sign in to confirm".
        ErrorKind::SignInRequired
    } else if has(&["restricted"]) {
        // After sign-in: "restricted to registered users" needs an account.
        ErrorKind::Private
    } else if has(&[
        "unavailable",
        "not available",
        "not found",
        "removed",
        "does not exist",
        "terminated",
    ]) || code("404")
        || code("410")
    {
        ErrorKind::Unavailable
    } else if code("403") || has(&["forbidden"]) {
        ErrorKind::Blocked
    } else {
        ErrorKind::Unknown
    }
}

impl ErrorKind {
    /// Whether trying again can change the outcome.
    pub fn retry_helps(self) -> bool {
        matches!(
            self,
            ErrorKind::Network
                | ErrorKind::NoFormats
                | ErrorKind::Blocked
                | ErrorKind::Unknown
                | ErrorKind::ServerBusy
                | ErrorKind::DiskFull
                | ErrorKind::CannotWrite
        )
    }

    /// Whether signing in to the site in a browser is the remedy.
    pub fn needs_sign_in(self) -> bool {
        matches!(self, ErrorKind::SignInRequired | ErrorKind::AgeRestricted)
    }

    pub fn message(self) -> &'static str {
        match self {
            ErrorKind::DiskFull => {
                "There isn't enough free space for this download. Free up space or choose \
                 another folder, then try again"
            }
            ErrorKind::CannotWrite => {
                "Rustloader can't save to the download folder. Check the folder's \
                 permissions or choose another Download Location in Settings, then try again"
            }
            ErrorKind::NotMedia => {
                "The link gave a web page instead of the file. It may have expired; get a \
                 fresh link from the site"
            }
            ErrorKind::ServerBusy => {
                "The site is busy or having problems right now. Try again in a few minutes"
            }
            ErrorKind::Playlist => {
                "This link is a playlist, not a single video. Open one video from it and \
                 paste that link instead"
            }
            ErrorKind::IncompleteUrl => "Please enter a complete and valid URL",
            ErrorKind::InvalidUrl => "This doesn't appear to be a valid video URL",
            ErrorKind::Unsupported => "Rustloader can't download from this site",
            ErrorKind::Network => "Unable to connect. Please check your internet connection",
            ErrorKind::NoFormats => {
                "No downloadable version of this video was found. The site may have changed \
                 how it serves videos; a newer Rustloader may be able to download it"
            }
            ErrorKind::Unavailable => "This video or file isn't available, or has been removed",
            ErrorKind::AgeRestricted => {
                "This video is age-restricted. The site only shows it to signed-in accounts \
                 allowed to watch it"
            }
            ErrorKind::SignInRequired => {
                "This site only allows this download when you're signed in. Sign in to it in \
                 your browser, then choose that browser in Settings › Privacy"
            }
            ErrorKind::Private => "This video is private or restricted",
            ErrorKind::Region => "This video is not available in your region",
            ErrorKind::Copyright => "This video cannot be downloaded due to copyright restrictions",
            ErrorKind::Blocked => {
                "The site refused this download. The link may have expired, or the site may not \
                 allow downloading it"
            }
            ErrorKind::Unknown => "Unable to process this URL. Please try a different video",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friendly_maps_known_errors() {
        assert!(make_error_user_friendly("dns error: failed to resolve")
            .contains("check your internet"));
        assert_eq!(
            classify_error("HTTP Error 403: Forbidden"),
            ErrorKind::Blocked
        );
        assert!(make_error_user_friendly("video is private").contains("private"));
        assert_eq!(
            make_error_user_friendly("some totally unexpected thing"),
            "Unable to process this URL. Please try a different video"
        );
    }

    #[test]
    fn friendly_maps_format_not_available_to_formats_message() {
        // The B-DL-009 shape: yt-dlp's real stderr when the n-challenge fails
        // and every real format is skipped (GUI sees it wrapped by
        // RustloaderError::ExtractionError).
        let raw = "Failed to extract video info: ERROR: [youtube] hJsRd6dRyr0: \
                   Requested format is not available. Use --list-formats for a \
                   list of available formats";
        let msg = make_error_user_friendly(raw);
        assert!(
            msg.contains("No downloadable version"),
            "format errors must not flatten to the generic message: {msg}"
        );
    }

    #[test]
    fn friendly_maps_timed_out_to_network_message() {
        // The bounded-run error says "timed out", not "timeout"
        // (src/extractor/ytdlp.rs::run_bounded).
        assert!(make_error_user_friendly(
            "yt-dlp extraction timed out after 60s (subprocess killed)"
        )
        .contains("check your internet"));
    }

    /// The age arm sat AFTER `private || restricted`, so anything containing
    /// "restricted" — which every age-gate message does — was reported as a
    /// private video. Wrong remedy: an age gate can work once cookies are
    /// configured, a private video cannot.
    #[test]
    fn friendly_reports_age_gates_as_age_gates_not_as_private() {
        for raw in [
            "ERROR: [youtube] abc: Sign in to confirm your age. This video may be age-restricted",
            "This video is age restricted",
        ] {
            let msg = make_error_user_friendly(raw);
            assert!(
                msg.contains("age-restricted"),
                "expected an age-gate message for {raw:?}, got: {msg}"
            );
        }
    }

    /// The Vimeo errors behind "Unable to process this URL" in the GUI: the
    /// one older yt-dlp gives, and the one 2026.11.23 gives.
    #[test]
    fn friendly_reports_sign_in_requirements() {
        for raw in [
            "Failed to extract video info: ERROR: [vimeo] 722109655: Unable to download macos \
             API JSON: HTTP Error 401: Unauthorized (caused by <HTTPError 401: Unauthorized>)",
            "ERROR: [vimeo] 722109655: The web client only works when logged-in. Use --cookies, \
             --cookies-from-browser, --username and --password, --netrc-cmd, or --netrc (vimeo) \
             to provide account credentials.",
            "ERROR: [youtube] abc: Sign in to confirm you're not a bot",
        ] {
            let msg = make_error_user_friendly(raw);
            assert!(msg.contains("signed in"), "{raw:?} gave: {msg}");
        }
    }

    #[test]
    fn unsupported_sites_say_so() {
        let raw = "ERROR: Unsupported URL: https://example.com/page";
        assert_eq!(classify_error(raw), ErrorKind::Unsupported);
        assert_eq!(
            make_error_user_friendly(raw),
            "Rustloader can't download from this site"
        );
    }

    #[test]
    fn friendly_still_reports_plain_private_videos_as_private() {
        assert_eq!(
            make_error_user_friendly("ERROR: [youtube] abc: Private video"),
            "This video is private or restricted"
        );
    }

    /// yt-dlp 2026.11.23's own wording (extractor/common.py, youtube/_video.py,
    /// youtube/_base.py), plus YouTube's copyright and private reasons.
    #[test]
    fn specific_causes_win_over_the_generic_unavailable() {
        for (raw, kind) in [
            (
                "ERROR: [youtube] abc: This video is not available from your location due to \
                 geo restriction\nYou might want to use a VPN or a proxy server (with --proxy) \
                 to workaround.",
                ErrorKind::Region,
            ),
            (
                "ERROR: [youtube] abc: The uploader has not made this video available in your \
                 country",
                ErrorKind::Region,
            ),
            (
                "ERROR: [youtube] abc: Video unavailable. This video contains content from X, \
                 who has blocked it on copyright grounds",
                ErrorKind::Copyright,
            ),
            (
                "ERROR: [youtube] abc: Video unavailable. This video is private",
                ErrorKind::Private,
            ),
            (
                "ERROR: [youtube] abc: Private video. Sign in if you've been granted access to \
                 this video",
                ErrorKind::Private,
            ),
            (
                "ERROR: [generic] abc: This video is only available for registered users",
                ErrorKind::SignInRequired,
            ),
            (
                "ERROR: [youtube] abc: Sign in to confirm your age",
                ErrorKind::AgeRestricted,
            ),
            (
                "ERROR: [generic] abc: This content is restricted to registered users",
                ErrorKind::SignInRequired,
            ),
            (
                "ERROR: [generic] abc: Access restricted",
                ErrorKind::Private,
            ),
            (
                "ERROR: [youtube] abc: Incomplete data received",
                ErrorKind::Network,
            ),
            (
                "ERROR: [youtube:truncated_id] abc: Incomplete YouTube ID abc. URL \
                 https://www.youtube.com/watch?v=abc looks truncated.",
                ErrorKind::IncompleteUrl,
            ),
        ] {
            assert_eq!(classify_error(raw), kind, "{raw:?}");
        }
    }

    /// Links and video ids are data: their letters must not pick the cause.
    #[test]
    fn links_and_ids_do_not_pick_the_cause() {
        assert_eq!(
            classify_error("ERROR: Unsupported URL: https://example.com/playlist/403"),
            ErrorKind::Unsupported
        );
        assert_eq!(
            classify_error("ERROR: [vimeo] 401401: Private video"),
            ErrorKind::Private
        );
        assert_eq!(
            classify_error("ERROR: [youtube] geoAge403xx: Video unavailable"),
            ErrorKind::Unavailable
        );
        assert_ne!(
            classify_error("<IncompleteRead: 1403 bytes read>"),
            ErrorKind::Blocked
        );
    }

    /// The engine's own download-stage messages (engine.rs, reqwest status
    /// errors).
    #[test]
    fn download_stage_failures_have_their_own_causes() {
        for (raw, kind) in [
            (
                "Not enough disk space for this download: it needs 2.00 GB more, and 1.00 GB \
                 is free in /Volumes/Network Drive/playlist-403-dns-private",
                ErrorKind::DiskFull,
            ),
            (
                "refusing to write non-media response as a media file \
                 (content_type=Some(\"text/html\"))",
                ErrorKind::NotMedia,
            ),
            (
                "HTTP error: HTTP status server error (503 Service Unavailable) for url \
                 (https://a.example/f.mp4)",
                ErrorKind::ServerBusy,
            ),
            (
                "HTTP error: HTTP status client error (429 Too Many Requests) for url \
                 (https://a.example/f.mp4)",
                ErrorKind::ServerBusy,
            ),
            ("probe got unexpected status 404", ErrorKind::Unavailable),
            ("No space left on device (os error 28)", ErrorKind::DiskFull),
            (
                "ERROR: unable to write data: [Errno 28] No space left on device",
                ErrorKind::DiskFull,
            ),
            ("Permission denied (os error 13)", ErrorKind::CannotWrite),
            // A yt-dlp that may not be run is not a folder problem, and a
            // reply the engine can't use is not a bad link.
            (
                "could not start yt-dlp: Permission denied (os error 13)",
                ErrorKind::Unknown,
            ),
            (
                "could not start yt-dlp: Resource temporarily unavailable (os error 35)",
                ErrorKind::Unknown,
            ),
            (
                "the reply's Content-Range can't be read",
                ErrorKind::Unknown,
            ),
            (
                "Operation not permitted (os error 1)",
                ErrorKind::CannotWrite,
            ),
            (
                "could not create output directory /Volumes/Locked/Rustloader/Temp/t1: \
                 Read-only file system (os error 30)",
                ErrorKind::CannotWrite,
            ),
            (
                "ERROR: unable to open for writing: [Errno 13] Permission denied: \
                 '/Volumes/Locked/clip.mp4.part'",
                ErrorKind::CannotWrite,
            ),
            (
                "HTTP error: HTTP status client error (403 Forbidden) for url \
                 (https://a.example/f.mp4)",
                ErrorKind::Blocked,
            ),
        ] {
            assert_eq!(classify_error(raw), kind, "{raw:?}");
        }
    }

    /// A browser's cookie store that yt-dlp may not read is not a download
    /// folder problem.
    #[test]
    fn a_cookie_store_that_cannot_be_read_is_not_a_folder_problem() {
        assert_ne!(
            classify_error(
                "ERROR: [Errno 13] Permission denied: \
                 '/Users/me/Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies'"
            ),
            ErrorKind::CannotWrite
        );
    }

    #[test]
    fn friendly_maps_plain_not_available_to_unavailable_message() {
        // Without the word "format", "not available" reads as the video being
        // gone — same bucket as "unavailable".
        assert_eq!(
            make_error_user_friendly("this video is not available"),
            "This video or file isn't available, or has been removed"
        );
    }
}
