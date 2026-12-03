# Local builds and the installed app (redesign mission M8, visual polish, final install)

**Status (2026-12-02):** the build from `eeee8f7` is installed as `/Applications/Rustloader.app` on this Mac (below). Nothing is published. The app is **not signed or notarised**, and the version is still **0.11.0**, marked as a development build. Releasing it, and under which version, is the owner's decision.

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
