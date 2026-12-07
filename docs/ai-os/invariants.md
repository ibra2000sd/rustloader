# Invariants

Things that must stay true across changes. Breaking one is either a bug or a
deliberate decision that needs an ADR. Each is grounded in the current code.

## I-1 — Every external-process call is timeout-bounded and kills on timeout
No `Command::output()` / `child.wait()` may await a spawned binary without an
upper bound and a guaranteed kill. Current compliant sites:
- Extraction: all four yt-dlp calls go through `run_bounded(cmd,
  EXTRACTION_TIMEOUT=60s)` with `kill_on_drop(true)` (`extractor/ytdlp.rs`,
  PR #23).
- Download: `download_via_ytdlp` uses `timeout(1800s, child.wait())` +
  `child.kill()` (`downloader/engine.rs`). For the queue's downloads yt-dlp
  leads its own process group, and a timeout, Cancel, Remove or Pause kills
  the group, then waits at most 2 s for it to exit (`YtDlpChild`, I-13). That
  wait runs through `block_in_place`, so on the app's multi-thread runtime it
  doesn't keep a worker's other tasks waiting. The groups running now are also killed when the app
  ends (`stop_downloads_at_exit`: `atexit`, SIGTERM, SIGINT, SIGHUP). A queue
  download takes a place on a shared list before it starts yt-dlp, and the
  forked yt-dlp writes its own group there before it is executed, then looks
  whether the app is ending. The end sets that mark first and reads the list
  afterwards, so one of the two sees the other: no wait for a start, and no
  time limit on one (`GroupPlace`, B-DL-011). The end goes through the list
  until no group has a process left, one to two seconds at most: on macOS
  one kill of a group does not reach a process that is being forked just
  then. The signal handler and the forked yt-dlp call, apart from atomics,
  only what sigaction(2) lists as safe in a handler; the forked yt-dlp also
  makes an `std::io::Error` from an error number, which allocates nothing,
  and reads `errno` for it where `setpgid` failed. On macOS it first marks
  the descriptors from 3 to 10 239 close-on-exec (`fcntl`, which is on that
  list): std makes a pipe and marks it in a second call there, and a yt-dlp
  forked in between would hold the `spawn()` that the pipe belongs to until
  it ended, where it now holds it until it is executed (B-DL-014 for the
  processes that still can). In a test build it leaves one descriptor as it
  is: the one by which the tests tell what an end has left (`cargo test
  a_ytdlp_that_was_left_running`). A
  group stays on the list while the app is ending, and an end that has left
  nobody on the list does not go through it a second time: its ids may be
  other groups' later. In a process that is not the app (a forked copy has
  both handlers, and the shared list) the exit handler does nothing and the
  signal handler only ends that process: neither sets the mark or stops a
  group. Once an end has begun no
  queue download starts its yt-dlp, and none fails for a yt-dlp the end has
  stopped (I-6: it would come back as failed, not as paused). With every
  place taken a download is refused, not started where the end would not
  find it. A yt-dlp that tokio could not take as its child is stopped and
  waited for, 2 s at most. A crash or a forced
  quit of the app still leaves them (B-DL-012), and Cancel, Remove, Pause
  and the timeout kill the group once (B-DL-013). On the app itself this is
  checked by `tools/local-ci/check-quit.sh`.
- Probe: ranged GET wrapped in `timeout(10s, …)`.
- Opening a file, folder or page: the system's launcher (`/usr/bin/open` on
  macOS) runs under `run_launcher` in `gui/app.rs`, 5 minutes at most (it may
  be waiting for the user at macOS's first-open prompt, I-15), with
  `kill_on_drop(true)`.
Any new subprocess (e.g. an aria2 integration) inherits this rule. See
[`adr/0003-bound-all-external-process-calls.md`](adr/0003-bound-all-external-process-calls.md).

## I-2 — The GUI never drives the engine directly
All GUI→work flow is `BackendCommand` over the channel to `BackendActor`; all
work→GUI flow is `BackendEvent`. Don't call engine/queue methods from GUI code, and
don't block the GUI thread on async work.

## I-3 — The progress/command contract is stable
Any download backend must **emit** `DownloadProgress` (fields per
`progress.rs`) at ~1s cadence and **accept** pause/resume/cancel with the current
semantics. A backend that downgrades progress granularity or pause/resume fidelity
is a **regression**, not a neutral swap.

## I-4 — `QueueManager` is the single source of truth for task state
Task status lives in the queue FSM (`TaskStatus`), not scattered across GUI/engine.
Transitions go through `QueueManager` and are logged to the `EventLog`.

## I-5 — Locking hierarchy: queue (L2) before active_downloads (L1)
Acquire the queue lock before the `active_downloads` lock, never the reverse.
This ordering is the documented deadlock-avoidance contract (roadmap v0.4).

## I-6 — Event log is append-only and corruption-tolerant
`queue/events.rs` is JSONL append-only; `rehydrate()` must skip malformed lines
and continue. Previously-`Started` tasks rehydrate as `Paused` (no auto-blast on
restart). Don't introduce in-place rewrites of the log. A last line that a
crash cut short, even inside a character, is one malformed line: the log is
read as bytes, and opening it ends an unfinished last line before anything is
appended.

## I-7 — Cookie args come from one place
yt-dlp cookie flags are produced only by `CookieConfig` and applied identically to
every yt-dlp invocation (extraction and download). Don't hand-assemble
`--cookies*` flags at a call site. `default()` must keep emitting nothing.

## I-8 — Never write a non-media response as a media file
The Content-Type routing guard (PR #14) refuses to save an HTML/non-media response
as the output media file. Preserve this guard.

## I-9 — Third-party binaries are integrated at arms-length (external subprocess)
External tools (yt-dlp, ffmpeg, ffprobe, deno; aria2 if adopted) are invoked
as **separate processes** located via bundle/PATH detection — never linked or
statically incorporated into Rustloader's own binary.

The macOS app bundles those four under `Contents/Resources/bin`, as published
except that a tool's two per-architecture builds are joined into one file.
Two of the bundled builds are GPLv3+ (checked 2026-12-04): yt-dlp's
PyInstaller build, by its README's Licensing section, and the ffmpeg/ffprobe
build, configured `--enable-gpl --enable-version3`. This text used to say no
GPL binary is bundled; that was the intent of ADR 0002, not what every release
since the first `.dmg` has shipped. From v0.13.0 the redistribution is meant
to follow the licence's terms (DEC-28 in
`docs/engineering/next-generation/BLOCKERS_AND_DECISIONS.md`; no lawyer has
reviewed it): the bundle
carries `THIRD-PARTY-NOTICES.txt`, `GPL-3.0.txt`, deno's licence and the
licences of the Rust crates compiled into Rustloader
(`scripts/build-macos-app.sh`; `tools/local-ci/check-bundle.sh` fails without
them), and each release offers the source of the two GPL builds as files
beside the `.dmg` (`scripts/bundled-tools-source.py`, `RELEASING.md`). A
release whose `.dmg` is published without those two archives breaks this
invariant. A new bundled tool, or a changed pin of one, gets its entry in the
notices and, when it is GPL, its source archive. See
[`adr/0002-external-subprocess-no-gpl-bundling.md`](adr/0002-external-subprocess-no-gpl-bundling.md).

From 0.14.0 the build script signs the app ad hoc with the hardened runtime
once the tools are in place (DEC-34), without `--deep`: the tools are left
as they are. A step that changes the bundle after the signing breaks its
seal; the script verifies the seal before it makes the `.dmg`, and
`check-bundle.sh` verifies it on the app it is given.

## I-10 — CI is the gate, on macOS
A change is not "done" until `cargo test --all`, `cargo clippy --all-targets
--all-features -- -D warnings` and `cargo fmt --all -- --check` pass on
macOS, on both Apple Silicon and Intel runners, and `cargo audit` passes (one
job; it reads `Cargo.lock`, so its runner doesn't matter). Clippy runs
`-D warnings`. macOS is the only released platform after v0.12.0. The ubuntu
and Windows jobs keep running as a portability check of the shared Rust code:
they report but do not fail the workflow, and a change that breaks them says
so in its PR. `main` has no branch protection or ruleset (checked 2026-12-04),
so GitHub enforces none of this: the maintainer reads the checks before
merging.

## I-11 — No fabricated SHAs, CI results, or test output
Documented prior failure mode. Every claimed SHA/CI/test result is backed by a
real command. (Operating rule #2 in CLAUDE.md, repeated here because it is a
correctness invariant for this project, not just etiquette.)

## I-12 — Downloads never land in the data directory
The data directory (`utils::try_app_support_dir`) holds the SQLite database,
the journal/WAL files SQLite keeps beside it, the event log and the bridge's
cookie files. SQLite reads a sibling `-wal`/`-journal` back as part of the
database, so a downloaded file with such a name would rewrite it. The engine
refuses any output directory that is, or resolves into, the data directory
(`ensure_output_dir`, symlinks/`..`/case resolved); the GUI refuses it
earlier with the same check. There is no fallback data directory: if no
private per-user location can be established, the GUI does not start, and it
also refuses to open the database while a `rustloader.db-wal` exists, since
Rustloader never uses WAL mode.

One folder in it holds downloaded content by design: `components/yt-dlp/`, video-engine updates the user asked for (`utils::engine_update`). Every name there is fixed or a validated version, nothing a download or a user-chosen path names is written there, and an archive is unpacked only after its published SHA-256 matches, into a staging folder that is checked (no links, nothing outside it) and then renamed into place. It sits one folder below the database, so it cannot collide with SQLite's `-wal`/`-journal` siblings.

## I-13 — Nothing unfinished lands in the user's download folder
A download the backend queues is written in `<library>/Temp/<task id>/`,
where `<library>` is `<chosen folder>/Rustloader`, or the chosen folder itself
when it is named `Rustloader` (`utils::staged_output_path`). The actor applies
it when it creates the task, so the event log carries the staged path and a
restart resumes from the same files. yt-dlp gets an absolute `-o` into that
folder: it writes its `.part`, `.ytdl`, fragments and ffmpeg intermediates
beside its `-o`, and it ignores `--paths` when `-o` is absolute (its README,
checked 2026-12-02). `-P home:` is not used, because yt-dlp would then read a
`yt-dlp.conf` from that folder. The native engine's download file, `.part0`
and resume sidecar are keyed to the same path.

Only the organizer moves a finished file into the library's `Videos`/`Audio`
tree (`FileOrganizer::rooted_for`), never over an existing file. The task
folder's in-flight files are then deleted (`QueueManager::clear_task_temp_dir`).
They are also deleted on Cancel and Remove, but never on Pause or failure.
The cleanup deletes only names on the in-flight list (`is_in_flight_file`:
`.part`, `.ytdl`, `.part-FragN`, `.f<id>.<ext>`, `.temp.<ext>`, `.part<N>`,
`.merging`, `.rustloader-resume`). It never deletes the finished output
(`<stem>.<ext>`), leaves a task folder that is itself a symlink alone, and
unlinks rather than follows a symlink inside it. A queue download's yt-dlp
leads its own process group (`DownloadEngine::with_ytdlp_process_group`, set
by `QueueManager::new`). Cancel, Remove and Pause drop the download, which
`SIGKILL`s the whole group, so an ffmpeg yt-dlp started for a merge, fixup
or remux dies with it. All three wait for the dropped download, at most 5 s
(`QueueManager::wait_stopped`; the drop itself waits at most 2 s for the
group to exit): Cancel and Remove before they delete the files, Pause before
it returns, so a Resume doesn't meet a dying ffmpeg unless the group outlives
both waits. This is Unix only: Windows would need
a Job Object, and there an ffmpeg can still outlive Cancel and keep the
folder (BLK-4). The CLI's yt-dlp stays in the terminal's group, so Ctrl+C
still reaches it. A finished file that couldn't be organized stays in its task
folder and is logged as completed there; the next start moves it
(`QueueManager::organize_leftovers`: only the path recorded for a completed
task, and only out of that task's own folder, never a file picked by its
name). Tasks queued before this existed
(output directly in the chosen folder) keep their path until they finish. The
CLI writes into its own `-o` folder and is outside this rule.

## I-14 — One GUI process per data folder
The GUI takes an exclusive lock on `rustloader.lock` in the data directory
(`utils::lock_instance`, `File::try_lock`; opened with `O_NOFOLLOW`, never
through a symlink) before it opens the database, clears what a cut-short
engine update left, or starts the backend, and holds it until the process
ends. A second launch says Rustloader is already running
and exits. Three things rest on it: the event log has one writer (I-6), the
browser bridge binds a fixed list of ports, and an engine update never prunes
"the version this launch runs" (I-12's `components/`). CLI mode takes no
lock: it writes none of them. It does run an installed engine update, which
later installs in the app could prune during a long command-line run. A data folder that can't be locked at all (some
network volumes) starts anyway, with a warning. v0.12.0 and earlier take no
lock, so a newer build can't tell that one of them is running. For that
reason the startup sweep (`engine_update::sweep_leftovers`) removes only
update files whose own entry was last changed an hour or more ago: newer ones
may belong to an install running in such a process.

## I-15 — A finished queue download is marked as downloaded (macOS)
When the queue completes a file it sets `com.apple.quarantine` on it, where
the file ends up (`utils::platform::mark_downloaded`, the same form browsers
write: flags `0081`, time, `Rustloader`). "Open File" hands a server-named
file to the system; with the mark, macOS applies its first-open check
(Gatekeeper) to an app, script or disk image. Best effort: a volume that keeps no extended attributes
gets a warning in the log, not a failed download. The CLI does not set it.
A torrent's files are each marked before they are moved to the library
(`torrent::library::into_library`).

## I-16 — A torrent's metadata is checked before anything is written, and the session gets only what was checked
A `.torrent` file and the metadata a peer sends for a magnet link go through
one function (`TorrentEngine::read`). It refuses a file over 64 MiB, more than
4,096 files (or 8,192 entries counting padding), a list of pieces that is not
one hash for each piece the size needs, and any file name that is empty, `.` or `..`, longer than 255
bytes, holds a separator, a control character or a text-reordering character,
or is the same as another ignoring letter case (`torrent::preview`). A torrent
with one refused name is refused whole: the engine writes names as they are.
After the add, every listed file must be a plain file with its own inode in
the task's folder (`distinct_files`), which catches two spellings of one name.
The session is never given the user's bytes or link: it gets the torrent
written again with the info dictionary byte for byte and only the trackers
Rustloader kept (http, https and udp; at most 100; no address written as
loopback, private, link-local or reserved, and no name of the user's own
network: one without a dot, or under `.local`, `.localhost`, `.lan`,
`.home.arpa` or `.internal`; `torrent::input::is_tracker`), and
a magnet link rebuilt from the hash and those trackers. `so=` in a magnet link
is read by Rustloader into a list no longer than the file limit, never by the
engine.

Six checks are in librqbit itself, in copies Rustloader patches
(`[patch.crates-io]`, each with a `PATCHED.md`), because a magnet link's id,
a peer's messages and a tracker's reply are read there before Rustloader
sees them, and the release build aborts on a panic:
- `patches/librqbit-core`: a piece length of 0, or more pieces than `u32`
  counts, is an error. It was a division by zero: one torrent, or one peer
  answering a magnet link's check, closed the app.
- `patches/librqbit-core`: a magnet link's id that decodes from base32 to
  the wrong number of bytes is an error. It was a panic: one link closed
  the app.
- `patches/librqbit-tracker-comms`: an HTTP tracker's reply is read up to
  1 MiB and for 30 seconds. It was read whole, with no limit.
- `patches/librqbit-tracker-comms`: an announce goes to public addresses
  only. A tracker's name is called at its public addresses, over HTTP and
  UDP, and a redirect is followed only to a public address; `is_tracker`
  above judges an address written as numbers. HTTP announces use no proxy
  and not the session's bind device, so `SessionOptions` sets neither.
- `patches/librqbit`: a piece of metadata a peer sends without being asked
  is an error. It was a panic: one peer answering a magnet link's search
  closed the app.
- `patches/librqbit`: the peers a peer names (peer exchange) are added
  while a torrent knows fewer than 4096 (read once for each message, so
  messages that arrive together can pass it by what they bring). They were
  added without limit.
A librqbit upgrade keeps the six, from upstream or from the patches
(`a_torrent_whose_piece_length_cannot_be_right_is_refused`,
`links_that_are_not_usable_magnets_are_refused`,
`a_tracker_that_never_stops_answering_is_hung_up_on`,
`a_tracker_cannot_send_an_announce_into_this_network`,
`metadata_a_peer_sends_out_of_turn_is_refused_without_a_panic`,
`a_peers_lists_of_other_peers_are_taken_up_to_a_limit`).

Known limits (the security review of 2026-12-05,
`docs/engineering/m2/ARCHITECTURE.md` section 11):
- A peer address that a tracker, the DHT or another peer gives is connected
  to wherever it is, this Mac and its network included: a BitTorrent
  handshake and nothing else.
- While a magnet link is checked, each of up to 128 peers may send up to
  32 MiB of metadata before it is hashed (librqbit).
- `distinct_files` runs after the engine has opened the files, and judges
  each file, not the folders above it. Someone who can already write in the
  task's folder under `Temp` (the same user) could point a subfolder
  elsewhere; a torrent cannot, since the engine creates no link.

## I-17 — A stopped torrent is out of the session, and the engine's pause is never used
librqbit 9.1.0's pause can strand a piece or be lost
(`docs/engineering/m2/TORRENT_ENGINE_DECISION.md`, section 3.4). Dropping
`TorrentEngine::download` (Pause, Cancel, Remove, Quit, a change of selection)
takes the torrent out of the session with its files closed; the data and the
kept file list stay. The next call adds it again over its data, and every
piece is hashed before the rest is downloaded. The add runs in a task that is
never dropped half-way, behind a stop flag read under the same lock as the
stop, so a stop at any moment either finds the torrent in the session or
keeps it from being added. A torrent that finished is taken out before its
task completes: nothing is uploaded unless the user asked for it (I-21).
The pause that is never used is the pause of a live torrent; a recheck of a
finished torrent is added paused and never goes live (I-21). librqbit is
named only inside `src/torrent/`.

## I-18 — A torrent download is a queue task like any other
There is one task state machine (I-4). A torrent task is a `DownloadTask`
with `torrent: Some(TorrentSpec)`; the spec (info-hash, magnet link, selected
files) is in the task's `TaskAdded` line, a later choice of files is a
`TorrentSelection` line, and whether a finished torrent is shared, with what
it has uploaded, is a `TorrentSharing` line (all additive, I-6). It is written
in its own
`<library>/Temp/<task id>/<name>/` (I-13) and its selected files are moved to
`<library>/Torrents` when all of them are verified, never over anything
there; the stubs of the files left out are deleted with the task folder.
`add_task` refuses a torrent that an unfinished task already holds. Cancel and
Remove delete the data of an **unfinished** torrent only
(`DownloadTask::unfinished_torrent`), and only the task's own folder
under `Temp`, never through a symlink; the files of a finished torrent are
the user's and no queue action deletes them (the one deletion there is, is
I-21's). When a torrent's row goes, its kept file list goes too, unless
another listed task names the same torrent: Cancel or Remove of a second,
unfinished task of a finished torrent stops only that task's download and
leaves the finished copy's file list and its sharing. A finished torrent that could
not be moved stays, complete, in its task folder (a later start does not move
it: no log line holds its list of selected files).

## I-19 — The watch server gives one file's verified bytes to this Mac, and nothing else to anyone
Watch while downloading is an HTTP server (`src/stream/`) a media player
reads from. It is the only thing in Rustloader that serves file contents, so
its rules are narrow and each has a test
(`a_player_reads_its_file_while_the_torrent_downloads_and_nobody_else_reads_anything`,
`a_finished_download_goes_on_playing_from_the_library_and_only_its_own_file`):
- **Where.** It binds `127.0.0.1` on a port the system picks, only while a
  session is open, and answers only a request whose `Host` is this Mac's own
  name with that port (a page that points its own name here is refused).
- **Who.** Every address carries a session token: 128 random bits, compared
  in constant time, made for one file of one task. No token, no answer.
- **What.** A request names no path. The file is the session's: one of the
  files the task was told to download (`TorrentError::NotSelected`
  otherwise), by its place in the checked preview (I-16). Whatever follows
  the token in the address is ignored.
- **Which bytes.** While the torrent runs, bytes come from
  `TorrentEngine::stream`, which hands over verified pieces only and waits
  for the rest. After it finishes they come from the library's file, and only
  if that is a plain file of the length the torrent gave (not a link, and
  the file opened is the one that was looked at).
- **To a player, not a page.** `GET` and `HEAD` only. A request with an
  `Origin`, or a `Sec-Fetch-Site` other than `none`/`same-origin`, is
  refused, and no reply carries a CORS header.
- **Bounded.** Four connections, an 8 KiB request head, a time limit on every
  read and write.
- **Closed after use.** A session ends when its download is paused, fails, is
  cancelled or is removed; a finished one ends ten minutes after the last
  read. The port closes with the last session.
A change that adds a second route, a path parameter, a wildcard bind or a
CORS header breaks this invariant.

Known limits, both on this Mac only: the address with its token is an
argument of `/usr/bin/open` for a moment, where another account's `ps` can
read it; and the four connections are counted before the token is read, so a
local process can keep a player waiting.

## I-20 — Search asks only its sources' own hosts, shows their words as plain text, and starts nothing
Search (`src/search/`) is the one place Rustloader goes to the network for
something the user did not paste. Its rules, each with a test:
- **Whom.** The sources are a fixed list in the code (`search::PROVIDERS`),
  each with its hosts. `SearchCoordinator` refuses a request that is not
  https on one of the source's hosts, and fetches through
  `utils::public_fetch` (public addresses only, no redirect followed, no
  cookies, no proxy, the `rustloader/<version>` User-Agent, a time and a
  size limit)
  (`a_result_is_shown_only_with_links_on_its_sources_own_hosts`,
  `every_list_is_asked_on_its_projects_own_host`).
- **When.** Only when the user presses Search or More results; typing asks
  nothing. The words go only to a source whose `sends_words` says so, and the
  page says which (`the_feed_is_searched_here_and_gives_each_entry_its_torrent`).
- **How often.** An answer is kept for the time its provider names and not
  asked for again; a source's `429` or `Retry-After` stops requests to it
  until the pause ends (`a_search_reads_the_source_once_and_keeps_the_answer`,
  `a_source_that_asks_for_a_pause_is_left_alone`).
- **What is shown.** A result is dropped unless its page and its `.torrent`
  address are https on the source's hosts, or its magnet link is one
  `torrent::parse_magnet` accepts. Every text from a source goes through
  `search::tidy`: no markup, no control or direction-changing characters,
  bounded length (`text_from_a_source_is_made_plain`).
- **Nothing starts.** "Add" hands the link to New Download's check, the same
  path as a pasted link (I-16 for what the torrent holds); the user presses
  Download. Search never sends `StartTorrent`
  (`a_results_link_is_one_new_download_reads_as_a_torrent`, and the Search
  scenario of `tests/gui_headless.rs`).
- **What is claimed.** A licence shown is the one the source records; the
  page says so and Rustloader adds no claim of its own.
A new source needs its terms read and recorded in
`docs/engineering/m2/SEARCH.md` in the same change. A source that needs a
key, a login or a scrape of pages meant for people breaks this invariant.

## I-21 — A finished torrent's files are only read; they are shared when asked, and deleted by one confirmed choice
What Rustloader does with a torrent after it is `Completed` (Recheck, Seed,
Delete files), each with a test:
- **Read, never written.** A recheck and a share give the engine
  `torrent::placed::Placed` in place of its own file storage. It opens what
  the library holds (a plain file of the torrent's length, not a link, the
  same inode it looked at), refuses every write, and creates, resizes and
  removes nothing. The torrent is added wanting no file, so nothing is asked
  of a peer (`a_finished_torrent_is_checked_where_it_lies_and_nothing_is_written`).
- **Checked before it is shared.** Every piece is hashed when a share starts,
  and only pieces that match are uploaded. A file that is missing, another
  length or another content is not shared, and the row names it. A file whose
  length or modification time changes while it is shared is not read again
  and the share ends (`TorrentError::Changed`)
  (`a_finished_torrent_is_shared_from_the_library_until_it_is_stopped_or_changes`,
  `a_file_that_changed_after_it_was_opened_is_not_read_again`). A recheck is
  added paused: it hashes and never goes live.
- **Only when asked.** Nothing is uploaded after a download finishes unless
  the user pressed Seed on the row or turned on "Share a torrent when its
  download finishes" (off by default, `SeedingRules`). The choice and the
  uploaded total are task state in the event log (`TorrentSharing`); a
  torrent shared when the app closed is shared again at the next start, and
  no other finished torrent keeps its row or its file list over a restart
  (`a_finished_torrent_is_shared_by_the_rules_and_again_after_a_restart`,
  `a_shared_torrent_keeps_its_row_and_file_list_over_a_restart_and_no_other_does`).
  Stop seeding, Remove and Delete files take it out of the session.
- **One owner.** A download owns its torrent: a check or a share is refused
  while one runs, and a download that starts takes their place. The newer
  of two checks or shares of one torrent replaces the older.
- **No new state.** The task stays `Completed` (I-4, I-18). "Seeding" and
  "Verifying…" on its row come from `BackendEvent::TorrentShare`, not from
  the queue.
- **Deleting is one confirmed choice.** "Delete files…" asks, naming how many
  files and that they can't be brought back; the second press deletes. It is
  the only place Rustloader deletes a finished download, and it is permanent
  (nothing goes to the Trash). `library::delete_placed` deletes the files the
  torrent's own list names and the task downloaded, and nothing else: only
  directly under a folder named `Torrents`, only plain files, by paths with
  no `..` (every name is checked before the first file goes) and no link in
  them (each file, and the folders above it, are looked at just before it is
  deleted). The kept file list is used only if it is this torrent's
  (`a_kept_file_list_of_another_torrent_is_not_used`). A folder goes only when that leaves it empty
  (`deleting_a_torrent_takes_its_own_files_and_nothing_else`,
  `deleting_a_torrent_follows_no_link_and_leaves_no_other_folder`). Without
  the kept file list nothing is deleted and the row says to use Finder.

## I-22 — A torrent that comes from outside the window is shown, never started
A magnet link or `.torrent` file can reach Rustloader without being typed:
macOS hands one over when a link is clicked in a browser or a file is opened
from Finder (`utils::opened`, `Message::OpenedBySystem`), the browser
extension posts one to the bridge, a search result is added (I-20), a copied
link is offered. Every one of these ends in New Download's field
(`RustloaderApp::put_in_field`); the download starts only when the user
presses Download on the card that lists the files. None of them sends
`StartTorrent`.
- What is checked without a press of the user's in Rustloader is only what
  asks nothing of the network, or what the user asked for elsewhere: a
  `.torrent` file is read (I-16); a link from the paired extension, and a
  search result the user added, are checked (`check_in_field`).
- A magnet link macOS hands over waits in the field, with a sentence that
  says so. Checking a magnet link joins its swarm: its trackers and peers
  are asked, and learn this Mac's address. Any page or app can hand a link
  over, so that check is the user's press.
- `utils::opened` holds text only. It reads, checks and starts nothing; an
  address over 64 KiB or past the 32nd of one request is dropped. The window
  takes a magnet link or a `file:` address ending `.torrent` from it and
  refuses anything else with a sentence, also an http(s) address.
- The bridge takes a magnet link only if `torrent::parse_magnet` reads it,
  and writes no cookie file for one; the window deletes a cookie file that
  came with any torrent address. The extension sends a magnet link alone:
  no cookies, no page address.
- The bundle declares the `magnet` scheme and the `.torrent` type as an
  alternate viewer. Rustloader never makes itself the default app for
  either: that is the user's choice in the browser or Finder.
Tests: the handed-over scenarios of `tests/gui_headless.rs`,
`a_magnet_link_is_taken_without_cookies_and_a_bad_one_is_refused`,
`addresses_arrive_in_order_and_an_overlong_one_is_dropped`,
`extension/chrome/target.test.js`, and `tools/local-ci/check-open-handler.sh`
(real Apple Events to a throwaway bundle; it needs a desktop, so it runs in
CI's macOS smoke jobs and in the bundle check, not in `cargo test`). The method is added to winit
0.29's delegate class by name: a winit upgrade must run that script.

---

### Formerly-tracked gap, now closed
- **Cross-session resume correctness** (F-DL-002/#28 → B-DL-001/#29 →
  F-DL-003/#30, then PERF-2 / ADR 0005): a segment resumes only after the
  bytes it has written. Every ranged reply, first request or resume, is
  checked before a byte of it is written (`range_reply`): a `206` must say
  which bytes it carries (`Content-Range`), start where it was asked to, not
  run past the segment's end, and, when it gives the file's length, give the
  probed one. A
  `Content-Range` that is missing or can't be read is refused; another length
  means the remote file changed. A `200` is used only as the whole file: at
  byte 0 of a segment that is the whole file, with a `Content-Length` equal
  to the probed size. When the probe gave a validator, a
  `206` carrying a different one stops the download (`RemoteChanged`), as a
  `200` to `If-Range` does. The validator is a strong `ETag` (a quoted
  string), otherwise the `Last-Modified` date unless it is within a second
  of the reply's own `Date` (RFC 9110 sections 13.1.5 and 8.8.2.2): such a
  date is made per reply and names no version. (A date well ahead of `Date`
  is a clock that disagrees, and is used.) A refused reply is retried and keeps the bytes
  already written. The retry ceiling (300 s) counts only time without real
  progress (`failing_for` starts over after 1 MiB written), and a local
  file error that retrying can't fix (a full disk or quota, no permission, a
  read-only volume, a missing file) is not retried. All
  segments write into one `<output>.merging` file, and the `resume_guard`
  sidecar (`{schema 3, url_hash, file_size, segment_count, validators,
  written[]}`) records each segment's progress. That progress is trusted only
  if the sidecar describes this exact download, has one entry per segment,
  and the file still has the full length; an entry past its segment's size
  discards the record. A segment's `written` count is raised only after its bytes are
  written, a save flushes the file before writing the sidecar, and no segment
  writes past its own end. Anything else (including
  the older one-`.partN`-per-segment layout) starts clean. A regression here is
  a bug against these checks, not a missing feature.
