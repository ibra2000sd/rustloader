# Next-generation Rustloader — engineering program records

These are working records for the program the owner started on 2026-11-28. They are not a substitute for code. Every claim cites a commit, test, CI run or measurement.

**Start here:** `NEXT_SESSION_HANDOFF.md` (where to resume), then `ACTIVE_MILESTONE.md`.

**Evidence labels used in every document:**
- **OBSERVED:** seen by running Rustloader or a tool.
- **DOCUMENTED:** read in official docs or source.
- **TESTED:** an automated or manual test was run.
- **INFERRED:** reasoned from evidence, not shown.
- **UNKNOWN:** not established.
- **NOT VERIFIED:** a requirement without evidence yet.
- **NOT STARTED:** no work yet.

**Diagrams** (`diagrams/`, self-contained HTML; open in a browser, no network requests):
- `current-architecture.html`: Rustloader as the source builds it (verified 2026-12-01).
- `target-architecture.html`: the planned architecture (HTTP, media, BitTorrent, scheduling, persistence, native GUI); planned parts are dashed.
- `download-journey.html`: one person downloading a file today, with the sentiment dip at the start of a download.

Made with the Diagram Design plugin (DEC-10). Update a diagram only when what it shows changes (a new module, channel, process or store; a journey stage that behaves differently), not for every change. Keep them offline: system fonts, inline SVG, and `python3 <skill-dir>/scripts/self_check.py --offline` plus `verify_geometry.py` passing. They never carry private security details.
