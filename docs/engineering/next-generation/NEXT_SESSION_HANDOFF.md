# Next-session handoff

**Mode:** local-first (DEC-4). Work happens on local branches merged into `dev/next-generation` in `/Users/hanafi/rustloader`. That branch is never pushed to the public repository; a local pre-push hook blocks it. Releases reach `main` as a reviewed pull request of the merged tree (v0.12.0, 2026-12-03).
**Last verified:** `dev/next-generation` passes `tools/local-ci/run.sh --e2e` on macOS (see `CURRENT_STATE.md` for the commit). Public `main` is `77fd313`.

## Resume steps
1. `cd /Users/hanafi/rustloader && git status && git log --oneline -8 dev/next-generation`. The checkout must be on `dev/next-generation`. `release-notes-0.11.0.md` is the owner's untracked file: leave it alone.
2. `df -h /` before building. The disk is tight; delete only this crate's artifacts in `target/` (`target/debug/incremental` alone was 3.3 GB and rebuilds on demand).
3. `tools/local-ci/run.sh --e2e` to confirm a green baseline. It runs about 7 minutes and writes logs to `target/local-ci/<stamp>/`.
4. Take the next item below. Use a worktree from `dev/next-generation` and a branch `feature/<id>-<slug>`. Build with `CARGO_TARGET_DIR=/Users/hanafi/rustloader/target`, after deleting `target/debug/{deps,.fingerprint}/{rustloader,librustloader}-*`, because checkouts that share a target dir reuse each other's binary. Confirm the log shows `Compiling rustloader (<worktree>)`.
5. Per feature:
   - run the relevant tests, and confirm the new test fails with the fix disabled;
   - run clippy and fmt;
   - get an independent review;
   - commit, then `git merge --no-ff` into dev;
   - run the full local CI;
   - update these records.

## Next tasks, in order
The owner's redesign mission (2026-12-01) sets the order. Its status is in `ACTIVE_MILESTONE.md`.
1. **The redesign mission's M1–M8 and the visual polish mission are done** (`ACTIVE_MILESTONE.md`, `VISUAL_POLISH.md`). The `eeee8f7` build is installed as `/Applications/Rustloader.app` (`RELEASE_CANDIDATE.md` has the backup and the rollback); `dist/final-eeee8f7/` holds its app and DMG, and `dist/Rustloader.app` is the older candidate. Look at real-window changes with `examples/window_shots.rs` (`VISUAL_POLISH.md`, Real-window check). What remains are owner decisions, listed in `RELEASE_CANDIDATE.md`: the security release first (BLK-1: v0.11.1 is ready on the local branch `release/v0.11.1`; the approval packet, publication sequence, notes and DMG are in `dist/release-prep/v0.11.1/`, private, on this Mac only; `examples/live_update_check.rs` in an `eeee8f7` worktree is the post-publication live test), version and notes, signing, pinning deno and ffmpeg, an Apple Silicon run, and a look at the real window. Re-check a new candidate with `tools/local-ci/check-bundle.sh dist/Rustloader.app --youtube`.
2. **Follow-ups:**
   - UI-13: an unrelated backend error can end a pending start.
   - From the v0.12.0 release reviews (2026-12-03), not fixed in 0.12.0:
     - The backend actor awaits link checks inside its command loop, so Pause, Cancel and Remove wait until a check ends (`src/backend/actor.rs`; also in 0.11.1).
     - `kill_group` polls with a blocking sleep of up to 2 s inside `Drop`, on a runtime worker (`src/downloader/engine.rs`).
     - A segment's first ranged request doesn't check the `Content-Range` start (`src/downloader/segment.rs`).
     - Thumbnails trust the typed link's host by name, so DNS rebinding allows a blind GET to a local address on that port (`src/gui/thumbnail.rs`).
     - The GUI's early Download Location check doesn't test the library folder it implies; the engine still refuses the data folder later.
     - Engine updates: a crashed install leaves `.staging-*` and `.download-*.zip`; nightly version names are refused; signature creation time, key expiry and revocation aren't checked.
     - Windows: titles that are reserved device names (`cli::sanitize_filename`), and staged paths near 260 characters.
     - `queue::manager` tests build their manager with the real default download folder, so they verify (and would create) `~/Downloads/Rustloader`'s folders.
   - Review findings still open: PERF-1c titles, `open::that` on the GUI thread, AUD-03b redirect hosts, the unused `merge_segments`.
   - M5b: two windows at once could prune each other's launch engine.
   - Download staging (I-13), known limits:
     - Done since: a queue download's yt-dlp leads its own process group, and Cancel, Remove and Pause kill the whole group, ffmpeg included (I-13). Limits that remain:
       - Windows has no Job Object yet, so an ffmpeg can still outlive Cancel there (BLK-4).
       - Pause doesn't wait for the group to exit before it returns. A Resume within those few milliseconds could meet a dying ffmpeg.
       - A GUI started from a terminal: Ctrl+C there no longer reaches yt-dlp directly. The group dies only if the app drops the download, and it doesn't when SIGINT ends the process outright. The Finder-launched app has no terminal and is unaffected.
     - A file that can't be organized stays in its `Temp/<id>/` folder, logged as completed. Nothing retries the move.
     - Staging adds about 53 characters to in-flight paths, so long titles may pass Windows' 260-character limit (not verified, BLK-4).
     - The staging tests are Unix-only.
     - Rolling back to a build without staging while a staged task is unfinished organizes it into `<library>/Temp/<id>/Rustloader/…` (nothing is lost).
     - Check with real tools: `RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin cargo test --lib staging_tests::real_tools -- --ignored`.
   - From the visual polish:
     - restored Queue tasks show a kind icon, not their thumbnail (the cache is in memory only);
     - a long status message wraps to two lines;
     - `deny.toml` doesn't parse with cargo-deny 0.19 (`unmaintained = "warn"`); CI doesn't run cargo-deny.
   - The opt-in real-video check: `RUSTLOADER_REAL_TOOLS=dist/Rustloader.app/Contents/Resources/bin cargo test --test gui_headless real_youtube_preview -- --ignored` (network; run it alone).
3. **Needs the owner:**
   - The native window, Browse…, and the AUD-14 prompt need a person or screen access. The polished UI has only been seen in software-rendered screenshots.
   - Testing YouTube and Vimeo with a signed-in browser needs the owner's permission to use their browser's sign-in.
   - Merging the security baseline to `main` (BLK-1).

## Constraints
- Never push `dev/*` or the security baseline publicly. Never push to `main`. No release or advisory without owner approval.
- Don't claim Linux or Windows behaviour until it runs there (BLK-4).
- Before changing the download, extraction or queue paths, read `docs/ai-os/invariants.md`.
