# Security tracker (public)

This file lists public items only.

| Item | Status |
|---|---|
| RUSTSEC-2026-0459 (bundled SQLite) | **FIXED** in #103 (`46228a2`), CI Security Audit green |
| AUD-26: three unsound dependency advisories with lockfile-only fixes | PR #104 (local gates pass); the remaining lru ×2 and memmap2 are pinned by iced 0.12 |
| AUD-10: `--experimental-aria2c` sends HTTPS through aria2 1.37.0 (unpatched 2026 CVEs) | OPEN |
| AUD-12: the bridge authenticates the extension but not the app | OPEN |
| AUD-18: unsigned releases | BLOCKED (BLK-2) |

`cargo audit` passing is not a security claim; application-level tests are tracked per fix.
