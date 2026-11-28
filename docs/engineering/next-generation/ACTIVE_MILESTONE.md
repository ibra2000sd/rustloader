# Active milestone — M0 / M1 overlap

**M0, security and a stable foundation: BLOCKED on maintainer action (BLK-1).** Development continues only on independent branches; nothing is merged to `main` until M0 closes.

**M1, exceptional direct downloading: IN PROGRESS.**

| Item | Issue | Status | Branch / PR |
|---|---|---|---|
| Resume must detect a changed remote file (ETag / Last-Modified / If-Range) | AUD-01 (P1, silent corruption) | **PR OPEN**, CI green on 3 OSes; the 3 new tests fail on `main` | #105 |
| Lockfile-only fix for three unsound dependency advisories | AUD-26 | **PR OPEN**, CI green on 3 OSes | #104 |
| A database open failure must not panic at launch | AUD-14 (P1) | DEFERRED until BLK-1 clears (it builds on startup handling that lands with the release baseline) | — |
| No yt-dlp probe for direct files (CLI) | PERF-1 | **PR OPEN**; measured median 4.73 s → 2.50 s, yt-dlp calls 2 → 1, identical output | #107 |
| Skip the startup `--version` probe in CLI mode | PERF-1b | NEXT (small) | — |
| GUI: no extraction for direct files | PERF-1c | NEXT (touches the actor/GUI flow) | — |
| Coalesce merge progress events | PERF-3 | **PR OPEN**; 6,404 → 22–25 progress lines per 50 MiB download, identical output, wall time within noise; the new test fails on `main` | #108 |

Acceptance criteria are defined per item in its PR before implementation (see `ROADMAP.md`).
