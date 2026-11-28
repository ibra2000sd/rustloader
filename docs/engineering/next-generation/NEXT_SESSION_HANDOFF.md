# Next-session handoff

**Last verified commit:** `main` `46228a2` (CI green on 3 OSes).
**Current milestone:** M0 (blocked, BLK-1) and M1 (in progress).

## Resume steps
1. `git -C /Users/hanafi/rustloader fetch origin && git log --oneline -3 origin/main`
2. Check BLK-1 with the maintainer.
3. `gh pr list --state open` — the PRs from this program are listed in `ACTIVE_MILESTONE.md`.
4. Check disk before building (`df -h /`); the machine runs out of space easily.
5. Continue with the first NEXT item in `ACTIVE_MILESTONE.md`.

## Constraints
- Do not merge to `main` until BLK-1 clears (DEC-1).
- No releases or advisories without owner approval.
- Gates per PR: `cargo test --all`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo fmt --all -- --check`, `cargo audit`.

## Status at handoff (2026-11-28)

**Open PRs from this program (none merged, by DEC-1):**
- #104 — AUD-26, lockfile; CI green.
- #105 — AUD-01, resume validators; CI green.
- #106 — these records; CI green.
- #107 — PERF-1, CLI.

**Next executable task:** PERF-3. Coalesce progress events at the source, at most every 100 ms per task, in segment transfer and merge, always sending the final 100%. Acceptance: fewer than 200 events for a 200 MiB file (25,601 today), I-3 contract tests still passing, identical output. It touches `downloader/merger.rs` and `progress.rs`, which no other open work touches.

**After BLK-1 clears:**
1. Rebase open PRs onto the new `main`.
2. AUD-14.
3. The lib-test ETXTBSY flake (AUD-16).

**Disk:** about 3 GB free after cleanup. Remove `target/debug/deps` artifacts of this crate between branch builds.
