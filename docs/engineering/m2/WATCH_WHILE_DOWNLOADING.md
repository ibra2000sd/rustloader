# Watch while downloading: how it works and what was measured

Written 2026-12-04 against `feature/m2-torrent-engine`. The rules the server
must keep are I-19 in `docs/ai-os/invariants.md`; the flow is section 7 of
`ARCHITECTURE.md`. This file records the decisions, the engine facts they
rest on, and the measurements.

## 1. Decisions

**The system's player, not a player in Rustloader's window.** macOS plays
video through AVFoundation, and its on-screen form is a native view
(`AVPlayerView` / `AVPlayerLayer`). Iced 0.12 draws its whole window itself
and has no place for a native child view; putting one in means either a new
GUI framework or drawing decoded frames ourselves, and M2 allows neither a
framework migration nor transcoding. So Watch hands the address to a player
that already exists: QuickTime Player, which is AVFoundation, for the
containers macOS reads (mp4, m4v, mov, m4a, mp3, aac, wav, aiff), and IINA
or VLC, if one is installed, for the rest (mkv, webm, avi, ts, ogg, flac).
With neither installed, an mkv gets a sentence saying so; nothing is
converted.

**An HTTP address on this Mac, not a file path.** A player given the
half-written file in the staging folder would read zeros where pieces are
missing and bytes that have not been verified. A server can hold a read back
until the piece is there and has passed its hash, and it tells the engine
where the player is.

**The engine's own reader.** librqbit 9.1.0 has a per-file stream
(`ManagedTorrent::stream`) that reads only pieces in the have-bitfield and
registers its read position with the piece picker. Rustloader wraps it
(`TorrentEngine::stream`, `FileReader`) and adds nothing to the picker.

## 2. Piece order, as read in the engine's source

Read in `librqbit-9.1.0` in the cargo registry on 2026-12-04
(`file_info.rs`, `chunk_tracker.rs`, `torrent_state/live/mod.rs`,
`torrent_state/streaming.rs`):

- Without a stream, pieces are taken file by file in the torrent's order,
  and within a file: the first piece, the last piece, then the rest from
  start to end. There is no rarest-first.
- With a stream open, pieces from each stream's read position (up to 32 MiB
  ahead) come before that order.
- A peer's request loop may take over a piece another peer has reserved
  (`acquire_next_piece`: "try steal (10x) → reserve → steal (3x)"). The
  conditions behind those two figures were not read further.
- The words "endgame", "deadline" and "rarest" do not occur in its source.

What this means for watching: a single film is already fetched roughly in
playing order, with the piece that usually holds an mp4's index fetched
second. The stream's own priority matters when the player jumps, and when
the film is not the first file of the torrent. Rarest-first would be better
for the swarm; this engine does not offer it and Rustloader does not claim
it.

## 3. What was measured

`examples/watch_bench.rs` seeds one file from a librqbit session on
`127.0.0.1` at a set upload rate, downloads it with Rustloader's
`TorrentEngine`, opens a watch session and runs a player on the address.
The player is `tools/measure_playback.swift`: AVPlayer without a window,
which reports the time to the first decoded video frame and how long
playback then waited for data.

Setup: MacBook Pro, Intel Core i7-7700HQ, macOS 13.7.8; debug build; a
60-second 1280×720 H.264 + AAC film of 16,118,521 bytes (2.15 Mbit/s, about
269 kB/s) made with ffmpeg 7.1.1, once with the index at the start
("fast-start") and once with it at the end; 256 KiB pieces. The player
starts with the download, at second 0. One run per row.

| Film | Seed rate | First frame | Waited after it | Played | Whole file after |
|---|---|---|---|---|---|
| The file on disk, no torrent (AVPlayer's own start-up) | – | 0.77 s | 0 s | – | – |
| fast-start | 1,000 kB/s (3.7× the film) | 1.06 s | 0.28 s | 23.6 s of 25 | 17.0 s |
| index at the end | 1,000 kB/s | 1.11 s | 0.29 s | 23.5 s of 25 | 17.0 s |
| fast-start, started at its second 45 | 1,000 kB/s | 6.47 s | 0 s | 5.8 s of 12 | 17.0 s |
| fast-start | 300 kB/s (1.1×) | 1.61 s | 0.53 s | 21.7 s of 25 | 54.0 s |
| index at the end | 300 kB/s | 2.27 s | 0.12 s | 21.7 s of 25 | 54.0 s |
| fast-start | 200 kB/s (0.74×) | 1.97 s | 19.5 s, one stall | 7.4 s of 30 | 93.0 s |

Reading it:

- With a swarm faster than the film, the first frame came about 0.3 s after
  the same player's start on a local file, and playback did not stall. The
  short wait after the first frame is the player filling its buffer.
- An index at the end cost 0.05 s at 1,000 kB/s and 0.7 s at 300 kB/s: one
  more piece before the player can start.
- A jump to second 45 played after 6.5 s. In file order the bytes for that
  second (three quarters into the file) would have arrived after about 12.7 s
  (three quarters of 17.0 s; computed, not measured). The download as a
  whole was not slowed: it finished at 17.0 s in every 1,000 kB/s run.
- With a swarm slower than the film, playback waits: 19.5 of 30 seconds. No
  setting changes that; the row keeps its Watch button and the film plays
  through once enough has arrived.
- In every run the player was reading while the torrent was unfinished, and
  it went on reading after the torrent finished and its file moved to the
  library (the 1,000 kB/s runs finish at 17 s of a 25 s play).

A check with the real players, same seed, a silent copy of the film, 12 s
each, the command the app itself runs (`/usr/bin/open -a <player>
<address>`): QuickTime Player read 13.1 MB from the address and VLC 3.0.24
(the mkv copy) 16.6 MB, each while the download stood at 12.0 of 15.1 MB.
Their windows were not captured: this session has no Screen Recording
permission, so "read the film's bytes in playing order" is what was seen,
not a picture.

What these numbers are not: a public swarm (many peers, pieces arriving out
of order, peers that stall), a long film, 4K, Apple Silicon, or a release
build. The seed's rate limiter starts with one second's allowance saved up;
the benchmark spends it before the download starts, so the first second is
no faster than the rest. An earlier run that did not do this showed first
frames at 0.70–0.76 s and is not reported.

## 4. Known limits

- At most four connections at once, for all watched files together. Each
  open read holds one of the engine's eight blocking-work permits (librqbit
  9.1.0 `FileStream`), and the engine needs the rest. A player uses one or
  two.
- The address, with its token, is an argument of `/usr/bin/open` for the
  moment that command runs, and the player may list it among its recent
  items. Another program of the same user could read it there and, while the
  session is open, read that one file. It could read the staging folder too.
- A torrent whose files are changed while one is being watched is started
  again by the engine: the player waits through the re-check, or gives up.
- The player decides whether it can play a file. A `.mkv` inside QuickTime
  Player is not offered; a broken file is the player's to report.
- No player in Rustloader's own window, and no setting for which player to
  use (F-TOR-008).

## 5. Repeating it

```
xcrun swiftc -O tools/measure_playback.swift -o /tmp/measure_playback
cargo build --example watch_bench
target/debug/examples/watch_bench <film> <bytes per second> \
    /bin/sh -c 'exec /tmp/measure_playback "$1" 25' sh
```

The benchmark runs the player with the address as its last argument, prints
the player's line, what the server sent, how much of the file was verified
when the player stopped and when the whole file was. A third argument to
`measure_playback` is the second to start at.
