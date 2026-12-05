# 🚀 Rustloader - High-Performance Video Downloader

[![Version](https://img.shields.io/badge/version-0.14.0-blue.svg)](https://github.com/ibra2000sd/rustloader/releases)
[![Rust](https://img.shields.io/badge/rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/platform-macOS-lightgrey.svg)](https://github.com/ibra2000sd/rustloader)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Tests](https://img.shields.io/badge/tests-passing-success.svg)](tests/)

Rustloader is a video downloader for macOS (Intel and Apple Silicon) that combines the extraction capabilities of **yt-dlp** with a blazing-fast **Rust-based download engine** and a simple, practical GUI built with the **Iced framework**. From v0.14.0 it also downloads torrents: magnet links and `.torrent` files, with a search of sources that publish what they hold.

> **Platform policy.** Rustloader is developed and released for macOS only.
> v0.12.0 was the last release with Windows and Linux builds; they stay on
> the [v0.12.0 release page](https://github.com/ibra2000sd/rustloader/releases/tag/v0.12.0)
> and get no further updates. The Rust code is kept portable where practical:
> CI still builds and tests it on Linux and Windows, as a check that does not
> block a release.

---

## 📊 Project Status

| Milestone | Status | Description |
|-----------|--------|-------------|
| **v0.1.x** | ✅ Complete | Core download engine, GUI, yt-dlp integration |
| **v0.2.x** | ✅ Complete | Actor model architecture with message passing |
| **v0.3.x** | ✅ Complete | Event sourcing and session persistence |
| **v0.4.x** | ✅ Complete | Queue manager with formal state machine |
| **v0.5.x** | ✅ Complete | Concurrency hardening (atomic pre-registration, zombie defense) |
| **v0.6.x** | ✅ Complete | UX reliability (stall detection, error classification, recovery hints) |
| **v0.7.x** | 🟡 Partial | Enhanced error surfacing (core features done) |
| **v0.8.x** | ✅ Complete | First published release; byte-level segmented resume, download reliability, cookies support |
| **v0.9.x** | ✅ Complete | Official Windows & Linux support, download history, orphan cleanup, engine timeout fixes |
| **v0.10.x–v0.11.x** | ✅ Complete | Browser extension, macOS app with bundled tools, security fixes (0.11.1) |
| **v0.12.x** | ✅ Complete | Redesigned interface, link preview, update notice, safer download engine. Last release with Windows and Linux builds |
| **v0.13.x** | ✅ Complete | macOS only: stricter checks on what a server sends, reliable Pause, Cancel and Quit, licences and source of the bundled tools |
| **v0.14.x** | ✅ Complete | Torrents: magnet links and `.torrent` files, the file list before anything downloads, every piece verified, watching while downloading, a search of three open sources, sharing only on request |
| **v1.0.0** | 🔴 Planned | Production release with full test coverage |

See [ROADMAP.md](ROADMAP.md) for detailed feature breakdown and implementation status.

---

## ✨ What's New

### v0.14.0 Highlights

- 🧲 **Torrents**: paste a magnet link or open a `.torrent` file, see its files, size and trackers, and tick what you want before anything is downloaded. BitTorrent v1; a hybrid torrent is read by its v1 part
- ✅ **Every piece is verified** before a file counts as downloaded, and again after a pause or a restart. Finished files land in the `Torrents` folder of your library
- ▶️ **Watch while it downloads**: a video or audio file of a running torrent plays in Rustloader's own player window (IINA or VLC for containers macOS does not read), from verified pieces only
- 🔎 **Search**: the Internet Archive, Academic Torrents and the release lists of Arch Linux, Debian, Fedora and Ubuntu, with each result's size, date and licence
- 🌱 **Sharing is your choice**: a finished torrent is shared only when you ask, with a ratio and an upload limit in Settings
- 🖱️ **Opens from the browser and Finder**: a clicked magnet link or a `.torrent` file opens on New Download and downloads nothing until you press Download; the browser extension (0.4.0) sends magnet links too, which Rustloader looks up as they arrive
- 🔒 **Reviewed as an attacker would use it**: what a torrent file, a peer or a tracker sends is checked and limited before anything is written. What is not supported is listed in [KNOWN_ISSUES.md](KNOWN_ISSUES.md)

### v0.13.0 Highlights

- 🍎 **macOS only**, on Intel and Apple Silicon. v0.12.0 stays available for Windows and Linux
- 🔒 **Stricter downloads**: a partial reply from a server is checked before it is written, a file that changes on the server stops the download, and finished files are marked as downloaded from the internet so macOS checks them before first opening
- ⏯️ **Pause, Cancel and Quit stop what they should**: helper processes no longer keep running after Quit, and Pause and Cancel act at once
- 🪟 **One Rustloader at a time**: a second launch says so instead of sharing the database
- 📦 **Built on GitHub from the tag**, with the licences of its parts inside and the source of the bundled GPL tools on the release page

### v0.12.0 Highlights

- 🔎 **Check, then download**: New Download shows a link's title, site, length and thumbnail before you download it
- 🎨 **Redesigned interface** with Light and Dark themes, and failures explained in Queue and History
- 🔔 **Update notice**: the app tells you when a new release is out; Download Update opens its file in your browser (nothing installs by itself)
- 🎬 **MP4 that plays everywhere**: H.264 video and AAC audio preferred when the site offers them
- 🛡️ **Safer engine**: downloads are prepared in a private `Temp` folder and moved into place when done; a damaged database is reported and set aside instead of crashing the app
- 🔒 **Includes every security fix from 0.11.1**

See the [CHANGELOG](CHANGELOG.md) for the full list.

---

## 🎯 Features

| Feature | Description |
|---------|-------------|
| **Multi-threaded Downloads** | Up to 16 parallel segments for maximum speed |
| **1000+ Site Support** | Powered by yt-dlp for broad compatibility |
| **Pause/Resume Control** | Byte-level resume for segmented direct downloads (identity-guarded, works across app restarts); other paths restart the transfer — see [KNOWN_ISSUES.md](KNOWN_ISSUES.md#issue-001-resume-scope-is-limited-to-segmented-direct-media-downloads) |
| **Torrents and Magnet Links** | BitTorrent v1 (a hybrid torrent is read by its v1 part): the file list before anything downloads, a choice of files, every piece verified, Pause and Resume across restarts. Not supported: v2-only torrents, protocol encryption, uTP, web seeds — see [KNOWN_ISSUES.md](KNOWN_ISSUES.md#issue-020-what-torrent-support-does-not-do) |
| **Watch While Downloading** | A torrent's video or audio plays in Rustloader's player window (or IINA or VLC) while the rest arrives |
| **Torrent Search** | The Internet Archive, Academic Torrents and four Linux distributions' release lists |
| **Queue Management** | Handle multiple downloads concurrently (up to 5) |
| **Quality Organization** | Auto-organize files into High/Standard/Low quality folders |
| **Simple GUI** | Clean, dark-themed interface focused on functionality |
| **Download History** | Event-sourced persistence for tracking downloads |
| **Stall Detection** | Automatic detection of stuck downloads |
| **Error Classification** | Smart error categorization with recovery hints |

---

## 📋 System Requirements

| Requirement | Minimum |
|-------------|---------|
| **Operating System** | macOS 12 or newer, on Intel or Apple Silicon (the bundled tools need macOS 12). Windows 10+ and Linux x86_64 only up to v0.12.0 |
| **Rust** | 1.89 or newer (for building from source; tested with 1.96) |
| **Disk Space** | ~630 MB for the macOS app, most of it the bundled yt-dlp, ffmpeg and deno for both processor types; ~10 MB for the bare `rustloader` program |
| **Dependencies** | None for the macOS app. For the bare program or a source build: yt-dlp (required); ffmpeg (required for mp3 extraction and yt-dlp postprocessing); a JavaScript runtime — deno or node — (needed by modern yt-dlp for YouTube) |

---

## 🔧 Installation

### Download from Releases (recommended)

The macOS app and the bare `rustloader` program for macOS are published on
[GitHub Releases](https://github.com/ibra2000sd/rustloader/releases), with a
`SHA256SUMS.txt` for verification.

**macOS app (recommended on a Mac)**: download `Rustloader-<version>.dmg`,
open it and drag Rustloader to Applications. The app includes yt-dlp,
ffmpeg and a JavaScript runtime, so nothing else needs installing. The
archives below contain only the `rustloader` program.

**macOS (Apple Silicon)**
```bash
curl -LO https://github.com/ibra2000sd/rustloader/releases/latest/download/rustloader-macos-arm64.tar.gz
mkdir rustloader-cli && tar xzf rustloader-macos-arm64.tar.gz -C rustloader-cli
./rustloader-cli/rustloader
```

**macOS (Intel)**
```bash
curl -LO https://github.com/ibra2000sd/rustloader/releases/latest/download/rustloader-macos-x86_64.tar.gz
mkdir rustloader-cli && tar xzf rustloader-macos-x86_64.tar.gz -C rustloader-cli
./rustloader-cli/rustloader
```

**Windows and Linux (v0.12.0 only)**: `rustloader-windows-x86_64.zip` and
`rustloader-linux-x86_64.tar.gz` are on the
[v0.12.0 release page](https://github.com/ibra2000sd/rustloader/releases/tag/v0.12.0).
Later releases don't include them, and they receive no fixes.

To verify a download, compare `shasum -a 256 <file>` against
`SHA256SUMS.txt` from the same release.

### First run on macOS (no Developer ID)

Release builds are **not signed with an Apple Developer ID and not
notarized**, so macOS warns on first launch:

- **Gatekeeper** refuses the first launch ("Apple could not verify…" or
  "…from an unidentified developer"). Try to open the app once, then open
  **System Settings → Privacy & Security**, scroll to Security and click
  **Open Anyway** (once is enough; the button stays for about an hour). On
  macOS 12 the button is in **System Preferences → Security & Privacy →
  General**. Before macOS 15, Control-click → **Open** → **Open** also works.
- For the bare `rustloader` program you can instead clear the mark macOS put
  on the download:
  ```bash
  xattr -d com.apple.quarantine ./rustloader-cli/rustloader
  ```

Verifying the SHA256 checksum first (above) is recommended.

### Prerequisites

Only for the bare `rustloader` program or a source build; the macOS app
brings its own.

1. **Install yt-dlp** (required):
   ```bash
   # macOS (Homebrew)
   brew install yt-dlp

   # Or using pip (any platform)
   pip install yt-dlp
   ```

2. **Install ffmpeg** (required for mp3 extraction and yt-dlp
   postprocessing/merging):
   ```bash
   brew install ffmpeg
   ```

3. **Install a JavaScript runtime** — modern yt-dlp needs `deno` or `node`
   on your PATH to solve YouTube's JS challenges (Rustloader's startup
   dependency check warns if one is missing):
   ```bash
   curl -fsSL https://deno.land/install.sh | sh
   ```

4. **Install Rust** (only if building from source):
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

### Building from Source

```bash
# Clone the repository
git clone https://github.com/ibra2000sd/rustloader.git
cd rustloader

# Build release version
cargo build --release

# Run the application
./target/release/rustloader
```

### Quick Start

```bash
# Clone and run in one go
git clone https://github.com/ibra2000sd/rustloader.git
cd rustloader
cargo run --release
```

---

## 🖥️ Usage

### GUI Mode (Default)

Simply run the application:

```bash
cargo run --release
```

Or run the compiled binary:

```bash
./target/release/rustloader
```

**How to use:**
1. Paste a video URL into the input field
2. Select desired quality/format
3. Click "Download"
4. Monitor progress in the download list
5. Find your files in `~/Downloads/Rustloader/`

**Torrents:** paste a magnet link, press "Open a .torrent file…" or drop the
file on the window, then press "Download" once to see what the torrent
holds. Tick the files you want and press "Download" again. Finished files
are in `~/Downloads/Rustloader/Torrents/`. Command-line mode does not
download torrents.

### Command Line Mode

Pass a URL to download without the GUI (see `rustloader --help` for quality,
format, clip, subtitle, playlist, and cookie flags):

```bash
cargo run --release -- "https://www.youtube.com/watch?v=VIDEO_ID"
```

### Browser integration (beta)

Send a page or link from Chrome straight to Rustloader with a right-click —
including the page's cookies, so logged-in / age-gated content extracts
correctly.

**Privacy first:** this is **OFF by default**. When enabled, the app listens
on `127.0.0.1` (loopback) only — nothing ever leaves your machine, and no
other computer can reach it. Every request must present the pairing token
you copy out of Settings.

**Setup:**

1. In Rustloader: **Settings → Browser Integration** → switch on
   **Browser integration (local bridge)**. A pairing token appears — copy
   it. Press **Save Settings** so it survives a restart.
2. Get the extension: download `rustloader-chrome-extension-v*.zip` from the
   [latest release](https://github.com/ibra2000sd/rustloader/releases/latest)
   and unzip it — or use `extension/chrome/` from a source checkout.
3. In Chrome: open `chrome://extensions`, switch on **Developer mode**, click
   **Load unpacked**, and select the unzipped extension folder.
4. Right-click the extension → **Options** → paste the token → **Save**,
   then **Test connection**. You should see
   "Paired with Rustloader … on port 4615x".
5. With Rustloader running: right-click any page or link →
   **Download with Rustloader**. The download appears in Rustloader's queue.

<!-- TODO(screenshots): Settings toggle + token, extension Options page,
     context-menu item. To be added by the maintainer. -->

Beta notes: the app must already be running; Chrome/Chromium only (Firefox
and Edge are later phases); bridge cookies apply to extraction, while the
yt-dlp download stage still uses the cookies configured in Settings. Details:
[`extension/chrome/README.md`](extension/chrome/README.md) and
[`docs/browser-integration-design.md`](docs/browser-integration-design.md).

---

## ⚙️ Configuration

Access settings through the **Settings** panel in the GUI:

| Setting | Description | Default |
|---------|-------------|---------|
| **Download Location** | Where to save videos | `~/Downloads/Rustloader/` |
| **Max Concurrent Downloads** | Simultaneous downloads (1-10) | 5 |
| **Segments per Download** | Parallel segments (4-32) | 16 |
| **Preferred Quality** | Video quality preference | Best Available |

---

## 📁 File Organization

Downloads are automatically organized in a `Rustloader` folder inside the download folder chosen in Settings (by default `~/Downloads`):

```
~/Downloads/Rustloader/
├── Videos/
│   ├── High-Quality/2026-12/   (1080p and above)
│   ├── Standard/2026-12/       (480p–720p)
│   └── Low-Quality/2026-12/
├── Audio/Music/
│   ├── High-320kbps/
│   ├── Medium-192kbps/
│   └── Standard-128kbps/
├── Torrents/                   (finished torrents: a file, or a folder for each)
└── Temp/                       (downloads in progress, one folder each)
```

---

## 🏗️ Architecture

```
┌─────────────────────────────────────────────────────────┐
│                     RUSTLOADER                          │
│                                                         │
│  ┌──────────────┐    ┌─────────────────────────┐       │
│  │   Iced GUI   │◄──►│    BackendActor         │       │
│  │              │    │    (Message Loop)        │       │
│  └──────────────┘    └─────────────────────────┘       │
│                              │                          │
│  ┌───────────────────────────┼──────────────────────┐  │
│  ▼                           ▼                      ▼  │
│  ┌─────────────┐    ┌────────────────┐    ┌───────┐   │
│  │   yt-dlp    │    │    Download    │    │ Event │   │
│  │  Extractor  │    │     Engine     │    │  Log  │   │
│  │  (Wrapper)  │    │  (Multi-thread)│    │(JSONL)│   │
│  └─────────────┘    └────────────────┘    └───────┘   │
│                              │                          │
│                     ┌────────────────┐                  │
│                     │ QueueManager   │                  │
│                     │ (FSM+Scheduler)│                  │
│                     └────────────────┘                  │
└─────────────────────────────────────────────────────────┘
```

---

## ⚡ Performance

Rustloader splits a download into up to 16 parallel HTTP range requests. The
speedup this yields is **conditional on the link** — so we measured it rather
than guessing:

| Scenario | Single stream | Rustloader (16 segments) | Speedup |
|----------|---------------|--------------------------|---------|
| Per-connection-throttled link (server caps each connection; spare aggregate bandwidth) | 57.6 s | 11.3 s | **~5×** |
| Unthrottled / total-bandwidth-capped link | baseline | ≈ baseline | **~1×** |

<sub>Measured on a 150 MB file, median of 3 alternating trials (single-stream `curl` vs the 16-segment engine), outputs verified byte-identical via SHA-256. The ~5× row used a 3 MiB/s per-connection cap with spare aggregate bandwidth; the ~1× row reflects links where the bottleneck is total bandwidth, not per-connection limits.</sub>

**When the extra connections actually help:** multi-segment downloading only
beats a single stream when each connection is individually rate-limited (common
on some file hosts) or on high-latency links. When your *total* bandwidth is the
bottleneck — typical home/office connections and unthrottled CDNs — all 16
segments share the same pipe, so the result is ≈1×. On links that drop idle
connections, splitting one slow stream into 16 slower ones can even be *less*
reliable than a single stream, so the engine falls back to a single stream for
small files and servers that don't support range requests.

| Metric | Rustloader | yt-dlp (vanilla) |
|--------|------------|------------------|
| Parallel connections | Up to 16 | 1 |
| Resume support | ✅ Byte-level for segmented direct downloads (identity-guarded, survives app restarts); restart-only for small files and the yt-dlp/HLS path | ✅ Yes |

*Performance varies with network conditions and server behavior.*

---

## 🧪 Testing

Run the test suite:

```bash
# All tests
cargo test

# Stress tests only
cargo test stress_test

# With output
cargo test -- --nocapture
```

Test coverage includes:
- **Stress tests**: Random pause/resume operations, concurrency limits
- **Invariant tests**: Zombie detection, idempotent resume
- **Property tests**: 200+ random operation sequences
- **Persistence tests**: Rehydration, corruption resilience

---

## 📚 Documentation

| Document | Description |
|----------|-------------|
| [ROADMAP.md](ROADMAP.md) | Detailed feature roadmap with status |
| [CHANGELOG.md](CHANGELOG.md) | What changed in each release |
| [RELEASE_NOTES.md](RELEASE_NOTES.md) | Release notes for v0.9.0 (historical) |
| [KNOWN_ISSUES.md](KNOWN_ISSUES.md) | Known limitations and workarounds |

---

## 🐛 Known Issues

See [KNOWN_ISSUES.md](KNOWN_ISSUES.md) for current limitations.

**Quick summary:**
- Resume is byte-level only for segmented direct downloads; small files and the yt-dlp/HLS path restart on interruption
- Release builds have no Developer ID signature and are not notarized (see "First run on macOS" above)
- Torrents: v2-only torrents, protocol encryption, uTP and web seeds are not supported; tested on a local swarm on an Intel Mac and in one run on the public network

---

## 🤝 Contributing

Contributions are welcome! Please feel free to submit a Pull Request.

1. Fork the repository
2. Create your feature branch (`git checkout -b feature/AmazingFeature`)
3. Commit your changes (`git commit -m 'Add some AmazingFeature'`)
4. Push to the branch (`git push origin feature/AmazingFeature`)
5. Open a Pull Request

---

## 📄 License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

The macOS app also contains yt-dlp, ffmpeg, ffprobe and deno: separate
programs from other projects, under their own licences. The yt-dlp and ffmpeg
builds it contains are GPLv3+. `THIRD-PARTY-NOTICES.txt` inside the app
(`Contents/Resources`) lists each one, and `RUST-CRATES-LICENSES.txt` beside it
lists the Rust crates compiled into Rustloader, the torrent engine librqbit
(Apache-2.0) among them; three of its crates are built from the patched copies
in `patches/`. The source code of the yt-dlp
and ffmpeg builds is on each release page from v0.13.0, as
`yt-dlp-<version>-source.tar` and `ffmpeg-<version>-source.tar`.

---

## 🙏 Acknowledgments

- [yt-dlp](https://github.com/yt-dlp/yt-dlp) - Video extraction engine
- [librqbit](https://github.com/ikatson/rqbit) - BitTorrent engine
- [Iced](https://github.com/iced-rs/iced) - Cross-platform GUI framework
- [Tokio](https://tokio.rs/) - Async runtime for Rust
- [SQLx](https://github.com/launchbadge/sqlx) - Database toolkit

---

## 📞 Support

- **Bug Reports**: [GitHub Issues](https://github.com/ibra2000sd/rustloader/issues)
- **Feature Requests**: [GitHub Discussions](https://github.com/ibra2000sd/rustloader/discussions)

---

<p align="center">
  Made with ❤️ in Rust
</p>

<p align="center">
  <a href="https://github.com/ibra2000sd/rustloader">⭐ Star this repo if you find it useful!</a>
</p>
