//! File organization system for automatic directory structure management

use crate::extractor::VideoInfo;
use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::fs;

/// Main file organizer with configurable settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileOrganizer {
    pub base_dir: PathBuf,
    pub settings: OrganizationSettings,
}

/// Organization configuration settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizationSettings {
    pub organize_mode: OrganizeMode,
    pub video_quality_folders: bool,
    pub date_subfolders: bool,
    pub save_metadata: bool,
    pub auto_cleanup_days: Option<u32>,
    pub favorites_enabled: bool,
    pub max_storage_gb: Option<u64>,
}

/// Organization strategy
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum OrganizeMode {
    ByQuality, // Organize by video/audio quality
    ByDate,    // Organize by download date
    BySource,  // Organize by source platform
    ByCreator, // Organize by channel/creator
    Hybrid,    // Quality + Date (recommended)
}

/// Content type classification
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContentType {
    Video,
    Audio,
    Playlist {
        name: String,
    },
    Series {
        name: String,
        season: u32,
        episode: u32,
    },
}

/// Quality tier for organizing files
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum QualityTier {
    HighQuality, // 1080p+, 320kbps+
    Standard,    // 720p-480p, 192kbps
    LowQuality,  // <480p, <192kbps
}

impl Default for OrganizationSettings {
    fn default() -> Self {
        Self {
            organize_mode: OrganizeMode::Hybrid,
            video_quality_folders: true,
            date_subfolders: true,
            save_metadata: true,
            auto_cleanup_days: Some(180),
            favorites_enabled: true,
            max_storage_gb: Some(100),
        }
    }
}

/// Largest byte index `<= max` that `s` can be split at.
///
/// Filename limits are byte limits, but slicing a `str` mid-character panics —
/// and titles are arbitrary user text, so the byte cap lands inside a
/// multi-byte character for any Arabic/CJK/emoji title of the wrong length.
/// (`str::floor_char_boundary` is still unstable.)
fn floor_char_boundary(s: &str, max: usize) -> usize {
    if max >= s.len() {
        return s.len();
    }
    let mut cut = max;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    cut
}

/// The library for downloads saved to `folder`: `<folder>/Rustloader`, or
/// `folder` itself when it is already named `Rustloader` (never
/// `Rustloader/Rustloader`). Finished files go to its `Videos`/`Audio`
/// trees, in-flight ones to its `Temp` (see [`staged_output_path`]).
pub fn library_root(folder: &Path) -> PathBuf {
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    if folder.file_name() == Some("Rustloader".as_ref()) {
        folder.to_path_buf()
    } else {
        folder.join("Rustloader")
    }
}

/// Where a download is written while it is in flight: `chosen` (the folder
/// the user picked, joined with the file name) becomes
/// `<library>/Temp/<task id>/<file name>`.
///
/// Every unfinished file is written beside that path: yt-dlp puts its
/// `.part`, `.ytdl`, fragments and ffmpeg intermediates next to an absolute
/// `-o` (and ignores `--paths` then), and the native engine keys its
/// download file, `.part0` and resume sidecar to it. So nothing unfinished
/// lands in the user's folder, and two downloads with the same name never
/// share in-flight files. `None` when `task_id` isn't one plain name or
/// `chosen` has no file name.
pub fn staged_output_path(chosen: &Path, task_id: &str) -> Option<PathBuf> {
    let mut parts = Path::new(task_id).components();
    let single_name = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(name)), None) if name == task_id
    );
    if !single_name {
        return None;
    }
    let name = chosen.file_name()?;
    let folder = chosen.parent().unwrap_or_else(|| Path::new(""));
    Some(library_root(folder).join("Temp").join(task_id).join(name))
}

/// The library of a path made by [`staged_output_path`] for this task, or
/// `None` for any other path (a download queued before staging existed keeps
/// its files where they are).
pub fn staged_library_root(path: &Path, task_id: &str) -> Option<PathBuf> {
    let task_dir = path.parent()?;
    let temp = task_dir.parent()?;
    if task_dir.file_name()? != task_id || temp.file_name()? != "Temp" {
        return None;
    }
    temp.parent().map(Path::to_path_buf)
}

/// Move `from` to `to` unless something is already at `to`
/// (`AlreadyExists`). A hard link refuses an existing target atomically; a
/// file system without hard links falls back to [`rename_into_claim`].
pub(crate) async fn move_no_clobber(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::hard_link(from, to).await {
        Ok(()) => {
            match fs::remove_file(from).await {
                Ok(()) => Ok(()),
                // Already gone: `to` is the only copy now.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => {
                    // One file in one place: undo the link rather than keep two.
                    let _ = fs::remove_file(to).await;
                    Err(e)
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => rename_into_claim(from, to).await,
    }
}

/// For file systems without hard links (FAT, exFAT, some network shares):
/// claim `to` by creating it, which fails if anything is there, then rename
/// over the claim, which is ours. A plain rename would replace a file that
/// appeared after any check.
async fn rename_into_claim(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .await?;
    let moved = fs::rename(from, to).await;
    if moved.is_err() {
        let _ = fs::remove_file(to).await;
    }
    moved
}

impl FileOrganizer {
    /// Initialize organizer with user settings
    pub async fn new(settings: OrganizationSettings) -> Result<Self> {
        // Use the shared downloads-dir resolver, which falls back gracefully
        // (home/Downloads, then a temp dir) when the OS reports no Downloads
        // directory — e.g. on headless CI runners — instead of failing.
        let base_dir = crate::utils::get_downloads_dir().join("Rustloader");

        let organizer = Self { base_dir, settings };

        // Create directory structure on initialization
        organizer.create_directory_structure().await?;

        Ok(organizer)
    }

    /// Create base directory structure
    pub async fn create_directory_structure(&self) -> Result<()> {
        eprintln!(
            "📁 [ORGANIZER] Creating directory structure at: {:?}",
            self.base_dir
        );

        // Create base directory
        fs::create_dir_all(&self.base_dir)
            .await
            .context("Failed to create base directory")?;

        // Create Videos hierarchy
        let videos_dir = self.base_dir.join("Videos");
        fs::create_dir_all(videos_dir.join("High-Quality")).await?;
        fs::create_dir_all(videos_dir.join("Standard")).await?;
        fs::create_dir_all(videos_dir.join("Low-Quality")).await?;

        if self.settings.favorites_enabled {
            fs::create_dir_all(videos_dir.join("Favorites")).await?;
            fs::create_dir_all(videos_dir.join("Watch-Later")).await?;
        }

        // Create Audio hierarchy
        let audio_dir = self.base_dir.join("Audio");
        fs::create_dir_all(audio_dir.join("Music/High-320kbps")).await?;
        fs::create_dir_all(audio_dir.join("Music/Medium-192kbps")).await?;
        fs::create_dir_all(audio_dir.join("Music/Standard-128kbps")).await?;
        fs::create_dir_all(audio_dir.join("Podcasts")).await?;
        fs::create_dir_all(audio_dir.join("Audiobooks")).await?;

        // Create Series, Playlists, and Temp directories
        fs::create_dir_all(self.base_dir.join("Series")).await?;
        fs::create_dir_all(self.base_dir.join("Playlists")).await?;
        fs::create_dir_all(self.base_dir.join("Temp")).await?;

        // Create hidden metadata directory
        let metadata_dir = self.base_dir.join(".metadata");
        fs::create_dir_all(&metadata_dir).await?;

        // ✅ DEBUG BUG-007: Verify all directories were created
        let dirs_to_verify = vec![
            self.base_dir.join("Videos/High-Quality"),
            self.base_dir.join("Videos/Standard"),
            self.base_dir.join("Videos/Low-Quality"),
            self.base_dir.join("Audio"),
            self.base_dir.join("Temp"),
        ];

        for dir in &dirs_to_verify {
            if !dir.exists() {
                eprintln!("❌ [ORGANIZER] Directory missing: {:?}", dir);
                return Err(anyhow::anyhow!("Failed to create directory: {:?}", dir));
            }
            eprintln!("✅ [ORGANIZER] Verified: {:?}", dir);
        }

        eprintln!("✅ [ORGANIZER] Directory structure created and verified successfully");
        Ok(())
    }

    /// This organizer with its tree in the folder `file` was saved to (UI-03),
    /// so the user's Download Location is honoured, and a change to it applies
    /// to the next download. The default location gives the documented
    /// `~/Downloads/Rustloader`; a folder already named `Rustloader` is the
    /// tree itself.
    pub fn rooted_beside(&self, file: &Path) -> Self {
        Self {
            base_dir: library_root(file.parent().unwrap_or_else(|| Path::new(""))),
            settings: self.settings.clone(),
        }
    }

    /// [`rooted_beside`](Self::rooted_beside) for a task's finished file: a
    /// staged download (`<root>/Temp/<task id>/<file>`) is organized into
    /// `<root>`; a download queued before staging existed, into the tree
    /// beside it as before.
    pub fn rooted_for(&self, file: &Path, task_id: &str) -> Self {
        match staged_library_root(file, task_id) {
            Some(base_dir) => Self {
                base_dir,
                settings: self.settings.clone(),
            },
            None => self.rooted_beside(file),
        }
    }

    /// Determine target directory for a download
    pub fn determine_target_directory(
        &self,
        video_info: &VideoInfo,
        quality: &str,
        content_type: &ContentType,
    ) -> Result<PathBuf> {
        let mut path = self.base_dir.clone();

        match content_type {
            ContentType::Video => {
                path = path.join("Videos");

                if self.settings.video_quality_folders {
                    let tier = Self::determine_quality_tier(quality);
                    let tier_folder = match tier {
                        QualityTier::HighQuality => "High-Quality",
                        QualityTier::Standard => "Standard",
                        QualityTier::LowQuality => "Low-Quality",
                    };
                    path = path.join(tier_folder);
                }

                if self.settings.date_subfolders
                    && self.settings.organize_mode == OrganizeMode::Hybrid
                {
                    let now = Utc::now();
                    let date_folder = format!("{}-{:02}", now.year(), now.month());
                    path = path.join(date_folder);
                }
            }
            ContentType::Audio => {
                path = path.join("Audio/Music");

                if self.settings.video_quality_folders {
                    let tier = Self::determine_audio_quality_tier(quality);
                    let tier_folder = match tier {
                        QualityTier::HighQuality => "High-320kbps",
                        QualityTier::Standard => "Medium-192kbps",
                        QualityTier::LowQuality => "Standard-128kbps",
                    };
                    path = path.join(tier_folder);
                }
            }
            ContentType::Playlist { name } => {
                path = path.join("Playlists").join(Self::sanitize_filename(name));
                path = path.join("videos");
            }
            ContentType::Series {
                name,
                season,
                episode: _,
            } => {
                path = path
                    .join("Series")
                    .join(Self::sanitize_filename(name))
                    .join(format!("Season-{:02}", season));
            }
        }

        Ok(path)
    }

    /// Generate safe, standardized filename
    pub fn generate_filename(
        &self,
        video_info: &VideoInfo,
        quality: &str,
        video_id: Option<&str>,
        ext: &str,
    ) -> String {
        let mut parts = Vec::new();

        // Add source platform (YouTube, Vimeo, etc.)
        let source = Self::detect_source_platform(&video_info.url);
        parts.push(source);

        // Add sanitized title
        let title = Self::sanitize_filename(&video_info.title);
        let title = Self::truncate_title(&title, 150); // Leave room for other parts
        parts.push(title);

        // Add quality indicator (from the site's format notes, so sanitized)
        parts.push(format!("[{}]", Self::sanitize_filename(quality)));

        // Add video ID if available (for duplicate detection)
        if let Some(id) = video_id.or_else(|| Self::extract_video_id(&video_info.url)) {
            parts.push(format!("[{}]", Self::safe_id_component(id)));
        }

        // Join parts and add extension
        let filename = parts.join(" - ");

        format!("{}.{}", filename, ext)
    }

    /// Move file to organized location
    pub async fn organize_file(
        &self,
        temp_path: &Path,
        video_info: &VideoInfo,
        quality: &str,
        content_type: &ContentType,
    ) -> Result<PathBuf> {
        eprintln!("🗂️  [ORGANIZER] Organizing file from: {:?}", temp_path);

        // Determine target directory
        let target_dir = self.determine_target_directory(video_info, quality, content_type)?;

        // Create directory if it doesn't exist
        fs::create_dir_all(&target_dir)
            .await
            .context("Failed to create target directory")?;

        // Generate filename
        let video_id = Self::extract_video_id(&video_info.url);

        // Use the extension from the actual downloaded file
        let ext = temp_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4");

        let filename = self.generate_filename(video_info, quality, video_id, ext);
        // Built from site data: it must name one file inside `target_dir`.
        let mut parts = Path::new(&filename).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(std::path::Component::Normal(_)), None)
        ) {
            anyhow::bail!("refusing to organize into a path outside {target_dir:?}: {filename:?}");
        }
        eprintln!(
            "📦 [ORGANIZER] Target path: {:?}",
            target_dir.join(&filename)
        );

        // A taken name gets a timestamp, then a number as well, and the move
        // itself refuses an existing file, so downloads finishing together
        // never overwrite one another.
        let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
        for n in 0..1000 {
            let target_path = match n {
                0 => target_dir.join(&filename),
                1 => target_dir.join(format!("{timestamp}_{filename}")),
                n => target_dir.join(format!("{timestamp}_{n}_{filename}")),
            };
            match move_no_clobber(temp_path, &target_path).await {
                Ok(()) => {
                    eprintln!("✅ [ORGANIZER] File organized successfully");
                    return Ok(target_path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(e).context("Failed to move file to organized location");
                }
            }
        }
        anyhow::bail!("no free name for {filename:?} in {target_dir:?}")
    }

    /// Determine video quality tier from quality string
    pub fn determine_quality_tier(quality: &str) -> QualityTier {
        let quality_lower = quality.to_lowercase();

        // Handle special cases
        if quality_lower.contains("4k") || quality_lower.contains("2160") {
            return QualityTier::HighQuality;
        }

        // Extract numeric resolution if present
        let resolution = quality
            .chars()
            .filter(|c| c.is_numeric())
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(0);

        if resolution >= 1080 {
            QualityTier::HighQuality
        } else if resolution >= 480 {
            QualityTier::Standard
        } else {
            QualityTier::LowQuality
        }
    }

    /// Determine audio quality tier from bitrate string
    fn determine_audio_quality_tier(quality: &str) -> QualityTier {
        let bitrate = quality
            .chars()
            .filter(|c| c.is_numeric())
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(0);

        if bitrate >= 256 {
            QualityTier::HighQuality
        } else if bitrate >= 128 {
            QualityTier::Standard
        } else {
            QualityTier::LowQuality
        }
    }

    /// Sanitizes a filename by removing invalid characters and preventing security issues.
    ///
    /// # Security
    /// - Removes path traversal sequences (`..`)
    /// - Removes leading dots (prevents hidden files)
    /// - Removes invalid filesystem characters
    /// - Handles empty strings
    /// - Limits filename length to 200 characters
    ///
    /// # Examples
    /// ```
    /// use rustloader::utils::organizer::FileOrganizer;
    /// assert_eq!(FileOrganizer::sanitize_filename("../../etc/passwd"), "_etc_passwd");
    /// assert_eq!(FileOrganizer::sanitize_filename(".hidden"), "hidden");
    /// assert_eq!(FileOrganizer::sanitize_filename("normal_file.mp4"), "normal_file.mp4");
    /// ```
    pub fn sanitize_filename(name: &str) -> String {
        // Characters invalid on Windows/macOS/Linux filesystems
        let invalid_chars = ['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0'];

        // Step 1: Remove path traversal sequences
        let mut sanitized = name.replace("..", "");

        // Step 2: Remove invalid characters
        sanitized = sanitized
            .chars()
            .map(|c| if invalid_chars.contains(&c) { '_' } else { c })
            .collect();

        // Step 3: Remove leading dots (hidden files) and whitespace
        sanitized = sanitized.trim().trim_start_matches('.').to_string();

        // Step 4: Remove trailing dots and spaces (Windows issue)
        sanitized = sanitized.trim_end_matches('.').trim_end().to_string();

        // Step 5: Collapse multiple underscores
        while sanitized.contains("__") {
            sanitized = sanitized.replace("__", "_");
        }

        // Step 6: Ensure not empty
        if sanitized.is_empty() {
            return "unnamed_file".to_string();
        }

        // Step 7: Limit length (preserve extension if possible)
        if sanitized.len() > 200 {
            if let Some(dot_pos) = sanitized.rfind('.') {
                let extension = &sanitized[dot_pos..];
                if extension.len() < 10 {
                    let cut = floor_char_boundary(&sanitized, 200 - extension.len());
                    return format!("{}{}", &sanitized[..cut], extension);
                }
            }
            let cut = floor_char_boundary(&sanitized, 200);
            sanitized = sanitized[..cut].to_string();
        }

        sanitized
    }

    /// Truncate title to fit within filename length limits
    fn truncate_title(title: &str, max_len: usize) -> String {
        if title.len() <= max_len {
            title.to_string()
        } else {
            let cut = floor_char_boundary(title, max_len.saturating_sub(3));
            format!("{}...", &title[..cut])
        }
    }

    /// Detect source platform from URL
    pub fn detect_source_platform(url: &str) -> String {
        if url.contains("youtube.com") || url.contains("youtu.be") {
            "YouTube".to_string()
        } else if url.contains("vimeo.com") {
            "Vimeo".to_string()
        } else if url.contains("twitter.com") || url.contains("x.com") {
            "Twitter".to_string()
        } else if url.contains("soundcloud.com") {
            "SoundCloud".to_string()
        } else if url.contains("twitch.tv") {
            "Twitch".to_string()
        } else {
            "Web".to_string()
        }
    }

    /// `id` as one inert file-name part. IDs come from the download URL
    /// (`v=`) or from the site's metadata, so either can hold `/`, `\`, `..`
    /// or a Windows device name. A plain ID (ASCII letters, digits, `-`, `_`,
    /// at most 64; every YouTube ID is one) is kept; anything else becomes a
    /// stable hash of it, so the same ID always maps to the same name. The
    /// `+` in the hashed form can't occur in a kept ID, so the two never meet.
    pub fn safe_id_component(id: &str) -> String {
        let plain = (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && !is_windows_device_name(id);
        if plain {
            return id.to_string();
        }
        // FNV-1a: stable across releases and platforms, unlike DefaultHasher.
        let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        format!("id+{hash:016x}")
    }

    /// Extract video ID from URL for duplicate detection
    pub fn extract_video_id(url: &str) -> Option<&str> {
        // YouTube
        if let Some(pos) = url.find("v=") {
            let id_start = pos + 2;
            let id_end = url[id_start..].find('&').unwrap_or(url.len() - id_start);
            return Some(&url[id_start..id_start + id_end]);
        }

        // Short YouTube URLs (youtu.be)
        if url.contains("youtu.be/") {
            if let Some(pos) = url.rfind('/') {
                let id_start = pos + 1;
                let id_end = url[id_start..].find('?').unwrap_or(url.len() - id_start);
                return Some(&url[id_start..id_start + id_end]);
            }
        }

        None
    }

    /// Map a numeric resolution to a quality folder name
    pub fn get_quality_folder(resolution: u32) -> &'static str {
        match resolution {
            r if r >= 1080 => "HighQuality",
            r if r >= 480 => "Standard",
            _ => "LowQuality",
        }
    }

    /// Create a date folder string in YYYY-MM-DD format
    pub fn create_date_folder() -> String {
        Utc::now().format("%Y-%m-%d").to_string()
    }

    /// Get temporary directory for incomplete downloads
    pub fn get_temp_dir(&self) -> PathBuf {
        self.base_dir.join("Temp")
    }
}

/// Whether Windows reserves `name` for a device (`CON`, `NUL`, `COM1`…).
fn is_windows_device_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_become_one_inert_name_part() {
        // Kept as is; a hashed name contains `+`, so none of these can ever
        // equal one, even the one shaped like a hash.
        for plain in ["dQw4w9WgXcQ", "abc_123-XYZ", "id-0123456789abcdef"] {
            assert_eq!(FileOrganizer::safe_id_component(plain), plain);
        }
        let long = "a".repeat(65);
        for hostile in [
            "../../../.docker/config",
            "/etc/passwd",
            "..\\..\\x",
            "C:\\Windows\\x",
            "\\\\server\\share",
            "a/b",
            "..",
            ".",
            "",
            "фильм",
            "con",
            "LPT1",
            "COM0",
            "x\0y",
            long.as_str(),
        ] {
            let name = FileOrganizer::safe_id_component(hostile);
            assert!(
                name.len() == 19
                    && name.starts_with("id+")
                    && name[3..].bytes().all(|b| b.is_ascii_hexdigit()),
                "{hostile:?} -> {name}"
            );
        }
        assert_eq!(
            FileOrganizer::safe_id_component("a/b"),
            FileOrganizer::safe_id_component("a/b")
        );
        assert_ne!(
            FileOrganizer::safe_id_component("a/b"),
            FileOrganizer::safe_id_component("a/c")
        );
    }

    /// A crafted `v=` value used to become part of the organized file name.
    /// On Windows, which resolves `..` in the text of a path, that moved the
    /// download out of its folder; elsewhere the move failed. Either way the
    /// file must land in its quality folder.
    #[tokio::test]
    async fn a_hostile_url_id_cannot_move_the_download_out_of_its_folder() {
        let temp = tempfile::tempdir().expect("tempdir");
        let base_dir = temp.path().join("rustloader");
        let organizer = FileOrganizer {
            base_dir: base_dir.clone(),
            settings: OrganizationSettings::default(),
        };
        let video = VideoInfo {
            title: "clip".to_string(),
            url: "https://example.com/watch?v=../../../../escaped".to_string(),
            ..Default::default()
        };
        let target = organizer
            .determine_target_directory(&video, "1080p", &ContentType::Video)
            .expect("target dir");
        let source = temp.path().join("in.mp4");
        tokio::fs::write(&source, b"media").await.expect("write");

        let organized = organizer
            .organize_file(&source, &video, "1080p", &ContentType::Video)
            .await
            .expect("organize");

        assert_eq!(organized.parent(), Some(target.as_path()));
        assert_eq!(tokio::fs::read(&organized).await.expect("read"), b"media");
    }

    /// UI-03: a download saved to a chosen folder is organized inside that
    /// folder, not in the OS Downloads folder.
    #[tokio::test]
    async fn downloads_are_organized_inside_the_folder_they_were_saved_to() {
        let temp = tempfile::tempdir().expect("tempdir");
        let elsewhere = FileOrganizer {
            base_dir: temp.path().join("not-here"),
            settings: OrganizationSettings::default(),
        };
        let chosen = temp.path().join("Media");
        tokio::fs::create_dir(&chosen).await.expect("mkdir");
        let saved = chosen.join("clip.mp4");
        tokio::fs::write(&saved, b"media").await.expect("write");
        let video = VideoInfo {
            title: "clip".to_string(),
            url: "https://example.com/v".to_string(),
            ..Default::default()
        };

        let organized = elsewhere
            .rooted_beside(&saved)
            .organize_file(&saved, &video, "1080p", &ContentType::Video)
            .await
            .expect("organize");

        assert!(
            organized.starts_with(chosen.join("Rustloader").join("Videos")),
            "{organized:?}"
        );
        assert_eq!(tokio::fs::read(&organized).await.expect("read"), b"media");
        assert!(!temp.path().join("not-here").exists());
        let tree = temp.path().join("Rustloader");
        assert_eq!(
            elsewhere.rooted_beside(&tree.join("clip.mp4")).base_dir,
            tree,
            "a folder already named Rustloader is not nested again"
        );
    }

    #[test]
    fn hostile_quality_strings_stay_inside_the_name() {
        let organizer = FileOrganizer {
            base_dir: PathBuf::from("/base"),
            settings: OrganizationSettings::default(),
        };
        let video = VideoInfo {
            title: "clip".to_string(),
            url: "https://example.com/x".to_string(),
            ..Default::default()
        };
        let name = organizer.generate_filename(&video, "../../evil\\x", Some("../../id"), "mp4");
        assert!(!name.contains('/') && !name.contains('\\'), "{name}");
        assert!(!name.contains(".."), "{name}");
    }

    // ============================================================
    // NON-ASCII TITLE TRUNCATION
    // The length caps slice at fixed byte offsets, which used to
    // panic ("byte index N is not a char boundary") on any
    // Arabic/CJK/emoji title whose cap landed mid-character. The
    // panic fired inside the spawned download task, after the file
    // was already downloaded, leaving the task stuck on Downloading.
    // ============================================================

    /// 201 bytes of 3-byte characters: the 200-byte cap lands inside the 67th.
    #[test]
    fn sanitize_filename_truncates_cjk_without_panicking() {
        let name = "视".repeat(67);

        let out = FileOrganizer::sanitize_filename(&name);

        assert!(
            out.len() <= 200,
            "must respect the byte cap, got {}",
            out.len()
        );
        assert!(
            out.chars().all(|c| c == '视'),
            "must not corrupt characters"
        );
        assert!(!out.is_empty());
    }

    /// Same, on the extension-preserving branch: the cap becomes 196, which
    /// also lands mid-character.
    #[test]
    fn sanitize_filename_truncates_cjk_and_keeps_the_extension() {
        let name = format!("{}.mp4", "视".repeat(80));

        let out = FileOrganizer::sanitize_filename(&name);

        assert!(out.ends_with(".mp4"), "extension must survive, got {out}");
        assert!(
            out.len() <= 200,
            "must respect the byte cap, got {}",
            out.len()
        );
    }

    /// `truncate_title`'s cap (max_len - 3) lands inside a 2-byte character
    /// for Arabic text.
    #[test]
    fn truncate_title_cuts_arabic_on_a_char_boundary() {
        let title = "ب".repeat(100);

        let out = FileOrganizer::truncate_title(&title, 150);

        assert!(
            out.ends_with("..."),
            "truncation marker expected, got {out}"
        );
        assert!(out.len() <= 150, "must respect max_len, got {}", out.len());
        assert!(out.trim_end_matches('.').chars().all(|c| c == 'ب'));
    }

    /// An emoji title is 4-byte characters — every cap offset that is not a
    /// multiple of 4 used to panic.
    #[test]
    fn sanitize_filename_truncates_emoji_without_panicking() {
        let name = "🎬".repeat(60);

        let out = FileOrganizer::sanitize_filename(&name);

        assert!(
            out.len() <= 200,
            "must respect the byte cap, got {}",
            out.len()
        );
        assert!(out.chars().all(|c| c == '🎬'));
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(
            FileOrganizer::sanitize_filename("Test/Video:2024"),
            "Test_Video_2024"
        );
        assert_eq!(
            FileOrganizer::sanitize_filename("Hello <World>"),
            "Hello _World_"
        );
        assert_eq!(
            FileOrganizer::sanitize_filename("Normal Title"),
            "Normal Title"
        );
    }

    #[test]
    fn test_sanitize_filename_path_traversal() {
        // Test path traversal attack prevention
        // Note: ".." gets removed, then slashes become underscores, then underscores collapse
        assert_eq!(
            FileOrganizer::sanitize_filename("../../etc/passwd"),
            "_etc_passwd"
        );
        assert_eq!(
            FileOrganizer::sanitize_filename("..\\..\\windows\\system32"),
            "_windows_system32"
        );
        assert_eq!(
            FileOrganizer::sanitize_filename("normal/../secret"),
            "normal_secret"
        );
        assert_eq!(FileOrganizer::sanitize_filename("../../../root"), "_root");
    }

    #[test]
    fn test_sanitize_filename_hidden_files() {
        // Test hidden file prevention
        assert_eq!(FileOrganizer::sanitize_filename(".hidden"), "hidden");
        assert_eq!(FileOrganizer::sanitize_filename("...dots"), "dots");
        assert_eq!(FileOrganizer::sanitize_filename("."), "unnamed_file");
        assert_eq!(FileOrganizer::sanitize_filename(".."), "unnamed_file");
    }

    #[test]
    fn test_sanitize_filename_invalid_chars() {
        // Test invalid character removal
        assert_eq!(FileOrganizer::sanitize_filename("file:name"), "file_name");
        assert_eq!(FileOrganizer::sanitize_filename("what?"), "what_");
        assert_eq!(FileOrganizer::sanitize_filename("a/b\\c"), "a_b_c");
        assert_eq!(FileOrganizer::sanitize_filename("file<>name"), "file_name"); // <> becomes __, then collapses to _
        assert_eq!(FileOrganizer::sanitize_filename("bad*file"), "bad_file");
    }

    #[test]
    fn test_sanitize_filename_empty() {
        // Test empty string handling
        assert_eq!(FileOrganizer::sanitize_filename(""), "unnamed_file");
        assert_eq!(FileOrganizer::sanitize_filename("   "), "unnamed_file");
        assert_eq!(FileOrganizer::sanitize_filename("..."), "unnamed_file");
        assert_eq!(FileOrganizer::sanitize_filename("___"), "_");
    }

    #[test]
    fn test_sanitize_filename_normal() {
        // Test normal filenames pass through correctly
        assert_eq!(FileOrganizer::sanitize_filename("video.mp4"), "video.mp4");
        assert_eq!(
            FileOrganizer::sanitize_filename("My Video - 2025.mp4"),
            "My Video - 2025.mp4"
        );
        assert_eq!(
            FileOrganizer::sanitize_filename("simple_name"),
            "simple_name"
        );
    }

    #[test]
    fn test_sanitize_filename_length() {
        // Test length limiting with extension preservation
        let long_name = "a".repeat(300) + ".mp4";
        let result = FileOrganizer::sanitize_filename(&long_name);
        assert!(result.len() <= 200);
        assert!(result.ends_with(".mp4"));

        // Test length limiting without extension
        let long_name_no_ext = "b".repeat(250);
        let result2 = FileOrganizer::sanitize_filename(&long_name_no_ext);
        assert_eq!(result2.len(), 200);
    }

    #[test]
    fn test_sanitize_filename_collapse_underscores() {
        // Test multiple underscores collapse
        assert_eq!(FileOrganizer::sanitize_filename("file___name"), "file_name");
        assert_eq!(FileOrganizer::sanitize_filename("a____b"), "a_b");
    }

    #[test]
    fn test_get_quality_folder_high() {
        assert_eq!(FileOrganizer::get_quality_folder(1080), "HighQuality");
        assert_eq!(FileOrganizer::get_quality_folder(1440), "HighQuality");
        assert_eq!(FileOrganizer::get_quality_folder(2160), "HighQuality");
    }

    #[test]
    fn test_get_quality_folder_standard() {
        assert_eq!(FileOrganizer::get_quality_folder(720), "Standard");
        assert_eq!(FileOrganizer::get_quality_folder(480), "Standard");
    }

    #[test]
    fn test_get_quality_folder_low() {
        assert_eq!(FileOrganizer::get_quality_folder(360), "LowQuality");
        assert_eq!(FileOrganizer::get_quality_folder(240), "LowQuality");
        assert_eq!(FileOrganizer::get_quality_folder(0), "LowQuality");
    }

    #[test]
    fn test_create_date_folder_format() {
        let folder = FileOrganizer::create_date_folder();
        assert_eq!(folder.len(), 10);
        assert_eq!(folder.chars().nth(4), Some('-'));
        assert_eq!(folder.chars().nth(7), Some('-'));
    }

    #[test]
    fn test_quality_tier_detection() {
        assert_eq!(
            FileOrganizer::determine_quality_tier("1080p"),
            QualityTier::HighQuality
        );
        assert_eq!(
            FileOrganizer::determine_quality_tier("720p"),
            QualityTier::Standard
        );
        assert_eq!(
            FileOrganizer::determine_quality_tier("360p"),
            QualityTier::LowQuality
        );
        assert_eq!(
            FileOrganizer::determine_quality_tier("4K"),
            QualityTier::HighQuality
        );
    }

    #[test]
    fn test_detect_source_platform() {
        assert_eq!(
            FileOrganizer::detect_source_platform("https://www.youtube.com/watch?v=abc"),
            "YouTube"
        );
        assert_eq!(
            FileOrganizer::detect_source_platform("https://vimeo.com/123"),
            "Vimeo"
        );
        assert_eq!(
            FileOrganizer::detect_source_platform("https://twitter.com/user/status/123"),
            "Twitter"
        );
        assert_eq!(
            FileOrganizer::detect_source_platform("https://example.com/video"),
            "Web"
        );
    }

    #[test]
    fn test_extract_video_id() {
        assert_eq!(
            FileOrganizer::extract_video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            FileOrganizer::extract_video_id("https://youtu.be/dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            FileOrganizer::extract_video_id("https://www.youtube.com/watch?v=abc123&list=xyz"),
            Some("abc123")
        );
    }

    // ============================================================
    // DIRECTORY CONTRACT
    // In flight: `<library>/Temp/<task id>/`; finished: the library's
    // Videos/Audio trees; the library follows the folder the user chose.
    // ============================================================

    #[test]
    fn staged_paths_follow_the_chosen_folder() {
        let id = "7d3f2c1e-0000-4000-8000-000000000001";
        let staged = |chosen: &str| staged_output_path(Path::new(chosen), id);
        assert_eq!(
            staged("/Users/u/Downloads/clip.mp4"),
            Some(PathBuf::from(format!(
                "/Users/u/Downloads/Rustloader/Temp/{id}/clip.mp4"
            )))
        );
        // Another folder gets its own library.
        assert_eq!(
            staged("/Volumes/Media/clip.mp4"),
            Some(PathBuf::from(format!(
                "/Volumes/Media/Rustloader/Temp/{id}/clip.mp4"
            )))
        );
        // A folder already named Rustloader is the library: no nesting.
        assert_eq!(
            staged("/Users/u/Downloads/Rustloader/clip.mp4"),
            Some(PathBuf::from(format!(
                "/Users/u/Downloads/Rustloader/Temp/{id}/clip.mp4"
            )))
        );
        // A bare name is relative to the working folder, as before.
        assert_eq!(
            staged("clip.mp4"),
            Some(PathBuf::from(format!("./Rustloader/Temp/{id}/clip.mp4")))
        );
        let path = staged("/Volumes/Media/clip.mp4").expect("staged");
        assert_eq!(
            staged_library_root(&path, id),
            Some(PathBuf::from("/Volumes/Media/Rustloader"))
        );
    }

    /// A task id must be one plain name, so its folder can't climb out of
    /// `Temp` or land anywhere else.
    #[test]
    fn staged_paths_refuse_ids_that_are_not_one_name() {
        let chosen = Path::new("/d/clip.mp4");
        for id in ["", ".", "..", "../x", "a/b", "/abs", "a/", "./a"] {
            assert_eq!(staged_output_path(chosen, id), None, "{id:?}");
        }
        assert_eq!(staged_output_path(Path::new("/"), "id"), None);
        assert_eq!(staged_output_path(Path::new("/d/.."), "id"), None);
    }

    /// Only this task's own staging folder counts: not another task's, and
    /// not a download queued before staging existed (in the chosen folder).
    #[test]
    fn only_a_tasks_own_staging_folder_is_recognized() {
        let library = Path::new("/d/Rustloader");
        let file = library.join("Temp").join("task-a").join("clip.mp4");
        assert_eq!(
            staged_library_root(&file, "task-a"),
            Some(library.to_path_buf())
        );
        assert_eq!(staged_library_root(&file, "task-b"), None);
        assert_eq!(
            staged_library_root(Path::new("/d/clip.mp4"), "task-a"),
            None
        );
        assert_eq!(
            staged_library_root(Path::new("/d/Temp/clip.mp4"), "Temp"),
            None
        );
    }

    /// A finished staged download is organized into its own library — not
    /// into a `Rustloader` tree inside its temporary folder.
    #[test]
    fn a_staged_download_is_organized_into_its_library() {
        let elsewhere = FileOrganizer {
            base_dir: PathBuf::from("/not-here"),
            settings: OrganizationSettings::default(),
        };
        let staged =
            staged_output_path(Path::new("/Volumes/Media/clip.mp4"), "t1").expect("staged");
        assert_eq!(
            elsewhere.rooted_for(&staged, "t1").base_dir,
            PathBuf::from("/Volumes/Media/Rustloader")
        );
        // A download queued before staging: the tree beside it, as before.
        assert_eq!(
            elsewhere
                .rooted_for(Path::new("/Volumes/Media/clip.mp4"), "t1")
                .base_dir,
            PathBuf::from("/Volumes/Media/Rustloader")
        );
    }

    /// The fallback for file systems without hard links moves into a free
    /// name, and refuses a taken one without touching either file.
    #[tokio::test]
    async fn the_no_hard_link_fallback_never_replaces_a_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let from = temp.path().join("finished.mp4");
        let taken = temp.path().join("taken.mp4");
        let free = temp.path().join("free.mp4");
        tokio::fs::write(&from, "new").await.expect("write");
        tokio::fs::write(&taken, "old").await.expect("write");

        let refused = rename_into_claim(&from, &taken).await.expect_err("taken");
        assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(
            tokio::fs::read_to_string(&taken).await.expect("read"),
            "old"
        );
        assert_eq!(tokio::fs::read_to_string(&from).await.expect("read"), "new");

        rename_into_claim(&from, &free).await.expect("free");
        assert_eq!(tokio::fs::read_to_string(&free).await.expect("read"), "new");
        assert!(!from.exists());
    }

    /// Three downloads with one name, finished in the same second: three
    /// files, none overwritten (the timestamped name was reused before).
    #[tokio::test]
    async fn organizing_never_overwrites_an_existing_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let organizer = FileOrganizer {
            base_dir: temp.path().join("Rustloader"),
            settings: OrganizationSettings::default(),
        };
        let video = VideoInfo {
            title: "clip".to_string(),
            url: "https://example.com/v".to_string(),
            ..Default::default()
        };
        let mut organized = Vec::new();
        for n in 0..3 {
            let source = temp.path().join(format!("in{n}.mp4"));
            tokio::fs::write(&source, format!("media {n}"))
                .await
                .expect("write");
            organized.push(
                organizer
                    .organize_file(&source, &video, "720p", &ContentType::Video)
                    .await
                    .expect("organize"),
            );
            assert!(!source.exists(), "moved, not copied");
        }
        let distinct: std::collections::HashSet<_> = organized.iter().collect();
        assert_eq!(distinct.len(), 3, "{organized:?}");
        for (n, path) in organized.iter().enumerate() {
            assert_eq!(
                tokio::fs::read_to_string(path).await.expect("read"),
                format!("media {n}"),
                "{path:?}"
            );
        }
    }
}
