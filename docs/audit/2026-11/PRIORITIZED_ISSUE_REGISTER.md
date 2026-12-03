# Prioritized issue register

Open issues on `main` after the 2026-11-28 integration (`0e3d23c`). Each entry was checked against the code at that commit.

- **Confirmed:** proven from code or reproduced.
- **Hypothesis:** not yet proven, marked as such.

**Priorities**
- **P1:** silent data corruption, or a crash with no recovery path.
- **P2:** a wrong result the user can see, a security exposure, or a competitive blocker.
- **P3:** polish, hygiene, or low reach.

**Effort:** S is under a day, M is a few days, L is a week or more.

## P1

**AUD-01 — resume cannot tell a changed file from the same file.** *Confirmed.* M.
- **Evidence:** `ResumeIdentity` holds only `{schema_version, url_hash, file_size, segment_count}` (`src/downloader/resume_guard.rs:27`). There is no `ETag`, `If-Range` or `Last-Modified` anywhere in `src/downloader`.
- **Failure:** a file replaced on the server with one of the same size resumes onto the old parts. The output is corrupt and no error is shown.
- **Fix:** store the `ETag` and `Last-Modified` in the sidecar and send `If-Range` on every resumed segment. The existing guard that requires `206` then restarts the segment.

**AUD-14 — a database that cannot be opened crashes the app at launch.** *Confirmed.* S.
- **Evidence:** `src/gui/app.rs:474-476` calls `initialize_database(...)` and then `.expect("Failed to initialize database")`.
- **Failure:** a corrupt, locked, read-only or full-disk `rustloader.db` produces a panic before any window exists. A Finder or Dock launch shows nothing at all.
- **Fix:** show an error window that names the file and offers "move aside and start fresh". Never delete the file automatically.

## P2

**AUD-02 — no free-space check before a download.** *Confirmed* (ISSUE-007). S. The transfer runs until a write fails mid-file. Fix: when the size is known, compare it with the free space on the output volume.

**AUD-03 — no back-off on `429` or `Retry-After`, and no per-host connection cap.** *Confirmed.* M.
- **Failure:** up to 16 segments × 5 concurrent downloads, so 80 connections to one host, all retried on a fixed 2 s timer.
- **Fix:** honour `Retry-After`, back off exponentially on `429`/`503`, and cap connections per host.

**AUD-04 — the "Max concurrent downloads" and "Segments per download" sliders do nothing until restart, and do not say so.** *Confirmed.* S.
- **Evidence:** the backend is built once from startup settings (`BackendActor::new`, `src/gui/app.rs:515`). `SaveSettings` only writes to the database (`app.rs:1325-1360`). `BackendCommand` has no variant that updates settings.
- Other settings carry an "Applies on next launch" note (`settings_view.rs:167`); these two sliders do not.
- **Fix:** add a `BackendCommand::UpdateSettings` that resizes the queue and changes the segment count for new tasks. At minimum, label both sliders.

**AUD-05 — RUSTSEC-2026-0459, bundled SQLite older than 3.54.** *Confirmed affected; fix in #103* (SQLite 3.54.1, no iced upgrade). An earlier "low exploitability" assessment was wrong; see `SECURITY_FINDINGS.md`.

**AUD-06 — the GUI framework is pinned to iced 0.12.0** (2024-02-15). The current release is **0.14.0** (2025-12-07, from crates.io today). *Confirmed.* L.
- The pin blocked a plain sqlx 0.9 upgrade (wgpu 0.19 pins `web-sys` 0.3.67). #103 works around it with a stub for sqlx's unused Postgres backend, which the upgrade should remove.
- It accounts for most of the 20 unmaintained/unsound audit warnings.
- `TextInput` cannot shape Arabic or CJK text (B-GUI-002).
- **Hypothesis to test first:** that iced 0.14 resolves the `web-sys` conflict with sqlx 0.9.1.

**AUD-08 — the native engine is overhead-bound.** *Confirmed by benchmark* (`PERFORMANCE_BASELINE.md`). M.
- 4.3× slower than aria2c under per-connection caps, with about 9× the CPU.
- Three causes, measured:
  - **PERF-1:** a yt-dlp probe runs before every direct file, costing 2.27 s.
  - **PERF-2:** writing then merging the parts costs 1.91 s and doubles disk I/O.
  - **PERF-3:** one progress event per 8 KiB, about 25,600 per 200 MiB.

**AUD-10 — `--experimental-aria2c` sends HTTPS through aria2 1.37.0**, which has unpatched 2026 CVEs, including CVE-2026-8367 (wrong certificate EKU accepted). *Confirmed.* S. Recommendation: remove the flag.

**AUD-12 — the browser bridge authenticates the extension but not the app.** *Confirmed design limit.* M. A local process that wins port 46150 can impersonate rustloader. Fix: a challenge-response on `/api/v1/ping`, a nonce plus an HMAC with the pairing token.

**AUD-17 — no localisation and no right-to-left layout; Arabic typed into inputs can render as tofu.** *Confirmed.* L.
- `grep` finds no i18n, locale or RTL code in `src/gui`.
- The input-shaping limit is the iced 0.12 issue above (AUD-06).

**AUD-18 — release artifacts are unsigned and not notarised.** *Confirmed* (ISSUE-009). M, plus certificate cost, which is the maintainer's decision.

**AUD-19 — no system tray; closing the window stops downloads and the bridge.** *Confirmed* (F-GUI-004). M.

**AUD-20 — Windows and Linux releases are bare binaries.** *Confirmed.* M.
- `release.yml` ships a `tar.gz` or `zip` holding one executable. There is no installer and no Linux package.
- yt-dlp, ffmpeg and Deno are bundled only in the hand-built macOS `.dmg`.

**AUD-21 — the bundled yt-dlp ages in place, with no in-app updater.** *Confirmed.* M. The shipped version is 2026.07.04; upstream is 2026.11.23. YouTube breakage then needs a full rustloader release.

**AUD-26 — three unsound dependency advisories can be cleared with a lockfile-only bump.** *Confirmed by a dry run.* S.
- tokio 1.52.3 → 1.54.1, event-listener 5.4.1 → 5.4.2, rustix 1.1.4 → 1.1.6.
- `cargo update -p tokio -p event-listener -p rustix@1.1.4`, the same pattern as #100.
- Not done during the audit, which forbids dependency upgrades.

## P3

**AUD-07 — CLI `-f mp4` saves `.webm`.** *Reproduced.* S. Fix: map it to `--remux-video mp4`, as the GUI already does.

**AUD-09 — a download paused for more than 30 s shows "Stalled" as soon as it is resumed.** *Confirmed from code.* S.
- `Message::ResumeDownload` (`app.rs:852`) does not reset `last_progress_at`.
- `TaskStatusUpdated` (`app.rs:824`) sets only the status.
- The stall check is `elapsed > 30 s` (`download_item.rs:19`).
- **Fix:** reset the clock when the status changes to `Downloading`.

**AUD-11 — the event log flushes but never calls `fsync`.** *Confirmed.* S.
- `writer.flush()` with no `sync_data` (`src/queue/events.rs:111`).
- A power loss can drop the last events. A torn last line is skipped safely (`events.rs:129-133`).
- The log is never compacted, but it holds only lifecycle events, so it grows slowly.

**AUD-13 — the docs claim a `429` rate limit on bridge authentication failures; there is none.** *Confirmed.* S. Fix the doc or the code.

**AUD-15 — the schema has no version and no migrations.** *Confirmed.* M. Only `CREATE TABLE IF NOT EXISTS`, with no `ALTER TABLE` or `user_version` in `src/database`. The first column change will need a migration framework.

**AUD-16 — the lib test suite can hit the same Linux `ETXTBSY` race fixed for the bin tests in #101.** *Confirmed exposure; not yet observed failing.* S. Stub writers in `engine.rs` (4) and `ytdlp.rs` (1) open a write fd that any concurrently spawning test can inherit. Fix: write stubs through a child process, so the test process never holds the write fd.

**AUD-22 — no keyboard shortcuts.** *Confirmed.* S. `grep` finds no keyboard handling in `src/gui`.

**AUD-27 — the status line is never drawn, so status messages are invisible.** *Confirmed.* S.
- `main_view` takes the message as `_status_message` and ignores it (`src/gui/views/main_view.rs:15`), and `settings_view` doesn't receive it.
- So "Settings saved", "Failed to save settings: …" and the startup dependency warnings (stale yt-dlp, no JS runtime) never reach the user.
- **Fix:** draw it, for example as a status bar or banner in the main view.

**AUD-23 — `cargo deny` is installed but has no `deny.toml`.** *Confirmed.* S. Add licence and source policy, since ADR 0002 makes licences load-bearing.

**AUD-24 — filenames are not checked against Windows reserved device names.** *Confirmed missing; effect on Windows untested.* S.
- Neither sanitizer (`src/cli.rs:225`, `src/utils/organizer.rs:378`) handles `CON`, `PRN`, `AUX`, `NUL`, `COM1-9` or `LPT1-9`.
- A video titled `CON` or `nul` becomes `CON.mp4` on Windows.
- **Fix:** suffix such stems (`CON_`) in both sanitizers. Better, merge the two sanitizers into one.

**AUD-25 — "Open file" and "Open folder" ignore failures.** *Confirmed.* S. `let _ = open::that(...)` (`src/gui/app.rs:945-969`): if the file was moved or no handler exists, the click does nothing. Fix: show the error in the status line.

## Missing capabilities (gaps, not defects)

These are listed so the roadmap can schedule them; see `COMPETITOR_GAP_ANALYSIS.md`.
- bandwidth limiting
- scheduling
- checksum verification
- a proxy setting
- subtitles and playlists in the GUI
- a Firefox extension
- BitTorrent
- resume on the single-stream and yt-dlp paths (ISSUE-001)

## Fixed this cycle

Twenty-four PRs, #77–#100, merged and verified. Full list in `RUSTLOADER_EXECUTIVE_AUDIT.md`. #101 (test flake) is open.
