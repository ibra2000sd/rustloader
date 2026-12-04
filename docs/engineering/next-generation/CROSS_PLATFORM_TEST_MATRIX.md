# Platform test matrix

macOS is the only platform developed and released after v0.12.0
(DEC-21, 2026-12-04). "TESTED" names where; nothing here is claimed for a
place it did not run.

| Platform | CI tests | CI runtime smoke | Run by hand | Packaging |
|---|---|---|---|---|
| macOS, Intel (x86_64) | TESTED on the `macos-15-intel` runner (pull request #113): 504 tests, clippy, fmt | TESTED, same: `--version` and one CLI download | TESTED: this Mac (macOS 13.7.8, i7-7700HQ), CLI and GUI, the packaged app | universal `.dmg`, built by hand, unsigned |
| macOS, Apple Silicon (arm64) | TESTED on the `macos-latest` runner (arm64, the macOS 26 image; pull request #113): 504 tests, clippy, fmt | TESTED, same: `--version` and one CLI download, not the window | NOT VERIFIED: the arm64 half of the app is built and checked for structure (`lipo`), never launched on Apple Silicon hardware (BLK-8) | same `.dmg` |
| Windows x86_64 | Portability check only: runs, does not block (I-10). On pull request #113 the first run did not compile (M1's one Windows build break, fixed in `7937a42`); the second passed: 443 tests, clippy, fmt | passed on the second run | NOT VERIFIED | none after v0.12.0 (its `.zip` stays on that release) |
| Linux x86_64 | Portability check only: runs, does not block (I-10). Passed on pull request #113 (Ubuntu): 494 tests, clippy, fmt | passed, same | NOT VERIFIED | none after v0.12.0 (its `.tar.gz` stays on that release) |

The app requires macOS 12 or newer: the bundled deno, ffmpeg and ffprobe are
built for 12.0 (`vtool -show-build`, checked 2026-12-04). The app has been run
on macOS 13.7.8 only; CI's macOS 15 and macOS 26 runners run the tests and
the command line.
