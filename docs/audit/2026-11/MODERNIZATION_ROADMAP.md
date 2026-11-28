# Modernization roadmap

The order is chosen so each milestone makes the next one cheaper or safer. The effort figures are estimates, not commitments.

## M0 — Stable baseline ✅ (this cycle)

- `main` compiles and passes CI on three OSes.
- 24 fix PRs merged and verified (#77–#100).
- The flaky test is fixed in #101 (open).

**Exit criterion:** `main` CI green except the known SQLite advisory.

## M1 — Correctness and safety · 1–2 weeks

- **Downloads:** AUD-01 (`ETag`/`If-Range`), AUD-02 (disk-space check), AUD-03 (`429`/`Retry-After`, per-host cap).
- **App:** AUD-14 (database failure is not a crash), AUD-04 (live settings), AUD-09, AUD-07, AUD-24, AUD-25.
- **Housekeeping:** AUD-10 (remove the aria2 flag), AUD-16 (lib test flake), AUD-23 (`deny.toml`), AUD-26 (three unsound advisories, lockfile-only).

**Exit criterion:** every item has a regression test that fails on the current code.

## M2 — Engine performance · 1–2 weeks

- **PERF-1:** no yt-dlp probe for direct files.
- **PERF-3:** progress coalesced to 10 Hz or less.
- **PERF-2:** pre-allocate the file and write each segment at its offset, then delete the merge step. This changes the resume model, so it lands with AUD-01.

**Exit criterion:** the committed benchmark (`bench/`) shows:
- unthrottled loopback within 1.5× of curl;
- per-connection caps within 1.5× of aria2c;
- CPU within 2× of aria2c.

## M3 — Platform and framework · 3–4 weeks

- **iced 0.12 → 0.14** (AUD-06). First prove, or disprove, that it unblocks sqlx 0.9.1, which carries the SQLite fix (AUD-05).
- **Then, on the new framework:**
  - Tray / background mode (AUD-19).
  - Keyboard shortcuts (AUD-22).
  - Notifications.
  - Drag-and-drop.
- **i18n with Arabic and RTL first** (AUD-17).
- **Schema versioning** (AUD-15) before any persistence change.

## M4 — Distribution · 2–3 weeks; signing needs maintainer decisions

- Build every artifact in CI, the `.dmg` included.
- Windows installer and Linux AppImage, both bundling yt-dlp, ffmpeg and Deno (AUD-20).
- Code signing and notarisation (AUD-18). The certificates are a cost decision.
- yt-dlp self-update from the app, verified against its GPG-signed checksums (AUD-21).

## M5 — Download-manager parity · 3–4 weeks

- Bandwidth limit (global and per download).
- Scheduler.
- Proxy setting.
- Checksum verification.
- Firefox and Edge extensions.
- Subtitles and a playlist picker in the GUI.
- Resume on the single-stream path (ISSUE-001).
- A bridge server-proof handshake (AUD-12).

## M6 — BitTorrent · 3–5 weeks

- librqbit in-process, `default-features = false` plus `rust-tls` (`TORRENT_ENGINE_AUDIT.md`).
- Torrent tasks go through the same command and progress contract (I-3) and the same event log (I-6).
- Validate every torrent path inside rustloader.
- Test against a local swarm only.

## Order and dependencies

- M1 and M2 can run in parallel, except that PERF-2 waits for AUD-01.
- M3 comes before M5's GUI items, so they are built once on the new framework.
- M4 can start any time after M1.
