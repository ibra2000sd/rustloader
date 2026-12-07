# Backlog

IDs: `B-<AREA>-NNN` bug, `F-<AREA>-NNN` feature. Status: `open` / `in-progress` /
`closed`. Close items in the same PR that does the work, recording the merge SHA.

Most of the open items below were surfaced by the **aria2 adoption spike (audit,
2026-06-30)** — a read-only investigation whose findings are the source for the
download-reliability work.

## M2 — torrents (released in v0.14.0, 2026-12-05, `ea98f50`, #116)

The record is `docs/engineering/m2/`; what works and what is tested is in
`PROTOCOL_MATRIX.md`. The entries marked open below are what the release
left.

### F-TOR-001 — Magnet links and `.torrent` files as queue downloads · closed (v0.14.0, `ea98f50`) · LARGE
Engine (librqbit behind `src/torrent/`), queue task, backend commands, the
torrent card and the Queue row's files panel are built and tested on a
loopback swarm. What was open before it shipped is done: runs on a public
swarm (`PROTOCOL_MATRIX.md`, last section), CI and the packaged checks on
the Apple Silicon and Intel runners (`aws-lc-sys` builds there), and the
licence notices for the crates librqbit brings.

### F-TOR-002 — Seeding after completion, with limits · closed (v0.14.0, `ea98f50`) · MEDIUM
Built (I-21): Seed and Stop seeding on a finished torrent's row, sharing
from the library's files through read-only storage, only pieces that passed
the check at the start; Settings for "share when a download finishes" (off
by default), a ratio to stop at, and one upload limit for all torrents;
sharing resumes at the next start. The task stays `Completed` and the row
says "Seeding". Tested on loopback, the upload limit's rate among the
tests. Open: an upload to a public peer (a one-minute share on a public
swarm saw no peer); the items below.

### F-TOR-003 — Recheck on request; remove a task with its data · closed (v0.14.0, `ea98f50`) · SMALL-MEDIUM
Built (I-21): Recheck on a finished torrent's row (hashes the library's
files, writes nothing, says which files are no longer as downloaded), and
"Delete files…" behind a second confirming press, which deletes only the
files the torrent downloaded.

### F-TOR-010 — A finished torrent that is not shared loses Seed and Recheck at the next start · open · MEDIUM
Like every finished download, its row is gone from the queue after a
restart, and its kept file list with it; History offers neither action.
Wanted: keep the file list for finished torrents in History and offer Seed,
Recheck and "Delete files…" there.

### F-TOR-011 — Small limits of sharing · open · SMALL
- Recheck is refused while a torrent is shared (the share's own start check
  shows what changed); a recheck during a share would need a second add.
- The ratio rule stops a share when its total crosses the ratio; one started
  with the total already past it runs until stopped.
- The uploaded total is written when sharing ends and every 15 minutes; the
  window sends no orderly shutdown, so a quit loses up to that much of the
  count (never files).
- "Delete files…" deletes for good. Moving to the Trash
  (`NSFileManager trashItemAtURL`) would be kinder; nothing in the codebase
  uses the Trash today.
- There is no per-torrent limit or ratio, and no time limit.

### B-TOR-004 — Clear Completed writes no removal line for ordinary downloads · open · SMALL
Noticed while adding the torrent branch: `QueueManager::clear_completed`
logs `TaskRemoved` for the torrent tasks it clears and nothing for the
others (as before M2). Rehydration drops finished tasks anyway, so nothing
visible follows from it; it is recorded for the maintainer and not changed
here.

### F-TOR-004 — Open magnet links and `.torrent` files from Finder and a browser · closed (v0.14.0, `ea98f50`) · MEDIUM
Built (I-22): `Info.plist` entries for the `magnet` scheme and the
`.torrent` type, `application:openURLs:` added to winit 0.29's delegate
(`utils/opened.rs`), the Chrome extension's right-click on a magnet link,
and the bridge taking one. Everything lands on New Download; nothing
starts by itself, and a magnet link from macOS is not looked up until the
user presses Download. Checked with real Apple Events
(`tools/local-ci/check-open-handler.sh`) on one Intel Mac. The release dry
run of 2026-12-05 failed this check on the Apple Silicon runner (macOS 26),
and the fault was the check's: macOS had delivered every link and file, but
the check ran the packaged program without the app's tools, so the download
service did not start and the file was not read (B-APP-001); and it did not
find the running app to quit it, so its last step was not the fresh start
it claimed. The check now gives the program its app's tools, names the
process in a way that holds there, shows that the last launch is a start,
and runs in CI's macOS smoke jobs (a pull request to `main`, a push to
`main`). The extension's part was
tested by its unit tests and the bridge's, not in a running Chrome.

### F-TOR-012 — Torrents from the command line · open · MEDIUM
`rustloader magnet:…` says to use the window. A headless torrent download
(a file list printed, `--files`, progress lines, the same checks as I-16)
does not exist.

### F-TOR-013 — "Make Rustloader the app for magnet links" in Settings · open · SMALL
The bundle declares that it opens magnet links; which app does is the
user's choice in the browser or Finder. A Settings button that asks macOS
(`LSSetDefaultHandlerForURLScheme`, with macOS's own confirmation) would
save a step. Not done: it changes a system setting.

### F-TOR-005 — Watch a file while it downloads · closed (v0.14.0, `ea98f50`) · LARGE
Built: a server on `127.0.0.1` that serves only verified bytes of one
selected file behind a per-session token (I-19), the Queue row's Watch, a
player window of Rustloader's own for what macOS reads, and IINA or VLC for
the rest. Measured on a loopback swarm
(`docs/engineering/m2/WATCH_WHILE_DOWNLOADING.md`). Open: a run against a
public swarm, and the item below.

### F-TOR-008 — The player inside the main window; a choice of player · open · LARGE
Watch plays in a window of Rustloader's own (`src/gui/player.rs`: AVKit's
player view in an AppKit window). It is not a pane of the main window: an
AVPlayer view inside an Iced 0.12 window needs a native child view the
framework does not offer, and that was not attempted. A setting for which
player to use does not exist either: what macOS reads plays in Rustloader's
window, everything else goes to IINA or VLC if one is installed. Also open:
several films at once, and remembering where a film was stopped.

### F-TOR-006 — Search of legal sources · closed (v0.14.0, `ea98f50`) · LARGE
Built: `src/search/` (a provider interface, a coordinator that fetches only
from each source's own hosts, I-20) with the Internet Archive, Academic
Torrents and the Arch, Debian, Fedora and Ubuntu lists, and the Search page.
The sources' terms as read on 2026-12-04 are in
`docs/engineering/m2/SEARCH.md`. Open: a real result downloaded through Add
from each source, and the two items below.

### F-TOR-009 — Web seeds (BEP 19) · open · MEDIUM
The engine has none. Internet Archive torrents name web seeds and their
trackers were closed when checked, so an Archive result with no BitTorrent
peers waits for peers.

### B-TOR-003 — Academic Torrents has no documented API that could be read · open · SMALL
Search reads the feed its front page links (`database.xml`). The site's API
pages answered 404 on 2026-12-04. If an API with stated terms appears, move
to it; if the feed's address changes, the source says it could not be read.

### B-TOR-001 — The engine's pause has two faults; both are tracked upstream, neither is fixed there · open · SMALL
Rustloader does not use the pause (I-17), so nothing here is affected. The
faults are written down in `TORRENT_ENGINE_DECISION.md` §3.4. Others had
already taken both to librqbit, as a look on 2026-12-05 showed: the piece a
pause strands is `ikatson/rqbit` issue 773 (of 2026-11-24, UTC), and the
pause that is lost at the end of the first check is pull request 721 (of
2026-10-31). Both were open that day, so no issue was opened from here.
The private report of B-TOR-005 only names the two faults, under "Not
included", and its first follow-up says where they are tracked.

Pull request 782 there changes how the errors of a pause are handled. It
does not fix the stranded piece: issue 773's program (its timings made
adjustable, and its wait ended once the download is finished) left the
download unfinished in 8 of 12 runs on 9.1.0 and in 8 of 12 with 782's
diff applied (2026-12-05; a debug build, with 120 ms of running before
each pause). With the program's own 30 ms no run was left unfinished, 0 of
12 with and 0 of 12 without the diff: less than 1 MiB of the 48 had
arrived at any pause (seen in three more runs of the build with the
diff). A comment with the 8-of-12 result is drafted for issue 773 and not
posted: librqbit's AI policy asks that a person reviews and edits a text
written with AI before it is posted, so it waits for the owner.

Resume's hash pass can go when a librqbit release has both fixes and its
pause holds under Rustloader's own test (the decision record's open point
12).

### B-TOR-005 — Six librqbit changes are patched here; reported upstream, no answer yet · open · SMALL
A piece length of 0 divides by zero in `Lengths::new`; a base32 id of the
wrong decoded length panics in `Id::from_str`; an HTTP tracker's reply is
read with no limit; an announce follows any redirect and any name into a
private network; a piece of metadata a peer sends without being asked
panics in the metadata reader; the peers named in peer exchange are kept
without limit (`patches/librqbit-core/PATCHED.md`,
`patches/librqbit-tracker-comms/PATCHED.md`, `patches/librqbit/PATCHED.md`;
all six still in upstream's `main`, `f23bacd`, on 2026-12-05). Three of
them end a program that aborts on a panic, so they were reported through
the repository's private vulnerability reporting, not a public issue: sent
on 2026-12-05 with the owner's approval, from the owner's GitHub account,
as `GHSA-cjg7-47xh-p65r` on `ikatson/rqbit` (in triage that day, and not
public: a request for it without a sign-in gets a 404). The report says
that these patched copies are public. Two private comments were added to
it the same day: one compares it with pull request 776 there (public, of
2026-11-26, UTC, not merged), which already covers part of it, and one
says that the report was written with an AI assistant, as librqbit's AI
policy asks, and that the first comment was posted without a person's
review. Still open: the maintainer's answer. Drop each patch when a
release has its check.

### B-TOR-006 — Limits the security review left · open · MEDIUM
From `docs/engineering/m2/ARCHITECTURE.md` section 11. Each needs a change
in librqbit or a larger design: peers at private addresses; the metadata
buffers of a magnet check (128 peers × 32 MiB); the staging-folder link
check after the open; the watch address in `ps` and its slots counted
before the token; previews kept until the next launch; the `RUSTLOADER_*`
test hooks in the release build; the file-count limit applied after the
engine has parsed the whole `.torrent` file.

### B-TOR-008 — Five small faults the second correctness review reported · open · SMALL
Reported on 2026-12-05 by reading the code; none was reproduced or changed.
(1) A move to the library that stops half-way leaves the files already
moved in the library, untracked, beside the copy in staging
(`torrent::library::into_library`, `QueueManager`'s completion path).
(2) A single-file torrent whose move failed shows "changed" on Recheck and
refuses Seed (with B-TOR-002). (3) Start Over on a torrent that came from a
`.torrent` file checks a magnet link of the bare hash, without the file's
trackers. (4) Several `.torrent` files opened at once from Finder keep only
the last on New Download. (5) Clearing the link field does not stop a
magnet link's search for peers, which runs on for up to two minutes.

### B-APP-001 — Without yt-dlp the download service does not start · open · MEDIUM
`BackendActor::new` fails when no yt-dlp is found
(`YtDlpExtractor::new`), and then nothing downloads: torrents and direct
files included, which need no yt-dlp. The window says the download service
isn't running. The released app carries its own yt-dlp, so this is seen
only in a build run outside the app bundle on a Mac without yt-dlp; it is
how the release dry run of 2026-12-05 failed its open-handler check (the
check ran the app's program without the app's tools). Start the service
without yt-dlp and fail only the downloads that need it.

### B-TOR-007 — Windows: Recheck and Seed are not there; nine tests are skipped · open · SMALL
CI's non-blocking Windows job (PR #116, 2026-12-05): on `71f0559`, 515
library tests passed and 10 failed. Nine need `torrent::placed`, which
reads a finished torrent's files with a positioned read written for Unix
only (its `#[cfg(not(unix))]` branch answers "finished torrents can't be
read on this system yet"), so Recheck and Seed do not work on Windows:
those nine are now ignored off Unix. Eight were ignored first, and two
tests that expected Unix paths were changed (`backend::actor` compared a
path joined with `/`; `gui::app::torrent_tests` read `file:///Users/…`); on
that head, `a470c23`, 518 passed and one failed: the `backend::actor` test
got past its path and reached Recheck, which found nothing intact. It is
the ninth. With all nine ignored the job passes: on `719b4b4`, the head
that was merged, 548 tests passed, none failed and 13 were ignored (the
nine, and four that need the public network and are ignored everywhere),
and clippy and the format check passed, as did the Windows smoke job. To
do: the Windows
read (`std::os::windows::fs::FileExt::seek_read`, and a way to tell that a
file was replaced), then take the nine tests' mark away. Windows is not a
released platform (ISSUE-010).

### B-TOR-009 — The engine's `create_torrent` writes one hash too many · open · SMALL
librqbit 9.1.0, `create_torrent_file.rs`: after the last whole piece the
count of bytes left in the piece is set back to the piece length, so for
content that is a whole number of pieces the closing test adds the hash of
no bytes. Rustloader makes no torrent itself (its tests and examples do,
with sizes that avoid this) and refuses such a torrent: "its list of pieces
doesn't match its size". Found on 2026-12-05 by `examples/torrent_bench.rs`.
The same lines are on upstream's `main` (`f23bacd`). A fix is in the open
pull request 776 of `ikatson/rqbit` (its commit `efa95362`, read on
2026-12-05: one hash for each piece, with a test for files that end on a
piece's end); it is not merged, and nothing was added to it from here.
Still to decide: whether one surplus hash of no bytes should be accepted.

### B-TOR-010 — No free-space check before a torrent starts · open · SMALL
A direct download of a known size is compared with the free space first
(`ensure_free_space`); a torrent is not. When the disk fills, the engine
ends the download with "No space left on device" (tried once through the
engine: `docs/engineering/m2/PERFORMANCE.md`, section 2). Not tried: Resume
after space was made, and the same through the window.

### B-PKG-002 — The player and open-handler checks leave files in the real Library · open · SMALL
`tools/local-ci/check-player.sh` gives its test bundle a new identifier on
every run (`com.rustloader.playercheck.<time>`), and
`check-open-handler.sh` uses `com.rustloader.opencheck`. Both run the app
under a temporary HOME, but macOS keeps things per identifier in the real
one whatever HOME says: for both checks a folder of saved window state
(`~/Library/Saved Application State/<identifier>.savedState`), and for the
player check also a small preferences file of the system player
(`~/Library/Preferences/com.rustloader.playercheck.<time>.plist`). Seen on
the maintainer's Mac on 2026-12-05: thirteen such files and thirteen such
folders after a day of player checks, removed by hand after the release.
GitHub's runners are thrown away, so this matters on a developer's Mac
only. To do: one fixed identifier for the player check, and both scripts
remove what they left when they end (`defaults delete <identifier>`, and
the folder).

### B-TOR-002 — A finished torrent that could not be moved to the library is not moved later · open · SMALL
If the move out of staging fails (disk full, permissions), the task fails
with the files still in `<library>/Temp/<task id>/`; nothing retries the
move.

### F-TOR-007 — Draw file lists longer than 200 rows · open · SMALL (P3)
Files past the first 200 rows follow their folders' boxes and Select all but
are not listed one by one (`gui/components/torrent_files.rs`).

## P1 — do first

### B-DL-001 — Segment resume must require HTTP 206, else restart · closed · SMALL-MEDIUM
Follow-up to F-DL-002 / PR #28: the resume branch in `download_segment_attempt`
(`segment.rs`) checked only `response.status().is_success()` before appending
to the existing `.partN` file, which accepts a `200 OK` as well as `206`. A
server/CDN/proxy that ignores the `Range` header and returns `200` with the
full body (cache miss, range-coalescing proxy, etc.) would get its body
appended onto the already-written bytes, silently producing an oversized,
corrupt part file with no error raised. **Fix:** on resume
(`existing_bytes > 0`), require `reqwest::StatusCode::PARTIAL_CONTENT`
(optionally cross-checked against the `Content-Range` start offset when
present) before appending; any other status truncates the stale partial and
returns `Err` so the retry loop restarts the segment fresh. The first-attempt
(`existing_bytes == 0`) path is unchanged. Regression test added:
`test_resume_restarts_when_server_ignores_range`. PR
[#29](https://github.com/ibra2000sd/rustloader/pull/29), merged `c976872`
(2026-07-01).

### F-DL-002 — Segment-failure tolerance: don't abort the whole download · closed (retry-resume half) · MEDIUM
When any single segment errors, the engine `break`s and fails the **entire**
download (`engine.rs` result loop), and per-segment retries truncate from byte 0
(`segment.rs` `File::create`). A single dropped connection to a throttled/capped
host therefore kills a large transfer. **Fix:** tolerate/retry a failed segment
without aborting the whole download, and make segment retry resume from the
already-written bytes instead of re-downloading from 0. This is the cheaper half
of audit "Shape D" and independently fixes the throttled-host failure mode.
Source: internal audit 2026-06-30.
**Status:** the retry-resume half is done — `segment.rs` retries now resume
from already-written bytes (Range + append, cumulative progress, wall-clock-
bounded retry budget) instead of truncating. PR
[#28](https://github.com/ibra2000sd/rustloader/pull/28), merged `c1c0580`
(2026-07-01). The engine's `break` on a genuinely-unrecoverable segment is
intentionally retained/unchanged — see the PR description. The
whole-download-abort-tolerance half (letting the engine survive a segment
that never recovers) remains open, tracked separately if pursued.

### B-DL-004 — Blanket 30s TOTAL client timeout killed slow native transfers · closed · MEDIUM
`DownloadEngine::new` built the reqwest client with `.timeout(30s)` — in
reqwest a **total** request timeout covering the body read. Any native
transfer whose body took >30s failed: `download_simple` could never complete
on a slow link (proven live in the master audit: a 3 MB file over a ~70 KB/s
throttled server died at ~66%), and segmented downloads had every in-flight
segment body killed at T+30s, surviving only via #28/#29's resume-append
retry churn. **Fix:** client now uses `CONNECT_TIMEOUT` (15s, handshake
only); every native HTTP *wait* (response headers, each body-chunk read, in
both `segment.rs::download_segment_attempt` and `download_simple`) is
bounded by the new `STALL_ABORT_TIMEOUT` (`progress.rs`, aligned with
`STALL_DETECTION_SECONDS` = 30s). Slow-but-progressing transfers run to
completion; a genuinely idle connection aborts within the window (I-1's
bound-the-wait rule) and feeds the existing resume-append retry on the
segmented path. Stall watchdog stays notify-only. Regression tests:
`test_simple_download_slower_than_30s_total_completes`,
`test_simple_download_stalled_aborts_bounded_and_leaves_no_final_file`,
`test_stalled_segment_read_aborts_within_bound`. Source: master audit
2026-07-01/02, finding 1. PR
[#37](https://github.com/ibra2000sd/rustloader/pull/37).

### B-DL-005 — `download_simple` left a failed partial under the FINAL name · closed · SMALL
`download_simple` `File::create`d the final output path directly, so a
mid-transfer failure left a partial (e.g. 2.1 MB of a 3.1 MB `slow.mp4`)
that looks like a completed download and plays corrupt. **Fix:** stream into
a temp part next to the output (`<file_name>.part0` — deliberately
`calculate_segments`' naming, so the queue's cancel/remove artifact cleanup
(B-DL-002/#36) and the resume-guard's stale-part discard already cover it)
and rename into place only on success; on failure remove the temp and leave
nothing under the final name. Regression tests:
`test_failed_simple_download_leaves_no_final_named_file`,
`test_simple_download_success_renames_temp_to_final`. Source: master audit
2026-07-01/02, finding 2. PR
[#37](https://github.com/ibra2000sd/rustloader/pull/37).

### B-DL-006 — Saved extension came from the mode flag, not the actual content · closed · MEDIUM
`cli.rs::output_path` picked the extension from the mode flag (`.mp3` if
`-f mp3`, else `.mp4`) **before** the download, and the GUI hardcoded `.mp4`
for every task — so a real MP3 (`audio/mpeg`) saved as `t-rex-roar.mp4` and
a Windows installer (via the yt-dlp fallback) saved as `7z2408.mp4` (audit's
live repros). The old test `output_path_uses_extension_for_format` locked
the bug in. **Fix:** the caller's extension is now provisional; the engine
finalizes it from the actual content and `DownloadEngine::download` returns
the real saved path. Native path: probe `Content-Type` → mapped extension
(`audio/mpeg`→`mp3`, `audio/mp4`→`m4a`, `video/webm`→`webm`, …), falling
back to the redirect-resolved URL path's extension for
`application/octet-stream`, else the caller's extension stands. yt-dlp path:
the literal `-o <title>.mp4` became `-o <title>.%(ext)s` so yt-dlp names the
file by its real container, and the file it actually wrote is adopted.
In-flight artifacts (`.partN`, resume sidecar) stay keyed to the provisional
name — #36 cleanup and the F-DL-003 identity guard are untouched; only the
final rename (the #37 temp→rename on the simple path, a post-merge rename on
the segmented path, best-effort) adopts the corrected name. I-8's non-media
guard is unchanged. Regression tests:
`test_simple_download_audio_mpeg_saves_as_mp3`,
`test_simple_download_octet_stream_uses_url_extension`,
`test_segmented_download_adopts_url_extension_for_octet_stream`,
`test_content_derived_output_path_priority`,
`test_ytdlp_output_template_swaps_extension`, and the upgraded
`output_path_extension_is_provisional_only`. Source: master audit
2026-07-01/02, finding 3.

### B-GUI-001 — GUI YouTube downloads dead: unimplemented native stub broke `get_direct_url` · closed (PR open) · SMALL
Pasting a YouTube URL in the GUI showed "Extracting…" then nothing — no
downloads-panel row, no queue task, no history entry, reproducibly — while the
same URL downloaded fine via CLI. Root cause (live-diagnosed 2026-07-03 on
`babe8e0`): the GUI actor registered the **unimplemented**
`NativeYoutubeExtractor` stub in its hybrid registry (`actor.rs`), and while
`HybridExtractor::extract_info` falls back to yt-dlp when the stub errors,
`get_direct_url` had **no fallback** (`hybrid.rs`) — so extraction succeeded,
the GUI sent `StartDownload`, and `get_download_url` always died on the stub's
`Err("Native extraction not implemented yet")`. The failure was fully silent:
both error exits in `handle_start_download` sent `BackendEvent::Error`
(status-bar text only) with no log line, the #47 warn only covers the
extraction leg, and the stub's `get_direct_url` (unlike its `extract_info`)
logs nothing. Not cookies (settings were empty; cookie config is opt-in,
default `None`) and not yt-dlp (the identical command succeeded in 6.5s).
**Fix:** the GUI now builds its `HybridExtractor` with an **empty native
registry**, exactly like the proven CLI path (`cli.rs`) — re-register the
native extractor only once it actually extracts; `HybridExtractor::
get_direct_url` gained the same fallback-on-error retry `extract_info` has
(defense in depth for any future native extractor); and both
`handle_start_download` error exits now `warn!` with url + error (#47 style),
closing the observability gap. Verified end-to-end at the actor level under an
isolated HOME: `ExtractInfo` → `ExtractionCompleted(Ok)` → `StartDownload` →
queue task created → segmented native download of the resolved direct URL →
31 MB file landed + history row persisted. Source: interactive GUI test
session, 2026-07-03.

### B-GUI-002 — Non-Latin titles render as tofu (□): Basic shaping blocks font fallback · closed (PR open) · SMALL
Regression from F-GUI-002/#45: bundling Geist + Geist Mono (both Latin-only)
and making Geist the `default_font` turned every Arabic/CJK/emoji video title
into □ boxes. Root cause verified against the vendored sources: iced 0.12.3
defaults every `Text` widget to `Shaping::Basic`
(`iced_core-0.12.3/src/widget/text.rs:51`), and cosmic-text 0.10.0's Basic
path (`shape_skip`, `shape.rs`) maps all chars through the **first** matched
font's charmap only — missing chars become glyph 0 (tofu), with no fallback
and no Arabic joining/RTL. The system fonts ARE in the font database
(`FontSystem::new_with_fonts` → `db.load_system_fonts()`), so
`Shaping::Advanced` (`shape_run`) already resolves missing glyphs per-script
via platform lists (macOS Geeza Pro/PingFang/Hiragino/Apple Color Emoji,
equivalents on Windows/Linux). **Fix:** `theme::SHAPING_CONTENT`
(= `Shaping::Advanced`) applied to every content-derived text site — titles
(`download_item.rs`, `history_item.rs`), error messages (incl. the ⚠/✕/💡
prefixes Geist also lacks), output path, clipboard-detected URL, history load
error. Fonts unchanged: Geist stays first in the chain, Geist Mono keeps the
numeric data. UI chrome stays on the cheaper Basic default. Known limitation:
`TextInput` in iced 0.12 exposes no shaping option, so non-ASCII typed into
the URL/path inputs can still tofu (revisit on the iced upgrade). Final
acceptance is the maintainer's visual check of an Arabic/CJK title.

### B-DL-008 — yt-dlp fallback retried the dead direct URL instead of the page URL · closed (PR open) · SMALL
Found live during the #48 GUI acceptance run (2026-07-03, `6ba62e8`): a TikTok
download failed with "yt-dlp download failed" even though yt-dlp supports
TikTok. The queue path hands the engine the extractor-**resolved direct URL**
(`actor.rs` stores it in `updated_format.url`; `manager.rs` passes
`task.format.url` to `engine.download()`), and sites with signed/session-bound
media URLs (TikTok; YouTube DASH behaves the same) 403 a fresh client — the
probe 403'd, the engine fell back to `download_via_ytdlp`, and yt-dlp's
`[generic]` extractor got the **same dead direct URL** and 403'd identically.
The `engine.rs` comment "yt-dlp runs on the page URL itself" was only true for
the CLI path, whose `download()` input IS the page URL. Control cases from the
same session: YouTube 360p progressive and a Facebook video probed fine and
downloaded natively. **Fix:** new `PageFallback { page_url, format_spec }`
carries the original page URL + a yt-dlp `-f` spec reproducing the chosen
format (`{id}+bestaudio/{id}/best` for DASH-split video-only, `{id}/best`
otherwise); `engine.download_with_fallback()` routes both yt-dlp exits (probe
failure, non-media Content-Type) through it, `download()` delegates with
`None` so the CLI path is byte-identical; the queue path builds the fallback
from `task.video_info.url` + `task.format`. `YtDlpOptions.format_spec` is the
verbatim `-f` override (outranks `quality`; `audio_only` still wins). Unit
tests cover the selector precedence, both `PageFallback` spec shapes, and the
fallback-target routing. Source: interactive GUI acceptance session,
2026-07-03.

### B-GUI-003 — Quality selector ignored: every GUI download got max resolution · closed (PR open) · SMALL-MEDIUM
Reported by the maintainer, verified at `0d53329`: the dropdown stored the
choice correctly (`app.rs` `QualityChanged` → `VideoQuality::Specific("480")`)
but it never travelled — the auto-start path sent `StartDownload` with
`format_id: None` and no quality, and `select_format(…, None)` picked max
resolution unconditionally (`max_by_key(width*height)`). Three sibling leaks:
the dropdown *displayed* `Specific(_)` as "Custom" (matches no pick_list
option, renders blank); save flattened `Specific(_)` to `"Custom"`; load
mapped anything but Best/Worst to Best — so the choice also silently reverted
across restarts. **Fix:** `StartDownload` carries `quality: VideoQuality`;
`select_format` honours it — `Best` byte-identical to the old behaviour
(progressive-first, DASH/direct fallback), `Specific(h)` picks the best
format with `height <= h` across all formats (progressive preferred at equal
resolution; nothing under the cap → nearest above; heightless direct files
still selectable), `Worst` picks the smallest with a video track. The choice
travels as a concrete format id, so the native engine downloads its resolved
URL and the B-DL-008 `PageFallback` reproduces it on the yt-dlp path —
no engine changes. Display renders `Specific(h)` as "{h}p"; persistence
round-trips the height (legacy `"Custom"` rows still load as Best).
Acceptance (real runs, isolated HOME, same YouTube video):
480→854×480, 720→1280×720, 1080→1920×1080 by ffprobe; TikTok/Facebook
downloads still succeed. Unit tests cover the cap, tie-preference, nearest-
above, heightless, Worst-not-audio, id-outranks-quality, and the settings
round-trip; `tests/quality_acceptance.rs` (`#[ignore]`, real network) encodes
the acceptance. Known limitation, pre-existing and unchanged: `Best` still
means "best progressive", so YouTube `Best` yields 360p (its only progressive
format) while `Specific(1080)` yields 1080p — filed as an adjacent
observation, not fixed here. Source: maintainer bug report + fix session,
2026-07-03.

### B-GUI-004 — "Best Available" gave 360p on YouTube; video-only picks downloaded silent · closed (PR open) · SMALL
The B-GUI-003 known limitation, promoted to a fix: `select_format`'s `Best`
arm preferred the best *progressive* (video+audio) format, and YouTube serves
no progressive above 360p (everything higher is DASH-split) — so the DEFAULT
quality delivered 360p while `Specific(1080)` delivered real 1080p. **Second
finding, live at `f14acaa` during this fix's acceptance:** the DASH merge
believed to make video-only picks whole (`PageFallback`'s
`{id}+bestaudio/{id}/best`) only runs when the native probe FAILS — TikTok's
session-bound URLs do fail it, but YouTube's IP-bound direct URLs probe fine
from the extracting machine, so the native engine downloaded the lone video
stream: at `f14acaa`, `Specific(1080)` produced a SILENT 1920×1080 file
(ffprobe: av1 video, no audio stream). B-GUI-003's acceptance had only
compared heights. **Fix (both, `actor.rs` only):** (1) the `Best` arm now
selects the highest-resolution format across ALL formats — `Specific` with no
height cap, mirroring yt-dlp's default `bv*+ba/b`; progressive still wins
ties, heightless direct files / audio-only formats (area 0) stay pickable —
never an error where the old arm succeeded. Deliberate behaviour change; the
unit tests pinning best-progressive were updated. (2) `get_download_url`
returns the PAGE URL for a video-only pick (the same move as its HLS branch),
so the engine's probe sees HTML and routes to yt-dlp, where the existing
`PageFallback` spec downloads video+audio and ffmpeg merges them — no engine
or queue changes. Acceptance (real isolated runs, ffprobe on each): YouTube
Best → 3840×1620 (the video's true max) WITH opus audio, yt-dlp `-f
401+bestaudio/401/best` in the log; 480/720/1080 → exact heights, now WITH
audio; TikTok Best → 1080×1920 + aac via its combined format (no forced
split); Facebook Best → 720p + aac on the native path; a direct `.mp3` and a
direct `.mp4` still take the native path (probed `audio/mpeg` / `video/mp4`).
ffmpeg (a documented prerequisite) performs the merges. Source: maintainer
report + fix session, 2026-07-03.

### B-DL-009 — .app + cookies: no JS runtime → zero formats, flattened to the generic error · closed (PR open) · SMALL
Diagnosed read-only 2026-07-04 on the installed 0.9.0 `.app`: with the GUI's
persisted `cookies_from_browser=chrome`, every YouTube extraction failed as
"Unable to process this URL. Please try a different video", while terminal
runs worked. Root cause is a three-factor combination, NOT a missing bundled
yt-dlp (that was found, unquarantined, and executable — a full no-PATH
`env -i` download succeeded): (1) the GUI applies the persisted cookie source
to every extraction (`actor.rs`), unlike the CLI (flags only); (2) with
cookies, yt-dlp (2026.06.09) uses YouTube's authenticated web client, whose
formats need a JS runtime for the n-challenge — Finder PATH has no node/deno
(they live in `~/.nvm`/`~/.deno`), so yt-dlp reported "n challenge solving
failed … Only images are available" → `ERROR: Requested format is not
available` at `--dump-json` time; (3) `make_error_user_friendly` matched
"unavailable" but not "not available" (and "timeout" but not "timed out"), so
the real error flattened to the generic fallback. **Fix (two halves):** the
.app build (`scripts/build-macos-app.sh`, PR #55 branch) now bundles Deno
into `Contents/Resources/bin/` — the launcher's PATH-prepend makes it visible
to both yt-dlp and `depcheck::has_js_runtime()`, completing the self-contained
bundle (yt-dlp + ffmpeg/ffprobe + JS runtime); and `error.rs` adds a
format-specific arm ("format" + "not available" → a no-downloadable-formats
message naming the JS-runtime/cookies angle, checked before the generic
not-available arm) plus "timed out" alongside "timeout" and plain "not
available" alongside "unavailable", unit-tested. Verified against the exact
failing condition: bundled yt-dlp + `--cookies-from-browser chrome` +
Finder-equivalent PATH fails at `37d2a7d` and succeeds with only deno added.
Source: maintainer report + diagnosis session, 2026-07-04.

### B-PKG-001 — .app menu bar read "rustloader-bin"; shell launcher replaced by in-binary PATH setup · closed (PR open) · SMALL
The universal .app (#58) pointed `CFBundleExecutable` at a shell launcher
(`Contents/MacOS/rustloader`) that prepended `Resources/bin` to PATH and
exec'd `rustloader-bin`; macOS derives the app-menu title from the process
name, so the menu bar read "About/Quit **rustloader-bin**". The script-as-
main-executable shape was also SIGNING.md's known notarization risk. **Fix:**
the launcher's PATH logic moved into `main.rs::setup_bundled_tools_path()` —
the first statement in `main()`, before any PATH read or subprocess spawn: if
`platform::bundled_bin_dir()` finds `Contents/Resources/bin` next to the
executable (new helper, same bundle detection as `ytdlp_path`), it is
prepended to PATH, with the launcher's `${PATH:-/usr/bin:/bin:/usr/sbin:/sbin}`
fallback preserved for no-environment launches (keeps `/usr/bin/security`
reachable for Chrome cookie decryption). Outside a bundle the helper returns
`None` and startup is untouched (dev/CLI/Linux/Windows no-op, unit-tested).
`scripts/build-macos-app.sh` now installs the Rust binary directly as
`Contents/MacOS/Rustloader` (capital R — the process name is the menu title)
and `CFBundleExecutable=Rustloader`; the launcher heredoc is gone. SIGNING.md
updated (all-Mach-O bundle; the shell-launcher caveat is resolved).
Source: maintainer report, 2026-07-05.

### B-GUI-005 — "Format" control was a dead static "MP4" label · closed (PR open) · MEDIUM
The main view's Format tag was hardcoded text (`main_view.rs`, "static for
now"); nothing about container/format reached the download, so files kept
yt-dlp's native container — YouTube "Best" delivered AV1/Opus in `.webm`
under an "MP4" label. **Fix:** a real `OutputFormat` selector
(`utils/config.rs`): `Best` (default, "Original (Best)" — byte-identical
no-conversion behaviour), video containers MP4/WebM/MKV mapping to yt-dlp
`--remux-video <ext>` (lossless container change, flag verified against the
bundled 2026.06.09), and audio MP3/M4A/Opus/FLAC/WAV mapping to the engine's
existing `-x --audio-format` path. GUI: a `pick_list` mirroring the Quality
selector, persisted in the settings table (`output_format` key; unknown
values load as Best), plus a hint line stating the trade-off (remux is
lossless; an impossible remux keeps the original container). Threading:
`StartDownload` → `DownloadTask` → `QueueEvent::TaskAdded`
(`#[serde(default)]`, so pre-existing event-log lines rehydrate as Best —
I-6 untouched) → `download_with_fallback(output_format)`. A non-Best choice
routes via the page URL (the B-GUI-004 move) so the yt-dlp path performs the
ffmpeg post-step — the native path can't convert. Remux failures
(Postprocessing error + file on disk) keep the original container instead of
failing the download; audio post-failures still fail. The engine-shared
`YtDlpOptions` is not mutated: the choice applies per invocation in
`download_via_ytdlp` (Arc-shared engine, same rule as `format_spec`). CLI
surface unchanged. Unit tests: label/key round-trip, one-action-per-variant,
`--remux-video` emission (suppressed under `-x`), remux-failure keep-original
(stub yt-dlp), non-remux post-failure still fails. Known limitation, stated
in the UI hint: "MP4 + Best" on YouTube remuxes the AV1/VP9 best streams
into MP4 rather than filtering to native-H.264 MP4 (which caps at ~1080p);
WebM cannot hold H.264 sources, which is exactly the keep-original case.
Source: maintainer report (webm file under an "MP4" label), 2026-07-05.

## P2

### F-DL-001 — Shape A: use aria2c as yt-dlp's external downloader · closed (opt-in) · SMALL (XS)
Add `--downloader aria2c` to `build_ytdlp_args` when an **external** `aria2c` is
detected (mirror `find_ytdlp` detection; do NOT bundle — aria2 is GPL-2.0, see
`adr/0002`). Gated on B-DOC-001 (license posture); landed after it.
Source: internal audit 2026-06-30.

### B-DL-010 — Engine flattened yt-dlp download failures to "yt-dlp download failed" · closed (PR open) · SMALL
Found during B-DL-009 verification (B-DL-009 is tracked on the PR #56
branch): `download_via_ytdlp` (`engine.rs`) returned
`Err(anyhow!("yt-dlp download failed"))` on a non-zero yt-dlp exit,
discarding the `ERROR:` stderr line its own reader task had already captured,
logged, and sent as a `Failed` progress event. Downstream the CLI runs
`make_error_user_friendly` on that flattened string (`cli.rs`, B-DL-007), so
a download-stage yt-dlp failure could only ever surface as the generic
"Unable to process this URL" — the detailed patterns added in B-DL-009 never
saw the real text. **Fix:** the stderr reader task now returns the detected
`ERROR:` line; the failure arm carries it in both the terminal `Failed`
progress event (I-3 contract unchanged — same event, better detail) and the
returned `Err`, falling back to "yt-dlp download failed (no error output
captured)" when yt-dlp exits non-zero without printing one. Test seam: the
spawned program name is a `DownloadEngine` field (`"yt-dlp"` everywhere;
`#[cfg(test)]` override), so the unix-gated regression test
`test_ytdlp_failure_carries_stderr_error_line` drives the real process path
with a stub script — no PATH mutation. Source: B-DL-009 fix session,
2026-07-05.

**Correction (2026-07-01 implementation) — the progress-contract assumption
above was wrong, verified empirically, not assumed:** live-smoke-tested
`yt-dlp --downloader aria2c` against both an HLS stream and a direct HTTP file,
and read yt-dlp's own `downloader/external.py` source. Two findings:
1. **aria2c never engages for HLS/DASH at all** —
   `Aria2cFD.SUPPORTED_PROTOCOLS = ('http', 'https', 'ftp', 'ftps')` in yt-dlp's
   source; `m3u8`/`dash` aren't in that list, so yt-dlp silently falls back to
   its native `hlsnative` downloader regardless of the flag. Confirmed live: a
   `--downloader aria2c` run against an HLS test stream produced
   byte-identical `[hlsnative]`-tagged log output to a run without the flag —
   i.e. **zero benefit for `download_via_ytdlp`'s primary use case** (HLS/DASH
   fallback).
2. **Where aria2c *does* engage (plain http/https/ftp), progress breaks.**
   yt-dlp's `ExternalFD.real_download()` calls its progress hook exactly
   **once, on completion** — not incrementally during the transfer. Live-smoke
   confirmed: a direct-HTTP-file run with `--downloader aria2c` printed
   aria2c's own raw progress format (`[#10ff12 ...]`) throughout the transfer,
   and only the very last line matched `parse_yt_dlp_progress`'s expected
   `[download] X% of Y at Z` shape (the 100%-at-completion line). The
   intermediate aria2c-format lines partially misparse (a coincidental digits-
   before-`%` match extracts a plausible-looking percentage, but `total_bytes`
   parses to `0`, which `DownloadProgress::percentage()` clamps to `0%`) — net
   effect: the progress bar sits frozen at 0% for the whole transfer, then
   jumps to 100%. This is a real I-3 regression for the one case the flag
   would actually change anything.

**Fix landed (PR [#31](https://github.com/ibra2000sd/rustloader/pull/31),
open, not yet merged):** implemented as **opt-in, default off**
(`YtDlpOptions::use_aria2c: bool`, defaults `false` via `derive(Default)`).
`find_aria2c()` (`extractor/ytdlp.rs`, mirrors `find_ytdlp`/
`find_in_common_paths`, deliberately **without** `find_ytdlp`'s
bundled/adjacent-to-executable check — I-9/ADR-0002) detects an external
aria2c; `build_ytdlp_args` takes the caller's already-resolved
`aria2c_available: bool` and only then adds `--downloader aria2c`. No CLI/GUI
toggle is wired up in this PR (nothing currently sets `use_aria2c: true`), so
this PR changes nothing by default — verified via `cargo run -- <url>
--dry-run`, byte-identical args to before. Exposing it as a real opt-in
(CLI flag or GUI setting) is a follow-up, once/if the progress-hook gap above
is separately addressed (or accepted as a documented tradeoff for that
narrow case).

**F-DL-001b — enable path (PR
[#33](https://github.com/ibra2000sd/rustloader/pull/33), open, not yet
merged):** added the actual opt-in: `Cli::experimental_aria2c` (CLI flag
`--experimental-aria2c`, default `false`), threaded to
`YtDlpOptions::use_aria2c` in `to_ytdlp_options()`. Help text labels it
`EXPERIMENTAL` up front and states the progress-freeze caveat from the
correction above verbatim, so turning it on is a conscious, informed choice,
not a casual toggle. No GUI checkbox added — `gui/app.rs` has no existing
settings-UI widgets (checkboxes/toggles) to attach a "advanced/experimental"
option to today, and the task explicitly discouraged a prominent toggle;
adding one properly (its own advanced-settings area, non-prominent, labelled)
would be a materially larger change than "wire the CLI flag." Left as an
explicit follow-up. Absent the flag, `build_ytdlp_args`'s output is verified
byte-identical to before (`cargo run -- <url> --dry-run`, no `--downloader`
in the args); with the flag and a real `aria2c` installed, the same command
shows `--downloader aria2c`.

### F-DL-003 — Byte-level resume + checkpoint persistence (native engine) · closed (Shape 2) · MEDIUM-LARGE
**Correction (2026-07-01 spike):** the previous framing of this item — that the
`download_segments` SQLite table is "already written/read in
`database/operations.rs`" and that resume is therefore largely a DB wire-up —
was stale/inaccurate. A read-only spike verified `save_segment`/`get_segments`/
`save_download`/`get_download`/`get_all_downloads`/`get_downloads_by_status`/
`delete_download` have **zero callers anywhere outside `database/operations.rs`
itself**; the table is fully dead, not partially wired. The spike also found
that #28/#29 already made cross-session resume *happen* as an unintentional
side effect (deterministic `calculate_segments`, no `.partN` cleanup on pause/
cancel/app-close, `output_path`/URL preserved via the in-memory task or the
`EventLog`) — but with **zero validation** that the on-disk parts belong to the
current plan, which is a latent silent-corruption bug, not a missing feature.
See the spike report (session transcript, 2026-07-01) for full evidence.

**Fix landed (Shape 2 — sidecar identity guard, PR
[#30](https://github.com/ibra2000sd/rustloader/pull/30), merged `f51dfad`,
2026-07-01):** a small `<output>.rustloader-resume` sidecar records
`{url_hash, file_size, segment_count}` before segment downloads start. On
every `download()` call, an existing `.partN` set is only trusted if the
sidecar matches the current identity *and* `enable_resume` is `true`;
otherwise (mismatch, missing sidecar with parts present, or resume disabled)
the parts are discarded and the segment loop starts clean. This closes the
two corruption paths: a segment-count preference change between sessions, and
a different download reusing the same `output_path`. `enable_resume` finally
gates real behavior instead of being a dead, always-on flag.

**Deliberately NOT done here (spinoffs, separate items):**
- **Orphaned `.partN` cleanup on cancel/remove** — `pause_task`/`cancel_task`/
  `remove_task` (`queue/manager.rs`) never call `cleanup_segments`, so
  cancelled downloads leave parts on disk indefinitely. The identity guard
  makes this *safe* (a mismatch/foreign check would clean them up on the next
  attempt at that path), but the litter itself is unaddressed. **Filed and
  done as `B-DL-002` below.**
- **Shape 3 / DB-backed persistence** — using `downloads`/`download_segments`
  to store the plan instead of (or in addition to) the filesystem sidecar
  remains a legitimate future direction (would also unlock download history/
  resume across a moved output path), but is out of scope for this fix. The
  `downloads` half (history, not resume) is now `F-HIST-001` below;
  `download_segments`-backed resume remains unaddressed and out of scope
  there too — the sidecar still owns resume.
Source: internal audit 2026-06-30; F-DL-003 spike 2026-07-01.

### B-DL-002 — Orphaned `.partN` + resume sidecar left behind on cancel/remove · closed (PR open) · SMALL
The F-DL-003 hygiene spinoff (see the "Deliberately NOT done" list above):
`cleanup_segments` ran only after a successful merge (`engine.rs`), so
`cancel_task`/`remove_task` left the `.partN` files and the
`<output>.rustloader-resume` sidecar on disk indefinitely — safe (the sidecar
identity guard prevents corruption from stale parts) but litter. **Fix (PR
[#36](https://github.com/ibra2000sd/rustloader/pull/36), open, not yet
merged):** a private best-effort `cleanup_task_artifacts` helper in
`queue/manager.rs` removes the sidecar (via `resume_guard`'s
`sidecar_path`/`remove_sidecar`) and every `<file_name>.part<digits>` file in
the output's directory (a strict digit-suffix scan — the segment count isn't
known at the queue layer). Called from `cancel_task` and `remove_task` only,
after the locks are released; failures are logged, never propagated.
`pause_task` deliberately does NOT clean up — parts + sidecar must survive
pause or cross-session resume (F-DL-003/#30) breaks; `clear_completed` needs
nothing because the engine already removes both at merge time
(`engine.rs`). Regression tests in `tests/orphan_cleanup_test.rs`: cancel
and remove delete the artifacts (decoys untouched), and — the load-bearing
guard — pause keeps them.
Source: F-DL-003 spinoff, 2026-07-01; implemented 2026-07-02.

### F-HIST-001 — Shape-3 PR-1: persist download history to the `downloads` table · closed (headless) · MEDIUM-LARGE
The `downloads` table (and its CRUD — `save_download`/`get_download`/
`get_all_downloads`/`get_downloads_by_status`/`delete_download`) has been dead
since it was first defined — zero callers anywhere outside
`database/operations.rs` itself (confirmed by the F-DL-003 spike, re-confirmed
at this item's own HEAD). This wires it into the live download lifecycle as a
durable **history** (survives an app restart), separate from — and not a
replacement for — the sidecar-based resume mechanism (#30) or the EventLog's
live-queue rehydrate.

**Design decisions (see PR
[#34](https://github.com/ibra2000sd/rustloader/pull/34) description for full
detail):**
- **Injection:** `gui/app.rs` already builds one `DatabaseManager` (used today
  only for the `settings` table); `BackendActor::new` now takes an
  `Arc<DatabaseManager>` — the SAME instance, cloned via `Arc::clone`, not a
  second pool/file — and stores it. `QueueManager` itself is untouched.
- **Identity:** `downloads.id` = the queue task ID
  (`Uuid::new_v4().to_string()`, generated in `handle_start_download`) — the
  same ID `EventLog`/`DownloadTask.id` already use, so a history row and a
  live queue task reconcile 1:1 by construction.
- **EventLog coherence:** `QueueManager`/`EventLog` remain the sole runtime
  authority for a task's live state (I-4 unchanged — `queue/manager.rs` and
  `queue/events.rs` have zero diff in this PR). The `downloads` table is a
  best-effort, derived, write-only *projection* of that authority: one row is
  inserted (status `Queued`) right after a successful `queue_manager.add_task`
  in `handle_start_download`, and updated (same row, `INSERT OR REPLACE`
  keyed by id) on every subsequent status transition, detected by the
  existing `monitor_loop` polling diff (`backend/actor.rs`) that already
  drove the GUI's `TaskStatusUpdated` event — no new detection mechanism, no
  second lock/authority. Removing a task from the live queue (cancel/remove)
  does **not** delete its history row — history is meant to outlive the live
  queue entry, that's the point of a persistent history.
- **`download_segments` stays dead** — not wired, not touched. Resume is
  still exclusively the `.rustloader-resume` sidecar's job.

**Tests:** `database/operations.rs` gained two regression tests —
`download_history_survives_reopening_the_database` (writes rows, drops the
pool, opens a brand-new pool against the same file, reads them back via
`get_all_downloads` with correct status/fields — the literal "survives a
simulated restart" acceptance bar) and
`status_transitions_update_in_place_not_duplicate` (three transitions of one
task id via `save_download` leave exactly one row, not three, with the final
status/`completed_at` and the original `created_at` preserved). Two pure unit
tests for the new `task_status_db_fields` mapping helper (in
`backend/actor.rs`) cover every `TaskStatus` variant, including that only
terminal states set `completed_at` and that `Failed`'s message carries
through.

**Headless in this PR — no GUI history list** (that's `F-HIST-002` below);
`BackendActor::download_history()` is a plain accessor + a startup log line
proving the data is live and durable, with nothing rendering it yet.

### F-HIST-002 — GUI download-history list (Shape-3 PR-2) · closed · MEDIUM
Render download history (`get_all_downloads()`/`delete_download()`, added by
`F-HIST-001`) in the GUI — a history view separate from the live queue list,
showing past downloads (including ones cleared from the active queue) with
their final status.

**Fix (PR [#35](https://github.com/ibra2000sd/rustloader/pull/35), open, not
yet merged):**
- **New `View::History`** — a third sidebar entry (alongside Downloads/
  Settings), matching the existing `settings_view`-style free-function view
  pattern (`src/gui/views/history_view.rs`, `src/gui/components/
  history_item.rs`). Lists persisted downloads newest-first (title, falling
  back to URL when empty; status; output path; file size or an explicit
  "Unknown size"; the completed/created timestamp), with a distinct
  loading/error/empty state.
- **Data access — direct, not routed through `BackendActor`:** `gui/app.rs`
  already holds the exact same `Arc<DatabaseManager>` the actor uses (#34);
  the History view reads/writes it directly via `Command::perform`, the same
  async pattern already established for Settings save/load. A
  `BackendCommand::GetHistory`/`BackendEvent::History` round-trip through the
  actor's channel would only add indirection with no benefit, since the GUI
  can already reach the same database the actor does.
- **Remove from history** deletes the DB record only (`delete_download`) —
  never the downloaded file — with an explicit label to that effect; optimistic
  local removal, reconciled by a reload on failure.
- **Show in Folder** reuses the exact `open::that(...)` call already shipped
  for the live queue's `OpenDownloadFolder` (`open` crate, already a
  dependency — no new one added); same detached, non-blocking, fire-and-forget
  behavior, just pointed at a `DownloadRecord`'s `output_path` instead of an
  active `DownloadTaskUI`'s.
- **Auto-refresh:** the existing status-diff logic in `BackendActor`'s
  `monitor_loop` already emits `DownloadCompleted`/`DownloadFailed`/
  `TaskStatusUpdated`; when one of those signals a terminal state AND the
  History view is the one currently open, the GUI reloads history — so a
  visible history list doesn't go stale while the user is looking at it,
  without polling.
- Re-download / open-file from history are explicit fast-follows, not in this
  PR.

No persistence/engine/queue/sidecar changes — `src/queue`/`src/downloader`
have zero diff; `database/operations.rs`'s only change is new tests (no new
or modified CRUD methods — `get_all_downloads`/`delete_download` already
existed from `F-HIST-001`). `download_segments` remains untouched/dead.

### B-DOC-002 — KNOWN_ISSUES.md content is stale · closed · SMALL
`B-DOC-001` fixed only the title's version stamp (now "v0.8.1"); the body was
still written around v0.1.1 and predated the whole download-reliability arc
(#28/#29/#30/#31). **Fix (PR [#32](https://github.com/ibra2000sd/rustloader/pull/32),
open, not yet merged):** rewrote the body against verified current-HEAD
evidence — resume scope (segmented-only, sidecar-guarded per F-DL-003;
`download_simple` and the yt-dlp/HLS path still don't resume), orphaned
`.partN` files on cancel (the F-DL-003 spinoff), aria2c's opt-in/not-yet-exposed
status (F-DL-001), the real cross-platform CI/release picture (builds+tests
pass on all 3 OSes; Windows/Linux release still "planned" per ROADMAP), and a
re-verified dependency-warning list (`cargo audit`: `instant`/`paste`/
`ttf-parser` unmaintained, `lru`/`memmap2` unsound, all transitive via `iced`).
Dropped two claims that no longer held: "82→15-20 compiler warnings" (a fresh
`cargo build` shows zero warnings from the crate's own code today) and
"limited unit test coverage" (186 tests pass across unit/integration/
persistence/stress suites). Added a "Recently Resolved (v0.8.x)" table for the
F-DL-002/B-DL-001/F-DL-003 fixes. Docs-only; no Rust source touched.
Source: internal audit 2026-06-30.

## P3 / later

### F-EXT-001 — Browser-extension integration (extension → local bridge) · Phases 1–2 shipped (v0.11.0, tagged 2026-07-06) · design-complete
IDM-style browser extension hands a URL (+ page cookies/headers + quality/
format) to the running rustloader. Design spike **complete 2026-07-05**
(base `f6de70a`): recommended bridge is a **loopback-only HTTP server inside
the app + pairing token** (native messaging rejected: rustloader has no IPC a
stdio host could forward into, so that path degenerates into building the
same server *plus* per-browser host manifests). `rustloader://` scheme and
single-instance handling deferred to a late phase (winit ≤0.30 lacks macOS
`application:openURLs:`). Phase 1 = bridge + Chrome MV3 context-menu
extension, app-running-only. Full design, protocol, security model, and
phased plan: [`docs/browser-integration-design.md`](../browser-integration-design.md).
This is the non-MITM complement to F-EXTRACT-001 and the CHANGELOG's
"Browser extension integration (v1.0.0)" plan.
**Phase 1 built (PR open, 2026-07-05):** `src/bridge/` (loopback-only
hand-rolled HTTP server, ports 46150–46154, 128-bit token with constant-time
compare, Host-header check, 401/403/413/422 paths, Netscape cookie-file
writer → `CookieConfig{file}` per I-7), OFF-by-default Settings toggle +
token UI, `ExtractInfo` gained an optional per-request `cookies_file`, and
`extension/chrome/` (MV3: context menu + cookies + bridge client + pairing
options page; no sniffer yet). Verified end-to-end with a real
`POST /api/v1/download` (with cookies) → extraction → download with audio
(ffprobe: h264+aac). Phase-1 limit: bridge cookies apply to extraction; the
yt-dlp *download* path still uses settings-derived cookies (per-task engine
cookies would touch queue/engine internals — a Phase-2 decision).
**Phase 1 shipped-pending-tag (2026-07-06):** the Phase-1 PR merged as **#63**
(`92ba58f` on main); release staging PR **#64** bumps to v0.10.0, ships the
extension as a `rustloader-chrome-extension-v<version>.zip` release asset,
adds the README "Browser integration (beta)" section and `RELEASING.md`, and
carries the outreach draft (`docs/drafts/`). Ships to users when the
maintainer merges #64 and pushes the `v0.10.0` tag. Remaining phases (sniffer,
download-stage cookies, Firefox/Edge) stay open under this item.
**Phase 2 built (PRs open, 2026-07-06; base `61ba62d` = v0.10.0):** two PRs.
**PR #65** (app): the design doc §8.2 single-use ~120 s pairing window —
`PairingState` + `GET /api/v1/pair` (token exactly once while armed, 403
otherwise; foreign-Host requests don't burn the window), Settings **Pair**
button with countdown/delivered indicator, 4 new tests, live curl E2E.
**PR #66** (extension v0.2.0): observe-only `webRequest` sniffer with pure
node-tested classification (`media-filter.js`, 11 tests), per-tab
`storage.session` list + action-badge count, toolbar popup with
quality/`OutputFormat` selection (protocol already carried both — verified
against `DownloadBody`), context menu on video/audio elements, options-page
**Pair automatically**; manifest adds only `webRequest`. Chrome API claims
re-verified against developer.chrome.com 2026-07-06.
**Phase-2 finding (decision pending):** for a bridge-initiated *direct-media*
URL, the download stage never sees the request's cookies — empirically
confirmed in isolation: (a) `get_direct_url` resolves via the settings-cookie
extractor (`actor.rs`), so a cookie-gated direct URL 403s there even though
extraction with the bridge cookie file succeeded; (b) the native engine's
reqwest client sends no cookies at all; (c) the engine's yt-dlp path uses
engine-level settings cookies fixed at startup. Public/URL-tokenized media
(the common sniffed case) works end-to-end today. Fixing cookie-gated media
means per-task cookie plumbing through StartDownload/queue/engine — high
blast radius, deliberately NOT done; options reported to the maintainer.
**First-use findings (2026-07-06, real-world session):** three fixes from the
first non-maintainer use. (1) The extension had no icons (no `icons` key, no
`action.default_icon` — gray letter tile in Chrome) and (2) pairing was
undiscoverable (left-click opens the MV3 popup; Options hides behind
right-click) — both fixed in **PR #67** (extension v0.2.1: icons derived from
`assets/icons/`, popup footer "⚙ Settings / Pair" + unpaired/unreachable
empty-state text). (3) A bridge-sniffed HLS master from a CDN with a
hostname-mismatched certificate failed in yt-dlp with `[SSL:
CERTIFICATE_VERIFY_FAILED]` — correct default, fixed with a per-download
"Ignore certificate errors (unsafe)" opt-in (**PR #68**: one-shot GUI
checkbox → `StartDownload.insecure_tls` → persisted on the task via
`TaskAdded` `serde(default)`; flagged tasks run an insecure-TLS engine copy —
`--no-check-certificates` on the yt-dlp path, `danger_accept_invalid_certs`
per-task client on the native path; bridge requests never set it).
**Follow-ups (open):** an extension-side passthrough of the TLS opt-in needs
its own design (a webpage-adjacent surface auto-requesting insecure TLS is a
different threat model); a TLS-aware "Retry ignoring certificate errors"
affordance on Failed cards would need a new event variant to persist the
flag mutation (today: Reset Task + tick the checkbox); extraction-stage TLS
failures are not covered by the flag (it rides StartDownload, after
extraction succeeds).
**In-page overlay — decision recorded (2026-07-06, design base `f6dc559`,
verdict base `a0a45ea`):** an IDM-style floating download cue on the page
itself is NOT part of the phased plan; it would be the extension's first
`content_scripts` injection into arbitrary pages (threat-model +
store-review delta). A decision doc —
[`docs/browser-integration-overlay-design.md`](../browser-integration-overlay-design.md)
— analyses the delta (isolated world, token-never-in-content-script rule, CWS
"sensitive execution permissions" / AMO "unexpected changes to web content"
policies, fetched 2026-07-06) and three placement strategies; recommends a
single fixed-corner affordance gated on sniffer detections (strategy b),
prototyped OFF-by-default behind an `overlay_enabled` option via dynamic
`chrome.scripting` registration (nothing injected while off), removable in
one revert, and NOT store-shipped unless promoted. Kill/promote criteria in
the doc §7. **Verdict (2026-07-06): the on-player button (strategy a) was
investigated empirically and found infeasible — 0 of 13 detections across 5
real sites could be identity-mapped to a visible player (`blob:`/MSE srcs
everywhere; cross-origin SecurityError on the maintainer's target sites).
The corner pill (b) is the deliberate ceiling. Evidence:
[`docs/spike-overlay-a-findings.md`](../spike-overlay-a-findings.md) — not
to be re-litigated without evidence of a DIRECT-grading site population.**
**Status roll-up (2026-07-06): v0.11.0 tagged (`f4c7834`) and released,
shipping Phase 1 (v0.10.0) + Phase 2 (sniffer/popup/auto-pair, #65/#66) +
extension icons/pairing link (#67) + the per-download insecure-TLS opt-in
(#68) + the OFF-by-default corner-pill overlay prototype (#70); overlay
strategy (a) investigated and ruled infeasible — evidence:
[`docs/spike-overlay-a-findings.md`](../spike-overlay-a-findings.md). Still
open under this item: Phase 3 (Firefox/Edge, Chrome Web Store + AMO
publishing), download-stage cookies for cookie-gated direct media, and the
TLS follow-ups above.**

### F-EXT-002 — No in-app path to the extension: no install guidance, no browser detection · open · MEDIUM
First-use gap surfaced by the 2026-07-06 real-world session — an unbuilt
feature, not a regression. A new v0.11.0 user gets no in-app route to the
browser extension: verified at `f4c7834`, `src/` contains no
extension-install or onboarding code (every "install" string concerns
yt-dlp/deno/aria2c — `main.rs:137-139`, `utils/depcheck.rs`), and no
compatible-browser detection or prompt — the only Chrome/browser references
are cookie decryption (`utils/cookies.rs` `SUPPORTED_BROWSERS`, feeding
`--cookies-from-browser`), the bridge itself, and user-agent/update-check
strings. First run says nothing about the extension; the user must find
`extension/chrome/` (or the release-asset zip) on their own and load it
unpacked by hand, and a user with no Chromium browser gets no message at
all. Honest dependency: the extension is not on the Chrome Web Store or AMO
yet, so a real "get the extension" store link — let alone auto-install — is
**impossible today**; the full version of this item is gated on F-EXT-001
Phase 3 (store publishing, `docs/browser-integration-design.md` "Phase 3 —
multi-browser + store"). What's achievable pre-store: an in-app pointer
(e.g. next to the bridge toggle in Settings) linking the release zip +
load-unpacked steps, and optionally a browser-presence hint. Recorded as a
gap; no specific flow is decided.

### F-EXTRACT-001 — Proxy-capture spike (res-downloader style) · open · investigate-first
Exploratory spike for a local-proxy media capture ("any page that plays video",
no extractor). Heavy: requires a system proxy + a local CA certificate in the
trust store (real security/UX surface). **Scope boundary (mandatory):** legitimate
capture only (public content without an extractor, content the user owns, m3u8 the
browser already plays); explicitly **excludes** defeating DRM/content protection.
Reference upstream `putyy/res-downloader` is Apache-2.0 (Go+Wails — port the
approach, not the code). Relates to the CHANGELOG's "Browser extension
integration (v1.0.0)" plan. Decision needed from maintainer before drafting.

**Phase-0 (desk) — COMPLETE, 2026-07-02 (base `9eaee55`):** MITM base = `hudsucker`
(MIT/Apache); `slinger-mitm` **rejected** (GPL-3.0-only, ADR 0002 / I-9); `rcgen`
(MIT/Apache, ECDSA P-256) for the per-install CA. Machine-level prototype (root-CA
install + system-proxy + real-site pinning) **pending a supervised session** — not
run unattended, not fabricated. Findings:
[`docs/ai-os/spikes/F-EXTRACT-001-phase0-findings.md`](spikes/F-EXTRACT-001-phase0-findings.md);
decision record: [`adr/0004-proxy-capture-mitm.md`](adr/0004-proxy-capture-mitm.md)
(Proposed, gated). Entry stays **open** — Phase-0 records go/no-go only.

### B-REL-001 — v0.10.0 universal-dmg build observations (2026-07-06) · open · notes
Four observations from the manual universal-dmg build/verification session
(tag `61ba62d`), none blocking that release. (1) CLI `-f mp4` produced a
`.webm` (yt-dlp merged AV1+Opus and the mp4 preference didn't force a remux)
— worth deciding whether the CLI should imply `--remux-video mp4`. (2) The
dmg's **arm64 slices have never been runtime-tested**: CI's macos-latest
smoke runs on an arm64 runner but builds natively and uses pip yt-dlp — it
never executes the lipo'd binary or the bundled arm64 tools; the build
machine is x86_64 and cannot. (3) `cargo` warns `block v0.1.6` (transitive)
"will be rejected by a future version of Rust". (4) `scripts/build-macos-app.sh`
caches tool downloads in `target/bundle-deps/` and skips the fetch when the
cache exists — a rebuild weeks later silently ships a stale yt-dlp despite
the "latest" URL; proposed fix (not done): version-check or cache-bust the
yt-dlp cache in the script.
**v0.11.0 note (2026-07-06):** the universal dmg for v0.11.0 is not yet
built (the published v0.11.0 release carries per-arch tar.gz/zip + the
extension zip, no dmg) — build it from the `v0.11.0` tag, and observation
(4)'s stale-`bundle-deps`-cache caveat applies to that build.

### B-DL-003 (optional) — Reconsider the 1800s yt-dlp download timeout · open · SMALL
`download_via_ytdlp` is correctly bounded but 30 min is generous; consider
lowering / making it configurable. NOT a bug (it is already bounded).

### B-DL-011 — An app that ends in the instant between yt-dlp's start and its listing leaves it running · closed (PR open) · SMALL
`stop_downloads_at_exit` stopped the process groups on a list. A queue
download's group was listed right after `spawn()` returned
(`download_via_ytdlp`): its id is the child's pid, which is not known before.
An exit, or a SIGTERM, SIGINT or SIGHUP, that fell between the two left
that yt-dlp running with no app. Seen only with a pause forced between the
two (3 s, three runs out of three of
`ending_the_process_stops_its_download_process_groups`, 2026-12-05); not
once in 400 ordinary runs of that test.

Fixed (2026-12-07, `src/downloader/engine.rs`). The yt-dlp lists itself.
- The list is one shared memory mapping (`GROUPS`): a mark that the app is
  ending, and 1023 places. A queue download takes a place before `spawn()`
  (`GroupPlace`).
- The forked yt-dlp, before it is executed (`pre_exec`), makes its group,
  writes it into its place, and then looks at the mark. With the mark set it
  takes its group out of its place again and is never executed; the download
  then frees the place.
- The app's end (`stop_groups`, the same for `atexit` and for the handler of
  the three signals) sets the mark and then kills every group on the list.
  Each side writes before it reads, so whichever comes second sees the
  first: a yt-dlp is on the list when the end reads it, or it sees the mark.
  Nothing waits for another thread, and it does not matter how long a start
  takes; the handler ends the process and never returns into it.
- What the handler and the forked yt-dlp call is, besides atomic loads and
  stores, on the list of calls that sigaction(2) of macOS 13 allows in a
  signal handler: `getpid`, `setpgid`, `kill`, `time`, `_exit`, `fcntl`. `killpg` and
  `poll` are not on that list. To return an error the forked yt-dlp also
  makes an `std::io::Error` from an error number; on a 64-bit target that
  keeps the number in the value itself and allocates nothing (Rust 1.96.0,
  `library/std/src/io/error/repr_bitpacked.rs`). Where `setpgid` failed it
  reads that number from `errno` (`__error`, which the list does not name).
  No alarm is used. Nothing else in `src/` or in `patches/` installs a
  signal handler; tokio's process module has one for SIGCHLD.
- The end goes through the list again and again, with no pause, until no
  group has a process left, for one to two seconds at most (once on Linux).
  One kill of a group does not reach a process that one of the group is
  forking at that instant: macOS notes the group's processes first and then
  signals each one it can still get hold of, and it passes over one that is
  still being made (`pgrp_iterate` and `proc_find` in `kern_proc.c` of
  xnu-8796.141.3). A group stays on the list while the app is ending; the
  download whose yt-dlp the end has just stopped would otherwise give its
  place back between two passes.
- An end that has found nobody left marks that, and no later end goes
  through the list. A signal can come long after a normal exit has stopped
  the groups, while that exit hangs somewhere else, and the ids on the list
  may be other groups' by then. An end that gave up after its seconds
  leaves no such mark, and a later one tries again.
- In a process that is not the app the exit handler does nothing, and the
  signal handler only ends that process: neither sets the mark or stops a
  group. A copy of the app that something forks has both handlers and the
  shared list. Its exit would have marked the app as ending for good, and
  every queue download after that would wait and never start. Outside the
  tests nothing in `src/` or in `patches/` calls `fork` today.
- On macOS the forked yt-dlp first marks every descriptor it was left
  with, from 3 to 10 239, close-on-exec (`fcntl`). With a `pre_exec` std
  forks, and `spawn()` then reads a pipe until its last write end is
  closed, to learn whether the new process was executed. On macOS std makes
  that pipe and marks its ends close-on-exec in a call after that
  (`library/std/src/sys/pipe/unix.rs`, Rust 1.96.0). A process that another
  thread starts in between has the ends, and keeps them for as long as it
  runs. Forked that way, another download's yt-dlp would hold this
  `spawn()`, its thread and its download until that yt-dlp ended. With the
  marking it holds them until it is itself executed: the flag closes
  nothing before that. The call is allowed on a descriptor that macOS
  guards as well: XNU raises its guard exception only where the flag is
  taken off one (`bsd/kern/kern_descrip.c`, `F_SETFD`, read in
  xnu-8796.141.3). Not seen in the app. Seen in a program of its own (std
  alone; an Intel Mac, macOS 13.7.8, 20 s a run): six threads started
  `true` with a `pre_exec` and timed each `spawn()`, and a seventh started
  a `sleep` of 0.3 s as fast as it could with at most 200 alive. With the
  sleeps started by a `pre_exec` that did nothing, 45 of 24,496 and 64 of
  23,371 timed starts took 240 ms or longer (the longest 311 and 312 ms);
  one more, in the first of these runs, took between 50 and 240 ms, and
  what held it was not looked into.
  With the sleeps marking their descriptors as the yt-dlp now does, none of
  29,577 and none of 29,621 did, and the longest took 11 ms; such a start
  of a sleep took about 10 ms where the other took about 2 ms, so those
  runs had about 1,900 sleeps where the others had about 10,000. With no
  `pre_exec` in the timed starts (std then uses `posix_spawn`, which has no
  such pipe), none of 37,306 and none of 38,785. What stays of this is
  B-DL-014.
- With every place taken, or no list, a download is refused before a yt-dlp
  exists ("no place left on the list of running downloads").
- A `spawn()` that fails after the child exists (tokio sets up the child's
  pipes afterwards) leaves the child to the place's drop, which stops it
  and waits for it, 2 s at most (I-1). A child that is not gone by then
  keeps its place, for the app's end.
- A queue download that finds the app ending when its `spawn()` has failed,
  or when its yt-dlp has not ended well, returns nothing: it waits until the
  app is gone. It reads the mark once, at that point: one that read it
  before the end began returns its error, also where that error comes back
  only after the end has begun. (One refused for a full list still gets its
  error.) The app's other threads run on while the end goes through its
  list, and they see that yt-dlp gone. An error from a download goes into
  the queue's
  history as a failure (`TaskFailed` in `queue/manager.rs`; read there, not
  run for this), and a download the app was closed on belongs there as one
  to resume (I-6). Before this the download returned there, three runs out
  of three of `a_download_the_end_has_stopped_does_not_fail`; that what it
  returned was an error is read from the code.

This replaces the first fix on the same branch, a count of the starts under
way (`Starting`) with a wait of 5 s and an alarm: a start that took longer
was left running, the signal handler returned into the app, and the list
had 64 places.

Measured on the way (macOS 13.7.8, xnu-8796.141.3, 2026-12-06 and -07):
- A script that only forks: a leader in its own group forks 40 children,
  and the group is killed once meanwhile. Of 300 such groups 143 had a
  process left (144 in a first run, whose output was not kept as a file).
  Killed until the kill found none: 0 of 300, two passes at most. The kill
  of a group with nothing but an unwaited leader fails with EPERM there,
  not ESRCH.
- The tests used to write a new stub script for every round and stop it
  within the second that Gatekeeper takes to assess a script on its first
  run, with the new process held meanwhile: 56 to 65 failed assessments per
  run of the tests, and once the system's assessing stopped answering for
  every program. The stubs are now one file per script, next to the test
  binary, run once to their end before use: 3 assessments on the first run,
  none failed. Held that long, no stub ever came to fork, which is how the
  tests had hidden the missed fork.
- A test of the queue had a race of its own, and lost it in CI on this
  branch. In `two_downloads_with_one_name_never_share_files` each of two
  stub yt-dlps waited until both had a `.part`, looking every 0.1 s, a
  hundred rounds at most. As the script and the times read: one that saw
  two went on and took its `.part` away a few commands later; the other,
  between two looks, then waited out its hundred rounds alone. The times
  are those between two result lines of a CI log, the test's own and the
  one before it: about 11 s on CI's Linux runner and 15 to 21 s on CI's
  macOS runners (12 s on the Intel Mac here). The test looks for a
  finished task 400 times, 50 ms apart; at 21 s it had given up. The long
  wait is older than this change. Of the test jobs whose logs were kept
  from before it, 2 of 13 on Apple Silicon show it (about 15 s for `main`
  at `0d78b90`, about 19 s for the head of #115), 1 of 13 on the Intel
  runner and 7 of 11 on Linux (`main` at `62cb4fe`, `0d78b90` and
  `ea98f50` among them). In the five runs of this branch from the fourth
  commit, which starts yt-dlp by fork and exec, to the eighth, it came in
  4 on Apple Silicon, 3 on the Intel runner and all 5 on Linux, and in
  one of the Apple Silicon four the test failed ("task task-a never
  finished"). It came more often in these runs than in those before;
  whether that is this change's doing was not measured. Here: 1 run in 20
  before, none in 60 after. A stub now keeps its `.part` until the other
  has seen two as well, or until its hundred rounds are used up. In the
  first CI run with that, the result came within half a second on all
  three runners.

Tests: `ending_the_process_stops_its_download_process_groups` (a download
running, forked and not executed, listed and not yet past its look at the
mark, not listed, not listed until the end is between its two steps, and
three at once; each for exit, SIGTERM, SIGINT and SIGHUP; and a signal
during an exit that hangs), `a_signal_while_downloads_start_leaves_none_running`,
`what_a_ytdlp_forks_as_the_app_ends_is_stopped_too` (each end twice: with
the app's own timing, and with a wait after the first pass),
`no_ytdlp_is_started_once_the_app_is_ending`,
`a_full_group_list_refuses_a_download`,
`a_ytdlp_that_cannot_be_executed_frees_its_place`,
`a_ytdlp_that_tokio_could_not_take_is_stopped`,
`a_signal_for_a_ytdlp_not_yet_executed_ends_only_it`,
`a_download_the_end_has_stopped_does_not_fail`,
`a_group_stays_on_the_list_of_an_app_that_is_ending`,
`an_end_that_left_nobody_goes_through_its_list_once`,
`the_exit_of_a_forked_copy_is_no_end_of_the_app`,
`an_end_gives_up_after_its_seconds`,
`a_ytdlp_that_was_left_running_is_seen` and, on macOS only,
`a_ytdlp_keeps_no_pipe_of_another_start` (a helper makes a pipe as std has
one between its two calls, starts a download, closes its write end and
waits with `poll` for the pipe's end, for which `spawn()` reads: without
the marking the stub yt-dlp kept the write end, and no end came in 5 s).
Run 150 times each, the second and
the third of these left nothing (2026-12-07); in the third that is 600 ends
with the app's own timing, each with four yt-dlps in the middle of their
forks.

Eight of these tests tell that an end left nothing by a lock which a helper
takes on a descriptor that everything it starts inherits (`hold_alive_lock`,
`all_gone`). The marking above took that descriptor from every yt-dlp that
was executed, so on macOS the tests took a running yt-dlp, and what it had
forked, for gone; one held before its exec was still seen. The independent
review of that commit found it. In a test build the forked yt-dlp now
leaves that one descriptor as it is.
`a_ytdlp_that_was_left_running_is_seen` is the test of it: a helper leaves
with no end of the app and with its download running, and the lock must not
be free. Before, it failed three runs of three; and with the end made to go
through its list once on macOS as well, the third test above passed three
runs of three while 25, 32 and 25 `sleep` processes of its stub were left.
After, the third test fails three runs of three with that change.

The app itself: `tools/local-ci/check-quit.sh` starts a download through
yt-dlp in the app, in a throwaway bundle with a fresh HOME, and ends the
app four ways: asked to quit as the Dock asks, SIGTERM, SIGINT, SIGHUP.
yt-dlp's group must be empty afterwards. yt-dlp has a companion in its group
for this, a `sleep` that ends only when it is killed. A yt-dlp left to
itself ends within seconds of its app: after a forced quit, when nothing of
the app runs, the check saw it gone within 2 to 4 s in the runs kept when
this was written. A check that watched yt-dlp alone could not tell an end
that stops it from one that does not.
With the companion (a debug build, macOS 13.7.8, 2026-12-07): all four
pass; all four fail for a build whose end kills nothing; the quit alone
fails for a build with no exit handler; the three signals fail for a build
whose handler kills nothing. A round that could not be made fails the
check as well: a request to quit that macOS did not take, an app still
running 10 s after its end was asked for. The four also pass with the debug
build put where the installed 0.14.0 app has its program, with that app's
own yt-dlp, deno and ffmpeg. The universal app itself is built, and checked
this way by `check-bundle.sh`, only in the release workflow. In CI's smoke
job the check runs on both macOS runners, on the release build of the
program with a yt-dlp from pip.

What stays:
- A crash, a forced quit (SIGKILL) or a signal with no handler here
  (SIGQUIT among them) runs none of this: B-DL-012.
- A process that does not die within that second or two, and one that
  has left its group (its own session), is left.
- A yt-dlp that could not be executed has its pid in its place until the
  download gives the place back, some microseconds after std has waited for
  it. An end in between kills the group of that id, which is no process's
  unless the pid has been given out again by then.
- The drop of a place whose child tokio could not take kills that child's
  group once, and takes a child that can be waited for to be that child. A
  child that has ended already gets no kill of its group. The wait, 2 s at
  most, is on one of the runtime's threads, and that thread's other tasks
  wait with it (`kill_group` moves them away first; this drop does not).
- A group leaves the list when its yt-dlp has been waited for, whatever is
  left in the group: after a yt-dlp that ended by itself, and after the kill
  of Cancel, Remove, Pause or the timeout also when its 2 s ran out. The
  app's end does not stop what such a yt-dlp left. As before this change
  (B-DL-013 is about that kill).
- The queue's yt-dlp is now started by fork and exec: std does not use
  `posix_spawn` for a command with a `pre_exec`. On macOS its `spawn()` can
  then be held by a process that another thread starts in the same instant
  (above). A queue download's yt-dlp now holds it only until it is itself
  executed; every other process the app starts still can, for as long as
  that process runs: B-DL-014. The marking costs each start of a queue
  download some 10,000 calls of `fcntl`, and they come before its exec.
  Descriptors from 10 240 on are not marked: the app asks macOS for no more
  (`open_file_budget`, which only ever raises the limit; `DESCRIPTORS`
  repeats its number, and only a comment ties the two), and an app
  started from a shell that allows more would need that many open to have
  one. In a test build one more is not marked: the tests' own (above).
- SIGHUP ends the app also when it was started to ignore it (`nohup`), as
  before.
- If the list could not be mapped when the app started and can be later, an
  end in the instant of the first download's start finds no list.
- The bound on the end (a process that cannot die) is not reproduced; only
  its arithmetic is tested.
- The kernel's kill of a group is not one instant. It can find nobody in a
  group while a process that was being forked there is about to become one
  it could signal: the process that forked it has to die between the
  kernel's two looks. The end would stop then and leave that process. Read
  from the kernel's source (xnu-8796.141.3, macOS 13; no other version was
  read), not seen: none was left in the 600 ends above. An end that asked
  for two passes in a row with nobody found would close it; nothing here
  can show the difference yet.
- An end's ids stay on the list while it runs, and after it if it gave up:
  a later signal kills by them again.
- A yt-dlp that ends with an error by itself while the app is ending is
  taken for one the end has stopped. Its download waits like the others and
  comes back as paused.
- The end stops the queue's downloads. A yt-dlp that is reading a link's
  details is not in a group of its own and not on the list; it has its own
  time limit (I-1).
- No test covers the 2 s limit in the drop of a place whose child tokio
  could not take (a killed process cannot be kept from dying), a yt-dlp
  that ends well while the app is ending, a forked yt-dlp that dies before
  it has listed itself (its place stays taken until its download frees it,
  by reading), a second signal inside the handler, or the upper end of the
  marking's range (by reading, a loop that ended at 1 024 would pass every
  test). None at the level of
  the queue shows that a download the app was closed on comes back as
  paused: the engine's side is tested, the queue's is read from its code.

### B-DL-012 — A crash or a forced quit of the app leaves its downloads' yt-dlp and ffmpeg running · open · MEDIUM
`stop_downloads_at_exit` runs at a normal exit and on SIGTERM, SIGINT and
SIGHUP (I-1, B-DL-011). Nothing runs when the app is killed (SIGKILL: Force
Quit, the system short of memory), crashes (SIGSEGV, SIGABRT, a panic that
aborts) or gets a signal it has no handler for (SIGQUIT). macOS gives a
child no signal for its parent's death. Seen in the last round of
`tools/local-ci/check-quit.sh` (macOS 13.7.8, 2026-12-07): after a SIGKILL
of the app, the yt-dlp of a running download ended by itself within 4 s,
and the other process of its group stayed (there a `sleep` that the check
puts into the group; in the app, an ffmpeg at a merge is in that place).
Why yt-dlp ends was not looked into; its output goes to pipes that only the
app read.

To weigh: one watcher process per app, started before any download, in a
session of its own. It holds the read end of a pipe whose write end only the
app has, and maps the same list (`GROUPS`). End-of-file on the pipe means the
app is gone, however it went, and the watcher then does what `stop_groups`
does. A kqueue `EVFILT_PROC` on the app's pid would do for the pipe. Against
it: one more process for as long as the app runs, and its own ways to fail.

### B-DL-013 — Cancel, Remove, Pause or the timeout can leave a process that yt-dlp is forking just then (macOS) · open · SMALL
`YtDlpChild::kill_group` sends the group one SIGKILL and then waits, 2 s at
most, until signal 0 finds no process in it. On macOS a kill of a group does
not reach a process that one of the group is forking at that instant
(B-DL-011 has the numbers). That process, ffmpeg for one, lives on; the wait
runs its 2 s and the download counts as stopped. Not seen in the app. Seen
with the same kill at the app's end, before that went through its list more
than once.

To try: SIGKILL in place of signal 0 in that wait's loop, which asks the same
question and stops what it finds; and a test in the manner of
`what_a_ytdlp_forks_as_the_app_ends_is_stopped_too` that drops the downloads
where that one ends the app.

### B-DL-014 — The start of a queue download can wait for another process that the app starts in the same instant (macOS) · open · SMALL
A queue download's yt-dlp is started with a `pre_exec` (B-DL-011), so std
forks it, and `spawn()` returns when the last write end of a pipe of its own
is closed. On macOS std makes that pipe and marks its ends close-on-exec in
a call after that. A process that another thread starts in between has the
write end and keeps it when it is executed. A queue download's yt-dlp marks
the descriptors from 3 to 10 239 that it was left with, so it has that
write end from its fork until it is executed, and not after (B-DL-011 has
the measurement; the marking itself is most of that time, about 10 ms a
start there against about 2 ms).
Whether macOS's first check of a new yt-dlp comes before its descriptors
are closed was not looked into: if it does, the hold lasts as long as that
check. Every other process the app starts keeps the write end for as long
as it runs. Its time limit bounds that, since each is killed at it: a
yt-dlp of the extractor (a link's details, a search, a direct address;
60 s), a version check of the diagnostics (20 s) or of an engine update
(150 s), an engine update's `zipinfo` and `ditto` (120 s each), and `open`,
with or without a player (5 minutes). That `spawn()` then returns only when
that process has ended. Until then the download's yt-dlp runs, on the list,
with nobody reading its output; Cancel, Remove and Pause do not reach it,
since its task is inside `spawn()`; and one thread of the runtime is held.
The app's end stops it like the others. Not seen in the app. In the program
of B-DL-011's measurement, with the sleeps started as std starts a command
with no `pre_exec`: 64 of 23,626 timed starts took 240 ms or longer of the
sleep's 300, and five more took between 50 and 240 ms; what held those five
was not looked into.

The time limit kills that process alone: one that it has started and that
has the write end as well would keep it past the limit, and whether any
does was not looked into. `main.rs` starts two processes more (yt-dlp, for
its version, when the app starts; the app again, after a database was moved
aside); both come before the window and its downloads exist.

std makes the pipes for a process's output in the same way, the pipe first
and the mark on each of its ends after it
(`library/std/src/sys/process/unix/common.rs`, Rust 1.96.0), and did before
B-DL-011. Read from the code, not run: a process that has such a write end
keeps the reading of that output from its end until it ends itself, or
until the reader's time limit. A queue download's yt-dlp has none once it
is executed.

To weigh: the same marking in every process the app starts (a `pre_exec`
each, so each is forked); or one lock around every start, held until
`spawn()` has returned. Either needs every place that starts a process to go
through one function. For the cost of the marking: the loop could end at
the limit of open files, read before the fork; an app started from Finder
has 256 to begin with (`launchctl limit maxfiles`).

### B-GUI-006 — A download that finishes at once can be announced as finished before it is announced as started · open · SMALL
`handle_start_download` (`src/backend/actor.rs`) puts a task into the queue,
writes its history row and only then sends `DownloadStarted`. `monitor_loop`,
a task of its own, looks at the queue every 100 ms and sends
`DownloadCompleted` for a task it finds finished. Both send into one channel,
so a download that is finished and found before the history row is written is
announced as finished first. The GUI (`src/gui/app.rs`) clears the link from
the field and adds the Queue's row when `DownloadStarted` comes. By reading,
not run: a `DownloadCompleted` that comes first finds no row, and the row
added after it stays at "Queued".

Seen once, in a test: CI run 47748891331 on #119's twelfth commit
(`e16ade2`), job "Test on macos-15-intel", `gui_scenarios`
(`tests/gui_headless.rs`): "the link stayed after it was queued". The test
waits for the `DownloadCompleted` of a small local file and looks for the
link at once. The run's other eight jobs passed, and so did this job on the
commit before, whose code outside a test build is the same; #119 changes none
of `src/backend`, `src/gui` and `tests/`. With a pause of 2 s put before the
sending of `DownloadStarted` for that link, the test failed three runs of
three in the same place with the same words, and passed without it
(2026-12-07, an Intel Mac). That shows that the order is the timing's. It
does not show that this is what happened on the runner: the job's log does
not have the order of the events.

To weigh: one place that announces both, in order; or `DownloadStarted` sent
before the history row is written, which narrows the window and does not
close it. The test's one look is right as long as the order is promised.

### F-GUI-001 — Opt-in clipboard monitoring (detect copied URLs) · closed (PR open) · SMALL-MEDIUM
The cheap, in-app half of "capture what you copy" (the browser extension +
receiving endpoint is a separate track). A Settings toggle (**default OFF**,
plainly labelled — monitoring the clipboard is privacy-sensitive) enables a
2-second `iced::time::every` poll subscription; a newly copied single-token
http(s) URL surfaces a confirm/dismiss banner on the Downloads view, and
**confirming** queues it through the existing `ExtractInfo` add path (I-2) —
nothing ever auto-downloads. De-dup via a `ClipboardWatch` last-seen tracker
(same value never re-prompts; first observation after enabling only seeds, so
pre-existing clipboard content is ignored; the app's own Paste marks content
seen so it isn't re-offered). Non-URL clipboard content is ignored silently;
clipboard text is never stored, logged, or transmitted. Pure detection/de-dup
helpers live in `src/gui/clipboard_monitor.rs` with unit tests; the
`clipboard_monitoring` flag persists via the existing settings table. GUI-only
— no engine/resume/persistence change (I-3 untouched). 2026-07-02, base
`e8ebbe1`, PR pending.

### F-GUI-002 — Design-system foundation: theme tokens + fonts (phase 1) · closed (PR open) · MEDIUM
The maintainer's Claude-Design kit (`Rustloader_Design_System.zip`) committed
as `design-system/` (brand source of truth) and its Iced-achievable subset
applied: `src/gui/theme.rs` rewritten to the exact `tokens/colors.css` dark
palette (surfaces `#0A0908→#23201B`, rust accent `#CF6F38`, amber `#E9B44C`
reserved for live data, warm status colors), radius scale (4/8/10), and the
readme's documented fallbacks (glass → solid `--bg-2`, no gradients, default
motion). Geist + Geist Mono bundled (OFL-1.1, vercel/geist-font v1.7.2,
license at `assets/fonts/OFL.txt`), registered via `Settings::fonts`; all
data text (speeds, sizes, ETAs, counts, paths, timestamps, URLs) renders in
Geist Mono. Built-in widgets follow via `Theme::custom` palette mapping. The
window icon was already wired at HEAD (verified byte-identical to the kit's
PNGs — not re-done). GUI-only; no engine/queue/persistence change.
2026-07-03, base `1a08571`, PR pending.

### F-GUI-003 — Design-system per-component restyling (phases 2+) · open · MEDIUM-LARGE
Follow-ups after the F-GUI-002 foundation, per `design-system/readme.md`,
each a separate PR: (1) component fidelity — `DownloadItem` states, the
signature **`SegmentBar`** (N-cell parallel-segment progress), `UrlBar`,
`HistoryItem`, `ClipboardBanner`, stat bento tiles, Lucide icons replacing
unicode glyphs; (2) the `[data-theme="light"]` light theme; (3) the design
brief's fixed 1080×720 non-resizable window (a behavior change — maintainer
call); (4) a Windows `.ico` if/when Windows bundle packaging exists (macOS
`AppIcon.icns` already ships; no Windows packaging is in the repo today).
A full-fidelity web-shell (Tauri) migration is a separate strategic decision.

### F-GUI-004 — No system tray / background presence: closing the window kills the bridge · open · MEDIUM-LARGE
First-use expectation gap surfaced by the 2026-07-06 real-world session — an
unbuilt feature, not a regression. rustloader has no tray or background
mode: `Cargo.toml` declares no tray crate (no `tray-icon`/`tao`/equivalent;
grep for "tray" across `Cargo.toml` and `src/` returns nothing at
`f4c7834`), and neither `src/main.rs` nor `src/gui/app.rs` handles
window-close specially — `main.rs:37` runs a stock iced 0.12 application, so
closing the window exits the process. The browser bridge is an iced
subscription inside that process (`src/gui/app.rs:316-321` — the listener
lives inside the subscription future), so the entire browser-integration
premise ("the app is running and catches what the browser sends") holds only
while the GUI window is open. That contradicts the IDM-style mental model
the extension deliberately mimics: a user who closes the window expecting
the catcher to stay resident silently loses it. Severity bound honestly:
the bridge is OFF by default and window-scoped by design today, so this
degrades an opt-in beta feature, not the core download flow — hence P3, with
an explicit promotion trigger: revisit as P2 when the extension is
store-published (F-EXT-001 Phase 3 / F-EXT-002) and background catching
becomes a headline expectation. **Not a drive-by:** tray support is a real
cross-platform surface — per-OS icon + menu, close-to-tray vs quit semantics
(needs a setting), single-instance handling, and iced 0.12 has no built-in
tray API — it deserves its own design pass before any implementation is
picked. No approach is decided here.

### F-UPD-001 — Launch-time update check + non-intrusive banner (no auto-install) · closed (PR open) · SMALL-MEDIUM
On launch, one async GET to the GitHub `releases/latest` API (which already
excludes drafts/pre-releases) with a `User-Agent` and, when stored, an
`If-None-Match` ETag so up-to-date launches get a free `304`. The tag is
compared to `CARGO_PKG_VERSION` with real semver ordering (`semver` crate —
"0.10.0" beats "0.9.0", "1.0.0-rc.1" does not beat "1.0.0"); only strictly
newer shows a dismissible banner on the Downloads view (same shape as the
F-GUI-001 clipboard banner) with **Download** (opens the release `html_url`
in the browser — the app never fetches/replaces its own binary; Sparkle/
axoupdater is a later step), **Skip this version** (persisted), and
**Dismiss**. Every failure — offline, timeout, 403/429 rate limit, parse
error, 304 — is a silent debug-logged no-op; the check is an iced
`Command::perform` off `new()`, so startup never waits on it. A Settings
toggle "Check for updates on launch" (**default ON**, persisted, with a
privacy-honest note that the check contacts GitHub) gates it; when OFF no
request is made (unit-tested against a local listener, alongside semver
compare + parse + graceful-failure tests in `src/utils/update_check.rs`).
GUI/utils-only — no engine/format/quality change. 2026-07-05, base
`61bca94`, PR pending.

### `B-DL-007` — native download output handling (naming + missing dir)

Two pre-ship smoke findings in the native download path, both in
`src/downloader/engine.rs` (+ a truthful-error tweak in `src/cli.rs`):

1. **Unknown / `application/octet-stream` content was saved as `<name>.mp4`.** The
   B-DL-006 extension map has no octet-stream entry, so it fell through to the
   audio/video *mode default* (`.mp4`) — a checksum file from a GitHub release
   asset landed as `<uuid>.mp4`. Now the final name is derived: media
   `Content-Type` → correct ext (unchanged); else URL-path ext; else the
   **`Content-Disposition`** filename; else the URL basename; else `.bin`. Never
   `.mp4` for a non-media binary, and the server-provided name replaces bare-UUID
   names. B-DL-006 media behaviour and #37 temp-rename are preserved.
2. **A missing `-o` directory failed ungracefully** — every segment errored
   `No such file or directory` and the user saw the misleading `Unable to process
   this URL`. The engine now `create_dir_all`s the output parent up front, and
   `cli.rs` surfaces genuine filesystem errors verbatim instead of the generic
   URL message.

Regression tests cover the extension-derivation matrix (incl. Content-Disposition
parsing + octet-stream→`.bin`) and the directory creation. 2026-07-02, base
`68c0ee0`, PR pending.

### B-DOC-003 — Segments control: real but unexplained (size-capped, native-path-only, not quality) · closed (PR open) · SMALL
Clarification recorded from the 2026-07-06 first-use session — the control
works as designed; what was missing is that none of the design was surfaced
to the user. One record correction: there are **two** Segments sliders, both
range 4–32 and both wired to the same `Message::SegmentsChanged` — the
Settings one this entry originally cited
(`src/gui/views/settings_view.rs:103`, "Segments per download") **and** the
main download view's info tag (`src/gui/views/main_view.rs:121`, "Segments"
— the one the first-use session actually saw). Verified flow:
`Message::SegmentsChanged` (`src/gui/app.rs:976`) → persisted as
`AppSettings.segments` (`app.rs:1200`, settings-table key `"segments"`) →
`DownloadConfig { segments: settings.segments }` (`src/backend/actor.rs:73`)
→ `calculate_segments(file_size, self.config.segments, output_path)`
(`src/downloader/engine.rs:652`). **Wired, not decorative.** Three previously
unsurfaced truths: (a) `calculate_segments` (`src/downloader/segment.rs:352`)
caps the value by file size — 1 segment under 10 MB, ≤4 under 50 MB, ≤16
under 500 MB, the full slider value only at ≥500 MB — so a setting of 32
rarely means 32; (b) it applies only to the native segmented engine — the
yt-dlp path (`engine.rs:948` `download_via_ytdlp`) never reads
`config.segments`, so yt-dlp/HLS downloads — most browser-caught `.m3u8` —
ignore the slider entirely; (c) it governs parallel-connection count, not
video quality. **Fix (UI copy only):** always-visible hint lines in the
B-GUI-005 `format_hint` style at both surfaces — under the main view's
info-tag row (size 11 `FG_3`) and under the Settings slider (size 11
`TEXT_SECONDARY`) — each stating (a)–(c) without overclaiming speed. A hover
tooltip was considered (iced 0.12.1 ships `iced::widget::tooltip`) and
rejected: the confusion is a discoverability problem, and hover-only text
stays undiscovered. Slider range, default (16), and the capping logic are
unchanged. 2026-07-06, base `f3eb07d`, PR pending.

## Recently closed

| ID | Title | Closed by |
|----|-------|-----------|
| — | Tolerate float `duration` in `VideoInfo` deserialize | PR #21 (`dff16f2`) |
| — | Robust default yt-dlp format selector (HLS master) | PR #22 (`933b2c0`) |
| — | Bound yt-dlp **extraction** subprocess with timeout + kill | PR #23 (`1c038e2`) |
| `B-DOC-001` | README/LICENSE/roadmap claims are inaccurate | `f897872`, 2026-07-01 (PR pending) |
| `F-DL-002` | Segment retry resumes from written bytes (retry-resume half) | PR #28, `c1c0580`, 2026-07-01 |
| `B-DL-001` | Segment resume requires HTTP 206, else restarts | PR #29, `c976872`, 2026-07-01 |
| `F-DL-003` | Cross-session resume sidecar identity guard | PR #30, `f51dfad`, 2026-07-01 |
| `F-DL-001` | Opt-in aria2c external downloader for yt-dlp path | PR #31, `38ea148`, 2026-07-01 |
| `B-DOC-002` | KNOWN_ISSUES.md content refresh | PR #32, 2026-07-01 (PR pending) |
| `B-DL-006` | Saved extension reflects actual content, not the mode flag | 2026-07-02 (PR pending) |
| `F-GUI-001` | Opt-in clipboard monitoring (detect copied URLs, confirm to queue) | 2026-07-02 (PR pending) |
| `B-DL-007` | Native downloads: create missing output dir; name/ext for unknown content (Content-Disposition → URL basename → `.bin`, never `.mp4`) | 2026-07-02 (PR pending) |
| `F-GUI-002` | Design-system foundation: token palette + Geist/Geist Mono in the Iced theme; `design-system/` committed | 2026-07-03 (PR pending) |
| `B-DL-008` | Engine yt-dlp fallback runs on the original page URL + chosen-format spec, not the dead direct URL | 2026-07-03 (PR pending) |

(Pre-`docs/ai-os` work was tracked via GitHub PRs/CHANGELOG; future items use the
IDs above.)
