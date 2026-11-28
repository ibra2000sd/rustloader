# Performance baseline

Measured 2026-11-28 on the release build of the final integrated tree (all fix PRs through #98), macOS 13.7.8, x86_64, Intel(R) Core(TM) i7-7700HQ CPU @ 2.80GHz, 16 GB RAM.

## Method

- **Server:** a 50-line Python `ThreadingHTTPServer` with `Range` support and an optional **per-connection** bandwidth cap. Loopback, so there is no real network latency.
- **Payload:** 200 MiB of `/dev/urandom`, sha256 `44fcebf1a97d209ec9cc63d9eeb2fca68784ba8f12875707df0bb3cd58c4306f`. Every output was hashed and **matched**.
- **Tools:** `curl` (one connection), `aria2c -x16 -s16 -k1M` (16 connections), `rustloader <url> -o <dir>` (CLI, native segmented engine; 16 segments for a 200 MiB file).
- **Metrics:** wall time, throughput, peak RSS and user+sys CPU from `/usr/bin/time -l`. Three repetitions per cell; the **median** is reported.

## Results

**Scenario A — unthrottled loopback.** Measures the client's own efficiency.

| Tool | Median time | Throughput | Peak RSS | CPU (user+sys) |
|---|---:|---:|---:|---:|
| curl, 1 conn | 1.96 s | 102 MiB/s | 2 MiB | ~0.9 s |
| aria2c, 16 conn | 1.90 s | 105 MiB/s | 44 MiB | ~1.0 s |
| **rustloader** | **8.21 s** | **24 MiB/s** | 81 MiB | **~8.5 s** |

**Scenario B — every connection capped at 10 MB/s.** Models a server that throttles per connection, which is where segmentation is supposed to pay off.

| Tool | Median time | Throughput |
|---|---:|---:|
| curl, 1 conn | 20.07 s | 10.0 MiB/s |
| aria2c, 16 conn | 1.96 s | 102 MiB/s |
| **rustloader** | **8.49 s** | **23.5 MiB/s** |

Raw per-run lines are reproducible with the scripts listed at the end.

## What the numbers say

1. **Segmentation works** — under per-connection caps rustloader is 2.4× faster than a single stream.
2. **But rustloader is bound by its own overhead, not the network.** Its time is the same with or without the cap (8.2 s vs 8.5 s), although 16 × 10 MB/s could deliver 200 MiB in about 1.3 s. aria2c, doing the same job, is 4.3× faster.
3. **CPU cost is about 9×** curl's or aria2c's for the same bytes, with sys time dominating (~4.5 s) — the signature of many small syscalls.

## Where the time goes (one instrumented run, 7.21 s total)

| Phase | Time | Evidence |
|---|---:|---|
| yt-dlp title probe before every download | **2.27 s** | `yt-dlp --dump-json` against the same URL, timed alone, two identical runs. `cli.rs` calls `extract_info` for every URL, including direct files, only to get a filename |
| Segment transfer | ≈ 1.5–2 s | first log line to last `Segment N downloaded` |
| Merge of 16 parts into the output | **1.91 s** | last segment to `Successfully merged` |
| Progress events during merge | **25,601 lines** printed | `merge_segments` sends a `MergeProgress` per 8 KiB chunk; the CLI prints one line for each, every one reading `0.0%` |

## Bottlenecks, ranked by measured cost

| ID | Bottleneck | Cost | Fix |
|---|---|---|---|
| PERF-1 | yt-dlp is spawned to name a **direct** file | 2.3 s per download, fixed | Skip extraction when the probe already says the URL is a direct file; the engine already derives names from `Content-Disposition` / URL |
| PERF-2 | Parts are written, then re-read and re-written by the merge | 1.9 s / 200 MiB, and 2× disk I/O and 2× peak disk use | Pre-allocate the output (`set_len`) and have each segment write at its offset (positional write); delete the merge step |
| PERF-3 | One progress event per 8 KiB in the merge, and per chunk in segments | ~25k channel sends and terminal writes per 200 MiB; sys-time heavy | Coalesce progress to a fixed rate (e.g. ≤ 10 Hz) at the source |

**Target after PERF-1..3** (to be proven, not claimed): Scenario A within 1.5× of curl, Scenario B within 1.5× of aria2c, CPU within 2× of aria2c.

## Not measured

- Real WAN conditions (latency, loss, TLS handshake cost). Loopback hides all of it.
- Files above 200 MiB — disk was at 98 % during the session.
- The GUI path (the CLI exercises the same engine but not the GUI's progress plumbing).
- The yt-dlp/HLS path's throughput (it is yt-dlp's downloader, not rustloader's).

## Reproduce

`bench/range_server.py` is the server and `bench/run_bench.sh <cap_MBps> <port> <reps>` is the driver.

- `cap_MBps` is `0` for Scenario A and `10` for Scenario B.
- The driver generates the 200 MiB payload on first run.
- It expects `target/release/rustloader`, or the path in `RL`, and needs `curl` and `aria2c` on `PATH`.
