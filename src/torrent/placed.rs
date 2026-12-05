//! A finished torrent's files, read where the library holds them. The engine
//! is given this in place of its own file storage when a finished torrent is
//! checked again or seeded: it can read those files and do nothing else to
//! them. A file that is not as it was when it was opened is not read again.

use anyhow::bail;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{ManagedTorrentShared, TorrentMetadata};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

struct Opened {
    file: File,
    len: u64,
    modified: Option<SystemTime>,
}

struct Files {
    /// By place in the torrent. `None`: not downloaded, gone, not a plain
    /// file, or not the length the torrent gives.
    slots: Vec<Option<Opened>>,
    changed: AtomicBool,
}

/// The files of one finished torrent, opened for reading.
#[derive(Clone)]
pub(super) struct Placed(Arc<Files>);

impl Placed {
    /// Open what is there. `files` is by place in the torrent: where the
    /// file should be and how long, or `None` for one that was not
    /// downloaded.
    pub(super) fn open(files: &[Option<(PathBuf, u64)>]) -> Self {
        let slots = files
            .iter()
            .map(|file| {
                let (path, len) = file.as_ref()?;
                opened(path, *len)
            })
            .collect();
        Self(Arc::new(Files {
            slots,
            changed: AtomicBool::new(false),
        }))
    }

    /// How many files are open.
    pub(super) fn open_files(&self) -> usize {
        self.0.slots.iter().flatten().count()
    }

    /// By place in the torrent: the file is there, a plain file of the
    /// torrent's length.
    pub(super) fn present(&self) -> Vec<bool> {
        self.0.slots.iter().map(Option::is_some).collect()
    }

    /// A file was found changed at a read, after it was opened.
    pub(super) fn changed(&self) -> bool {
        self.0.changed.load(Ordering::Relaxed)
    }
}

/// A plain file of exactly `len` bytes, not a link to one.
fn opened(path: &Path, len: u64) -> Option<Opened> {
    let seen = std::fs::symlink_metadata(path).ok()?;
    if !seen.is_file() || seen.len() != len {
        return None;
    }
    let file = File::open(path).ok()?;
    let held = file.metadata().ok()?;
    // The file opened is the one looked at, not one swapped in between.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (held.dev(), held.ino()) != (seen.dev(), seen.ino()) {
            return None;
        }
    }
    Some(Opened {
        file,
        len: held.len(),
        modified: held.modified().ok(),
    })
}

impl StorageFactory for Placed {
    type Storage = Placed;

    fn create(&self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> anyhow::Result<Placed> {
        Ok(self.clone())
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

impl TorrentStorage for Placed {
    fn init(&mut self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        // The engine asks this of the file before the one a piece begins in.
        if buf.is_empty() {
            return Ok(());
        }
        let Some(Some(opened)) = self.0.slots.get(file_id) else {
            bail!("the file is not in the library");
        };
        let now = opened.file.metadata()?;
        if now.len() != opened.len || now.modified().ok() != opened.modified {
            self.0.changed.store(true, Ordering::Relaxed);
            bail!("the file changed after it was opened");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            opened.file.read_exact_at(buf, offset)?;
            Ok(())
        }
        // shortcut: macOS is the released platform; a positioned read for
        // Windows goes here if torrents are ever shipped there.
        #[cfg(not(unix))]
        {
            let _ = (offset, buf);
            bail!("finished torrents can't be read on this system yet")
        }
    }

    fn pwrite_all(&self, _: usize, _: u64, _: &[u8]) -> anyhow::Result<()> {
        bail!("a finished torrent's files are not written to")
    }

    // Nothing of the library's is ever deleted, resized or created here.
    fn remove_file(&self, _: usize, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove_directory_if_empty(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn ensure_file_length(&self, _: usize, _: u64) -> anyhow::Result<()> {
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(self.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    fn only_plain_files_of_the_right_length_are_read_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let whole = dir.path().join("whole.bin");
        std::fs::write(&whole, b"0123456789").unwrap();
        let short = dir.path().join("short.bin");
        std::fs::write(&short, b"0123").unwrap();
        let link = dir.path().join("link.bin");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&whole, &link).unwrap();

        let placed = Placed::open(&[
            Some((whole.clone(), 10)),
            None,
            Some((short, 10)),
            Some((link, 10)),
            Some((dir.path().join("gone.bin"), 10)),
            Some((dir.path().to_path_buf(), 10)),
        ]);
        assert_eq!(placed.open_files(), 1);
        let mut buf = [0u8; 4];
        placed.pread_exact(0, 3, &mut buf).unwrap();
        assert_eq!(&buf, b"3456");
        for absent in 1..=6 {
            assert!(placed.pread_exact(absent, 0, &mut buf).is_err(), "{absent}");
        }
        // Past the end is an error, not zeros.
        assert!(placed.pread_exact(0, 8, &mut buf).is_err());
        // The engine reads nothing of a file where a piece begins on the
        // byte after its last, and of an empty one: no fault, whichever
        // file it is. A peer that asked for that piece would be dropped.
        for file in 0..=6 {
            placed.pread_exact(file, 0, &mut []).unwrap();
        }

        assert!(placed.pwrite_all(0, 0, b"XXXX").is_err());
        placed.remove_file(0, &whole).unwrap();
        placed.ensure_file_length(0, 0).unwrap();
        placed.remove_directory_if_empty(dir.path()).unwrap();
        assert_eq!(std::fs::read(&whole).unwrap(), b"0123456789");
        assert!(!placed.changed());
    }

    #[test]
    #[cfg_attr(
        not(unix),
        ignore = "a finished torrent's files are read on Unix only (B-TOR-007)"
    )]
    fn a_file_that_changed_after_it_was_opened_is_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("film.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        let placed = Placed::open(&[Some((path.clone(), 10))]);
        let mut buf = [0u8; 4];
        placed.pread_exact(0, 0, &mut buf).unwrap();

        // Written in place, same length, a later time.
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        std::io::Write::write_all(&mut &file, b"XXXXXXXXXX").unwrap();
        file.set_modified(later).unwrap();
        assert!(placed.pread_exact(0, 0, &mut buf).is_err());
        assert!(placed.changed());
        assert_eq!(&buf, b"0123", "nothing of the new contents was handed over");
        // What a clone the engine took reads is the same.
        let taken = placed.take().unwrap();
        assert!(taken.pread_exact(0, 0, &mut buf).is_err());
    }
}
