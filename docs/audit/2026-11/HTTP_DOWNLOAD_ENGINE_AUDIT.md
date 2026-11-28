# HTTP download engine audit

Scope: `src/downloader/` (engine, segment, merger, progress, resume_guard) on the integrated tree. Every row below cites code that was opened or a test that was run in this session.

## How a direct download flows

1. **Probe** (`engine.rs` `probe`) — one `GET` with `Range: bytes=0-0`, bounded at 10 s. **Only a `206` counts as range support**; a `200` means the server ignored `Range`, and the size comes from `Content-Length`. The probe also captures `Content-Type`, `Content-Disposition` and the redirect-resolved URL.
2. **Route** — non-media `Content-Type` goes to yt-dlp (I-8). A file under 1 MiB or without range support goes to `download_simple`. Everything else is segmented.
3. **Segment** (`segment.rs`) — `calculate_segments` caps the count by size: 1 below 10 MiB, ≤ 4 below 50 MiB, ≤ 16 below 500 MiB, the configured value above. Each segment streams to `<out>.partN`, retries resume from bytes already written, and every wait is bounded by `STALL_ABORT_TIMEOUT` (I-1).
4. **Merge** — parts are concatenated into `<out>.merging` and published with `rename`; a content-derived name goes through `non_colliding_path`.

## Edge-case matrix

| # | Case | Behaviour | Status | Evidence |
|---|---|---|---|---|
| 1 | Server advertises `Accept-Ranges` but ignores `Range` | Probe needs `206`, so it is routed to the single-stream path | **Handled** | `probe` |
| 2 | `200` instead of `206` on a resume | Part truncated, segment restarted | **Handled** | #29, `test_resume_restarts_when_server_ignores_range` |
| 3 | `Content-Range` start differs from request | Rejected on resume | **Handled** | `content_range_start_ok` |
| 4 | Short but self-consistent `206` | Attempt fails, retry resumes | **Fixed this cycle** | #81, `test_short_range_response_is_not_reported_complete` |
| 5 | `ETag` changes during a download | Not detected | **OPEN — AUD-01** | no `ETag`/`If-Range`/`Last-Modified` anywhere in `src/downloader` |
| 6 | File changes between pause and resume (same size) | Resume trusts the old parts; output mixes old and new bytes **silently** | **OPEN — AUD-01** | `ResumeIdentity` = `{url_hash, file_size, segment_count}` only |
| 7 | Network drop mid-segment | Resume-append retry | **Handled** | #28, `test_download_segment_resumes_after_mid_stream_drop` |
| 8 | Disk full | Write error mid-transfer; no pre-check | **OPEN** (ISSUE-007) | no free-space query in `src/` |
| 9 | Crash or cancel during assembly | Merge writes to a temp; the real name never holds a partial file | **Fixed this cycle** | #82, `test_abort_during_merge_leaves_no_file_under_the_output_name` |
| 10 | Two downloads land on the same content-derived name | Second gets `name (1).ext` | **Fixed this cycle** | #83, three tests |
| 11 | Redirect to a different host | Followed (reqwest default: up to 10) | Accepted; no policy configured | no `redirect::Policy` in `src/` |
| 12 | Unicode file names | Cut on char boundaries; shared sanitizer | **Fixed this cycle** | #80, #96 |
| 13 | Symlinked destination | Not inspected | Not handled; low risk (user picks the folder) | no `symlink_metadata` in `src/` |
| 14 | Very slow server | Progressing transfers complete; idle ones abort within 30 s | **Handled** | #37 tests |
| 15 | Server limits parallel connections / returns `429` | Fixed `retry_delay`, no `Retry-After`, no per-host cap | **OPEN — AUD-03** | no `429`/`Retry-After` in `src/` |
| 16 | 100 % but verification fails | Per-segment length is checked; no content checksum | Partially handled | #81; no checksum support |
| — | `Content-Encoding` on ranged bodies | reqwest built without `gzip`/`brotli`, so bodies are never transparently decoded | **Safe by construction** | `Cargo.toml` features `["stream","rustls-tls"]` |

## Findings

**AUD-01 (P1) — resume cannot tell a changed file from the same file.** The sidecar identity is URL hash, size and segment count. A file replaced on the server with one of identical size — a re-encoded video, a rebuilt release asset — resumes onto the old parts and produces a corrupt output with no error. The standard fix: store the probe's `ETag` (and `Last-Modified`) in the sidecar, and send `If-Range` on every resumed segment, so a changed file returns `200` and the existing 206-guard restarts the segment. Regression test: a server that changes its body and `ETag` between two runs.

**AUD-03 (P2) — no back-off on `429` / `Retry-After`, no per-host connection cap.** A rate-limited host gets 16 segments retried on a fixed 2 s timer; with `max_concurrent = 5` that is up to 80 connections to one host. Some hosts throttle or ban on that. Fix: honour `Retry-After`, back off on `429`/`503`, and cap connections per host.

**Missing capabilities** (gaps against every competitor, not defects): bandwidth limiting, scheduling, checksum verification, resume for the single-stream and yt-dlp paths (ISSUE-001).

**Performance** — see `PERFORMANCE_BASELINE.md`; the merge step (PERF-2) is a design choice in this engine with a measured cost.

## Strengths worth keeping

- The probe's `206`-only definition of range support, plus the `206` requirement on resume, close the most common corruption source in segmented downloaders.
- Every network wait is bounded (I-1), stalls abort within 30 s, and retries resume rather than restart.
- Since this cycle, cancel and pause stop the transfer on both paths (#77 yt-dlp, #82 merge), and nothing ever appears under the real name until it is complete.
