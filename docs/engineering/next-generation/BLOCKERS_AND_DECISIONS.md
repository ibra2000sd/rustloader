# Blockers and decisions

## Blockers (need the owner)

| ID | Blocker | Needed action | Effect |
|---|---|---|---|
| BLK-1 | The release baseline needs maintainer action | Maintainer (details with the maintainer) | Nothing is merged to `main`; no release |
| BLK-2 | Code-signing certificates (Apple Developer ID, Windows) | Purchase/decision (paid) | Releases stay unsigned (AUD-18) |
| BLK-3 | Release and advisory publication | Owner approval | — |

## Decisions

| ID | Decision | Why | Date |
|---|---|---|---|
| DEC-1 | Until BLK-1 clears, work on independent branches off `main`, open PRs for CI, and merge nothing | Owner rule: no feature work on a known-vulnerable release branch | 2026-11-28 |
| DEC-2 | BitTorrent engine candidate: librqbit, in-process | Apache-2.0, pure Rust, Tokio-native, maintained (#102 `TORRENT_ENGINE_AUDIT.md`); must pass a PoC before adoption | 2026-11-28 |
| DEC-3 | Keep iced 0.12 for now; plan 0.14 as its own milestone (M5) | The upgrade touches every view; it blocks text-input shaping and some unsound-dependency fixes, but not the SQLite fix (#103) | 2026-11-28 |
