# ADR 0005 — Segments write into one download file

**Status:** Accepted
**Date:** 2026-11-30

## Context
Segmented downloads wrote one `<out>.partN` file per segment, then copied them
all into `<out>.merging` and renamed it to `<out>`. The copy read and wrote
every byte a second time and needed a second full copy of free space (AUD-02
had to count it). Measured on a 200 MiB loopback download (macOS, release
build): 4.0-5.1 s, of which the merge was 0.9-2.1 s; curl took 1.5-2.4 s.

## Decision
The engine creates `<out>.merging` at the full size, and each segment writes at
its own offset with positional writes (`write_all_at`, `seek_write` on
Windows), off the async threads, in 256 KiB batches. Each segment's progress is
a counter, raised only after its bytes are written, and saved in the resume
sidecar once a second and when the download fails; a pause keeps the last
save. Each save reads the counters, then flushes the download file
(`sync_data`), then writes the sidecar, so after a power loss the sidecar
may be behind the file but never ahead of it. The sidecar's schema becomes 3. On success the file is renamed to `<out>`.

Resume trusts saved progress only if the sidecar describes the same download
(URL, size, segment plan, validators), has one entry per segment, and the file
still has the full length; each entry is clamped to its segment. Older layouts
(schema 2 sidecars, `.partN` files) start clean: one in-flight download
restarts after an upgrade.

## Consequences
- No merge: the same benchmark takes 2.5-3.8 s (median about 2.8 s) against
  4.0-5.1 s, system CPU halves, and peak disk use is one copy.
- A download paused or interrupted loses at most about a second of progress
  per segment (it is fetched again).
- The once-a-second flush runs alongside the segments, not in their way;
  its cost was measured (see `PERFORMANCE_BASELINES.md`).
- The finished file is not flushed before it is renamed into place, as before
  and as curl and aria2c do: a power loss in the seconds before the system
  writes it out can leave a damaged file under the real name. The flushes
  protect resume decisions, not that window.
- On filesystems without sparse files (FAT/exFAT) the full size is allocated
  up front. On Windows (not verified here, BLK-4) writing far into a new file
  may zero-fill the gap first.
- `merge_segments` is no longer used by the engine.
