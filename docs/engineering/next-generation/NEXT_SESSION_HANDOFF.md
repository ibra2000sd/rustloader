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

STATUS_UPDATES_BELOW
