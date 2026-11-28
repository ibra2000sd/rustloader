# Security findings

Assessment date 2026-11-28. Only owned code and local fixtures were tested; no third-party service was probed. "Confirmed" means reproduced or proven from code; "hypothesis" is marked as such.

## Fixed and merged this cycle

| PR | Issue | Severity | Proof |
|---|---|---|---|
| #100 | **16 RustSec advisories** in the TLS/HTTP stack: h2, rustls (×4), rustls-webpki (distrusted intermediates), webpki-roots (distrusted roots), url, quinn (lockfile only) | High (network-facing) | `cargo audit`: 17 → 1 |
| #86 | Extension sent the **pairing token to every port** during discovery, so anything bound to 46150–46154 collected the token and later the page cookies | High (local attacker) | node test fails 3/5 on the old client |
| #93 | Page script could **drive the in-page overlay** (open shadow root, no `isTrusted`) and seed the media list | Medium (opt-in feature) | node tests |
| #95 | Live session-cookie files were **world-readable** between write and chmod; invalid JSON in error bodies; unbounded connection fan-out on the bridge | Medium | end-to-end bridge test |
| #77 | yt-dlp kept downloading after **cancel/pause** (user intent ignored, keeps network/disk use) | Medium | stub-process test |
| #80 | **Panic** on long Arabic/CJK/emoji titles (crash after the download) | Medium (DoS) | 3 tests panic on old code |

## Open

**AUD-05 — RUSTSEC-2026-0459, bundled SQLite < 3.54 (CVSS 6.8).** *Confirmed affected; fix in #103.*
- **Trigger** (per the advisory): the process opens a database together with a crafted sibling `-wal` file.
- **Correction.** An earlier version of this section said the advisory was out of reach: Rustloader's database runs in rollback-journal mode, and it claimed SQLite ignores a `-wal` for such a database. **That was wrong.** The bundled SQLite opens a sibling `-wal` whenever one exists next to a non-empty database, whatever journal mode the database records (`pagerOpenWalIfPresent` in `sqlite3.c`). The journal-mode argument gives no protection, so the advisory is treated as affecting Rustloader.
- **Fix (#103):** bundle SQLite **3.54.1**, through sqlx 0.9.1 and libsqlite3-sys 0.40.0, **without upgrading iced**.
  - **The obstacle:** sqlx 0.9.1's unused Postgres backend pulls whoami 2 → `web-sys ≥0.3.77`, while iced 0.12 pins `web-sys` 0.3.67.
  - **The workaround:** a never-compiled stub for that backend.
  - No audit exception is used.

The iced 0.12 pin no longer blocks this security fix. It still blocks Arabic text-input shaping and is behind most of the 20 "unmaintained/unsound" audit warnings; plan the iced upgrade (see the roadmap) and remove the stub with it.

**AUD-10 — `--experimental-aria2c` routes HTTPS through aria2 1.37.0.** *Confirmed from NVD.*
- aria2 has had no release since 2023-11-15.
- **CVE-2026-8367**: wrong certificate EKU accepted (4.8). This is the one relevant to rustloader's HTTPS transfers.
- CVE-2026-75421: stack buffer underflow in `IOFile::getLine` (4.0).
- CVE-2026-71832: BitTorrent-path DoS (6.2). rustloader does not use aria2's BitTorrent path.
- Mitigations: the flag is opt-in, CLI-only, labelled experimental, and aria2 is never bundled. It also freezes progress and gives no speed benefit for HLS/DASH (F-DL-001). **Recommend removing the flag.**

**AUD-12 — the browser bridge authenticates the extension, but not the app.** *Confirmed design limit.*
- #86 stopped the token from being broadcast.
- A local process that wins port 46150 can still claim to be rustloader.
- A server-proof challenge (nonce + HMAC with the pairing token on `/api/v1/ping`) closes it. This is a protocol change on both sides.

**AUD-13 — the design doc claims a `429` rate limit on bridge auth failures; there is none.** *Confirmed.* A 128-bit token makes brute force infeasible, so this is a doc/code mismatch rather than an exposure.

**AUD-18 — release artifacts are unsigned and un-notarised.** *Confirmed (ISSUE-009).*
- `SHA256SUMS.txt` covers the CI-built archives.
- The hand-built `.dmg` is checksummed only in the release notes.
- Users are taught to bypass Gatekeeper and SmartScreen.

## Reviewed and found sound

- **Process execution:** no shell anywhere in production code, argv-only. Every subprocess wait is bounded with a kill (I-1); download children are killed on drop (#77). The startup probe is bounded (#79).
- **Cookies** come from one place (`CookieConfig`, I-7). Bridge cookie files are 0600, per request, and cleared at startup.
- **TLS:**
  - rustls + webpki-roots, patched in #100.
  - The insecure-TLS escape hatch is per download, one-shot, never persisted, and never available to bridge requests (#68).
- **Filenames:**
  - The GUI and CLI share one sanitizer (`cli::sanitize_filename`, #96), cut on character boundaries (#80). The organizer keeps a second one (`FileOrganizer::sanitize_filename`) for playlist and category folders.
  - Neither rejects Windows reserved device names (`CON`, `NUL`, `COM1`…), recorded as AUD-24.
  - Server-suggested names pass through `safe_file_component`.
  - Collisions are sidestepped, not overwritten (#83).
- **No transparent decompression:** reqwest is built without gzip/brotli, so there is no decompression bomb and no `Range`-on-encoded-body hazard.
- **Local-network destinations are allowed.** That is deliberate for a desktop downloader (NAS/LAN); the remote-trigger path, the bridge, is token-gated.

## Supply chain

- `cargo audit` after #100: **1 vulnerability** (AUD-05) and **20 allowed warnings**: 11 unmaintained, 6 unsound, 3 yanked.
- **Three of the unsound warnings have semver-compatible fixes** (AUD-26). A `cargo update --dry-run` resolves all three without touching `Cargo.toml`:
  - tokio 1.52.3 → 1.54.1 (RUSTSEC-2026-0386)
  - event-listener 5.4.1 → 5.4.2 (RUSTSEC-2026-0221)
  - rustix 1.1.4 → 1.1.6 (RUSTSEC-2026-0486)
- The other three unsound warnings, memmap2 0.8.0 and lru 0.12.5 (two advisories), are pinned by iced 0.12's text stack (fontdb/cosmic-text and glyphon, per `cargo tree -i`). They clear only with the iced upgrade (AUD-06).
- Documented ignores in `.cargo/audit.toml` are unchanged.
- `cargo deny` is installed but has no `deny.toml`. Adding license/source policy is cheap and recommended.
