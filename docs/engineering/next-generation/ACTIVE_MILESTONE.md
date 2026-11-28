# Active milestone — M0 / M1 overlap

**M0, security and a stable foundation: BLOCKED on maintainer action (BLK-1).** Development continues only on independent branches; nothing is merged to `main` until M0 closes.

**M1, exceptional direct downloading: IN PROGRESS.**

| Item | Issue | Status | Branch / PR |
|---|---|---|---|
| Resume must detect a changed remote file (ETag / Last-Modified / If-Range) | AUD-01 (P1, silent corruption) | **PR OPEN**, local gates pass; the 3 new tests fail on `main` | #105 |
| Lockfile-only fix for three unsound dependency advisories | AUD-26 | **PR OPEN**, local gates pass | #104 |
| A database open failure must not panic at launch | AUD-14 (P1) | DEFERRED until BLK-1 clears (it builds on startup handling that lands with the release baseline) | — |
| No yt-dlp probe for direct files (CLI first) | PERF-1 | NEXT | — |
| Coalesce progress events | PERF-3 | NEXT | — |

Acceptance criteria are defined per item in its PR before implementation (see `ROADMAP.md`).
