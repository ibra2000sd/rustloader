# Watch while downloading: how it works and what was measured

Written 2026-12-04 against `feature/m2-torrent-engine`; the player window
(the first decision, sections 3.1 and 4) was added on 2026-12-05. The rules
the server must keep are I-19 in `docs/ai-os/invariants.md`; the flow is
section 7 of `ARCHITECTURE.md`. This file records the decisions, the engine
facts they rest on, and the measurements.

## 1. Decisions

**The system's player view, in a window of Rustloader's own.** macOS plays
video through AVFoundation, and its on-screen form is a native view
(`AVPlayerView`). Iced 0.12 draws its whole window itself and has no place
for a native child view; putting one inside the main window means either a
new GUI framework or drawing decoded frames ourselves, and M2 allows
neither a framework migration nor transcoding. A second window needs
neither: `gui::player::Player` opens an AppKit window whose whole content is
an `AVPlayerView` on the watch address, with the system's own controls
(play and pause, the timeline, volume), and the Iced app only opens it,
reads it twice a second and lets it go. Full screen is the window's own,
by its green button; the player view's button for it is left off
(section 3.1). It plays the containers
macOS reads (mp4, m4v, mov, m4a, mp3, aac, wav, aiff). For the rest (mkv,
webm, avi, ts, ogg, flac) Watch hands the address to IINA or VLC, if one is
installed; with neither, an mkv gets a sentence saying so. Nothing is
converted. A film the window can't start (the player item fails before
anything played) is handed to IINA or VLC if one is installed, and to
QuickTime Player if not; if the window itself can't be opened, the film
goes to QuickTime Player as before.

What the window is not: a pane of the main window, a playlist, or a player
with settings. One film plays at a time; Watch on another file replaces it.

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

### 3.1 The player window itself (2026-12-05)

`examples/watch_window.rs` runs the real app in a real window with a seed on
`127.0.0.1`, sends Watch as the message its button sends, and reads AVKit's
own account of playback from the player (`Player::state`) and what the app
tells the user about it. It photographs its own two windows (no Screen
Recording permission is needed for a process's own windows), sends the
player window to the Dock and back while the film plays, takes it to full
screen and back, jumps ahead of the download, closes the player window as
its red button does, opens it again and pauses the download under it. `tools/local-ci/check-player.sh` runs it
inside a throwaway app bundle that carries the packaged app's Info.plist and
tools and is signed as the app is, because macOS holds an app to rules a
program started from a terminal is not held to (below).

One run of that check, with the display on and nobody using the Mac: the
same MacBook Pro (Intel, macOS 13.7.8), a debug build, a 60-second 640×360
H.264 film with a silent AAC track, 6,835,850 bytes (about 114 kB/s), its
index at the front, 256 KiB pieces, a seed at 150 kB/s.

| Step | What was seen |
|---|---|
| Watch, as the download started | the first Watch came before the engine had the torrent and was answered "This torrent isn't downloading right now"; the check sent it again half a second later, as a second click would. The window opened 0.7 s after the first Watch and the first frame came 3.3 s after it |
| The player window sent to the Dock at second 3, back at second 5.5 | the film went on and the app kept the player |
| The window taken to full screen at second 7, back at second 9.5 | the film went on in full screen and the app kept the player; the photograph taken at second 12, after the way back, shows the film in its window |
| A jump at second 12 to second 36 (the download stood at about a third and had not reached it) | the player landed on second 40.0 and stood there; the app called that waiting, and the window's title read "Test Film.mp4 — waiting for the download" (photographed); then 3 s of film played, 22.6 s after the jump. The main window's photograph, taken as the player landed, shows the row at "Downloading", 34 %, and the status line `Playing "Test Film.mp4"` |
| The window closed by its close button | the app let go of the player 0.2 s later |
| Watch again | playing after 1.2 s |
| The download paused under the open player | the window closed 0.4 s later |
| Open files of the process | 28 before Watch, 42 while playing, 37 three seconds after the window was closed |
| Load, read once a second | 7–26 % of one core in 29 of 35 readings; 63 % and 54 % in the seconds the player opened and opened again, 103 % at the jump, 33–57 % in three of the four readings on the way to full screen and back; 66–101 MB resident (a debug build) |

The wait after the jump is the seed's rate: at 150 kB/s the pieces for that
second take that long to arrive. It is not a measurement of a public swarm.
In the six runs of the check that passed that day, the first frame came
3.0–3.8 s after Watch and the three seconds of film 20.9–22.6 s after the
jump. The last of them is the check and the player as they are in the
repository, behind a locked screen.

Full screen, as it was seen. In the run above the check pressed the
window's green button: the window went to full screen, the film went on,
and the app did not take the window for a closed one. The check now sends
the window `toggleFullScreen:` itself, and that form has run only behind a
locked screen (the Mac locks after ten minutes without use), where macOS
took the window nowhere: the check then prints "full screen: not checked"
and goes on, and it passed so. Behind a locked screen the film plays and
the player window's photographs come out blank (the main window's do
not). The player view has a
full-screen button of its own, which is left off. Tried once through the
view's own method on macOS 13.7.8, it moved the film to a separate window
of AVKit's (`AVDetachedFullscreenWindow`); the film went on there and
after the way back, but the display went to sleep during that run, so what
the player window showed afterwards was not seen.

The other case the check runs is a file that is not a film under a film's
name: the player item failed, and the app let go of the player and handed
the file on 1.0–1.2 s after the window opened (the six runs). The other
app is a stand-in that writes down the address it is given; the check now
asks that what it wrote is an address of the stream server.

Two runs earlier that day, in the same signed bundle and with a person
using the Mac, ended early. In one the player window was closed about nine
seconds after the jump, 6 ms after a mouse click in the app sent an action
(the process's log): someone closed it. In the other the main window went
away a tenth of a second after the player window opened; what closed it is
not recorded. Of the six runs that passed, two were made after five and
ten minutes without any input at the Mac (the idle time was read) and two
behind a locked screen; for the first two the idle time was not written
down.

Three things this check found, each of which a run outside a bundle, or a
shorter one, did not show:

- **macOS asked for the microphone.** AVKit starts the Mac's audio when it
  plays. In an unsigned bundle with an identifier macOS had not seen, on
  this Mac, macOS then put up its question about the microphone for that
  bundle (the permission daemon's log: `AUTHREQ_PROMPTING`, service
  `kTCCServiceMicrophone`, at 16:48:58), and the film did not start in the
  two minutes the check waited. The question stood for 18 minutes (the
  same log has the permission's entry made at 17:06:42; who answered it at
  the Mac is not recorded, and no film was waiting by then), and another
  bundle run in that time, one with the hardened runtime, stalled as well;
  a sample of that process showed it inside CoreAudio's start, opening the
  built-in audio driver (`AudioDriverPlugInOpen`, `IOServiceOpen`). The
  same program started from
  a terminal played: macOS judged it as the app the terminal belongs to,
  which had the permission. Signed ad hoc with the hardened runtime and
  without the audio-input entitlement, a bundle with a new identifier is
  refused the microphone without a question (the same log: "Policy
  disallows prompt") and the film plays: that is how
  `scripts/build-macos-app.sh` now signs the app. The film has never needed
  the microphone. Not seen on a Mac: Apple Silicon, and macOS 14 and later;
  the release workflow runs this check on its Apple Silicon runner.
- **A window out of sight was taken for a closed one.** The app read "is the
  window visible" to learn that the user had closed the player. A window in
  the Dock, and every window of a hidden app, is not visible either. The app
  now asks all three.
- **"Playing" while standing still.** After the jump, in one run, AVKit went
  on saying it was playing for 16 s at the second the film had stopped at.
  The app now compares the film's position with where it stood half a
  second before: a player that says it plays and has not moved is waiting
  for the download (`phase_seen`, with a test).

From macOS 14 on, the system refuses plain connections to an IP address
unless the app's Info.plist allows local networking
(`NSAllowsLocalNetworking`, read on Apple's page for the key on
2026-12-05); the app's Info.plist says so. That it is enough has not been
seen on this Mac, which runs macOS 13.

The check's run before the app was signed, the permission daemon's log, the
process sample, and the passing runs are kept with the release's evidence
on the maintainer's Mac (`dist/release-0.14.0-candidate/player/`, which is
not in the repository).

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
- The player decides whether it can play a file. A `.mkv` is not offered to
  Rustloader's window or to QuickTime Player; a film Rustloader's window
  cannot start is handed on to IINA or VLC if one is installed, and
  otherwise to QuickTime Player, which will say why.
- The player window is not part of the main window, plays one film at a
  time, and does not remember where a film was stopped. There is no setting
  for which player to use (F-TOR-008).
- The film stops when its window is closed. In the Dock, or with Rustloader
  hidden, it goes on (its sound too). It also stops when its download is
  paused, cancelled or fails, and when a finished torrent's files are
  deleted; a finished download whose row is cleared from the list keeps its
  film.
- While a film is in the player, the main window's status line is the
  player's: each change (playing, waiting, paused) replaces what stood
  there.
- Read in the code, not run: the address of a finished download stops
  answering when no player has had a connection to it for ten minutes
  (`IDLE_CLOSE`). Whether a film left paused in the player that long plays
  on was not tried; if it does not, Watch starts it again from the row or
  the file is opened from the library.
- Read in the code, not run: a player window closed in the half second
  before the app is hidden is noticed only when the app is shown again;
  until then its film goes on unseen (its sound too).
- The check that plays a film in a signed bundle was run on one Intel Mac
  (macOS 13.7.8) with nobody using it: a person who closes the check's
  windows fails it. Its full-screen step needs an unlocked screen and says
  so when it could not look.
- The player window reads the same address as any other player: the server's
  rules (I-19) are unchanged, and the address is no longer an argument of a
  command when Rustloader's own window plays it.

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
