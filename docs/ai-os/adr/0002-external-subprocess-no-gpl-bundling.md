# ADR 0002 — Third-party binaries via external subprocess; no GPL bundling

**Status:** Accepted
**Date:** 2026-06-30

## Context
rustloader relies on external tools (today `yt-dlp`; possibly `aria2c` in future).
How a third-party tool is integrated has licensing consequences:
- **Arms-length subprocess** — spawn a separately-installed binary, located via
  bundle/PATH detection. The dominant view is this does not make rustloader a
  derivative work of the tool; no third-party code is linked or redistributed.
- **Bundling the binary** into the distribution (as the macOS `.app` bundles
  yt-dlp) **redistributes** that binary, which for a copyleft (GPL) tool triggers
  the GPL's obligations (source offer, license text, notices) **on the whole
  distribution** — incompatible with an MIT posture (`0001`).

Verified facts (2026-06-30): **aria2 is GPL-2.0+** (aria2.github.io; copyleft —
distributing binaries requires providing/offering source). **yt-dlp is The
Unlicense / public domain**, so bundling it imposes no copyleft — which is why the
existing yt-dlp bundling is unproblematic and does not generalize to aria2.

## Decision
Integrate all third-party download/extraction binaries as **external subprocesses**
located via detection (mirroring `find_ytdlp`). **Do not bundle GPL-licensed
binaries** (e.g. aria2) into the distribution. If aria2 is adopted (`F-DL-001`),
require/auto-detect an externally-installed `aria2c`; do not ship it inside the
app.

## Consequences
- Keeps the distribution's license clean (MIT, once `0001` lands).
- Users must have the external tool installed (same model as yt-dlp); detection +
  a clear "not found" message are required.
- Public-domain tools (yt-dlp) may still be bundled; this ADR constrains copyleft
  binaries specifically.

## Invariant
Recorded as `I-9` in `invariants.md`.

## Amendment — 2026-12-04
Two of the "Verified facts" above did not describe what the macOS `.dmg`
ships, and the Decision was never true of it:

- The bundled yt-dlp is the official PyInstaller build (`yt-dlp_macos.zip`).
  yt-dlp's README, section "Licensing" (read 2026-12-04), says the
  PyInstaller-bundled executables include GPLv3+ licensed code and that the
  combined work is licensed under GPLv3+. Only yt-dlp's own source is under
  the Unlicense.
- The bundled ffmpeg and ffprobe (builds from ffmpeg.martin-riedl.de) are
  configured `--enable-gpl --enable-version3`; `ffmpeg -L` prints the GPL,
  version 3 or later.
- deno is MIT (its `LICENSE.md` at v2.9.8, read 2026-12-04).

So every `.dmg` released so far, v0.12.0 included, redistributes GPLv3+
programs. They remain separate programs that Rustloader starts as
subprocesses; Rustloader's own code links none of them, and its source stays
published under MIT. Whether the "whole distribution" reading in the context
above applies to the `.dmg` is part of BLK-5.

What changed with this amendment: the bundle now carries
`THIRD-PARTY-NOTICES.txt` and `GPL-3.0.txt`, and the bundle check fails
without them. What did not: whether to keep bundling these builds, and what
redistributing them requires beyond the notices, is the maintainer's decision
(BLK-5 in `docs/engineering/next-generation/BLOCKERS_AND_DECISIONS.md`). This
amendment records facts; it is not legal advice. The rule for a new tool
stands: check its licence on its publisher's page before bundling it.

## Amendment 2 — 2026-12-04 (v0.13.0)
BLK-5 is decided (DEC-28): the GPLv3+ builds of yt-dlp and ffmpeg stay in the
`.dmg`, and the redistribution is meant to follow the licence instead of
avoiding it. It has not been legally reviewed ("Not done" below).

- The programs stay unmodified, separate and started as subprocesses.
- The app carries the GPL's text, a notices file that names each tool, its
  build and its licence, deno's licence, and the licences of the Rust crates
  compiled into Rustloader.
- The source of the two GPL builds is offered where the `.dmg` is: two
  archives on the same GitHub release (GPLv3 section 6d), named in the notices
  inside the app and in the release notes. `scripts/bundled-tools-source.py`
  collects them: ffmpeg, the libraries its build script fetches and that
  script; yt-dlp at its tag, the Python packages its macOS build pins, and
  Python; and the libraries those builders' records say are compiled into
  them. Each archive's `README.txt` lists what it holds and what it leaves
  out.

Not done: a lawyer has not reviewed this. Rustloader did not compile either
build, so the archives hold what the builders' own records name (their build
script and version lists, yt-dlp's pinned requirements), not sources proved
byte for byte to be the builders' inputs. Some sources are not copied into
the archives: each `README.txt` says which.

The Decision above ("do not bundle GPL-licensed binaries") therefore no longer
describes the project: a GPL tool may be bundled when it stays a separate
program and its source is offered with every release that carries it.
