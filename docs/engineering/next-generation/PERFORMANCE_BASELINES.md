# Performance baselines

**Baseline 2026-11-28** (pre-#103 tree; #103 does not touch the transfer path). Method and scripts: #102 `docs/audit/2026-11/PERFORMANCE_BASELINE.md` and `bench/`. Setup: 200 MiB file, loopback server, 3 runs, medians, macOS 13.7.8 on an i7-7700HQ.

| Scenario | curl | aria2c -x16 | rustloader |
|---|---:|---:|---:|
| Unthrottled | 1.96 s | 1.90 s | 8.21 s |
| Each connection capped at 10 MB/s | 20.07 s | 1.96 s | 8.49 s |

**Measured costs:**
- PERF-1: yt-dlp probe, 2.27 s.
- PERF-2: merge, 1.91 s.
- PERF-3: 25,601 progress events.

Every performance PR must re-run this harness and show identical output hashes.

## PERF-1 (#107), measured 2026-11-28

Release builds, local Range server, unthrottled, 50 MiB, 3 alternating runs; yt-dlp calls counted by a `PATH` wrapper.

| Build | Median | yt-dlp calls | Output |
|---|---:|---:|---|
| `main` `46228a2` | 4.73 s | 2 | identical |
| #107 | 2.50 s | 1 | identical |

## PERF-3 (#108), measured 2026-11-28

Same setup as PERF-1. Progress lines per download: `main` 6,404; #108 22–25. Output identical. Wall time 6.13 / 6.75 / 4.85 s against 6.60 / 4.81 / 5.05 s, which is within noise, so no speed-up is claimed.

## Measurement rule (learned 2026-11-28)

Checkouts with identical `Cargo.toml`/`Cargo.lock` that share a target directory can reuse each other's binary (Cargo reports `Fresh`). Before an A/B build, remove `target/<profile>/deps/rustloader-*` and `target/<profile>/.fingerprint/rustloader-*`. Then confirm `Compiling rustloader` for each checkout and that the binary hashes differ.
