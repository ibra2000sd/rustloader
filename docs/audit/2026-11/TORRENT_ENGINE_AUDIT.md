# BitTorrent audit

## Current state: not implemented (category D-minus)

- `grep -iE "torrent|magnet|bittorrent|librqbit|libtorrent"` over `src/` and `Cargo.toml` → **0 files**.
- The same search over ROADMAP, CHANGELOG and `docs/ai-os/` → **0 lines**. Torrents are not even planned in the repo.
- Nothing to test; no claim of support is possible.

## Options (researched 2026-11-28 from crates.io, GitHub, NVD and RustSec)

| | librqbit | libtorrent via `lt-rs` | aria2 (RPC) | Transmission / qBittorrent (RPC) |
|---|---|---|---|---|
| Latest | 9.1.0, 2026-10-29 | lt-rs 0.1.4 (4 of 5 versions yanked); libtorrent 2.1.3, 2026-11-23 | **1.37.0, 2023-11-15** | 4.1.4 / 5.3.1, Oct–Nov 2026 |
| License vs ADR 0002 | Apache-2.0 — can be linked | MIT binding + BSD-3 — can be linked | GPL-2.0 — external only | GPL — external only |
| Integration | in-process, async, **Tokio-native, pure Rust** | C++ via cxx, Boost + b2, ~15-min first build | external process, JSON-RPC with push | external daemon the user installs |
| Magnet / DHT / PEX / UDP trackers | yes | yes | yes | yes |
| BitTorrent v2 | no (open PR) | yes | not documented | Transmission no |
| File selection / priorities | select yes, priorities no (open PR) | both | select yes | both |
| Peer encryption (MSE/PE) | **no** (open PR) | yes | yes | yes |
| Security record | no advisories; no fuzzing | OSS-Fuzz project | **unpatched 2026 CVEs, no release since 2023** | qBittorrent had 2023–2025 CVEs, patched |
| Maintainers | effectively one | active upstream; binding has one | stalled | active |

Source detail is in the research notes behind this report; the key facts above were each read from a page fetched today.

## Recommendation

**Adopt librqbit in-process**, with `default-features = false` and its `rust-tls` feature. It is the only option that is permissively licensed, pure Rust, Tokio-native, actively released and CI-tested on Windows, macOS and Linux. **Effort: M** (the library does the protocol work).

Integration work rustloader still owns:
- a torrent engine beside the HTTP engine, behind the same command/progress contract (I-3);
- persistence through the append-only event log (I-6);
- a file-picker dialog for multi-file torrents;
- settings for port, rate limits, UPnP and seeding;
- tests on all three OSes, with a local tracker swarm rather than public peers.

**Rustloader must validate every torrent file path itself** before writing:
- plain path components only, no `..`, no absolute paths;
- no Windows drive prefixes, no reserved device names.

The research flagged, as an untested hypothesis, that librqbit's validator may not reject a Windows drive prefix, and that `PathBuf::push` with such a component replaces the base directory. Treat that as a must-test, not a known bug.

**Not recommended:**
- aria2 for BitTorrent: unpatched CVEs on its BitTorrent code path, no release in three years.
- libtorrent bindings: immature; C++/Boost build burden on Windows.

**Later, optional:** an adapter to an external Transmission or qBittorrent daemon for users who need peer encryption or v2, which librqbit lacks. GPL is acceptable there under ADR 0002.

## Risks

- **Single maintainer**, and two major versions in about 14 months. Pin the version and wrap the API so a churn costs one module.
- **No peer encryption.** Some swarms require it, so expect fewer peers there.
- **Binary size and a second reqwest copy** (librqbit uses reqwest 0.13; rustloader uses 0.12). The real cost needs measuring.
- **Legal/safety posture.** Test only with freely redistributable torrents or a local swarm. Do not seed by default.
