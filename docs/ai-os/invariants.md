# Invariants

Things that must stay true across changes. Breaking one is either a bug or a
deliberate decision that needs an ADR. Each is grounded in current code at
`1c038e2`.

## I-1 — Every external-process call is timeout-bounded and kills on timeout
No `Command::output()` / `child.wait()` may await a spawned binary without an
upper bound and a guaranteed kill. Current compliant sites:
- Extraction: all four yt-dlp calls go through `run_bounded(cmd,
  EXTRACTION_TIMEOUT=60s)` with `kill_on_drop(true)` (`extractor/ytdlp.rs`,
  PR #23).
- Download: `download_via_ytdlp` uses `timeout(1800s, child.wait())` +
  `child.kill()` (`downloader/engine.rs`). For the queue's downloads yt-dlp
  leads its own process group, and a timeout, Cancel, Remove or Pause kills
  the group, then waits at most 2 s for it to exit (`YtDlpChild`, I-13).
- Probe: ranged GET wrapped in `timeout(10s, …)`.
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
restart). Don't introduce in-place rewrites of the log.

## I-7 — Cookie args come from one place
yt-dlp cookie flags are produced only by `CookieConfig` and applied identically to
every yt-dlp invocation (extraction and download). Don't hand-assemble
`--cookies*` flags at a call site. `default()` must keep emitting nothing.

## I-8 — Never write a non-media response as a media file
The Content-Type routing guard (PR #14) refuses to save an HTML/non-media response
as the output media file. Preserve this guard.

## I-9 — Third-party binaries are integrated at arms-length (external subprocess)
External tools (yt-dlp today; aria2 if adopted) are invoked as **separate
processes** located via bundle/PATH detection — not linked or statically
incorporated. Copyleft (GPL) binaries are **not bundled** into the distribution.
See [`adr/0002-external-subprocess-no-gpl-bundling.md`](adr/0002-external-subprocess-no-gpl-bundling.md).

## I-10 — CI is the gate, on three OSes
A change is not "done" until `cargo test --all`, `cargo clippy --all-targets
--all-features -- -D warnings`, `cargo fmt --all -- --check`, and `cargo audit`
pass on ubuntu/macOS/windows. Clippy runs `-D warnings`.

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
or remux dies with it. Cancel and Remove wait for the group to exit, at most
2 s, before they delete the files. This is Unix only: Windows would need
a Job Object, and there an ffmpeg can still outlive Cancel and keep the
folder (BLK-4). The CLI's yt-dlp stays in the terminal's group, so Ctrl+C
still reaches it. A finished file that couldn't be organized stays in its task
folder and is logged as completed there. Tasks queued before this existed
(output directly in the chosen folder) keep their path until they finish. The
CLI writes into its own `-o` folder and is outside this rule.

---

### Formerly-tracked gap, now closed
- **Cross-session resume correctness** (F-DL-002/#28 → B-DL-001/#29 →
  F-DL-003/#30, then PERF-2 / ADR 0005): a segment resumes only after the
  bytes it has written, and only with a `206` that starts where it asked
  (`content_range_start_ok`); otherwise it starts that segment over. All
  segments write into one `<output>.merging` file, and the `resume_guard`
  sidecar (`{schema 3, url_hash, file_size, segment_count, validators,
  written[]}`) records each segment's progress. That progress is trusted only
  if the sidecar describes this exact download, has one entry per segment,
  and the file still has the full length; each entry is clamped to its
  segment. A segment's `written` count is raised only after its bytes are
  written, a save flushes the file before writing the sidecar, and no segment
  writes past its own end. Anything else (including
  the older one-`.partN`-per-segment layout) starts clean. A regression here is
  a bug against these checks, not a missing feature.
