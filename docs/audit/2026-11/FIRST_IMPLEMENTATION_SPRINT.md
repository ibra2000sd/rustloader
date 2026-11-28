# First modernization sprint — "Correct and fast direct downloads"

**Length:** two weeks.

**Goal:**
- Close the only P1 corruption path (AUD-01) and the P1 launch crash (AUD-14).
- Take the two cheap performance wins (PERF-1, PERF-3).
- Make Settings honest (AUD-04).
- Commit the benchmark, so every later performance claim is measured rather than asserted.

**Rule for each item:** one PR. Each PR adds a regression test that fails on today's `main`, and passes all four gates (`test`, `clippy -D warnings`, `fmt`, `audit`) locally and on the three-OS CI.

## Day 0 — maintainer actions (no code)

1. **Require branches to be up to date before merging on `main`**, or enable a merge queue. This is the only thing that prevents a repeat of the #85 + #89 breakage.
2. **Decide what to do about RUSTSEC-2026-0459 until M3:**
   - (a) a documented ignore in `.cargo/audit.toml`, linking AUD-05 and AUD-06; or
   - (b) accept a red Security Audit job.
   This audit recommends (a), so that a *new* advisory is not hidden behind a job that is always red.

## Items

**1. Commit the benchmark harness** (S, first)
- Copy `docs/audit/2026-11/bench/` into `bench/` (the range server and the driver).
- Record today's baseline, Scenarios A and B, in `bench/BASELINE.md`.
- **Acceptance:** `bench/run_bench.sh 0 18080 3` reproduces numbers within ±15 % of `PERFORMANCE_BASELINE.md` on the same machine.

**2. AUD-14 — a database failure is not a crash** (S)
- `initialize_database` errors reach a minimal error window. It names the database path and offers "Quit" and "Move the database aside and start fresh" (rename to `rustloader.db.broken-<timestamp>`, never delete).
- **Tests:** a database file that is not SQLite opens the error path, not a panic. The "move aside" path keeps the original bytes.

**3. AUD-01 — resume detects a changed file** (M)
- The sidecar stores `etag` and `last_modified` from the probe, and `ResumeIdentity` gets a new `schema_version`.
- Resumed segment requests send `If-Range`. A `200` reply already restarts the segment (the existing guard).
- An old sidecar without validators is treated as "cannot verify", so the download restarts and is not resumed blindly.
- **Tests:**
  - The server changes its body and `ETag` (same size) between two runs; the output must equal the new body.
  - The server never sends an `ETag`; behaviour is unchanged.

**4. PERF-1 — no yt-dlp probe for direct files** (S–M)
- When the native probe classifies a URL as direct media, take the name from `Content-Disposition` or the URL and skip `extract_info`. Today the CLI calls it for every URL.
- **Acceptance:** on the bench server, the CLI spawns no yt-dlp process, and Scenario A improves by about 2 s.
- **Test:** a `PATH` stub yt-dlp that records each invocation must not be called.

**5. PERF-3 — progress coalescing** (S)
- Emit progress at most every 100 ms per task, in both segment transfer and merge. Always emit the final 100 % event.
- **Acceptance:** fewer than 200 progress events for the 200 MiB file (25,601 today). I-3 contract tests still pass.

**6. AUD-04 — live settings** (S)
- Add `BackendCommand::UpdateSettings { max_concurrent, segments }`. The queue applies `max_concurrent` at once; the segment count applies to tasks started afterwards.
- **Tests:**
  - Raise the limit from 1 to 2 with two queued tasks, and the second one starts without a restart.
  - A new task uses the new segment count.

**7. Small fixes, one PR each** (S)

| Item | Change | Test |
|---|---|---|
| AUD-09 | Reset the stall clock on a change to `Downloading` | A row paused for 31 s is not `Stalled` right after resuming |
| AUD-07 | CLI `-f mp4` remuxes to MP4 | Argument-builder test; one real check with ffprobe |
| AUD-16 | Lib test stubs are written by a child process | — |
| AUD-24 | Windows reserved names are suffixed in both sanitizers | Unit tests for `CON`, `nul.txt`, `COM1` |
| AUD-26 | Lockfile bump: tokio, event-listener, rustix | `cargo audit` shows 3 fewer unsound warnings; full test suite |

## Not in this sprint, deliberately

- **PERF-2 (positional writes):** it rewrites the resume model, so it lands after AUD-01 proves the new sidecar.
- **The iced upgrade:** its own milestone (M3).
- **Signing:** needs a cost decision.
- **BitTorrent.**

## Sprint exit

- Items 1–6 merged.
- **Benchmark re-run:** Scenario A at or under 6 s (from 8.2 s), from PERF-1 and PERF-3 alone. That is a target to measure, not a promise.
- `docs/ai-os/status.md`, `backlog.md` and `KNOWN_ISSUES.md` updated in the same PRs.
