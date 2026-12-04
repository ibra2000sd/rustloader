# M1 execution ledger — macOS foundation, security, reliability, candidate

Started 2026-12-03 from `dev/next-generation` `fe3beba` (= `main` `d7e197a`
plus three handoff documents). Working branch: `m1/work`, merged into
`dev/next-generation` at the end. Result and candidate:
`RELEASE_CANDIDATE.md`.

Status values: `done` (implemented and its test passes), `reviewed` (done,
and an independent reviewer looked at it), `deferred` or `accepted` (with the
reason). Evidence is a test name, a command, or a file. Nothing is `done` on
reading alone. "Mutation" means the named test was run with the fix disabled
and failed.

## Baseline

- Tree `f7d1809f` (v0.12.0) passed CI on macOS, Ubuntu and Windows (PR #111);
  the only changes between it and `fe3beba` are documents.
- `cargo audit` on the starting tree: exit 0, no vulnerabilities, 19 allowed
  warnings. No dependency or `audit.toml` change in M1.

## Policy

| ID | Requirement | Change | Status |
|----|-------------|--------|--------|
| P-1 | macOS is the only developed and distributed platform; v0.12.0 is the last cross-platform release | README, ROADMAP, KNOWN_ISSUES (ISSUE-010), RELEASING, SECURITY, `docs/ai-os/` (I-10), this folder (DEC-21, platform matrix, vision) | reviewed |
| P-2 | CI: macOS (Apple Silicon and Intel runners) is the gate; Linux/Windows stay as a non-blocking portability check | `.github/workflows/ci.yml` (`macos-latest`, `macos-15-intel`; `continue-on-error` for ubuntu/windows) | reviewed; ran on pull request #113 ("Final gates") |
| P-3 | Releases build macOS artifacts only | `.github/workflows/release.yml` (two macOS archives, extension zip, checksums; read-only token except the release job) | reviewed; not run (no tag) |

## Security

| ID | Defect (verified in source) | Sev | Fix | Evidence | Status |
|----|-----------------------------|-----|-----|----------|--------|
| S-1 | Thumbnail resolver trusted the typed link's host by name: a public name re-pointed at a private address got a blind GET | Medium | Only local-style names (no dot, `.local`, `.localhost`, `.home.arpa`, `.internal`, `.lan`) may resolve to private addresses; every other name is filtered to public addresses when the connection is made | `gui::thumbnail::tests::names_resolving_to_private_addresses_are_refused`, `only_names_the_local_network_answers_for_are_local`, `a_private_address_is_reached_only_as_the_checked_links_own_host` | reviewed |
| S-2 | A segment's ranged reply was checked only on resume, and only its start | High (silent corruption) | Every reply is checked before a byte is written (`range_reply`): a `206` must name its bytes, start where asked, end within the segment and name the probed length; a `200` is used only as the whole file with a matching `Content-Length`; a `206` with another validator stops the download | `downloader::segment::range_integrity_tests` (11 tests, 8 lying servers, a property test); mutation | reviewed |
| S-3 | The GUI's early Download Location check didn't test the library folder it implies | Low | checks the implied `Rustloader` folder too | `a_folder_whose_library_would_be_the_data_folder_is_refused` | reviewed |
| S-4 | `queue::manager` tests used the real default download folder | Low | tests build their manager on a temp folder | `grep default_download_dir src/queue/manager.rs`: none | done |
| S-5 | A crashed engine-update install left `.staging-*` / `.download-*` / `.current.tmp` | Low | startup sweep of exactly those names, only once untouched for an hour (0.12.0 takes no lock and may be installing); compiled on Unix only, like the module it calls (its first form broke the Windows build: "Final gates") | `utils::engine_update::tests::only_what_a_cut_short_install_left_is_swept`; mutation | reviewed |
| S-6 | "Open File" launched a server-named file that carried no quarantine mark, so macOS never asked first (found by the security review; also in 0.12.0) | Medium | the queue marks a completed file as downloaded on its final path (I-15) | `a_download_is_written_in_temp_and_lands_in_videos` reads the attribute back; mutation; the system's own URL API parses the mark (agent name, time) | reviewed |
| S-7 | The instance lock file was opened through a symlink of that name | Low | `O_NOFOLLOW`, `O_NONBLOCK` | `the_lock_is_never_taken_through_a_symlink`; mutation | reviewed |
| S-8 | The release workflow gave every job a write token | Low | read-only by default; `contents: write` only on the release job; checkouts keep no credentials | the workflow file; not run | reviewed |
| S-9 | The `.dmg` bundles GPLv3+ builds of yt-dlp and ffmpeg while I-9 and ADR 0002 said none was bundled (found by the macOS review; every `.dmg` so far) | High (compliance, not a code defect) | the facts are recorded (ADR 0002 amendment, I-9), the bundle carries `THIRD-PARTY-NOTICES.txt` and the GPL text, `check-bundle.sh` checks them | the candidate's bundle check | reviewed; the decision is the owner's (BLK-5) |

Not changed, with the reason (also in `UPDATE_FLOW.md`): the engine-update
signature's creation time, key expiry and revocation are not checked; nightly
version names are refused.

## Reliability

| ID | Defect (verified in source) | Sev | Fix | Evidence | Status |
|----|-----------------------------|-----|-----|----------|--------|
| R-1 | The actor awaited link checks and download starts inside its command loop: Pause, Cancel and Remove waited for yt-dlp | High | checks run in a task (a newer check aborts the older; answers carry an id), starts go through one ordered worker, the loop only dispatches | `backend::actor` tests `pause_cancel_and_remove_are_not_behind_a_link_check`, `a_newer_link_check_ends_the_older_one`, `downloads_are_queued_in_the_order_asked`; `tests/gui_headless.rs` injects a stale answer while the newer check runs | reviewed |
| R-2 | `kill_group` slept up to 2 s inside `Drop`, on a runtime worker | Medium | the wait runs through `block_in_place` | `a_resume_right_after_pause_never_runs_beside_the_old_process_tree` (2 worker threads) | reviewed |
| R-3 | Pause returned before the process group was gone | Medium | Pause waits (at most 5 s) like Cancel and Remove | same test | reviewed |
| R-4 | A file that couldn't be organized stayed in `Temp/<id>/` for good | Medium | moved at the next start, only the recorded path, only out of its own folder | `a_file_that_could_not_be_organized_is_moved_at_a_later_start`, `a_finished_file_that_could_not_be_organized_is_never_deleted` | reviewed |
| R-5 | Two GUI processes shared the database, event log and bridge ports | Medium | one GUI per data folder (I-14, DEC-22) | `a_second_window_cannot_take_the_data_folder`; the candidate's second launch (`RELEASE_CANDIDATE.md`) | reviewed |
| R-6 | `open::that` ran on the window's thread, unbounded | Low | off the window's thread, 5 minutes at most (macOS may be waiting for the user at its first-open prompt), killed after that | `gui::app::launcher_tests`; mutation | reviewed |
| R-7 | UI-13: any backend error ended a pending start | Low | start failures name their link (`StartFailed { url }`) | `downloads_are_queued_in_the_order_asked`; `tests/gui_headless.rs` injects another link's failure during a start; mutation | reviewed |
| R-8 | Download-engine scenario coverage | — | `downloader::engine::scenario_tests` (9) beside the existing suites: empty file, chunked whole or cut, unwritable folder, damaged and impossible resume records, a length-less reply cut short, an unread progress channel, cancel before the answer and mid-transfer; every output compared byte for byte | the tests; 7 fixes mutation-checked | reviewed |
| R-9 | Quitting the app left the queue's yt-dlp/ffmpeg groups running | Medium | groups running now are killed at exit and on SIGTERM, SIGINT, SIGHUP | `ending_the_process_stops_its_download_process_groups`; mutation | reviewed |
| R-10 | A Pause could end as Cancelled: the stopped download wrote its own status over the queue's (found by the concurrency review; also in 0.12.0) | Medium | a stopped download leaves the queue's state to whoever stopped it | `a_stopped_download_leaves_the_state_its_stopper_set` signals a running download and lets it finish, which the race needs and Pause rarely allows; mutation | reviewed |
| R-11 | The 300 s retry ceiling ran from a segment's first failure, so a long download that kept recovering was given up on | Medium | counts only time without 1 MiB of progress (`failing_for`) | `the_retry_clock_runs_only_while_nothing_real_arrives`; mutation | reviewed |
| R-12 | An error writing the local file was retried like a network error | Low | returned at once when retrying can't fix it (a full disk or quota, no permission, a read-only volume, a missing file); others, such as too many open files, are still retried | `a_file_that_cannot_be_written_is_not_retried`, `a_file_error_that_may_pass_is_retried`, `only_a_lasting_file_error_ends_a_segment_without_a_retry`; two mutations | reviewed |
| R-13 | A resume record with counts past their segments was trusted | Medium | refused; the download starts over | `a_resume_record_with_impossible_counts_starts_the_download_over`; mutation | reviewed |
| R-14 | A single-connection download whose length-less reply ended early was saved as complete | Medium | fails when the server first gave a length and the file is shorter | `a_reply_without_a_length_is_held_to_the_size_first_given`; mutation | reviewed |
| R-15 | A full or closed progress channel ended a single-connection transfer early with success | Medium | the transfer continues | `a_download_whose_progress_nobody_reads_is_still_whole`; mutation | reviewed |
| R-16 | A yt-dlp that couldn't be started was reported as a folder that can't be written | Low | named "could not start yt-dlp: <the system's reason>" and classified before every arm that reads the reason's words ("Resource temporarily unavailable" is not a missing video) | `utils::error` table rows; mutation | reviewed |
| R-17 | S-2's check of a `206`'s validator took an unquoted `ETag`, or a `Last-Modified` the server makes per reply, as the file's version: every honest reply then read as a changed file (found by the code re-review, before any release) | Medium | the validator is a strong, quoted `ETag`, else a `Last-Modified` that is not within a second of the reply's `Date` (RFC 9110 13.1.5, 8.8.2.2, read 2026-12-04; a date ahead of `Date` is still used, found by the final re-review) | `only_a_validator_that_identifies_a_version_is_sent_as_if_range`; three mutations | reviewed |

## Validation

| ID | Item | Evidence | Status |
|----|------|----------|--------|
| V-1 | GUI in the real window, Dark and Light | `examples/window_shots.rs` at `a533930`: 23 captures of the real GPU-drawn window (New Download, a real video's preview, Queue, History, Settings, both update notices; both themes; 800x500 to 1440x900), every one looked at by the agent, not by a person. The download ends before the "active" Queue capture, so a row in progress is not among them. A first run at `864e3ac` was made while the display slept: macOS drew no new frame, and three captures repeated the one before them; this run kept the display on, and the only two captures that are the same picture are `04-queue-active-dark.png` and `05-queue-done-dark.png`, for the reason above (22 different pictures). `tests/gui_headless.rs` (`gui_scenarios`) passes in the final gates | done |
| V-2 | Media with the real tools | at `864e3ac` (those two logs carry no commit id) and again at `7937a42` (its log does), with the pinned tools: `staging_tests::real_tools_keep_hls_and_dash_files_in_temp` and `real_youtube_preview` pass (ignored by default; network). On the candidate: `check-bundle.sh --youtube` (a public YouTube video as H.264/AAC MP4), and the command line on local fixtures (direct MP4 with the same bytes, a page through yt-dlp as MP4 and MP3, three failures, a disk filling mid-transfer). Not tested: sites that need a sign-in, DRM (not supported) | done |
| V-3 | Benchmarks against the published 0.12.0 | `PERFORMANCE_BASELINES.md`, "M1 candidate": through the CLI, no change measured in transfer time (a difference under about 0.1 s on 1.5 s would not be seen), CPU time, memory or `--version` time; no speed claim. The queue, the command loop and the window's start were not timed | done |
| V-4 | Independent reviews | "Reviews" below | done |
| V-5 | Dependencies | no dependency change; `cargo audit` exit 0; bundled tools are the pinned, checksum-verified versions of 0.12.0 | done |
| V-6 | Final gates on the final tree | "Final gates" below | done |
| V-7 | Universal candidate, `.dmg`, SHA-256, upgrade test on a copy of the real profile, rollback | `RELEASE_CANDIDATE.md`, "M1 candidate": `Rustloader-0.12.0-dev-a533930.dmg`, all checks pass; the published 0.12.0 was then started on the profile copy the candidate had been started on (it had added only `rustloader.lock`) and left it unchanged; not installed, not signed, not released | done |

## Reviews

Nine independent runs: seven reviews of the code, documents and packaging,
one of the benchmarks, and a cold check of the closing documents against the
logs. None found a Critical defect in the M1 changes; every High and Medium
finding is fixed or listed here. Their reports are kept beside the candidate
(`dist/m1-candidate-a533930/evidence/reviews/`).

| Review | Scope | Outcome |
|--------|-------|---------|
| Security | first three M1 commits | S-5 (sweep could remove a live install of 0.12.0), S-6, S-7, S-8, R-6 and two range-reply gaps: fixed |
| Download engine | same | ten findings: fixed (S-2 additions, R-11 … R-16); three accepted, below |
| Concurrency / Rust | same | R-10 and two tests that didn't test their fix: fixed; `block_in_place` in `Drop` confirmed sound (no `LocalSet` in the tree) |
| macOS app and CI | same | S-9, build-script defects, minimum macOS, first-run steps, stale documents: fixed or recorded (BLK-5 … BLK-8) |
| Code re-review | the fixes above | nothing Critical or High. R-17 (Medium) and the R-10 test, R-12 scope, R-16 text and R-6 limit: fixed. Three Low accepted, below |
| Documents and packaging re-review | the fixes above | nothing Critical or High. Eighteen findings, all verified: stale statements in the invariants, architecture and public documents corrected; the build script refuses a release-named build of a changed tree and labels builds the way `build.rs` does; the release workflow builds `--locked` |
| Final delta re-review | the two re-reviews' fixes | nothing Medium or above. Eight Low, all verified. Fixed: a `Last-Modified` ahead of `Date` lost its check (R-17), a yt-dlp start failure could read as a missing video (R-16), the build script named a release without git, CI now tests `--locked`, the retry of a passing file error has its test (R-12). Three accepted, below |
| Performance | the benchmark logs and scripts, and the diff of the transfer path | nothing Critical; no work added per chunk, write or request. Three High, all about the method and all verified: the slow runs were one failed first request plus the 2 s retry; strict alternation had put them on one build; the benchmark covers the CLI's direct download only. Four Medium: the memory figure was yt-dlp's (re-measured); the machine was not idle (stated); the comparison's resolution was not stated (now about 0.1 s, from the follow-up runs); Pause waits in the command loop (accepted, below). Followed up with runs in a random order and a control arm (the script that became `tools/bench/ab.py`): 23 of 120 runs had a failed request with the test server's listen queue of 5 and none of 156 with 128 (run one after the other, not interleaved), so the queue is fixed; no difference between the builds was measured (candidate minus 0.12.0: −0.13 to +0.09 s on 1.5 s). The reviewer had ruled the queue out because the kernel's overflow counter read 0: read without privileges on this Mac, every TCP counter of `netstat -s` reads 0, packets sent included. `PERFORMANCE_BASELINES.md` |
| Document claims (cold check) | the closing documents, the pull request text and the candidate's manifest, against the logs and the code | First pass: NO-GO as written; the benchmark arithmetic held. Refuted and corrected: "0.12.0 reads the database afterwards" had only been `sqlite3` (the published 0.12.0 was then run on the copy: `rollback-test.sh`, pass); "merged into dev", written before the merge; the pull request text on the release workflow, the actor and the mutation checks; an accepted item that said 0.12.0 sent no validator. Imprecise and reworded: `If-Range` credited to M1 (0.12.0 sent it) and ten more statements. Evidence added where none was kept: signature and image checks, labelled memory and capped runs, the review reports, the first rounds' mutation runs, and a mutation check of R-11, which had none. Second pass: GO after wording fixes, which are made: what 0.12.0 already did with process groups, Gatekeeper not tried on this build, what the rollback run shows |

Accepted or deferred, with the reason:

- A server that sends only a weak `ETag` and no `Last-Modified`: a same-length
  replacement mid-download is not detected (`If-Range` may not carry a weak
  tag). Recorded in KNOWN_ISSUES ISSUE-013.
- A reply with no length at all, from a server that never gave one, can't be
  told from a cut transfer. Same entry.
- The resume record is written in place, not through a temporary file and a
  rename: a crash mid-write leaves a record that fails to parse, and the
  download starts over (tested). A rename would add another in-flight name
  to the cleanup list (I-13) for no gain in correctness.
- `organize_leftovers` runs before the actor's command loop and updates
  history rows after all moves. The move is a rename inside the library, and
  the event log is the record a restart reads; a crash in between leaves a
  history row with the old path. Low; deferred.
- `open_path` checks that the path exists on the window's thread (one
  `stat`). Low; the headless test relies on the immediate message.
- The pause/resume test proves the process tree is gone after Pause, not
  that `block_in_place` is what keeps the workers free.
- A server that answers the probe with a range but the whole-file request
  with a `200` that has no `Content-Length` now fails (refused, retried, then
  an error) where 0.12.0 used the reply. Using it would let a cut reply's
  bytes count as progress to resume from. Low; no such server was met.
- After a segment is reset to byte 0, the retry clock keeps its old mark until
  the refetch passes it, so a whole-file refetch that drops after more than
  300 s gives up. Starting the clock again there would let a server that
  keeps resetting the segment run forever. Low.
- Whether `/usr/bin/open` waits while macOS shows its first-open prompt for a
  marked app or script was not tested (it needs a person at the prompt). The
  limit is five minutes for that reason; past it the app reports that the
  system took too long, and the prompt stays.
- A `Last-Modified` the server makes per reply, but stamps a second or more
  before `Date`, still reads as a version, and the download stops as
  "changed". 0.12.0 sent the same `If-Range` but used a `206` without
  reading its validator, so for a server that ignores `If-Range` this is a
  download 0.12.0 completed and M1 stops (DEC-23, ISSUE-013). Low; no such
  server was met.
- For a server with a per-reply `Last-Modified` the resume record never
  matches again, so Pause and Resume start the file over. The free-space
  check then runs before the partial file is emptied, so a large
  part-downloaded file can be refused for space that emptying it would give
  back. Safe (nothing is resumed onto other bytes). Low; deferred.
- `scripts/build-macos-app.sh` looks only at tracked files for its
  clean-checkout rule (the owner's checkout has untracked files of its own),
  and finds cargo's output through `CARGO_TARGET_DIR` only. An untracked
  `.cargo/config.toml` or `rust-toolchain.toml`, or a target directory set
  elsewhere, is not seen. Low.
- `softprops/action-gh-release` is pinned by tag (`@v1`), not by commit.
- Pause waits in the command loop until the download has stopped, 5 s at
  most (R-3), as Cancel and Remove did in 0.12.0; a command sent meanwhile
  waits behind it. How long that takes in practice was not timed. Low.
- TLS for the app's own requests is the system's (reqwest's default backend,
  native-tls): the `rustls-tls` feature is compiled in but never selected.
  Documents that said "rustls" are corrected; changing the backend is not an
  M1 change.

## Decisions

DEC-21 … DEC-26 and BLK-5 … BLK-8 in `BLOCKERS_AND_DECISIONS.md`.

## Final gates

`tools/local-ci/run.sh --e2e` on `7937a42`, the last code commit (2026-12-04,
the maintainer's Intel Mac, macOS 13.7.8). The same run had passed on
`864e3ac`; between the two are documents, the benchmark scripts
(`tools/bench`, which no gate runs) and one line of `src/main.rs`, the
Windows fix below. The commits after `7937a42` change documents only.

| Gate | Result |
|------|--------|
| `cargo test --all` | 504 passed, 0 failed |
| `cargo clippy --all-targets --all-features -- -D warnings` | pass |
| `cargo fmt --all -- --check` | pass |
| `cargo audit` | exit 0: no vulnerability, 19 allowed warnings |
| Release binary holds SQLite 3.54.1 only | pass |
| End-to-end on the release binary: a write into the data folder refused, the same file saved elsewhere, a `yt-dlp.conf` in the working directory ignored, a stray WAL refused, an unreadable database reported, a normal start with a 0700 data folder | pass, all |

- The test build carried no debug information (`CARGO_PROFILE_DEV_DEBUG=0`):
  the disk had no room for it. Code and tests are the same.
- An earlier run, on `4bdbc93`, failed one end-to-end check. "Unreadable
  database reported" required, when nobody answers the dialog, a data folder
  holding the database alone; since I-14 it also holds `rustloader.lock`. The
  check was stale, not the app, and `864e3ac` corrects it. The run on
  `603c751` had passed because that time the dialog was answered.
- CI now tests with `--locked`; `cargo metadata --locked` exits 0 here.
- GitHub's runners, on pull request #113:
  - First run (`f2909b7`, the tree of `129cb68`). Passed: tests, clippy, fmt
    and the runtime smoke (`--version` and one CLI download) on
    `macos-latest` (Apple Silicon) and on `macos-15-intel`; tests, clippy,
    fmt and the smoke on Ubuntu; the audit. Failed: both Windows jobs, which
    did not compile (E0433, twice). The start-up sweep M1 added to `main`
    (S-5) called `utils::engine_update`, a module built on Unix only
    (`#[cfg(unix)]`), from a statement built everywhere. No local gate
    builds for Windows, so nothing here could show it, and no review
    reported it.
  - Fixed in `7937a42`: the statement carries the module's own
    `#[cfg(unix)]`. On macOS and Linux the guard is true, so the statement
    is compiled as before.
  - Second run (`869c66d`, the tree of `7937a42`). All nine jobs passed.
    Tests, with clippy and fmt: 504 passed on `macos-latest` (Apple Silicon,
    the macOS 26 image) and 504 on `macos-15-intel`, 494 on Ubuntu, 443 on
    Windows (tests that need Unix or macOS are not built elsewhere;
    `tests/gui_headless.rs` is Unix-only). The runtime smoke passed on all
    four, and the audit.
  - The job results and logs of both runs are kept beside the candidate
    (`dist/m1-candidate-a533930/evidence/ci-113/`).

## Release

M1 was released as v0.13.0 on 2026-12-04 (`main` `62cb4fe`, pull request
#114, with the release branch's corrections). S-1 and S-6 have advisories:
GHSA-8fgx-29w9-5q5p and GHSA-hmgv-28qg-whmp. The release's record is in
`CURRENT_STATE.md`.
