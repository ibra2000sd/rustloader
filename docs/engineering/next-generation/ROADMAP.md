# Roadmap and scorecard

**Milestones** (owner directive, 2026-11-28):
- M0: security foundation.
- M1: direct downloading.
- M2: media.
- M3: BitTorrent.
- M4: protocols.
- M5: UI/UX.
- M6: browser/desktop integration.
- M7: performance leadership.
- M8: hardening.
- M9: competitive validation.

The detailed per-item plan follows #102's `MODERNIZATION_ROADMAP.md` and `FIRST_IMPLEMENTATION_SPRINT.md`.

## Scorecard (0–5; weights from the owner directive)

| Category | Weight | Baseline (2026-11-28) | Current | Evidence |
|---|---:|:-:|:-:|---|
| Security | 20% | 3 | 3 | #100, #103 |
| Download correctness and integrity | 15% | 3 | 3 | #102 HTTP edge matrix; AUD-01 open |
| Reliability and recovery | 15% | 3 | 3 | AUD-14 open |
| Performance | 15% | 2 | 2 | 4.3× slower than aria2c under per-connection caps (#102); PERF-1 (#107, not merged) saves about 2.2 s per CLI direct download |
| Media capabilities | 10% | 3 | 3 | YouTube/HLS verified; no GUI subtitles or playlists |
| Torrent capabilities | 10% | 0 | 0 | not implemented |
| UX/UI and accessibility | 10% | 2 | 2 | AUD-17/19/22/27 |
| Cross-platform packaging and maintenance | 5% | 2 | 2 | unsigned; bundled tools on macOS only |

Scores change only with test evidence, and the weighted total is not an industry ranking.
