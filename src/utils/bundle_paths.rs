//! macOS application bundle path resolution
//!
//! This module provides robust path resolution that works correctly whether the application
//! is launched from Terminal, Finder, Dock, Spotlight, or from the macOS app bundle.
//!
//! **Why this is necessary:**
//! When launched from Terminal, the current working directory (cwd) is usually the project
//! directory or user's home. However, when launched from Finder/Dock/Spotlight via LaunchServices,
//! the cwd is "/" (root), and relative paths fail silently or resolve to wrong locations.
//!
//! This module resolves all paths using standard macOS conventions:
//! - Application Support: ~/Library/Application Support/Rustloader/
//! - Downloads: ~/Downloads/ (never relative paths like ./downloads)
//! - User Home: Explicitly resolved from environment or pwd module

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tracing::{debug, warn};

/// The validated data directory, resolved once per process.
static APP_SUPPORT_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Rustloader's private data directory: `~/Library/Application
/// Support/Rustloader/` on macOS. It holds the database (and the journal
/// SQLite writes beside it), the download event log and the browser bridge's
/// cookie files.
///
/// Created on first use. On Unix it must belong to the owner of the home
/// directory, and it is made owner-only. There is deliberately no fallback
/// location: the old shared `/tmp/Rustloader` let other local users create
/// the directory first and place files that SQLite reads back as part of the
/// database.
pub fn try_app_support_dir() -> Result<PathBuf, String> {
    if let Some(dir) = APP_SUPPORT_DIR.get() {
        return Ok(dir.clone());
    }
    let dir = app_support_location().ok_or_else(|| {
        "Rustloader could not find your home folder, so it has nowhere private to keep \
         its data."
            .to_string()
    })?;

    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "Rustloader could not create its data folder {}: {e}",
            dir.display()
        )
    })?;
    secure_data_dir(&dir)?;

    debug!("App support directory: {:?}", dir);
    Ok(APP_SUPPORT_DIR.get_or_init(|| dir).clone())
}

/// The data directory, checked as [`try_app_support_dir`] checks it, but only
/// if it already exists: looking must not create it (the CLI never does).
pub fn existing_app_support_dir() -> Option<PathBuf> {
    if let Some(dir) = APP_SUPPORT_DIR.get() {
        return Some(dir.clone());
    }
    app_support_location().filter(|dir| dir.is_dir())?;
    try_app_support_dir().ok()
}

/// Where the data directory belongs, without creating or checking it.
fn app_support_location() -> Option<PathBuf> {
    dirs::preference_dir()
        .and_then(|parent| {
            // dirs::preference_dir() returns ~/Library/Preferences on macOS
            // We want ~/Library/Application Support instead
            parent
                .parent()
                .map(|lib| lib.join("Application Support").join("Rustloader"))
        })
        .or_else(|| {
            dirs::home_dir().map(|home| {
                home.join("Library")
                    .join("Application Support")
                    .join("Rustloader")
            })
        })
}

/// [`try_app_support_dir`] for code that runs after `main` has verified it
/// with [`check_app_data_ready`]; panics with that error otherwise.
pub fn get_app_support_dir() -> PathBuf {
    try_app_support_dir().unwrap_or_else(|e| panic!("{e}"))
}

#[cfg(unix)]
fn secure_data_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let meta = std::fs::metadata(dir).map_err(|e| {
        format!(
            "Rustloader could not inspect its data folder {}: {e}",
            dir.display()
        )
    })?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    // No exemption for root: a root process using another user's directory
    // would read and write where that user controls the files.
    if euid != meta.uid() {
        return Err(format!(
            "Rustloader's data folder {} belongs to another user, so it is not safe to use. \
             Fix its owner or remove it, then start Rustloader again.",
            dir.display()
        ));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
            format!(
                "Rustloader could not make its data folder {} private: {e}",
                dir.display()
            )
        })?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn secure_data_dir(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// Startup check for the GUI, which keeps its database there. Err, with a
/// message for the user, when the data directory can't be established or a
/// `rustloader.db-wal` sits beside the database: Rustloader never runs its
/// database in WAL mode, so that file came from elsewhere, and SQLite would
/// apply it on open. Nothing is deleted or moved.
pub fn check_app_data_ready() -> Result<(), String> {
    try_app_support_dir()?;
    match stray_wal_error(&get_database_path()) {
        Some(message) => Err(message),
        None => Ok(()),
    }
}

/// Take the one-window lock on the data directory: two GUI processes would
/// share the event log, the bridge ports and the installed engine updates.
/// Keep the returned file open for the life of the process; the system drops
/// the lock when the process ends, however it ends. `Ok(None)` when another
/// Rustloader holds it.
pub fn lock_instance() -> Result<Option<std::fs::File>, String> {
    lock_instance_in(&try_app_support_dir()?)
}

fn lock_instance_in(dir: &Path) -> Result<Option<std::fs::File>, String> {
    let path = dir.join("rustloader.lock");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    // Never through a symlink left under this name, never waiting on a FIFO.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options
        .open(&path)
        .map_err(|e| format!("Rustloader could not create {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        // A folder that can't be locked at all (some network volumes) must
        // not keep Rustloader from starting.
        Err(std::fs::TryLockError::Error(e)) => {
            warn!("Cannot lock {}: {e}; continuing without it", path.display());
            Ok(Some(file))
        }
    }
}

fn stray_wal_error(db_path: &Path) -> Option<String> {
    let mut wal = db_path.as_os_str().to_os_string();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    wal.symlink_metadata().ok()?;
    // A database switched to WAL mode (by another tool) keeps committed data
    // in its `-wal` after a crash; that file is genuine and must not be
    // refused.
    if is_wal_mode_database(db_path) {
        return None;
    }
    Some(format!(
        "Rustloader found a file it did not create next to its database:\n\n{}\n\n\
             SQLite would read it as part of the database, so Rustloader will not open the \
             database while it is there. Move that file out of the folder (Rustloader has not \
             deleted or changed it), then start Rustloader again.",
        wal.display()
    ))
}

/// Whether `db_path` is an SQLite database whose header says WAL mode: file
/// format write and read versions (offsets 18 and 19) are 2 for WAL and 1 for
/// rollback journalling (https://sqlite.org/fileformat.html).
fn is_wal_mode_database(db_path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; 20];
    std::fs::File::open(db_path)
        .and_then(|mut db| db.read_exact(&mut header))
        .is_ok()
        && header.starts_with(b"SQLite format 3\0")
        && header[18] == 2
        && header[19] == 2
}

/// `Some(message)` when `dir` is the data directory or inside it. Downloads
/// must never land there: a file named like the database's WAL or journal
/// would be read back as part of the database. `None` when no data directory
/// can be established, as then there is nothing there to protect.
pub fn download_dir_conflict(dir: &Path) -> Option<String> {
    download_dir_conflict_with(dir, &protected_data_dir()?)
}

/// The directory downloads are kept out of: the established data directory,
/// or where it belongs when it can't be established (the CLI still runs).
pub fn protected_data_dir() -> Option<PathBuf> {
    try_app_support_dir().ok().or_else(app_support_location)
}

/// [`download_dir_conflict`] against an explicit data directory.
pub fn download_dir_conflict_with(dir: &Path, data_dir: &Path) -> Option<String> {
    is_same_or_inside(dir, data_dir).then(|| {
        format!(
            "refusing to use output directory {}: it is inside Rustloader's data folder {}, \
             which holds its database, download log and browser cookies. Choose a different \
             download folder.",
            dir.display(),
            data_dir.display()
        )
    })
}

/// Whether `candidate` is `protected` or lies inside it once symlinks, `.`,
/// `..` and (where the file system ignores it) letter case are resolved.
/// Parts that don't exist yet are judged by their deepest existing ancestor.
/// Anything that can't be resolved counts as inside.
fn is_same_or_inside(candidate: &Path, protected: &Path) -> bool {
    let (Some(candidate), Some(protected)) = (
        resolve_existing_prefix(candidate),
        resolve_existing_prefix(protected),
    ) else {
        return true;
    };
    if candidate.starts_with(&protected) {
        return true;
    }

    // The same directory reached by another path (a bind mount, say).
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(target) = std::fs::metadata(&protected) {
            return candidate
                .ancestors()
                .filter_map(|dir| std::fs::metadata(dir).ok())
                .any(|dir| dir.dev() == target.dev() && dir.ino() == target.ino());
        }
        false
    }

    // Windows file systems compare names case-insensitively.
    #[cfg(not(unix))]
    {
        let fold = |path: &Path| -> Vec<String> {
            path.components()
                .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
                .collect()
        };
        let (candidate, protected) = (fold(&candidate), fold(&protected));
        candidate.len() >= protected.len() && candidate[..protected.len()] == protected[..]
    }
}

/// `path` made absolute, with symlinks resolved as far as it exists and the
/// not-yet-existing tail appended unchanged. `None` when the tail climbs out
/// with `..`, which can't be judged before it exists.
fn resolve_existing_prefix(path: &Path) -> Option<PathBuf> {
    let path = std::path::absolute(if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    })
    .ok()?;
    let mut tail = Vec::new();
    let mut base = path.as_path();
    loop {
        if let Ok(mut resolved) = std::fs::canonicalize(base) {
            resolved.extend(tail.iter().rev());
            return Some(resolved);
        }
        let Some(parent) = base.parent() else {
            // Not even the root exists (an unplugged drive, an offline share):
            // nothing here can be inside a directory that does, so compare
            // the path as written.
            return Some(path);
        };
        tail.push(base.file_name()?.to_os_string());
        base = parent;
    }
}

/// Get the database path for Rustloader.
///
/// Returns: `$HOME/Library/Application Support/Rustloader/rustloader.db`
pub fn get_database_path() -> PathBuf {
    get_app_support_dir().join("rustloader.db")
}

/// Get the downloads directory.
///
/// Returns: `$HOME/Downloads/` on macOS
///
/// This uses the platform-standard Downloads directory, never relative paths.
/// Falls back to ~/Downloads if the standard lookup fails.
pub fn get_downloads_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or_else(|| {
            warn!("Could not determine Downloads directory, using /tmp");
            PathBuf::from("/tmp")
        })
}

/// Get a path for a file in the downloads directory.
///
/// # Arguments
/// * `filename` - The name of the file (e.g., "my_video.mp4")
///
/// Returns: `$HOME/Downloads/{filename}`
pub fn get_download_file_path(filename: &str) -> PathBuf {
    get_downloads_dir().join(filename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_window_cannot_take_the_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock_instance_in(dir.path()).unwrap();
        assert!(first.is_some());
        assert!(lock_instance_in(dir.path()).unwrap().is_none());
        // What a restart does: the first lets go, the next one takes over.
        drop(first);
        assert!(lock_instance_in(dir.path()).unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn the_lock_is_never_taken_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, dir.path().join("rustloader.lock")).unwrap();
        assert!(lock_instance_in(dir.path()).is_err());
        assert!(!elsewhere.exists(), "the link's target was created");
    }

    #[test]
    fn test_app_support_dir_is_not_relative() {
        let path = get_app_support_dir();
        assert!(path.is_absolute(), "App support dir must be absolute path");
        // The "Library/Application Support" layout is a macOS convention. On
        // other platforms `get_app_support_dir()` still returns an absolute
        // path (asserted above) but with a platform-specific layout, so only
        // assert the macOS convention on macOS.
        #[cfg(target_os = "macos")]
        assert!(
            path.to_string_lossy()
                .contains("Library/Application Support"),
            "Path must follow macOS convention"
        );
    }

    #[test]
    fn test_database_path_is_not_relative() {
        let path = get_database_path();
        assert!(path.is_absolute(), "Database path must be absolute path");
        assert!(
            path.to_string_lossy().ends_with("rustloader.db"),
            "Database path must end with rustloader.db"
        );
    }

    #[test]
    fn test_downloads_dir_is_not_relative() {
        let path = get_downloads_dir();
        assert!(path.is_absolute(), "Downloads dir must be absolute path");
        // Could contain Downloads or /tmp depending on system
        let path_str = path.to_string_lossy();
        assert!(
            path_str.contains("Downloads") || path_str.contains("/tmp"),
            "Path should point to Downloads or tmp"
        );
    }

    #[test]
    fn test_download_file_path_is_not_relative() {
        let path = get_download_file_path("test_video.mp4");
        assert!(path.is_absolute(), "Download file path must be absolute");
        assert!(
            path.to_string_lossy().ends_with("test_video.mp4"),
            "Path must include filename"
        );
    }

    #[test]
    fn test_app_support_dir_is_accessible() {
        // This test verifies the directory can be created
        let dir = get_app_support_dir();
        assert!(
            std::fs::metadata(&dir).is_ok(),
            "App support dir should be accessible after creation"
        );
    }

    /// A temporary root holding a stand-in data directory and a sibling.
    fn layout() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().expect("tempdir");
        let data = root.path().join("Data");
        let other = root.path().join("Downloads");
        std::fs::create_dir_all(&data).expect("create data");
        std::fs::create_dir_all(&other).expect("create other");
        (root, data, other)
    }

    #[test]
    fn the_data_dir_and_anything_under_it_count_as_inside() {
        let (_root, data, _other) = layout();
        std::fs::create_dir_all(data.join("bridge")).expect("create child");

        assert!(is_same_or_inside(&data, &data));
        assert!(is_same_or_inside(&data.join("bridge"), &data));
        assert!(
            is_same_or_inside(&data.join("not").join("created").join("yet"), &data),
            "a destination that doesn't exist yet is judged by where it would be created"
        );
    }

    #[test]
    fn siblings_and_parents_are_outside() {
        let (root, data, other) = layout();

        assert!(!is_same_or_inside(&other, &data));
        assert!(!is_same_or_inside(&other.join("new"), &data));
        assert!(!is_same_or_inside(root.path(), &data));
        assert!(!is_same_or_inside(&root.path().join("Data2"), &data));
    }

    #[test]
    fn dot_dot_is_resolved_before_comparing() {
        let (_root, data, other) = layout();

        assert!(is_same_or_inside(
            &other.join("..").join("Data").join("x"),
            &data
        ));
        assert!(!is_same_or_inside(
            &data.join("..").join("Downloads"),
            &data
        ));
        // `..` after a part that doesn't exist yet: Windows removes it from
        // the text the same way it will when creating the folder, so the
        // answer is exact; POSIX resolves it on disk, where it can't be judged
        // yet, so it is refused.
        assert_eq!(
            is_same_or_inside(&other.join("missing").join("..").join("x"), &data),
            cfg!(unix)
        );
    }

    #[test]
    fn letter_case_follows_the_file_system() {
        let (root, data, _other) = layout();
        let respelled = root.path().join("DATA");
        let case_insensitive = respelled.exists();

        assert_eq!(
            is_same_or_inside(&respelled.join("x"), &data),
            case_insensitive,
            "on a case-insensitive disk DATA is the data dir; otherwise it is another folder"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_into_the_data_dir_counts_as_inside() {
        let (root, data, _other) = layout();
        let link = root.path().join("Shortcut");
        std::os::unix::fs::symlink(&data, &link).expect("symlink");

        assert!(is_same_or_inside(&link, &data));
        assert!(is_same_or_inside(&link.join("new"), &data));
    }

    #[test]
    fn the_refusal_names_both_folders_for_the_cli() {
        let (_root, data, other) = layout();

        assert_eq!(download_dir_conflict_with(&other, &data), None);
        let message = download_dir_conflict_with(&data, &data).expect("refused");
        // `cli::is_local_output_error` shows messages with this phrase verbatim.
        assert!(message.contains("output directory"), "{message}");
        assert!(message.contains(&data.display().to_string()), "{message}");
    }

    #[test]
    fn a_stray_wal_beside_the_database_is_reported_and_left_alone() {
        let (_root, data, _other) = layout();
        let db = data.join("rustloader.db");
        std::fs::write(&db, b"db").expect("write db");
        assert_eq!(stray_wal_error(&db), None);

        let wal = data.join("rustloader.db-wal");
        std::fs::write(&wal, b"planted").expect("write wal");
        let message = stray_wal_error(&db).expect("a stray WAL is reported");
        assert!(message.contains(&wal.display().to_string()), "{message}");
        assert_eq!(
            std::fs::read(&wal).expect("still there"),
            b"planted",
            "the file is neither deleted nor changed"
        );
    }

    #[test]
    fn a_wal_beside_a_wal_mode_database_is_its_own() {
        let (_root, data, _other) = layout();
        let db = data.join("rustloader.db");
        std::fs::write(data.join("rustloader.db-wal"), b"wal").expect("write wal");

        let mut header = b"SQLite format 3\0".to_vec();
        header.extend_from_slice(&[0x10, 0x00, 1, 1]);
        std::fs::write(&db, &header).expect("rollback-mode header");
        assert!(
            stray_wal_error(&db).is_some(),
            "rollback mode: the WAL is foreign"
        );

        header[18] = 2;
        header[19] = 2;
        std::fs::write(&db, &header).expect("WAL-mode header");
        assert_eq!(
            stray_wal_error(&db),
            None,
            "WAL mode: the WAL holds its data"
        );

        std::fs::remove_file(&db).expect("remove db");
        assert!(
            stray_wal_error(&db).is_some(),
            "no database: refused, not applied"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_shared_data_dir_is_made_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (_root, data, _other) = layout();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o777)).expect("chmod");

        secure_data_dir(&data).expect("secure");

        let mode = std::fs::metadata(&data).expect("stat").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
