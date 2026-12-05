# M2 architecture: torrents, as built

Read against the code on `feature/m2-torrent-engine`. This file describes
what exists; what is planned and not built is listed at the end and nowhere
else. The engine choice and its known faults are in
`TORRENT_ENGINE_DECISION.md`; the rules that must stay true are I-16 to
I-22 in `docs/ai-os/invariants.md`.

## 1. Modules and who owns what

```
src/torrent/
  input.rs     magnet links, .torrent files and addresses: read, bounded, refused
  preview.rs   TorrentPreview: the checked description of a torrent
  engine.rs    TorrentEngine: the one librqbit session, and one download per call
  library.rs   moving finished files out of staging into <library>/Torrents,
               and deleting them again when the user chooses to
  placed.rs    Placed: a finished torrent's files, opened for reading only
  mod.rs       TorrentSpec, TorrentPhase, TorrentProgress, TorrentError,
               SeedingRules
src/stream/
  mod.rs       StreamServer: sessions, the listener, one connection's work
  http.rs      reading a request head, Range, reply heads, media types
src/search/
  mod.rs       the query, the result, the provider interface, the sources
  coordinator.rs  SearchCoordinator: fetch, keep, pause, filter
  internet_archive.rs, academic_torrents.rs, linux_distributions.rs
src/backend/   InspectTorrent, StartTorrent, TorrentFiles, SelectTorrentFiles,
               WatchTorrentFile, Search, SeedTorrent, StopSeeding,
               RecheckTorrent, RemoveTorrentAndData, UpdateSeeding
  seeding.rs   Seeder: which finished torrents are being checked or shared
src/queue/     DownloadTask::for_torrent, select_torrent_files, set_seeding;
               the task FSM
src/gui/       the torrent card (New Download), the Queue row's files panel,
               its Watch action and its sharing line, the Search page,
               "Sharing finished torrents" in Settings
src/utils/opened.rs   what macOS asks the app to open, queued for the window
src/bridge/    takes a magnet link from the browser extension
```

- **`TorrentEngine`** owns the librqbit `Session`, made on first use, and the
  metadata it keeps for torrents a queue task still names
  (`<data folder>/torrents/`). Nothing else in Rustloader holds a librqbit
  type. The GUI and the queue see `TorrentPreview`, `TorrentSpec`,
  `TorrentProgress` and `TorrentError` only.
- **`QueueManager`** owns task state, as for every other download (I-4,
  I-18). There is no second state machine: a torrent task is `Queued`,
  `Downloading`, `Paused`, `Completed`, `Failed` or `Cancelled`, and what the
  engine is doing while it is `Downloading` travels in the progress report
  (`TorrentPhase`).
- **`BackendActor`** owns the commands. A description of a torrent
  (`InspectTorrent`) shares the link-check slot with `ExtractInfo`: a newer
  check aborts the older one. A start (`StartTorrent`) goes through the same
  ordered start path as `StartDownload`.
- **`StreamServer`** owns the watch sessions and their listener (I-19). It
  holds no librqbit type either: it reads through `TorrentEngine::stream`,
  and after a torrent finishes, from the library's file. The backend tells
  it when a task finishes (`finished`) or stops (`stopped`); it never
  changes a task.
- **`Seeder`** (`backend/seeding.rs`) owns the checks and shares of finished
  torrents that are running, one per task, and the rules from Settings
  (I-21). It changes no task's state: it writes whether a torrent is shared
  and what it has uploaded through `QueueManager::set_seeding`, and tells
  the window with `TorrentShare`.
- **`SearchCoordinator`** owns the answers it has kept and each source's
  pause (I-20). It holds no torrent and changes no task: its results are
  links, and a link becomes a download only through New Download.
- **The GUI** owns only what is on screen: which boxes are ticked on a card
  that has not started, and which panel is open. It never calls the engine
  (I-2).

## 2. From a link to files in the library

1. **Describe.** The field's text is a torrent source if it is a magnet link,
   a path ending `.torrent`, or an http(s)/file address whose path ends
   `.torrent` (`gui::app::torrent_source`). A file comes in by the picker,
   by dropping it on the window, or from Finder; a magnet link also from a
   click in a browser or from the extension (section 10). `InspectTorrent`
   reads a file (regular file,
   at most 64 MiB), fetches an address (http/https, 5 redirects, 30 s, the
   same size limit) or asks peers for a magnet's file list (120 s), then
   checks what it got (I-16) and answers with a `TorrentPreview`. Nothing is
   written to a download folder at this step.
2. **Choose.** The card lists the files with a box each, and a box per
   folder. A magnet's `so=` list (BEP 53) pre-ticks its files.
3. **Start.** `StartTorrent` builds a task with `DownloadTask::for_torrent`
   and adds it to the queue. A second task for the same info-hash is refused.
4. **Download.** The queue calls `TorrentEngine::download(spec, folder,
   progress)`. The folder is the task's staging folder,
   `<library>/Temp/<task id>/<name>` (I-13). The call returns when every
   selected piece has been hashed and matches.
5. **Finish.** `library::into_library` marks each finished file as downloaded
   (I-15), moves the selected files to `<library>/Torrents/<name>` (a
   single-file torrent: the file itself), never over something that is
   there (a taken name gets ` (2)`), and deletes the staging folder with the
   stubs of files that were not selected.

## 3. What each action does

| Action | Queue | Engine | On disk |
|---|---|---|---|
| Add (describe) | nothing | magnet: joins the swarm for the file list only, then leaves | the description, in the data folder |
| Start | `Queued` → `Downloading` | adds the torrent, hashes what is in staging, downloads | staging folder |
| Pause, Stop | → `Paused` | the download is dropped; the torrent leaves the session (I-17) | staging kept |
| Resume | `Paused` → `Queued` → `Downloading` | added again; everything in staging is hashed, then it continues | staging kept |
| Change files while it runs | `Downloading` → `Queued` → `Downloading` | as a resume, with the new selection | staging kept |
| Watch a file | nothing | a reader of that file; pieces after its position are fetched first | nothing |
| Cancel, Remove (unfinished) | → `Cancelled` / gone | dropped; the kept description is forgotten, unless another listed task is of the same torrent (a finished copy: its description and its sharing are left alone) | staging deleted |
| Finish | → `Completed` | the torrent leaves the session | files in `<library>/Torrents`, staging deleted |
| Recheck | stays `Completed` | added paused over the library's files, hashed, taken out | nothing: the files are only read |
| Seed (Continue seeding) | stays `Completed`; `TorrentSharing` on | added over the library's files, hashed, then live: matching pieces are uploaded | nothing: the files are only read |
| Stop seeding | stays `Completed`; `TorrentSharing` off, with the uploaded total | the torrent leaves the session | nothing |
| Remove (finished) | row gone | a check or share of it ends; the kept description is forgotten | the files stay |
| Delete files… (Remove task and data) | row gone | as Remove | after the question: the torrent's own files deleted for good, emptied folders with them |
| Clear Completed | finished rows gone, shared ones stay | nothing for a shared torrent | the files stay |
| Quit and reopen | a running task comes back `Paused`; a shared one comes back `Completed` and shared | the session ends with the process; a shared torrent is added and hashed again | staging kept; Resume hashes it |

Paused and Stopped are one state in Rustloader: in both, the torrent is out
of the session and uses no network. The engine's own pause is never used
(I-17; the two faults that ruled it out are in the decision record §3.4).

A removed or cancelled torrent uses no network: it is deleted from the
session before the cancel returns. A paused one is deleted from the session
by a task its dropped download starts, a moment later. Completed files are
deleted by one action only, "Delete files…", after its question is answered
(section 9).

A download that finished and sharing that finished are two things. The task
is `Completed` when every selected piece is verified and the files are in
the library, whether or not it is shared afterwards, and it stays
`Completed` when sharing starts, stops or fails.

## 4. Cancellation

One rule: dropping the future returned by `TorrentEngine::download` stops the
torrent. The queue aborts the task's join handle on Pause and Cancel, as it
does for every download, and waits (at most 5 s) for it to be gone. Each run
of a task has an epoch; a run that was dropped a moment ago cannot take a
newer run's torrent out of the session, and a start, a stop and a second
start at any interleaving leave one owner (test
`a_stop_at_any_moment_of_a_start_holds`).

A link check is cancelled the same way: a newer check aborts the task that
was resolving a magnet, and the swarm it joined is left.

## 5. What a row says

The queue's status, with the engine's phase while it is `Downloading`:

| Shown | When |
|---|---|
| Resolving metadata… | a magnet's file list is being asked for (the card, before a task exists) |
| Queued | waiting for a download slot |
| Verifying… | hashing what is on disk: at a start, a resume, a change of files |
| Waiting for peers | in the swarm, connected to nobody |
| Downloading | connected and not finished |
| Stalled | `Downloading` with peers and no new bytes for 30 s |
| Paused | stopped by the user, or the app was reopened |
| Completed | every selected piece verified and the files moved to the library |
| Seeding | `Completed`, and its files are being uploaded (or hashed before that) |
| Verifying… (on a `Completed` row) | a recheck is hashing its files |
| Failed | the engine's reason, as a sentence |

"Seeding" and the second "Verifying…" are not queue states: the task is
`Completed` and the row reads them from `TorrentShare` (section 9). There is
no separate "Stopped": a stopped torrent is `Paused` (section 3).

## 6. Limits and the test hook

- A `.torrent` file or fetched address: 64 MiB. A magnet link: 64 KiB. Files
  in one torrent: 4096. Trackers kept: 100. A file's path: 700 bytes, a name
  255.
- The file list draws at most 200 rows; the rest follow their folders' boxes
  and Select all.
- `RUSTLOADER_TORRENT_PEERS=addr:port[,addr:port…]` is for tests of the whole
  app. With it set the session has no DHT, no trackers and no local
  discovery, and every torrent starts with those peers. `tests/gui_headless.rs`
  seeds a torrent on loopback this way.
- `RUSTLOADER_WATCH_WITH=<program>` is for the same tests: Watch runs that
  program with the address as its one argument in place of a media player.
- `RUSTLOADER_SEARCH_ANSWERS=<folder>` is for the same tests: Search reads
  each source's answer from `<folder>/<host>` and sends no request.
- The watch server: four connections at once, an 8 KiB request head, 10 s
  for a request to arrive, 60 s for a piece, 120 s for the player to take
  what was sent.

## 7. Watching a file while it downloads

1. **Offer.** A torrent's Queue row asks for its files when it appears. While
   the task is `Downloading`, the row shows Watch if one of the files being
   downloaded is video or audio (the largest of them), and the files panel
   shows Watch beside each such file.
2. **Address.** `WatchTorrentFile { task_id, file }` is answered only for a
   `Downloading` torrent task and a file it downloads. `StreamServer::open`
   starts the listener if none is running and returns
   `http://127.0.0.1:<port>/<token>/<file name>`. The name is there for the
   player's title bar and its guess at the container; the server ignores it.
3. **Player.** What macOS reads itself (mp4, m4v, mov, m4a, mp3, aac, wav,
   aiff) plays in Rustloader's own player window (`gui::player::Player`): an
   AppKit window holding AVKit's `AVPlayerView`, opened on the address, with
   the system's controls. It is a second window, not a view inside the Iced
   one. While it is open the app reads the player twice a second
   (`Message::PlayerTick`): the window's title and the status line say when
   the film waits for the download; the player is let go when its window is
   closed, when the task's row is no longer `Downloading` or `Completed`
   (a row that is gone counts as stopped unless the download was seen
   finished: `film_can_be_read`), and when a finished torrent's files are
   deleted; one film plays at a time. Everything else, and a film the
   window could not open or start, goes to another app: the GUI runs
   `/usr/bin/open -a "QuickTime Player" <address>`, or `-a IINA` / `-a VLC`
   if one is in an Applications folder, for other containers and for a film
   Rustloader's player could not start (`player_command`). Nothing is
   converted: with neither installed, an mkv gets a sentence saying so. The launcher is
   bounded like every other (I-1).
4. **Bytes.** A request's `Range` is answered from `TorrentEngine::stream`.
   The engine's reader returns bytes of verified pieces only, waits for a
   piece that is not there, and moves the engine's attention to the pieces
   after the read position (32 MiB ahead, librqbit 9.1.0 `FileStream`). A
   player that seeks (an index at the end of an mp4, a jump in the film)
   opens a new connection at that offset and the engine follows it.
5. **Hand-over.** When the torrent finishes it leaves the session and its
   files move to the library. The monitor loop calls
   `StreamServer::finished(task, placed)`, and the session reads the
   library's file from then on. A request that arrives in between waits up
   to 5 s for one of the two to be there.
6. **End.** Pause, a failure, Cancel and Remove of an unfinished task close
   its sessions at once (`stopped`). A finished task's session closes ten
   minutes after its last read, and the port with the last session.

What it costs and what was measured: `WATCH_WHILE_DOWNLOADING.md`.

## 8. Search

Search is its own module, `src/search/`, and shares nothing with the torrent
engine but the magnet reader. It finds links; New Download checks them.

1. **Ask.** The Search page sends `Search { id, source, query }` for each
   ticked source when Search is pressed. The backend runs each in its own
   task, so one slow source does not hold the others.
2. **Fetch.** `SearchCoordinator` asks the source's provider which addresses
   to read, checks each against the source's hosts, and reads them through
   `utils::public_fetch`, or from the answers it has kept.
3. **Read.** The provider turns the bytes into results. The Internet Archive
   is asked the words; Academic Torrents' feed and the distributions' lists
   are searched on this Mac.
4. **Filter.** A result is kept only with links on its source's hosts, and
   its texts are made plain.
5. **Show.** `SearchAnswered { id, source, result }` fills that source's
   section; an answer to an older search is dropped.
6. **Add.** A result's link goes to New Download's field and is checked
   there like a pasted one. Search starts no download.

The sources, their terms as read and what was not confirmed: `SEARCH.md`.

## 9. After a torrent finishes

A finished torrent's row has a line under it saying whether it is shared,
with Seed, Recheck and "Delete files…". The rules are I-21.

1. **Recheck.** `RecheckTorrent` → `Seeder::recheck` → `TorrentEngine::check`.
   The torrent is added paused over the library's files through `Placed`,
   every piece is hashed, and the answer (`Checked`: how many of its files
   are as downloaded, and which are not) goes to the row. No peer is
   contacted and nothing is written. It is refused while the torrent is
   shared: a share's own start does the same check and the row shows what
   it found.
2. **Seed.** `SeedTorrent`, or a download finishing with "Share a torrent
   when its download finishes" on → `Seeder::share` → `TorrentEngine::seed`.
   The same add, live once hashed. The row shows peers, the uploaded
   amount, the ratio (uploaded over the size of the files downloaded) and
   any file that is no longer as downloaded and so is not shared.
3. **When sharing ends.** By Stop seeding; by the ratio from Settings being
   reached; by a file changing; by Remove or "Delete files…"; by a download
   of the same torrent starting. Each writes `TorrentSharing` off with the
   uploaded total, and the row says why when it was not the user.
4. **Limits.** One upload limit for all torrents together
   (`Session.ratelimits`, librqbit 9.1.0), set in Settings and applied at
   once. The ratio rule stops a share when its total crosses the ratio; a
   share started with the total already past it runs until stopped.
5. **Over a restart.** A `Completed` torrent whose last `TorrentSharing` line
   says on is shared again at the next start, counting on from the
   uploaded total in that line. The total is written when sharing ends and
   every 15 minutes while it runs, so a crash, or a quit (the window sends
   no orderly shutdown), loses at most that much of the count. A finished
   torrent that is not shared is gone from the queue at the next start, as
   every finished download is; Seed and Recheck are not offered from
   History.
6. **Delete files…** asks first. On the second press `RemoveTorrentAndData`
   → `Seeder::delete_files`: sharing stops, `library::delete_placed`
   deletes the files the task downloaded (not anything else in the
   folder), and the task is removed. The files are deleted, not moved to
   the Trash.

## 10. Links and files from outside the window

The rule is I-22: whatever arrives is put in New Download's field; the
user presses Download. A `.torrent` file is read at once (nothing is asked
of the network), and so is a link the paired extension sent. A magnet link
from macOS waits for the user's press: checking it joins its swarm, and any
page or app can hand one over.

1. **From macOS.** The bundle's `Info.plist` declares the `magnet` scheme
   (`CFBundleURLTypes`) and the `.torrent` type (`CFBundleDocumentTypes`,
   `org.bittorrent.torrent` imported, rank `Alternate`). AppKit delivers
   both to `application:openURLs:` (macOS 10.13 and later). winit 0.29's
   delegate does not implement it, so `utils::opened::listen` adds the
   method to the class `WinitApplicationDelegate` once the event loop
   exists and before it runs (`RustloaderApp::new`); a link the app was
   launched for arrives after that. Each address is queued as text and a
   subscription turns it into `Message::OpenedBySystem`.
2. **From the browser extension.** Right-click on a magnet link → the
   extension posts `{ "url": "magnet:…" }` to the bridge's
   `/api/v1/download`, with no cookies and no page address. The window
   routes any torrent address from the bridge to the field instead of the
   start-at-once path other links take.
3. **Which app opens a magnet link** is macOS's and the browser's choice.
   Rustloader declares that it can; it never sets itself as the default.
4. **The command line** does not download torrents: `rustloader magnet:…`
   says to use the window.

Checked with real Apple Events by `tools/local-ci/check-open-handler.sh`
(a throwaway bundle around the program, its own identifier, a fresh HOME):
a magnet link at launch, a `.torrent` file while running and at a second
launch that is shown to be a start, the file read into the app's data
folder, and another file refused. A packaged program gets its app's own
tools; any other needs yt-dlp on the Mac, without which the download
service does not start (backlog B-APP-001). CI's macOS smoke jobs run it on
every push, and the release workflow on the packaged app.

## 11. Security review (2026-12-05)

Two independent reviews read the torrent work before release: one for
correctness, one as an attacker (a hostile torrent, peer, tracker, web page,
search source, and a second local user). Neither ran code; every finding
below was then checked in the source, fixed with a test, or recorded as a
limit. Neither review found a way for a torrent to write, shorten or delete
anything outside its staging folder or `<library>/Torrents`, or for bytes
that were not verified to reach the player or a peer.

| Finding | What was done |
|---|---|
| A torrent with piece length 0 closed the app (a division by zero in librqbit; the release build aborts on a panic). Reachable from a `.torrent` file and from a peer answering a magnet link's check | Fixed in a patched copy of librqbit-core (`patches/librqbit-core/PATCHED.md`); test `a_torrent_whose_piece_length_cannot_be_right_is_refused` |
| A piece list that does not match the size was accepted (a few bytes could claim a large file in one-byte pieces) | `TorrentEngine::read` refuses it; same test |
| An HTTP tracker's reply was read whole, with no limit of size or time | 1 MiB and 30 s, in a patched copy of librqbit-tracker-comms; test `a_tracker_that_never_stops_answering_is_hung_up_on` |
| A magnet link whose id has the right number of base32 characters for the wrong number of bytes closed the app (a panic in librqbit's reader). Found by an automated review of the commit, after the two reviews | Fixed in the patched copy of librqbit-core; test `links_that_are_not_usable_magnets_are_refused` |
| A tracker could pass the announce on to this Mac or its network by a redirect, and a tracker's name could resolve there. First recorded as a limit of librqbit, then closed when the same automated review asked for it | Announces go to public addresses only, in the patched copy of librqbit-tracker-comms; test `a_tracker_cannot_send_an_announce_into_this_network` |
| A magnet link handed over by macOS was checked at once: its trackers were called and its swarm joined before the user did anything in Rustloader | It waits in the field for the user's press (I-22); the headless window test covers it |
| Tracker names under `.lan`, `.home.arpa` and `.internal` were accepted | Refused, as `.local` already was (`a_tracker_on_this_mac_or_its_own_network_is_not_one`) |
| Padding entries did not count toward the file limit | At most 8,192 entries in all (`the_file_count_is_bounded_and_an_empty_list_is_refused`) |
| A search request followed redirects to any public host | No redirect is followed (I-20); the three real sources answer without one (checked 2026-12-05) |
| Cancel or Remove of a second task of a finished torrent ended the first's sharing and deleted its file list | The second task takes only its own download and staging (`a_second_task_of_a_finished_torrent_takes_nothing_from_the_first_when_it_goes`) |
| A recheck that a download replaced reported "all files are as downloaded" for no files | It reports that the check did not run (`a_check_that_gave_way_is_not_an_all_clear`) |
| The kept file list was used without comparing its info-hash | Compared (`a_kept_file_list_of_another_torrent_is_not_used`) |
| The watch server opened a finished file by path after looking at it | The file opened must be the one looked at (same inode) |

Recorded as limits, not changed (I-16, I-19; backlog B-TOR-006): peers at
private addresses get a handshake; up to 128 peers × 32 MiB of metadata during a magnet
check; the staging-folder link check runs after the engine opens the files
and needs the same user's write access to matter; the watch address is
visible in `ps` for a moment and its four slots are counted before the
token; previews that were never started stay in the data folder until the
next launch; three `RUSTLOADER_*` test hooks are read by the release build
(whoever sets the app's environment already runs as the user). The
librqbit faults were reported upstream on 2026-12-05 (B-TOR-005).

### Before the release: a second pair of reviews (2026-12-05)

Two more independent reviews, one for correctness and one as an attacker,
read the same work and the patched crates after the findings above were
closed. Each test named beside a finding fails with its fix taken out
again (run on 2026-12-05).

| Finding | What was done |
|---|---|
| A peer could send a piece of a torrent's metadata that it was not asked for, and the app closed (an `unwrap()` in librqbit's metadata reader; the release build aborts on a panic). Any peer answering a magnet link's search could do it | Fixed in a patched copy of librqbit (`patches/librqbit/PATCHED.md`); test `metadata_a_peer_sends_out_of_turn_is_refused_without_a_panic` |
| Every address a peer named in peer exchange was added to the torrent's peers, without limit (8001 known peers after four messages of 2000 in the test, with the fix taken out) | Peer exchange adds peers while a torrent knows fewer than 4096, in the same patched copy (messages that arrive together can pass it by what they bring); test `a_peers_lists_of_other_peers_are_taken_up_to_a_limit` |
| A torrent of 64 TiB, or a little less in pieces that are not whole 16 KiB blocks, was accepted; the engine counts 16 KiB blocks in 32 bits, piece by piece, and panics on a block it then can't find | `TorrentEngine::read` counts the blocks the engine's way and refuses a torrent with more than 32 bits hold (`a_torrent_whose_piece_length_cannot_be_right_is_refused`). The first form of this check divided the bytes by 16 KiB; the cold check of that commit showed a torrent it let through, which is now a case of the test |
| Three kinds of IPv6 address that are not on the public internet were accepted as a tracker's address written as numbers (`::ffff:0:0:0/96`, `64:ff9b:1::/48`, `100::/64`) | Any other IPv6 address must be global unicast, the rule thumbnail and `.torrent` fetches already use (`a_tracker_on_this_mac_or_its_own_network_is_not_one`) |
| While a finished torrent of which only some files were downloaded was shared, a peer that asked for a piece beside a file that was left out was dropped: the engine reads zero bytes of the neighbouring file first, and a file that is not there could not be read | A read of nothing succeeds (`only_plain_files_of_the_right_length_are_read_and_nothing_is_written`) |

The second security review also compared the two older patched crates with
their `PATCHED.md` and found nothing else changed, and found the audit
exception sound (`TORRENT_ENGINE_DECISION.md` section 6.3). Recorded and not
changed: the limit on the number of a torrent's files is applied after the
engine has parsed the whole `.torrent` file (at most 64 MiB), so a file of
very many entries costs memory and time before it is refused; and five small
faults of the window and the queue (backlog B-TOR-008). Not reviewed: the
engine's DHT, local discovery and UDP tracker replies beyond where they may
reach, and what a peer costs that holds a connection without sending.

### The player window: one more review (2026-12-05)

The player window (`gui::player`, the app's part in `gui::app`, the check
in `examples/watch_window.rs` and its scripts) was written after the two
reviews above and read by one more independent reviewer.

| Finding | What was done |
|---|---|
| A film whose download had finished was closed when its row was cleared from the list: the app took a row that is gone for a download that stopped | The app remembers that the download was seen finished (`a_film_outlives_its_finished_row_and_no_other`) |
| Delete Files on a finished torrent left its film in the player, reading the files being deleted | The player is let go before the files are (`Message::DeleteTorrentFiles`); no test of its own |
| A film Rustloader's player could not start went to QuickTime Player, also when IINA or VLC was installed | It goes to IINA or VLC if one is installed, and to QuickTime Player if not (`watch_plays_the_largest_film_being_downloaded_in_a_player_that_reads_it`) |
| The system's words for a failed film are shown and logged, and could carry the film's address, which holds its key | The address is taken out of the words first (`follow_player`); no test of its own |
| The check took a jump for done wherever the player landed, and did not ask that the app say the film was waiting | The check fails unless the player lands no more than five seconds before the second asked for and the app called the film waiting after the jump; it also fails when the file went to another app and Rustloader's player never opened |
| Does full screen look like a closed window to the app? | Run, not read: the window's own full screen keeps the film and the player (`WATCH_WHILE_DOWNLOADING.md`, section 3.1). The player view's own full-screen button is left off |

Recorded and not changed, all three in section 4 of
`WATCH_WHILE_DOWNLOADING.md`: the player's lines replace whatever the
status line said; a finished download's address stops answering after ten
minutes without a connection, and a film left paused that long was not
tried; a player window closed in the half second before the app is hidden
is noticed only when the app is shown again.

## 12. Not built yet

Listed so that nothing above is read as more than it is.

- Seed and Recheck for a finished torrent after a restart, when it was not
  being shared (its row and file list are gone by then).
- A per-torrent upload limit or ratio, and a schedule.
- Torrents from the command line.
- A button in Settings that asks macOS to make Rustloader the app for magnet
  links.
- A player inside Rustloader's own window (Watch opens the system's), and a
  setting for which player to use.
- Web seeds (BEP 19), per-file priorities, BitTorrent v2 downloads.
