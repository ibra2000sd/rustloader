# Completed work

**2026-11-28:**
- 24 defect PRs merged (#77–#100), restoring a buildable `main`.
- #103: SQLite 3.54.1 (RUSTSEC-2026-0459); CI green on 3 OSes.
- Full product audit, in PR #102.

**2026-12-03:** v0.11.1 (security release) and v0.12.0 (the redesigned app) published; records in `CURRENT_STATE.md` and `CHANGELOG.md`.

**2026-12-04: M1, macOS foundation, security, reliability and candidate.**
- macOS is the only platform developed and released (DEC-21); CI gates on the macOS runners, the release workflow builds macOS archives only.
- Security and integrity: thumbnail fetches, ranged replies checked before a byte is written, downloads marked as downloaded, the instance lock, the engine-update sweep, a read-only release token (`M1_LEDGER.md`, S-1 to S-9).
- Reliability: a command loop that never waits on a link check, process groups stopped on Pause and at exit, retry and resume fixes, one window per data folder (R-1 to R-17).
- Eight reviewer runs and a cold check of the documents against the logs; 504 tests; a verified universal candidate, `Rustloader-0.12.0-dev-a533930.dmg` (`RELEASE_CANDIDATE.md`). Merged into `main` as pull request #113.

**2026-12-04: v0.13.0 published**, the first macOS-only release.
- M1, four corrections from the release's reviews and CI, the licences and the source of the bundled GPL tools (DEC-28), and a `.dmg` built and checked by the release workflow (DEC-29). `main` `62cb4fe` (#114).
- Advisories GHSA-hmgv-28qg-whmp and GHSA-8fgx-29w9-5q5p published; the release installed on the maintainer's Mac. Record: `CURRENT_STATE.md`.
