# Torrent engine decision (M2)

**Date:** 2026-12-04. **Status:** accepted for M2. **Companion:** [`STATE_OF_THE_ART.md`](STATE_OF_THE_ART.md). **Revised** the same day, after the engine wrapper and the queue integration were built and tested: sections 3.4, 5 and 9.

## 1. Decision

Rustloader's BitTorrent engine is librqbit 9.1.0, linked in-process with `default-features = false, features = ["rust-tls"]`. It is Apache-2.0, written in Rust on Tokio like Rustloader, and a prototype on a loopback swarm passed today. Its known gaps (no BitTorrent v2 download, no webseeds, no per-file priorities, no recheck call, and a pause that cannot be relied on: section 3.4) are handled in Rustloader or stated to the user, and nothing the engine has not been shown to do is claimed.

This confirms the recommendation of the earlier audit (`docs/audit/2026-11/TORRENT_ENGINE_AUDIT.md`, 2026-11-28), now with a prototype and a reading of the 9.1.0 source behind it.

**How to read this document.** It uses the same tags as the companion:

| Tag | Meaning |
|---|---|
| **[V]** | Verified in source or by a run in this session: the prototype output, the librqbit 9.1.0 source the main session read, the dependency and audit figures, files in this repository. |
| **[V\*]** | In the companion document: a source search run while it was drafted. The four this document relies on (BEP 6, 40, 48, 55) were run again by the main session on 2026-12-04 with the same result, and are **[V]** here. |
| **[R]** | From the research reports written today. Documentation level. Not re-verified. URLs were retrieved on 2026-12-04. |
| **[U]** | Unverified or open. |

**What was not done.** Nothing was tested on Apple Silicon, on macOS 14 or later, or against a public swarm. No other engine was compiled or run. This document makes no performance claim. REA was not run: open-source engines and clients were studied from their published source and documentation, proprietary products only from public documentation, and no proprietary code or assets were examined or copied.

---

## 2. Candidates and scores

The numbers are a judgement, not a measurement. 5 is best for Rustloader, 1 is worst. Where nothing was read or measured the cell says "no evidence". The reasons behind each cell are in section 4.

Candidates:

- **A.** librqbit 9.1.0, in-process.
- **B.** libtorrent-rasterbar 2.1.3, through a Rust binding Rustloader would have to write.
- **C.** A GPL daemon as a separate bundled process (Transmission 4.1.4 is the strongest; aria2 1.37.0; qbittorrent-nox).
- **D.** Another Rust engine (fx-torrent 0.10.5, bittorrent-rs 0.3.0, mtorrent 0.10.1).
- **E.** A new stack written for Rustloader.

| Criterion | A. librqbit | B. libtorrent | C. GPL daemon | D. Other Rust engines | E. New stack |
|---|---|---|---|---|---|
| Correctness | 3. The loopback prototype passed five steps. v1 only. No public-swarm evidence | 4. Documentation only: the most complete feature set. Nothing run here | 4. Documentation only (Transmission). Nothing run here | no evidence. Feature lists are the projects' own claims | 1. Nothing exists |
| Security | 3. Rust code; no published advisories; 9.1.0 fixed three remote crashes; its name validation has gaps that Rustloader covers | 3. Fuzzed, and audited in 2020; the 2.1.1 to 2.1.3 changelogs list many memory-safety fixes | 2. A local control API is the attack surface in several 2023 to 2026 advisories; aria2 has 2026 CVEs and no release since 2023 | no evidence | 1. A new parser surface for hostile input |
| API maturity | 3. Covers what M2 needs; the `FileStream` type cannot be named; five major versions between 2023-12 and 2026-08 | 2. Mature in C++; no maintained Rust binding with the calls needed | 4. A documented JSON-RPC (Transmission) | 2. Under a year on crates.io | not applicable |
| Maintenance | 3. 227 commits on `main` in the past year; one main maintainer; 14 months between stable lines | 5. Releases on 2026-11-23; last push 2026-12-04 | Transmission 5; aria2 1 | 2. Active; single authors; small download counts | 1. All ours |
| Performance evidence | no evidence. The prototype's loopback timings are not a performance measurement | no evidence | no evidence | no evidence | no evidence |
| macOS compatibility | 3. Ran on an Intel Mac with macOS 13.7.8; Apple Silicon and a universal build are untested | 2. A documented Homebrew recipe; a universal static build is undocumented and unproven | 3. Transmission ships a macOS app and a daemon; universal headless builds were not researched | no evidence beyond README claims | 5 |
| Streaming | 4. A seekable async reader, shown by prototype step D; a window, not deadlines | 4. Piece deadlines and `read_piece`; no reader object | 2. Sequential flags over RPC; no in-process stream | no evidence. Claims only | not applicable |
| Integration complexity | 4. In-process, Tokio, one module | 1. A C++ FFI layer Rustloader would own; alert polling on threads | 2. A second process, an RPC secret and port, crash recovery | 3 | 1 |
| Testability | 4. Two sessions in one process make a loopback swarm | no evidence | no evidence | no evidence | 3 |
| Licence | 4. Apache-2.0; no GPL in the 76 crates checked; the full closure is unverified | 4. BSD 3-clause; Boost and OpenSSL add notices | 2. GPL; a separate process only, with a source offer | 4. Permissive for the three named; irontide and superseedr are GPL | 5 |
| Binary size | no evidence. Not measured | no evidence | no evidence | no evidence | no evidence |
| Maintainability | 3. Pinned and wrapped in one module; a second reqwest; one C dependency | 1 | 2 | 2 | 1 |

---

## 3. The prototype

### 3.1 What was run

`examples/torrent_poc.rs` as it is in commit `22eb01e`, started with `cargo run --example torrent_poc` **[V]**. The file was removed afterwards: the loopback tests in `src/torrent/engine.rs` and `src/queue/manager.rs` cover the same steps and run with the test suite.

| Item | Value |
|---|---|
| Engine | librqbit 9.1.0 |
| Swarm | Loopback only. Seeder and downloader are two librqbit sessions on 127.0.0.1. TCP only. No tracker, no DHT, no public peer |
| Machine | Intel Mac, i7-7700HQ, macOS 13.7.8 |
| Build | Debug |
| Torrent | Three files, 28,381,675 bytes, 64 KiB pieces |

### 3.2 Output, verbatim

```
magnet: magnet:?xt=urn:btih:7ad79c6535bd0cb9eee6ce8d2da43d16f140ec5f
seeder ready: 100% on disk
A. metadata from the peer in 2.059796ms; nothing on disk: true
   file 0: "notes.txt" 70000 bytes
   file 1: "sub/extra.bin" 3145851 bytes
   file 2: "video.bin" 25165824 bytes
B. paused at 7868907 bytes; 1.5 s later 7868907 (state paused, paused true)
   video.bin: sha256 matches the source: true
   notes.txt: sha256 matches the source: true
   deselected sub/extra.bin on disk: exists true size Some(3145851); progress [70000, 65659, 25165824]
C. file added after the start: sha256 matches: true
   deleted from the session, files kept: true
D. first 256 KiB after 18.408461ms at 3% of the torrent; equal to the source: true
   256 KiB near the end after 206.72527ms at 9% of the torrent; equal: true
E. after the check of damaged data: 27333099 of 28381675 bytes valid (1048576 missing)
   repaired: sha256 matches the source: true
done
```

The timings are loopback figures on a throttled local swarm. They say nothing about real networks.

### 3.3 What each step proves, and what it does not

| Step | Proves **[V]** | Does not prove |
|---|---|---|
| A | Magnet metadata is fetched from a peer (BEP 9) with `list_only`. The three files are listed. Nothing is written to disk. | Metadata from peers found through a tracker or the DHT. Hostile or oversized metadata. |
| B | Two of three files download under a 6 MiB/s limit. Pause at about 30% holds: no byte arrived during 1.5 s. Resume completes. Both files' SHA-256 equal the source. The deselected file exists on disk at full length and holds only the 65,659 bytes of the pieces it shares with its neighbours. | Pause and resume across an app restart (session persistence and fast resume were not used). Behaviour with many peers or slow peers. |
| C | A file selected while the torrent is live (`update_only_files`) completes and matches. `Session::delete(id, false)` removes the torrent and keeps the files. | Selection during initialisation: it fails there by design. Deletion with files. |
| D | `FileStream` reads the first 256 KiB, then 256 KiB near the end of a file, with 3% and 9% of the torrent present (2 MiB/s limit). Both ranges equal the source. | Playback in AVPlayer. The HTTP Range server. Seeking under stalls or slow peers. |
| E | 1,000,000 bytes of a finished file were zeroed. Re-adding the torrent over the data found exactly the 16 damaged 64 KiB pieces (1,048,576 bytes) missing, fetched them again, and the file matched. | An on-demand recheck call: none exists. Recovery of a partial file after a crash. |

The prototype as a whole does not exercise: trackers, DHT, PEX, local discovery, uTP, UPnP, IPv6, a public peer, a hostile peer, a release build, Apple Silicon, or macOS 14 and later.

### 3.4 What later testing found: the engine's pause

Step B paused once, at one moment, and that held. A test that stops a download at many moments did not: it failed in three of six runs. Two faults in librqbit 9.1.0 were found by reading its source and by a trace of a failing run **[V]**.

| Fault | Where **[V]** | Effect |
|---|---|---|
| A pause that lands as a piece completes strands that piece | `TorrentStateLive::pause` takes the piece tracker and requeues only the pieces in flight. A piece between "last block received" and "hash recorded" is in neither set | After the resume the torrent stays one piece short for good. The trace shows the torrent live at 6,645,195 of 6,661,579 bytes, the engine logging "no pieces to request", and the peer then timing out |
| A pause that lands as the check of existing data ends is lost | During the check, `ManagedTorrent::pause` only sets a flag. If the check still finishes, the torrent starts with the paused flag its first start was given, not the new one | The torrent goes live and downloads, although it was paused |

Rustloader's answer, implemented in `src/torrent/engine.rs`: **the engine's pause is never called.** A stop (Pause, Cancel, Remove, Quit) takes the torrent out of the session with `Session::delete(id, false)`, which is safe from every state. The data and the kept file list stay. The next start adds the torrent again over its data, and the engine hashes every piece before it downloads the rest.

- The start is safe to stop at any moment: a test stops it after fourteen different waits between 0 and 233 ms and then lets it finish (`a_stop_at_any_moment_of_a_start_holds`).
- The cost is one hash pass over the torrent's data at every resume. SHA-1 on this Mac measured about 699 MB/s, so about 1.5 s per GiB. It also gives "verify on resume" for free.
- The same rule covers a change of selection on a running torrent: the queue stops the torrent and starts it again with the new selection. The engine's `update_only_files` is not used: it refuses while the data is checked **[V]**, and its own source says a finished torrent needs a pause and an unpause around it **[V]** (`torrent_state/mod.rs`, the comment in `update_only_files`).

Neither fault was reported upstream in this session. Both were later found tracked there by others (open point 14).

---

## 4. Why librqbit, and why not the alternatives

### 4.1 Why librqbit

| Reason | Evidence |
|---|---|
| Licence: Apache-2.0, compatible with Rustloader's MIT (ADR 0001) | **[R]** https://raw.githubusercontent.com/ikatson/rqbit/v9.1.0/LICENSE ; https://crates.io/api/v1/crates/librqbit . No NOTICE file at the tag |
| Rust, in-process, on Tokio | **[R]** depends on `tokio ^1`; `Session::new` returns a future. https://crates.io/api/v1/crates/librqbit/9.1.0/dependencies . One transitive dependency, aws-lc-sys, is C (section 6) |
| The API covers what M2 needs: add from magnet or bytes, list without downloading, select files, change selection while running, pause, delete with or without files, a seekable stream, per-file statistics, rate limits | **[R]** https://docs.rs/librqbit/9.1.0/librqbit/ . The prototype used each of these **[V]**, except deletion with files and the upload limit |
| The prototype passed | **[V]** section 3 |
| Actively released | **[R]** 9.1.0 on 2026-10-29; 227 commits on `main` in the past year; last commit 2026-11-03. https://api.github.com/repos/ikatson/rqbit/releases |
| 9.1.0 carries fixes for three remote crashes | **[R]** https://api.github.com/repos/ikatson/rqbit/releases/tags/v9.1.0 |
| No published advisory against librqbit or its sub-crates | **[R]** https://api.github.com/repos/ikatson/rqbit/security-advisories ; https://rustsec.org/packages/librqbit.html |

Risks accepted with it **[R]**: one main maintainer; a 14-month gap between the 8.1.1 and 9.0.0 stable releases; 205 open issues and pull requests; no declared minimum Rust version (edition 2024 with let-chains needs 1.88 or later); option structs with public fields, so a major release can break callers. The answer to the last is the rule stated in `src/torrent/mod.rs`: librqbit is named only inside `src/torrent/`. A search of `src/` today finds it nowhere else **[V]**.

On the project's rules: invariant I-9 and ADR 0002 govern third-party programs started as subprocesses. librqbit is a library crate, linked like any other crate.

### 4.2 Why not libtorrent-rasterbar

It is the most complete engine: v2 and hybrid, webseeds (BEP 17 and 19), piece deadlines, file and piece priorities, forced recheck, ratio and seed-time limits, protocol encryption, UPnP with NAT-PMP and PCP **[R]** (https://libtorrent.org/features-ref.html ; https://libtorrent.org/reference-Torrent_Handle.html ; https://libtorrent.org/reference-Settings.html). It is BSD 3-clause and released on 2026-11-23 (https://api.github.com/repos/arvidn/libtorrent/releases).

It was rejected for these reasons:

- **No usable Rust binding [R].** `libtorrent-sys` 1.0.0 (2022-06-03) exposes nine functions and has had no commit since. `lt-rs` 0.1.4 as published exposes four methods on its torrent handle; the calls Rustloader needs exist only in its unreleased git head; it has one author and 595 downloads. The in-tree C binding has no deadline or priority call. libtorrent.org lists Python, Java, Go and Node bindings and no Rust. (https://crates.io/api/v1/crates/libtorrent-sys ; https://crates.io/api/v1/crates/lt-rs ; https://docs.rs/lt-rs/0.1.4/lt_rs/torrent_handle/struct.TorrentHandle.html ; https://raw.githubusercontent.com/arvidn/libtorrent/v2.1.3/bindings/c/include/libtorrent.h)
- **The build stack [R].** C++17, CMake 3.20 or Boost.Build, Boost, and OpenSSL. Without OpenSSL the build loses HTTPS trackers. (https://raw.githubusercontent.com/arvidn/libtorrent/v2.1.3/CMakeLists.txt ; https://libtorrent.org/building.html)
- **A universal Intel and Apple Silicon build of that stack is unproven [U].** No libtorrent document fetched describes it.
- **This machine cannot hold the toolchain.** It has under 2 GiB of free disk.
- **Memory-unsafe code inside the app process [R].** The 2.1.1 to 2.1.3 changelogs list use-after-free, out-of-bounds and overflow fixes (https://raw.githubusercontent.com/arvidn/libtorrent/v2.1.3/ChangeLog).
- **The API is alert polling on threads**, not async, so it needs an adapter as well as a binding.

### 4.3 Why not a GPL engine or daemon

Transmission, aria2, qBittorrent, irontide and superseedr are GPL **[R]** (https://raw.githubusercontent.com/transmission/transmission/HEAD/COPYING ; https://raw.githubusercontent.com/aria2/aria2/HEAD/src/main.cc ; https://raw.githubusercontent.com/qbittorrent/qBittorrent/HEAD/COPYING ; https://crates.io/api/v1/crates/irontide).

- **Linking** any of them into Rustloader's binary makes one combined program under the GPL. The FSF's FAQ says modules in the same executable are combined in one program (https://www.gnu.org/licenses/gpl-faq.html#MereAggregation) **[R]**. That contradicts ADR 0001.
- **A separate bundled daemon** is what the FAQ calls an aggregate, and ADR 0002 (Amendment 2) allows a GPL tool to be bundled as a separate program with its source offered. It was still rejected:
  - It adds a second process to supervise: lifecycle, crash recovery, orphan cleanup.
  - It adds a local control API. The security lessons argue against exactly that (companion document, section 4, row 7: CVE-2026-116748, CVE-2023-30801 and others, identifiers as the report gives them).
  - It gives no in-process stream. Playback would read a partly written file guided by sequential flags. Transmission's RPC has no piece-deadline call **[R]** (https://raw.githubusercontent.com/transmission/transmission/HEAD/docs/rpc-spec.md).
  - It adds another signed binary per architecture to the bundle.
- **aria2 in particular [R]:** its last release is 1.37.0 of 2023-11-15, and two 2026 CVEs against it have no release that fixes them (companion document, section 4, row 6).
- The reports disagree on whether Transmission downloads pure-v2 torrents (companion document, section 3.3), so v2 is not a settled advantage of that route.

### 4.4 Why not another Rust engine

All **[R]** from crates.io and each project's README; every feature is the project's own claim and none was tested.

| Engine | Latest | Licence | Why not |
|---|---|---|---|
| fx-torrent | 0.10.5, 2026-11-26; first release 2025-12-27 | Apache-2.0 | Under a year old; one author; 3,083 downloads. Lists webseeds and uTP, says v2 is work in progress, and does not list private torrents (BEP 27). https://raw.githubusercontent.com/yoep/fx-torrent/HEAD/README.md |
| bittorrent-rs | 0.3.0, 2026-10-27; first release 2026-06-22 | MIT OR Apache-2.0 | Claims v1, v2, hybrid, webseeds and 24 BEPs. Five months of releases; 98 downloads; not Tokio (futures plus blocking `ureq`); Windows-first packaging. https://raw.githubusercontent.com/clockworkengineer/BitTorrent/HEAD/README.md |
| mtorrent | 0.10.1, 2026-10-10 | Apache-2.0 | No v2, no Fast extension, no IPv6 DHT by its own checklist. Linux dev-container build; macOS support unverified. https://raw.githubusercontent.com/DanglingPointer/mtorrent/HEAD/README.md |
| irontide | 1.7.0, 2026-07-18 | GPL-3.0-or-later | GPL; cannot be linked. https://crates.io/api/v1/crates/irontide |
| superseedr | 1.0.17, 2026-11-06 | GPL-3.0-or-later | A terminal client, not a library; GPL |
| magpie-bt | 0.1.3, 2026-04-20 | Apache-2.0 OR MIT | Its README says milestone 0 is in progress |
| urtorrent | 0.14.3, 2026-10-11 | Apache-2.0 | Linux io_uring only |
| cratetorrent, synapse, rustorrent, bip-rs | last commits between 2018 and 2023 | various | Unmaintained; cratetorrent requires Linux; synapse is a daemon for Linux servers |
| gosh-dl, typebit, rbit | 2025 to 2026 | various | Not examined beyond metadata **[U]** |

The pattern: every permissively licensed, actively maintained alternative is under a year old on crates.io, has one author, few users, and a self-reported feature list.

### 4.5 Why not a new stack

Not justified. The protocol work is large, and the parsers of peer input are where clients crash (companion document, section 4, row 6, and section 5, F9). The literature review found no new algorithm that an existing engine lacks and a new one would supply (companion document, section 5).

---

## 5. Known gaps and Rustloader's answer

"Implemented" means the code and a test exist in this repository today. "Planned" means not yet built; it is not claimed until it is tested. "Policy" means a rule about what the UI says.

### 5.1 Gaps of the engine

| Gap | Evidence | Rustloader's answer | State |
|---|---|---|---|
| No BitTorrent v2 download | **[V]** the model is v1 only; a magnet without a v1 hash cannot be added | A v2-only magnet is refused with a clear message (`TorrentError::V2Only`). A hybrid downloads through its v1 half; no v2 verification is done or claimed | Refusal: implemented (unit test in `src/torrent/input.rs`). Hybrid download: by the dependency, not tested |
| No webseeds (BEP 19) | **[V]** no `url-list` field and no webseed code in the crate | Rustloader's own HTTP engine fetches the files from the webseed URL; the torrent engine then verifies every piece by hash | Planned. To be implemented and tested before it is claimed. Until then a torrent with no peers and only webseeds does not download (companion document, section 8.3) |
| No per-file priorities | **[V]** no priority API | Selection is on or off per file, plus the streaming window | Selection, and a change of it while the torrent runs: implemented, with tests in `src/torrent/engine.rs` and `src/queue/manager.rs`. UI: planned |
| The engine's pause can strand a piece or be lost | **[V]** section 3.4 | Never called. A stop takes the torrent out of the session; the next start hashes its data | Implemented, with tests |
| No recheck call | **[V]** | Re-add the torrent over its data with `overwrite = true`; that runs the full hash check | Shown by prototype step E. The user-facing command: planned |
| Private torrents use the first tracker only | **[R]** `crates/librqbit/src/session.rs` at tag v9.1.0 | Accepted as a limitation and stated. DHT, PEX and local discovery are skipped by the engine for private torrents | Not tested |
| No seeding limits by ratio or time | **[R]** only an upload rate limit exists | Rustloader implements the limits | Planned |
| uTP is off by default and not called stable upstream | **[V]** `ListenerOptions::default()` | Left off. TCP-only listening | By configuration; nothing to build |
| Proxy coverage of UDP traffic is unverified | **[R]**, **[U]** | No proxy claim in the UI | Policy |
| No protocol encryption found | **[R]**; absence across the whole tree is **[U]** | No encryption claim. Swarms that require it will give fewer peers | Policy |
| The engine opens one file per non-padding file, deselected files included, and keeps them open; pause keeps them open | **[V]** `src/storage/filesystem/fs.rs`, `init`. A Mac GUI process starts with a soft limit of 256 open files | Raise the limit; cap the files per torrent (4,096) and across the torrents in the session. A stopped torrent is out of the session, so it holds no file open | Implemented: the 4,096 cap in `src/torrent/preview.rs`; `open_file_budget` raises the limit as far as macOS allows and `TorrentError::TooManyOpenFiles` refuses a torrent that would pass it (`src/torrent/engine.rs`) |
| `update_only_files` fails while a torrent is initialising, and needs a pause around it once the torrent has finished | **[V]** | Not used. A change of selection stops the torrent and starts it again (section 3.4) | Implemented, with a test |
| The magnet reader expands a `so=` range without a bound | **[V]** `librqbit-core`, `magnet.rs`: `files.extend(start..=end)` | Rustloader reads `so` itself into a list no longer than the file limit, and gives the engine a link without it | Implemented, with a test that a huge range costs no more than the limit |
| The engine announces to every tracker a torrent or link names, through an HTTP client of its own | **[V]** `session.rs`: `add_torrent` uses `iter_announce()`, and builds its own `reqwest::Client` | The session is given only the trackers Rustloader kept (section 5.2): the `.torrent` is written again with that list and the same info dictionary, the magnet link is rebuilt | Implemented, with tests. Limit: see the open item on tracker addresses in section 9 |
| No Fast extension, no holepunch, no HTTP scrape, no canonical peer priority | **[V]** searched again on 2026-12-04 | None. Recorded as unsupported in the matrix | Not applicable |

Other risks recorded by `engines.md` **[R]**, with no action yet: fast resume and session persistence are off by default and have two open upstream bug reports (#349, #715); `Session::delete` contains an `expect("TODO")` whose reachability is unknown; the `FileStream` type cannot be named outside the crate, so Rustloader holds it behind a trait object or `impl` type.

### 5.2 Gaps in the engine's validation, and Rustloader's own checks

What librqbit's `validate` does **[V]** (`librqbit-core/src/torrent_metainfo.rs`): it refuses a `..` component, `/` or `\` inside a raw name, an empty name, a torrent with no files, and exact duplicate names of non-padding files. It does not check names that differ only by letter case or Unicode normalisation, control characters or NUL, name length, or `.`. Names are decoded with a detected encoding, and the decoded text is what is pushed onto the output path.

Rustloader therefore checks the decoded names itself. A `.torrent` file and peer-supplied magnet metadata go through the same function, which is the lesson of CVE-2026-57079 (identifier as the report gives it; companion document, section 4, row 1).

| Check | Limit | Where |
|---|---|---|
| Control characters in a name | refused | `src/torrent/preview.rs` |
| Text-reordering characters (U+202A to U+202E, U+2066 to U+2069) | refused | same |
| `.`, `..` and empty names | refused | same |
| A separator inside a decoded name | refused | same |
| Name length | 255 bytes | same |
| Path length inside the torrent | 700 bytes | same |
| Two names equal ignoring letter case | refused | same |
| One name used as both a file and a folder | refused | same |
| Number of files | 4,096 | same |
| `.torrent` file size | 64 MiB | `src/torrent/input.rs` |
| Magnet link length | 64 KiB | same |
| Trackers kept, from a magnet link or a `.torrent` file | 100; schemes http, https and udp only; no address that is written as loopback, private, link-local, carrier-grade NAT, reserved or multicast (IPv4, IPv6, and IPv4 carried inside IPv6), no bare number, no single-label name, no `.local` or `.localhost` | `src/torrent/input.rs`, applied in `src/torrent/engine.rs` |
| Files named by `so=` in a magnet link | the file limit | `src/torrent/input.rs` |
| Two listed files that are one file on the disk | refused after the add, by device and inode | `src/torrent/engine.rs` |

State: implemented **[V]**. `cargo test --lib torrent` ran 34 tests on 2026-12-04, all passing: the name, link and file checks, crafted and random input that must never panic, and the loopback swarm tests of the engine and of the queue. A torrent with one refused name is refused whole, because the engine writes names as they are.

Two names that differ only by Unicode normalisation are one file on the default macOS volume, and a text comparison does not see that. With `overwrite = true`, which resume over existing data needs, the engine opens files without truncation **[V]**, so two such names would share one file. Rustloader therefore checks the disk, not the text: after the add, every listed file must be a plain file with its own device and inode, or the torrent is taken out again and refused (`distinct_files`, with the test `two_names_that_are_one_file_on_this_disk_are_refused`).

Limits inside the engine **[V]**: peer-supplied metadata over 32 MiB is refused (`src/peer_info_reader/mod.rs`); the bencode parser bounds nesting at 128 (`librqbit-bencode/src/deserialize.rs`, `DEFAULT_MAX_DEPTH`); the default peer limit is 128 per torrent; UPnP port forwarding is off by default. Padding files are never created, and no symlink is ever created from a symlink attribute.

### 5.3 Decisions outside the engine

- **Streaming.** A loopback-only, token-protected HTTP Range server over `FileStream`, played by AVPlayer in its own window. MKV and WebM cannot play in AVPlayer and are offered to an external player. No transcoding. Planned; the findings and the list of things to prototype are in the companion document, section 7.
- **Search.** Only legitimate, documented sources. No general indexers. Planned; companion document, section 8.

---

## 6. Dependency and audit impact

### 6.1 Measured in this repository **[V]**

| Item | Before | After adding librqbit |
|---|---|---|
| Packages in `Cargo.lock` | 671 | 791 |
| Compiled crates | 383 | 491 |
| reqwest | 0.12.28 | 0.12.28 and 0.13.1 |
| aws-lc-rs / aws-lc-sys | absent | 1.19.0 / 0.47.0 |

The line added to `Cargo.toml`:

```toml
librqbit = { version = "9.1.0", default-features = false, features = ["rust-tls"] }
```

- aws-lc-rs and aws-lc-sys come in through rustls 0.23 and through librqbit's `sha1-ring` feature, which despite its name is aws-lc-rs **[R]** (`crates/sha1w/Cargo.toml` at tag v9.1.0).
- The `default-tls` feature was tried and rejected **[V]**: it still compiles aws-lc-rs, and it adds the unmaintained `crypto-hash` and `commoncrypto` crates. `crypto-hash` carries RUSTSEC-2025-0060 **[R]** (https://rustsec.org/advisories/RUSTSEC-2025-0060.html).
- Binary size was not measured.

### 6.2 Release-build risk: aws-lc-sys

aws-lc-sys is C and is built with cmake **[V]**. The CI runners (Apple Silicon and Intel) and the release workflow must be checked for it before M2 merges. Its build prerequisites for a universal macOS binary are unverified **[R]**, **[U]**. Nothing was built for Apple Silicon in this session.

### 6.3 RUSTSEC-2026-0293

`cargo audit` after the change reports RUSTSEC-2026-0293 against `ringbuf 0.4.8` **[V]**.

| Question | Answer **[V]** |
|---|---|
| How does it reach the tree? | Only through `librqbit-utp 0.7.0`, the newest release of that crate. The fix needs ringbuf 0.5.2 or later |
| What triggers it? | The `Drop` of an element panicking inside `skip` or `clear` |
| Can that happen here? | No. librqbit-utp's buffer holds `u8` (`SharedRb<Heap<u8>>`), and `u8` has no `Drop`, so the faulty path cannot run |
| Is uTP used at run time? | No. Rustloader keeps the upstream default of TCP-only listening in this release |

Planned handling: a documented ignore in `.cargo/audit.toml` with this justification. That file already holds three such entries. **This is an open item, not a closed one.** The ignore stays until `librqbit-utp` releases with a fixed ringbuf, and it is re-examined if uTP is ever turned on or if the advisory text changes.

Looked at again on 2026-12-05, before the release, by the second security review and by hand **[V]**: `cargo tree -i ringbuf` names one path (ringbuf 0.4.8 ← librqbit-utp 0.7.0 ← librqbit 9.1.0 ← rustloader); the advisory's two functions are `Consumer::skip` and `Consumer::clear`, and librqbit-utp calls `skip` on one buffer, `SharedRb<Heap<u8>>` (`stream_tx.rs`, lines 83 and 129); a `u8` has no `Drop` to panic. Every session Rustloader opens is `ListenerMode::TcpOnly` (`src/torrent/engine.rs`), and the engine dials over uTP only from a uTP socket of its listener, so none exists. The release build also aborts on a panic instead of unwinding, which is the only way the fault is reached. librqbit-utp 0.7.0 was still its newest release and still asks for ringbuf ^0.4.7; the advisory's text was unchanged.

### 6.4 Licences

- 76 crates were checked on crates.io by the research agent: the direct dependencies of librqbit and its sub-crates, and the TLS candidates. No GPL, LGPL or MPL was found among them **[R]** (`https://crates.io/api/v1/crates/<name>`).
- The full closure was listed on 2026-12-05 with the project's own `scripts/crate-licenses.py` (what cargo resolves for both macOS targets, ordinary dependencies only): 527 crates are compiled into the binary, 87 of them new since v0.13.0. All 87 are under MIT, Apache-2.0, Zlib, ISC, BSD-3-Clause or the Unlicense, alone or as a choice. The six MPL-2.0 crates and the one "Apache-2.0 OR GPL-2.0-only" crate in the list were already in v0.13.0 **[V]**. The script writes the same list into the app bundle.
- Three librqbit crates are compiled from patched copies in `patches/` (section 11 of `ARCHITECTURE.md`). Each copy carries upstream's `LICENSE` notice, a `PATCHED.md` that states the change, and a comment at each changed line, as Apache-2.0 section 4 asks.
- aws-lc-sys carries a compound expression of ISC, Apache-2.0, MIT, MIT-0 and BSD-3-Clause terms **[R]**.
- Apache-2.0 requires giving recipients a copy of the licence and keeping notices **[R]** (https://www.apache.org/licenses/LICENSE-2.0.txt). Invariant I-9 already requires the app bundle to carry the licences of the Rust crates compiled into Rustloader. The 108 newly compiled crates must appear there. To check when the bundle is next built.

### 6.5 Toolchain

librqbit declares no minimum Rust version; edition 2024 with let-chains needs Rust 1.88 or later **[R]** (https://blog.rust-lang.org/2025/06/26/Rust-1.88.0/). The CI toolchain version must be at or above that. To check.

---

## 7. Conditions to revisit this decision

Any one of these reopens the decision or part of it.

| Condition | What changes |
|---|---|
| Upstream merges BitTorrent v2 (PR #748, open today per `engines.md`: https://github.com/ikatson/rqbit/pull/748) | Drop the v2-only refusal; re-test hybrids |
| Upstream merges webseeds (PR #739), file priorities (PR #744, #762) or recheck (PR #763, #740, #670) | Replace the matching Rustloader workaround with the engine's feature |
| `librqbit-utp` releases with ringbuf 0.5.2 or later | Remove the audit ignore |
| Upstream changes its listener default to include uTP | Reconsider uTP; the stream and hole-punch limits in the companion document depend on it |
| A security advisory is published against librqbit or one of its sub-crates | Assess at once; pin, patch or pause the feature |
| Upstream stops fixing reported remote crashes, or stops releasing | Reconsider the engine |
| The M2 integration tests fail on a public swarm, on Apple Silicon or in a release build in a way the wrapper cannot absorb | Reconsider the engine |
| aws-lc-sys cannot be built for both architectures on the CI runners | Reconsider the TLS feature, then the engine |
| The planned webseed path proves unworkable | Small Internet Archive items stay out of reach; reconsider libtorrent or another engine with BEP 19 |
| A maintained Rust binding to libtorrent-rasterbar appears, released, with file priorities, piece deadlines, alerts and resume data, and a universal macOS build of its stack is shown | Re-score candidate B |
| A major librqbit release changes the API | One module (`src/torrent/`) absorbs it; if it cannot, reconsider |
| Users need v2-only torrents before upstream supports them | Reconsider candidate B, or an external daemon adapter as the earlier audit suggested |

---

## 8. A note on milestone names

The repository roadmap calls BitTorrent "M3": `docs/engineering/next-generation/ROADMAP.md` lists "M2: media" and "M3: BitTorrent", and `NEXT_SESSION_HANDOFF.md` speaks of "BitTorrent (roadmap M3)". The owner's mission for this work calls it "M2". This document and its companion use the owner's name. The roadmap file was not changed here.

---

## 9. Open items carried by this decision

1. The audit ignore for RUSTSEC-2026-0293 (section 6.3), until upstream releases a fix.
2. The webseed path: not built, not claimed.
3. The cmake requirement of aws-lc-sys on the CI runners and in a universal build.
4. Closed for the closure (section 6.4, 2026-12-05). Still to check when the bundle is built: that `RUST-CRATES-LICENSES.txt` in it lists the new crates.
5. Closed: the open-file limit and the cap across the torrents in the session (section 5.1).
6. Closed: names that are one file on the disk (section 5.2).
7. Closed: when a torrent finishes, its selected files are moved to `<library>/Torrents` and the stubs of the files left out are deleted with the task's temporary folder (`src/torrent/library.rs`).
8. Tests on a public swarm, on Apple Silicon and on macOS 14 or later. A public swarm: one run on 2026-12-05 (`PROTOCOL_MATRIX.md`, "One run on the public network"). Apple Silicon and macOS 14 or later: not run.
9. Closed: the four searches were run again (section 5.1).
10. The compatibility matrix in the companion document is revised at the end of M2, when the integration tests exist.
11. **Tracker addresses.** Closed on 2026-12-05. The filter judges an address as it is written; where a name resolves and where a tracker redirects are held to the same rule in a patched copy of librqbit-tracker-comms (`patches/librqbit-tracker-comms/PATCHED.md`).
12. **Resume costs a hash pass** over the torrent's data (section 3.4). It can go when the engine's pause is fixed upstream and shown to hold under the same test.
13. A finished torrent whose files could not be moved to the library stays, complete, in its temporary folder: a later start does not move it, because no log line holds its list of selected files.
14. The two pause faults of section 3.4 are tracked upstream by others' reports, both open on 2026-12-05 (`ikatson/rqbit` issue 773 and pull request 721); no issue was opened from here, and the private report of backlog B-TOR-005 only names them, under "Not included" (backlog B-TOR-001).
