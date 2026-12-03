# Security tracker (public)

This file lists public items only.

| Item | Status |
|---|---|
| RUSTSEC-2026-0459 (bundled SQLite) | **FIXED** in #103 (`46228a2`), CI Security Audit green |
| AUD-26: three unsound dependency advisories with lockfile-only fixes | **FIXED** in #104; the remaining lru ×2 and memmap2 are pinned by iced 0.12 |
| AUD-10: `--experimental-aria2c` sends HTTPS through aria2c, and every release through 1.37.0 accepts certificates with the wrong EKU (CVE-2026-8367, CVSS 4.8; checked 2026-11-30) | **FIXED on `dev/next-generation`**: the flag is ignored with a warning (DEC-5); not yet on `main` |
| PERF-2 (unreleased, dev only): after a power loss the resume sidecar could reach the disk before the download file's data, so a resume would trust unwritten ranges (found by an automated security review of the dev commit) | **FIXED on `dev/next-generation`** (`185ceef`): the file is flushed before each progress save |
| AUD-12: the bridge authenticates the extension but not the app | OPEN |
| AUD-18: unsigned releases | BLOCKED (BLK-2) |

`cargo audit` passing is not a security claim; application-level tests are tracked per fix.
