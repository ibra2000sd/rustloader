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

## PERF-1c (dev/next-generation `cb844f4`), measured 2026-11-30

The GUI path for a direct file no longer runs yt-dlp `extract_info` and `get_direct_url`. The cost of those two calls was measured directly against a local direct file: 5.97, 5.06 and 5.13 s (system yt-dlp 2026.06.09; `--dump-json`, then `-g`).

A full GUI download was not timed, because this session cannot drive the window. The saving is therefore INFERRED from the removed calls. In exchange, page URLs now get one probe request before yt-dlp, bounded by the probe's 10 s timeout.

## PERF-2 (dev/next-generation `6987c74`), measured 2026-11-30

Segments write at their offsets of one download file; the merge is gone (ADR 0005). Release builds, CLI, 200 MiB of random bytes from the audit's `range_server.py` over loopback, 4 alternating runs after a warm-up, every output hash identical. Script: `tools/bench/phases.sh` with the audit's `range_server.py` (wall time, `/usr/bin/time -l` CPU, and how long the `.merging` file exists).

| Build | Wall time | System CPU | Merge |
|---|---:|---:|---:|
| dev `23db9a2` | 4.02 / 4.03 / 4.86 / 5.05 s | 1.09–1.48 s | 1.04–1.71 s |
| PERF-2 | 2.51 / 2.73 / 2.80 / 3.84 s | 0.64–0.70 s | none |

Same machine, same session: curl 1.53–2.38 s, aria2c -x16 1.45–2.06 s. Medians: about 2.8 s against 4.4 s; the audit's target (within 1.5x of curl) is about 2.9 s at curl's median. Peak disk use is now one copy of the file.

The follow-up that flushes the download file before each progress save (so a sidecar is never ahead of the data after a power loss) cost nothing measurable here: 2.24 / 2.30 / 2.31 / 3.55 s against 2.04 / 2.42 / 2.58 / 3.64 s without it, alternating, hashes identical. A 200 MiB loopback download saves only once or twice; longer downloads were not measured.

## Measurement rule (learned 2026-11-28)

Checkouts with identical `Cargo.toml`/`Cargo.lock` that share a target directory can reuse each other's binary (Cargo reports `Fresh`). Before an A/B build, remove `target/<profile>/deps/rustloader-*` and `target/<profile>/.fingerprint/rustloader-*`. Then confirm `Compiling rustloader` for each checkout and that the binary hashes differ.
