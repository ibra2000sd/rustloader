//! Where a finished torrent's files go: out of its task's staging folder
//! (I-13) and into `<library>/Torrents`.

use super::Downloaded;
use crate::utils::organizer::{move_no_clobber, staged_library_root, FileOrganizer};
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};

/// The names tried for one torrent in the library: its own, then ` (2)` on.
const NAMES_TRIED: usize = 1000;

/// Move the files a torrent downloaded from `staged`, the folder its task
/// was given, into the library that folder belongs to. Nothing in the
/// library is replaced: a name that is taken gets ` (2)`. Each file is
/// marked as downloaded (I-15), moved or not. What is left in `staged` is
/// then deleted: the stubs of the files that were not selected.
///
/// Returns the file of a single-file torrent, or the folder of any other.
/// A `staged` that is not this task's staging folder is left as it is.
pub async fn into_library(
    staged: &Path,
    task_id: &str,
    name: &str,
    done: &Downloaded,
) -> std::io::Result<PathBuf> {
    // Marked where they are: the move keeps the mark, and a move that fails
    // leaves no finished file without it.
    for file in &done.files {
        crate::utils::platform::mark_downloaded(&staged.join(file));
    }
    let Some(library) = staged_library_root(staged, task_id) else {
        return Ok(staged.to_path_buf());
    };
    let torrents = library.join("Torrents");
    tokio::fs::create_dir_all(&torrents).await?;

    let placed = match done.files.as_slice() {
        [file] if done.single_file => {
            let from = staged.join(file);
            let mut placed = None;
            for to in free_names(&torrents, file) {
                match move_no_clobber(&from, &to).await {
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                    moved => {
                        moved?;
                        placed = Some(to);
                        break;
                    }
                }
            }
            placed.ok_or_else(|| Error::from(ErrorKind::AlreadyExists))?
        }
        files => {
            // A folder made here is this torrent's alone, so the moves into
            // it replace nothing.
            let mut folder = None;
            for to in free_names(&torrents, &FileOrganizer::sanitize_filename(name)) {
                match tokio::fs::create_dir(&to).await {
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                    made => {
                        made?;
                        folder = Some(to);
                        break;
                    }
                }
            }
            let folder = folder.ok_or_else(|| Error::from(ErrorKind::AlreadyExists))?;
            for file in files {
                let to = folder.join(file);
                if let Some(parent) = to.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::rename(staged.join(file), &to).await?;
            }
            folder
        }
    };
    discard_staged(staged, task_id).await;
    Ok(placed)
}

/// Delete a torrent task's staging folder and everything in it. For a task
/// that was cancelled or removed, or whose files have moved to the library.
/// Only the task's own folder under `Temp` goes, and a symlink put in its
/// place is not followed.
pub async fn discard_staged(staged: &Path, task_id: &str) {
    if staged_library_root(staged, task_id).is_none() {
        return;
    }
    let real_dir = tokio::fs::symlink_metadata(staged)
        .await
        .is_ok_and(|meta| meta.is_dir());
    if real_dir {
        if let Err(e) = tokio::fs::remove_dir_all(staged).await {
            tracing::warn!("Kept the torrent's folder {}: {e}", staged.display());
        }
    }
    if let Some(task_dir) = staged.parent() {
        let _ = tokio::fs::remove_dir(task_dir).await;
    }
}

/// Delete the files a finished torrent downloaded: `files`, by their path
/// inside the torrent, under `root`, which is what [`into_library`]
/// returned. The folders they leave empty go too, `root` last. Anything
/// else under `root` stays, and so then does `root`.
///
/// Only plain files are deleted, each by a path with no link in it, and
/// only directly under a folder named `Torrents`: any other `root` is
/// refused. Returns how many files were deleted.
pub fn delete_placed(root: &Path, single_file: bool, files: &[String]) -> std::io::Result<usize> {
    let refused = |why: &str| Error::new(ErrorKind::InvalidInput, why.to_string());
    let in_torrents = root
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "Torrents");
    if !in_torrents {
        return Err(refused("not in the library's Torrents folder"));
    }
    let plain = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    let folder = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if single_file {
        if !plain(root) {
            return Ok(0);
        }
        std::fs::remove_file(root)?;
        return Ok(1);
    }
    if !folder(root) {
        return Ok(0);
    }
    // Before anything is deleted: every path stays inside the folder.
    let named = |file: &String| {
        Path::new(file)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    };
    if !files.iter().all(named) {
        return Err(refused("a file's path leaves the torrent's folder"));
    }
    let mut deleted = 0;
    // Deepest first, so a folder is tried after the folders inside it.
    let mut folders = std::collections::BTreeSet::new();
    for file in files {
        let inside = Path::new(file);
        let mut at = root.to_path_buf();
        let mut real = true;
        for part in inside.parent().into_iter().flat_map(Path::components) {
            at.push(part);
            real = real && folder(&at);
            folders.insert((std::cmp::Reverse(at.components().count()), at.clone()));
        }
        let path = root.join(inside);
        if real && plain(&path) {
            std::fs::remove_file(&path)?;
            deleted += 1;
        }
    }
    folders.insert((std::cmp::Reverse(0), root.to_path_buf()));
    for (_, dir) in folders {
        if !folder(&dir) {
            continue;
        }
        // What Finder leaves in a folder it has shown is not the user's.
        let finder = dir.join(".DS_Store");
        let only_finder = std::fs::read_dir(&dir)
            .is_ok_and(|mut entries| entries.all(|e| e.is_ok_and(|e| e.path() == finder)));
        if only_finder && plain(&finder) {
            let _ = std::fs::remove_file(&finder);
        }
        // Fails on a folder that still holds something: it stays.
        let _ = std::fs::remove_dir(&dir);
    }
    Ok(deleted)
}

/// `name`, then `name (2)`, `name (3)`…, the number before the extension.
fn free_names(dir: &Path, name: &str) -> impl Iterator<Item = PathBuf> {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    let (stem, extension) = (stem.to_string(), extension.to_string());
    let first = dir.join(name);
    let dir = dir.to_path_buf();
    std::iter::once(first)
        .chain((2..=NAMES_TRIED).map(move |n| dir.join(format!("{stem} ({n}){extension}"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(root: &Path, files: &[(&str, &str)]) -> PathBuf {
        let staged = root.join("Rustloader/Temp/task-1/My Torrent");
        for (path, text) in files {
            let path = staged.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        }
        staged
    }

    fn done(single_file: bool, files: &[&str]) -> Downloaded {
        Downloaded {
            single_file,
            files: files.iter().map(|file| file.to_string()).collect(),
        }
    }

    #[tokio::test]
    async fn selected_files_move_to_the_library_and_stubs_are_deleted() {
        let root = tempfile::tempdir().expect("tempdir");
        let staged = staged(
            root.path(),
            &[("a.txt", "A"), ("sub/b.txt", "B"), ("sub/stub.bin", "")],
        );
        let placed = into_library(
            &staged,
            "task-1",
            "My: Torrent",
            &done(false, &["a.txt", "sub/b.txt"]),
        )
        .await
        .expect("placed");
        assert_eq!(placed, root.path().join("Rustloader/Torrents/My_ Torrent"));
        assert_eq!(
            std::fs::read_to_string(placed.join("a.txt")).expect("a"),
            "A"
        );
        assert_eq!(
            std::fs::read_to_string(placed.join("sub/b.txt")).expect("b"),
            "B"
        );
        assert!(!placed.join("sub/stub.bin").exists());
        assert!(!root.path().join("Rustloader/Temp/task-1").exists());
        // Its neighbour under Temp, and Temp itself, are not this task's.
        assert!(root.path().join("Rustloader/Temp").exists());
    }

    #[tokio::test]
    async fn a_taken_name_is_never_replaced() {
        let root = tempfile::tempdir().expect("tempdir");
        let library = root.path().join("Rustloader/Torrents");
        std::fs::create_dir_all(library.join("My Torrent")).expect("mkdir");
        std::fs::write(library.join("My Torrent/a.txt"), "old").expect("write");
        std::fs::write(library.join("film.mkv"), "old").expect("write");
        std::fs::write(library.join("film (2).mkv"), "older").expect("write");

        let folder = staged(root.path(), &[("a.txt", "new")]);
        let placed = into_library(&folder, "task-1", "My Torrent", &done(false, &["a.txt"]))
            .await
            .expect("placed");
        assert_eq!(placed, library.join("My Torrent (2)"));
        assert_eq!(
            std::fs::read_to_string(library.join("My Torrent/a.txt")).expect("old"),
            "old"
        );

        let single = staged(root.path(), &[("film.mkv", "new")]);
        let placed = into_library(&single, "task-1", "film.mkv", &done(true, &["film.mkv"]))
            .await
            .expect("placed");
        assert_eq!(placed, library.join("film (3).mkv"));
        assert_eq!(std::fs::read_to_string(&placed).expect("new"), "new");
        assert_eq!(
            std::fs::read_to_string(library.join("film.mkv")).expect("old"),
            "old"
        );
    }

    #[test]
    fn deleting_a_torrent_takes_its_own_files_and_nothing_else() {
        let root = tempfile::tempdir().expect("tempdir");
        let torrents = root.path().join("Rustloader/Torrents");
        let folder = torrents.join("My Torrent");
        std::fs::create_dir_all(folder.join("sub/deep")).expect("mkdir");
        for file in ["a.txt", "sub/b.txt", "sub/deep/c.txt", "sub/mine.txt"] {
            std::fs::write(folder.join(file), "x").expect("write");
        }
        std::fs::write(folder.join("sub/deep/.DS_Store"), "finder").expect("write");
        let files: Vec<String> = ["a.txt", "sub/b.txt", "sub/deep/c.txt", "gone.txt"]
            .iter()
            .map(|file| file.to_string())
            .collect();
        assert_eq!(delete_placed(&folder, false, &files).expect("deleted"), 3);
        // The user's own file, and so its folders, are still there.
        assert!(folder.join("sub/mine.txt").exists());
        assert!(!folder.join("a.txt").exists());
        assert!(!folder.join("sub/deep").exists());

        // With nothing of the user's in it, the folder goes too.
        std::fs::remove_file(folder.join("sub/mine.txt")).expect("remove");
        assert_eq!(delete_placed(&folder, false, &files).expect("deleted"), 0);
        assert!(!folder.exists());
        assert!(torrents.exists());

        // A torrent of one file is that file.
        let film = torrents.join("film.mkv");
        std::fs::write(&film, "x").expect("write");
        std::fs::write(torrents.join("other.mkv"), "x").expect("write");
        assert_eq!(delete_placed(&film, true, &[]).expect("deleted"), 1);
        assert!(!film.exists());
        assert!(torrents.join("other.mkv").exists());
        assert_eq!(delete_placed(&film, true, &[]).expect("gone already"), 0);
    }

    #[test]
    fn deleting_a_torrent_follows_no_link_and_leaves_no_other_folder() {
        let root = tempfile::tempdir().expect("tempdir");
        let precious = root.path().join("precious");
        std::fs::create_dir_all(precious.join("sub")).expect("mkdir");
        std::fs::write(precious.join("a.txt"), "keep").expect("write");
        std::fs::write(precious.join("sub/b.txt"), "keep").expect("write");
        let files = vec!["a.txt".to_string(), "sub/b.txt".to_string()];

        // Not under a Torrents folder: refused, whatever it holds.
        assert!(delete_placed(&precious, false, &files).is_err());
        assert!(delete_placed(&precious.join("a.txt"), true, &[]).is_err());

        let torrents = root.path().join("Rustloader/Torrents");
        std::fs::create_dir_all(&torrents).expect("mkdir");
        // A path that climbs out is refused before anything is deleted.
        let folder = torrents.join("Climber");
        std::fs::create_dir_all(&folder).expect("mkdir");
        std::fs::write(folder.join("a.txt"), "x").expect("write");
        let climbing = vec!["a.txt".to_string(), "../../../precious/a.txt".to_string()];
        assert!(delete_placed(&folder, false, &climbing).is_err());
        assert!(folder.join("a.txt").exists());
        assert!(delete_placed(&folder, false, &["/etc/hosts".to_string()]).is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            // The torrent's folder replaced by a link to another folder.
            let linked = torrents.join("Linked");
            symlink(&precious, &linked).expect("symlink");
            assert_eq!(delete_placed(&linked, false, &files).expect("left"), 0);
            // A folder inside it replaced by a link, and a file by a link.
            let folder = torrents.join("Half");
            std::fs::create_dir_all(&folder).expect("mkdir");
            symlink(precious.join("sub"), folder.join("sub")).expect("symlink");
            symlink(precious.join("a.txt"), folder.join("a.txt")).expect("symlink");
            assert_eq!(delete_placed(&folder, false, &files).expect("left"), 0);
            // A single file that is a link.
            let film = torrents.join("film.mkv");
            symlink(precious.join("a.txt"), &film).expect("symlink");
            assert_eq!(delete_placed(&film, true, &[]).expect("left"), 0);
            assert!(std::fs::symlink_metadata(&film).is_ok());
        }
        assert_eq!(
            std::fs::read_to_string(precious.join("a.txt")).expect("a"),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(precious.join("sub/b.txt")).expect("b"),
            "keep"
        );
    }

    #[tokio::test]
    async fn only_a_tasks_own_staging_folder_is_touched() {
        let root = tempfile::tempdir().expect("tempdir");
        let elsewhere = root.path().join("Downloads/My Torrent");
        std::fs::create_dir_all(&elsewhere).expect("mkdir");
        std::fs::write(elsewhere.join("a.txt"), "A").expect("write");
        let placed = into_library(&elsewhere, "task-1", "My Torrent", &done(false, &["a.txt"]))
            .await
            .expect("left");
        assert_eq!(placed, elsewhere);
        discard_staged(&elsewhere, "task-1").await;
        assert!(elsewhere.join("a.txt").exists());

        // Another task's id: not this task's folder.
        let folder = staged(root.path(), &[("a.txt", "A")]);
        discard_staged(&folder, "task-2").await;
        assert!(folder.join("a.txt").exists());

        // A symlink where the folder should be is not followed.
        #[cfg(unix)]
        {
            let target = root.path().join("precious");
            std::fs::create_dir_all(&target).expect("mkdir");
            std::fs::write(target.join("keep.txt"), "keep").expect("write");
            let link = root.path().join("Rustloader/Temp/task-9/My Torrent");
            std::fs::create_dir_all(link.parent().expect("parent")).expect("mkdir");
            std::os::unix::fs::symlink(&target, &link).expect("symlink");
            discard_staged(&link, "task-9").await;
            assert!(target.join("keep.txt").exists());
        }
    }
}
