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
- #104 — AUD-26, lockfile.
- #105 — AUD-01, resume validators.
- This docs PR.

**Next executable task:** PERF-1 for the CLI. When the URL is a direct file per the engine's probe, skip `extract_info` and take the title from the URL basename. Measure with #102's `bench/` (release build, Scenario A, 3 runs) before and after, with an identical output hash.

**After BLK-1 clears:**
1. Rebase open PRs onto the new `main`.
2. AUD-14.
3. The lib-test ETXTBSY flake (AUD-16).

**Disk:** about 3 GB free after cleanup. Remove `target/debug/deps` artifacts of this crate between branch builds.
