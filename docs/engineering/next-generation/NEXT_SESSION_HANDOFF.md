# Next-session handoff

**Mode:** local-first (DEC-4). Work happens on local branches merged into `dev/next-generation` in `/Users/hanafi/rustloader`. That branch is never pushed to the public repository; a local pre-push hook blocks it. Releases reach `main` as a reviewed pull request of the merged tree (v0.12.0, 2026-12-03).
**Last verified:** M1 (2026-12-04), merged into `dev/next-generation` with nothing else. Full local CI with end-to-end checks ran on the M1 branch on the Intel Mac at `7937a42`, the last code commit: 504 tests, clippy, fmt, audit, seven release-binary checks. The candidate (`a533930`) was built before one later line of source, a `#[cfg(unix)]` that changes nothing on macOS (`RELEASE_CANDIDATE.md`); the other later commits change documents and `tools/bench`. The merged tree is proposed to `main` as pull request #113; what GitHub's runners said is in `M1_LEDGER.md`, "Final gates". The released tree is still `main` `2246530` (Rustloader 0.12.0).

## Resume steps
1. `cd /Users/hanafi/rustloader && git status && git log --oneline -8 dev/next-generation`. The checkout must be on `dev/next-generation`. `release-notes-0.11.0.md` is the owner's untracked file: leave it alone.
2. `df -h /` before building. The disk is tight (1 to 6 GB free during M1); delete only this crate's artifacts in `target/` (`target/debug/incremental` alone was 3.3 GB and rebuilds on demand). `CARGO_PROFILE_DEV_DEBUG=0` keeps a test build near 1.5 GB. `scripts/build-macos-app.sh` needs about 4.5 GB at its peak.
3. `tools/local-ci/run.sh --e2e` to confirm a green baseline. It runs about 15 minutes on a warm build folder (35 from nothing) and writes logs to `target/local-ci/<stamp>/`. One check shows a real dialog on screen for eight seconds ("could not open its database"): leaving it alone and answering OK both pass.
4. Take the next item below. Use a worktree from `dev/next-generation` and a branch `feature/<id>-<slug>`. Build with `CARGO_TARGET_DIR=/Users/hanafi/rustloader/target`, after deleting `target/debug/{deps,.fingerprint}/{rustloader,librustloader}-*`, because checkouts that share a target dir reuse each other's binary. Confirm the log shows `Compiling rustloader (<worktree>)`.
5. Per feature:
   - run the relevant tests, and confirm the new test fails with the fix disabled;
   - run clippy and fmt;
   - get an independent review;
   - commit, then `git merge --no-ff` into dev;
   - run the full local CI;
   - update these records.

## Baseline: v0.12.0 is released
- **Shipped:** v0.12.0 is public and GitHub's Latest release (2026-12-03); its tag is `main` `2246530`. Everything on `dev/next-generation` up to `2a975db` is in it: the redesign mission M1–M8, the visual polish, download staging, the update notice and the rest of `CHANGELOG.md` [0.12.0] (list: `CURRENT_STATE.md`, "Shipped in 0.12.0"). It includes v0.11.1's security fixes.
- **Post-release:** anything merged into dev after that is unreleased. Record it under `CHANGELOG.md` [Unreleased] and in `CURRENT_STATE.md` ("After 0.12.0"), never in the 0.12.0 entries, and don't describe it as available to users until a release contains it. M1 (below) is the only work integrated since 0.12.0.
- **M1, unreleased (2026-12-04):** the macOS mission's first milestone is merged into dev: macOS-only policy (DEC-21), security and integrity fixes, reliability fixes, one window per data folder. `M1_LEDGER.md` lists every item with its test; `CHANGELOG.md` [Unreleased] is the user-facing list. The candidate `Rustloader-0.12.0-dev-a533930.dmg` is in `dist/m1-candidate-a533930/` with its checksum, evidence and `MANIFEST.txt` (`RELEASE_CANDIDATE.md`). It is not installed, signed or released.
- **Installed:** `/Applications/Rustloader.app` on this Mac is the published 0.12.0. The previous `eeee8f7` app, a data copy and a database snapshot are in `~/Library/Application Support/Rustloader Backups/20261203-210614-pre-0.12.0/` (`MANIFEST.txt` has the restore steps). Not verified: Apple Silicon, and Linux or Windows beyond CI.

## Next tasks, in order
M1 is done. No milestone is active; the owner chooses the next one. Recommended: **a release milestone before any new feature.** M1 fixed defects that 0.12.0's users still have (S-1, S-2 and S-6 in `SECURITY_TRACKER.md`), and they reach nobody until a release exists. Its steps: the owner's decisions below, an Apple Silicon run of the candidate, a version (0.12.1 or 0.13.0), `RELEASING.md`. BitTorrent (roadmap M3) and media features come after it.
1. **Owner decisions:**
   - Review and merge the M1 pull request (#113), or say what to change. Nobody else merges.
   - Release M1, and as which version. Until then the candidate stays a development build (DEC-25).
   - BLK-2: signing and notarization (needs a paid Apple Developer membership).
   - BLK-5: the `.dmg` carries GPLv3+ builds of yt-dlp and ffmpeg. Keep bundling and meet the licence's terms, or stop bundling them.
   - BLK-6: required status checks on `main` (the macOS jobs). BLK-7: private vulnerability reporting.
   - BLK-8: run the candidate on an Apple Silicon Mac.
   - Disk space: `dist/Rustloader.app`, `dist/Rustloader-0.11.0.dmg` and `dist/final-eeee8f7/` are superseded builds (about 1.8 GB). The agent was not allowed to delete them.
2. **Follow-ups (not in any release).** M1's accepted items are in `M1_LEDGER.md`, "Accepted or deferred"; the main ones:
   - Download engine:
     - a server that sends only a weak `ETag` and no `Last-Modified`: a same-length replacement mid-download is not detected (ISSUE-013);
     - a per-reply `Last-Modified`: such a download can stop as "changed", and its Pause and Resume start over;
     - the free-space check runs before a stale partial file is emptied;
     - the resume record is written in place, not through a rename (a torn record starts the download over; tested).
   - The command line does not mark its files as downloaded (I-15 covers the queue), and takes no instance lock (I-14).
   - Not timed: Pause and Cancel through the queue (Pause waits until the download has stopped, 5 s at most, and later commands wait behind it: R-3), the command loop under load, the window's start. The benchmarks cover the CLI's direct download only (`PERFORMANCE_BASELINES.md`).
   - `/usr/bin/open` against macOS's first-open prompt for a marked download is untested: it needs a person at the prompt (R-6 allows five minutes).
   - Engine updates: nightly version names are refused; the signature's creation time, key expiry and revocation aren't checked (`UPDATE_FLOW.md`).
   - `scripts/build-macos-app.sh` checks only tracked files for its clean-checkout rule; `softprops/action-gh-release` is pinned by tag.
   - From before M1, still open: PERF-1c titles, AUD-03b redirect hosts, the unused `merge_segments`, AUD-12 (the bridge authenticates the extension, not the app).
   - From the visual polish:
     - restored Queue tasks show a kind icon, not their thumbnail (the cache is in memory only);
     - a long status message wraps to two lines;
     - `deny.toml` doesn't parse with cargo-deny 0.19 (`unmaintained = "warn"`); CI doesn't run cargo-deny.
   - Windows and Linux are not release targets (DEC-21), so these stay recorded, not planned: no Job Object on Windows (an ffmpeg can outlive Cancel, BLK-4), reserved device names and paths near 260 characters, the Settings › Updates wording off macOS, staging tests that run on Unix only.
   - Rolling back to a build older than 0.12.0 while a staged task is unfinished organizes it into `<library>/Temp/<id>/Rustloader/…` (nothing is lost).
3. **Checks worth repeating on any new build:**
   - `tools/local-ci/check-bundle.sh <app> --youtube`;
   - `RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin cargo test --lib staging_tests::real_tools -- --ignored`;
   - `RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin cargo test --test gui_headless real_youtube_preview -- --ignored` (network; run it alone);
   - `RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin cargo run --example window_shots -- <out-dir> <video-url>` for the real window (`VISUAL_POLISH.md`). Keep the display on (`caffeinate -d -u`) and check that no two captures are the same file: while the display sleeps macOS draws no new frame, and a capture repeats the one before it;
   - `python3 tools/bench/ab.py <rounds> <seed> old=<binary> new=<binary>` to compare two builds (`PERFORMANCE_BASELINES.md`, "Measurement rules");
   - the upgrade, rollback and command-line scripts kept in `dist/m1-candidate-a533930/evidence/` (they use a temporary home and a copy of the profile; their work-folder path is the M1 session's scratch folder, so change it first).
4. **Needs a person:**
   - The native window, Browse…, and the AUD-14 prompt. The UI has been checked headlessly and in real-window GPU captures, not driven by a person.
   - Testing YouTube and Vimeo with a signed-in browser needs the owner's permission to use their browser's sign-in.

## Constraints
- Never push `dev/*` (the pre-push hook stays). Changes reach `main` only through a pull request. No release or advisory without owner approval.
- Don't claim Linux or Windows behaviour until it runs there (BLK-4). No local gate builds for Windows: only CI's Windows jobs do, and they are how M1's one Windows build break was found. After a change near `#[cfg(unix)]` or `#[cfg(target_os = …)]` code, read those jobs even though they don't block. macOS is the only release target (DEC-21): keep the shared code compiling elsewhere, build no Windows or Linux artifacts, and leave v0.12.0's assets as published.
- Don't claim Apple Silicon behaviour beyond what CI's arm64 runner ran (BLK-8), and don't call an unsigned build signed.
- The installed app and its data are the owner's: test on a copy under a temporary home, never replace `/Applications/Rustloader.app` without a backup and an explicit yes.
- Before changing the download, extraction or queue paths, read `docs/ai-os/invariants.md`.
