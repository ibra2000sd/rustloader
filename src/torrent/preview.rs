//! What a torrent holds, shown before anything is downloaded, and the checks
//! Rustloader makes on its file names. The engine already refuses `..`, a
//! separator inside a raw name, an empty name and exact duplicates; these
//! checks run on the decoded names, which are what reaches the disk.

use super::TorrentError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The most files one torrent may list. The engine keeps one file open per
/// listed file while the torrent is active.
pub const MAX_FILES: usize = 4096;

/// The longest file or folder name in bytes: the limit of APFS and HFS+.
const MAX_NAME_BYTES: usize = 255;

/// The longest path inside the torrent, in bytes. A macOS path ends at 1024;
/// this leaves room for the library folder in front.
const MAX_PATH_BYTES: usize = 700;

/// One file as the metadata lists it, before any check.
#[derive(Debug, Clone)]
pub struct RawFile {
    /// Folder names, then the file name, decoded.
    pub components: Vec<String>,
    pub length: u64,
    /// BEP 47 padding: never written to disk, never shown.
    pub padding: bool,
}

/// One downloadable file of a torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewFile {
    /// Its place in the torrent's file list: what a selection names.
    pub index: usize,
    /// Its path inside the torrent, with `/` between folders.
    pub path: String,
    pub length: u64,
}

/// A torrent whose metadata is known and whose file names passed the checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentPreview {
    /// The v1 info-hash: 40 lowercase hex digits.
    pub info_hash: String,
    /// The torrent's name, for display.
    pub name: String,
    /// One file and no folder of its own.
    pub single_file: bool,
    /// Every file that can be downloaded, in the torrent's order.
    pub files: Vec<PreviewFile>,
    /// The size of all of `files`.
    pub total_bytes: u64,
    pub piece_length: u32,
    pub trackers: Vec<String>,
    /// BEP 27: peers come from the torrent's own tracker only.
    pub private: bool,
    /// BEP 52: it carries a v2 description as well. Its v1 one is used.
    #[serde(default)]
    pub hybrid: bool,
}

impl TorrentPreview {
    /// Check the listed files and describe the torrent. A torrent with one
    /// name Rustloader won't write is refused whole: the engine writes the
    /// names as they are, so there is no renaming one file.
    pub fn new(
        info_hash: String,
        name: Option<&str>,
        single_file: bool,
        raw: &[RawFile],
        piece_length: u32,
        trackers: Vec<String>,
        private: bool,
    ) -> Result<Self, TorrentError> {
        let listed = raw.iter().filter(|file| !file.padding).count();
        if listed == 0 {
            return Err(TorrentError::BadTorrentFile("it lists no files".into()));
        }
        if listed > MAX_FILES {
            return Err(TorrentError::TooManyFiles(listed));
        }
        // Padding is never written, but every entry is held and counted: at
        // most one goes with each file.
        if raw.len() > 2 * MAX_FILES {
            return Err(TorrentError::TooManyFiles(raw.len()));
        }

        let mut files = Vec::with_capacity(listed);
        let mut seen = HashSet::with_capacity(listed);
        let mut folders = HashSet::new();
        let mut total_bytes = 0u64;
        for (index, file) in raw.iter().enumerate() {
            if file.padding {
                continue;
            }
            let path = file.components.join("/");
            if file.components.is_empty() {
                return Err(unsafe_path(&path, "it has no name"));
            }
            for name in &file.components {
                check_name(name).map_err(|why| unsafe_path(&path, why))?;
            }
            if path.len() > MAX_PATH_BYTES {
                return Err(unsafe_path(&path, "its path is too long"));
            }
            // The default macOS volume holds one file per name whatever its
            // letter case. The engine catches what is left (two spellings of
            // one accented letter) when it creates the files.
            let key = path.to_lowercase();
            for (at, _) in key.match_indices('/') {
                folders.insert(key[..at].to_string());
            }
            if !seen.insert(key) {
                return Err(unsafe_path(
                    &path,
                    "another file has the same name, or differs only by letter case",
                ));
            }
            total_bytes = total_bytes
                .checked_add(file.length)
                .ok_or_else(|| TorrentError::BadTorrentFile("its sizes don't add up".into()))?;
            files.push(PreviewFile {
                index,
                path,
                length: file.length,
            });
        }
        if let Some(clash) = files
            .iter()
            .find(|file| folders.contains(&file.path.to_lowercase()))
        {
            return Err(unsafe_path(
                &clash.path,
                "it is listed as a file and as a folder",
            ));
        }

        let name = name
            .map(display_name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("torrent-{}", info_hash.get(..8).unwrap_or(&info_hash)));
        Ok(Self {
            info_hash,
            name,
            single_file,
            files,
            total_bytes,
            piece_length,
            trackers,
            private,
            hybrid: false,
        })
    }

    /// The size of the files a selection names.
    pub fn selected_bytes(&self, selected: &HashSet<usize>) -> u64 {
        self.files
            .iter()
            .filter(|file| selected.contains(&file.index))
            .map(|file| file.length)
            .sum()
    }
}

fn unsafe_path(path: &str, why: &str) -> TorrentError {
    TorrentError::UnsafePath(format!("\"{}\": {why}", display_name(path)))
}

/// A name with nothing in it that changes how the line around it is drawn.
fn display_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control() && !reorders_text(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

/// The characters that make text draw in another order than it is stored:
/// `evil\u{202E}4pm.exe` shows as `evilexe.mp4`.
pub(crate) fn reorders_text(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// One folder or file name, as it would be written.
fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name == "." || name == ".." {
        return Err("a name is empty or only dots");
    }
    if name.len() > MAX_NAME_BYTES {
        return Err("a name is longer than 255 bytes");
    }
    if name.contains(['/', '\\']) {
        return Err("a name holds a path separator");
    }
    if name.chars().any(char::is_control) {
        return Err("a name holds a control character");
    }
    if name.chars().any(reorders_text) {
        return Err("a name hides its real ending");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";

    fn file(path: &[&str], length: u64) -> RawFile {
        RawFile {
            components: path.iter().map(|part| part.to_string()).collect(),
            length,
            padding: false,
        }
    }

    fn preview(raw: &[RawFile]) -> Result<TorrentPreview, TorrentError> {
        TorrentPreview::new(HASH.into(), Some("Album"), false, raw, 65536, vec![], false)
    }

    fn refused(raw: &[RawFile]) -> String {
        match preview(raw) {
            Err(TorrentError::UnsafePath(why)) => why,
            other => panic!("not refused as unsafe: {other:?}"),
        }
    }

    #[test]
    fn files_keep_their_place_in_the_list_and_padding_is_left_out() {
        let pad = RawFile {
            components: vec![".pad".into(), "1234".into()],
            length: 1234,
            padding: true,
        };
        let raw = [
            file(&["cd1", "01 – مقدمة.flac"], 1000),
            pad,
            file(&["cd1", "02 – 音楽 🎵.flac"], 2000),
            file(&["cover.jpg"], 30),
        ];
        let preview = preview(&raw).expect("preview");
        assert_eq!(preview.name, "Album");
        assert_eq!(preview.total_bytes, 3030);
        let listed: Vec<_> = preview
            .files
            .iter()
            .map(|f| (f.index, f.path.as_str(), f.length))
            .collect();
        assert_eq!(
            listed,
            [
                (0, "cd1/01 – مقدمة.flac", 1000),
                (2, "cd1/02 – 音楽 🎵.flac", 2000),
                (3, "cover.jpg", 30)
            ]
        );
        assert_eq!(preview.selected_bytes(&HashSet::from([2, 3, 99])), 2030);
    }

    #[test]
    fn a_name_that_would_leave_the_folder_or_break_the_disk_is_refused() {
        let long = "a".repeat(MAX_NAME_BYTES + 1);
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "/etc/passwd",
            "a\\b",
            "nul\0byte",
            "line\nbreak",
            "evil\u{202E}4pm.exe",
            long.as_str(),
        ] {
            refused(&[file(&["ok", bad], 1)]);
            refused(&[file(&[bad, "ok"], 1)]);
        }
        refused(&[RawFile {
            components: vec![],
            length: 1,
            padding: false,
        }]);
        let deep: Vec<String> = (0..8).map(|_| "b".repeat(100)).collect();
        let deep: Vec<&str> = deep.iter().map(String::as_str).collect();
        assert!(refused(&[file(&deep, 1)]).contains("too long"));
    }

    #[test]
    fn two_files_one_disk_name_is_refused() {
        assert!(
            refused(&[file(&["A", "x.txt"], 1), file(&["a", "X.TXT"], 1)]).contains("letter case")
        );
        assert!(refused(&[file(&["x.txt"], 1), file(&["x.txt"], 1)]).contains("same name"));
        assert!(refused(&[file(&["Data"], 1), file(&["data", "x.txt"], 1)])
            .contains("as a file and as a folder"));
        // A name that only starts like a folder is not that folder.
        preview(&[file(&["data.txt"], 1), file(&["data", "x.txt"], 1)]).expect("distinct");
    }

    #[test]
    fn the_file_count_is_bounded_and_an_empty_list_is_refused() {
        let many: Vec<RawFile> = (0..=MAX_FILES)
            .map(|i| file(&[&format!("f{i}")], 1))
            .collect();
        assert_eq!(
            preview(&many),
            Err(TorrentError::TooManyFiles(MAX_FILES + 1))
        );
        preview(&many[..MAX_FILES]).expect("at the limit");
        let padding = RawFile {
            padding: true,
            ..file(&[".pad", "1"], 1)
        };
        let mut padded = vec![padding; 2 * MAX_FILES];
        padded.push(file(&["a"], 1));
        assert_eq!(
            preview(&padded),
            Err(TorrentError::TooManyFiles(2 * MAX_FILES + 1))
        );
        preview(&padded[1..]).expect("a file and its share of padding");
        assert!(matches!(preview(&[]), Err(TorrentError::BadTorrentFile(_))));
        assert!(matches!(
            preview(&[file(&["a"], u64::MAX), file(&["b"], 1)]),
            Err(TorrentError::BadTorrentFile(_))
        ));
    }

    #[test]
    fn a_missing_or_unprintable_name_falls_back_to_the_hash() {
        let raw = [file(&["a"], 1)];
        for name in [None, Some(""), Some(" \n\u{202E} ")] {
            let preview =
                TorrentPreview::new(HASH.into(), name, true, &raw, 1, vec![], true).expect("ok");
            assert_eq!(preview.name, "torrent-dd8255ec");
        }
        let named =
            TorrentPreview::new(HASH.into(), Some(" My\tFile "), true, &raw, 1, vec![], true)
                .expect("ok");
        assert_eq!(named.name, "MyFile");
    }
}
