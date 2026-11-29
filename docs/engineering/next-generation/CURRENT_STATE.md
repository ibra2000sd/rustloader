# Current state (verified 2026-11-28)

- **`main`:** `46228a2`, version 0.11.0, the latest release v0.11.0 (2026-07-06). CI at `46228a2` is green on ubuntu/macOS/Windows: tests, runtime smoke and Security Audit (TESTED, run on push).
- **Stack:** Rust + Tokio; Iced 0.12 GUI; sqlx 0.9.1 with SQLite 3.54.1; native segmented HTTP engine (reqwest 0.12 with rustls); yt-dlp as an external process; Chrome MV3 extension plus a loopback bridge (DOCUMENTED, from `Cargo.toml` and the source).
- **Tests:** 340 Rust tests on `main` (TESTED); integration tests in `tests/` (7 binaries).
- **Audit:** the full product audit with issue register AUD-01…AUD-27 is in PR #102, `docs/audit/2026-11/`.
- **Scorecard at audit time:** 2.4/5 overall, beta as a macOS media downloader and alpha as a general download manager (see #102).
- **Not present (DOCUMENTED by grep, #102):**
  - BitTorrent;
  - a bandwidth limit, scheduler, proxy setting or checksum verification;
  - a system tray;
  - keyboard shortcuts;
  - i18n/RTL;
  - signed releases.
