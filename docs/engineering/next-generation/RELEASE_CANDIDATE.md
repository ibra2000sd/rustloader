# Local builds and the installed app (redesign mission M8, visual polish, final install)

## M1 candidate (2026-12-04): superseded by the v0.13.0 release

**Superseded (2026-12-04).** M1 was released as v0.13.0 from `main` `62cb4fe`, with a `.dmg` built by the release workflow from the tag. That release is what is published and installed (`CURRENT_STATE.md`); this build is kept as the record of what was checked before it.

`Rustloader-0.12.0-dev-a533930.dmg` is a universal development build of M1 (macOS foundation, security, reliability: `M1_LEDGER.md`), made from a clean worktree of `m1/work` at `a533930`. The version stays 0.12.0, labelled "development build a533930" in `--version`, the sidebar and Get Info (DEC-25). It has no tag and no GitHub release, and it was never installed. The app is **not signed and not notarized**.

| File | Size | SHA-256 |
|---|---:|---|
| `Rustloader-0.12.0-dev-a533930.dmg` | 296,414,068 bytes | `672490a88eea29e6eaa37e23b44957639e723aacb68b6beebd46e7a361ccc92b` |
| `Rustloader.app/Contents/MacOS/Rustloader` (x86_64 + arm64) | — | `132e8d66cad5c4cdbd5ed83b9cd4633b4be87b8f4e3d4b1e5e7dae4dae0e2bcd` |

It is kept in `dist/m1-candidate-a533930/` of the maintainer's checkout (ignored by git) with its checksum file, the bundled tools' hashes, 23 window captures, the logs of every check below and `MANIFEST.txt`, which has the steps to try it, install it and go back.

- **Build:** `scripts/build-macos-app.sh` with rustc 1.96.0 on an Intel Mac (macOS 13.7.8). The bundled tools are the pinned ones, each download checked against its SHA-256: yt-dlp 2026.11.23, deno 2.9.8, ffmpeg and ffprobe 9.1. Their four files have the same hashes as in the published 0.12.0 `.dmg`. Every Mach-O in the bundle has both slices (`lipo`); the minimum system is macOS 12.0; the bundle carries `THIRD-PARTY-NOTICES.txt` and the GPL text (BLK-5 is still the owner's decision).
- **Signature:** no Developer ID signature and no notarization, as for 0.12.0. For the Intel half `codesign` reports "code object is not signed at all"; the Apple Silicon half carries only the ad-hoc signature the linker gives every arm64 binary, which names no developer. `spctl` rejects the app ("no usable signature"). A downloaded copy carries the quarantine mark, and macOS then refuses an unsigned app's first launch until it is allowed (README, "First run on macOS (unsigned app)"). The image in `dist/` was never downloaded and carries no mark: whether macOS asks at its first launch was not tried, and every check started the binary directly.
- **Checks on this build** (all on the Intel Mac; logs in `dist/m1-candidate-a533930/evidence/`):
  - `tools/local-ci/check-bundle.sh --youtube`: pass. Structure, the tools under Finder's `PATH`, a direct download, the window starting with a 0700 data folder, and one public YouTube video saved as an MP4 that `ffprobe` reads as H.264 and AAC.
  - Upgrade test on a disposable copy of the real profile, under a temporary home: the candidate starts, opens no file of the real profile, takes the instance lock, a second launch says it is already running (a line on stderr, then a dialog that waits for OK; the test read the line and stopped that process after 6 s) and the first window stays, SIGTERM ends it; history rows (2), settings and schema are unchanged, `integrity_check` passes and the event log is only appended to.
  - Rollback test (`rollback-test.sh`): the published 0.12.0 binary was then started on that same copy, to which the candidate had added only `rustloader.lock` (no download ran in either). It opens the database, loads the queue and the two history rows, logs no error, and leaves rows, settings, schema and the event log as they were.
  - Command line with the bundled tools on local fixtures: a direct MP4 (same bytes), the same clip behind a page through yt-dlp as MP4 and as MP3, three failures (nothing listening, a 404, a page with no video: exit 1, a reason, no file left), and a disk that fills during the transfer (exit 1, "No space left on device"; the partial file and its resume record stay for a retry).
  - The `.dmg` passes `hdiutil verify`, and the app inside it is identical to the app these checks ran on (`diff -r`).
- **Benchmarks against the installed 0.12.0** (CLI, 200 MiB over loopback): no change measured in transfer time, CPU time, memory or `--version` time; no speed claim (`PERFORMANCE_BASELINES.md`).
- **Source gates:** `M1_LEDGER.md`, "Final gates": 504 tests, clippy, fmt, audit and seven release-binary checks, on `864e3ac` (the same code as `a533930`) and again on `7937a42`.
- **One line of source is newer than this build.** `7937a42` put `#[cfg(unix)]` on the start-up sweep in `src/main.rs`, so that the Windows build compiles again (found by CI on pull request #113). On macOS the guard is true, so the same statement is compiled as before and the candidate was not rebuilt; its label still says `a533930`.
- **Real window:** 23 captures at `a533930` in Dark and Light, from 800x500 to 1440x900, each looked at by the agent. They are 22 different pictures: the download ends before the "active" Queue capture, so `04-queue-active-dark.png` is the same picture as `05-queue-done-dark.png`, and a row in progress is not among them. The design is 0.12.0's: M1 changed no screen's layout. It added the "already running" dialog and a few status and failure messages, which the captures don't show.
- **Rollback:** the database schema, the event log format and the resume record are the same as in 0.12.0. The candidate adds `rustloader.lock` to the data folder, which 0.12.0 ignores. The rollback test above ran 0.12.0 on a profile the candidate had been started on; that 0.12.0 reads what M1 writes rests on the unchanged database, event-log and resume-record code, not on that run. To go back, quit the app and install `Rustloader-0.12.0.dmg` again (`dist/release-prep/v0.12.0/` or the GitHub release).
- **Not verified:** the window driven by a person; Apple Silicon hardware (the arm64 half is built and structurally checked only, BLK-8); a signed-in browser; macOS's first-open prompt for a marked download (I-15); any macOS other than 13.7.8.
- **Needs the owner:** whether and how to release this (version, signing and notarization, BLK-2), the GPL bundling decision (BLK-5), and installing it over 0.12.0 (quit the app first; `MANIFEST.txt`).

**Status (2026-12-03): superseded by the release.** v0.12.0 is published (tag `v0.12.0` at `main` `2246530`), and `/Applications/Rustloader.app` on this Mac is that release, installed from its DMG; the previous `eeee8f7` app and the data are backed up in `~/Library/Application Support/Rustloader Backups/20261203-210614-pre-0.12.0/`. The rest of this file records the local builds before the release.

**Earlier status (2026-12-02):** the build from `eeee8f7` is installed as `/Applications/Rustloader.app` on this Mac (below). Nothing is published. The app is **not signed or notarised**, and the version is still **0.11.0**, marked as a development build. Releasing it, and under which version, is the owner's decision.

## Installed build (2026-12-02)

- Source: `dev/next-generation` at `eeee8f7` (clean tree), which passed `tools/local-ci/run.sh --e2e`: 443 tests, clippy, fmt, audit, and seven release-binary checks. The network test that installs the real yt-dlp release (`the_real_release_installs`) passed separately.
- Command: `DIST=dist/final-eeee8f7 scripts/build-macos-app.sh` (universal: x86_64 + arm64). Tools: yt-dlp 2026.11.23 (pinned, SHA-256 checked), deno 2.9.8, ffmpeg and ffprobe 9.1.
- Identity: "Rustloader 0.11.0 (development build eeee8f7)" in `CFBundleGetInfoString`, `--version` and the sidebar; `RustloaderSourceCommit` is `eeee8f7ded9f4927b3f7a6dd3f990d39de0866dd`.
- Outputs:

| File | Size | SHA-256 |
|---|---|---|
| `dist/final-eeee8f7/Rustloader-0.11.0.dmg` | 295,591,999 bytes | `3aeb5c8dea83f8c76e270c9cb3a7bc3bcb06ede7149f718b25b9741210fe0d73` |
| `Contents/MacOS/Rustloader`, identical in `dist/final-eeee8f7/` and `/Applications` | (in the 626 MB app) | `748ee0435eee090b24980cba40bea6490b17acedfeab8d9c36a2f25ac217a9a8` |

- Signing: none. `codesign` reports "not signed at all" and `spctl` rejects it; it runs here because it was built on this Mac.
- `tools/local-ci/check-bundle.sh <app> --youtube`: all PASS on `dist/final-eeee8f7/Rustloader.app`, and again on the installed `/Applications/Rustloader.app`. That covers both architectures in every Mach-O, the tool versions, a CLI download, the GUI start (data folder mode 700) and YouTube `jNQXAC9IVRw` as H.264 + AAC (19.06 s), all with Finder's `PATH` and a temporary `HOME`.

### How it was installed

1. Checked first: no Rustloader running and nothing holding the data folder open; the installed bundle was `com.rustloader.app` with the recorded binary (`bd0fd2b9…`); `/Applications`, the backup folder and `dist/` are on one APFS volume.
2. Backup, mode 700: `~/Library/Application Support/Rustloader Backups/20261202-051635-pre-upgrade/`. It holds the data folder, a `.backup` snapshot of the database (integrity ok), the preferences, the saved window state, `MANIFEST.txt` and, after the swap, the previous app as `Rustloader-0.11.0-installed.app`.
3. `ditto` to `/Applications/.Rustloader-staging-<stamp>.app`, compared file by file with the build (141 files), then exchanged with `/Applications/Rustloader.app` in one atomic `renamex_np(RENAME_SWAP)`, then `lsregister -f`. The bundle id resolves to `/Applications/Rustloader.app`.
4. The database schema is unchanged since v0.11.0, so nothing was migrated. After the install the app opened the real profile twice (once through `open`, as Finder does); history, settings and `events.jsonl` were unchanged and nothing was logged as a warning.

### Found during the install: the old build rewrote history on launch

The previously installed build predates `00e76c1` (#84, the monitor baseline). Every launch wrote the launch time into `completed_at` of each finished and failed row, and dropped the size of rows whose file is gone. It happened when that app was opened at 06:05 on 2026-12-02 (29 rows), and before that on 2026-11-02. Reproduced on copies of the backup: the old binary changed 29 rows within 25 s, the `eeee8f7` binary none. The 29 rows were restored from the pre-upgrade snapshot; the damaged state is kept as `rustloader-after-0605-launch.db` in the backup folder.

### Rollback

Quit Rustloader. Move `/Applications/Rustloader.app` aside, move `Rustloader-0.11.0-installed.app` from the backup folder back to `/Applications/Rustloader.app`, and run `lsregister -f` on it. The database needs no change (same schema). That old build rewrites history times again on its next launch (above).

## Earlier build with the visual polish (2026-12-02, removed)

`dist/preview-6a0287a/`, built from `6a0287a` and checked with `check-bundle.sh --youtube` (all PASS), was superseded by the installed build and deleted to free disk space.

## Build (first candidate)

- Source: `dev/next-generation` at `971cfd3`, which passed full local CI with end-to-end checks (425 tests, clippy, fmt, audit, six release-binary checks).
- Command: `scripts/build-macos-app.sh` (universal: x86_64 + arm64), 12 m 39 s.
- Outputs, local only:

| File | Size | SHA-256 |
|---|---|---|
| `dist/Rustloader-0.11.0.dmg` | 295,549,303 bytes | `0ed597f9b146ed05583c22c105cfacaae065fcc3ee06c5b88732b82a3ae97c8d` |
| `dist/Rustloader.app/Contents/MacOS/Rustloader` | (in the 624 MB app) | `93fa76e5f6170d520f72f2fe86264a4339f11b9b01bc745afd7efdeee836d633` |

- Bundled tools:
  - yt-dlp 2026.11.23: the official onedir build, pinned by version and SHA-256.
  - deno 2.9.8 and ffmpeg/ffprobe 9.1: still fetched unpinned and unverified by the build script (follow-up).

## Checks run on the bundle (`tools/local-ci/check-bundle.sh dist/Rustloader.app --youtube`)

The checker runs the bundle's own executable with Finder's minimal `PATH` and a fresh `HOME`. All passed:
- `Info.plist` version 0.11.0.
- Every bundled Mach-O carries both architectures: Rustloader, `yt-dlp_macos`, deno, ffmpeg, ffprobe.
- Bundled yt-dlp answers 2026.11.23; deno 2.9.8 and ffmpeg 9.1 answer.
- A 4 MiB download through the bundle arrives byte-identical.
- The window starts, creates its data folder with mode 700, and is still running after 15 s.
- YouTube `jNQXAC9IVRw` as MP4: H.264 + AAC, 19.06 s.

What the dev tree's checks add (same commit):
- `cargo test --all` (425), including the headless GUI scenario: the 51-control matrix, layouts at 900x600, 1280x800 and 1440x900, and Dark and Light.
- The local CI end-to-end checks on the release binary.

## Not verified

- The native window and dialogs, seen by a person. This program has had no screen access.
- Apple Silicon. The arm64 slice is present but was not run; this Mac is Intel (macOS 13.7.8).
- Gatekeeper on another Mac. The app is unsigned, so the first launch needs right-click › Open (see `SIGNING.md`).
- Windows and Linux. No private CI (BLK-4).
- Sites that need a signed-in browser (Vimeo, age-restricted YouTube): needs the owner's permission to use their browser's sign-in.

## Owner decisions before any release

1. The security release first. The private advisories' fixes are on `dev/next-generation` and must reach `main` through the advisory process (BLK-1) before anything here is published.
2. Version number and release notes. `release-notes-0.11.0.md` is the owner's file and was left untouched.
3. Signing and notarisation (Developer ID).
4. Whether to pin and verify deno and ffmpeg in the build script before release.
5. Run the candidate on an Apple Silicon Mac, and look at the real window once.
