# Active milestone — UX redesign mission (2026-12-01), on top of roadmap M1

**M2, torrents and magnet links (owner request 2026-12-04, completed text 2026-12-05): DONE, and released as v0.14.0 (2026-12-05).** Engine, queue task, file choice, verification, sharing, Recheck, Search, the player window, and links and files from macOS. Record: `docs/engineering/m2/`; the release: `CURRENT_STATE.md`. No milestone is active now: the next one is the owner's choice, and `NEXT_SESSION_HANDOFF.md` lists what is open.

**macOS mission M1 (owner request 2026-12-03): DONE, and released as v0.13.0 (2026-12-04).** macOS foundation, security and reliability; this "M1" is that mission's first milestone, not the roadmap's M1 below. Record: `M1_LEDGER.md`; the release: `CURRENT_STATE.md`. The candidate built before the release (`Rustloader-0.12.0-dev-a533930.dmg`, `RELEASE_CANDIDATE.md`) is superseded by it.

**Released (2026-12-03):** everything below shipped in v0.12.0 (tag `v0.12.0` at `main` `2246530`). No next milestone is chosen yet; post-release follow-ups are in `NEXT_SESSION_HANDOFF.md`, and post-release changes go under `CHANGELOG.md` [Unreleased].

**Visual polish mission (owner request 2026-12-02): DONE on dev** (`9d00a7b`; thumbnail-fetch hardening `27c29ee`, `d429a87`; real-window fixes `0527fc3`; local CI green at `6a0287a`). Icons, thumbnails and preview cards, and polished New Download, Queue, History and Settings, in Dark and Light. Verified headlessly, plus one opt-in run against a real YouTube video. Record: `VISUAL_POLISH.md`.

**Final build and in-place upgrade (owner request 2026-12-02): DONE.** The update experience (`bfb6e39`, DEC-19), local CI green at `eeee8f7`, built as `dist/final-eeee8f7/` and installed as `/Applications/Rustloader.app` with a backup and rollback. Not published, not signed. Record: `RELEASE_CANDIDATE.md`.

**Redesign mission (owner request 2026-12-01).** Its milestones are numbered M1–M8 inside that mission. They are not the roadmap's M-numbers below.

| Mission milestone | Status | Record |
|---|---|---|
| M1 Media compatibility: YouTube and Vimeo root causes, pinned and checksummed yt-dlp | DONE on dev | `MEDIA_DOWNLOAD_COMPATIBILITY.md` |
| M2 New Download: one field, check then download, only the choices that apply, no overflow at 900x600, 1280x800 and 1440x900 | DONE (headless-verified) | `UI_CONTROL_FUNCTIONAL_MATRIX.md` |
| M3 Contextual errors: short message, one action, Details, URL kept | DONE for New Download; the Queue rows wait for M6 | same |
| M4 Simple and Advanced modes | DONE: one remembered "Show advanced options" (Settings › General, New Download, Queue Start Over) | `UI_CONTROL_FUNCTIONAL_MATRIX.md` |
| M5 One truthful update flow (verified official sources, checksums, staging, rollback) | DONE on macOS: Settings › Updates says what a check found; Diagnostics; video-engine updates from the official release, signature- and checksum-verified, staged, with rollback (DEC-19) | `UPDATE_FLOW.md` |
| M6 Queue, History and Settings redesign | DONE: Settings sections, Queue and History rows, Appearance (Dark and Light) | same |
| M7 Full functional UI matrix | DONE: 51 controls, 31 driven headlessly with effects checked; the rest need a person or the network, or are listed as not exercised. Found and fixed UI-14 (Start Over) | `UI_CONTROL_FUNCTIONAL_MATRIX.md` |
| M8 Local release candidate (real macOS bundle, not published) | DONE: built from `971cfd3`, checked with `tools/local-ci/check-bundle.sh`; not published, installed or signed | `RELEASE_CANDIDATE.md` |

## Roadmap M1 (direct downloading), with M0 and M5 groundwork

**M0, security and a stable foundation:** the security-release baseline is integrated locally in `dev/next-generation` and waits for maintainer action before it can reach `main` (BLK-1). Nothing goes to `main` from this program until then.

**M1, exceptional direct downloading: IN PROGRESS.** "dev" means merged into `dev/next-generation` and passing local CI there (macOS).

| Item | Issue | Status | Where |
|---|---|---|---|
| Resume detects a changed remote file (ETag / Last-Modified / If-Range) | AUD-01 (P1) | DONE | `main` (#105) |
| Lockfile-only fix for three unsound dependency advisories | AUD-26 | DONE | `main` (#104) |
| Coalesce merge progress events | PERF-3 | DONE | `main` (#108) |
| No yt-dlp probe for direct files (CLI) | PERF-1 | DONE | dev (public PR #107 still open) |
| A database that can't be opened no longer panics at launch | AUD-14 (P1) | DONE | dev |
| `--experimental-aria2c` ignored with a warning (CVE-2026-8367) | AUD-10 | DONE | dev |
| A resumed download no longer reads as Stalled; extraction and ffmpeg phases aren't stalls | AUD-09 | DONE | dev |
| CLI `-f mp4` saves an MP4 | AUD-07 | DONE | dev |
| Free-space check before the transfer; macOS counts purgeable space. Since PERF-2 there is no merge copy to count | AUD-02 | DONE (macOS and Linux code; Windows skipped; Linux not built) | dev |
| `429`/`503` back-off honouring `Retry-After`, without discarding a resumed segment's bytes | AUD-03 | DONE | dev |
| Per-host connection cap (32, DEC-9); `429` on the probe and the single-connection path; retry jitter | AUD-03b | DONE | dev |
| Segments write into one file; no merge (ADR 0005): 200 MiB in about 2.8 s instead of 4.4 s | PERF-2 | DONE | dev |
| Skip the startup `--version` probe in CLI mode | PERF-1b | LATER (small gain; needs the probe moved into the library) | — |
| GUI: no yt-dlp for direct files (two calls, 5.1–6.0 s here, removed) | PERF-1c | DONE | dev |

**M5 groundwork:** the control inventory is done (`UI_CONTROL_FUNCTIONAL_MATRIX.md`). UI-01 (status line), UI-02 (limits apply live) and UI-03 (downloads organized in the chosen folder) are DONE on dev. UI-05 (Enter submits) and UI-06 (failed opens are reported) are DONE on dev. UI-01, 02, 03, 05 and 06 are VERIFIED by the headless runtime check (`tests/gui_headless.rs`, DEC-8), which also found and fixed UI-07, 08 and 09. Not verified: the OS window itself and native dialogs (Browse..., the AUD-14 database prompt). UI-04 (keep the URL until the download is queued) is DONE and verified the same way.

Acceptance criteria are defined per item before implementation (see `ROADMAP.md`).
