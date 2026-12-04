# Master product vision

A macOS desktop download manager, for Intel and Apple Silicon Macs, that people pick first for permitted content. (Until 2026-12-04 the aim was cross-platform; v0.12.0 was the last release for Windows and Linux, DEC-21.)

**Areas, in the owner's priority order:**
1. Security and user-data protection.
2. Download correctness.
3. Reliability.
4. Functional completeness.
5. Measured performance.
6. UX/UI.
7. The same behaviour on Intel and Apple Silicon Macs. The shared Rust code stays portable where practical.
8. Maintainability.
9. Advanced features.

**Non-goals:**
- Defeating DRM, paywalls, authentication or rate limits.
- Promising that "everything on the internet" can be downloaded.
- Ranking claims without measured comparisons.

**Release bar:** every core scorecard category at 4/5 or better, with test evidence (see `ROADMAP.md` → Scorecard).
