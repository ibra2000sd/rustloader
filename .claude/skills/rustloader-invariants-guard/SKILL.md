---
name: rustloader-invariants-guard
description: Before marking any rustloader change complete, or when reviewing a diff/PR, to check it against the project invariants (docs/ai-os/invariants.md).
---

# rustloader-invariants-guard

rustloader is a single-binary desktop download manager (Iced GUI + Tokio,
wrapping `yt-dlp`). This skill turns
[`docs/ai-os/invariants.md`](../../../docs/ai-os/invariants.md) into a fast,
actionable per-diff checklist.

**`docs/ai-os/invariants.md` is the canonical source.** This checklist is an
operational index over it, not a replacement — if the two ever disagree, the
canonical file wins. Whenever an invariant in `invariants.md` changes, update
this file **in the same PR** (per `CLAUDE.md`'s operating rules).

## When to use this skill

- Before marking any rustloader change complete.
- When reviewing a diff or PR against `main`.
- Any time a change touches subprocesses, the GUI/backend boundary, the
  download/progress path, the queue, locking, the event log, cookies,
  content-type handling, third-party binaries, or CI/release claims.

## How to use it

1. Run `git diff main...HEAD --stat` (or read the PR diff) to see which files
   changed.
2. Walk the checklist below. Skip an invariant only if the diff provably does
   not touch the files/behavior it governs — say so explicitly, don't assume.
3. For every invariant that *is* touched, run the listed verification action
   and report the result (command output, not a guess).
4. Do not mark the change complete until every touched invariant has a
   recorded pass. If one fails, fix it or escalate — don't silently proceed.

## Checklist (I-1 … I-22)

### I-1 — Every external-process call is timeout-bounded and kills on timeout
**Touches:** any new/modified `Command`, `child.wait()`, or subprocess spawn
(e.g. an aria2 integration, a new yt-dlp invocation site).
**Check:** `grep -n "Command::new\|\.spawn()\|\.output()\|\.wait()" <changed files>`
and confirm every match is routed through a bounded helper (e.g.
`run_bounded`/`tokio::time::timeout`) with `kill_on_drop(true)` or an explicit
`child.kill()`. A subprocess call with no timeout and no guaranteed kill is a
violation. A process that leads its own group (`process_group(0)`) takes a
`GroupPlace` in `downloader/engine.rs` before its `spawn()`, and in `pre_exec`
writes its group there before it looks at the mark of an ending app, in that
order, or an app that ends in between leaves it running. The app's end sets
the mark before it reads the list, goes through the list until no group has a
process left, and a group stays on the list meanwhile; an end that left
nobody does not go through the list again, and the exit of a forked copy of
the app is no end. That end and the `pre_exec` call, apart from atomics, an
`std::io::Error` made from an error number and a read of `errno` for it,
only what `man 2 sigaction`
lists as safe in a signal handler (no `poll`, no `killpg`, no lock, no
allocation; the tests' own hooks in them do pause with `poll`). On macOS
the `pre_exec` first marks the descriptors from 3 to 10 239 close-on-exec,
or a yt-dlp forked while another start was making its pipe holds that
start until it ends, where it now holds it until it is executed (`cargo
test a_ytdlp_keeps_no_pipe`; B-DL-014). In a test build it leaves the one
descriptor by which the tests tell what an end has left (`cargo test
a_ytdlp_that_was_left_running`). A
download returns no error for a yt-dlp that the end stopped (I-6). Run
`cargo test ending_the_process`, `cargo test once_the_app_is_ending`, `cargo
test a_signal_while_downloads_start`, `cargo test what_a_ytdlp_forks`, `cargo
test a_full_group_list`, `cargo test a_download_the_end_has_stopped`, `cargo
test a_group_stays_on_the_list`, `cargo test an_end_that_left_nobody` and
`cargo test the_exit_of_a_forked_copy`; on the app itself,
`tools/local-ci/check-quit.sh target/debug/rustloader` (needs a logged-in
desktop and a yt-dlp on PATH).

### I-2 — The GUI never drives the engine directly
**Touches:** any change under `gui/` that calls into `downloader/`, `queue/`,
or `extractor/` directly, or any change that blocks the GUI thread on async
work.
**Check:** `grep -rn "downloader::\|queue::\|extractor::" src/gui/` — new hits
are a violation unless they go through a `BackendCommand` sent to
`BackendActor`. GUI code should only read `BackendEvent`s from the
subscription.

### I-3 — The progress/command contract is stable
**Touches:** any new or modified download backend.
**Check:** confirm the backend still emits `DownloadProgress` (fields per
`downloader/progress.rs`) at ~1s cadence, and that pause/resume/cancel
semantics are unchanged or improved. A backend that drops progress
granularity or pause/resume fidelity is a regression, not a neutral swap —
flag it even if tests pass.

### I-4 — `QueueManager` is the single source of truth for task state
**Touches:** any change that tracks or mutates download/task status outside
`queue/manager.rs`.
**Check:** `grep -rn "TaskStatus" src/` outside `queue/` — task state should
flow through `QueueManager` transitions, which are logged to the `EventLog`,
not set ad hoc in GUI/engine code.

### I-5 — Locking hierarchy: queue (L2) before active_downloads (L1)
**Touches:** any change that acquires both the queue lock and the
`active_downloads` lock.
**Check:** read the new/modified function and confirm the queue lock is
acquired first in every code path, never the reverse. A reversed acquisition
order is a deadlock risk even if it "works" in testing.

### I-6 — Event log is append-only and corruption-tolerant
**Touches:** any change to `queue/events.rs` or `rehydrate()`.
**Check:** confirm writes are append-only (no in-place rewrite/seek-and-edit
of the log file), and that `rehydrate()` still skips malformed lines instead
of erroring out, a line cut inside a character included (`cargo test
a_last_line_cut_inside_a_character`). Confirm previously-`Started` tasks
still rehydrate as `Paused` (no auto-blast on restart).

### I-7 — Cookie args come from one place
**Touches:** any change that builds yt-dlp command-line args.
**Check:** `grep -rn -- "--cookies" src/` — every match should come from
`CookieConfig` (`utils/cookies.rs`), applied identically to extraction and
download call sites. A hand-assembled `--cookies*` flag at a call site is a
violation. Confirm `CookieConfig::default()` still emits nothing.

### I-8 — Never write a non-media response as a media file
**Touches:** any change to the download path's response handling
(`downloader/engine.rs` and friends).
**Check:** confirm the Content-Type routing guard (PR #14) is still in place
and still refuses to save an HTML/non-media response as the output media
file. If the guard's condition changed, re-verify it against a non-media
`Content-Type` test case.

### I-9 — Third-party binaries are integrated at arms-length (external subprocess)
**Touches:** any change that adds or links a new third-party binary, or
changes what `scripts/build-macos-app.sh` bundles (yt-dlp, ffmpeg, ffprobe,
deno today).
**Check:** confirm the binary is invoked as a separate process located via
bundle/PATH detection (mirroring `utils/bundle_paths.rs` / `utils/depcheck.rs`),
not statically linked or vendored into the binary. A bundled tool, or a
changed build of one, has its licence checked on its publisher's page and its
entry in the bundle's `THIRD-PARTY-NOTICES.txt` updated; the bundled yt-dlp
and ffmpeg builds are GPLv3+, so a changed pin of either also needs its source
archive on the release (`scripts/bundled-tools-source.py`, `RELEASING.md`;
`check-bundle.sh` fails when the notices don't name the archives) — see
[`adr/0002-external-subprocess-no-gpl-bundling.md`](../../../docs/ai-os/adr/0002-external-subprocess-no-gpl-bundling.md).
The build script signs the bundle ad hoc (hardened runtime, no `--deep`)
after the tools are in place: a new step that changes the bundle goes before
that one, or `codesign --verify --deep --strict` fails in the script and in
`check-bundle.sh`.

### I-10 — CI is the gate, on macOS
**Touches:** every change.
**Check:** before marking complete, actually run `cargo test --all`, `cargo
clippy --all-targets --all-features -- -D warnings`, `cargo fmt --all --
--check`, and `cargo audit` locally and report the real output. A single new
clippy warning fails CI (`-D warnings`). Don't claim "CI is green" without a
command you ran backing it up.

### I-11 — No fabricated SHAs, CI results, or test output
**Touches:** every change, every report back to the user.
**Check:** every SHA cited comes from a real `git rev-parse`/`git log` you
ran; every "tests pass" claim comes from a real `cargo test` run you can
show; every `file:line` reference comes from a file you actually opened. If
you didn't run it, don't claim it.

### I-12 — Downloads never land in the data directory
**Touches:** any change to where downloaded bytes or derived files are
written (engine writers, the yt-dlp output template, organizer, metadata
manager, bridge), to `utils::bundle_paths` (data-directory resolution), or to
how the GUI accepts a download folder.
**Check:** confirm every new writer of downloaded content runs after
`ensure_output_dir` in `downloader/engine.rs` (or writes only under fixed
folders outside the data directory). The one exception is
`components/yt-dlp/` (`utils::engine_update`): confirm it still writes only
fixed or validated-version names, only after the SHA-256 matches, through a
checked staging folder. `grep -n "fn try_app_support_dir" -A30
src/utils/bundle_paths.rs` shows no fallback location; run `cargo test
a_server_named_wal_file`, the `utils::bundle_paths` tests and the
`utils::engine_update` tests.

### I-13 — Nothing unfinished lands in the user's download folder
**Touches:** where a task's output path is built (`handle_start_download`,
the staging functions in `utils/organizer.rs`), the yt-dlp `-o`/`--paths`
arguments, the native engine's in-flight file names, and cleanup on
completion, cancel or remove.
**Check:** run `cargo test staging_tests` and `cargo test staged_`. With the
bundle's tools, run `RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin cargo
test --lib staging_tests::real_tools -- --ignored`. A new in-flight file name
must be added to `is_in_flight_file` (and its test table), or the cleanup
leaves it, and its folder, in `Temp`; the finished output `<stem>.<ext>`
must never match.

### I-14 — One GUI process per data folder
**Touches:** the startup order in `main.rs`, `utils::lock_instance`, and
anything that would start a second writer of the database, the event log,
the bridge or `components/`.
**Check:** the lock is taken before `ensure_database_opens`, the leftover
sweep and `RustloaderApp::run`, and its `File` lives until `main` returns;
run `cargo test a_second_window_cannot_take_the_data_folder` and
`cargo test only_what_a_cut_short_install_left_is_swept` (the sweep leaves
recent files: older versions take no lock).

### I-15 — A finished queue download is marked as downloaded (macOS)
**Touches:** the queue's completion path (`queue/manager.rs`), the organizer,
`utils::platform::mark_downloaded`, or anything that opens a downloaded file.
**Check:** the mark is set on the file's final path after organizing; run
`cargo test a_download_is_written_in_temp_and_lands_in_videos` on macOS.

### I-16 — A torrent's metadata is checked before anything is written, and the session gets only what was checked
**Touches:** `src/torrent/input.rs`, `src/torrent/preview.rs`,
`TorrentEngine::read`, and anything that hands a torrent, a magnet link or a
tracker to the session.
**Check:** `grep -rln "librqbit::" src` lists only files under
`src/torrent/`; run `cargo test --lib torrent::` (the name, size and tracker
refusals are `torrent::preview` and `torrent::input` tests, among them
`a_tracker_on_this_mac_or_its_own_network_is_not_one`). A librqbit upgrade
keeps the six checks of `patches/librqbit-core`,
`patches/librqbit-tracker-comms` and `patches/librqbit` (their
`PATCHED.md`), from upstream or from the patches: run `cargo test --lib --
a_torrent_whose_piece_length links_that_are_not_usable
a_tracker_that_never_stops a_tracker_cannot_send
metadata_a_peer_sends_out_of_turn a_peers_lists_of_other_peers`.
`SessionOptions` sets no proxy and no bind device (the patched tracker
client would not use them).

### I-17 — A stopped torrent is out of the session, and the engine's pause is never used
**Touches:** `src/torrent/engine.rs` (`download`, the add and stop paths).
**Check:** `grep -rnE "\.pause\(|unpause" src/torrent/` returns nothing; run
`cargo test --lib a_stop_at_any_moment_of_a_start_holds`.

### I-18 — A torrent download is a queue task like any other
**Touches:** `DownloadTask::for_torrent`, the queue's torrent branch,
`torrent/library.rs`, Cancel/Remove of a torrent task.
**Check:** run `cargo test --lib
a_torrents_selected_files_land_in_the_library_and_nothing_else_does` and
`cargo test --lib
a_paused_torrent_survives_a_restart_and_a_cancelled_one_leaves_nothing` and
`cargo test --lib
a_second_task_of_a_finished_torrent_takes_nothing_from_the_first_when_it_goes`.
No second task state may appear outside `queue/` (the I-4 grep).

### I-19 — The watch server gives one file's verified bytes to this Mac, and nothing else to anyone
**Touches:** `src/stream/`, `TorrentEngine::stream`, the `WatchTorrentFile`
command, and anything else that would serve file contents over a socket.
**Check:** run `cargo test --lib stream::`. `grep -n "bind(" src/stream/mod.rs`
shows `Ipv4Addr::LOCALHOST` and nothing else; `grep -rni "access-control"
src/stream/` shows only the two test assertions that no reply carries one. A
second route, a path read from the request, or a reader that is not
`TorrentEngine::stream` or the library's own file is a violation.

### I-20 — Search asks only its sources' own hosts, shows their words as plain text, and starts nothing
**Touches:** `src/search/`, the `Search` command and `SearchAnswered` event,
the Search page (`gui/views/search_view.rs`, `SearchPage` in `gui/app.rs`),
and any new source.
**Check:** run `cargo test --lib search`. `grep -rn "reqwest::\|public_fetch"
src/search/` shows one fetch, in `coordinator.rs`, through
`utils::public_fetch`, with `1` as its last argument (no redirect is
followed). `grep -n "StartTorrent\|StartDownload"
src/search/ src/gui/views/search_view.rs` shows nothing. A new source has
its hosts in its `METADATA`, a test that its addresses are on them, and its
terms recorded in `docs/engineering/m2/SEARCH.md`; one that needs a key, a
login or a scrape of pages meant for people is a violation.

### I-21 — A finished torrent's files are only read; they are shared when asked, and deleted by one confirmed choice
**Touches:** `src/torrent/placed.rs`, `TorrentEngine::check`/`seed`/
`start_placed`, `src/backend/seeding.rs`, `library::delete_placed`, the
`SeedTorrent`/`StopSeeding`/`RecheckTorrent`/`RemoveTorrentAndData` commands,
the finished torrent's row and the "Sharing finished torrents" settings.
**Check:** run `cargo test --lib -- torrent::placed torrent::library
backend::seeding a_finished_torrent a_shared_torrent`. `grep -n
"pwrite_all" -A4 src/torrent/placed.rs` still refuses. `grep -rn
"delete_placed\|remove_file\|remove_dir" src/backend/seeding.rs
src/torrent/library.rs`: a finished download is deleted only in
`delete_placed`, reached only from `RemoveTorrentAndData`, which the window
sends only from the second press (`DeleteTorrentFiles`). `SeedingRules`
defaults to nothing shared. A new action on a finished torrent keeps the
task `Completed`.

### I-22 — A torrent that comes from outside the window is shown, never started
**Touches:** `src/utils/opened.rs`, `Message::OpenedBySystem`, the bridge's
`/api/v1/download` and `BridgeEvent::Request` handling, the extension's
`target.js`/`background.js`, the bundle's `CFBundleURLTypes` and
`CFBundleDocumentTypes` (`scripts/build-macos-app.sh`), and a `winit` upgrade.
**Check:** `grep -rn "StartTorrent" src/` shows it sent from the Download
button's path only. `grep -n "OpenedBySystem(address)" -A16 src/gui/app.rs`:
the magnet branch calls `put_in_field`, never `check_in_field` (a magnet
link from macOS is not looked up until the user presses Download). Run
`cargo test --lib -- bridge:: utils::opened`,
`node --test extension/chrome/target.test.js`, and
`tools/local-ci/check-open-handler.sh target/debug/rustloader` (needs a
desktop). `grep -rn "LSSetDefault" src/ scripts/` returns nothing: the app
never makes itself the default for magnet links or `.torrent` files.

## Notes on scope

- A change can legitimately touch zero invariants (e.g. a doc typo fix) — say
  so rather than padding the checklist.
- A change can touch several invariants at once (e.g. an aria2 integration
  would implicate I-1, I-3, and I-9 together) — check each independently.
- The "Formerly-tracked gap, now closed" section of `invariants.md` (resume
  and ranged-reply checks) is not a numbered item, but a change to
  `downloader/segment.rs` or `resume_guard` must keep every check it lists:
  run `cargo test downloader::`.
