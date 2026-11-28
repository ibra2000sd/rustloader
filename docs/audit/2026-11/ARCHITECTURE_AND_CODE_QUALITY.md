# Architecture and code quality

## Shape

```
Iced GUI ──BackendCommand──▶ BackendActor ──▶ QueueManager ──▶ DownloadEngine ──▶ native HTTP (reqwest/rustls)
   ▲                             │                │                  └──────────▶ yt-dlp process (+ ffmpeg)
   └────────BackendEvent─────────┘                ├──▶ EventLog (append-only JSONL, I-6)
Browser extension ─HTTP(loopback, token)─▶ Bridge └──▶ SQLite (history, settings)
```

- The GUI never touches the engine directly. Every action is a `BackendCommand` over a bounded channel. Since #90, a refusal is shown to the user instead of being dropped.
- Queue state is **event-sourced**: an append-only log is replayed at start, and an in-flight task comes back as `Paused` (I-6). SQLite holds history and settings.
- yt-dlp and other GPL tools are used only as **external processes** (ADR 0002). That keeps the binary's licence free, at the cost of a process boundary for all media work.

## What is strong

- **Written invariants** (`docs/ai-os/invariants.md`) that the code actually follows:
  - every wait is bounded (I-1);
  - progress has a single contract (I-3);
  - a lock order between queue and `active_downloads` (I-5);
  - an append-only log (I-6);
  - cookies come from one source (I-7);
  - a guard against non-media downloads (I-8).
- **Bugs are fixed with regression tests.** Almost every one of the 24 PRs this cycle added a test that fails on the old code.
- **No shell in production code.** Every subprocess gets its arguments as argv, every wait is bounded, and every child is killed on drop.
- **Few panic sites outside tests.** About 11 `unwrap`/`expect` calls, mostly lock poisoning and client construction. The one that matters is AUD-14 (database init).

## What is weak

1. **`engine.rs` is 3,874 lines** and carries probing, routing, the single-stream path, yt-dlp orchestration, naming and publishing. `gui/app.rs` is 2,023 lines with one large `update` match. Both are where the merge conflicts of this cycle happened.
2. **Configuration is read once.** The backend is built from launch settings and cannot be reconfigured (AUD-04). A settings change should be a command like every other action.
3. **Two persistence mechanisms with no migrations.** Neither the JSONL log nor the SQLite schema is versioned (AUD-15), and the log does not `fsync` (AUD-11).
4. **The merge-based segment design** costs 2× disk I/O and a separate assembly phase (PERF-2), and resume identity is weak (AUD-01). Positional writes into a pre-allocated file would remove the merge, its temp file and its cancel window.
5. **GUI framework debt** (AUD-06). iced 0.12 pins old wgpu/web-sys (the SQLite security fix in #103 needs a stub to work around it), cannot shape text input, and accounts for most audit warnings.

## Process findings from this cycle

- **`main` was broken by a semantic merge conflict.** #85 and #89 each passed CI alone; together they failed to compile (E0063). Fixed by #99.
  - **Remedy:** require branches to be up to date before merging (GitHub "Require branches to be up to date"), or use a merge queue, so CI runs on the combined tree.
- **Squash merges of stacked branches** break their ancestry and force manual conflict work. Each PR in this cycle was re-verified on its updated tree before merging, and the merged `main` tree was compared hash-for-hash with the tested tree.
- **One flaky test** (Linux `ETXTBSY`) is fixed in #101; the same exposure in the lib suite is AUD-16.

## Recommendations, in order

1. Turn on "require up-to-date branches" (or a merge queue) on `main`.
2. Split `engine.rs` along its existing seams (probe, naming/publish, the yt-dlp path) before PERF-2 changes it.
3. Add `BackendCommand::UpdateSettings`.
4. Version the database schema (`PRAGMA user_version` plus ordered migrations) before the next schema change.
5. Plan the iced 0.14 upgrade as its own milestone. It touches every view.
