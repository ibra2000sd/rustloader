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

## M1 candidate against the published 0.12.0, measured 2026-12-04

M1 changed what the download engine accepts and when it stops (every ranged reply is checked, a `206` that names another version of the file stops the download, retry and resume fixes), not how it transfers. The question was whether that cost anything. Nothing was added per chunk, per write or per progress update, and no request was added (read in the diff, and confirmed by an independent reviewer).

**Result.** Against 0.12.0, through the CLI on one Intel Mac, no change in transfer time, CPU time, memory or `--version` time was measured. A difference under about 0.1 s on a 1.5 s download (7%) would not have been seen, nor one of about 1 MiB in peak memory. No speed-up is claimed, and nothing here compares Rustloader with other download managers.

Setup: the published app and the candidate app, both universal, on the Intel Mac (macOS 13.7.8): `/Applications/Rustloader.app` (0.12.0, `main` `2246530`) or a copy of it with the same hash, and the candidate (`a533930`). CLI, 200 MiB of random bytes from `tools/bench/range_server.py` over loopback, a fresh server per run, under a temporary home. All 352 timed downloads in parts 1 to 3 exited 0 with the right SHA-256. The machine was not idle (load average 2.5 to 8, other applications open, the installed 0.12.0 among them; 2 to 4 GiB of disk free). Raw logs, the scripts and an index of them (`README.txt`): `dist/m1-candidate-a533930/evidence/` in the maintainer's checkout.

**1. Strict alternation (0.12.0, candidate, 0.12.0, …): misleading, kept for the record.**

| Batch | 0.12.0, median (range) | Candidate, median (range) |
|---|---:|---:|
| 6 pairs, right after a long build | 2.01 s (1.71–2.51) | 2.48 s (1.75–3.38) |
| 12 pairs, 0.12.0 first in each pair | 1.91 s (1.54–2.22) | 2.32 s (1.46–3.46) |
| 12 pairs, candidate first in each pair | 1.77 s (1.36–3.40) | 1.74 s (1.49–3.20) |

Over the 30 pairs the candidate was the slower one 21 times (mean +0.27 s, standard deviation 0.81 s). These runs kept no log of the download itself, so the cause of their slow runs is inferred from later runs that did. There, a slow run was one in which one of the 16 segments had its first request fail ("error sending request", nothing written) and waited the engine's retry, 2 to 2.5 s: the reviewer of these numbers saw it in one run, and part 2 in 23 runs of its first row group, which took 2.86 to 3.44 s when no other run of that group took more than 2.68 s. In one batch above the slow runs came about every fourth run, and the fixed order put each of them on the same build. The reviewer's own 7 alternating pairs (candidate slower in 5, mean +0.12 s) are not in the table.

**2. Random order, failures counted** (40 rounds per row group; a second copy of 0.12.0 at another path as a control). The script was `retry-count.py`, kept with the evidence: it became `tools/bench/ab.py`, and takes the server script as an argument. The medians and intervals are from `tally.py` beside it.

| Server | | 0.12.0 | 0.12.0, copy | Candidate |
|---|---|---:|---:|---:|
| Listen queue of 5 (Python's default; the server as it was) | runs with a failed request | 6 of 40 | 8 of 40 | 9 of 40 |
| | median, all runs | 1.52 s | 1.57 s | 1.56 s |
| | median, runs without a failure | 1.50 s | 1.51 s | 1.47 s |
| Listen queue of 128 | runs with a failed request | 0 of 40 | 0 of 40 | 0 of 40 |
| | median (mean) | 1.48 s (1.57) | 1.51 s (1.59) | 1.53 s (1.55) |

- The failed requests are the benchmark server's: with a listen queue of 5, one of the 16 connections opened at once fails in about one run in five, whichever build runs (always a segment numbered 7 or higher, always its first attempt). With a queue of 128 there was none in 120 runs (made after the rounds with 5, not interleaved with them). `range_server.py` now sets 128.
- With the queue of 128, the candidate minus 0.12.0, paired by round: mean −0.02 s (95% interval −0.13 to +0.09 s). The candidate minus the copy of 0.12.0: −0.04 s (−0.10 to +0.03). The two identical 0.12.0 arms differ by as much: +0.01 s (−0.09 to +0.12).
- What a failed first request costs is the same in both builds and is by design: the segment retries after 2 s plus up to a quarter more. None of that is new in M1.
- `tools/bench/ab.py` in its final form (10 rounds, a copy of 0.12.0 and the candidate, the queue of 128): no failed request in 20 runs; medians 2.09 s and 2.07 s, the machine being slower that hour than for the table; candidate minus 0.12.0, paired: −0.24 s (standard error 0.17 s; 95% interval −0.61 to +0.14 s).

**3. Each connection capped at 2 MB/s** (`CAP=2 tools/bench/ab.py`, 8 rounds, random order, the queue of 128). Wall time of the whole command: 7.10 s for 0.12.0 (7.08–7.12) and 7.11 s for the candidate (7.08–7.28); paired difference +0.03 s (standard error 0.02 s; 95% interval −0.02 to +0.08 s); no failed request. An earlier run of 8 alternating pairs with the server as it was gave the same picture, but its log names its two arms only "A" and "B": the download file was being written for 6.44 s in both, within 0.03 s in every pair but one, where one run took 2.1 s longer (8.53 s), the size of one retry.

**CPU, memory, start.**
- CPU time (user plus system, medians of the 30 runs per build of part 1): 1.18 s against 1.19 s. Both include the yt-dlp version check the CLI runs at start, the same file in both bundles.
- Memory: the downloading process's own peak footprint was 26.1 to 28.0 MiB for 0.12.0 and 25.6 to 28.2 MiB for the candidate (the 10 rounds of `ab.py` above, `/usr/bin/time -l`); with each connection capped, 8.9 to 11.5 MiB and 9.0 to 12.0 MiB (8 rounds). The 47 MiB that `phases.sh` prints is the largest child's resident size, which is the yt-dlp version check (47.5 to 47.7 MiB when run on its own), not the engine.
- `--version`: in the four batches of the alternating script the installed 0.12.0 took less than the candidate (14 to 15 ms against 16 to 17 ms in three; 31 against 39 ms in the reviewer's, under load). It is not the build: 60 rounds in random order gave 14.3 ms for the installed 0.12.0, 16.0 ms for a copy of the same bytes in the scratch folder, and 16.1 ms for the candidate beside it. Whether the installed one is quicker for its place or because it was open at the time was not separated.

**Not measured.** The benchmark runs the CLI's direct download only. It says nothing about the app's queue and command loop, Pause and Cancel latency (Pause now waits, 5 s at most, until the download has stopped: R-3), window start-up, downloads through yt-dlp, real networks, other file sizes, or Apple Silicon.

## Measurement rule (learned 2026-11-28)

Checkouts with identical `Cargo.toml`/`Cargo.lock` that share a target directory can reuse each other's binary (Cargo reports `Fresh`). Before an A/B build, remove `target/<profile>/deps/rustloader-*` and `target/<profile>/.fingerprint/rustloader-*`. Then confirm `Compiling rustloader` for each checkout and that the binary hashes differ.

## Measurement rules (learned 2026-12-04)

- Compare builds with `tools/bench/ab.py`: a random order inside each round, a second copy of one build as a control, and the failed requests counted. It prints each arm's paired difference from the first arm with its standard error, and each run's peak memory; a run that fails or saves the wrong bytes is left out and makes it exit 1. Strict alternation put a periodic disturbance on one build and made it look 0.3 s slower.
- A slow run is not a slow transfer until its log shows no `download failed (attempt`: one failed request costs a retry of 2 to 2.5 s.
- A test server needs a listen queue larger than the connections the engine opens at once (16). The audit's copy of the server (`docs/audit/2026-11/bench/range_server.py`) and the sections above this one were measured with Python's default of 5, so a run there that is a second or more slower than its neighbours may be this retry and not the engine.
- Maximum resident size from `/usr/bin/time -l` is the largest child's (yt-dlp's). The process's own figure is "peak memory footprint".
- Compare binaries from the same folder, neither of them the running app: the installed app answered `--version` 2 ms sooner than a copy of itself elsewhere.
