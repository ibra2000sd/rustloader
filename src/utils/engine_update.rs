//! Updating the video engine (yt-dlp) from its official releases, started
//! only by the user. See docs/engineering/next-generation/UPDATE_FLOW.md.
//!
//! An update is installed beside the bundled engine, never over it: the
//! release's checksum list is trusted only once its OpenPGP signature
//! verifies with yt-dlp's key, pinned in the build (`assets/keys/`); the
//! official onedir build is then downloaded, checked against that SHA-256,
//! unpacked and checked again into a staging folder, asked for its version,
//! and only then moved into place. `current` names the version in use from
//! the next launch; removing it goes back to the bundled engine. Nothing runs
//! before its checksum matches.

use crate::utils::openpgp::{self, RsaKey};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// yt-dlp's latest release, from GitHub's API.
pub const RELEASES_API: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
/// Where its release files are: `<base>/<version>/<file>`.
pub const DOWNLOADS: &str = "https://github.com/yt-dlp/yt-dlp/releases/download";

/// The official macOS onedir build and the executable inside it.
const ASSET: &str = "yt-dlp_macos.zip";
const EXECUTABLE: &str = "yt-dlp_macos";
const CHECKSUMS: &str = "SHA2-256SUMS";
const SIGNATURE: &str = "SHA2-256SUMS.sig";

const MAX_CHECKSUMS: u64 = 1024 * 1024;
const MAX_SIGNATURE: u64 = 64 * 1024;
const MAX_DOWNLOAD: u64 = 300 * 1024 * 1024;
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
/// A binary macOS hasn't seen before can take about a minute on its first run.
const VERSION_TIMEOUT: Duration = Duration::from_secs(150);
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// yt-dlp's release-signing key (fingerprint
/// AC0C BBE6 848D 6A87 3464 AF4E 57CF 6593 3B5A 7581), from its repository's
/// `public.key`; see `assets/keys/README.md`.
pub fn yt_dlp_key() -> &'static RsaKey {
    static KEY: OnceLock<RsaKey> = OnceLock::new();
    KEY.get_or_init(|| {
        RsaKey::from_packets(include_bytes!("../../assets/keys/yt-dlp.gpg"))
            .expect("the pinned yt-dlp key parses (tested)")
    })
}

/// An installed update chosen for use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    pub version: String,
    pub executable: PathBuf,
    /// Holds a `yt-dlp` link to the executable, to put first on `PATH`.
    pub bin_dir: PathBuf,
}

/// Where updates live: a folder inside the private data folder, which must
/// already exist and pass its checks.
pub fn components_dir() -> Option<PathBuf> {
    crate::utils::bundle_paths::existing_app_support_dir()
        .map(|dir| dir.join("components").join("yt-dlp"))
}

/// The update this launch uses, resolved once: `PATH` (set at startup), the
/// extractor and Settings all see the same engine until the next launch,
/// whatever is installed or chosen meanwhile.
pub fn in_use() -> Option<&'static Active> {
    static IN_USE: OnceLock<Option<Active>> = OnceLock::new();
    IN_USE
        .get_or_init(|| active_in(&components_dir()?))
        .as_ref()
}

/// The update chosen for the next launch, if any (it may not be running yet).
pub fn chosen_version() -> Option<String> {
    active_in(&components_dir()?).map(|a| a.version)
}

/// The update `current` names, if it is installed whole.
fn active_in(root: &Path) -> Option<Active> {
    let version = std::fs::read_to_string(root.join("current")).ok()?;
    installed_in(root, version.trim())
}

fn installed_in(root: &Path, version: &str) -> Option<Active> {
    if !is_version(version) {
        return None;
    }
    let dir = root.join(version);
    let executable = dir.join(EXECUTABLE);
    let bin_dir = dir.join("bin");
    (executable.is_file() && bin_dir.join("yt-dlp").is_file()).then(|| Active {
        version: version.to_string(),
        executable,
        bin_dir,
    })
}

/// Make `version` the one used from the next launch (a rename).
async fn choose(root: &Path, version: &str) -> Result<(), String> {
    let pointer = root.join(".current.tmp");
    tokio::fs::write(&pointer, version)
        .await
        .map_err(|e| format!("couldn't record the update ({e})"))?;
    tokio::fs::rename(&pointer, root.join("current"))
        .await
        .map_err(|e| format!("couldn't record the update ({e})"))
}

/// yt-dlp's versions are dates: `YYYY.MM.DD`, sometimes with a fourth part.
/// Also the guard that keeps a version usable as a folder name.
pub fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    (3..=4).contains(&parts.len())
        && parts[0].len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `latest` is a later release than `in_use`.
pub fn is_newer(latest: &str, in_use: &str) -> bool {
    let key = |v: &str| -> Option<Vec<u32>> { v.split('.').map(|p| p.parse().ok()).collect() };
    match (key(latest), key(in_use)) {
        (Some(latest), Some(in_use)) => latest > in_use,
        _ => false,
    }
}

/// Only HTTPS, and only GitHub's own hosts, may be followed to.
fn redirect_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| {
            host == "github.com"
                || host == "api.github.com"
                || host.ends_with(".githubusercontent.com")
        })
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("rustloader/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("too many redirects")
            } else if redirect_allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("redirected away from GitHub")
            }
        }))
        .build()
        .map_err(|e| format!("couldn't start a connection ({e})"))
}

fn network_reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "GitHub didn't answer in time".to_string()
    } else if e.is_connect() {
        "no internet connection".to_string()
    } else {
        format!("the download failed ({e})")
    }
}

/// The version of yt-dlp's latest release.
pub async fn latest_version(api: &str) -> Result<String, String> {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
    }
    let response = client()?
        .get(api)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| network_reason(&e))?;
    let status = response.status();
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        return Err("GitHub is limiting checks right now; try again later".to_string());
    }
    if !status.is_success() {
        return Err(format!("GitHub answered {status}"));
    }
    let body = response.text().await.map_err(|e| network_reason(&e))?;
    let release: Release =
        serde_json::from_str(&body).map_err(|_| "GitHub gave an unexpected answer".to_string())?;
    if !is_version(&release.tag_name) {
        return Err("GitHub gave an unexpected answer".to_string());
    }
    Ok(release.tag_name)
}

/// The version the yt-dlp at `path` reports, bounded and isolated from
/// stray config files.
pub async fn version_of(path: &Path) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(path);
    crate::extractor::ytdlp::isolate_ytdlp(&mut cmd);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(VERSION_TIMEOUT, cmd.output()).await {
        Err(_) => Err("it didn't answer in time".to_string()),
        Ok(Err(e)) => Err(format!("it couldn't run ({e})")),
        Ok(Ok(out)) if !out.status.success() => Err(format!("it exited with {}", out.status)),
        Ok(Ok(out)) => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
    }
}

/// Download, verify, unpack and install `version` under `root`; it is used
/// from the next launch. `running` is the update this launch runs from: its
/// folder is never removed or replaced. `key` must have signed the release's
/// checksums (`yt_dlp_key()`). On any failure nothing changes.
pub async fn install(
    downloads: &str,
    version: &str,
    root: &Path,
    running: Option<&str>,
    key: &RsaKey,
) -> Result<(), String> {
    if !is_version(version) {
        return Err("that isn't a version".to_string());
    }
    if running == Some(version) {
        // Already on disk and running: choose it again, touch nothing.
        return match installed_in(root, version) {
            Some(_) => choose(root, version).await,
            None => Err("that version is in use; restart Rustloader first".to_string()),
        };
    }
    if active_in(root).is_some_and(|a| a.version == version) {
        return Ok(());
    }
    tokio::fs::create_dir_all(root)
        .await
        .map_err(|e| format!("couldn't create {} ({e})", root.display()))?;
    let staging = root.join(format!(".staging-{version}"));
    let archive = root.join(format!(".download-{version}.zip"));
    let result = stage(downloads, version, &staging, &archive, key).await;
    let _ = tokio::fs::remove_file(&archive).await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(e);
    }

    // Into place, then switch `current`; both are renames.
    let installed = root.join(version);
    if installed.exists() {
        // A leftover that was never made current.
        tokio::fs::remove_dir_all(&installed)
            .await
            .map_err(|e| format!("couldn't replace {} ({e})", installed.display()))?;
    }
    tokio::fs::rename(&staging, &installed)
        .await
        .map_err(|e| format!("couldn't move the update into place ({e})"))?;
    let previous = active_in(root).map(|a| a.version);
    choose(root, version).await?;
    prune(root, &[Some(version), previous.as_deref(), running]).await;
    Ok(())
}

/// Download and check everything into `staging`.
async fn stage(
    downloads: &str,
    version: &str,
    staging: &Path,
    archive: &Path,
    key: &RsaKey,
) -> Result<(), String> {
    let client = client()?;
    let base = format!("{}/{version}", downloads.trim_end_matches('/'));

    let sums = fetch_to_memory(&client, &format!("{base}/{CHECKSUMS}"), MAX_CHECKSUMS).await?;
    // The checksums mean nothing until the release's signature vouches for them.
    let signature = fetch_to_memory(&client, &format!("{base}/{SIGNATURE}"), MAX_SIGNATURE).await?;
    if let Err(e) = openpgp::verify(key, &sums, &signature) {
        tracing::warn!("engine update {version}: the checksum signature {e}");
        return Err("the update couldn't be verified".to_string());
    }
    let expected = expected_checksum(&String::from_utf8_lossy(&sums), ASSET)
        .ok_or("the release lists no checksum for the macOS build")?;
    let actual = fetch_to_file(&client, &format!("{base}/{ASSET}"), archive, MAX_DOWNLOAD).await?;
    if actual != expected {
        return Err("the download didn't match its published checksum".to_string());
    }

    let listing = run_tool("/usr/bin/zipinfo", &["-1".as_ref(), archive.as_os_str()]).await?;
    let listing = String::from_utf8_lossy(&listing);
    check_entries(&listing)?;
    // Before unpacking: a link entry could make a later one land elsewhere.
    let long = run_tool("/usr/bin/zipinfo", &[archive.as_os_str()]).await?;
    let entries = listing.lines().filter(|l| !l.is_empty()).count();
    if !only_files_and_folders(&String::from_utf8_lossy(&long), entries) {
        return Err("the download contains a link or an entry of an unexpected kind".to_string());
    }
    let totals = run_tool("/usr/bin/zipinfo", &["-t".as_ref(), archive.as_os_str()]).await?;
    match unpacked_size(&String::from_utf8_lossy(&totals)) {
        Some(size) if size <= MAX_UNPACKED => {}
        _ => return Err("the download is larger than an engine can be".to_string()),
    }

    let _ = tokio::fs::remove_dir_all(staging).await;
    tokio::fs::create_dir_all(staging)
        .await
        .map_err(|e| format!("couldn't create {} ({e})", staging.display()))?;
    run_tool(
        "/usr/bin/ditto",
        &[
            "-x".as_ref(),
            "-k".as_ref(),
            archive.as_os_str(),
            staging.as_os_str(),
        ],
    )
    .await?;
    check_tree(staging)?;

    let executable = staging.join(EXECUTABLE);
    if !executable.is_file() {
        return Err("the download has no engine in it".to_string());
    }
    let reported = version_of(&executable)
        .await
        .map_err(|e| format!("the new engine didn't start: {e}"))?;
    if reported != version {
        return Err(format!("the new engine reports {reported}, not {version}"));
    }
    let bin = staging.join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| format!("couldn't finish the update ({e})"))?;
    std::os::unix::fs::symlink(Path::new("..").join(EXECUTABLE), bin.join("yt-dlp"))
        .map_err(|e| format!("couldn't finish the update ({e})"))?;
    Ok(())
}

async fn fetch_to_memory(client: &reqwest::Client, url: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut response = checked_response(client, url).await?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| network_reason(&e))? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > max {
            return Err("a release file is larger than expected".to_string());
        }
    }
    Ok(body)
}

/// Write the body to `path`, returning its SHA-256 in hex.
async fn fetch_to_file(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    max: u64,
) -> Result<String, String> {
    let mut response = checked_response(client, url).await?;
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(|e| format!("couldn't save the download ({e})"))?;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| network_reason(&e))? {
        written += chunk.len() as u64;
        if written > max {
            return Err("the download is larger than expected".to_string());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("couldn't save the download ({e})"))?;
    }
    file.flush()
        .await
        .map_err(|e| format!("couldn't save the download ({e})"))?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

async fn checked_response(
    client: &reqwest::Client,
    url: &str,
) -> Result<reqwest::Response, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| network_reason(&e))?;
    if !response.status().is_success() {
        return Err(format!("GitHub answered {}", response.status()));
    }
    Ok(response)
}

/// The SHA-256 a `SHA2-256SUMS` file lists for `name`.
fn expected_checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// Every entry must stay inside the folder it is unpacked into.
fn check_entries(listing: &str) -> Result<(), String> {
    for entry in listing.lines().filter(|l| !l.is_empty()) {
        let path = Path::new(entry);
        let escapes = path.is_absolute()
            || entry.contains('\\')
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
        if escapes {
            return Err(format!("the download has an unsafe entry ({entry})"));
        }
    }
    Ok(())
}

/// Whether every entry in `zipinfo`'s long listing is a Unix-made regular
/// file or folder ("-rwxr-xr-x  3.0 unx …"), one line per entry. A link, or
/// an entry whose kind the listing can't show (a DOS-style mode), fails.
fn only_files_and_folders(long: &str, entries: usize) -> bool {
    let lines: Vec<&str> = long.lines().collect();
    // "Archive: …", "Zip file size: …", the entries, then "N files, …".
    let Some(body) = lines.get(2..lines.len().saturating_sub(1)) else {
        return false;
    };
    body.len() == entries
        && body.iter().all(|line| {
            let mut tokens = line.split_whitespace();
            let mode = tokens.next().unwrap_or("");
            let host = tokens.nth(1);
            mode.len() == 10
                && (mode.starts_with('-') || mode.starts_with('d'))
                && host == Some("unx")
        })
}

/// The uncompressed total from `zipinfo -t`: "N files, X bytes uncompressed, …".
fn unpacked_size(totals: &str) -> Option<u64> {
    let before = totals.split(" bytes uncompressed").next()?;
    before.rsplit(", ").next()?.trim().parse().ok()
}

/// Nothing but folders and regular files.
fn check_tree(dir: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("couldn't check the update ({e})"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("couldn't check the update ({e})"))?;
        let kind = entry
            .file_type()
            .map_err(|e| format!("couldn't check the update ({e})"))?;
        if kind.is_dir() {
            check_tree(&entry.path())?;
        } else if !kind.is_file() {
            return Err(format!(
                "the download has an unexpected item ({})",
                entry.path().display()
            ));
        }
    }
    Ok(())
}

/// I-1: bounded, and killed when the timeout drops it.
async fn run_tool(program: &str, args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(TOOL_TIMEOUT, cmd.output()).await {
        Err(_) => Err(format!("{program} didn't finish in time")),
        Ok(Err(e)) => Err(format!("{program} couldn't run ({e})")),
        Ok(Ok(out)) if !out.status.success() => {
            Err(format!("{program} couldn't read the download"))
        }
        Ok(Ok(out)) => Ok(out.stdout),
    }
}

/// Remove installed versions other than `keep`: the new one, the one before
/// it (to go back to) and the one this launch runs from.
async fn prune(root: &Path, keep: &[Option<&str>]) {
    let Ok(mut entries) = tokio::fs::read_dir(root).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if is_version(&name) && !keep.contains(&Some(name.as_str())) {
            let _ = tokio::fs::remove_dir_all(entry.path()).await;
        }
    }
}

/// How long an install's files must have sat untouched before they count as
/// left behind. An install finishes or fails within minutes.
const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);

/// Remove what an install that was cut short (a crash, a forced quit) left
/// under `root`: its staging folder, its download and a half-written
/// pointer. For the process holding the one-window lock, at startup.
pub fn sweep_leftovers(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let ours = name.starts_with(".staging-")
            || name.starts_with(".download-")
            || name == ".current.tmp";
        // The lock doesn't rule out an install in another process: 0.12.0
        // and older never take it. What was written lately may be in use.
        let settled = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= LEFTOVER_AGE);
        if !ours || !settled {
            continue;
        }
        let removed = if name.starts_with(".staging-") {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = removed {
            tracing::warn!("Could not remove the leftover {}: {e}", path.display());
        }
    }
}

/// From the next launch, use the engine bundled with Rustloader.
pub fn use_bundled(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(root.join("current")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_cut_short_install_left_is_swept() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        std::fs::create_dir_all(root.join(".staging-2099.01.02/bin")).unwrap();
        std::fs::write(root.join(".staging-2099.01.02/bin/yt-dlp"), "half").unwrap();
        std::fs::write(root.join(".download-2099.01.02.zip"), "half").unwrap();
        std::fs::write(root.join(".current.tmp"), "2099.01.02").unwrap();
        std::fs::create_dir_all(root.join("2099.01.01/bin")).unwrap();
        std::fs::write(root.join("current"), "2099.01.01").unwrap();
        std::fs::write(root.join("notes.txt"), "not ours").unwrap();
        // What another copy of the app may be installing right now.
        std::fs::create_dir(root.join(".staging-2099.01.03")).unwrap();
        std::fs::write(root.join(".download-2099.01.03.zip"), "arriving").unwrap();
        let long_ago = std::time::SystemTime::now() - 2 * LEFTOVER_AGE;
        for name in [
            ".staging-2099.01.02",
            ".download-2099.01.02.zip",
            ".current.tmp",
            "2099.01.01",
            "current",
            "notes.txt",
        ] {
            let entry = std::fs::File::open(root.join(name)).unwrap();
            entry.set_modified(long_ago).unwrap();
        }

        sweep_leftovers(root);

        let mut left: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                ".download-2099.01.03.zip",
                ".staging-2099.01.03",
                "2099.01.01",
                "current",
                "notes.txt"
            ]
        );
        // A folder that isn't there is nothing to sweep.
        sweep_leftovers(&root.join("missing"));
    }

    #[test]
    fn versions_are_dates() {
        assert!(is_version("2026.11.23"));
        assert!(is_version("2026.11.23.1"));
        for bad in [
            "",
            "2026.11",
            "nightly",
            "2026.11.23/..",
            "../x",
            "2026.1a.2",
            "26.11.23",
        ] {
            assert!(!is_version(bad), "{bad:?}");
        }
        assert!(is_newer("2026.12.1", "2026.11.23"));
        assert!(is_newer("2026.11.23.1", "2026.11.23"));
        assert!(!is_newer("2026.11.23", "2026.11.23"));
        assert!(!is_newer("2026.07.04", "2026.11.23"));
        assert!(!is_newer("2026.12.01", "stable"));
    }

    #[test]
    fn only_github_over_https_may_be_followed() {
        let ok = |u: &str| redirect_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://release-assets.githubusercontent.com/x"));
        assert!(ok("https://github.com/yt-dlp/yt-dlp/releases/download/x"));
        assert!(!ok("http://release-assets.githubusercontent.com/x"));
        assert!(!ok("https://githubusercontent.com.evil.example/x"));
        assert!(!ok("https://evilgithubusercontent.com/x"));
    }

    #[test]
    fn the_checksum_for_the_macos_build_is_found() {
        // The layout of yt-dlp 2026.11.23's SHA2-256SUMS.
        let sums = "57654854886d0398a798895aadf5173e2749fbb5e249b9f3728022ab376e11fb  yt-dlp_macos\n\
                    43fc87fc581f64b48c366ce20b9cacb9c2949cc1ac4b9eca56fe25ac52dbb63b  yt-dlp_macos.zip\n";
        assert_eq!(
            expected_checksum(sums, "yt-dlp_macos.zip").as_deref(),
            Some("43fc87fc581f64b48c366ce20b9cacb9c2949cc1ac4b9eca56fe25ac52dbb63b")
        );
        assert_eq!(expected_checksum(sums, "yt-dlp_linux.zip"), None);
        assert_eq!(
            expected_checksum("nothex  yt-dlp_macos.zip", "yt-dlp_macos.zip"),
            None
        );
    }

    #[test]
    fn entries_must_stay_inside() {
        assert!(check_entries("yt-dlp_macos\n_internal/\n_internal/Python\n").is_ok());
        for bad in ["../evil", "/etc/x", "a/../../b", "a\\..\\b"] {
            assert!(check_entries(bad).is_err(), "{bad:?}");
        }
    }

    /// The layout of yt-dlp 2026.11.23's `zipinfo` listing (162 entries, all
    /// `unx`, every one a file or a folder).
    #[test]
    fn only_unix_files_and_folders_pass() {
        let listing = |second: &str| {
            format!(
                "Archive:  x.zip\n\
                 Zip file size: 1 bytes, number of entries: 2\n\
                 drwxr-xr-x  3.0 unx        0 bx stor 26-Nov-24 02:35 _internal/\n\
                 {second}\n\
                 2 files, 46 bytes uncompressed, 40 bytes compressed:  13.0%\n"
            )
        };
        let file = "-rwxr-xr-x  3.0 unx 10674624 bx defN 26-Nov-24 02:35 yt-dlp_macos";
        assert!(only_files_and_folders(&listing(file), 2));
        assert!(
            !only_files_and_folders(&listing(file), 3),
            "a line per entry"
        );
        for bad in [
            "lrwxr-xr-x  3.0 unx       23 bx stor 26-Nov-24 02:35 lib",
            "-rw-a--     2.0 fat       23 bx stor 26-Nov-24 02:35 lib",
            "-rwxr-xr-x  3.0 ntf       23 bx stor 26-Nov-24 02:35 lib",
        ] {
            assert!(!only_files_and_folders(&listing(bad), 2), "{bad}");
        }
        assert!(!only_files_and_folders("", 0));
    }

    /// Answer one request on a local port with `response`.
    fn answer_once(response: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(response.as_bytes());
        });
        url
    }

    #[tokio::test]
    async fn the_latest_release_is_found_or_the_reason_given() {
        let ok = answer_once(
            "HTTP/1.1 200 OK\r\ncontent-length: 26\r\n\r\n{\"tag_name\": \"2099.01.02\"}",
        );
        assert_eq!(latest_version(&ok).await, Ok("2099.01.02".to_string()));
        for (response, reason) in [
            (
                "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\n\r\n",
                "limiting",
            ),
            (
                "HTTP/1.1 403 Forbidden\r\nx-ratelimit-remaining: 0\r\ncontent-length: 0\r\n\r\n",
                "limiting",
            ),
            (
                "HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\n\r\n",
                "500",
            ),
            (
                "HTTP/1.1 200 OK\r\ncontent-length: 23\r\n\r\n{\"tag_name\": \"nightly\"}",
                "unexpected",
            ),
            (
                "HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\nnot json!",
                "unexpected",
            ),
        ] {
            let err = latest_version(&answer_once(response)).await.unwrap_err();
            assert!(err.contains(reason), "{response:?}: {err}");
        }
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let err = latest_version(&format!("http://127.0.0.1:{closed}/latest"))
            .await
            .unwrap_err();
        assert_eq!(err, "no internet connection");
    }

    #[test]
    fn the_unpacked_total_is_read() {
        assert_eq!(
            unpacked_size(
                "312 files, 129966080 bytes uncompressed, 41234567 bytes compressed:  68.3%"
            ),
            Some(129_966_080)
        );
        assert_eq!(unpacked_size("garbage"), None);
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        /// A release whose engine prints `prints`, as (version, zip, sums).
        fn release(dir: &Path, version: &str, prints: &str) -> (String, Vec<u8>, String) {
            let onedir = dir.join(format!("onedir-{version}"));
            std::fs::create_dir_all(onedir.join("_internal")).unwrap();
            std::fs::write(onedir.join("_internal/lib.txt"), "library").unwrap();
            let exe = onedir.join(EXECUTABLE);
            std::fs::write(&exe, format!("#!/bin/sh\necho {prints}\n")).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            zip_release(dir, version, &onedir)
        }

        fn zip_release(dir: &Path, version: &str, onedir: &Path) -> (String, Vec<u8>, String) {
            let zip = dir.join(format!("release-{version}.zip"));
            let status = std::process::Command::new("/usr/bin/ditto")
                .args(["-c", "-k"])
                .arg(onedir)
                .arg(&zip)
                .status()
                .unwrap();
            assert!(status.success());
            let bytes = std::fs::read(&zip).unwrap();
            let hash: String = Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            (version.to_string(), bytes, format!("{hash}  {ASSET}\n"))
        }

        /// Serves `<version>/yt-dlp_macos.zip`, `<version>/SHA2-256SUMS` and
        /// its signature by the test key.
        async fn serve(releases: Vec<(String, Vec<u8>, String)>) -> String {
            serve_with(releases, |sums| Some(openpgp::testing::sign(sums)), false).await
        }

        /// `signer` makes the `.sig` served for a checksum list (`None`: 404);
        /// `cut_zip` sends half the archive under its full length, then hangs up.
        async fn serve_with(
            releases: Vec<(String, Vec<u8>, String)>,
            signer: fn(&[u8]) -> Option<Vec<u8>>,
            cut_zip: bool,
        ) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let releases = Arc::new(releases);
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let releases = Arc::clone(&releases);
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        let mut buf = [0u8; 1024];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            match socket.read(&mut buf).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => request.extend_from_slice(&buf[..n]),
                            }
                        }
                        let line = String::from_utf8_lossy(&request).to_string();
                        let release = releases
                            .iter()
                            .find(|(version, _, _)| line.contains(&format!("/{version}/")));
                        let signature;
                        let body: Option<&[u8]> = match release {
                            Some((_, zip, _)) if line.contains(ASSET) => Some(zip),
                            Some((_, _, sums)) if line.contains(SIGNATURE) => {
                                signature = signer(sums.as_bytes());
                                signature.as_deref()
                            }
                            Some((_, _, sums)) if line.contains(CHECKSUMS) => Some(sums.as_bytes()),
                            _ => None,
                        };
                        let Some(body) = body else {
                            let gone = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = socket.write_all(gone.as_bytes()).await;
                            return;
                        };
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        if cut_zip && line.contains(ASSET) {
                            let _ = socket.write_all(&body[..body.len() / 2]).await;
                            return;
                        }
                        let _ = socket.write_all(body).await;
                    });
                }
            });
            format!("http://127.0.0.1:{port}")
        }

        #[tokio::test]
        async fn a_verified_release_is_installed_beside_the_bundled_engine() {
            let dir = tempfile::tempdir().unwrap();
            let base = serve(vec![release(dir.path(), "2099.01.02", "2099.01.02")]).await;
            let root = dir.path().join("components");

            install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                .await
                .expect("install");
            let active = active_in(&root).expect("in use from now on");
            assert_eq!(active.version, "2099.01.02");
            // The engine on PATH answers as the new version.
            let on_path = active.bin_dir.join("yt-dlp");
            assert_eq!(version_of(&on_path).await.unwrap(), "2099.01.02");
            assert!(
                std::fs::read_dir(&root).unwrap().all(|e| !e
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with('.')),
                "staging and download files are gone"
            );

            use_bundled(&root).unwrap();
            assert_eq!(active_in(&root), None, "back to the bundled engine");
            assert!(
                root.join("2099.01.02").is_dir(),
                "the update stays for later"
            );
        }

        /// The version this launch runs from is never removed or replaced,
        /// whatever is installed or chosen meanwhile.
        #[tokio::test]
        async fn the_running_version_survives_later_installs() {
            let dir = tempfile::tempdir().unwrap();
            let base = serve(vec![
                release(dir.path(), "2099.01.01", "2099.01.01"),
                release(dir.path(), "2099.01.02", "2099.01.02"),
                release(dir.path(), "2099.01.03", "2099.01.03"),
            ])
            .await;
            let root = dir.path().join("components");
            install(&base, "2099.01.01", &root, None, &openpgp::testing::key())
                .await
                .unwrap();
            // Next launch runs 2099.01.01; mark its folder to see it untouched.
            let running = Some("2099.01.01");
            let marker = root.join("2099.01.01/_internal/marker");
            std::fs::write(&marker, "running").unwrap();

            install(
                &base,
                "2099.01.02",
                &root,
                running,
                &openpgp::testing::key(),
            )
            .await
            .unwrap();
            use_bundled(&root).unwrap();
            install(
                &base,
                "2099.01.03",
                &root,
                running,
                &openpgp::testing::key(),
            )
            .await
            .unwrap();
            assert!(marker.is_file(), "the running version was pruned");

            // Choosing it again only points at it.
            install(
                &base,
                "2099.01.01",
                &root,
                running,
                &openpgp::testing::key(),
            )
            .await
            .unwrap();
            assert_eq!(active_in(&root).unwrap().version, "2099.01.01");
            assert!(marker.is_file(), "the running version was replaced");
        }

        #[tokio::test]
        async fn a_release_with_a_link_is_refused_before_unpacking() {
            let dir = tempfile::tempdir().unwrap();
            let onedir = dir.path().join("onedir-link");
            std::fs::create_dir_all(&onedir).unwrap();
            let exe = onedir.join(EXECUTABLE);
            std::fs::write(&exe, "#!/bin/sh\necho 2099.01.02\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("/tmp", onedir.join("elsewhere")).unwrap();
            let base = serve(vec![zip_release(dir.path(), "2099.01.02", &onedir)]).await;
            let root = dir.path().join("components");

            let err = install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                .await
                .unwrap_err();
            assert!(err.contains("link"), "{err}");
            assert!(!root.join(".staging-2099.01.02").exists());
            assert_eq!(active_in(&root), None);
        }

        /// The real official release, end to end, into a temporary folder.
        /// Needs the network: `cargo test --lib -- --ignored real_release`.
        #[tokio::test]
        #[ignore]
        async fn the_real_release_installs() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("components");
            install(DOWNLOADS, "2026.11.23", &root, None, yt_dlp_key())
                .await
                .expect("install");
            let active = active_in(&root).expect("in use");
            assert_eq!(
                version_of(&active.bin_dir.join("yt-dlp")).await.unwrap(),
                "2026.11.23"
            );
        }

        #[tokio::test]
        async fn a_mismatched_checksum_installs_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let (version, zip, _) = release(dir.path(), "2099.01.02", "2099.01.02");
            let wrong = format!("{}  {ASSET}\n", "0".repeat(64));
            let base = serve(vec![(version, zip, wrong)]).await;
            let root = dir.path().join("components");

            let err = install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                .await
                .unwrap_err();
            assert!(err.contains("checksum"), "{err}");
            assert_eq!(active_in(&root), None);
            assert!(!root.join("2099.01.02").exists());
            assert!(!root.join(".staging-2099.01.02").exists());
        }

        #[tokio::test]
        async fn a_bad_or_missing_signature_installs_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("components");
            // Signed, but over other checksums; then no signature at all.
            for signer in [
                (|_: &[u8]| Some(openpgp::testing::sign(b"other checksums")))
                    as fn(&[u8]) -> Option<Vec<u8>>,
                |_| None,
            ] {
                let base = serve_with(
                    vec![release(dir.path(), "2099.01.02", "2099.01.02")],
                    signer,
                    false,
                )
                .await;
                let err = install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                    .await
                    .unwrap_err();
                assert!(err.contains("verified") || err.contains("404"), "{err}");
                assert_eq!(active_in(&root), None);
                assert!(!root.join("2099.01.02").exists());
            }
            // A genuine yt-dlp signature for a real release doesn't vouch for
            // checksums signed by anyone else.
            let base = serve(vec![release(dir.path(), "2099.01.02", "2099.01.02")]).await;
            let err = install(&base, "2099.01.02", &root, None, yt_dlp_key())
                .await
                .unwrap_err();
            assert!(err.contains("verified"), "{err}");
            assert_eq!(active_in(&root), None);
        }

        #[tokio::test]
        async fn an_interrupted_download_installs_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let base = serve_with(
                vec![release(dir.path(), "2099.01.02", "2099.01.02")],
                |sums| Some(openpgp::testing::sign(sums)),
                true,
            )
            .await;
            let root = dir.path().join("components");
            let err = install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                .await
                .unwrap_err();
            assert!(!err.is_empty());
            assert_eq!(active_in(&root), None);
            assert!(!root.join("2099.01.02").exists());
            assert!(!root.join(".download-2099.01.02.zip").exists());
            assert!(!root.join(".staging-2099.01.02").exists());
        }

        /// A failed update leaves the one chosen before it in use.
        #[tokio::test]
        async fn a_failed_install_keeps_the_previous_update() {
            let dir = tempfile::tempdir().unwrap();
            let good = release(dir.path(), "2099.01.01", "2099.01.01");
            let (version, zip, _) = release(dir.path(), "2099.01.02", "2099.01.02");
            let wrong = format!("{}  {ASSET}\n", "0".repeat(64));
            let base = serve(vec![good, (version, zip, wrong)]).await;
            let root = dir.path().join("components");
            install(&base, "2099.01.01", &root, None, &openpgp::testing::key())
                .await
                .unwrap();
            let err = install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                .await
                .unwrap_err();
            assert!(err.contains("checksum"), "{err}");
            let active = active_in(&root).expect("the previous update");
            assert_eq!(active.version, "2099.01.01");
            assert_eq!(
                version_of(&active.bin_dir.join("yt-dlp")).await.unwrap(),
                "2099.01.01"
            );
        }

        #[tokio::test]
        async fn an_engine_reporting_another_version_installs_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let base = serve(vec![release(dir.path(), "2099.01.02", "2001.01.01")]).await;
            let root = dir.path().join("components");

            let err = install(&base, "2099.01.02", &root, None, &openpgp::testing::key())
                .await
                .unwrap_err();
            assert!(err.contains("reports 2001.01.01"), "{err}");
            assert_eq!(active_in(&root), None);
            assert!(!root.join("2099.01.02").exists());
        }
    }
}
