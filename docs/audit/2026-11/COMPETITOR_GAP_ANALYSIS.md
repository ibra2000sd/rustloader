# Competitor gap analysis

Competitor facts were researched on 2026-11-28 from official sites, docs, repos and NVD.

**Source tags**
- **O:** official.
- **C:** community.
- **?:** the vendor does not document it.

Rustloader's column comes from its code at `0e3d23c`. Only capabilities are compared; no interface or code is to be copied.

## Capability matrix

| Capability | Rustloader | IDM | FDM | JDownloader 2 | Motrix | qBittorrent | aria2 | yt-dlp |
|---|---|---|---|---|---|---|---|---|
| Segmented HTTP | ✅ ≤16 | ✅ (O) | ✅ (O) | ✅ ≤20 (C) | ✅ aria2 (O) | n/a | ✅ ≤16/server (O) | partial (O) |
| Resume after interruption | ✅ | ✅ | ✅ | ✅ (C) | ✅ | ✅ (C) | ✅ | ✅ |
| Resume after restart | segmented path only | ✅ (O) | ? | ? | ✅ (O) | ✅ (C) | ✅ (O) | ✅ (O) |
| Queue | ✅ | ✅ | ✅ | partial (C) | ? | ✅ | partial | partial |
| **Scheduling** | ❌ | ✅ (O) | ✅ (O) | — | ? | ✅ (O) | ❌ | — |
| **Bandwidth limit** | ❌ | partial (O) | partial (O) | ✅ (C) | ✅ (O) | ✅ (O) | ✅ (O) | ✅ (O) |
| Browser integration | Chrome only | 5+ browsers (O) | Chrome, Firefox, Edge (O) | Chrome, Firefox (O) | Chrome, Edge, Firefox (O) | — | — | cookies only |
| Video extraction | ✅ via yt-dlp | own grabber (O) | via yt-dlp (O) | own plugins (C) | partial (O) | — | — | ✅ native |
| Format / quality choice | ✅ | ? | ? | ✅ (C) | partial (O) | — | — | ✅ |
| Playlists / subtitles in UI | ❌ (CLI only) | ? | ? | ✅ (C) | ? | — | — | ✅ |
| **BitTorrent / magnet** | ❌ | ❌ | ✅ (O) | ❌ | ✅ (O) | ✅ (O) | ✅ (O) | — |
| **Checksum verification** | ❌ | ❌ | ? | ✅ SFV/CRC (O) | ? | built in | ✅ (O) | ❌ |
| **Proxy setting** | ❌ | ✅ (O) | ? | ✅ (C) | ? | ✅ (O) | ✅ (O) | ✅ (O) |
| Automation | CLI | CLI (O) | partial | scripts, remote (O) | CLI, JSON-RPC (O) | WebUI API (O) | RPC (O) | CLI, Python (O) |
| Platforms | macOS, Win, Linux | Windows only (O) | Win, mac, Linux, Android (O) | all + NAS (O) | all + Docker (O) | Win, Linux, mac (O) | all (source) | all (O) |
| Signed releases | ❌ | not documented | ? | ✅ Win + GPG (O) | macOS only (O) | ✅ PGP (O) | ❌ | ✅ GPG sums (O) |
| Licence | MIT | paid (O) | free, closed (O) | open, partly closed (C) | MIT (O) | GPL (O) | GPL-2.0 (O) | Unlicense (O) |

## Where Rustloader stands

**Table stakes it already has:**
- segmented HTTP
- resume after an interruption
- a queue
- a browser extension
- video download with quality and format choice
- a CLI
- three desktop platforms

**Table stakes it lacks.** These block a "download manager" claim:
1. **Bandwidth limiting.** Every competitor that does HTTP has it, at least partially.
2. **Scheduling.** IDM, FDM and qBittorrent have it.
3. **A proxy setting.**
4. **Firefox and Edge extensions.** Every GUI competitor covers Firefox.
5. **Resume after restart on every path, not just segmented direct files.**

**Differentiators within reach.** Each builds on something that already exists:
- **A safe, honest media downloader:** yt-dlp breadth with a native engine for direct files, atomic outputs, no adware, and the MIT licence. FDM wraps yt-dlp too, but is closed source with analytics (O).
- **Native Rust BitTorrent** via librqbit (`TORRENT_ENGINE_AUDIT.md`). Combined with HTTP and media in one open app, only Motrix comes close, and it is Electron plus an aria2 fork with unpatched 2026 CVEs.
- **Checksum verification** (aria2 and JDownloader only).
- **Arabic-first localisation.** None of the products above was found documenting RTL support. That is an absence of evidence, not a verified gap.

**Where it is behind on quality, not features:**
- 4.3× slower than aria2c under per-connection caps (`PERFORMANCE_BASELINE.md`).
- Unsigned releases.
- Only macOS bundles its media tools.
