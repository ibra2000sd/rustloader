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
- #106 — these records.
- #107 — PERF-1, CLI direct files.
- #108 — PERF-3, merge progress.

Local gates pass for all of them. #104–#106 are CI-green on 3 OSes; check #107 and #108 with `gh pr checks`.

**Next executable tasks, in order.** The first three need no maintainer action and avoid files the pending release-baseline work touches:
1. **AUD-07:** CLI `-f mp4` saves `.webm`; map it to `--remux-video mp4` in `Cli::to_ytdlp_options`. Small.
2. **M5 groundwork:** inventory every visible control into `UI_CONTROL_FUNCTIONAL_MATRIX.md`, from `on_press`/`on_input`/`on_toggle`/`on_select` in `src/gui/views` and `src/gui/components`, mapping each to its `Message` and handler. Read-only.
3. **M3 PoC prep:** measure librqbit 9.x compile footprint and licence in a scratch crate outside the repo. Check `df -h /` first; about 2.3 GB free.

**After #105 merges:** AUD-03 (`429`/`Retry-After`, per-host cap) in `segment.rs`; PERF-2 (positional writes).

**After BLK-1 clears:**
- rebase all open PRs;
- AUD-14;
- PERF-1b (skip the startup `--version` probe in CLI mode, `main.rs`);
- PERF-1c (GUI direct files);
- AUD-09;
- AUD-16.

**Build rule:** worktrees with the same `Cargo.toml`/`Cargo.lock` that share a target dir reuse each other's binary. Clear `target/*/deps/rustloader-*` and `target/*/.fingerprint/rustloader-*` before building another checkout; see `PERFORMANCE_BASELINES.md`.

**After BLK-1 clears:**
1. Rebase open PRs onto the new `main`.
2. AUD-14.
3. The lib-test ETXTBSY flake (AUD-16).

**Disk:** about 3 GB free after cleanup. Remove `target/debug/deps` artifacts of this crate between branch builds.
