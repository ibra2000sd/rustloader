# Changelog

All notable changes to Rustloader will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Planned
- Browser integration next phases: per-task download-stage cookies,
  Firefox/Edge packaging and store submission (see
  `docs/browser-integration-design.md`)

---

## [0.14.0] - 2026-12-05

The first release with torrents. What torrent support does not do is in
`KNOWN_ISSUES.md` (ISSUE-020 to ISSUE-022).

### Added
- **Torrents.** Paste a magnet link, or open a `.torrent` file (the
  "Open a .torrent file…" button, a file dropped on the window, or a web
  address ending in `.torrent`). Rustloader shows what the torrent holds
  before any of it is downloaded: its name, size, files, trackers, whether
  it is private, and its info-hash. Tick the files or folders you want. The
  download runs in the Queue with Pause, Resume and Cancel, shows its peers
  and each file's progress, and its file choice can be changed while it
  runs. Every piece is verified before a file counts as downloaded, and
  again after a pause or a restart. Finished files are saved in the
  `Torrents` folder of your library. BitTorrent v1; a hybrid torrent (v1
  and v2 in one) is downloaded by its v1 part, and a v2-only torrent is
  refused with a message that says so.
- While a torrent downloads, Rustloader uploads the pieces it already has to
  other peers, as the protocol expects. A finished torrent stops unless you
  choose to share it.
- **Sharing a finished torrent.** A finished torrent's row in the Queue has
  Seed and Stop seeding. Rustloader checks every piece of the files first
  and uploads only what matches; it reads the files in your library and
  never writes to them. If a file changes while it is shared, sharing stops
  and the row says so. Settings → Downloads → "Sharing finished torrents"
  can share every torrent as it finishes (off by default), stop sharing
  after half, one, two or three times the size of the files you chose has
  been uploaded, and limit the upload speed of all torrents together. A
  torrent you were sharing is shared again the next time Rustloader opens.
  While you share, other peers can see this Mac's network address.
- **Recheck.** A finished torrent's row can check its files against the
  torrent again and says which, if any, are no longer as downloaded. Nothing
  is changed or downloaded by a check.
- **Delete files…** on a finished torrent's row removes the torrent from the
  list and deletes the files it downloaded, after asking. They are deleted
  for good, not moved to the Trash. Only the files the torrent itself
  downloaded are deleted: anything else you put in its folder stays, and so
  does the folder (a folder left empty, or holding only Finder's
  `.DS_Store`, is removed). Remove, as before, leaves the files where they
  are.
- **Watch while it downloads.** A torrent's row in the Queue shows Watch
  when one of the files it is downloading is video or audio; the files panel
  shows it beside each such file. A film of a kind macOS reads (mp4, mov,
  m4a, mp3 and the others) plays in a player window of Rustloader's own,
  with the system's controls (play and pause, the timeline, volume) and
  full screen by the window's green button. The window's title and
  Rustloader's status line say when the film is waiting for the download.
  Closing the window stops the film, and the window closes by itself when
  the download is paused, cancelled or fails, when it is removed before it
  has finished, and when a finished torrent's files are deleted. Other
  containers such as mkv open in IINA or VLC if one of them is installed.
  A film that Rustloader's player can't start is handed to IINA or VLC if
  one is installed, and to QuickTime Player if not. Nothing is converted.
  The player is given only pieces that have been verified, and Rustloader
  fetches from where the player is reading first; if the swarm is slower
  than the film, playback waits. The film is served from this Mac to
  this Mac only, at an address that holds a random key made for that file,
  and the address stops working when the download is paused, cancelled or
  removed.
- **Search.** A new Search page looks for torrents in three sources that
  publish what they hold: the Internet Archive, Academic Torrents (research
  datasets, papers, courses) and the release lists of Arch Linux, Debian,
  Fedora and Ubuntu. Each result shows its size, date, publisher and the
  licence its source records. "Add" opens the result on New Download and
  checks it at once: its file list is fetched (for a result that is a magnet
  link, from the torrent's trackers and peers), and nothing is downloaded
  until you press Download. "Page" opens it at the source. Internet Archive
  results are limited to items that declare a
  Creative Commons licence or the public domain unless you untick that.
  Only the Internet Archive is sent the words you type; the other two lists
  are fetched and searched on your Mac. Nothing is looked up until you press
  Search.
- With "Copied links" on, a copied magnet link is offered the same way as a
  web link.
- **Magnet links and `.torrent` files open in Rustloader.** Click a magnet
  link in a browser and choose Rustloader, or open a `.torrent` file from
  Finder (Open With → Rustloader, or drop it on the app's icon). Rustloader
  shows the torrent on New Download: its files are listed and nothing is
  downloaded until you press Download. A magnet link that arrives this way
  is put in the link field and looked up when you press Download, not
  before: looking it up contacts the link's trackers and peers. Rustloader
  does not make itself the default app for either; your browser and Finder
  ask you.
- The browser extension (0.4.0) sends a magnet link you right-click to New
  Download as well. A link that comes from the extension is looked up as
  soon as it arrives, which contacts its trackers and peers; nothing is
  downloaded until you press Download. No cookies and no page address are
  sent with a magnet link.

### Changed
- A web address ending in `.torrent` now opens the torrent it describes
  instead of saving the `.torrent` file itself. That also holds for a link
  sent by the browser extension, which used to be downloaded at once.
- On the command line, a magnet link or `.torrent` file is answered with a
  sentence saying to use the window, instead of "Unable to process this
  URL".
- A finished row in the Queue shows the size of what is on disk, also when
  the link gave no size.
- The macOS app is signed ad hoc with macOS's hardened runtime. Without it,
  macOS asked for the microphone when the player window started a film.
  This is not a Developer ID signature and the app is not notarized: the
  first launch is as before (README, "First run on macOS").

### Security
- The server of a `.torrent` file's web address can't send Rustloader
  elsewhere on this Mac or on the network it is on: a redirect to another
  host or port must lead to a public address, and a public name must
  resolve to one. An address that itself names a device on your network is
  still fetched. These fetches, like thumbnail fetches, do not go through a
  system proxy and no longer follow a redirect from https to http.
- Torrents were reviewed as an attacker would use them before this release.
  What a torrent file or a peer sends is checked before anything is written:
  file names, sizes, the number of files, and that its list of pieces fits
  its size. Trackers on this Mac or its own network are not contacted, also
  when a tracker's name resolves there or a tracker redirects there, and a
  tracker's reply is limited in size and time. A magnet link with a
  malformed id is refused. A peer can't close the app by sending a part of
  a torrent's file list that it was not asked for, and the number of other
  peers one peer can name is limited. Six of these checks are additions to
  the torrent engine (librqbit 9.1.0) that Rustloader carries as patches
  (`patches/`).

---

## [0.13.0] - 2026-12-04

The first release for macOS only. Downloads are checked more strictly,
Pause, Cancel and Quit stop what they should, and the app comes with the
licences of its parts and the source of its GPL tools. It includes every fix
from 0.12.0.

### Changed
- **macOS only.** Rustloader is now developed and released for macOS, on
  Intel and Apple Silicon (tested by hand on an Intel Mac; on Apple Silicon
  only CI's tests and CLI smoke run). 0.12.0 was the last release with Windows and
  Linux files; they stay available on its release page. CI still builds the
  shared code on Linux and Windows as a non-blocking check.
- **One Rustloader at a time.** Opening Rustloader while it is already running
  says so and exits, instead of two copies sharing one database, download
  log and browser connection.
- The macOS app needs macOS 12 or newer. The tools inside it always did; the
  app now says so itself.
- The macOS app carries licences with it: Rustloader's own, the ones the
  Rust crates compiled into it ship, and those of the bundled tools
  (`THIRD-PARTY-NOTICES.txt`). Its yt-dlp and ffmpeg builds are GPLv3+:
  their source code is offered as two archives on the release page, beside
  the `.dmg`. The command-line archives carry the licences too.
- The `.dmg` is built by the release workflow on GitHub, from the tag, and
  checked there on an Apple Silicon and an Intel runner before the draft
  release is made. Until 0.12.0 it was built on the maintainer's Mac.

### 🔒 Security
- A partial reply from a server is checked before any of it is written:
  which bytes it says it carries, and the file length it names. A reply for
  other bytes, one that doesn't say, or a whole-file reply where part of the
  file was asked for, is refused instead of being written into the file.
- A file that changes on the server while it downloads now also stops the
  download when the server answers with part of the new version; 0.12.0
  caught it only when the server answered with the whole new file. It needs
  a strong `ETag` from the server, or a `Last-Modified` date that is not the
  time of the reply that carries it.
- Files the app's queue finishes are marked as downloaded from the internet,
  as a browser's downloads are, so macOS checks an app, script or disk image
  before it first opens it. The command line does not mark its files.
- Thumbnails: a public-looking name that resolves to an address on the local
  network is no longer fetched. Names that belong to a local network
  (`.local`, `.lan`, `.home.arpa`, `.internal`, a name without a dot) still
  are, when the link being checked is on that same name.
- The Download Location check also refuses a folder whose `Rustloader` library
  would be inside Rustloader's own data folder.
- A video-engine update that was cut short no longer leaves its temporary
  files behind: a later launch clears them once they are an hour old.

### 🛡️ Reliability
- Pause, Cancel and Remove act at once while a link is being checked or a
  download is starting.
- A new link check replaces the one before it, and a late answer for an
  earlier link is ignored.
- Pause waits until the download's helper processes have stopped, so a quick
  Resume starts cleanly.
- Quitting Rustloader stops the video downloads it was running. Their helper
  processes no longer keep going in the background. A crash or a forced quit
  can still leave them.
- A finished file that couldn't be moved into the library is moved at the
  next launch.
- Stopping a download no longer holds up other work for up to two seconds.
- A Pause can no longer end up shown as Cancelled.
- A download that keeps making progress is no longer given up on five
  minutes after its first interruption; one whose disk is full, or whose
  folder can't be written, fails at once instead of retrying.
- A direct download whose server stops sending early is reported as failed
  when the server had said how long the file is.
- A damaged resume record starts the download over instead of trusting it.

### 🐛 Fixed
- A conversion that Pause or Quit stopped part-way (to MP3 or another audio
  format, or to another container) is done again on Resume. Before, the cut
  file could be saved to the library as the finished download.
- A line from the video engine with a `%` after text that isn't plain Latin
  letters (an address with Arabic in it, say) no longer stops the app.
- A download list whose last entry was cut off mid-write (a crash, a power
  cut) is read up to that entry. Before, a title cut inside a letter made
  the whole list come up empty at every launch.
- A download that can't be saved because its folder can't be written, or the
  disk is full, says so, instead of "Unable to process this URL".
- A direct download is no longer refused as "Not enough disk space" when
  macOS gives almost nothing as the space for important files on a volume
  that has room: the check now also asks for the plain free space and goes
  by the larger figure.
- A start that fails no longer ends another link's pending start.
- Open File, Show in Folder and Download Update no longer freeze the window
  while the system opens them, and give up after five minutes if it never
  answers.

---

## [0.12.0] - 2026-12-03

A redesigned app with a safer, more reliable download engine. It includes
every fix from 0.11.1.

### ✨ New
- **New Download checks a link first.** It shows the title, site, length,
  channel and a thumbnail, then downloads when you press Download. Direct
  file links get a file card and start without running yt-dlp.
- **A redesigned interface** with Light and Dark themes (Settings ›
  Appearance), icons, and Settings split into sections. Queue and History
  rows explain why a download failed, with the details one click away.
- **Update notice.** When a newer Rustloader is published, the app says so
  and Download Update opens that release's file for your system in the
  browser. Rustloader doesn't install updates by itself.
- **Video engine updates (macOS app).** Settings › Updates can update the
  bundled yt-dlp from its official release after checking the release's
  signature and checksum.
- Videos saved as MP4 prefer H.264 video and AAC audio when the site offers
  them, so they play in QuickTime on every Mac.
- The status line shows under every page; Enter starts a download; the
  concurrency and connection sliders apply without a restart.

### 🛡️ Reliability
- A damaged database no longer crashes the app at launch: Rustloader
  explains the problem and offers to move the file aside (kept, not
  deleted) and start again.
- Downloads are prepared in `Rustloader/Temp/<task>/` inside your download
  folder and moved into place when finished, so two downloads with the same
  name never share files, and cancelling never touches finished files.
- Stopping, pausing or removing a download also stops the ffmpeg that
  yt-dlp started (macOS and Linux).
- Direct downloads write their segments straight into one file (no merge
  step), save their progress safely, back off when a server answers 429 or
  503 and honour Retry-After, and use at most 32 connections per server.
- A download that can't fit on the disk fails before it starts (macOS and
  Linux).
- Downloads are organized inside the chosen download folder.
- `--experimental-aria2c` is accepted but ignored (CVE-2026-8367).
- Thumbnails are fetched only from public addresses or the link's own host,
  and only JPEG, PNG, WebP and GIF pictures are decoded.
- A download cancelled or paused at the moment it starts now stops, instead
  of carrying on in the background.

### 🔧 Changed
- `sha2` 0.11.3 replaces the yanked 0.11.2.

### ⚠️ Known limitations
- The macOS app isn't signed or notarized; macOS asks before it first
  opens.
- Torrents and magnet links aren't supported. Rustloader recognises a
  magnet link and says so; it doesn't download it.
- On Windows, cancelling a video download may leave its ffmpeg running
  until it finishes, and there is no free-space check before a download.
- The Windows and Linux archives contain only Rustloader: install yt-dlp
  (and ffmpeg for merging) yourself.
- Video engine updates from Settings are available only in the macOS app.
- While Rustloader checks a link, Pause, Cancel and Remove on other
  downloads take effect only once the check finishes.
- On Windows, a video titled with a reserved device name (such as `CON` or
  `NUL`), or a very long path, may fail to download.

---

## [0.11.1] - 2026-12-03

A security and reliability update. Everyone should install it.

### 🔒 Security
- Fixes three security vulnerabilities that were reported privately:
  GHSA-4x48-xr88-527c (high), GHSA-rqf5-5w4q-rwp5 (high) and
  GHSA-q7xh-gc3c-6v45 (moderate).
- The browser bridge no longer leaves cookies readable by other users for a
  moment, and limits its connections (#95). The extension no longer sends its
  pairing token to unidentified listeners (#86), and web pages can no longer
  drive its overlay (#93).
- Updated dependencies: 16 RustSec advisories in the network and TLS stack
  (#100), three unsound-dependency advisories (#104), crossbeam-epoch (#76),
  and SQLite 3.54.1 (RUSTSEC-2026-0459, #103).
- The macOS app's bundled yt-dlp, ffmpeg, ffprobe and deno are now pinned,
  reviewed versions, each checked against its publisher's checksum when the
  app is built.

### 🐛 Fixed
- A resumed download never mixes two versions of a remote file that changed
  in between (#105).
- History times were replaced with the launch time on every start (#84).
- Pausing or cancelling now stops yt-dlp (#77). Cancelling during the final
  merge, or a download named after the server's file, could damage or
  replace a finished file (#82, #83). A segment could count as complete
  while short (#81). Speed and stall detection were wrong (#85, #92).
- Removing a task didn't stop its download and left a phantom entry
  (#87, #97). Tasks recovered after a restart had no row (#89). Duplicate
  start events, and a lock-order deadlock, are fixed (#94, #78).
- Startup can't hang on a stuck yt-dlp (#79). Non-ASCII titles no longer crash
  the organizer (#80). Playlist links work again (#88).
- The folder picker no longer freezes the app (#98). Refused actions say why
  (#90). Blank titles and age-gated videos are reported correctly (#96). The
  quality picker shows the real choice (#91). The Segments setting explains
  what it does (#74).
- The command line's `-f mp4` now saves an MP4 file, not the site's WebM
  (AUD-07).

### ⚡ Performance
- Merge progress is reported at most every 100 ms (#108).
- A direct file link on the command line starts downloading at once, without
  running yt-dlp first (#107).

### Known limitations
- The macOS app isn't signed or notarized yet, so macOS asks before it first
  opens: on macOS 14 and earlier, right-click Rustloader in Applications and
  choose Open; on macOS 15 and later, open it once, then choose Open Anyway
  in System Settings › Privacy & Security.
- YouTube video saved as MP4 may hold AV1 video and Opus audio, which
  QuickTime can't play on Macs without an AV1 decoder (Intel Macs and older
  Apple silicon); VLC and IINA play it. A fix that prefers H.264 and AAC is
  planned for 0.12.0.
- If Rustloader's database file is damaged, the app closes at launch instead
  of offering to set the file aside; the file itself is left untouched. To
  start again, quit Rustloader and move every file whose name begins with
  `rustloader.db` out of its data folder (on macOS,
  `~/Library/Application Support/Rustloader`), keeping them as a backup.
  Rustloader then starts with a new database, so settings, history and the
  queue start empty. A fix is planned for 0.12.0.

---

## [0.11.0] - 2026-07-06

The "IDM feel" release: the Chrome extension now *finds* media for you.
Phase 2 of F-EXT-001 — the extension sniffs streams as pages play them,
counts them on a per-tab badge, and lists them in a popup with
quality/format choices; pairing with the app is one click. Plus a
per-download escape hatch for bad-certificate hosts, and extension polish
(icons, Settings/Pair discoverability).

### ✨ Added
- **Media sniffer in the extension** (#66): the service worker observes
  responses (observe-only `webRequest`, no blocking) and detects playable
  media — HLS/DASH manifests, direct video/audio files — while filtering
  out per-segment noise. Detections are kept per tab (in-memory
  `storage.session`, capped, cleared on navigation/close) and surfaced as
  a **badge count** on the toolbar icon.
- **Detection popup with quality/format selection** (#66): click the
  toolbar icon to see the tab's detected streams and send one to the app —
  with a quality/format choice — through the same authenticated bridge
  path as the context menu.
- **One-click pairing** (#65, #66): Settings → Browser Integration exposes
  a **Pair** button that opens a single-use, 120-second pairing window
  (`GET /api/v1/pair`); the extension fetches the token automatically —
  manual token paste remains as the fallback.
- **Per-download "Ignore certificate errors (unsafe)"** (#68): an
  off-by-default, per-download checkbox for hosts with broken TLS. It is
  one-shot — the flag rides only that `StartDownload`, self-resets after
  use, and is **never** inherited by bridge-initiated downloads.
- **Optional in-page corner overlay** (#70, extension v0.3.0): an
  OFF-by-default "download detected media" pill in the page corner, gated
  behind an options toggle; nothing is injected into any page while the
  toggle is off (dynamic `chrome.scripting` registration). Note: a true
  IDM-style icon **over the player** was investigated and found
  infeasible — MSE players expose only `blob:` srcs that can never be
  identity-matched to sniffed manifest URLs, and embedded players sit in
  cross-origin iframes (see `docs/spike-overlay-a-findings.md`). The
  corner pill is the deliberate ceiling, not an unfinished feature.
- **Extension icons + Settings/Pair link** (#67): real toolbar/management
  icons (no more default puzzle placeholder) and a popup footer link
  straight to the options page for pairing.

### 🔒 Security notes
- The sniffer is **observe-only**: MV3 `webRequest` without blocking;
  detected URLs never leave the machine except as a download request the
  user explicitly clicks, through the existing token-authenticated
  loopback bridge.
- The corner overlay's content script holds **no token**, never talks to
  `127.0.0.1`, and reads no page content; it renders worker-pushed state
  and can only request downloads of URLs the sniffer already recorded for
  its own tab.
- The insecure-TLS flag is deliberately scoped to a single explicit
  download and never persists as a default or crosses the bridge.

---

## [0.10.0] - 2026-07-06

The browser-integration release: right-click a page or link in Chrome and
send it — with the page's cookies — straight to the running Rustloader app.
Phase 1 of F-EXT-001 (design: `docs/browser-integration-design.md`).

### ✨ Added
- **Browser-integration bridge** (#63): a loopback-only HTTP server inside
  the app that accepts download requests from a paired browser extension.
  **OFF by default** — nothing listens until the Settings → Browser
  Integration toggle is switched on, which generates a pairing token. Binds
  to `127.0.0.1` only, on the first free port in 46150–46154.
- **Chrome companion extension** (`extension/chrome/`, #63): a Manifest V3
  extension adding a right-click **"Download with Rustloader"** item to
  pages and links. It sends the URL plus the current page's cookies to the
  bridge, so logged-in / age-gated content extracts correctly — and without
  the app needing macOS Keychain access for Chrome cookies. Ships as a
  `rustloader-chrome-extension-v*.zip` release asset (load unpacked; no
  store listing in Phase 1).

### 🔒 Security model (bridge)
The bridge binds to the loopback interface only — no request ever leaves
the machine, and no remote host can reach it. Every request must carry the
128-bit pairing token, verified with a constant-time compare, and the
`Host` header is checked to block DNS-rebinding tricks; request bodies are
size-capped (413 on overflow), and malformed or unauthorized requests get
explicit 401/403/422 responses. Cookies received from the extension are
written to per-request temp files with `0600` permissions in Netscape
format and passed to extraction through the existing single cookie path
(invariant I-7).

### 📌 Known Phase-1 limitation
Bridge-supplied cookies apply to the **extraction** stage; the yt-dlp
*download* stage still uses the cookies configured in Settings. Per-task
download-stage cookies are a Phase-2 decision.

---

## [0.9.0] - 2026-07-02

First release officially supporting **all three platforms**: macOS (arm64 +
x86_64), Windows x86_64, and Linux x86_64 — pre-built, checksummed binaries
for each, built and tested by CI on every change. Also the release that ships
real **byte-level resume** for segmented downloads, a durable **download
history** with a GUI view, and a batch of GUI and reliability fixes.

### ✨ Added
- **Byte-level segmented resume**: interrupted segment transfers now resume
  from the bytes already written instead of restarting from zero (#28); a
  resume is only trusted when the server honors `Range` with `206 Partial
  Content` — a server that ignores `Range` triggers a clean restart instead
  of silent corruption (#29); and a `.rustloader-resume` identity sidecar
  (URL + file size + segment count) guards cross-session resume, so stale or
  foreign `.partN` files are discarded rather than merged (#30).
- **Download history**: downloads are persisted to the database across the
  full task lifecycle (#34) and browsable in a new History sidebar view with
  Remove-from-history and Show-in-Folder actions (#35).
- **Opt-in aria2c external downloader** for the yt-dlp path
  (`YtDlpOptions::use_aria2c`, #31), exposed as an `EXPERIMENTAL`
  `--experimental-aria2c` CLI flag (#33). Off by default; only affects plain
  http/https/ftp transfers routed through yt-dlp (never HLS/DASH), and the
  progress bar does not update incrementally while aria2c runs.
- **`LICENSE` file (MIT)** backing the README's license claim (#27).
- **Project docs/AI operating pack**: `CLAUDE.md` + `docs/ai-os/`
  (architecture, invariants, backlog, status, ADRs) (#24, #38) and a
  `.claude/skills` layer (#26).
- **Opt-in clipboard monitoring**: a Settings toggle (default OFF) watches
  for copied URLs and surfaces a confirm/dismiss banner on the Downloads
  view; confirming queues the URL through the normal extraction path —
  nothing ever auto-downloads, and clipboard text is never stored, logged,
  or transmitted (#43).
- **Design-system foundation**: the GUI theme rewritten to the brand token
  palette (warm near-black surfaces, rust accent, amber reserved for live
  data), with Geist and Geist Mono bundled (OFL-1.1) as the default fonts
  (#45); plus the "Rustloader" wordmark and, on macOS, a merged transparent
  titlebar — the dark UI extends to the top edge with the native traffic
  lights floating over it (#46).

### 🐛 Fixed
- **GUI: downloads actually start** — format selection no longer blocks
  starting a download, and settings-save errors are surfaced instead of
  silently dropped (#19).
- **GUI polish**: row completion state, Open File path, cookies dropdown, and
  scrollable settings (#20).
- **Extraction: tolerant deserialization** — yt-dlp JSON with a float
  `duration` (e.g. SoundCloud) no longer fails extraction (#21).
- **HLS master playlists download correctly** via a robust default yt-dlp
  format selector (#22).
- **Extraction can no longer hang forever**: the yt-dlp subprocess is bounded
  by a 60s timeout and killed on expiry (#23).
- **Orphaned `.partN` files cleaned up**: cancelling or removing an
  in-progress task now best-effort deletes its `.partN` files and resume
  sidecar (pause deliberately keeps them so cross-session resume works) (#36).
- **Native engine timeouts fixed**: the blanket 30s *total* request timeout
  (which killed any slow-but-progressing transfer) is replaced by a 15s
  connect timeout plus a 30s stall timeout on every native wait, and
  `download_simple` now streams to a temp `.part0` and renames on success
  instead of leaving a corrupt partial under the final name (#37).
- **Saved file extension reflects the actual content** (probe `Content-Type`
  → redirect-resolved URL → caller's hint), so an `audio/mpeg` file saves as
  `.mp3` and an installer as `.exe` instead of a blanket `.mp4` (#39).
- **Unknown/binary content saves under a sensible name**: non-media downloads
  (e.g. `application/octet-stream`) no longer fall through to a blanket
  `.mp4` — the final name is derived from media `Content-Type` → URL-path
  extension → `Content-Disposition` filename → URL basename → `.bin`, and a
  server/URL-provided name replaces bare-UUID names; the native path also
  creates a missing output directory instead of failing (#44).
- **Non-timeout extraction failures are now logged** with the URL and error —
  previously only the 60s-timeout path logged, so a failed extraction (e.g. a
  transient bot-check) surfaced only in the GUI and could not be diagnosed
  after the fact (#47).
- **GUI downloads no longer die silently after extraction**: the actor no
  longer registers the unimplemented native YouTube extractor stub, and
  `get_direct_url` gained the same yt-dlp fallback-on-error that
  `extract_info` already had; both start-download error exits are now
  logged (#48).
- **The yt-dlp fallback runs on the original page URL with the chosen
  format** instead of re-running yt-dlp on the same dead direct URL, so
  signed/session-bound direct URLs (TikTok; YouTube DASH behaves the same)
  no longer fail the fallback identically to the native probe (#49).
- **Non-Latin titles no longer render as tofu boxes**: content-derived text
  (titles, error messages, output paths) now uses Advanced text shaping, so
  Arabic/CJK/emoji fall back to system fonts per script — a regression from
  the Latin-only Geist introduced in #45 (#50).
- **The quality selector actually constrains the download**: the dropdown
  choice now travels with the start-download command and format selection
  honours it — previously every GUI download got the highest resolution
  regardless, and the selection displayed and persisted as "Custom" (#51).
- **"Best" means true best — highest resolution, merged with audio**: Best
  now selects the highest-resolution format across ALL formats instead of
  preferring progressive (YouTube serves no progressive above 360p, so the
  default quality silently gave 360p); and video-only picks are downloaded
  via the page URL with a `+bestaudio` merge, fixing videos that previously
  downloaded silent (#52).

### 🔧 Changed
- `KNOWN_ISSUES.md` rewritten against the verified current state (#32).
- `cargo audit` in CI now carries a justified, documented ignore for the
  quick-xml RUSTSEC-2026-0194/-0195 advisories (build-time-only dependency of
  the Linux Wayland codegen path; no runtime exposure) in
  `.cargo/audit.toml` (#40).
- **Release workflow**: hyphenated tags (e.g. `v0.9.0-rc.1`) now publish as
  GitHub pre-releases — never marked "Latest" — so an rc dry-run cannot
  displace the current stable release; the unused `workflow_dispatch`
  version input was removed (#42).

---

## [0.8.1] - 2026-06-29

First published release. Reliability, correctness, and download-coverage fixes on
top of 0.8.0, plus authenticated-site support.

### 🐛 Fixed / Correctness
- **Content-Type-aware routing**: the engine now decides native-download vs
  yt-dlp by the response `Content-Type`, not by hard-coded site-name strings. Any
  non-direct URL (Vimeo, SoundCloud, TikTok, X, HLS/DASH, …) is routed to yt-dlp
  and an HTML page is **never** written out as a media file (previously such URLs
  could be silently saved as a corrupt `.mp4`). A defensive guard refuses to
  write a non-media response as the output file.
- **Resilient segmented engine**: the resurrected multi-segment engine probes
  range support / size with a single ranged GET (HEAD-independent) so the
  segmented path is taken correctly; cross-platform path fixes.
- **Tolerant `VideoInfo` deserialization**: extraction no longer fails on
  yt-dlp JSON with missing/variant fields.

### ✨ Added
- **yt-dlp cookies support** for sites that require authentication (e.g.
  YouTube's "Sign in to confirm you're not a bot"): `--cookies-from-browser` and
  `--cookies` CLI flags, a GUI "YouTube / Authenticated Sites" setting, and
  config fields — applied to both extraction and download.
- **Dependency health check** for required external tools (yt-dlp/ffmpeg).

### 🔧 Changed
- **Friendlier CLI errors** and a heads-up when yt-dlp-only options are passed
  with a direct-file URL that ignores them.
- **Accurate, measured performance docs**: the README's unverified "5–10×" claim
  is replaced with a measured, conditional result (≈5× on per-connection-throttled
  / high-latency links; ≈1× when total bandwidth is the bottleneck).

### 📦 Distribution
- **Fixed the release workflow** (correct `dtolnay/rust-toolchain` action and
  `libwebkit2gtk-4.1-dev` dependency) so pre-built binaries for macOS
  (arm64 + x86_64), Windows, and Linux are published with SHA256 checksums. This
  is the project's first successfully published GitHub release.

## [0.8.0] - 2026-01-08

### 🌍 Cross-Platform Support
- **NEW**: macOS ARM64 (Apple Silicon) native build
- **NEW**: Windows x86_64 support
- **NEW**: Linux x86_64 support (Ubuntu 22.04+, Fedora 38+)
- **NEW**: Automated CI/CD with GitHub Actions

### 📦 Distribution
- Pre-built binaries for all platforms
- SHA256 checksums for verification
- Reduced binary size (~20MB, down from 34MB)

### 🔧 Technical Changes
- Added platform abstraction layer (`src/utils/platform.rs`)
- Cross-platform directory handling (XDG on Linux, AppData on Windows)
- Conditional compilation for platform-specific features
- yt-dlp bundling optimization

## [0.7.0] - 2026-01-07

### 🧪 Test Infrastructure
- **Added**: Comprehensive stress test suite (`tests/stress_test.rs`)
  - 50-200 random operations per test
  - Invariant A verification: `active_downloads ≤ max_concurrent`
  - Invariant B/C: No zombie tasks, no duplicate task IDs
  - Invariant D: Idempotent resume verification
- **Added**: Property-based tests using proptest
  - `property_invariant_a_always_holds()` - 200 random operations
- **Added**: Execution tests (`tests/execution_test.rs`)
  - Concurrency limit verification
  - FSM state transition tests
- **Added**: Persistence tests (`tests/persistence_test.rs`)
  - Rehydration correctness
  - Corruption resilience
- **Added**: Benchmark suite (`benches/`)
  - Segment download benchmarks
  - File organizer benchmarks
- **Improved**: Test count increased from 5 to 96 unit tests

### 🐛 Bug Fixes
- **Fixed**: Integration tests updated for EventLog parameter
- **Fixed**: Test assertions for immediate task scheduling

### 📊 Metrics
- Unit Tests: 96 passing
- Integration Tests: 2 passing
- Clippy Warnings: 17

---

## [0.6.0] - 2025-12-XX

### ✨ UX Reliability Features
- **Added**: Stall Detection system
  - `STALL_THRESHOLD_SECS = 30` constant
  - `last_progress_at` field in `DownloadTaskUI`
  - "⚠ Stalled" status display with "Restart" button
- **Added**: Error Classification system
  - `FailureCategory` enum: NetworkError, AuthError, DiskError, ParseError, UnknownError
  - `recovery_hint()` method for user-friendly error guidance
- **Added**: Error Dismissal UI
  - `error_dismissed` field for persistent error state
  - `Message::DismissError` for user interaction
  - "Dismiss" button in error display
- **Added**: Task Reset (Re-add) functionality
  - `Message::ResetTask` - cancels, removes, and re-adds URL
  - Fresh extraction for failed downloads
- **Added**: Retry Tracking
  - `was_resumed_after_failure` field
  - "Retrying..." status indicator
  - "(Previously retried)" UI indicator
- **Added**: RestartStalled action
  - `Message::RestartStalled` - pause + resume sequence
  - Restarts download engine for stalled tasks

### 🎨 User Interface
- Improved error messages with actionable hints
- Visual indicators for stalled and retrying states
- Better feedback for recovery actions

---

## [0.5.0] - 2025-12-XX

### 🔒 Concurrency Hardening
- **Added**: Atomic Pre-Registration in `process_queue()`
  - Locks both `queue` and `active_downloads` atomically
  - Inserts placeholder into active BEFORE setting status to Downloading
  - Prevents race conditions in task state transitions
- **Added**: Zombie Defense mechanism
  - Explicit check for Downloading tasks without active handles
  - Automatic failure of orphaned tasks
  - Prevents resource leaks from crashed downloads
- **Added**: Documented Locking Hierarchy
  - "LOCKING HIERARCHY: queue (Level 2) → active (Level 1)" comments
  - Consistent lock acquisition order prevents deadlocks
- **Added**: Idempotent Resume
  - `resume_all()` and `resume_task()` properly set to Queued
  - Triggers scheduler exactly once
  - Safe to call multiple times

### 🛡️ Reliability
- Eliminated potential deadlocks in concurrent operations
- Improved task state consistency under load
- Better handling of edge cases in queue management

---

## [0.4.0] - 2025-11-XX

### 🔄 Queue Manager State Machine
- **Added**: Full FSM implementation in `QueueManager` (1000+ lines)
  - Complete state machine for download lifecycle
  - Proper state transitions with validation
- **Added**: `TaskStatus` enum with all states
  - `Queued` → `Downloading` → `Completed`
  - `Queued` → `Downloading` → `Failed(String)`
  - `Queued` → `Downloading` → `Paused` → `Queued`
  - `Queued` → `Downloading` → `Cancelled`
- **Added**: Concurrent download limiting
  - `max_concurrent` configuration
  - Automatic queue processing when slots available
- **Added**: Task lifecycle management
  - `add_task()`, `pause_task()`, `resume_task()`, `cancel_task()`
  - `get_all_tasks()`, `clear_completed()`, `remove_task()`

### 📋 Queue Features
- Automatic task scheduling based on available slots
- Progress tracking per task
- Task history with timestamps

---

## [0.3.0] - 2025-11-XX

### 💾 Event Sourcing & Persistence
- **Added**: `EventLog` struct in `src/queue/events.rs`
  - JSONL-based event persistence
  - Append-only event log for crash recovery
- **Added**: `QueueEvent` enum for all queue operations
  - TaskAdded, TaskStarted, TaskPaused
  - TaskResumed, TaskCompleted, TaskFailed, TaskCancelled
- **Added**: `rehydrate()` method for state reconstruction
  - Rebuilds queue state from event log on startup
  - Preserves download progress across app restarts
- **Added**: Event-driven architecture foundation
  - All state changes recorded as events
  - Enables future features like undo/replay

### 🔄 State Recovery
- Automatic queue restoration on app launch
- Preserves in-progress downloads after crash
- Corruption-resilient event parsing

---

## [0.2.0] - 2025-11-XX

### 🎭 Actor Model Architecture
- **Added**: `BackendActor` in `src/backend/actor.rs`
  - Dedicated actor for backend operations
  - Message-based communication with GUI
  - Async task management
- **Added**: `BackendCommand` enum in `src/backend/messages.rs`
  - ExtractVideo, StartDownload, PauseDownload
  - ResumeDownload, CancelDownload, GetStatus
- **Added**: `BackendEvent` enum for responses
  - ExtractionComplete, DownloadProgress
  - DownloadComplete, DownloadFailed, StatusUpdate
- **Improved**: Separation of concerns
  - GUI thread no longer blocks on backend operations
  - Clean message passing between components

### 🏗️ Architecture
- Moved from direct function calls to message passing
- Better error isolation between GUI and backend
- Foundation for future distributed operations

---

## [0.1.1] - 2025-12-31

### Stability & Security Release

### Fixed
- **BUG-001**: Resolved mutex deadlock in video extraction that could freeze the application
- **BUG-004**: Pause/Resume/Cancel buttons now work correctly
- **BUG-006**: Progress bars now update correctly for all concurrent downloads
- **BUG-007**: Downloaded files are now properly organized into quality-based folders
- **BUG-008**: Pause buttons no longer disappear due to status string mismatches

### Security
- Fixed path traversal vulnerability in filename sanitization
- Improved input validation for filenames from external sources

### Changed
- Improved error handling with graceful fallbacks instead of panics
- Enhanced debug logging for download progress tracking
- Better directory structure validation during setup
- Reduced compiler warnings for cleaner codebase

---

## [0.1.0] - 2025-11-23

### Initial Beta Release

### Added
- Multi-threaded download engine (16 segments, 5 concurrent downloads)
- GUI interface using Iced framework
- Support for 1000+ video sites via yt-dlp
- Quality-based file organization (High-Quality, Standard, Low-Quality folders)
- Download history with SQLite persistence
- Pause/Resume/Cancel functionality
- Clipboard URL detection
- Dark theme UI

---

[Unreleased]: https://github.com/ibra2000sd/rustloader/compare/v0.14.0...HEAD
[0.14.0]: https://github.com/ibra2000sd/rustloader/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/ibra2000sd/rustloader/compare/v0.12.0...v0.13.0
[0.9.0]: https://github.com/ibra2000sd/rustloader/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/ibra2000sd/rustloader/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/ibra2000sd/rustloader/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/ibra2000sd/rustloader/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/ibra2000sd/rustloader/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/ibra2000sd/rustloader/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/ibra2000sd/rustloader/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/ibra2000sd/rustloader/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/ibra2000sd/rustloader/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/ibra2000sd/rustloader/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/ibra2000sd/rustloader/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/ibra2000sd/rustloader/releases/tag/v0.1.0
