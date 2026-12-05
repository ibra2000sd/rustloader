# Known Issues - Rustloader

This document tracks known issues and limitations. Last reviewed 2026-12-05
against v0.14.0. "After v0.12.0" in an entry means from v0.13.0 on.

---

## Current Issues

### 🟡 Medium Priority

#### ISSUE-001: Resume scope is limited to segmented direct-media downloads
**Status**: Partially addressed
**Impact**: Some downloads restart from zero on interruption instead of resuming.
**Description**: Byte-level resume (`downloader::resume_guard`) covers the
native engine's **segmented** path — direct media files ≥1MB from a server
that supports HTTP `Range` requests. A `.rustloader-resume` sidecar records
the download's identity (URL, file size, segment count, and the server's
`ETag` and `Last-Modified`) and each segment's progress; on the next attempt (whether
that's a pause/resume in the same run or a fresh run after the app was
closed), existing parts are only trusted if the sidecar matches, otherwise
the download restarts clean rather than risking a corrupt file. Two cases are
**not** covered:
- **Small files (<1MB) or hosts that don't support `Range`** use the engine's
  simple download path, which always fetches from scratch — no resume at all.
- **The yt-dlp/HLS/DASH fallback path** (`download_via_ytdlp`, used for
  streaming-site and complex sources) has no resume logic of its own; any
  continuation behavior on retry comes from yt-dlp itself, not Rustloader.
**Workaround**: None needed for the segmented case — it just works. For the
other two cases, an interrupted download needs to be restarted manually.
**Target Fix**: Not currently planned; the segmented case covers the failure
mode (throttled/dropped connections on large direct-media transfers) the
download-reliability work targeted.

#### ISSUE-007: A stream of unknown size can fill the disk
**Status**: Partly resolved in v0.12.0
**Impact**: A large HLS/DASH download, whose final size isn't known in
advance, can fill the disk and then fail.
**Description**: Since v0.12.0 a direct download whose size the server states
is refused before anything is written when it can't fit
(`ensure_free_space`; on macOS, space the system can purge counts as free).
Streams that go through yt-dlp have no size to check. After v0.12.0 a
download that fails because the disk is full, or because its folder can't be
written, says so instead of "Unable to process this URL".
**Workaround**: Make sure the download volume has enough free space for long
streams.
**Target Fix**: Not currently planned.

#### ISSUE-008: Resume progress can be under-reported right after a restart
**Status**: Known limitation (cosmetic)
**Impact**: After resuming an interrupted segmented download, the progress
bar can briefly show less progress than is actually on disk.
**Description**: A resumed segment counts its already-written bytes
(`download_segment_attempt` starts its counter at `existing_bytes`), but
those bytes only show up in the aggregate once that segment has started and
sent its first progress update — segments still waiting to start contribute
nothing yet. Cosmetic only; the resume itself is byte-correct (see ISSUE-001
for scope and the sidecar identity guard).
**Workaround**: None needed; the display converges as segments start
reporting.
**Target Fix**: Not currently planned.

### 🟢 Low Priority

#### ISSUE-004: `--experimental-aria2c` is disabled
**Status**: Disabled since v0.12.0
**Impact**: None. The CLI flag is accepted, so existing scripts keep working,
and ignored with a warning; downloads use yt-dlp's own downloader. There was
never a GUI setting for it.
**Description**: Every released `aria2c` (1.37.0 and earlier) accepts TLS
certificates issued for other purposes (CVE-2026-8367), so Rustloader no
longer hands a download to it (`src/cli.rs`).
**Workaround**: None needed.
**Target Fix**: Revisit when an aria2 release fixes the CVE.

#### ISSUE-009: Release builds have no Developer ID signature
**Status**: Known limitation
**Impact**: First launch on macOS shows a security warning.
**Description**: Release builds are not signed with an Apple Developer ID
and not notarized, v0.14.0 included: the project has no Apple Developer ID.
macOS Gatekeeper reports an app from an "unidentified developer". See the
README's "First run on macOS" section for the steps (System Settings →
Privacy & Security → Open Anyway; on macOS 12, System Preferences → Security
& Privacy → General; before macOS 15, Control-click → Open also works).
From 0.14.0 the app is signed ad hoc, a signature that names no developer,
with macOS's hardened runtime: without it macOS asked for the microphone
when the player window started a film (seen on an Intel Mac, macOS 13.7.8).
That signature changes nothing about the first launch. To macOS an app
signed this way is its exact build, so every update is a new app to it. Not
checked: whether macOS then asks again for access it was given before, such
as to the Downloads folder.
**Workaround**: Follow the README first-run steps, and verify the download
against the published `SHA256SUMS.txt` before running it.
**Target Fix**: Not currently planned (signing requires paid developer
certificates).

#### ISSUE-010: Windows and Linux builds ended with v0.12.0
**Status**: By decision (2026-12-04)
**Impact**: Releases after v0.12.0 have no Windows or Linux files.
**Description**: macOS, on Intel and Apple Silicon, is the only platform
Rustloader is developed and released for. It is tested by hand on an Intel
Mac; on Apple Silicon only CI's tests and smoke checks and the release
workflow's checks of the packaged app run. v0.12.0's Windows and
Linux files stay on its release page and are not updated. The shared Rust
code is kept portable and CI still builds and tests it on Linux and Windows,
as a check that does not block a change. A finished torrent's files are
read with a Unix-only call, so Recheck and Seed do not work on Windows; the
nine tests that need them are skipped there, and the rest of the Windows
check passes (backlog B-TOR-007). On Linux every test passes.
**Workaround**: Use v0.12.0 on Windows or Linux, or build from source
(unsupported).

#### ISSUE-011: A crash or forced quit leaves a video download's helpers running
**Status**: Known limitation (after v0.12.0; in v0.12.0 any quit left them)
**Impact**: After Force Quit, a crash, or `kill -9`, the yt-dlp and ffmpeg
processes of a running video download keep going until they finish, with no
app to show them. The next launch shows that download as paused.
**Description**: Queue downloads run their helpers in a process group of
their own. Quit, a closed window and the SIGTERM, SIGINT and SIGHUP signals
stop those groups; nothing can run when the app is killed outright.
**Workaround**: Quit normally. After a forced quit, end `yt-dlp` and
`ffmpeg` in Activity Monitor if they are still listed.

#### ISSUE-012: v0.12.0 and a newer build running together are not detected
**Status**: Known limitation (after v0.12.0)
**Impact**: Builds after v0.12.0 allow one Rustloader per data folder: a
second launch says it is already running and exits. v0.12.0 and earlier take
no lock, so one of them and a newer build can still run side by side and
share the database, the download log and the browser connection.
**Workaround**: Quit the older version before opening a newer one.

#### ISSUE-013: What the download engine cannot check about a server's reply
**Status**: Known limitation
**Impact**: A few rare server behaviours can't be fully checked, and servers
that break the rules for partial replies now fail instead of being trusted.
**Description**:
- A reply with no stated length that ends when the server closes the
  connection can't be told from a transfer that was cut off, unless the
  server gave the length when first asked (a shorter file then fails).
  Chunked replies can, and a cut one fails.
- A file replaced on the server during a download by another of the same
  length is noticed only if the server sends a strong `ETag`, or a
  `Last-Modified` date that is not the time of the reply carrying it (a date
  made afresh for every reply says nothing about the file).
- After v0.12.0 a partial reply (`206`) must say which bytes it carries, and
  a whole-file reply is used only where the whole file was asked for and its
  length matches. A server that does neither now fails with a message where
  v0.12.0 would have saved what it sent.
- After v0.12.0 a partial reply that names another version of the file than
  the first reply did (an `ETag` other than the first reply's strong one, or another
  `Last-Modified` date) stops the download as a changed file, where v0.12.0 used it. A site
  whose servers disagree about a file's tag or date fails this way.
- A server that answers the first one-byte probe with `416` (an empty file
  on some servers) is handed to the video engine instead of being saved as
  an empty file.
**Workaround**: Compare the file with a checksum the site publishes when it
matters.

#### ISSUE-014: No thumbnail for a public-looking name that points at a local address
**Status**: By design (after v0.12.0)
**Impact**: On a network whose DNS answers a normal-looking name (say
`media.example.com`) with a private address, New Download shows the video
card without its thumbnail. The download itself is unaffected.
**Description**: Thumbnail addresses come from the page, so they are only
fetched from public addresses. Names that can only belong to a local network
(`.local`, `.lan`, `.home.arpa`, `.internal`, a name without a dot) are the
exception, when the link being checked is on that same name; any other name
is filtered to public addresses when the
connection is made, which is what stops a name from being re-pointed at a
local service.

#### ISSUE-015: Browser integration trusts other programs on the same Mac
**Status**: Known limitation (since v0.10.0; the bridge is off by default)
**Impact**: With Browser Integration switched on, a hostile program already
running on the same Mac can receive what the extension sends, or obtain the
pairing token.
**Description**:
- The extension finds Rustloader by asking each of its local ports who is
  there, and believes the first that answers as Rustloader. A program that
  takes the first port before Rustloader starts receives the pairing token
  and the cookies the extension sends with a download (AUD-12 in
  `docs/audit/2026-11`).
- While the two-minute pairing window is open, the token goes to the first
  local program that asks for it. The token lets its holder queue downloads
  of any address; it does not expire and Settings has no button to replace
  it.
- A web page can do neither: the bridge answers only requests addressed to
  `127.0.0.1`/`localhost` and sends no cross-origin permission.
**Workaround**: Leave Browser Integration off when it isn't used. Pair by
pasting the token from Settings instead of the pairing window.

#### ISSUE-016: A revoked yt-dlp signing key is trusted until the next release
**Status**: Known limitation (since v0.12.0)
**Impact**: Video-engine updates are accepted when yt-dlp's checksum list
carries a valid signature from the key built into Rustloader
(`assets/keys/`). The check does not look at the signature's date, an expiry
or a revocation.
**Description**: Someone holding yt-dlp's private key could sign a harmful
update, and would also have to serve it from github.com. The key has no
expiry date, and a key's thief chooses the signature's date, so checking
either adds nothing; revocation would, and there is no channel for it. An old
genuine update can't be replayed as a new one: the installed engine must
report the version that was offered, and only newer versions are offered.
Updates install only when the user asks.
**Workaround**: None needed. If yt-dlp replaces its key, a Rustloader release
with the new key follows (`RELEASING.md`).

#### ISSUE-017: Command line: a conversion stopped part-way leaves a cut file
**Status**: Known limitation
**Impact**: `rustloader <url> -f mp3`, or `-f mp4` on a video in another
container, stopped with Ctrl-C while ffmpeg converts leaves the cut file in
the output folder. Run again, it reports success without converting, because
yt-dlp takes a file of the final name as finished.
**Description**: The app's queue removes such a file before a Resume, where
it knows the folder holds only that download's files. The command line
writes straight into the folder it is given, where a file of that name may
be the user's own, so it removes nothing.
**Workaround**: Delete the cut file before running the command again.

#### ISSUE-018: Pause or Cancel in the instant a download finishes relabels it
**Status**: Known limitation (also in v0.12.0)
**Impact**: Pause, Restart or Cancel pressed in the tenth of a second after
a download finished, before its row shows it, marks the finished download
Paused or Cancelled. The file is complete and in the library; Resume
downloads it again.
**Workaround**: Remove the row; the file stays in the library.

#### ISSUE-019: An event written after a failed write to the download list can be lost
**Status**: Known limitation (also in v0.12.0)
**Impact**: When a write to the download list (`events.jsonl`) stops
part-way, for example because the disk is full, the next event that is
written lands on the same line, and both are skipped at the next launch. A
row can then be missing after a restart, or show an older state (a finished
download as Paused). Downloaded files are not affected. From 0.13.0 a line a
previous session left unfinished is ended when the list is opened, so this
needs the disk to be full at that moment too, or two such writes in one
session.
**Workaround**: Free disk space; add the download again if its row is gone.

#### ISSUE-020: What torrent support does not do
**Status**: Known limitations of 0.14.0, the first release with torrents
**Impact**:
- A BitTorrent v2-only torrent is refused, with a message that says so. A
  hybrid torrent is downloaded by its v1 part: Rustloader joins its v1
  swarm only and does not use its v2 hashes.
- A private torrent is announced to its first tracker only.
- No protocol encryption: peers that require it do not connect.
  Connections are TCP only (no uTP).
- No web seeds: a torrent that relies on them and has no peers does not
  download.
- A file is downloaded or left out; there are no priorities among files.
  Pieces are fetched in file order, not rarest first.
- No download speed limit for torrents. The upload limit is one for all
  torrents together; there is no limit or ratio per torrent and no schedule.
- After Resume, or after Rustloader is opened again, what is on disk is
  hashed before the download goes on. For a large torrent that takes a
  while.
- A finished torrent that was not being shared can't be shared or rechecked
  after Rustloader is opened again.
- Torrents are not downloaded from the command line.
- A torrent's size is not compared with the free space before it starts,
  as a direct download's known size is. When the disk filled in a test of
  the engine, the download ended at once with the system's "No space left
  on device"; this was not tried through the window
  (`docs/engineering/m2/PERFORMANCE.md`, section 2).
- A torrent whose list of piece hashes is not exactly one hash for each
  piece is refused ("its list of pieces doesn't match its size"). The
  torrent engine's own `create_torrent` (librqbit 9.1.0) writes one hash
  too many when the content is a whole number of pieces, so a torrent made
  with it for such content is refused.
- Watch plays what macOS reads itself in a player window of Rustloader's
  own; other containers (mkv, webm, avi) open in IINA or VLC if one is
  installed, and nothing is converted. The player is a separate window, not
  part of the main one, and plays one film at a time. If the swarm is
  slower than the film, playback waits. While a film is in the player, the
  main window's status line is the player's. The player was checked in a
  signed app bundle on one Intel Mac (macOS 13.7.8) and, by the release
  workflow, on its Apple Silicon runner (macOS 26); nobody has used
  it by hand on Apple Silicon. Not tried: a film of a finished download
  left paused in the player for more than ten minutes
  (`docs/engineering/m2/WATCH_WHILE_DOWNLOADING.md`, section 4).
**Workaround**: None in Rustloader.
**Details**: `docs/engineering/m2/PROTOCOL_MATRIX.md`, feature by feature.

#### ISSUE-021: Torrents: what others can see, and what the security review left
**Status**: Known limitation
**Impact**: As with any BitTorrent client, the peers and trackers of a
torrent see this Mac's public network address while the torrent is checked,
downloaded or shared. Rustloader has no proxy or network-interface setting
for torrents. From the first torrent it handles until it quits, Rustloader
accepts connections from peers on a port the system picks, on every network
interface (it asks the router to forward no port), and it announces an
active torrent to the devices on the local network (local peer discovery).
A magnet link is checked, which contacts its trackers and peers, when you
press Download on New Download; one sent by the browser extension, and a
search result you Add, are checked as they arrive. A peer address that a
tracker, the DHT or another peer gives is
connected to wherever it is, this Mac and its own network included (a
BitTorrent handshake and nothing else). While a magnet link is checked,
each of up to 128 peers may send up to 32 MiB of file-list data before it is
checked against the link. The full list is in
`docs/engineering/m2/ARCHITECTURE.md`, section 11.
**Workaround**: Add torrents from sources you trust. If your address must
not be seen, use the system's VPN; Rustloader does not check that one is on.

#### ISSUE-022: Torrents: how far they were tested
**Status**: Known limitation
**Impact**: Torrents were tested on a swarm inside one Intel Mac
(macOS 13); CI runs the same tests on GitHub's Apple Silicon and Intel
runners. On the public network one test was run by hand three times: search results from all three
sources opened, a 12 MB dataset downloaded and verified, and a magnet link's
file list fetched from a peer. A hybrid torrent was downloaded on the local
swarm, and one 6.5 MB file of libtorrent's public hybrid test torrent was
downloaded (twice, by hand) and its v2 hash worked out and found equal to the one the
torrent names. Not seen: an upload to a public peer, a large
or interrupted download on a public swarm, a private tracker, and the
window used by a person on Apple Silicon. The first
run does not tell whether its peers came from a tracker or from the DHT.
DHT and peer exchange are the engine's
own code (librqbit 9.1.0), and tracker announces go through Rustloader's
patched copy of its tracker client; they have no tests here beyond which
addresses they may reach and how large and slow a tracker's reply may be.
What was measured, and what was not: `docs/engineering/m2/PERFORMANCE.md`.
**Workaround**: None; reports are welcome.

#### ISSUE-006: Unmaintained/unsound transitive dependencies
**Status**: Monitoring
**Impact**: None currently — no known exploitable vulnerability, only
maintenance-status and soundness advisories from `cargo audit`.
**Description**: Five transitive dependencies pulled in by the Iced GUI
framework are currently flagged as **allowed warnings** (7 warnings total):
`instant` and `paste` (unmaintained), `ttf-parser` (unmaintained, flagged on
three dependency paths), and `lru` and `memmap2` (unsound advisories in code
paths this project doesn't exercise the way the advisory describes). In
addition, `.cargo/audit.toml` carries **justified, documented ignores** for
three advisories: RUSTSEC-2023-0071 (`rsa` via sqlx's mysql metadata — the
mysql feature is disabled and the crate isn't in the built dependency graph)
and RUSTSEC-2026-0194 / RUSTSEC-2026-0195 (quick-xml DoS advisories — its
only path into this project is `wayland-scanner`, a Linux-only build-time
codegen crate parsing trusted vendored XML; quick-xml never runs in the
shipped binary; see PR #40). Since 0.14.0 a fourth is ignored:
RUSTSEC-2026-0293, a double free in `ringbuf` when an element's `Drop`
panics. It reaches this project only through `librqbit-utp` (uTP, a part of
the torrent engine that can't be left out), whose one ring buffer holds
bytes, which have no `Drop`; Rustloader also keeps the engine to TCP, so no
uTP stream is opened. The fix needs a `librqbit-utp` release on ringbuf
0.5.2 or later; there was none on 2026-12-05 (`.cargo/audit.toml`).
**Note**: These will be resolved when Iced (and its own dependencies) update;
tracked via `cargo audit` in CI, which passes (exit 0) with allowed
warnings and the documented ignores (19 warnings on 2026-12-05, as at
v0.13.0; the count and list above are older). Revisit the quick-xml ignores
when iced/winit are upgraded.

---

## Resolved in v0.9.0

#### ISSUE-002: Windows/Linux officially supported as of v0.9.0
**Status**: Resolved in v0.9.0; superseded after v0.12.0, the last release
with Windows and Linux builds (see "Platform policy" in the README). The
text below describes v0.9.0 to v0.12.0.
**Impact**: None — all three platforms now have official downloadable builds.
**Description**: v0.9.0 is the first release that officially supports macOS
(arm64 + x86_64), Windows x86_64, and Linux x86_64. CI (`ci.yml`) builds and
runs the full test suite on ubuntu-latest, macos-latest, and windows-latest
for every change, and the release workflow (`release.yml`) publishes
checksummed binaries for all four targets. Note that macOS remains the
platform with the most manual QA history; Windows/Linux are CI-validated on
every change but have a shorter track record of hands-on use — please report
platform-specific issues.
**Workaround**: N/A.

#### ISSUE-003: Orphaned `.partN` files after cancelling a segmented download
**Status**: Resolved in v0.9.0 (PR #36)
**Impact**: None — cancelled/removed downloads no longer leave partial files.
**Description**: `QueueManager::cancel_task` / `remove_task` now best-effort
delete the task's `.partN` files and its `.rustloader-resume` sidecar via
`cleanup_task_artifacts`. Pausing deliberately keeps them — parts and the
sidecar must survive a pause for cross-session resume (ISSUE-001's segmented
path) to work.
**Workaround**: N/A.

#### ISSUE-005: Binary size
**Status**: Resolved (documentation was wrong)
**Impact**: None.
**Description**: Earlier docs claimed a ~90 MB release binary. The actual
released binary is ~6.9 MB (the v0.8.1 macOS arm64 binary measures
7,204,408 bytes; compressed release archives are ~4–6 MB per platform).
**Workaround**: N/A.

## Recently Resolved (v0.8.x download-reliability work)

| Item | Description | Resolved by |
|------|-------------|-------------|
| `F-DL-002` | Segment retries resume from already-written bytes instead of restarting from byte 0 on a dropped/throttled connection | PR #28 (`c1c0580`) |
| `B-DL-001` | Segment resume now requires the server to honor `206 Partial Content`; a server that silently ignores `Range` no longer corrupts the output | PR #29 (`c976872`) |
| `F-DL-003` | Cross-session resume (pause, or closing and reopening the app) is now identity-guarded via a resume sidecar, closing a silent-corruption gap | PR #30 (`f51dfad`) |

## Resolved Issues (v0.1.1, historical)

| Issue | Description | Resolution |
|-------|-------------|------------|
| BUG-001 | Mutex deadlock in video extraction | Fixed - lock released before await |
| BUG-004 | Pause/Resume/Cancel non-functional | Fixed - proper state management |
| BUG-006 | Progress bars empty for subsequent downloads | Fixed - improved tracking |
| BUG-007 | Files not organized into directories | Fixed - directory validation |
| BUG-008 | Pause buttons disappear | Fixed - state string handling |
| SEC-001 | Path traversal in filenames | Fixed - comprehensive sanitization |

---

## Reporting New Issues

If you encounter a bug not listed here:

1. **Search existing issues**: [GitHub Issues](https://github.com/ibra2000sd/rustloader/issues)
2. **Create a new issue** with:
   - Steps to reproduce
   - Expected vs actual behavior
   - Your OS and version
   - Rustloader version (About, in Settings, or `rustloader --version`)
   - Any error messages or logs

---

**Last Updated**: 2026-12-04
**Document Version**: 2.2
