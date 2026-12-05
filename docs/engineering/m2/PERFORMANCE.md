# M2: what was measured (2026-12-05)

One Mac for everything below unless a line says otherwise: MacBook Pro,
Intel Core i7-7700HQ (four cores), macOS 13.7.8, internal SSD. Each figure
is one or a few runs on a Mac that was doing nothing else; none is a claim
about another machine, and none compares Rustloader with another client.

## 1. The torrent engine, peers on loopback

`examples/torrent_bench.rs`, built with the release profile (`opt-level =
"z"`, LTO), run as `torrent_bench 512 2000`. Both ends of every transfer
are in the one process, so the processor time and the open files are the
two peers together. No rate limit, no network. Three runs, the first two
before the benchmark got its `folder` option; they differ by as much as the
table shows, so read each figure as "about".

| What | Result |
|---|---|
| A magnet link to its file list, from a peer on loopback | 0.002 s |
| A `.torrent` file to its file list | 0.001 s for one file, 0.011 to 0.016 s for 2,000 files |
| Download of one 512 MiB file (pieces of 1 MiB), from a plain librqbit seed | 15.8 s, 10.8 s and 8.0 s: 32, 47 and 64 MiB/s; 8.8 to 9.6 s of processor time |
| Upload of the same file to a second peer, Rustloader's engine at both ends | 14.0 s, 12.1 s and 15.3 s: 37, 42 and 33 MiB/s |
| Check (Recheck) of the finished 512 MiB | 1.0 s, 1.0 s and 3.0 s. The check reports once a second, so a time is right to the second; it used 0.8 to 1.0 s of processor time |
| From quitting to sharing again: a new session, and the 512 MiB hashed again | 2.0 s (same one-second steps) |
| Download of 2,000 files of 16 KiB | 1.5 s, 1.6 s and 2.7 s |
| Open files with a torrent of 2,000 files | 4,021 at most for the two peers: one per file of the torrent at each end, for as long as the torrent is in the session |
| Most memory the process held, both peers, whole run | 15 and 16 MiB in the second and third runs (`getrusage`; `/usr/bin/time -l` gave the same) |

The first run's log has a memory figure of 518 MiB: the benchmark then
built the 512 MiB file in memory before writing it. It now writes it a
megabyte at a time. Every size is one byte more than its round figure
(backlog B-TOR-009 says why).

Logs: `torrent-bench-release-1.log` to `torrent-bench-release-3.log`.

## 2. A disk that fills

Tried once (debug build): a 150 MiB file downloaded onto a new 60 MB APFS
volume (`torrent_bench 150 0 <folder on that volume>`). The download ended
2.0 s after it started with the engine's error, `error writing to file 0
("large.bin") … ENOSPC: No space left on device`. It did not wait, retry
without end, or panic. The file stayed where it was, at its full length,
with 1 MB of the volume left.

A torrent's size is not compared with the free space before it starts (a
direct download of a known size is: `ensure_free_space`). Backlog
B-TOR-010. Not tried: Resume of such a torrent after space was made, and a
full disk seen through the app's window rather than through the engine,
where the message is the app's wording around the engine's.

Log: `disk-full-1.log`.

## 3. Watching while downloading

`tools/local-ci/check-player.sh` on the app the release workflow built from
the pull request's head `71f0559` (dry run 47538635621): by the workflow
on its runner, and by hand on this Mac against that run's `.dmg`. A one-minute
640×360 film, downloaded at 150 kB/s from a seed on loopback.

| What | This Mac (Intel, macOS 13.7.8) | The workflow's Apple Silicon runner (macOS 26.7.2) |
|---|---|---|
| First frame after Watch | 3.40 s | 4.28 s |
| A jump to second 36, ahead of the download: three seconds of film played from there | 22.9 s after the jump | 22.3 s after the jump |
| The film in full screen (the check sends the window `toggleFullScreen:`) | went on playing | went on playing |
| Open again after closing | playing after 1.3 s | playing after 1.3 s |
| Open files of the process | 28 before Watch, 48 while playing, 43 three seconds after closing | 29, 42, 39 |

The wait after a jump is the download's: at 150 kB/s the pieces at the new
place take that long to arrive. Earlier runs, and what the figures do not
cover: `WATCH_WHILE_DOWNLOADING.md`, sections 3.1 and 4.

## 4. The packaged app at rest

`tools/bench/app_at_rest.py` on the same app, started three times under a
temporary HOME (nothing queued, nothing downloading).

| What | Result |
|---|---|
| From starting the program to its download service running | 1.62 s, 1.22 s, 1.03 s, in that order |
| Memory after 30 s at rest | 40 to 41 MiB |
| Processor use over five seconds at rest | 0.0 % of one core |
| `top`'s power figure over the same five seconds | 0.5 to 0.7 |
| Open files, as `lsof` lists them (mapped libraries included, unlike section 1's count) | 52 to 55 |
| From SIGTERM to the process's end | 0.02 s. The app ends at once on that signal; Quit from the menu was not timed |

Log: `app-at-rest-71f0559.log`.

## 5. On the public network

The tests that use the public network were run by hand earlier (the
download from a search result twice, the second of which is the run in
`PROTOCOL_MATRIX.md`'s last section; the hybrid torrent once) and once
more, all three together, on this document's code, before its last corrections to texts and to one test
(`real-net-final.log`). In that last run:

- All three search sources answered.
- One 6.5 MB file of libtorrent's public hybrid test torrent was downloaded
  and verified in 9.0 s, and its v2 hash was the one the torrent names.
- An 11.6 MB dataset of four files, found by a search, was downloaded from
  a public swarm and verified in 8.0 s (1.4 MB/s on average), then found
  intact by a check in the library.
- A magnet link's file list, for a 1.3 GB Linux image, came in 0.89 s.
- The dataset was shared for a minute and nobody connected: an upload to a
  public peer has still not been seen.

These times depend on the swarm of the day.

## 6. Not measured

- How long a frame of the main window takes to draw, and how quickly it
  answers a click.
- Power, beyond `top`'s figure for the app at rest.
- Throughput on a real network, and with more than two peers.
- A torrent of more than 2,000 files, or larger than 512 MiB.
- Anything on Apple Silicon except the player check above.

The logs named here are kept with the release's evidence, not in the
repository.
