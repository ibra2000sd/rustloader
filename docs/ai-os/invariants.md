# Invariants

Things that must stay true across changes. Breaking one is either a bug or a
deliberate decision that needs an ADR. Each is grounded in the current code.

## I-1 — Every external-process call is timeout-bounded and kills on timeout
No `Command::output()` / `child.wait()` may await a spawned binary without an
upper bound and a guaranteed kill. Current compliant sites:
- Extraction: all four yt-dlp calls go through `run_bounded(cmd,
  EXTRACTION_TIMEOUT=60s)` with `kill_on_drop(true)` (`extractor/ytdlp.rs`,
  PR #23).
- Download: `download_via_ytdlp` uses `timeout(1800s, child.wait())` +
  `child.kill()` (`downloader/engine.rs`). For the queue's downloads yt-dlp
  leads its own process group, and a timeout, Cancel, Remove or Pause kills
  the group, then waits at most 2 s for it to exit (`YtDlpChild`, I-13). That
  wait runs through `block_in_place`, so on the app's multi-thread runtime it
  doesn't keep a worker's other tasks waiting. The groups running now are also killed when the app
  ends (`stop_downloads_at_exit`: `atexit`, SIGTERM, SIGINT, SIGHUP). A crash
  or a forced quit of the app still leaves them.
- Probe: ranged GET wrapped in `timeout(10s, …)`.
- Opening a file, folder or page: the system's launcher (`/usr/bin/open` on
  macOS) runs under `run_launcher` in `gui/app.rs`, 5 minutes at most (it may
  be waiting for the user at macOS's first-open prompt, I-15), with
  `kill_on_drop(true)`.
Any new subprocess (e.g. an aria2 integration) inherits this rule. See
[`adr/0003-bound-all-external-process-calls.md`](adr/0003-bound-all-external-process-calls.md).

## I-2 — The GUI never drives the engine directly
All GUI→work flow is `BackendCommand` over the channel to `BackendActor`; all
work→GUI flow is `BackendEvent`. Don't call engine/queue methods from GUI code, and
don't block the GUI thread on async work.

## I-3 — The progress/command contract is stable
Any download backend must **emit** `DownloadProgress` (fields per
`progress.rs`) at ~1s cadence and **accept** pause/resume/cancel with the current
semantics. A backend that downgrades progress granularity or pause/resume fidelity
is a **regression**, not a neutral swap.

## I-4 — `QueueManager` is the single source of truth for task state
Task status lives in the queue FSM (`TaskStatus`), not scattered across GUI/engine.
Transitions go through `QueueManager` and are logged to the `EventLog`.

## I-5 — Locking hierarchy: queue (L2) before active_downloads (L1)
Acquire the queue lock before the `active_downloads` lock, never the reverse.
This ordering is the documented deadlock-avoidance contract (roadmap v0.4).

## I-6 — Event log is append-only and corruption-tolerant
`queue/events.rs` is JSONL append-only; `rehydrate()` must skip malformed lines
and continue. Previously-`Started` tasks rehydrate as `Paused` (no auto-blast on
restart). Don't introduce in-place rewrites of the log. A last line that a
crash cut short, even inside a character, is one malformed line: the log is
read as bytes, and opening it ends an unfinished last line before anything is
appended.

## I-7 — Cookie args come from one place
yt-dlp cookie flags are produced only by `CookieConfig` and applied identically to
every yt-dlp invocation (extraction and download). Don't hand-assemble
`--cookies*` flags at a call site. `default()` must keep emitting nothing.

## I-8 — Never write a non-media response as a media file
The Content-Type routing guard (PR #14) refuses to save an HTML/non-media response
as the output media file. Preserve this guard.

## I-9 — Third-party binaries are integrated at arms-length (external subprocess)
External tools (yt-dlp, ffmpeg, ffprobe, deno; aria2 if adopted) are invoked
as **separate processes** located via bundle/PATH detection — never linked or
statically incorporated into Rustloader's own binary.

The macOS app bundles those four under `Contents/Resources/bin`, as published
except that a tool's two per-architecture builds are joined into one file.
Two of the bundled builds are GPLv3+ (checked 2026-12-04): yt-dlp's
PyInstaller build, by its README's Licensing section, and the ffmpeg/ffprobe
build, configured `--enable-gpl --enable-version3`. This text used to say no
GPL binary is bundled; that was the intent of ADR 0002, not what every release
since the first `.dmg` has shipped. From v0.13.0 the redistribution is meant
to follow the licence's terms (DEC-28 in
`docs/engineering/next-generation/BLOCKERS_AND_DECISIONS.md`; no lawyer has
reviewed it): the bundle
carries `THIRD-PARTY-NOTICES.txt`, `GPL-3.0.txt`, deno's licence and the
licences of the Rust crates compiled into Rustloader
(`scripts/build-macos-app.sh`; `tools/local-ci/check-bundle.sh` fails without
them), and each release offers the source of the two GPL builds as files
beside the `.dmg` (`scripts/bundled-tools-source.py`, `RELEASING.md`). A
release whose `.dmg` is published without those two archives breaks this
invariant. A new bundled tool, or a changed pin of one, gets its entry in the
notices and, when it is GPL, its source archive. See
[`adr/0002-external-subprocess-no-gpl-bundling.md`](adr/0002-external-subprocess-no-gpl-bundling.md).

## I-10 — CI is the gate, on macOS
A change is not "done" until `cargo test --all`, `cargo clippy --all-targets
--all-features -- -D warnings` and `cargo fmt --all -- --check` pass on
macOS, on both Apple Silicon and Intel runners, and `cargo audit` passes (one
job; it reads `Cargo.lock`, so its runner doesn't matter). Clippy runs
`-D warnings`. macOS is the only released platform after v0.12.0. The ubuntu
and Windows jobs keep running as a portability check of the shared Rust code:
they report but do not fail the workflow, and a change that breaks them says
so in its PR. `main` has no branch protection or ruleset (checked 2026-12-04),
so GitHub enforces none of this: the maintainer reads the checks before
merging.

## I-11 — No fabricated SHAs, CI results, or test output
Documented prior failure mode. Every claimed SHA/CI/test result is backed by a
real command. (Operating rule #2 in CLAUDE.md, repeated here because it is a
correctness invariant for this project, not just etiquette.)

## I-12 — Downloads never land in the data directory
The data directory (`utils::try_app_support_dir`) holds the SQLite database,
the journal/WAL files SQLite keeps beside it, the event log and the bridge's
cookie files. SQLite reads a sibling `-wal`/`-journal` back as part of the
database, so a downloaded file with such a name would rewrite it. The engine
refuses any output directory that is, or resolves into, the data directory
(`ensure_output_dir`, symlinks/`..`/case resolved); the GUI refuses it
earlier with the same check. There is no fallback data directory: if no
private per-user location can be established, the GUI does not start, and it
also refuses to open the database while a `rustloader.db-wal` exists, since
Rustloader never uses WAL mode.

One folder in it holds downloaded content by design: `components/yt-dlp/`, video-engine updates the user asked for (`utils::engine_update`). Every name there is fixed or a validated version, nothing a download or a user-chosen path names is written there, and an archive is unpacked only after its published SHA-256 matches, into a staging folder that is checked (no links, nothing outside it) and then renamed into place. It sits one folder below the database, so it cannot collide with SQLite's `-wal`/`-journal` siblings.

## I-13 — Nothing unfinished lands in the user's download folder
A download the backend queues is written in `<library>/Temp/<task id>/`,
where `<library>` is `<chosen folder>/Rustloader`, or the chosen folder itself
when it is named `Rustloader` (`utils::staged_output_path`). The actor applies
it when it creates the task, so the event log carries the staged path and a
restart resumes from the same files. yt-dlp gets an absolute `-o` into that
folder: it writes its `.part`, `.ytdl`, fragments and ffmpeg intermediates
beside its `-o`, and it ignores `--paths` when `-o` is absolute (its README,
checked 2026-12-02). `-P home:` is not used, because yt-dlp would then read a
`yt-dlp.conf` from that folder. The native engine's download file, `.part0`
and resume sidecar are keyed to the same path.

Only the organizer moves a finished file into the library's `Videos`/`Audio`
tree (`FileOrganizer::rooted_for`), never over an existing file. The task
folder's in-flight files are then deleted (`QueueManager::clear_task_temp_dir`).
They are also deleted on Cancel and Remove, but never on Pause or failure.
The cleanup deletes only names on the in-flight list (`is_in_flight_file`:
`.part`, `.ytdl`, `.part-FragN`, `.f<id>.<ext>`, `.temp.<ext>`, `.part<N>`,
`.merging`, `.rustloader-resume`). It never deletes the finished output
(`<stem>.<ext>`), leaves a task folder that is itself a symlink alone, and
unlinks rather than follows a symlink inside it. A queue download's yt-dlp
leads its own process group (`DownloadEngine::with_ytdlp_process_group`, set
by `QueueManager::new`). Cancel, Remove and Pause drop the download, which
`SIGKILL`s the whole group, so an ffmpeg yt-dlp started for a merge, fixup
or remux dies with it. All three wait for the dropped download, at most 5 s
(`QueueManager::wait_stopped`; the drop itself waits at most 2 s for the
group to exit): Cancel and Remove before they delete the files, Pause before
it returns, so a Resume doesn't meet a dying ffmpeg unless the group outlives
both waits. This is Unix only: Windows would need
a Job Object, and there an ffmpeg can still outlive Cancel and keep the
folder (BLK-4). The CLI's yt-dlp stays in the terminal's group, so Ctrl+C
still reaches it. A finished file that couldn't be organized stays in its task
folder and is logged as completed there; the next start moves it
(`QueueManager::organize_leftovers`: only the path recorded for a completed
task, and only out of that task's own folder, never a file picked by its
name). Tasks queued before this existed
(output directly in the chosen folder) keep their path until they finish. The
CLI writes into its own `-o` folder and is outside this rule.

## I-14 — One GUI process per data folder
The GUI takes an exclusive lock on `rustloader.lock` in the data directory
(`utils::lock_instance`, `File::try_lock`; opened with `O_NOFOLLOW`, never
through a symlink) before it opens the database, clears what a cut-short
engine update left, or starts the backend, and holds it until the process
ends. A second launch says Rustloader is already running
and exits. Three things rest on it: the event log has one writer (I-6), the
browser bridge binds a fixed list of ports, and an engine update never prunes
"the version this launch runs" (I-12's `components/`). CLI mode takes no
lock: it writes none of them. It does run an installed engine update, which
later installs in the app could prune during a long command-line run. A data folder that can't be locked at all (some
network volumes) starts anyway, with a warning. v0.12.0 and earlier take no
lock, so a newer build can't tell that one of them is running. For that
reason the startup sweep (`engine_update::sweep_leftovers`) removes only
update files whose own entry was last changed an hour or more ago: newer ones
may belong to an install running in such a process.

## I-15 — A finished queue download is marked as downloaded (macOS)
When the queue completes a file it sets `com.apple.quarantine` on it, where
the file ends up (`utils::platform::mark_downloaded`, the same form browsers
write: flags `0081`, time, `Rustloader`). "Open File" hands a server-named
file to the system; with the mark, macOS applies its first-open check
(Gatekeeper) to an app, script or disk image. Best effort: a volume that keeps no extended attributes
gets a warning in the log, not a failed download. The CLI does not set it.

---

### Formerly-tracked gap, now closed
- **Cross-session resume correctness** (F-DL-002/#28 → B-DL-001/#29 →
  F-DL-003/#30, then PERF-2 / ADR 0005): a segment resumes only after the
  bytes it has written. Every ranged reply, first request or resume, is
  checked before a byte of it is written (`range_reply`): a `206` must say
  which bytes it carries (`Content-Range`), start where it was asked to, not
  run past the segment's end, and, when it gives the file's length, give the
  probed one. A
  `Content-Range` that is missing or can't be read is refused; another length
  means the remote file changed. A `200` is used only as the whole file: at
  byte 0 of a segment that is the whole file, with a `Content-Length` equal
  to the probed size. When the probe gave a validator, a
  `206` carrying a different one stops the download (`RemoteChanged`), as a
  `200` to `If-Range` does. The validator is a strong `ETag` (a quoted
  string), otherwise the `Last-Modified` date unless it is within a second
  of the reply's own `Date` (RFC 9110 sections 13.1.5 and 8.8.2.2): such a
  date is made per reply and names no version. (A date well ahead of `Date`
  is a clock that disagrees, and is used.) A refused reply is retried and keeps the bytes
  already written. The retry ceiling (300 s) counts only time without real
  progress (`failing_for` starts over after 1 MiB written), and a local
  file error that retrying can't fix (a full disk or quota, no permission, a
  read-only volume, a missing file) is not retried. All
  segments write into one `<output>.merging` file, and the `resume_guard`
  sidecar (`{schema 3, url_hash, file_size, segment_count, validators,
  written[]}`) records each segment's progress. That progress is trusted only
  if the sidecar describes this exact download, has one entry per segment,
  and the file still has the full length; an entry past its segment's size
  discards the record. A segment's `written` count is raised only after its bytes are
  written, a save flushes the file before writing the sidecar, and no segment
  writes past its own end. Anything else (including
  the older one-`.partN`-per-segment layout) starts clean. A regression here is
  a bug against these checks, not a missing feature.
