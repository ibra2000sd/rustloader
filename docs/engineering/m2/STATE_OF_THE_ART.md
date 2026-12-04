# BitTorrent in Rustloader: state of the art (M2)

**Date:** 2026-12-04. **Status:** research record for milestone M2 (BitTorrent). **Companion:** [`TORRENT_ENGINE_DECISION.md`](TORRENT_ENGINE_DECISION.md).

## 1. Purpose, method, and how to read this document

**Purpose.** Record what is known today about the protocol, other clients, past security failures, recent research, macOS playback and legitimate search sources, before the M2 code is written. A later reader must be able to tell which statements were checked, how, and which were not.

**Method.**

- Five research reports were written today by research agents. They were kept in the session's scratch folder, not in this repository, so every claim below carries its own URL:
  - `engines.md`
  - `beps-and-clients.md`
  - `literature.md`
  - `search-sources.md`
  - `macos-playback.md`
- The main session read the librqbit 9.1.0 crate source and ran a prototype (`examples/torrent_poc.rs`) on a loopback swarm. Details are in the decision document.
- REA was not run. Open-source engines and clients were studied from their published source and documentation. Proprietary products were studied only from public documentation: Folx and Free Download Manager appear in today's reports; IDM and JDownloader do not appear in any of the five reports, so this document says nothing about them. No proprietary code or assets were examined or copied.

**What was not done.** Nothing was tested on Apple Silicon, on macOS 14 or later, or against a public swarm. No engine other than librqbit was compiled or run. This document makes no performance claim. Where a paper or a maintainer reports a number, it is given as their report, with its conditions.

**Retrieval date.** Every URL in this document was retrieved on 2026-12-04 by the research agent named in the method list, unless the line says otherwise (a few pages were read from Wayback snapshots; those are marked).

**The three kinds of statement.** Each claim carries one tag.

| Tag | Meaning |
|---|---|
| **[V]** | Verified in source or by a run in this session. Only the main session's first-hand facts carry this tag: the prototype output, the librqbit 9.1.0 source it read, the dependency and audit figures, and files in this repository. |
| **[V\*]** | A source search run while this document was drafted, for four BEP rows no report covered. The command is under the matrix in section 2. The main session ran the four searches again on 2026-12-04, over the same seven source trees, with the same result: these rows can be read as **[V]**. |
| **[R]** | From the research reports. Documentation level. Not re-verified by the main session. The URL is given. |
| **[U]** | Unverified or open. Nothing read today settles it. |

Extra marks used with [R]: *abstract only* (the full text was not seen), *summariser* (the page was read through the fetch tool's summarising model, so a quoted figure can carry a transcription error), *README claim* (the project says so about itself; nothing more was checked), *local* (measured by a research agent on this Mac: Intel i7-7700HQ, macOS 13.7.8).

Two caveats come from the reports themselves and apply throughout:

- `beps-and-clients.md` section 7, item 12: the rows for BEP 5, 6, 7, 10, 11, 12, 14, 15, 17, 19, 23, 29, 40, 48 and 55 summarise the BEP page through the fetch tool's reader. Titles and statuses were confirmed by direct text extraction. The finer details in those rows were not. Rows 3, 9, 27, 47, 52 and 53 use text extracted directly.
- `literature.md` section 1: most IEEE and ACM items are abstract only, and the search of conference proceedings was by keyword, not a systematic walk.

---

## 2. Protocol compatibility matrix

BEP titles and statuses are as the BEP index lists them: https://www.bittorrent.org/beps/bep_0000.html (page last modified 20 Jul 2018) **[R]**. Each BEP is at `https://www.bittorrent.org/beps/bep_00NN.html`.

The last column uses exactly four labels. "Supported and tested" is used only for what the loopback prototype or a unit test in this repository proved today.

| BEP | Title | BEP status | librqbit 9.1.0 | Rustloader M2 status | Notes |
|---|---|---|---|---|---|
| 3 | The BitTorrent Protocol Specification | Final | Supported **[R]** (README at tag v9.1.0). The metainfo model is v1 only **[V]**. | **Supported and tested** | Proven over TCP on loopback: peer wire transfer, SHA-1 piece verification, selective download, repair of damaged pieces (prototype steps B, C, E) **[V]**. Not exercised: tracker announce (the swarm had no tracker), any public peer. |
| 5 | DHT Protocol | Accepted | Supported; on by default, with persistence **[R]** | Supported by dependency but not tested | The prototype ran with DHT off. |
| 6 | Fast Extension | Accepted | Not implemented **[V\*]**: the peer protocol crate defines message IDs 0 to 8 and 20 only | Unsupported | |
| 7 | IPv6 Tracker Extension | Draft | Supported **[R]** (README) | Supported by dependency but not tested | |
| 9 | Extension for Peers to Send Metadata Files | Accepted | Supported **[R]**. Peer-supplied metadata over 32 MiB is refused **[V]** (`src/peer_info_reader/mod.rs`). | **Supported and tested** | Prototype step A fetched the metadata from a peer with `list_only` and wrote nothing **[V]**. Magnet parsing (hex, base32, hybrid, v2-only refusal) is covered by unit tests in `src/torrent/input.rs` **[V]**. |
| 10 | Extension Protocol | Accepted | Supported **[R]** | **Supported and tested** | It carried the metadata exchange in step A **[V]**. No other extension message (PEX) was exercised. |
| 11 | Peer Exchange (PEX) | Accepted | Supported; sent every 60 s; off for private torrents **[R]** | Supported by dependency but not tested | |
| 12 | Multitracker Metadata Extension | Accepted | Supported **[R]** (README) | Supported by dependency but not tested | The tier and fail-over rules were not read. Private torrents use the first tracker only **[R]**. |
| 14 | Local Service Discovery | Accepted | Supported; `SessionOptions.disable_local_service_discovery` turns it off **[R]** | Supported by dependency but not tested | Whether Rustloader leaves it on is open (section 9). |
| 15 | UDP Tracker Protocol | Accepted | Supported **[R]** | Supported by dependency but not tested | |
| 17 | HTTP Seeding (Hoffman-style) | Draft | Not implemented **[V]**: no webseed code in the crate | Unsupported | |
| 19 | HTTP/FTP Seeding (GetRight-style) | Accepted | Not implemented **[V]**: no `url-list` field and no webseed code. Issue #500 and PR #739 are open **[R]**. | Deferred with justified limitation | Planned: Rustloader's own HTTP engine fetches the files from the webseed URL, then the torrent engine verifies every piece by hash. Not implemented. Not claimed until it is tested. It matters: the two small Internet Archive items checked had no peers on the tracker, so only their webseeds can deliver them (section 8) **[R]**. |
| 23 | Tracker Returns Compact Peer Lists | Accepted | Supported **[R]** (README) | Supported by dependency but not tested | |
| 27 | Private Torrents | Accepted | Partial **[R]**: DHT, LSD and PEX are skipped for private torrents; the source says private trackers are not fully implemented and only the first tracker is used | Deferred with justified limitation | The limitation is no fall-back to a second tracker. Not tested. |
| 29 | uTorrent transport protocol | Accepted | Supported, off by default **[V]**: `ListenerOptions::default()` is TCP only, and the upstream comment says the default will change once uTP is stable | Deferred with justified limitation | Rustloader keeps TCP-only listening in this release. Reasons: upstream does not call uTP stable, and RUSTSEC-2026-0293 reaches the dependency tree only through `librqbit-utp` (see the decision document). |
| 40 | Canonical Peer Priority | Draft | Not implemented **[V\*]** | Unsupported | |
| 47 | Padding files and extended file attributes | Draft | Padding files are recognised and never created; symlink attributes are parsed and no symlink is created **[V]**. 9.1.0 accepts repeated `.pad/<length>` names **[R]**. | Supported by dependency but not tested | The prototype torrent had no padding files. Rustloader's preview leaves padding files out of the list (unit test in `src/torrent/preview.rs`) **[V]**. Handling of the executable attribute was not read **[U]**. |
| 48 | Tracker Protocol Extension: Scrape | Draft | Not implemented **[V\*]**: the only match is a commented-out UDP scrape constant | Unsupported | |
| 52 | The BitTorrent Protocol Specification v2 | Draft | Not implemented for download **[V]**: the model is v1 only; `Magnet::parse` reads `urn:btmh:1220…` but a magnet without a v1 hash cannot be added. PR #748 is open, unmerged **[R]**. | Deferred with justified limitation | A v2-only magnet is refused with a clear message (`TorrentError::V2Only`, unit test) **[V]**. A hybrid torrent downloads through its v1 half, with no v2 verification. |
| 53 | Magnet URI extension - Select specific file indices for download | Draft | Supported **[R]**: `so=` fills `only_files` when the caller did not set it | **Supported and tested** | Parsing of `so=` lists and ranges is covered by a unit test in `src/torrent/input.rs` **[V]**. A download started from a `so=` link was not run. |
| 55 | Holepunch extension | Accepted | Not implemented **[V\*]** | Unsupported | Only relevant with uTP. |

Sources for the librqbit column **[R]**: https://raw.githubusercontent.com/ikatson/rqbit/v9.1.0/README.md ; https://github.com/ikatson/rqbit/issues/500 ; https://github.com/ikatson/rqbit/pull/739 ; https://github.com/ikatson/rqbit/pull/748 ; https://github.com/ikatson/rqbit/pull/701 ; `crates/librqbit/src/session.rs`, `crates/librqbit/src/listen.rs` and `crates/librqbit/src/torrent_state/live/mod.rs` under `https://raw.githubusercontent.com/ikatson/rqbit/v9.1.0/`.

**The [V\*] search.** Run on 2026-12-04 over the local crate sources `librqbit-9.1.0`, `librqbit-core-9.1.0`, `librqbit-peer-protocol-9.1.0`, `librqbit-tracker-comms-9.1.0`, `librqbit-dht-9.1.0`, `librqbit-utp-0.7.0` and `librqbit-lsd-9.1.0` under `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`, with `grep -rniE <pattern> --include='*.rs'`. A control pattern (`ut_metadata`) returned 35 lines, so the search itself works.

| BEP | Pattern | Result |
|---|---|---|
| 6 | `have_?all\|have_?none\|allowed_?fast\|suggest_?piece\|reject_?request\|fast.?ext` | 2 lines, both names in a uTP close-reason table (`librqbit-utp-0.7.0/src/raw/ext_close_reason.rs`). No message handling. `librqbit-peer-protocol-9.1.0/src/lib.rs` lines 40 to 49 define IDs 0 to 8 and 20. |
| 40 | `canonical\|peer_?priority\|bep.?40\|crc32c` | 1 line, an unrelated `canonicalize()` call |
| 48 | `scrape` | 1 line, a commented-out constant in `tracker_comms_udp.rs` |
| 55 | `holepunch\|hole_?punch` | 0 lines |

**Status summary [R].** Final: 3. Accepted: 5, 6, 9, 10, 11, 12, 14, 15, 19, 23, 27, 29, 55. Draft: 7, 17, 40, 47, 48, 52, 53. So v2, `so=`, padding files, HTTP scrape and IPv6 `peers6` are formally Draft although clients ship them.

**Revision.** This matrix is revised at the end of M2, when the integration tests exist. A row moves to "Supported and tested" only with a test that can be shown.

### 2.1 Magnet parameters

What Rustloader's parser keeps today **[V]** (`src/torrent/input.rs`): the v1 info-hash from `xt=urn:btih:` (hex or base32), `dn` as a display hint only, `tr` entries whose scheme is http, https or udp (at most 100), and `so`. A link over 64 KiB is refused. A link with only `urn:btmh:` is refused as v2-only.

What other parsers do **[R]** (https://www.bittorrent.org/beps/bep_0009.html ; https://raw.githubusercontent.com/arvidn/libtorrent/RC_2_0/src/magnet_uri.cpp ; https://raw.githubusercontent.com/transmission/transmission/main/libtransmission/magnet-metainfo.cc ; https://raw.githubusercontent.com/webtorrent/magnet-uri/master/index.js):

| Parameter | Defined by | Risk noted in the report |
|---|---|---|
| `dn` | BEP 9 | Untrusted text. Never a path. |
| `tr` | BEP 9 | `ws://` and `wss://` tracker URLs occur in the wild. Rustloader drops them. |
| `ws` | No BEP; de facto | An outbound URL chosen by the link's author. |
| `xs` | BEP 9 says it is not used; BEP 46 (Draft) uses `urn:btpk:` | WebTorrent fetches metadata from an `xs` URL. libtorrent ignores it. The safe default is to parse and ignore. |
| `x.pe` | BEP 9 | Makes the client connect to an arbitrary host and port. |
| `so` | BEP 53 (Draft) | The BEP sets no bound. libtorrent caps the index at 10000. |

What librqbit itself does with `ws`, `xs` and `x.pe` when it is handed the full link was not read **[U]**.

---

## 3. Competitor study

All cells are **[R]** from `beps-and-clients.md` section 3 and `engines.md` section D unless tagged. Where a default is read from source code, the branch is the project's default branch today, not the last tagged release. Folx and Free Download Manager are described from their public pages only.

### 3.1 Identity

| Client | Version and date | Engine | Licence | BitTorrent v2 |
|---|---|---|---|---|
| qBittorrent | 5.3.1, 2026-11-24 | libtorrent-rasterbar; default builds on 2.1.x since 5.3.0 | Source GPLv2+, binaries GPLv3+, OpenSSL exception | Yes, since 4.4.0 with libtorrent 2.0.x |
| Transmission | 4.1.4, 2026-10-24 | Own (libtransmission) | GPLv2 or GPLv3 | The reports disagree; see 3.3 |
| Deluge | 2.2.0, 2025-04-28 | libtorrent, minimum 1.2 | GPLv3+ | Creating v2 torrents since 2.2.0. Downloading v2 or hybrid: **[U]** |
| aria2 | 1.37.0, 2023-11-15; no newer release | Own | GPL-2.0; the reports differ on the "or later" wording, see 3.3 | Not in the manual. Hybrid files parse and are used as v1 |
| WebTorrent | Library 3.0.21, 2026-07-27; Desktop 0.24.0, 2020-08-29 | Own (JavaScript) | MIT | No. Its magnet parser reads `urn:btmh` |
| rqbit | 9.1.0, 2026-10-29 | librqbit (Rust) | Apache-2.0 | No. Hybrids are used as v1, reliably from 9.1.0 |
| Folx | 5.34.14042, 3 Jun 2026 | Not stated **[U]** | Closed source; free version and paid PRO | Not stated **[U]** |
| Free Download Manager | Latest dated post: 6.34, 2026-05-19. The site also shows 6.36 and 6.35 without dates | Not stated **[U]** | Described as free; 6.x licence terms not stated on the pages fetched | Not stated **[U]** |
| Motrix | 2.5.2, 2026-12-02 | A bundled fork of aria2 (1.37.0-motrix.27) | MIT | Not stated **[U]** |

### 3.2 Behaviour

| Client | Streaming approach | Seeding default | Magnet metadata handling | Listen port and UPnP default |
|---|---|---|---|---|
| qBittorrent | Two per-torrent toggles: sequential order, and first and last pieces first. No streaming server in the files read | Seeds without limit. Optional limits by ratio, total seeding time and inactive seeding time; default action is stop | No metadata timeout setting was found in `sessionimpl.cpp` (absence of a key, not a documented statement). A separate metadata state. The add dialog shows that metadata is being retrieved, then fills the file tree. A stop condition "metadata received" exists | Random port in 1024 to 65535. UPnP / NAT-PMP on |
| Transmission | Since 4.1.0: sequential download from a chosen piece, with pieces flushed once verified. Off by default | Seeds without limit. A ratio limit of 2.0 and an idle limit of 30 minutes exist and are disabled | No timeout key. A named state for a magnet that still needs metadata. A torrent that shared no data for 30 minutes is stalled and does not count against the queue. The macOS client asks before adding a magnet (`MagnetOpenAsk` true) | Port 51413, not random. Port forwarding on (UPnP or NAT-PMP) |
| Deluge | Per-torrent sequential and first-and-last options. Off by default | Does not stop by default | The add dialog prefetches metadata and gives up after 30 s; the torrent can still be added | Random port. UPnP and NAT-PMP on |
| aria2 | No sequential option. An option to fetch the head and tail of each file first, described as useful for previewing | Seeds until ratio 1.0. A seed time of 0 disables seeding | A stop-on-zero-speed timeout exists and is disabled by default. Options to fetch or save metadata only | TCP 6881 to 6999. No UPnP or NAT-PMP option in the manual |
| WebTorrent | Streaming is the product. Default strategy is sequential. A read stream per file, an HTTP server with a URL per file, and a call to mark a byte range critical | No ratio or time limit in the API. The desktop app seeds after completion | No timeout option. A no-peers event every 30 s. Rejects a peer's `metadata_size` above 10 MB | UPnP and NAT-PMP on (Node.js only). Port not stated in the report |
| rqbit | Sequential download is the default and only option. An HTTP endpoint per file with Range support that blocks until the pieces arrive; streamed pieces are prioritised | No ratio or seed-time option. The server keeps torrents | No metadata timeout option. Peer connect timeout 2 s, read/write 10 s. A list mode prints a magnet's contents | Server: port 4240, UPnP forwarding tried by default. One-shot download: ephemeral port, no forwarding. Library default: no listener unless configured **[R]**, UPnP off **[V]** |
| Folx | Not mentioned in the public docs **[U]** | Seeds automatically after the download. A stop-at-ratio option is off by default | Not documented **[U]** | TCP 14082. A randomise option. NAT-PMP and UPnP options, defaults not stated |
| Free Download Manager | A features page mentions media preview; whether during a torrent download is not stated **[U]** | **[U]** | **[U]** | **[U]** |
| Motrix | Not mentioned | **[U]** (aria2's own default would be ratio 1.0) | **[U]** | UPnP and NAT-PMP port mapping; ports and defaults not stated |

Sources, per client:

- qBittorrent: https://api.github.com/repos/qbittorrent/qBittorrent/releases?per_page=5 ; https://www.qbittorrent.org/news ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/COPYING ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/README.md ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/src/gui/addnewtorrentdialog.ui ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/src/gui/transferlistwidget.cpp ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/src/base/bittorrent/sessionimpl.cpp ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/src/gui/optionsdialog.ui ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/src/base/bittorrent/portforwarderimpl.cpp ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/master/src/base/bittorrent/torrent.h
- Transmission: https://api.github.com/repos/transmission/transmission/releases?per_page=6 ; https://github.com/transmission/transmission/releases/tag/4.0.0 ; https://github.com/transmission/transmission/releases/tag/4.1.0 ; https://raw.githubusercontent.com/transmission/transmission/main/libtransmission/torrent-metainfo.cc ; https://raw.githubusercontent.com/transmission/transmission/main/COPYING ; https://raw.githubusercontent.com/transmission/transmission/main/docs/Editing-Configuration-Files.md ; https://raw.githubusercontent.com/transmission/transmission/main/docs/rpc-spec.md ; https://raw.githubusercontent.com/transmission/transmission/main/macosx/Defaults.plist ; https://raw.githubusercontent.com/transmission/transmission/main/macosx/Torrent.mm ; https://raw.githubusercontent.com/transmission/transmission/HEAD/news/news-4.0.0.md
- Deluge: https://deluge.readthedocs.io/en/latest/changelog.html ; https://pypi.org/pypi/deluge/json ; https://raw.githubusercontent.com/deluge-torrent/deluge/develop/deluge/core/preferencesmanager.py ; https://raw.githubusercontent.com/deluge-torrent/deluge/develop/deluge/core/core.py ; https://raw.githubusercontent.com/deluge-torrent/deluge/develop/deluge/core/torrent.py
- aria2: https://api.github.com/repos/aria2/aria2/releases?per_page=3 ; https://api.github.com/repos/aria2/aria2/releases/tags/release-1.37.0 ; https://raw.githubusercontent.com/aria2/aria2/master/doc/manual-src/en/aria2c.rst ; https://raw.githubusercontent.com/aria2/aria2/HEAD/README.rst ; https://raw.githubusercontent.com/aria2/aria2/HEAD/src/main.cc
- WebTorrent: https://api.github.com/repos/webtorrent/webtorrent/releases?per_page=3 ; https://api.github.com/repos/webtorrent/webtorrent-desktop/releases?per_page=3 ; https://raw.githubusercontent.com/webtorrent/webtorrent/master/docs/bep_support.md ; https://raw.githubusercontent.com/webtorrent/webtorrent/master/docs/api.md ; https://raw.githubusercontent.com/webtorrent/webtorrent/master/README.md ; https://raw.githubusercontent.com/webtorrent/ut_metadata/master/index.js ; https://raw.githubusercontent.com/webtorrent/webtorrent-desktop/master/src/renderer/controllers/torrent-controller.js
- rqbit: https://api.github.com/repos/ikatson/rqbit/releases/tags/v9.1.0 ; https://raw.githubusercontent.com/ikatson/rqbit/main/README.md ; https://raw.githubusercontent.com/ikatson/rqbit/main/LICENSE ; https://raw.githubusercontent.com/ikatson/rqbit/main/crates/rqbit/src/main.rs ; https://raw.githubusercontent.com/ikatson/rqbit/main/crates/librqbit/src/session.rs
- Folx: https://www.electronic.us/products/folx/ ; https://mac.eltima.com/torrent-client.html ; https://wiki.eltima.com/user-guides/folx/torrents-folx.html ; https://wiki.eltima.com/user-guides/folx/torrent-settings-folx.html ; https://wiki.eltima.com/user-guides/downloader-macos/seeding.html (this last page is the older Folx 2.x guide)
- Free Download Manager: https://www.freedownloadmanager.org/blog/ ; https://www.freedownloadmanager.org/ ; https://www.freedownloadmanager.org/features.htm
- Motrix: https://github.com/agalwood/Motrix/releases ; https://github.com/agalwood/Motrix ; https://raw.githubusercontent.com/agalwood/Motrix/HEAD/README.md

Other points from the same report **[R]**:

- Private torrents: Transmission turns PEX, DHT and local discovery off for them; aria2's options say the same; qBittorrent refuses to merge trackers into a private torrent.
- Local Peer Discovery defaults: off in Transmission's macOS client and in aria2; on in qBittorrent, Deluge, WebTorrent and rqbit.
- Built-in search: qBittorrent runs Python plugin files as the user with no sandbox. Motrix runs plugins in a QuickJS sandbox with declared host permissions. Transmission, Deluge, aria2, WebTorrent and rqbit show no built-in search in the files read.
- Motrix 2.x also ships yt-dlp media downloads beside its aria2 fork. It is the closest open-source analogue to a combined video and torrent download manager.
- libtorrent's streaming document says plain sequential mode is not ideal for streaming, and recommends ordering urgent pieces by deadline and sending each request to the peer with the shortest queue: https://www.libtorrent.org/streaming.html

### 3.3 Where the reports disagree

These are recorded, not resolved.

1. **Transmission and BitTorrent v2.** `engines.md` marks v2 and hybrid as supported since 4.0.0, from the 4.0.0 news file. `beps-and-clients.md` calls it conflicting: the 4.0.0 notes claim support, but `torrent-metainfo.cc` on `main` today says the v2 file tree is parsed and thrown away, and the magnet parser requires a v1 hash. That report's reading is that hybrids work through their v1 half and that pure-v2 download is unverified and looks unsupported. The project's earlier audit (`docs/audit/2026-11/TORRENT_ENGINE_AUDIT.md`, 2026-11-28) lists Transmission as having no v2. Open **[U]**.
2. **aria2 licence wording.** `engines.md` reads "GPL-2.0-or-later with OpenSSL exception" from a source header (`src/main.cc`). `beps-and-clients.md` reports GPL-2.0 as detected by GitHub and says the "or later" wording was not checked. The first is the more direct reading; neither changes the decision.
3. **libtorrent's default branch.** `engines.md` reports the default branch as `RC_2_1` (GitHub API). `beps-and-clients.md` names `RC_2_0` as the default branch and reads libtorrent's default settings from it. So the libtorrent defaults quoted from that report describe the 2.0 line and may differ on 2.1.x **[U]**.
4. **reqwest version.** `engines.md` describes the feature map of reqwest 0.13.5 on crates.io. This repository's `Cargo.lock` resolved reqwest 0.13.1 **[V]**. The main session's trial of librqbit's `default-tls` feature saw the same outcome the report predicts (aws-lc-rs is still compiled), so the difference has had no visible effect.
5. **Piece selection: recommendation against capability.** `literature.md` recommends the 2006 to 2012 baseline: an urgent window in deadline order and rarest-first outside it. `engines.md` reports that librqbit has sequential download only, with no rarest-first and no deadline API. The two cannot both hold with this engine. Section 6.1 records how this is handled.

### 3.4 What Rustloader takes from this

Decided for M2:

1. Streaming is a loopback HTTP endpoint with Range support that holds the response until the pieces arrive, as rqbit and WebTorrent do. Rustloader adds a token and plays the stream in AVPlayer (section 7).
2. File selection is on or off per file. The user is told that a file sharing a piece with a selected file is partly written. aria2's manual says this outright, and prototype step B saw it: the deselected file held 65,659 bytes **[V]**.
3. No claim of v2 support on the strength of parsing. Hybrids are treated as v1 and the UI says so.
4. No network control API for torrents, no run-a-program-on-completion hook, no search plugins (section 4).
5. Seeding limits by ratio and time are Rustloader's to implement; the engine has only an upload rate limit **[R]**.
6. Plain wording on privacy: no anonymity claim, no proxy claim (section 6.7).

Recommended by the report, not yet decided:

7. Show the add dialog while magnet metadata loads, with its own visible state. Bound the wait in the add flow, not in the engine: Deluge stops after 30 s, the engines wait without limit.
8. Ask before adding a torrent from a magnet link opened by another app. A web page can trigger a `magnet:` URL.
9. State the seeding policy at first use. The mainstream default is unlimited seeding; aria2 stops at ratio 1.0. A download manager whose users expect "download, then done" must say whether it uploads and for how long.
10. A random listen port chosen once, not the historical 6881 to 6889 range. The report also recommends UPnP on by default with a visible switch; librqbit's default is off **[V]**.
11. Private torrents: do not merge extra trackers into them, and re-check the private flag once magnet metadata arrives.
12. Local Peer Discovery: do not leave it on by default without a note. It multicasts info-hashes on the local network.
13. The macOS integration set used by Transmission and qBittorrent: the `magnet` URL scheme, the `.torrent` type with a `com.bittorrent.torrent`-conforming UTI, drops on the window and Dock icon, a completion notification.

---

## 4. Security lessons from past client advisories

Source: `beps-and-clients.md` section 4 **[R]**. **The CVE identifiers below are copied exactly as that report gives them. The main session has not re-verified the identifiers or the advisory texts.** The report notes one identifier that the MITRE API did not return; it is marked.

| # | What happened | Design rule for Rustloader | State in Rustloader |
|---|---|---|---|
| 1 | CVE-2026-57079 (Net::BitTorrent for Perl before 2.1.0): file names were validated on the `.torrent` path only. Names arriving through BEP 9 metadata went to storage unchecked and escaped the download folder. The peer also controls the hashes, so verification passed. Older cases of the class: CVE-2009-1760 (libtorrent), CVE-2010-0012 (Transmission). | One check, applied to every source of an info dictionary. Hash verification is no defence: the attacker wrote the hashes. | The check exists with unit tests in `src/torrent/preview.rs` **[V]**. Both sources (a `.torrent` file and peer-supplied metadata) are to pass through it. |
| 2 | CVE-2026-124582 (WebTorrent up to 2.8.5 / 3.0.21): path traversal through `file.path`; the upstream issue was closed as not planned. Transmission 4.1.1 began to require UTF-8 file names. | Do not assume the dependency sanitises paths. Test with hostile names. | librqbit's `validate` refuses `..`, a separator in a raw name, an empty name and exact duplicates. It does not check letter case, Unicode normalisation, control characters, NUL, name length or `.` **[V]**. Rustloader adds its own checks (decision document, section 5). |
| 3 | CVE-2024-51774 (qBittorrent before 5.0.1): HTTPS downloads continued after certificate errors. Exposed: a downloaded and executed installer, the update feed, RSS, a GeoIP database. | One HTTP client with certificate verification on. Every fetched resource is attack surface. Verify the hash or signature of anything executed. | Applies to search adapters and to the planned webseed fetch. Engine updates already verify a published SHA-256 (invariant I-12). |
| 4 | CVE-2025-54310 (qBittorrent before 5.1.2): a link in an RSS item or search result could reference a local file. Later fix: only http(s) URLs are opened from those sources. | Allow-list URL schemes for anything that came from remote content: search results, tracker URLs, webseed URLs, `xs`. | Magnet trackers are limited to http, https and udp **[V]**. Search adapters must apply the same rule. |
| 5 | Outbound requests chosen by a torrent are an SSRF vector. libtorrent has `ssrf_mitigation` on by default. qBittorrent 5.2.1 stopped SSRF through HTTP redirection. A Deluge endpoint fetched a URL from the request path; the GitHub Security Lab advisory lists it as CVE-2025-46563 (GHSL-2024-190), but the MITRE API returned "record does not exist" for it today. | The planned webseed fetch must refuse loopback and private-network targets, and must re-check after every redirect. Same for any metadata URL. | Planned with the webseed path. Not implemented. |
| 6 | Parsers of peer and tracker input lacked limits. rqbit 9.1.0 fixed three remote crashes (bencode recursion depth, an off-by-one in the `ut_metadata` bounds check, a panic in listener accept). Transmission 4.1.0 to 4.1.3 hardened several parsers and fixed a use-after-free. aria2 up to 1.37.0: CVE-2026-71832 (divide by zero in `src/bittorrent_helper.cc`) and CVE-2026-75421 (stack-buffer-underflow in `IOFile::getLine()`); there is no aria2 release after 1.37.0. | In Rust the failure is a panic or abort, which is still a remote denial of service for a GUI app. Bound size, count and depth of everything from the wire. Pin the engine at or above 9.1.0. | Engine: metadata over 32 MiB refused; bencode nesting bounded at 128 **[V]**. Rustloader: `.torrent` files up to 64 MiB, magnet links up to 64 KiB, 100 trackers, 4,096 files **[V]**. Fuzzing of Rustloader's own parsing has not been done **[U]**. |
| 7 | A local control API is reachable from a browser. CVE-2026-116748 (Transmission 4.0.0 before 4.1.3): permissive CORS exposed the anti-CSRF token to any web origin. CVE-2026-38978 (through 4.1.1): clickjacking. Deluge 2.2.0 fixed four unauthenticated Web UI endpoints. qBittorrent: CVE-2023-30801 (default Web UI credentials), an unauthenticated file-serving bug fixed in 4.5.2, an authentication bypass fixed in 5.3.0. | No network control surface for torrents. The one local server Rustloader adds (the stream endpoint) binds to loopback, requires a token and serves only file bytes. The report also recommends validating Host and Origin. | Loopback and token are decided. Host and Origin validation is recommended, not yet decided. This lesson is one reason a bundled daemon was rejected. |
| 8 | CVE-2019-13640 (qBittorrent before 4.1.7): command injection through shell metacharacters in a torrent name passed to a completion hook. In CVE-2026-116748 and CVE-2023-30801 the hook turned an API flaw into code execution. | No completion hooks. No shell interpolation of any torrent-derived string. | No such feature is planned. |
| 9 | Transmission 4.1.4 fixed a possible RCE in the macOS client that needed local write access to preferences (GHSA-v7mp-fpv3-jf5r; the advisory page returned 404, so the mechanism is unpublished). | Do not execute or load a path taken from a preferences file without validation. | General rule; nothing torrent-specific planned. |
| 10 | Update and distribution channels: Deluge's version check used plain HTTP (GHSL-2024-189). Free Download Manager's own statement says a page on its site was compromised in 2020 and redirected some Linux downloads to a malicious package until 2022. Transmission 4.1.4 moved update signing from DSA to EdDSA. | HTTPS and signature verification for updates; published checksums. | Outside the torrent engine; recorded for the release process. |
| 11 | Search plugins are remote code. qBittorrent's run as the user with no sandbox. | No plugin system. Search is a fixed set of built-in adapters to documented sources (section 8). | Decided. |
| 12 | CVE-2026-50574 (yt-dlp before 2026.06.09): with aria2c as external downloader, insufficiently sanitised input allowed an arbitrary file write. | Keep the bundled yt-dlp at or above 2026.06.09. Never hand it aria2c as an external downloader. | Concerns the existing stack, not the torrent engine. |
| 13 | qBittorrent 5.0.2 handles Mark-of-the-Web on Windows, i.e. it tags downloaded files. Whether any of these clients sets the quarantine attribute on macOS was not checked. | Torrent downloads that the queue completes get the same quarantine mark as other downloads (invariant I-15). | To confirm with a test in M2. |
| 14 | PEX and DHT can aim a client at a victim (BEP 11's security section; BEP 7's withdrawal of client-supplied IP parameters). libtorrent caps PEX peers at 50 and offers a no-privileged-ports option. | Keep the engine's connection limits. Do not add peer sources of our own. | librqbit's default peer limit is 128 per torrent **[V]**. Its PEX caps were not read **[U]**. |

Sources **[R]**: https://cveawg.mitre.org/api/cve/CVE-2026-57079 ; https://cveawg.mitre.org/api/cve/CVE-2009-1760 ; https://cveawg.mitre.org/api/cve/CVE-2010-0012 ; https://cveawg.mitre.org/api/cve/CVE-2026-124582 ; https://github.com/transmission/transmission/releases/tag/4.1.1 ; https://cveawg.mitre.org/api/cve/CVE-2024-51774 ; https://sharpsec.run/rce-vulnerability-in-qbittorrent/ ; https://openwall.com/lists/oss-security/2024/10/30/4 ; https://www.qbittorrent.org/news ; https://cveawg.mitre.org/api/cve/CVE-2025-54310 ; https://raw.githubusercontent.com/arvidn/libtorrent/RC_2_0/include/libtorrent/settings_pack.hpp ; https://securitylab.github.com/advisories/GHSL-2024-188_GHSL-2024-191_Deluge ; https://api.github.com/repos/ikatson/rqbit/releases/tags/v9.1.0 ; https://github.com/transmission/transmission/releases/tag/4.1.0 ; https://github.com/transmission/transmission/releases/tag/4.1.2 ; https://github.com/transmission/transmission/releases/tag/4.1.3 ; https://cveawg.mitre.org/api/cve/CVE-2026-71832 ; https://cveawg.mitre.org/api/cve/CVE-2026-75421 ; https://cveawg.mitre.org/api/cve/CVE-2026-116748 ; https://cveawg.mitre.org/api/cve/CVE-2026-38978 ; https://cveawg.mitre.org/api/cve/CVE-2023-30801 ; https://cveawg.mitre.org/api/cve/CVE-2019-13640 ; https://github.com/transmission/transmission/releases/tag/4.1.4 ; https://www.freedownloadmanager.org/blog/?p=664 ; https://securelist.com/backdoored-free-download-manager-linux-malware/110465/ ; https://github.com/qbittorrent/search-plugins/wiki/Unofficial-search-plugins ; https://cveawg.mitre.org/api/cve/CVE-2026-50574 ; https://www.bittorrent.org/beps/bep_0011.html ; https://www.bittorrent.org/beps/bep_0007.html ; https://raw.githubusercontent.com/arvidn/libtorrent/RC_2_0/src/settings_pack.cpp

Advisory databases checked by the reports **[R]**: no published advisories on the rqbit repository; no GitHub Advisory Database entry for librqbit, rqbit, librqbit-core, librqbit-dht, librqbit-utp, librqbit-peer-protocol or librqbit-bencode; no RustSec package page for the librqbit crates (https://api.github.com/repos/ikatson/rqbit/security-advisories ; https://rustsec.org/packages/librqbit.html). qBittorrent, Transmission, webtorrent and webtorrent-desktop also show no published GitHub advisories; they disclose through release notes and CVE records.

Limits other clients enforce, for comparison **[R]**:

| Limit | Value | Source |
|---|---|---|
| libtorrent magnet metadata size | about 30 MiB | https://raw.githubusercontent.com/arvidn/libtorrent/RC_2_0/src/settings_pack.cpp |
| libtorrent `.torrent` load limits | buffer 10,000,000 bytes; pieces 0x200000; decode depth 100; tokens 3,000,000 | https://raw.githubusercontent.com/arvidn/libtorrent/RC_2_0/include/libtorrent/torrent_info.hpp |
| Transmission metadata size | 8 MiB | https://raw.githubusercontent.com/transmission/transmission/main/libtransmission/torrent-magnet.h |
| WebTorrent metadata size | 10 MB | https://raw.githubusercontent.com/webtorrent/ut_metadata/master/index.js |
| librqbit metadata size | 32 MiB **[V]** | `src/peer_info_reader/mod.rs` in the 9.1.0 crate |
| Rustloader `.torrent` file size | 64 MiB **[V]** | `src/torrent/input.rs` |

---

## 5. Scientific literature, 2024 to 2026

Source: `literature.md` **[R]**. The question asked was: does any credible work from 2024 onward justify changing established engineering choices in a BitTorrent client with watch-while-downloading playback?

**Bottom line of the report.** The field is thin. A Crossref title search for "BitTorrent" from 2024 onward returned 13 records; an arXiv search returned 7. None studies piece picking, choking, deadline requests, rebuffering or time-to-first-frame in a real BitTorrent swarm. No paper found justifies a new algorithm. The items that support concrete choices are engineering notes and security or measurement studies.

**Limits of the review.** Reading depth is stated per item. IEEE Xplore, ACM DL, ScienceDirect and ResearchGate refused the fetch tool, so most IEEE and ACM items are abstract only. Pages read through the fetch tool passed a summarising model. Proceedings of SIGCOMM, NSDI, IMC, MMSys and CoNEXT were searched by keyword only. Every DOI was returned by Crossref today unless marked.

Each finding below has the same fields. "Applicability" is written for Rustloader on librqbit.

### F1. The lead paper: bandwidth efficiency in P2P streaming

- **Authors, title:** Olayiwola, Ojo, Abanikannda, Alaje. "Numerical investigation and performance analysis of bandwidth efficiency in P2P streaming systems."
- **Venue, date, DOI:** Discover Applied Sciences 8, article 991 (Springer, open access). Published 2026-06-17. https://doi.org/10.1007/s42452-026-08988-1 . Peer-reviewed. Full text read, *summariser*.
- **What was measured:** a three-variable mean-field ODE model of aggregate bandwidth at the root, parent and child tiers of a tree overlay, with packet-loss and congestion terms. Outputs are equilibria, eigenvalue stability and sensitivity indices. A small ns-3 run measured per-child goodput, loss and delay.
- **Conditions:** a numerical model solved in Python. ns-3 version 3.39 with one server, one root peer, three parent peers and ten child peers. A simulation and model study; no testbed, no real swarm.
- **Reported results (as extracted by the summariser):** a packet-loss stability threshold near 0.093; goodput about 6.33 Mbps under low congestion against 4.79 Mbps under high congestion; model against ns-3 agreement R squared 0.9977, computed on two regime means.
- **Limitations:** stated by the authors: no churn, no explicit topology, the ns-3 run implements no P2P protocol, one small configuration. Added by the report: the paper states a global stability theorem and also reports unstable scenarios and speaks of chaotic behaviour, though a positive eigenvalue shows local instability, not chaos; the model-against-simulation fit rests on two data points; the paper does not mention BitTorrent, piece selection, rarest-first or any real client.
- **Applicability to Rustloader:** none. It models a tree-shaped live overlay at the level of aggregate bandwidth.
- **Implementation cost:** not applicable. **Expected benefit:** none.
- **Reproduce or falsify:** the ODE system can be re-solved from the published equations. Nothing in it can be tested against a BitTorrent client.
- **Verdict:** not a basis for any M2 design choice.

### F2. libtorrent 2.1.0 changes its default disk backend away from mmap

- **Authors, title:** Arvid Norberg. libtorrent v2.1.0 release notes.
- **Venue, date, URL:** GitHub discussion arvidn/libtorrent #8570, 2026-07-09. https://github.com/arvidn/libtorrent/discussions/8570 . An engineering note, not peer-reviewed. *Summariser*.
- **What it reports:** a new default disk backend built on positional vectored reads and writes. The maintainer judges regular I/O calls better for spinning disks, network mounts and FUSE drives, and the mmap backend probably better for local NVMe. Piece hashes run on dedicated threads apart from the I/O threads.
- **Conditions:** no benchmark numbers are published in the notes.
- **Limitations:** no measurements. The changelog lists several concurrency fixes in the new backend, so it is young.
- **Applicability to Rustloader:** supports using librqbit's default filesystem storage, whose storage trait is positional (`pread_exact`, `pwrite_all`, `pwrite_all_vectored`) **[R]**, and not the mmap example storage. Users put downloads on external disks and network shares.
- **Implementation cost:** none; it is the default. **Expected benefit:** unknown in size; it may be zero on a local SSD.
- **Reproduce or falsify:** download the same large torrent from a local seed to an internal SSD, an external spinning disk and a network mount, once with the default storage and once with the mmap example storage. Record wall time, peak resident memory and time to first playable byte. The choice is wrong for our users if positional I/O is not at least as good on the last two.
- **Related baseline:** Crotty, Leis, Pavlo, "Are You Sure You Want to Use MMAP in Your Database Management System?", CIDR 2022, https://db.cs.cmu.edu/mmap-cidr2022/ (summary page only).

### F3. LEDBAT++ and rLEDBAT: status of background congestion control

- **Authors, title:** Balasubramanian, Ertugay, Havey, Bagnulo, "LEDBAT++: Congestion Control for Background Traffic" (draft-irtf-iccrg-ledbat-plus-plus-06). Bagnulo, García-Martínez, Montenegro, Balasubramanian, "rLEDBAT: Receiver-Driven Low Extra Delay Background Transport for TCP" (RFC 9840).
- **Venue, date, URL:** IRTF ICCRG. Draft 06 dated 2026-01-29; the datatracker showed it active and last updated 2026-11-16, with no RFC number. RFC 9840 published September 2025, Experimental. https://www.ietf.org/archive/id/draft-irtf-iccrg-ledbat-plus-plus-06.html ; https://www.rfc-editor.org/rfc/rfc9840.html . Neither is an IETF standard. *Summariser*.
- **What they specify:** LEDBAT++ uses round-trip time in place of one-way delay, a 60 ms target in place of 100 ms, a dynamic gain, multiplicative decrease and periodic slowdowns. It names five LEDBAT problems, among them latecomer advantage and inter-flow fairness. rLEDBAT runs the controller at the TCP receiver.
- **Conditions:** the draft has no measurement data. It reports deployment as a TCP congestion control in Windows.
- **Limitations:** defined for TCP only. It does not address uTP. Still a draft.
- **Applicability to Rustloader:** none for implementation. uTP is the engine's code, and Rustloader leaves uTP off in this release.
- **Implementation cost:** high if attempted; it would fork the engine's transport. **Expected benefit:** unproven for uTP.
- **Reproduce or falsify:** not worth doing now. If uTP is ever turned on: one uTP bulk transfer beside one TCP video call on a shaped link.

### F4. LEDBAT++ evaluated in ns-3

- **Authors, title:** Kapetanidou, Zacharis, Kostopoulos, Tsaoussidis. "Experimenting with Ledbat++: Fairness, Flow Scalability and LBE Compliance."
- **Venue, date, DOI:** 2024 IFIP Networking Conference, 2024-06-03. DOI 10.23919/IFIPNetworking62109.2024.10619757 ; PDF https://dl.ifip.org/db/conf/networking/networking2024/1571002701.pdf . Peer-reviewed. Full PDF read by the research agent.
- **What was measured:** congestion windows, per-flow throughput and Jain's fairness index for LEDBAT and LEDBAT++ against each other and against 16 TCP variants.
- **Conditions:** ns-3 simulation only. Dumbbell and multi-bottleneck topologies, 2 to 8 competing flows and up to 100 reverse flows, bottlenecks from 2 Mbps to 1 Gbps, 300 s runs.
- **Findings:** LEDBAT++ removes the latecomer advantage of legacy LEDBAT and yields to regular TCP flows. With several bottlenecks its effect on TCP becomes noticeable. The paper's related-work section characterises earlier testbed work (Computer Networks 2022, DOIs 10.1016/j.comnet.2022.109036 and 10.1016/j.comnet.2022.109460, not opened by the agent) as finding it still rather aggressive against CUBIC with small buffers and against BBRv2.
- **Limitations:** simulation only; no lossy or wireless links; TCP LEDBAT++, not uTP.
- **Applicability to Rustloader:** indirect. Rustloader must not present any transport as a guarantee that torrents will not disturb other traffic. The control it offers is explicit upload and download rate limits. The engine has both **[R]**; the prototype used the download limit **[V]**.
- **Implementation cost:** low. **Expected benefit:** predictable behaviour on networks where delay-based control cannot sense the queue.
- **Reproduce or falsify:** on a shaped link with a small buffer, run a torrent upload beside a TCP download and a ping, with no rate limit set. If latency and TCP throughput are unaffected, the concern does not apply to that network.

### F5. Pscheduler: multi-source scheduling with redundancy in a peer CDN

- **Authors, title:** Wei, Zhang, Li, Xue, Peng, Pang, Liu, Han, Li. "Pscheduler: QoE-Enhanced MultiPath Scheduler for Video Services in Large-scale Peer-to-Peer CDNs."
- **Venue, date, DOI:** IEEE INFOCOM 2024, 2024-05-20, DOI 10.1109/INFOCOM52122.2024.10621211 . Journal version: IEEE JSAC 43(2), February 2025, DOI 10.1109/JSAC.2025.3528809 . Peer-reviewed. Conference paper: abstract and introduction read. Journal version: *abstract only*.
- **What was measured:** goodput, data delivery waiting time and rebuffering rate for on-demand video fetched in parallel from many edge devices plus a CDN.
- **Conditions:** a production A/B test with about 100,000 Douyin users.
- **Reported results:** the authors report gains of 60% in goodput, 20% in waiting time and 30% in rebuffering rate against the operator's previous scheduler.
- **Limitations:** proprietary system and data; one operator; managed edge devices with a CDN behind them, not a volunteer swarm; packet-level control over a custom transport; short videos.
- **Applicability to Rustloader:** by analogy only. It supports two ideas: send urgent data to the source with the shortest expected delivery time, and spend a little redundancy near the playhead. librqbit has a stream window, not deadline requests or redundancy **[R]**. The paper supplies no algorithm to port, and Rustloader writes no picker.
- **Implementation cost:** high (it would need our own picker), so not done. **Expected benefit:** unmeasured in a swarm.
- **Reproduce or falsify:** a local swarm with one fast seed and several slow or stalling seeds. Stream a file through the engine's window and count stalls and stall time.

### F6. PCDN+: a peer CDN for on-demand video

- **Authors, title:** Zhang, Wang, Shi, Pang, Nahrstedt, Liu. "Managing Edge Resources at Scale: A Peer-to-Peer CDN for On-Demand Video Streaming."
- **Venue, date, DOI:** ACM Transactions on Computer Systems. Crossref gives 2026-07-27; Semantic Scholar gives 2026-05-22. DOI 10.1145/3816021 . Peer-reviewed. *Abstract only*.
- **What was measured:** service speed, overload and use of low-cost edge resources, by A/B test and production deployment.
- **Conditions:** scale not given in the abstract.
- **Limitations:** abstract only, so no numbers; managed infrastructure, not a swarm.
- **Applicability to Rustloader:** low. One point transfers: many parallel connections from one client can slow each other on the same bottleneck. That argues for keeping the engine's connection limit (128 per torrent **[V]**) and not raising it.
- **Implementation cost:** none. **Expected benefit:** none claimed.
- **Reproduce or falsify:** sweep the per-torrent connection limit on a shaped link and plot throughput and stall time.

### F7. Multipath-aware smart preloading

- **Authors, title:** Wei, Zhang, Li, Xue, Peng, Han. "Multipath Smart Preloading Algorithms in Short Video Peer-to-Peer CDN Transmission Architecture."
- **Venue, date, DOI:** IEEE Network, May 2024. DOI 10.1109/MNET.2023.3321526 . Peer-reviewed magazine article. *Abstract only*.
- **What was measured:** wasted traffic and quality of experience under a learned policy that sizes the next preloaded range.
- **Conditions:** Douyin user feedback. The abstract reports about 26% less wasted traffic.
- **Limitations:** abstract only; a short-video feed, where waste comes from swiping away; a learned policy on proprietary data.
- **Applicability to Rustloader:** low. A torrent player downloads the whole file anyway. The plain idea that transfers is to size the urgent window from the buffer level in seconds, not from a fixed size. librqbit's window is a fixed 32 MiB per stream **[R]**.
- **Implementation cost:** would need an engine change. **Expected benefit:** unmeasured in a swarm.
- **Reproduce or falsify:** stream low-bitrate and high-bitrate files through the fixed window on the local swarm of F5 and compare stalls.

### F8. Spider: P2P for low-latency live video

- **Authors, title:** Zhang, An, Zhou, Li, Liu, Pei, Zhu, Liu, Ma. "Reviving Peer-to-Peer Networking for Scalable Crowdsourced Live Video Streaming."
- **Venue, date, DOI:** IEEE/ACM Transactions on Networking 32(4), August 2024. DOI 10.1109/TNET.2024.3380395 . Peer-reviewed. *Abstract only*.
- **What was measured:** stall rate, video quality and CDN bandwidth against a CDN baseline.
- **Conditions:** 20.9 thousand live sessions in deployment. The abstract reports a stall rate down 52.57%, quality up 8.22% and up to 66% of CDN bandwidth saved.
- **Limitations:** live streaming with a push mode between paired peers and an operator-run pairing service. Not on-demand, not a swarm protocol.
- **Applicability to Rustloader:** none.
- **Implementation cost, expected benefit, test:** not applicable.

### F9. A torrent-based illegal streaming ecosystem, reverse-engineered by its authors

- **Authors, title:** Ahn, Jung, Yoo, Park, Lee (Korea University). "Watch Out Your TV Box: Reversing and Blocking a P2P-based Illegal Streaming Ecosystem."
- **Venue, date, URL:** 34th USENIX Security Symposium, August 2025. https://www.usenix.org/conference/usenixsecurity25/presentation/ahn (USENIX assigns no DOI). Peer-reviewed. Full PDF extracted; abstract, introduction, section 3.2.2 and section 5.2 read.
- **What was measured:** a set-top box service whose video-on-demand app uses a torrent file, a tracker and standard torrent communication beside an HTTP file server, and whose live app uses a proprietary P2P protocol. The authors collected peers from tracker and peer-list responses.
- **Conditions:** a real deployed system; two months; 30 snapshots of 13,438 to 19,889 concurrent users; 131,175 unique users and 78 servers identified. Vulnerabilities were confirmed on the authors' own devices.
- **Findings relevant here:** peer lists hand out the addresses and ports of every participant. For video on demand the authors say the HTTP file server often played a major role in playback. In the proprietary live protocol one crafted packet from a peer crashed the native library.
- **Limitations:** one ecosystem. The crash is in a proprietary library, not a BitTorrent implementation. The torrent path was not attacked. The HTTP observation is qualitative.
- **Applicability to Rustloader:** direct, as a threat illustration. Any peer can send any bytes. Safe Rust removes memory corruption but not panics, unbounded allocation or CPU exhaustion. The HTTP point supports the planned webseed path, with low confidence.
- **Implementation cost:** low to medium: limits, and fuzz targets for our own parsing of magnet links and torrent files. **Expected benefit:** fewer remotely triggerable crashes and stalls.
- **Reproduce or falsify:** fuzz every parser Rustloader owns. Run a hostile test peer that sends oversized length prefixes, endless metadata pieces, request floods and never-completing pieces. Assert bounded memory and that playback from other peers continues.

### F10. Stealthy Peers: risks of WebRTC peer-assisted video delivery

- **Authors, title:** Tang, Alowaisheq, Mi, Chen, Wang, Dou. "Stealthy Peers: Understanding Security and Privacy Risks of Peer-Assisted Video Streaming."
- **Venue, date, DOI:** 54th IEEE/IFIP DSN, 2024-06-24. DOI 10.1109/DSN58291.2024.00041 ; preprint arXiv:2212.02740. Peer-reviewed. *Abstract only*.
- **What was measured:** 3 peer-delivery providers, 134 customer websites, 38 mobile apps and 9 large sites, in controlled experiments.
- **Findings:** free riding, pollution of video segments, resource squatting and leakage of viewers' IP addresses.
- **Limitations:** abstract only. Browser WebRTC systems, where segments are not always verified. BitTorrent verifies every piece, so the pollution result does not transfer directly.
- **Applicability to Rustloader:** one rule. Never hand unverified data to the player. The engine's `FileStream` holds a read until the piece at the cursor is verified **[R]**; the stream server must serve only bytes obtained through it.
- **Implementation cost:** low. **Expected benefit:** removes a pollution risk.
- **Reproduce or falsify:** a hostile peer that sends corrupt blocks for pieces inside the playback window. Assert the player never receives a byte from a piece that later fails its hash.

### F11. Content censorship by Sybil placement in a Kademlia DHT

- **Authors, title:** Sridhar, Ascigil, Keizer, Genon, Pierre, Psaras, Rivière, Król. "Content Censorship in the InterPlanetary File System."
- **Venue, date, DOI:** NDSS 2024. DOI 10.14722/ndss.2024.23153 ; preprint arXiv:2307.12212. Peer-reviewed. *Abstract only*.
- **What was measured:** an attack that places Sybil identities closer to a content ID than the honest resolvers, so lookups return nothing useful; a detector and a mitigation.
- **Conditions:** the abstract reports a 99.6% detection rate. Whether the attack ran on the live network is not confirmed from the abstract.
- **Limitations:** abstract only. IPFS, not the Mainline DHT.
- **Applicability to Rustloader:** the weakness is structural to Kademlia, and Mainline has the same structure. Never let the DHT be the only peer source when another exists. Trackers and PEX stay on beside it.
- **Implementation cost:** low; keep the engine's peer sources enabled. **Expected benefit:** peer discovery that still works when one torrent's DHT lookups are attacked.
- **Reproduce or falsify:** in a private DHT of a few hundred nodes, add Sybil nodes with IDs next to an info-hash that answer with no peers. Measure time to first peer with DHT only and with DHT plus a tracker.

### F12. Active Sybil attack and defence in the IPFS DHT

- **Authors, title:** de Moura Netto, Cholez, Ignat. "Active Sybil attack and efficient defense strategy in IPFS DHT."
- **Venue, date, DOI:** Computer Networks 282 (2026), article 112277. DOI 10.1016/j.comnet.2026.112277 ; preprint arXiv:2505.01139. Peer-reviewed. The arXiv v2 HTML was read (*summariser*), not the publisher's version.
- **What was measured:** eclipse rate for target content, and nodes contacted per publish, for three publish strategies.
- **Conditions:** the live public IPFS network of about 13,000 nodes; 14 Sybil nodes per attack, 5 attacks in parallel, from one desktop machine; 15 days. Only the authors' own test content was targeted. The preprint reports about 80% eclipse against the best prior mitigation.
- **Limitations:** small samples (5 content IDs, 5 repeats); no latency results; the detector had an 11% false-positive rate; one implementation.
- **Applicability to Rustloader:** the same lesson as F11, with a cost figure: 14 Sybil nodes per attack, run from one machine. Mainline is far larger than that IPFS network, but the neighbourhood of one info-hash is still only k nodes wide (K is 8 in BEP 5). The defences are DHT protocol changes and belong to the engine or a BEP, not to an application.
- **Implementation cost:** none beyond F11. **Expected benefit:** as F11.
- **Reproduce or falsify:** as F11.

### F13. Mainline DHT crawl observations, October 2026

- **Authors, title:** Dennis Trautwein (ProbeLab). "Mainline DHT Crawl Findings."
- **Venue, date, URL:** GitHub issue pubky/mainline #129, 2026-10-20. https://github.com/pubky/mainline/issues/129 . An engineering note, not reviewed; its author calls the crawl very early stage. *Summariser*.
- **What was measured:** one crawl of the Mainline DHT: 26.7 million addresses discovered, 3.79 million nodes answered. A closer look at 126 nodes of one Rust DHT crate.
- **Findings:** most discovered addresses did not answer. On two mobile-carrier addresses, 24 of 35 node IDs did not match their address under BEP 42, which the author attributes to carriers reassigning addresses.
- **Limitations:** one crawl, one vantage point, a 126-node subset.
- **Applicability to Rustloader:** BEP 42 should stay a preference, not a hard filter; strict enforcement would drop honest users behind carrier NAT. How librqbit's DHT treats BEP 42 is not covered by any report **[U]**. Rustloader changes nothing in the engine's DHT.
- **Implementation cost:** none. **Expected benefit:** avoids losing reachable DHT nodes.
- **Reproduce or falsify:** log for one day the share of DHT responders whose node ID fails the BEP 42 check and the share of queries that time out.

### F14. Large-scale measurement of decentralised NAT hole punching

- **Authors, title:** Trautwein, Ihle, Schubotz, Breitinger, Gipp. "Large-Scale Measurement of NAT Traversal for the Decentralized Web: A Case Study of DCUtR in IPFS."
- **Venue, date, DOI:** ACM IMC 2026 (October 2026). DOI 10.1145/3777912.3809138 ; preprint arXiv:2604.12484. Peer-reviewed. *Abstract only*.
- **What was measured:** outcomes of over 4.4 million hole-punch attempts from more than 85,000 networks in the production IPFS network.
- **Conditions:** the abstract reports about 70% success for the hole-punching stage, conditional on the earlier stages having succeeded.
- **Limitations:** abstract only; a conditional figure, not an end-to-end connectivity rate; libp2p's protocol, not BitTorrent's.
- **Applicability to Rustloader:** BitTorrent's counterpart is the holepunch extension (BEP 55) over uTP, plus port mapping. librqbit has no holepunch **[V\*]**, and Rustloader leaves uTP off. So M2 gets none of this benefit: two peers that are both behind NAT will not connect. This is a known limitation, most felt on thin swarms.
- **Implementation cost:** not available in the engine. **Expected benefit:** more reachable peers, if it existed.
- **Reproduce or falsify:** count connected peers and time to first piece on a thin, legitimately shared torrent from behind a home NAT, with UPnP port mapping on and off.

### F15. BUT2: passive identification of sharers on BitTorrent

- **Authors, title:** Barreto, dos Santos, Gonçalves, Guidoni, Rocha, Meneguette. "BUT2: A Novel Tool for Tracking and Identifying Illegal Files Shared on the BitTorrent Network Through Passive Searches."
- **Venue, date, DOI:** IEEE LATINCOM 2024, 2024-11-06. DOI 10.1109/LATINCOM62985.2024.10770622 . Peer-reviewed. *Abstract only*.
- **What was measured:** IP addresses gathered by one passive search node for targeted content: 4,677 addresses.
- **Conditions:** one node; the method is not described in the abstract.
- **Limitations:** abstract only.
- **Applicability to Rustloader:** with F16 and F9 it confirms, with current data, that a swarm participant's IP address and what it shares can be observed by anyone at negligible cost. The UI must not promise anonymity. The private flag must be honoured. The report also suggests offering bind-to-interface so a user can pin traffic to a VPN; whether librqbit can bind outgoing connections to an interface was not read **[U]**.
- **Implementation cost:** low (wording). **Expected benefit:** honest expectations; no technical privacy gain is available inside the protocol.
- **Reproduce or falsify:** join a test torrent from two machines and confirm each can list the other's address through tracker, DHT and PEX separately.

### F16. Profiling users from public torrent metadata

- **Authors, title:** de Jong, Cascavilla, De Pascale. "Breadcrumbs in the Digital Forest: Tracing Criminals through Torrent Metadata with OSINT."
- **Venue, date, URL:** arXiv:2601.01492, 2026-01-04. https://arxiv.org/abs/2601.01492 . A preprint with no venue stated. *Abstract only*.
- **What was measured:** tracker responses and index data for 206 popular torrents, giving more than 60,000 unique IP addresses, enriched with geolocation and VPN or proxy flags.
- **Conditions:** collection period not stated in the abstract.
- **Limitations:** preprint; abstract only; an IP address is a weak proxy for a person.
- **Applicability, cost, benefit, test:** as F15.

### F17. Kademlia lookup privacy through query obfuscation

- **Authors, title:** Daniel, Michel, Tschorsch. "Improving Kademlia Lookup Privacy through Query Obfuscation."
- **Venue, date, DOI:** 40th ACM/SIGAPP Symposium on Applied Computing, 2025-03-31. DOI 10.1145/3672608.3707703 . Peer-reviewed. *Abstract only*.
- **What was measured:** three obfuscation methods, analysed with measurements from the public IPFS network.
- **Conditions:** analysis, not a deployment.
- **Limitations:** abstract only; needs protocol changes on both sides.
- **Applicability to Rustloader:** none. On Mainline a lookup carries the info-hash in clear and a client cannot change that alone.
- **Implementation cost, expected benefit, test:** not applicable.

### F18. DHT record publication time in IPFS

- **Authors, title:** Trautwein, Wei, Psaras, Schubotz, Castro, Gipp, Tyson, "IPFS in the Fast Lane: Accelerating Record Storage with Optimistic Provide". Follow-up: Bistas, Xylomenos, "Evaluating IPFS Optimistic Provide in the Wild".
- **Venue, date, DOI:** IEEE INFOCOM 2024 (2024-05-20), DOI 10.1109/INFOCOM52122.2024.10621404 ; IEEE CSCN 2024 (2024-11-25), DOI 10.1109/CSCN63874.2024.10849702 . Peer-reviewed. Search summary and *abstract only*.
- **What was measured:** time and overhead to store a record on the closest DHT nodes.
- **Conditions:** the live IPFS network for the follow-up.
- **Limitations:** abstract level only; IPFS; it concerns announce, not lookup.
- **Applicability to Rustloader:** low. For streaming, what matters is how soon a lookup returns the first peers, and that is inside the engine's DHT.
- **Implementation cost:** none. **Expected benefit:** none for playback.
- **Reproduce or falsify:** measure the time from adding a magnet link to the first peer connection, split by source (tracker, DHT, PEX). If the DHT is rarely first, DHT tuning is not where start-up time is lost.

### 5.1 Screened and set aside

| Work | Status | Why set aside |
|---|---|---|
| Wicht, Tong, Zhou, Yin, Yaish, "Persistent BitTorrent Trackers", IEEE EuroS&P 2026, DOI 10.1109/EuroSP68448.2026.00035, arXiv:2511.17260 | Peer-reviewed, abstract only | A tracker and protocol redesign for private trackers, not a client choice |
| Li, Dogani, Wang, Liang, Laoutaris, "Privacy-Preserving Chunk Scheduling in a BitTorrent Implementation of Federated Learning", IEEE ICDCS 2026, arXiv:2605.10499 (Crossref lists DOI 10.1109/2575-8411.2026.00075, an unusual form; verify before citing) | Peer-reviewed, abstract only | Federated-learning rounds; not a file-sharing or streaming result |
| Abdollah, Partridge, Shannigrahi, "MDTP: An Adaptive Multi-Source Data Transfer Protocol", ICCCN 2025, DOI 10.1109/ICCCN65249.2025.11133911, arXiv:2505.09597 | Peer-reviewed, abstract only | Adaptive chunk sizes across replicated HTTP servers, not peers; conditions not in the abstract |
| Seidenberger, Pursell, Maiti, "MagnetDB", arXiv:2501.09275, 2025-01-16 | Preprint, abstract only | A dataset of torrents discovered through the DHT; no client implication beyond F15 |
| Carl, Weis, "BitTorrent-based Gossip Learning", IoT 2024, DOI 10.1145/3703790.3703813 | Peer-reviewed, abstract only | 30 simulated peers; a machine-learning use case |
| Mazri, Mehdi, "Unraveling Decentralized Data Storage: A Comparative Analysis of IPFS and BitTorrent Networks", ICEEAC 2024, DOI 10.1109/ICEEAC61226.2024.10576564 | Peer-reviewed, abstract only | An overview without measurements |
| Khan, Moharrami, Subramanian, "Rarest-First with Probabilistic-Mode-Suppression", arXiv:2211.00213 (2022) | Preprint, not opened | Outside the date window; analytical; a picker change inside the engine |
| Three index hits not read and not relied on: DOI 10.7717/peerj-cs.2701 (PeerJ Computer Science 2025); "Peer-To-Peer File Sharing System Using Bittorrent Protocol" (IJRASET 2025); "An Enhanced Steganography-Based Botnet Communication Method in BitTorrent" (Electronics 2025) | Titles only | Listed so the search is auditable; no claim is made about their content |

### 5.2 Topics where nothing credible was found (2024 to 2026)

- Peer selection and choking in a testbed or real swarm.
- Rarest-first against sequential against hybrid windows for streaming over BitTorrent.
- Deadline-aware piece requests in BitTorrent.
- Time-to-first-frame and rebuffering in BitTorrent streaming.
- Peer churn in BitTorrent (IPFS work only).
- uTP itself (the LEDBAT++ work is TCP only).
- Disk I/O (mmap against positional writes, write coalescing): no academic work, only F2.
- Concurrent hashing and SHA-1 or SHA-256 hardware acceleration.
- Mainline DHT performance, peer-reviewed.
- Energy-aware or battery-aware P2P activity: the search found only 2008 to 2014 studies. No evidence-based guidance exists.

### 5.3 Baseline the report says a client should follow

All **[R]**; the report verified the metadata of the older papers today and relied on search summaries for their findings, except where it says a page was read.

- Piece selection and choking: rarest-first, strict priority within a started piece, random first piece, endgame mode, and a small fixed number of unchoked peers with one optimistic unchoke. Cohen, "Incentives Build Robustness in BitTorrent", 2003, https://www.bittorrent.org/bittorrentecon.pdf (read by the agent). Real-swarm confirmation: Legout, Urvoy-Keller, Michiardi, ACM IMC 2006, DOI 10.1145/1177080.1177106 .
- Streaming: strict in-order download harms the swarm and the downloader; a window or a probabilistic mix does better. Vlavianos, Iliofotou, Faloutsos, "BiToS", 2006, DOI 10.1109/INFOCOM.2006.43 ; Carlsson, Eager, Networking 2007, DOI 10.1007/978-3-540-72606-7_49 ; Parvez, Williamson, Mahanti, Carlsson, SIGMETRICS 2008, DOI 10.1145/1375457.1375492 . These are models, simulations and small testbeds.
- Reference implementation of deadline picking: https://www.libtorrent.org/streaming.html .
- Transport: LEDBAT, RFC 6817, https://www.rfc-editor.org/rfc/rfc6817.html ; uTP, BEP 29, https://www.bittorrent.org/beps/bep_0029.html .
- DHT: BEP 5; BEP 42 (Draft), https://www.bittorrent.org/beps/bep_0042.html .
- Monitoring has been cheap since 2010: Le Blond et al., USENIX LEET 2010, https://www.usenix.org/conference/leet-10/spying-world-your-laptop-identifying-and-profiling-content-providers-and-big .
- A client must not be usable as a traffic reflector: Adamsky et al., USENIX WOOT 2015, https://www.usenix.org/conference/woot15/workshop-program/presentation/p2p-file-sharing-hell-exploiting-bittorrent .

---

## 6. Algorithm choices that follow

The rule for M2: Rustloader uses the engine's algorithms as shipped and writes none of its own. The evidence class of each choice is given.

### 6.1 Piece selection

- **Choice:** the engine's own picker. No custom scheduler.
- **What the engine does [R]:** sequential download is the default and only option (README). Per file the order is first piece, last piece, then the rest in order. No rarest-first. No per-file priority. Source: https://raw.githubusercontent.com/ikatson/rqbit/v9.1.0/README.md ; `crates/librqbit/src/file_info.rs` at that tag.
- **Evidence for the choice:** no 2024 to 2026 work justifies a new picker (section 5.2) **[R]**. Writing one means changing the engine.
- **Tension, stated plainly:** the baseline literature (section 5.3) advises against strict in-order download for the health of the swarm, and recommends rarest-first outside an urgent window. librqbit does not do that. Rustloader accepts the engine's behaviour for M2. The cost on real swarms has not been measured by anyone cited here **[U]**.
- **Not covered by any report [U]:** whether librqbit has an endgame mode; how its choker picks peers to upload to.

### 6.2 Streaming

- **Choice:** the engine's stream window, through `FileStream`.
- **What the engine does [R]:** each open stream queues pieces from its cursor up to a 32 MiB lookahead; streams are interleaved; these pieces are taken ahead of the normal queue. A read waits until the piece at the cursor is verified. A file can be streamed even if it is not selected. Source: `crates/librqbit/src/torrent_state/streaming.rs` and `piece_tracker.rs` at tag v9.1.0.
- **Verified [V]:** prototype step D read the first 256 KiB and then 256 KiB near the end of a file with 3% and 9% of the torrent present; both ranges equalled the source.
- **What it is not [R]:** a deadline picker. It does not choose the peer with the shortest queue for an urgent piece and sends no redundant requests, as libtorrent's streaming document describes (https://www.libtorrent.org/streaming.html).
- **Open [U]:** stall count and time on a swarm with slow peers; behaviour when AVPlayer asks for the tail of a file whose index is at the end (section 7).

### 6.3 Disk I/O

- **Choice:** the engine's default filesystem storage. Not the mmap example storage.
- **Evidence [R]:** the storage trait is positional and synchronous (`pread_exact`, `pwrite_all`, `pwrite_all_vectored`), run through `tokio::task::block_in_place` (https://docs.rs/librqbit/9.1.0/librqbit/ ; `crates/librqbit/src/storage/mod.rs`). F2 supports positional I/O as the default, without measurements.
- **Verified [V]:** the storage creates and keeps open one file per non-padding file of the torrent, deselected files included (`src/storage/filesystem/fs.rs`, `init`). A Mac GUI process starts with a soft limit of 256 open files. So Rustloader raises the limit and caps files per torrent and across active torrents (to be implemented).

### 6.4 Hashing

- **Choice:** the engine's SHA-1, built with the `rust-tls` feature, which uses aws-lc-rs **[R]** (`crates/sha1w/Cargo.toml` at tag v9.1.0).
- **Measured, *local*:** this Mac hashes SHA-1 at about 699 MB/s on one thread (`openssl speed -seconds 1 -evp sha1`, OpenSSL 3.6.1, 16 KiB blocks; the CPU has no SHA extensions). That bounds how fast a full re-check can be here. It is a one-second run, a rough figure and not a benchmark. Apple Silicon was not measured.
- **Verified [V]:** there is no recheck call. Re-adding a torrent over existing data with `overwrite = true` runs the full hash check (prototype step E found exactly the 16 damaged pieces).
- **Open [U]:** how librqbit schedules hashing across threads. Fast resume is off by default and has two open bug reports upstream (#349, #715) **[R]**; whether Rustloader turns it on is not decided.

### 6.5 uTP and LEDBAT

- **Choice:** uTP stays off. TCP-only listening, the upstream default **[V]**.
- **Evidence:** the upstream comment says the default changes once uTP is stable **[V]**. Outgoing connections try TCP first and use uTP only if a uTP socket exists **[R]** (`crates/librqbit/src/stream_connect.rs`). RUSTSEC-2026-0293 reaches the tree only through `librqbit-utp` **[V]**. Nothing in the literature justifies touching the transport (F3, F4) **[R]**.
- **Consequence:** no hole punching (BEP 55 needs uTP, and the engine lacks it anyway). Peers that accept only uTP are unreachable. Rustloader offers explicit rate limits and does not describe any transport as protecting other traffic.

### 6.6 DHT

- **Choice:** the engine's DHT with its defaults. Rustloader changes nothing in it.
- **Evidence [R]:** supported, on by default with persistence (https://docs.rs/librqbit/9.1.0/librqbit/struct.SessionOptions.html). Skipped for private torrents. F11 to F13: never rely on the DHT alone, so trackers and PEX stay on.
- **Not tested:** the prototype ran with DHT off. **Open [U]:** BEP 42 handling in librqbit; where the DHT persistence file is written and whether that fits Rustloader's data-directory rules (invariant I-12).

### 6.7 Privacy statements

What the UI may and may not say follows from evidence, not from features.

| Statement | Basis | Class |
|---|---|---|
| Your IP address is visible to peers, trackers and the DHT while a torrent is active. | F9, F15, F16 and the 2010 baseline | **[R]** |
| Rustloader makes no anonymity claim. | Same | **[R]** |
| Rustloader makes no proxy claim. | librqbit's SOCKS support covers TCP peers and HTTP trackers; whether DHT, UDP trackers and uTP go through it is unverified | **[R]**, **[U]** |
| Rustloader makes no encryption claim. | No protocol encryption (MSE/PE) was found in the files read; absence across the whole tree is unverified | **[R]**, **[U]** |
| Private torrents do not use DHT, PEX or local discovery. | Read in `session.rs` by the research agent; not tested here | **[R]** |
| Rustloader uploads while a torrent is active, and says for how long. | The seeding policy is Rustloader's to implement | Planned |

---

## 7. macOS playback findings

Source: `macos-playback.md`. Nothing was compiled by that agent; code shapes are a reading of published signatures. Apple's text is paraphrased. Tags in this section: **[R]** read in a primary source; *local* measured on this Mac (macOS 13.7.8, Intel); **[U]** unverified.

### 7.1 Formats AVPlayer can and cannot play

- `AVFileType` lists QuickTime, MPEG-4 and 3GPP types. It has no Matroska and no WebM entry **[R]** (https://developer.apple.com/documentation/avfoundation/avfiletype).
- An Apple Media Engineer answered in June 2026 that there is no supported way to play WebM with AVPlayer **[R]** (https://developer.apple.com/forums/thread/832486). MKV is not mentioned in that thread.
- *Local:* `AVURLAsset.audiovisualMIMETypes()` returns 61 types on this Mac. `video/webm` and `video/x-matroska` are absent, and `isPlayableExtendedMIMEType` is false for both.

So MKV and WebM are offered to an external player; Rustloader does no transcoding (decided).

*Local* capability query on this Mac (one Intel machine, macOS 13; a capability query, not a decode test):

| Extended MIME type | Result |
|---|---|
| `video/mp4` with H.264 + AAC | true |
| `video/mp4` with HEVC tagged `hvc1` | true |
| `video/mp4` with HEVC tagged `hev1` | false |
| `video/mp4` with MPEG-4 Part 2 | true |
| `video/mp4` with AC-3 or E-AC-3 | true |
| `video/mp4` with FLAC | true |
| `video/mp4` with Opus | false |
| `video/mp4` with AV1 | false |
| `video/mp4` with VP9 | false |
| `video/quicktime`, `video/avi`, `video/mp2t`, `audio/mpeg`, `audio/flac` | true |
| `video/webm`, `video/x-matroska`, `video/x-msvideo`, `video/x-flv`, `audio/ogg` | false |

AV1 depends on hardware: Apple announced AV1 decoding with the M3 family (https://www.apple.com/newsroom/2023/10/apple-unveils-m3-m3-pro-and-m3-max-the-most-advanced-chips-for-a-personal-computer/) and Safari 17.0 added AV1 only on devices with hardware decoding (https://webkit.org/blog/14445/webkit-features-in-safari-17-0/) **[R]**.

Testing before offering Play **[R]**: `AVURLAsset.isPlayableExtendedMIMEType` and `audiovisualMIMETypes()` need no I/O and rule out MKV and WebM. Only `isPlayable`, or a failed player item, tells the truth about the codecs inside an MP4 or MOV, and reading `isPlayable` synchronously on a network asset blocks the caller (https://developer.apple.com/documentation/avfoundation/avasset/isplayable).

### 7.2 What the loopback HTTP server must do

- Byte-range support is required **[R]**. Apple's media server guidance says so, and AVFoundation has a named error for a server without it (https://developer.apple.com/documentation/avfoundation/averror-swift.struct/code/serverincorrectlyconfigured).
- Format detection uses the URL path extension or the MIME type **[R]**. So the stream URL carries the real file extension and the server sends the right `Content-Type`.
- Observed by others, not Apple statements **[R]**: the first request is a two-byte probe and must be answered 206 (https://bugs.webkit.org/show_bug.cgi?id=284443 ; https://ffmpeg.org/pipermail/ffmpeg-user/2021-January/051348.html); later requests are often open-ended, jump around and repeat (https://developer.apple.com/forums/thread/125943 ; https://developer.apple.com/forums/thread/770949).
- Design consequence: answer every Range request with 206, a `Content-Range` with the total, an exact `Content-Length` and `Accept-Ranges: bytes`. Expect several connections at once and clients that disconnect mid-body.
- A file whose `moov` index is at the end cannot become ready until its last pieces are present **[R]** (https://developer.apple.com/documentation/quicktime-file-format/movie_atom ; https://ffmpeg.org/ffmpeg-formats.html). The engine fetches each file's first and last piece first **[R]**, which helps.

### 7.3 App Transport Security and loopback

- ATS applies to URL Loading System connections, including AVFoundation media loads, whether or not the app is sandboxed **[R]** (https://developer.apple.com/documentation/bundleresources/information-property-list/nsapptransportsecurity).
- macOS 10.12 through 13: connections to IP addresses are allowed by default; no key is needed **[R]**. This Mac runs 13.7.8.
- macOS 14 and later: the same page says connections to IP addresses are no longer allowed by default and names `NSAllowsLocalNetworking` and `NSExceptionDomains` as the remedy **[R]** (https://developer.apple.com/documentation/bundleresources/information-property-list/nsapptransportsecurity/nsallowslocalnetworking). The page also carries a note that newer systems do not block local loads by default. The report says the two statements do not obviously agree for IP literals.
- The app's Info.plist templates have no `NSAppTransportSecurity` key today (read from the tree by the research agent). The report's answer is to add `NSAllowsLocalNetworking`.
- **[U]:** whether loopback is exempt on macOS 14+; whether `localhost` behaves differently from `127.0.0.1`; whether an `NSExceptionDomains` entry is also needed; how ATS treats an unbundled `cargo run` binary. This Mac cannot test any of it.

### 7.4 Window handle and a separate player window

- iced 0.12 has `window::run_with_handle`, added in 0.12.0. On macOS it yields the AppKit `NSView` pointer, and its callback runs on the main thread **[R]** (https://raw.githubusercontent.com/iced-rs/iced/0.12.1/CHANGELOG.md ; https://docs.rs/iced_runtime/0.12.1/iced_runtime/window/fn.run_with_handle.html ; https://docs.rs/raw-window-handle/0.6.2/raw_window_handle/struct.AppKitWindowHandle.html). Its signature changes in 0.13 and it is replaced in 0.14.
- `NSWindow`, `NSPanel`, `AVPlayerView`, `AVPlayer` and `AVPlayerItem` are main-thread-only in the bindings **[R]**.
- winit 0.29 owns the `NSApplication` subclass. Its default menu has no Close item, so Command-W does not close an extra window unless the app handles it **[R]** (https://raw.githubusercontent.com/rust-windowing/winit/v0.29.15/src/platform_impl/macos/menu.rs).
- `NSPanel` does not release itself when closed by default; `NSWindow` does and must be told not to **[R]** (https://developer.apple.com/documentation/appkit/nswindow/isreleasedwhenclosed).
- Inferred by the report, not documented **[U]**: that a second window coexists cleanly with winit 0.29's run loop, and that this loop drains the main dispatch queue.
- Embedding the player view inside iced's own view over the wgpu layer is **[U]**. A separate window avoids the question (decided).

### 7.5 Crates

All **[R]** from the crates.io API and docs.rs.

| Crate | Newest | Licence | Note |
|---|---|---|---|
| objc2 | 0.6.5, 2026-10-05 | MIT | 0.6.4 is already in `Cargo.lock` |
| objc2-foundation | 0.3.2, 2025-10-04 | MIT | already in `Cargo.lock`; KVO registration |
| objc2-app-kit | 0.3.2, 2025-10-04 | Zlib OR Apache-2.0 OR MIT | already in `Cargo.lock`; `NSWindow`, `NSPanel`, `NSView` |
| objc2-av-foundation | 0.3.2, 2025-10-04 | Zlib OR Apache-2.0 OR MIT | new; `AVPlayer`, `AVPlayerItem`, `AVURLAsset` |
| objc2-av-kit | 0.3.2, 2025-10-04 | Zlib OR Apache-2.0 OR MIT | new; `AVPlayerView` |
| dispatch2 | 0.3.1, 2026-02-26 | Zlib OR Apache-2.0 OR MIT | already in `Cargo.lock`; main-queue dispatch |

Sources: https://crates.io/api/v1/crates/objc2 (and the same path for each crate) ; https://docs.rs/objc2-av-kit/0.3.2/objc2_av_kit/struct.AVPlayerView.html ; https://docs.rs/objc2-av-foundation/0.3.2/objc2_av_foundation/struct.AVPlayer.html .

The report gives a feature list for `Cargo.toml` and marks it NOT COMPILED. Default features of these crates enable nearly every class, so `default-features = false` matters for build time. Not chosen: `iced_video_player` (needs GStreamer; only its 0.3.0 matches iced 0.12), the `avplayer` crate (a Swift bridge that needs a macOS 12.0 target while the app targets 11.0), bundled libmpv (GPL by default).

### 7.6 Stalls and held responses

- `automaticallyWaitsToMinimizeStalling` defaults to true; the player then waits and resumes by itself when the risk of stalling is low **[R]** (https://developer.apple.com/documentation/avfoundation/avplayer/automaticallywaitstominimizestalling).
- The stalled notification's page says file-based playback does not continue after it **[R]** (https://developer.apple.com/documentation/avfoundation/avplayeritem/playbackstallednotification). The report reads this as conflicting with the automatic-resume text. Which holds for a progressive HTTP file is **[U]**.
- Time to first frame can be taken from `AVPlayerView.isReadyForDisplay`; rebuffering from transitions of `timeControlStatus` **[R]**.
- **[U], and the central thing to prototype:** how long AVPlayer waits on a response that is open but sends no bytes, and what it does when the wait ends.

### 7.7 External players for MKV and WebM

| Player | Known | Class |
|---|---|---|
| QuickTime Player | Same AVFoundation limits. Opening an HTTP URL with it was not executed | **[U]** |
| VLC | 3.0.24 on this Mac registers the `http` and `https` schemes; plays MKV and WebM; the user must have it | *local*, **[R]** |
| IINA | v1.5.2 (2026-11-29), GPL-3.0; handles an `iina://open?url=` scheme; the user must have it | **[R]** (https://raw.githubusercontent.com/iina/iina/develop/iina/AppDelegate.swift) |
| mpv | v0.42.0 (2026-11-05); accepts a URL argument; must be on a known path | **[R]** (https://raw.githubusercontent.com/mpv-player/mpv/master/DOCS/man/mpv.rst) |

Launching a player the user installed places no licence obligation on Rustloader's binary. It also gives up in-app measurement of start-up time and rebuffering.

### 7.8 UNVERIFIED list for playback

1. That the crate feature list compiles.
2. AVPlayer's timeout and recovery on a held response, at start, mid-playback and for the tail request of a `moov`-at-end file; automatic resume after a stall for a progressive file.
3. The real request pattern against our own server on current macOS: the two-byte probe, open-ended ranges, parallel and cancelled connections, `HEAD`, whether `Accept-Ranges` matters.
4. ATS on macOS 14 and later for `http://127.0.0.1:<port>` and `http://localhost:<port>`, with and without the key, and from an unbundled binary.
5. A second `NSPanel` under winit 0.29 and iced 0.12: focus and keys, full screen, closing while playing, quitting with the window open, teardown order.
6. Main-queue dispatch from a Tokio thread while winit's loop runs.
7. Codec truth on real files: `hev1` HEVC, 10-bit HEVC, AV1 on M3 and later, VP9 in MP4, Opus on macOS 14+, AVI with common codecs.
8. `isPlayable` on a partially available file.
9. The external-player hand-off.
10. Whether `accessLog()` is populated for non-HLS playback; MKV through third-party MediaExtension readers on macOS 15+; fragmented MP4; a future breaking objc2 release.

---

## 8. Legitimate search sources

Source: `search-sources.md` **[R]**. All requests were made today with a generic client name. No torrent was downloaded with a BitTorrent client and no video was played by that agent. Terms are paraphrased.

Rule (decided): search covers only legitimate, documented sources. No general indexers.

### 8.1 Sources

| Source | Endpoint | Documented? | Licence filter | Notes |
|---|---|---|---|---|
| Internet Archive | `https://archive.org/advancedsearch.php` (JSON); `https://archive.org/metadata/{id}`; torrent at `https://archive.org/download/{id}/{id}_archive.torrent` | Yes: https://archive.org/help/aboutsearch.htm . The developer portal returned HTTP 502 all session; two of its pages were read from Wayback snapshots (2025-10-29, 2025-11-09) | Required. Add `format:"Archive BitTorrent"` and a rights filter such as `licenseurl:(*creativecommons* OR *publicdomain*)`; show `licenseurl`; drop access-restricted items | Not everything on the Archive is authorised. `licenseurl` is declared by the uploader and can be wrong. Torrents are rebuilt when an item changes, so an info-hash goes stale. The two small items checked had no peers and are webseed-only. No rate limit is published **[U]**. The current Terms of Use text was not readable **[U]** |
| Academic Torrents | `https://academictorrents.com/database.xml` (full dump, searched locally); torrent at `https://academictorrents.com/download/{infohash}.torrent` | Yes: https://academictorrents.com/docs/api.html ; https://academictorrents.com/docs/searching.html | Per-entry licence is a line in the entry's BibTeX and is often empty. Conservative option: index the Dataset and Course categories only | The Paper category can include publisher-copyrighted papers. No formal API terms were found **[U]**. Fetch the dump at most daily |
| Kiwix library | `https://library.kiwix.org/catalog/v2/entries?q=...` (OPDS) | Yes: https://kiwix-tools.readthedocs.io/en/latest/kiwix-serve.html . The rule that turns the `.meta4` link into a `.torrent` link is observed, not documented | Licence varies per file and is not in the feed **[U]** | Do not use the `.magnet` link: its hash did not match the `.torrent` file |
| Arch Linux | `https://archlinux.org/releng/releases/json/`; RSS at `https://archlinux.org/feeds/releases/` | The RSS feed is linked from the releases page. No page documenting the JSON endpoint was found **[U]** | None needed: the project's own releases | The torrent is trackerless and relies on DHT and webseeds |
| Fedora | `https://torrent.fedoraproject.org/torrents.json` | No documentation found; the agent guessed the URL **[U]** | None needed | No webseeds |
| Ubuntu | `https://releases.ubuntu.com/streams/v1/index.json`, then the ISO path plus `.torrent` | The stream is published; the `.torrent` suffix rule is observed, not documented **[U]** | None needed | No webseeds. Torrent existence must be probed |
| Debian | `https://cdimage.debian.org/debian-cd/current/{arch}/bt-cd/SHA256SUMS` | A published plain-text file; no API | None needed | Webseeded. Names change with each point release |
| Kali | `https://cdimage.kali.org/current/` | HTML index only | None needed | Needs HTML parsing |
| OpenStreetMap planet | `https://planet.openstreetmap.org/pbf/planet-pbf-rss.xml` | Feeds are listed on the site | ODbL 1.0, stated in the feed | Files are 8 to 168 GB; of little use to ordinary users |
| WebTorrent free torrents | `https://webtorrent.io/free-torrents` (five items) | A fixed page, not an API | Public-domain and Creative Commons, per the page | A fixed test list, not a search source |
| Wikimedia dump torrents | MediaWiki API on `Data_dump_torrents` | The API is documented; the torrents are volunteer-made and unofficial | n/a | No dedicated adapter. Recent dumps surface through Academic Torrents. Do not follow links to third-party torrent caches |
| DistroWatch | `https://distrowatch.com/news/torrents.xml` | A third-party aggregator; terms not checked **[U]** | n/a | Not the projects' own listing |
| Blender, Common Crawl | none | n/a | n/a | No torrents published there |

Which of these become M2 adapters is not decided. The undocumented endpoints (Arch JSON, Fedora JSON, the Ubuntu and Kiwix suffix rules) do not meet the "documented" half of the rule until their documentation is found.

### 8.2 Excluded categories

| Category | Why excluded |
|---|---|
| Library Genesis, Sci-Hub, Z-Library, Anna's Archive | Distribute copyrighted books and papers without the rightsholders' authorisation |
| General public indexers and their mirrors, DHT crawlers and search engines, indexer aggregators | Index user-submitted torrents with no rights filtering; no authorised API |
| Torrent cache sites | Anonymous info-hash to `.torrent` caches with no provenance |
| "Public domain movie" sites | Site assertions without per-title evidence; not fetched today **[U]** |
| Internet Archive items without a declared licence | Uploads of unknown status; excluded by the query filter |
| Academic Torrents Paper category (optional) | May contain publisher-copyrighted articles |
| etree.org, Legit Torrents, Vodo, Jamendo torrents | Not investigated today **[U]**; not added without a fresh check |

### 8.3 Test items

The agent checked each MP4 by an HTTP range request for its first 256 KiB: H.264 video and AAC audio sample entries present, index at the start. Playback in AVPlayer was not tested.

| Item | Licence | Torrent | Playable file | Peers at one tracker scrape today |
|---|---|---|---|---|
| A. `DogCart1947` (Prelinger Archives) | `licenseurl` http://creativecommons.org/licenses/publicdomain/ | https://archive.org/download/DogCart1947/DogCart1947_archive.torrent ; btih `2b8313fa29c1592fc36648d33623bd7c0e4935a2`; 12 files, 14,671,261 bytes | `DogCart1947.mp4`, 2,506,681 bytes, 643×480, 23.7 s, silent | 0. Webseed-only |
| B. `Countdow1960` (Prelinger Archives) | `licenseurl` http://creativecommons.org/licenses/publicdomain/ | https://archive.org/download/Countdow1960/Countdow1960_archive.torrent ; btih `515cf2181247dbc65276560aa376071bab54d41f`; 18 files, 7,360,294 bytes, two of zero length | `Countdow1960.mp4`, 1,471,490 bytes, 643×480, 14.2 s, with sound | 0. Webseed-only |
| C. `BigBuckBunny_124` (Blender Foundation) | CC BY 3.0, verified in three places by the agent: the item's `licenseurl`, its `License.txt`, and https://peach.blender.org/about/ | https://archive.org/download/BigBuckBunny_124/BigBuckBunny_124_archive.torrent ; btih `b63eaa9720ee797667ef58ea35ef7d81ab5d1c16`; 12 files, 441,396,871 bytes | `Content/big_buck_bunny_720p_surround.mp4`, 61,878,609 bytes, 640×360, 596.5 s | 22 complete, 13 incomplete, plus webseeds |

Consequences for M2, stated because they are easy to miss:

- **Items A and B cannot be downloaded by the engine alone.** They had no peers, and librqbit has no webseed support **[V]**. They become usable only when Rustloader's planned webseed path exists, and then they exercise only that path.
- A magnet link for a zero-peer item will stall: a magnet needs a peer to supply the metadata, and a webseed cannot. The `.torrent` URL is the primary handle. The magnet form in the report is the agent's own construction and was not tried in a client **[U]**.
- Item C needs single-file selection (the whole torrent is 441 MB) and is the candidate for a manual test against a real swarm. That test has not been run. Its torrent was regenerated on 2026-10-10, so its info-hash must be refreshed before it is pinned in a test.
- Seed counts are one scrape of one tracker at about 17:00 UTC.

---

## 9. Open questions and unverified items

Gathered from every section. Each is **[U]** until a test or a primary source settles it.

**Engine (librqbit 9.1.0)**

1. Behaviour against a public swarm, on Apple Silicon, and in a release build. None was tested.
2. Whether it has an endgame mode, and how its choker works.
3. Its BEP 42 handling; its PEX caps.
4. What it does with `ws`, `xs` and `x.pe` in a magnet link handed to it whole.
5. Whether its SOCKS proxy covers DHT, UDP trackers and uTP.
6. Absence of MSE/PE and NAT-PMP across the whole tree (only key files and the README were read).
7. Whether the `expect("TODO")` in `Session::delete` is reachable.
8. Whether outgoing connections can be bound to an interface.
9. How hashing is scheduled across threads.
10. Handling of the BEP 47 executable attribute.
11. Where the DHT persistence file is written by default.
12. The full transitive licence closure (76 direct and near-direct crates were checked; no GPL, LGPL or MPL among them).
13. Closed: the four **[V\*]** rows of section 2 (BEP 6, 40, 48, 55) were run again by the main session on 2026-12-04, with the same result.

**Rustloader design, not yet decided**

14. Local Service Discovery on or off by default.
15. UPnP on or off by default; a fixed or a random listen port.
16. Fast resume and session persistence on or off, given the two open upstream bug reports.
17. The metadata wait bound in the add flow; whether to ask before adding a magnet opened by another app.
18. The seeding policy shown at first use, and its default.
19. Host and Origin validation on the stream server.
20. What happens to a deselected file that the engine created at full length, when the task's files are organised (invariant I-13).
21. Two names that differ only by Unicode normalisation. Rustloader's check compares names ignoring letter case, not normalisation. With `overwrite = false` the engine's `create_new` makes such an add fail **[V]**. With `overwrite = true`, which resume and re-check need, existing files are opened without truncation **[V]**, so the two names would share one file. This is an inference from those two facts and has not been tested.
22. Which search sources become adapters, and whether undocumented endpoints are acceptable.
23. Fuzzing of Rustloader's own magnet and metadata checks.
24. The quarantine mark on files completed from a torrent (invariant I-15).

**Webseeds**

25. The planned webseed path: fetch by HTTP, verify by piece hash. Not implemented. Its SSRF rules (section 4, row 5) are part of it.
26. Internet Archive magnet links for zero-peer items.

**Other clients**

27. Transmission pure-v2 download (the reports disagree).
28. Which libtorrent branch the quoted defaults describe (the reports disagree).
29. Folx, Free Download Manager and Motrix cells marked **[U]** in section 3.
30. The Deluge CVE identifiers CVE-2025-46561 to CVE-2025-46564: listed by GitHub Security Lab, not returned by the MITRE API today. All other CVE identifiers in section 4 are as the report gives them and were not re-verified by the main session.

**Literature**

31. Full texts not seen: F6, F7, F8, F10, F11, F14, F15, F16, F17, F18 and every set-aside item. F5: introduction only. F12: preprint only.
32. No measurement exists, in the literature found or here, of stalls or start-up time for streaming over BitTorrent with a sequential picker.

**macOS playback**

33. Everything in section 7.8.

**Search sources**

34. Internet Archive rate limits and current Terms of Use; the documentation of the Arch and Fedora JSON endpoints and of the Ubuntu and Kiwix suffix rules; Kiwix per-file licences.
35. End to end: no torrent from any of these sources has been downloaded by Rustloader, and no file has been played in AVPlayer.
