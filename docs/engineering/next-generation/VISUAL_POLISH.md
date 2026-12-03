# Visual polish: icons, thumbnails, components (2026-12-02)

**Status:** done on `feature/visual-polish` (`9d00a7b`, `27c29ee`, `d429a87`), merged into the local `dev/next-generation`. Full local CI with end-to-end checks passed at `72d1e16`. Nothing published or pushed.

The aim was a UI that looks finished without adding steps: Simple Mode stays the default, and advanced choices still appear only when asked for.

## What changed

- **Icons.** One stroke icon set (Lucide 1.85.0, ISC licence, 1.75 px stroke) drawn in the theme's colours. They're used in the sidebar, on every button, in card facts and in the Settings headings. See [Iconography](#iconography).
- **New Download.**
  - The link bar is one row: the field, Clear, Paste and Download.
  - The empty state is a quiet card: an icon, one sentence and three chips (Video sites, Direct files, Resumes).
  - While a link is checked, a skeleton card shows the shape of the result to come.
- **Preview cards** after a check:
  - **Video:** a 16:9 thumbnail (or a film placeholder), the title wrapped in full, a site pill (YouTube, Vimeo, TikTok, X, Instagram, SoundCloud, Twitch, Dailymotion, otherwise the host), the length and the channel. Below that, the Quality and Format pickers, Save to with Change…, and the folded Advanced options.
  - **Direct file:** an icon tile for the file's kind (video, audio, image, archive, other), the name, a "Direct file" pill and the host.
  - **Torrent:** shown only for magnet links. It gives the name, the start of the info hash and the tracker count, and says plainly that Rustloader can't download torrents yet. Download is disabled. A `.torrent` file's own address downloads like any other file (DEC-17).
  - **Failure:** an error tile, a short title, what to do, Try Again and Sign-in settings where they help, and the raw cause folded under Details.
- **Queue rows:**
  - The row has the video's thumbnail (or a kind icon), the title with the size beside it, and a status pill.
  - The actions are compact and have icons.
  - Running rows get a 6 px progress bar with "45% · 2.1 MB/s · 20s left" beside it.
  - Finished and failed rows have no bar.
  - The page header has Resume All and Clear Completed with icons, and the empty Queue has a call to action.
- **History rows:** a kind tile tinted by status, the title with a status pill, the cause when the download failed, the saved path in small mono text, the size and date as facts, and Show in Folder and Remove. The page header now lines up with the other pages.
- **Settings:**
  - Six tabs in a segmented bar. They are labels only, so they fit the narrowest window (800 px).
  - Each group sits on its own card with an icon heading.
  - Pickers, switches, sliders, radios and checkboxes use one styling.
  - Save is no longer a full-width orange bar. It is a quiet line under the cards with a Save Settings button.
- **Sidebar:** the app icon and name at the top, icons for the four pages, an accent icon and semibold label on the selected page, a count badge on Queue, and the version at the bottom.

Every control kept its message, and its label apart from three cosmetic changes (see the [control matrix](UI_CONTROL_FUNCTIONAL_MATRIX.md)).

## Iconography

Source: `assets/icons/ui/*.svg`, embedded in the binary by `src/gui/icons.rs`. They are recoloured per theme and drawn with iced's `svg` feature (DEC-16).

| Function | `Icon` | Lucide glyph |
|---|---|---|
| New Download | `NewDownload` | circle-plus |
| Queue | `Queue` | layers |
| History | `History` | history |
| Settings | `Settings` | settings |
| Paste | `Paste` | clipboard-paste |
| Download | `Download` | download |
| Retry / Try Again / Restart | `Retry` | rotate-cw |
| Start Over / Use the included version | `StartOver` | rotate-ccw |
| Open File | `OpenFile` | circle-play |
| Open Folder / Show in Folder / Change… / Browse… | `OpenFolder` | folder-open |
| Updates / Check now / Refresh | `Updates` | refresh-cw |
| Privacy / Sign-in settings | `Privacy` | shield |
| Advanced | `Advanced` | sliders-horizontal |
| Diagnostics | `Diagnostics` | activity |
| Others | `General` settings-2, `Clear` x, `Play` play, `Pause` pause, `FolderDown` folder-down, `Remove` trash-2, `ExternalLink` external-link, `Copy` copy, `ChevronDown`/`ChevronRight`, `Check` check, `Info` info, `Appearance` palette, `Video` film, `Audio` music, `Image` image, `Archive` file-archive, `File` file, `Torrent` magnet, `Globe` globe, `Link` link, `Success` circle-check, `Error` circle-alert, `Warning` triangle-alert, `Clock` clock, `Size` hard-drive, `User` user, `Empty` inbox, `Cloud` cloud-download, `Sun` sun, `Moon` moon, `Sparkles` sparkles | |

## Thumbnail behaviour

- **Source.** The `thumbnail` address in yt-dlp's answer for the checked page. Nothing is fetched for direct files, torrents or failed checks.
- **Fetch** (`src/gui/thumbnail.rs`):
  - http or https only.
  - Public addresses only, unless the thumbnail is on the host and port of the link you typed (a media server on your network). This is checked before the fetch, on each redirect, and on every address a name resolves to. The connection uses only the addresses that pass, and no proxy. "Public" excludes the IANA special-purpose IPv4 ranges, and IPv6 that isn't global unicast or that tunnels to IPv4 (DEC-17).
  - A 10 s timeout and at most 3 redirects.
  - The response must be `image/*`, or carry no type.
  - At most 4 MiB, counted while it streams.
- **Decode.**
  - Runs off the UI thread.
  - Refuses pictures with a side over 8192 px, or that would need more than 128 MiB.
  - Crops the picture to 16:9 around the centre and scales it down to fit 480x270. YouTube's 4:3 `hqdefault` loses its letterbox bars this way.
  - Keeps it as plain pixels. The UI never sees the original bytes.
- **Display.**
  - New Download shows it at 208x117. It fills the frame exactly, so nothing has to be clipped (see [Real-window check](#real-window-check)).
  - The Queue row shows it at 96x54.
- **Cache.** Kept in memory by page address for the session, at most 200 entries (under 100 MB), never written to disk. A failed fetch isn't cached, so checking the link again retries it.
- **Fallback.** With no thumbnail, or until it arrives, a film icon is shown in the same frame, so the layout doesn't jump.

## Verification

All of it ran on this Mac (Intel, macOS 13.7.8) on 2026-12-02.

- **Formatting and lint:**
  - `cargo fmt --all -- --check`: exit 0.
  - `cargo clippy --all-targets --all-features -- -D warnings`: exit 0.
- **Tests:** `cargo test --all` exit 0, with 430 passed and 0 failed. That is the 425 before plus five new unit tests:
  - thumbnail scaling and refusals;
  - the public-address rule, and names that resolve to private addresses;
  - file-kind icons;
  - torrent detection.
- **The headless GUI scenario** (`tests/gui_headless.rs`, the real app drawn by iced's software renderer) adds these checks:
  - Icons are drawn.
  - A page with a thumbnail shows it with its length and channel. Clear removes it.
  - A page without one shows the placeholder.
  - A long title wraps inside the card at 900x600, 1280x800 and 1440x900, with no overlap.
  - A magnet link shows the torrent card, and pressing Download sends nothing.
  - An active and a paused Queue row are drawn without overlap.
  - The preview card is checked in Light.
  - The earlier checks still pass: the 51-control matrix, all screens at three window sizes, and Dark and Light.
- **Real media link.** The opt-in `real_youtube_preview` test passed. It ran the app with the release candidate's bundled yt-dlp 2026.11.23 against YouTube `jNQXAC9IVRw`. The card showed the real thumbnail, "Me at the zoo", the YouTube pill, 0:19 and "jawed", in Dark and Light. Its screenshots stay local in `target/tmp/gui-headless-real/` and are not committed, because the picture is YouTube's.
- **`cargo audit`:** exit 0, no vulnerabilities. One new "unmaintained" warning, for rustybuzz 0.10 (DEC-16).
- **Independent review.** It found four issues, all fixed:
  - `.torrent` file addresses were wrongly treated as torrents.
  - The thumbnail fetch could be pointed at a local service. Two rounds of automated security review flagged this too. The second round also found that the exemption trusted yt-dlp's page address, and that the ranges missed some IPv6 transition and IPv4 special-purpose addresses. All of this is fixed (DEC-17).
  - The pairing token's text could draw its break hints as boxes.
  - Tall thumbnails could take too much memory.

## Screenshots

Taken by the headless scenario with stand-in data. They are in [`screenshots/visual-polish/`](screenshots/visual-polish/), at 2x, from a 900x600 window unless named otherwise.

1. `01-new-download-empty.png`: the empty state.
2. `02-preview-thumbnail-dark.png` and `03-preview-thumbnail-light.png`: the video card with a thumbnail.
3. `04-preview-no-thumbnail.png`: the same card without one (the placeholder).
4. `05-file-card.png`: a direct file.
5. `06-torrent-card.png`: a magnet link.
6. `07-long-title-900x600.png`: a long title wrapping.
7. `08-failure-1440x900.png`: a failure with its details open.
8. `09-queue-active.png` and `10-queue-failed-details.png`: Queue rows.
9. `11-history-light.png`: History.
10. `12-settings-updates.png`, `13-settings-advanced.png` and `14-settings-appearance-light.png`: Settings.

## Real-window check

**When:** 2026-12-02, on the bundle built from `8d9d89a` and then on the fixes.

**Method.** This session can't capture the screen: macOS hides every window from `screencapture` without Screen Recording permission, and that permission is the owner's to grant. `examples/window_shots.rs` fills the gap. It runs the real `RustloaderApp`:
- in a real macOS window, with `main.rs`'s window settings;
- drawn by the GPU renderer (wgpu on Metal);
- under a temporary `HOME`;
- with the bundle's own tools.

iced saves its own frames, so it needs no permission. It walks these screens, in Dark and Light:
- New Download;
- a real video's preview (YouTube `jNQXAC9IVRw`), including with Advanced options open;
- a real download of that video;
- the Queue, History and three Settings sections.

It covers 800x500 (the minimum), 900x600, 1280x800 and 1440x900.

```
RUSTLOADER_REAL_TOOLS=<app>/Contents/Resources/bin \
  cargo run --example window_shots -- <out-dir> <video-url>
```

**Found and fixed.** None of these showed in the software-rendered tests.

| Defect (real window) | Cause | Fix |
|---|---|---|
| A stale thumbnail from a previous screen drawn over Settings (Updates, Privacy, Advanced, General at 800x500) and over New Download at 800x500, hiding heading icons | iced_wgpu 0.12.1 issued `draw(0..6, 0..0)` for a layer's empty photo buffer. On this Mac's Metal path that drew one instance of whatever the buffer last held. Proven with probes logging every image draw of a screenshot render (`patches/iced_wgpu/PATCHED.md`) | One guard in a patched copy of iced_wgpu 0.12.1 (DEC-18) |
| With Advanced options open, the 4:3 thumbnail spilled out of its frame over the divider and "Quality" | Cover fit relies on iced drawing the picture in its own clip layer, and that layer misdrew. Cover also isn't centred in iced 0.12 | Thumbnails are cropped to 16:9 when decoded and fill the frame exactly |
| Queue at 800x500: "0.6 MB" broke over two lines into the Open File button | Pill, size and three buttons on one line | The size moved beside the title |
| Settings at 800x500: the tab bar ran past the page ("Advanc…") | Six tabs with icons are wider than the page | Tabs are labels only; the cards keep their icon headings |
| History showed times in UTC (01:19 on a Mac at UTC+3, 04:19) | The row formatted the stored UTC time as it was (this predates the polish) | Shown in the computer's own time zone; a test fixes the zone at +03:00 |

After these fixes the gates all exited 0: `cargo fmt --check`, clippy with `-D warnings`, `cargo test --all` (431 passed, 0 failed) and `cargo audit` (no vulnerabilities). An independent review found no defects.

The bundle checker also had a leak: its window test killed a subshell, not the app, which kept running (`tools/local-ci/check-bundle.sh`, fixed).

**Screenshots** (real window, GPU-rendered, 2x) are in [`screenshots/real-window/`](screenshots/real-window/). Only screens without the video's picture are committed, because the picture is YouTube's. The others stay local in `target/tmp/window-shots/fixed/`.

## Remaining visual limitations

- **Thumbnail corners.** Thumbnails have square corners inside a rounded frame, because iced 0.12 can't clip an image to a rounded rectangle.
- **Switches.** iced 0.12 always draws the switch before its label, so switches sit at the left of a row, not the right.
- **Status line.** A long status message wraps to a second line and makes the page one line shorter. It isn't cut, because some messages end with the important part.
- **Long paths.** These wrap in full rather than being shortened in the middle.
- **Queue thumbnails.** A Queue row shows a thumbnail only for links checked in this session (the cache is in memory). Restored tasks show the kind icon. No test drives a thumbnail into the Queue end to end; the row reads the same cache as the card.
- **No look by a person yet.** The real window was captured from the GPU renderer at four sizes, but nobody has looked at it live: font smoothing, Retina scaling on another display, and an Apple Silicon Mac are still unseen. The stale-draw fix is verified on this Intel Mac only.
- **Saving.** The Save Settings note wraps to two lines at 800 px.
