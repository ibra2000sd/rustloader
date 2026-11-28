# Product scorecard

**Scale:**
- 0: absent.
- 1: prototype.
- 2: works with notable gaps.
- 3: solid for the common case.
- 4: competitive.
- 5: best in class.

Scored against the competitors in `COMPETITOR_GAP_ANALYSIS.md`, on `main` at `0e3d23c`. The overall score is an unweighted mean.

| Dimension | Score | Why |
|---|:-:|---|
| HTTP download correctness | **3** | `206`-only range support, short-`206` rejection, bounded waits, atomic publish, no silent overwrite. Missing: change detection (AUD-01), `429` back-off (AUD-03), disk-space check (AUD-02). |
| HTTP performance | **2** | Segmentation beats one stream 2.4× under caps, but it is 4.3× slower than aria2c with about 9× the CPU. Three causes measured (AUD-08). |
| Media extraction | **3** | yt-dlp breadth; YouTube and HLS verified today; quality and format choice. Missing in the GUI: subtitles and playlists. No yt-dlp updater (AUD-21). |
| Queue, state and crash recovery | **3** | Event sourcing fixed this cycle (#87, #94, #97, #89, #84). Gaps: resume after restart only on the segmented path, a panic on database failure (AUD-14), no migrations (AUD-15), no `fsync` (AUD-11). |
| Security | **3** | TLS stack patched (#100); token leak, cookie exposure and overlay hijack fixed (#86, #93, #95); no shell anywhere. Open: SQLite advisory (AUD-05, fix in #103), unsigned releases (AUD-18), the bridge does not authenticate the app (AUD-12). |
| BitTorrent | **0** | Not implemented and not planned in the repo. |
| GUI / UX | **2** | Functional, honest errors since this cycle. No tray, shortcuts, i18n/RTL, drag-and-drop or notifications; settings that need a restart are unlabelled. *Low confidence: the GUI was not exercised by hand today.* |
| Cross-platform | **3** | CI and real-download smoke tests on all three OSes. Only macOS gets bundled tools and an installer; nothing is signed. |
| Engineering process | **3** | 339 tests, `clippy -D warnings`, three-OS CI, written invariants. But `main` broke on a semantic merge conflict, and there was one flaky test. |
| Distribution | **2** | Bare binaries, a hand-built `.dmg`, no signing, no auto-update. |
| **Overall** | **2.4 / 5** | |

## Actual functional maturity

- **Beta** as a **media downloader on macOS**: YouTube, HLS and direct files work end to end, with correct and atomic output.
- **Alpha** as a **general download manager**:
  - Missing table stakes: bandwidth limit, scheduling, proxy, Firefox, tray, BitTorrent.
  - The native engine is far slower than its peers.
  - Windows and Linux users must install the media tools themselves.

Recovering `main` this cycle made the code *correct*. It did not make it *competitive*; that is what the roadmap is for.
