# Rustloader — executive audit (2026-11-28)

## Bottom line

- **Rustloader is now a correct, buildable media downloader. It is not yet a competitive download manager.**
- `main` had been failing to compile since 2026-08-06. It is restored and green on Linux, macOS and Windows. Twenty-four defect-fix PRs are merged, each verified on its exact merged tree.
- The overall product score is **2.4 / 5** (`PRODUCT_SCORECARD.md`):
  - **beta** as a macOS media downloader;
  - **alpha** as a general download manager.

## State of `main`

- **HEAD:** `0e3d23c` (the #98 merge).
- **CI at `0e3d23c`, run 46108123223:**
  - `Test` and `Runtime smoke` pass on ubuntu, macOS and Windows.
  - `Security Audit` fails on exactly one advisory, RUSTSEC-2026-0459 (bundled SQLite, AUD-05). #103 fixes it by bundling SQLite 3.54.1 without the GUI-framework upgrade.
- **Locally**, on `main` plus the test-only change in #101: 339 tests pass, clippy (`-D warnings`) and fmt are clean.

## What was merged (24 PRs)

**2026-08-06 (11):**
- #77: pause/cancel now stop yt-dlp.
- #78: a lock-order deadlock (I-5).
- #79: a bounded startup probe (I-1).
- #80: a panic on non-ASCII titles.
- #81: short segments merged as complete.
- #84: history rewritten on every launch.
- #85: Stalled state was unreachable.
- #86: pairing token broadcast to every port.
- #89: a paused task invisible after restart.
- #91: the Settings quality picker.
- #93: a page could drive the extension overlay.

The #85 + #89 combination broke compilation.

**2026-11-28 (13):**
- #99: restores the build.
- #100: 16 RustSec advisories in the TLS/HTTP stack.
- #95: a cookie-file exposure window and an unbounded bridge.
- #82: a corrupt file left after cancel during the merge.
- #83: an existing download silently overwritten.
- #87: remove did not stop the download.
- #97 and #94: phantom tasks and event-log ordering (I-6).
- #92: speed underflow and a leaked watchdog.
- #88: every playlist URL failed.
- #90: refused commands were silent.
- #96: blank titles became hidden files.
- #98: the folder picker froze the app.

**Open:**
- **#101:** test-only fix for a Linux CI flake.
- **#75:** a ready feature, per-tab capture pause in the extension. It is a maintainer decision.
- **#1:** an empty bot draft; recommend closing it.

## Top risks now

1. **AUD-01 (P1):** resume cannot detect that the server's file changed. A same-size replacement produces a silently corrupt output.
2. **AUD-14 (P1):** a database that cannot be opened crashes the app before any window appears.
3. **AUD-06:** iced 0.12 blocks Arabic text input and the memmap2 and lru unsound-advisory fixes. It complicated the SQLite fix, which #103 works around.
4. **Performance:** 4.3× slower than aria2c under per-connection caps, with about 9× its CPU. All three causes are measured (`PERFORMANCE_BASELINE.md`).
5. **Distribution:**
   - unsigned binaries;
   - Windows and Linux without bundled media tools;
   - a yt-dlp that ages in place.

## Recommended next steps

- **First sprint (two weeks, `FIRST_IMPLEMENTATION_SPRINT.md`):**
  - AUD-01, AUD-14 and AUD-04;
  - PERF-1 and PERF-3;
  - a committed benchmark;
  - small fixes.
- **Then the roadmap (`MODERNIZATION_ROADMAP.md`):**
  - M2: engine performance.
  - M3: iced 0.14, tray, i18n with Arabic/RTL.
  - M4: installers and signing.
  - M5: bandwidth limit, scheduler, proxy, Firefox.
  - M6: BitTorrent via librqbit.
- **Maintainer, now:** require up-to-date branches, or a merge queue, on `main`.

## Documents

| File | Content |
|---|---|
| `CURRENT_IMPLEMENTATION_INVENTORY.md` | size, capability status A–D, build and release |
| `ARCHITECTURE_AND_CODE_QUALITY.md` | shape, strengths, weaknesses, process |
| `HTTP_DOWNLOAD_ENGINE_AUDIT.md` | 17-case edge matrix |
| `VIDEO_EXTRACTOR_AUDIT.md` | yt-dlp path, end-to-end checks |
| `TORRENT_ENGINE_AUDIT.md` | four options compared; recommends librqbit |
| `SECURITY_FINDINGS.md` | fixed, open, sound, supply chain |
| `PERFORMANCE_BASELINE.md` | benchmark against curl and aria2c, phase timing |
| `GUI_UX_AUDIT.md`, `CROSS_PLATFORM_READINESS.md` | |
| `COMPETITOR_GAP_ANALYSIS.md` | seven competitors, source-tagged |
| `PRODUCT_SCORECARD.md` | ten dimensions, maturity |
| `PRIORITIZED_ISSUE_REGISTER.md` | AUD-01 … AUD-26 |
| `MODERNIZATION_ROADMAP.md`, `FIRST_IMPLEMENTATION_SPRINT.md` | |
| `bench/` | range server and benchmark driver |

## Method and limits

- **Sources:**
  - every code claim cites a file that was opened;
  - every test result comes from a run in this session;
  - every external fact comes from a page fetched on 2026-11-28.
- **Content:** only public or official test content was downloaded.
- **Not done:**
  - no hand test of the GUI;
  - no Windows or Linux runtime test beyond CI;
  - no WAN benchmark.
