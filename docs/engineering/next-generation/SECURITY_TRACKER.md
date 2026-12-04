# Security tracker (public)

This file lists public items only.

| Item | Status |
|---|---|
| RUSTSEC-2026-0459 (bundled SQLite) | **FIXED** in #103 (`46228a2`), CI Security Audit green |
| AUD-26: three unsound dependency advisories with lockfile-only fixes | **FIXED** in #104; the remaining lru ×2 and memmap2 are pinned by iced 0.12 |
| AUD-10: `--experimental-aria2c` sends HTTPS through aria2c, and every release through 1.37.0 accepts certificates with the wrong EKU (CVE-2026-8367, CVSS 4.8; checked 2026-11-30) | **FIXED on `dev/next-generation`**: the flag is ignored with a warning (DEC-5); not yet on `main` |
| PERF-2 (unreleased, dev only): after a power loss the resume sidecar could reach the disk before the download file's data, so a resume would trust unwritten ranges (found by an automated security review of the dev commit) | **FIXED on `dev/next-generation`** (`185ceef`): the file is flushed before each progress save |
| M1 S-1: thumbnails trusted a typed link's host by name, so a public name re-pointed at a private address got a blind GET (in 0.12.0) | **FIXED on `dev/next-generation`** (M1), unreleased |
| M1 S-2: a segment's ranged reply was checked only on resume, and only its start, so a wrong reply could be written into the file (in 0.12.0) | **FIXED on `dev/next-generation`** (M1), unreleased: every reply is checked before a byte of it is written, and a `206` that names another version stops the download (DEC-23). 0.12.0 already sent `If-Range` and stopped on a `200` of another version |
| M1 S-6: "Open File" launched a server-named file that carried no quarantine mark, so macOS never asked first (in 0.12.0) | **FIXED on `dev/next-generation`** (M1), unreleased: the queue marks finished files (I-15). The command line does not mark its files |
| M1 S-5, S-7, S-8: engine-update leftovers, the instance lock opened through a symlink, a write token on every release job | **FIXED on `dev/next-generation`** (M1), unreleased |
| BLK-5 (M1 S-9): the `.dmg` redistributes GPLv3+ builds of yt-dlp and ffmpeg; from M1 the bundle carries the notices and the GPL text | OPEN: owner decision |
| BLK-6: `main` has no branch protection; BLK-7: private vulnerability reporting is off | OPEN: owner |
| AUD-12: the bridge authenticates the extension but not the app | OPEN |
| AUD-18: unsigned releases | BLOCKED (BLK-2) |

`cargo audit` passing is not a security claim; application-level tests are tracked per fix.
