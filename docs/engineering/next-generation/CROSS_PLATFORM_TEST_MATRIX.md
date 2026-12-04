# Platform test matrix

macOS is the only platform developed and released after v0.12.0
(DEC-21, 2026-12-04). "TESTED" names where; nothing here is claimed for a
place it did not run.

| Platform | CI tests | CI runtime smoke | Run by hand | Packaging |
|---|---|---|---|---|
| macOS, Intel (x86_64) | Configured (`macos-15-intel` runner); first runs on the M1 pull request | Configured, same | TESTED: this Mac (macOS 13.7.8, i7-7700HQ), CLI and GUI, the packaged app | universal `.dmg`, built by hand, unsigned |
| macOS, Apple Silicon (arm64) | TESTED up to v0.12.0 on the `macos-latest` runner (arm64); this tree when its pull request runs | TESTED up to v0.12.0, same | NOT VERIFIED: the arm64 half of the app is built and checked for structure (`lipo`), never launched on Apple Silicon hardware (BLK-8) | same `.dmg` |
| Windows x86_64 | Portability check only: runs, does not block (I-10) | same | NOT VERIFIED | none after v0.12.0 (its `.zip` stays on that release) |
| Linux x86_64 | Portability check only: runs, does not block (I-10) | same | NOT VERIFIED | none after v0.12.0 (its `.tar.gz` stays on that release) |

The app requires macOS 12 or newer: the bundled deno, ffmpeg and ffprobe are
built for 12.0 (`vtool -show-build`, checked 2026-12-04). It has been run on
macOS 13.7.8 only.
