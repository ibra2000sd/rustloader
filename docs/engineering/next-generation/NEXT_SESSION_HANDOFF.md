# Next-session handoff

**Mode:** local-first (DEC-4). Work happens on local branches merged into `dev/next-generation` in `/Users/hanafi/rustloader`. That branch is never pushed to the public repository; a local pre-push hook blocks it. Releases reach `main` as a reviewed pull request of the merged tree (v0.12.0, 2026-12-03).
**Last verified:** v0.14.0 (2026-12-05). CI is green at `main` `ea98f50` (622 tests on each macOS runner); the release workflow built the `.dmg` from the tag and checked it on an Apple Silicon and an Intel runner; the published files, downloaded without signing in, match `SHA256SUMS.txt`; the published `.dmg` is installed on this Mac. Record: `CURRENT_STATE.md`. `dev/next-generation` is at `47f1ae9`, whose tree is the release's; `main` has one squash commit for it (`ea98f50`) and is not merged back yet.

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

## Baseline: v0.14.0 is released
- **Shipped:** v0.14.0 is public and GitHub's Latest release (2026-12-05); its tag is `main` `ea98f50` (#116). It holds M2, torrents and magnet links: `CHANGELOG.md` [0.14.0] is the user-facing list, `docs/engineering/m2/` the record. v0.13.0 (2026-12-04, `main` `62cb4fe`) and v0.12.0 (2026-12-03, `main` `2246530`, the last release with Windows and Linux archives) stay as published.
- **Post-release:** anything merged after that is unreleased. Record it under `CHANGELOG.md` [Unreleased] and in `CURRENT_STATE.md`, never in the 0.14.0 entries, and don't describe it as available to users until a release contains it. Since 0.14.0 only documents have changed (the release's record).
- **How it was released:** `RELEASING.md`. The release workflow builds and checks the `.dmg` from the tag and makes a draft. The two source archives (`scripts/bundled-tools-source.py`) are added to the draft and to `SHA256SUMS.txt` by hand before it is published (invariant I-9); nothing mechanical enforces that step. Never start the release workflow again for a tag whose release is public. The workflow now also runs the player check on its Apple Silicon runner. The evidence of this release (logs, scripts, hashes) is in `dist/release-0.14.0-candidate/` of the maintainer's checkout, ignored by git; that of 0.13.0 is in `dist/release-0.13.0/`.
- **Installed:** `/Applications/Rustloader.app` on this Mac is the published 0.14.0, installed on 2026-12-05 from the public `.dmg`. The previous 0.13.0 app, a data copy and a database snapshot are in `~/Library/Application Support/Rustloader Backups/20261205-220348-pre-0.14.0/` (`MANIFEST.txt` has the restore steps); the older backups are beside it. Not verified: the window used by a person on Apple Silicon, and Linux or Windows beyond CI.

## Next tasks, in order
v0.14.0 is published. No milestone is active; the owner chooses the next one. The media features have not been started. What M2 left open is in `docs/ai-os/backlog.md` (every entry of its M2 section that is marked open) and `KNOWN_ISSUES.md` (ISSUE-020 to ISSUE-022).
1. **Owner decisions:**
   - BLK-2: signing and notarization (needs a paid Apple Developer membership). Until then no release has a Developer ID signature (v0.14.0 is signed ad hoc, which macOS treats the same), and macOS refuses its first launch until the user allows it in System Settings.
   - BLK-6: required status checks on `main` (the macOS jobs). BLK-7: private vulnerability reporting.
   - BLK-8: use the 0.14.0 window on an Apple Silicon Mac. GitHub's Apple Silicon runner starts it and runs the packaged checks; nobody has used it there.
   - B-TOR-005: the six librqbit checks were reported to its maintainer on 2026-12-05, from the owner's GitHub account, through that repository's private vulnerability reporting (`GHSA-cjg7-47xh-p65r` on `ikatson/rqbit`, in triage that day). The text as sent is in the release's evidence folder (`texts/upstream-report/SENT.md`). What is left is the maintainer's answer. The two pause faults and `create_torrent`'s surplus hash are already tracked in that repository (B-TOR-001, B-TOR-009), so no issue is opened for them. A comment for its issue 773, with a test result, is drafted in the evidence folder (`texts/upstream-report/DRAFT-comment-issue-773.md`); it waits for the owner to review, edit and post it, as librqbit's AI policy asks.
   - The release pages of v0.12.0 and older carry `.dmg` files with the GPL builds and no source of their own (BLK-5). v0.11.1 and v0.12.0 hold the same builds as v0.13.0's two source archives, and v0.13.0's notes say so; adding the archives to those pages is the owner's call.
   - The Chrome extension's zip was compared file by file with `extension/chrome` at the tag. Loading it unpacked in Chrome was not done by hand for this release.
   - Disk space: `dist/Rustloader.app`, `dist/Rustloader-0.11.0.dmg` and `dist/final-eeee8f7/` are superseded builds (about 1.8 GB). The agent was not allowed to delete them.
2. **Follow-ups (not in any release).** M1's accepted items are in `M1_LEDGER.md`, "Accepted or deferred"; the main ones:
   - From the 0.13.0 release reviews, recorded and not fixed:
     - ISSUE-015 to ISSUE-019 in `KNOWN_ISSUES.md`;
     - the start-up probe and the update checks read a reply of any size;
     - the quarantine mark is set after the file is moved into the library, not before;
     - a failure while organizing a finished file ends as Completed;
     - Cancel or Remove during a conversion leaves the task's `Temp/<id>/` folder;
     - a history row the database can't decode panics (`row.get`);
     - finished tasks never leave memory or the event log.
   - The free-space fix of 0.13.0 (`larger_free`): its cause is probable, not proven. CI's Apple Silicon runner once got "0.00 GB is free" from macOS's important-usage figure; it was not reproduced on the Intel Mac, and the warning the fix logs has not appeared since. On a nearly full disk the warning may repeat (not checked). The unit test covers the helper, not its call site.
   - Organizer, the same in 0.12.0: a direct file that is not media is filed under `Videos/Low-Quality` and renamed (`rustloader-linux-x86_64.tar.gz` from a GitHub release became `Web - <id from the redirect> - [unknown].gz`), and an MP3 converted from a page lands in `Videos/Low-Quality` too.
   - Release tooling:
     - `ci.yml` uses `dtolnay/rust-toolchain@stable`, and GitHub's own actions are pinned by tag, not by commit;
     - the source archives' hashes change from run to run (not reproducible), so the published archives are the record;
     - in ffmpeg's source archive the x264 commit is the builder's statement, and many library tarballs are checked only against the hash of their first fetch;
     - licence texts are not appended for 53 crates that ship none.
   - Download engine:
     - a server that sends only a weak `ETag` and no `Last-Modified`: a same-length replacement mid-download is not detected (ISSUE-013);
     - a per-reply `Last-Modified`: such a download can stop as "changed", and its Pause and Resume start over;
     - the free-space check runs before a stale partial file is emptied;
     - the resume record is written in place, not through a rename (a torn record starts the download over; tested).
   - The command line does not mark its files as downloaded (I-15 covers the queue), and takes no instance lock (I-14).
   - Timed for 0.13.0 (`PERFORMANCE_BASELINES.md`): Pause, Cancel and Remove inside the queue's tests, and the packaged window's start, queue pickup and quit. Not timed: Pause and Cancel pressed in the packaged window (Pause waits until the download has stopped, 5 s at most, and later commands wait behind it: R-3), and the command loop under load.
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
   - the upgrade, rollback and command-line scripts kept in `dist/m1-candidate-a533930/evidence/` (they use a temporary home and a copy of the profile; their work-folder path is the M1 session's scratch folder, so change it first);
   - the release's own scripts in `dist/release-0.13.0/tools/`: the window driven through its bridge (`gui-bridge.sh`), two real downloads through an installed app in a temporary profile (`installed-real.sh`), the benchmark series (`perf*.sh`, `perf-extra.py`) and the install with a backup (`install-0130.sh`). Their scratch paths need changing too.
4. **Needs a person:**
   - The native window, Browse…, and the AUD-14 prompt. The UI has been checked headlessly and in real-window GPU captures, not driven by a person.
   - Testing YouTube and Vimeo with a signed-in browser needs the owner's permission to use their browser's sign-in.

## Constraints
- Never push `dev/*` (the pre-push hook stays). Changes reach `main` only through a pull request. No release or advisory without owner approval.
- Don't claim Linux or Windows behaviour until it runs there (BLK-4). No local gate builds for Windows: only CI's Windows jobs do, and they are how M1's one Windows build break was found. After a change near `#[cfg(unix)]` or `#[cfg(target_os = …)]` code, read those jobs even though they don't block. macOS is the only release target (DEC-21): keep the shared code compiling elsewhere, build no Windows or Linux artifacts, and leave v0.12.0's assets as published.
- Don't claim Apple Silicon behaviour beyond what CI's arm64 runner ran (BLK-8), and don't call an unsigned build signed.
- The installed app and its data are the owner's: test on a copy under a temporary home, never replace `/Applications/Rustloader.app` without a backup and an explicit yes.
- Before changing the download, extraction or queue paths, read `docs/ai-os/invariants.md`.
