# UI control functional matrix

**Status: inventory done (static trace at `dev/next-generation` `0c5535e`, 2026-11-30); runtime check done headlessly (2026-11-30).**
Every row was traced from the widget to its `Message`, then its `update` handler, then where the effect is consumed. Rows marked *(spot-checked)* were re-verified by hand against the source.

**Runtime check (`tests/gui_headless.rs`, 2026-11-30).** The real app (database, backend actor, engine) under a temporary `HOME`, driven through its widget tree with synthetic mouse and keyboard events and drawn by iced's software renderer at the default 900x600 window. Screenshots: `target/tmp/gui-headless/`. It runs in `cargo test` on unix. It does not reach the OS window, native dialogs (rfd: Browse..., the AUD-14 database prompt) or other applications; those still need a person or a session with screen access, because this session has no Accessibility or Screen Recording permission and no computer-use tools.

## Control matrix after the redesign (redesign mission M7, 2026-12-01)

Every interactive control in the current UI, with the message it sends and how it is verified.

**Visual polish (2026-12-02):** every control below kept its message and its label, apart from three label changes: the Advanced options toggle lost its ▸/▾ characters (it has a chevron icon now), Browse... became Browse…, and Refreshing... became Refreshing…. Buttons now carry icons. Two rows were added: the preview card's thumbnail and the torrent card. Details: [VISUAL_POLISH.md](VISUAL_POLISH.md).

**Verified by:**
- **H:** driven in `tests/gui_headless.rs`, with its effect checked: screen, events, files or the saved setting.
- **U:** unit tests only.
- **Person:** needs the real OS: native dialogs, other apps, the system clipboard.
- **Net:** needs a live service, which tests never contact.
- **Not exercised:** none of the above, with the reason.

| Screen | Control | Message | Verified by |
|---|---|---|---|
| Sidebar | New Download, Queue N, History, Settings | `SwitchTo*` | H |
| New Download | Link field, Enter | `UrlInputChanged`, `DownloadButtonPressed` | H |
| New Download | Clear | `ClearUrlInput` | H |
| New Download | Paste | `PasteFromClipboard` | Person (system clipboard) |
| New Download | Download / Checking… / Starting… | `DownloadButtonPressed` | H (check, then start; files compared) |
| New Download | Quality, Format pickers (Ready card) | `QualityChanged`, `OutputFormatChanged` | Shown in H. Choosing not exercised: the stand-in extractor offers one format |
| New Download | Save to › Change… | `BrowseDownloadLocation` | Person (folder dialog) |
| New Download | Advanced options (chevron) | `ToggleAdvancedOptions` | H |
| New Download | Connections for this file | `SegmentsChanged`, `ApplyLimits` | Not exercised here; same messages as Settings › Advanced (H) |
| New Download | Ignore certificate errors (this download only) | `InsecureTlsToggled` | H (read back from `events.jsonl`) |
| New Download | Thumbnail on the preview card (not a control) | `ThumbnailLoaded` | H (stand-in page with a local PNG; a page without one shows the placeholder); real YouTube in the opt-in `real_youtube_preview` test |
| New Download | Torrent card (magnet link): Download disabled | none sent | H (pressing Download sends nothing) |
| New Download | Failure card: Try Again | `DownloadButtonPressed` | H (checks again) |
| New Download | Failure card: Sign-in settings | `OpenSignInSettings` | H (opens Privacy) |
| New Download | Failure card: Details / Hide details | `ToggleErrorDetails` | H (opens and folds) |
| New Download | Clipboard banner: Check it / No thanks | `ConfirmDetectedUrl`, `DismissDetectedUrl` | Person (the watcher reads the real clipboard; the test never runs it) |
| New Download | Rustloader update banner: Download Update | `DownloadUpdate` | U (`update_target`: the file per platform, hostile addresses refused); pressed once in the real window against mocked metadata (`examples/update_shots.rs`: `/usr/bin/open` on the `.dmg` address) |
| New Download | Rustloader update banner: Later | `DismissUpdateBanner` | H (hidden; a later check offers it again) |
| New Download | Compatibility banner: Update Now, Try Again | `InstallEngineUpdate` | Net. U end to end against local signed releases; the real release once (ignored test, run 2026-12-02) |
| New Download | Compatibility banner: Later, OK | `DismissEngineBanner` | H (Later) |
| Queue | Resume All | `ResumeAll` | H (also restarts failed downloads, as before) |
| Queue | Clear Completed | `ClearAllCompleted` | H (failed ones stay) |
| Queue | New Download (empty Queue) | `SwitchToMain` | Not exercised: the test's Queue is never empty |
| Queue row | Pause, Resume, Cancel | `PauseDownload`, `ResumeDownload`, `CancelDownload` | H (status events; the row leaves on Cancel) |
| Queue row | Restart (stalled) | `RestartStalled` | Not exercised: needs a real stall. Stall detection is U |
| Queue row | Open File, Show in Folder | `OpenFile`, `OpenDownloadFolder` | Person (opens apps). A missing folder is reported: H through History |
| Queue row | Remove | `RemoveCompleted` | Not exercised directly; Clear Completed (H) removes the same way |
| Queue row (failed) | Retry | `RetryDownload` | H (runs again) |
| Queue row (failed) | Start Over (advanced) | `ResetTask` | H (back on New Download, link checked; UI-14) |
| Queue row (failed) | Sign-in settings | `OpenSignInSettings` | Same message as the failure card (H) |
| Queue row (failed) | Details / Hide details | `ToggleTaskDetails` | H (opens and folds) |
| History | Refresh | `RefreshHistory` | H (reloads) |
| History row | Show in Folder | `OpenHistoryFolder` | H for a missing folder (reported, nothing opened); Person otherwise |
| History row | Remove | `RemoveFromHistory` | H |
| Settings | Tabs: General … Advanced | `SettingsSectionSelected` | H (all six, fit at 900x600 in Dark and Light) |
| Settings | Save Settings | `SaveSettings` | H (values read back from the database) |
| General | Video quality | `QualityChanged` | H (saved as `720`) |
| General | Show advanced options | `ToggleAdvancedOptions` | H |
| Downloads | Save downloads to | `DownloadLocationChanged` | H (UI-03) |
| Downloads | Browse… | `BrowseDownloadLocation` | Person (folder dialog) |
| Downloads | Max concurrent downloads | `MaxConcurrentChanged`, `ApplyLimits` | H (UI-02) |
| Appearance | Dark, Light | `AppearanceChanged` | H (pixels, saved) |
| Updates | Check Now (Rustloader and download compatibility) | `CheckForUpdatesNow` | Net. Results U against local servers, and H with results handed in |
| Updates | View Update | `OpenUpdateDownloadPage` | Person (browser) |
| Updates | Skip This Version | `SkipUpdateVersion` | H (works after Later; saved; not offered again) |
| Updates | Check for updates on launch | `CheckUpdatesToggled` | H (saved `false`) |
| Updates | Update Now, Try Again (download compatibility) | `InstallEngineUpdate` | Net. U end to end against local signed releases; the real release once (ignored test) |
| Advanced › Diagnostics | Use the included version | `UseIncludedEngine` | H |
| Privacy | Offer to download links I copy | `ClipboardMonitoringToggled` | H (saved `true`) |
| Privacy | Sign in through a browser | `CookiesFromBrowserChanged` | Not exercised: no browsers in the test's home, so only None |
| Advanced | Connections per download | `SegmentsChanged`, `ApplyLimits` | H (saved) |
| Advanced | Browser integration (local bridge) | `BrowserBridgeToggled` | Not exercised: the test doesn't run the bridge's listener |
| Advanced | Copy (token), Pair | `CopyBridgeToken`, `ArmBridgePairing` | Copy: Person (clipboard). Pair: not exercised |
| Advanced | Run diagnostics | `RunDiagnostics` | H (against the stand-in yt-dlp) |
| Advanced | Copy (diagnostics) | `CopyDiagnostics` | Person (clipboard) |

**Totals.** 51 rows: 31 H, 8 Person, 3 Net (results checked as above), 6 not exercised, and 3 mixed (the Ready card's pickers, the failed row's Sign-in settings, Copy token / Pair). History's Show in Folder counts as H only for a missing folder.
- The tests never touch the network, the system clipboard or a browser. Those controls are left to a person.
- The native window has still not been seen by anyone in this program; that needs the owner (see the handoff).

**Defect found by M7:**
- **UI-14: FIXED.** Start Over removed a failed download and never re-added it. Since M2, a check result not meant for New Download's card is discarded, and Start Over still relied on the old automatic start. Start Over now puts the link back on New Download and checks it. The test failed with the old code.

## New Download redesign (redesign mission M2/M3, 2026-12-01)

The main screen is now **New Download**: one field ("Paste a link here"), Clear, Paste, Download. The first press of Download (or Enter) checks the link; a card then shows what it is:
- **Ready:** title; "domain · duration", or "Direct file · host"; Quality (heights the video really has) and Format, shown only for media; Save to with Change…; a folded "Advanced options" (connections for direct files, and the one-download "Ignore certificate errors" opt-in). The second press starts it.
- **Failed:** a short message for the cause, one action (Try Again, or Sign-in settings for sign-in and age gates) and a Details toggle with the cleaned raw error (no query strings, no "use a VPN" advice, at most 400 characters). The link stays in the field. The status line never shows raw extractor text.

Downloads moved to a **Queue** screen (sidebar "Queue  N"). "Advanced options" open or folded is remembered (`show_advanced_options` setting).

Verified headlessly (`tests/gui_headless.rs`):
- the two-step flow;
- the failure card and Details;
- a direct file shows no media choices;
- with a 320-character unbroken link and its error in Details, at 900x600, 1280x800 and 1440x900 no text is cut off by its container and no two texts are drawn over each other, and Download stays reachable;
- a link entered while another is being checked is checked next;
- the certificate opt-in reaches the queued task only from the card it was ticked on (read from `events.jsonl`): Clear or folding Advanced ends it.

Each of these checks was shown to fail with its fix removed.

**Defects found by these checks, fixed:**
- **UI-10: FIXED.** iced_tiny_skia 0.12.1 ignores text clip bounds (`backend.rs`: "TODO: Support text clip bounds"); iced_wgpu applies them. So on the software fallback renderer (used when wgpu can't start), an unfocused field's long text was drawn over the buttons beside it. Both the New Download field and Settings › Download Location are now drawn in a clip layer (`src/gui/components/clip.rs`).
- **UI-11: FIXED.** Details could not wrap a long link (iced 0.12 wraps only between words). It ran about 1,900 px wide. Long runs now get zero-width break opportunities.
- **UI-12: FIXED.** The status line showed raw extractor errors ("Error: Failed to extract video info: ERROR: [generic] …").

**Open:**
- **UI-13.** An unrelated backend `Error`, or a `DownloadFailed` for a task the list doesn't show, can end a pending start, so its card shows Failed while that download proceeds. A second press would queue it twice. This needs errors tied to a request; it predates the redesign (UI-04).
- The Queue rows still show raw error text; that is the Queue redesign (M6).

## Settings, Queue and History redesign (redesign mission M6 with M4, 2026-12-01)

**Settings** has five sections, one shown at a time, chosen from tabs. The tabs and Save Settings stay in view; the section scrolls. Every earlier control is kept, with the same message and the same note on when it applies.
- **General:** Video quality; Show advanced options.
- **Downloads:** Save downloads to and Browse...; Max concurrent downloads.
- **Updates:** Check for updates on launch.
- **Privacy:** Copied links (clipboard); Sign in through a browser (cookies picker, None by default).
- **Advanced:** Connections per download; Browser extension (local bridge, token, Pair).

"← Back" is gone from Settings and History; the sidebar navigates. A sign-in failure's "Sign-in settings" opens Privacy.

**Simple and Advanced (M4):** one remembered preference, "Show advanced options". It is set from Settings › General or from New Download's Advanced fold. It controls New Download's extra choices and whether failed Queue rows offer Start Over.

**One set of messages:** Queue and History rows use the same causes and messages as New Download (`ErrorKind`). The older `FailureCategory`, whose hints mentioned cookies and VPNs, is removed. New causes come from the engine's own wording:
- not enough disk space;
- a web page instead of the file;
- a busy site (429 or 5xx);
- 404/410, which reads as unavailable.

A failed row shows the short cause, one action (Retry where it can help, or Sign-in settings) and Remove, plus Details for the raw error. It shows no progress bar or speed. The bar's idle caption says "Waiting to start" for a queued download (it used to say "Paused").

Verified headlessly:
- every Settings section at 900x600 with no text cut off and none drawn over other text;
- History the same;
- a download that fails once queued (the test server 404s after the link check): short cause, no "404" until Details, no Retry, no progress;
- Start Over offered with advanced options on, and gone once Settings › General turns them off.

Each of the Queue checks was shown to fail with its fix removed. Two checks first passed vacuously and were corrected.

**Appearance (2026-12-01):** Settings › Appearance offers Dark and Light. The choice applies at once and is saved immediately (`appearance` setting).
- The colours are now two palettes in `theme.rs`, from `design-system/tokens/colors.css` (`:root` and `[data-theme="light"]`). Every style reads the active one when it draws.
- A unit test checks both palettes against the tokens. It also checks every colour drawn as text against the window and card backgrounds: 4.5:1 for body text, 3:1 for labels and status words.
- That check moved Light's status text (success, warning) to the token file's light -400 values; the -500s are under 3:1 on white. It also moved live speeds from amber-500 (2.4:1, the token's data-hot) to the light warning-400 (3.3:1), a deliberate deviation for the design owner to confirm.
- Headlessly checked: the window repaints when Light is chosen (pixel check); every Settings section, New Download, Queue and History have no text cut off or drawn over other text in Light; the choice is saved (read back from the database).
- Found by the Light check: iced_tiny_skia 0.12.1 draws a quad's shadow without the clip mask, so a scrolled card's shadow showed as a grey band below the Queue (invisible in Dark). Cards no longer have a shadow; a pixel check guards it and failed with the shadow put back.
- Not offered: "Match system". iced 0.12 has no way to read the OS appearance.

The inventory below is the static trace from before the redesign (rows 4–11 and 14–15 describe the old main page).

**Defects found** (IDs used in the backlog):

Status on `dev/next-generation` (2026-11-30):
- **UI-01: FIXED, VERIFIED (headless).** "Ready", "Download completed" and "Settings saved" are drawn at the bottom of the page.
- **UI-02: FIXED, VERIFIED (headless).** Dragging Max concurrent downloads from 5 to 1 and releasing sends `ApplyLimits`; the queue logs `max_concurrent=1`. With two slow downloads queued, the second waits; dragging to 2 starts it while the first is still running.
- **UI-03: FIXED, VERIFIED (headless).** A folder typed into Download Location and saved receives the next download in `<folder>/Rustloader/...`.
- **UI-05: FIXED, VERIFIED (headless).** Enter in the URL field starts the download, and the file arrives intact.
- **UI-06: FIXED, VERIFIED (headless).** Show in Folder for a deleted folder reports it in the status line.
- **UI-04: FIXED, VERIFIED (headless).** The URL stays in the field until the download is queued; a start that fails after extraction leaves it there and re-enables Download (stub yt-dlp in `tests/gui_headless.rs`).
- **UI-07: FIXED (found by the runtime check).** At 900x600 the Downloads page gave the download list no height: no download was visible, and the certificate checkbox label was laid out 3.7 px tall and not drawn. The page now scrolls as one.
- **UI-08: FIXED (found by the runtime check).** History showed "Unknown size" for direct downloads; a completed record now takes the file's size.
- **UI-09: FIXED (found by the runtime check).** Opening a missing path showed the launcher's exit status; it now says the path no longer exists and launches nothing.
- **UI-10: FIXED 2026-12-01** (see the redesign section above): a renderer difference, real on the software fallback renderer.

| ID | Control(s) | Problem | Evidence | Related |
|---|---|---|---|---|
| UI-01 | every handler that reports through `status_message` | The status line is never drawn, so many errors and confirmations are invisible: a failed Save Settings, failures after extraction (format selection, add-task), paste and token-copy results, history removal errors, refused commands. *(spot-checked)* | `main_view.rs:15` takes `_status_message` and ignores it; no other view reads it | AUD-27 |
| UI-02 | Max concurrent downloads, Segments (main and Settings), cookies picker | Values are read only when the backend starts. They take effect only after Save Settings and a restart, and the UI doesn't say so. The main view's Segments slider has no Save at all. *(spot-checked: `manager.rs:32,91,647`; no settings command in `BackendCommand`)* | `actor.rs:100,134`; `messages.rs` | AUD-04 |
| UI-03 | Download Location field and Browse… | Downloads land in the chosen folder, then the organizer moves them into `<OS Downloads>/Rustloader/Videos/<tier>/<YYYY-MM>/`, whatever folder was chosen. They stay in the chosen folder only when that move fails, for example on another volume. *(spot-checked)* | `actor.rs:116` `OrganizationSettings::default()`; `organizer.rs:99` base `get_downloads_dir().join("Rustloader")`; `manager.rs:923-952` | new |
| UI-04 | Download (and the clipboard banner's Download, and Reset) | A failure after extraction leaves no visible trace: the URL field is already cleared and the error goes to the unrendered status line. | `app.rs:717`; `actor.rs:327,341,365-372` | UI-01 |
| UI-05 | URL field | Enter does nothing (no `on_submit`). | grep `on_submit` in `src/gui`: 0 hits | — |
| UI-06 | Open File, Show in Folder (both), update-banner Download | `open::that` errors are discarded silently. | `app.rs:997,1003,1021,1099,1338` | UI-01 |

Unreachable code noticed: the `"Worst Available"` quality arm (`app.rs:1155`; no picker offers it); the `"Pausing..."`/`"Resuming..."`/`"Cancelling..."` row branches (`download_item.rs:27,64,112`; nothing produces those statuses); `BackendCommand::Shutdown` (handled at `actor.rs:256`, never sent). The backend's Pause/Resume/Cancel/Remove/ClearCompleted/ResumeAll arms drop their `Result` without logging (`actor.rs:237-255`).

**No dead controls:** every control changes something; the problems above are partial effects or missing feedback.

## Inventory

`a` = GUI state only, `b` = a `BackendCommand`, `c` = saved to the database (most settings only when Save Settings is pressed, `app.rs:1381`).

| # | Widget | Label | Message → handler | Reaches | Consumer | Verdict |
|---|---|---|---|---|---|---|
| 1–3 | `app.rs:1576-1608` | Downloads / History / Settings | `SwitchTo*` → `app.rs:1026,1036,1031` | a (History also reloads from the DB) | `operations.rs:61` | WORKS |
| 4 | `url_input.rs:19-20` | "Paste video URL here..." | `UrlInputChanged` → `app.rs:639` | a | `app.rs:646-650` | WORKS (UI-05) |
| 5 | `url_input.rs:30-31` | Paste | `PasteFromClipboard` → `app.rs:663` | a | — | WORKS (errors: UI-01) |
| 6 | `url_input.rs:37-38` | Clear | `ClearUrlInput` → `app.rs:679` | a | — | WORKS |
| 7 | `main_view.rs:43-55` | Download / Extracting... | `DownloadButtonPressed` → `app.rs:645` | b `ExtractInfo`, then `StartDownload` | `actor.rs:216-236,264,308` | PARTIAL (UI-04) |
| 8 | `main_view.rs:67-76` | Quality | `QualityChanged` → `app.rs:1149` | a; c via Save | `app.rs:736` → `actor.rs:320,464-497` → yt-dlp `-f` | WORKS |
| 9 | `main_view.rs:92-99` | Format | `OutputFormatChanged` → `app.rs:1161` | a; c via Save | `actor.rs:360,530` → `manager.rs:792,895` | WORKS (saved only through Settings › Save, which has no Format picker) |
| 10 | `main_view.rs:121` | Segments | `SegmentsChanged` → `app.rs:1144` | a; c via Save | at launch only: `actor.rs:100` | PARTIAL (UI-02) |
| 11 | `main_view.rs:147-151` | Ignore certificate errors (unsafe, next download only) | `InsecureTlsToggled` → `app.rs:1168` | a (not saved, by design) | `app.rs:745-747` → `manager.rs:830-835` → `engine.rs:510-524` | WORKS (not reset when extraction fails, `app.rs:763-766`) |
| 12 | `main_view.rs:195-196` | Resume All | `ResumeAll` → `app.rs:923` | b | `manager.rs:452-478` | WORKS |
| 13 | `main_view.rs:199-200` | Clear Completed | `ClearAllCompleted` → `app.rs:917` | a + b | `manager.rs:440-449` | WORKS |
| 14–15 | `main_view.rs:241-250` | clipboard banner Download / Dismiss | `ConfirmDetectedUrl` / `DismissDetectedUrl` → `app.rs:1301,1317` | b / a | as #7 | WORKS (UI-04) |
| 16–18 | `main_view.rs:282-293` | update banner Download / Skip this version / Dismiss | `app.rs:1334,1348,1343` | OS browser / a + DB / a | read at launch `app.rs:526-530` | WORKS (UI-06) |
| 19 | `download_item.rs:36-37` | Restart (stalled rows) | `RestartStalled` → `app.rs:975` | b Pause + Resume | `manager.rs:284-377` | WORKS |
| 20 | `download_item.rs:40-118` | Cancel | `CancelDownload` → `app.rs:904` | a + b | `manager.rs:380-420` | WORKS |
| 21–22 | `download_item.rs:50-66` | Pause / Resume | `app.rs:894,899` | b | `manager.rs:284-377` | WORKS |
| 23–24 | `download_item.rs:78-83` | Open File / Show in Folder | `app.rs:988,1010` | OS | `actor.rs:592-596`, `manager.rs:931` | WORKS (UI-06) |
| 25 | `download_item.rs:88-107` | Remove | `RemoveCompleted` → `app.rs:911` | a + b | `manager.rs:482-520` (file kept) | WORKS |
| 26 | `download_item.rs:96-97` | Retry | `RetryDownload` → `app.rs:928` | b Resume | `manager.rs:343-347` | WORKS |
| 27 | `download_item.rs:100-101` | Reset | `ResetTask` → `app.rs:941` | b Cancel + Remove + ExtractInfo | as #7 | WORKS at the time (uses the current quality/format; UI-04). Broken by the redesign, fixed as Start Over: UI-14 |
| 28 | `download_item.rs:197-198` | Dismiss (error) | `DismissError` → `app.rs:967` | a | `download_item.rs:170` | WORKS |
| 29–30 | `history_view.rs:23-46` | ← Back / Refresh | `app.rs:1026,1044` | a / DB read | `operations.rs:61` | WORKS |
| 31–32 | `history_item.rs:103-110` | Show in Folder / Remove | `app.rs:1092,1064` | OS / DB delete (record only) | `operations.rs:90-98` | WORKS (UI-01, UI-06) |
| 33 | `settings_view.rs:28-29` | ← Back | `SwitchToMain` | a (unsaved edits kept) | — | WORKS |
| 34–35 | `settings_view.rs:50-59` | Download Location / Browse... | `app.rs:1105,1111,1129` | a; c via Save | `app.rs:701-714` | PARTIAL (UI-03) |
| 36 | `settings_view.rs:92-94` | Max concurrent downloads | `MaxConcurrentChanged` → `app.rs:1139` | a; c via Save | at launch only: `actor.rs:134` → `manager.rs:91` | PARTIAL (UI-02) |
| 37 | `settings_view.rs:110-112` | Segments per download | as #10 | as #10 | as #10 | PARTIAL (UI-02) |
| 38 | `settings_view.rs:140-142` | Quality | as #8 | as #8 | as #8 | WORKS |
| 39 | `settings_view.rs:176-182` | Cookies ("Applies on next launch.") | `CookiesFromBrowserChanged` → `app.rs:1173` | a; c via Save | at launch: `actor.rs:78-85,111` → `ytdlp.rs:206` | WORKS as labelled (also needs Save; UI-02) |
| 40 | `settings_view.rs:205-209` | Detect copied URLs | `ClipboardMonitoringToggled` → `app.rs:1178` | a; c via Save | `app.rs:1284,1503-1507` | WORKS |
| 41 | `settings_view.rs:232-236` | Check for updates on launch | `CheckUpdatesToggled` → `app.rs:1374` | a; c via Save | `update_check.rs:73` at launch | WORKS |
| 42 | `settings_view.rs:284-288` | Browser integration (local bridge) | `BrowserBridgeToggled` → `app.rs:1192` | a; c via Save | `app.rs:1512-1518` | WORKS |
| 43–44 | `settings_view.rs:332-339` | Copy (token) / Pair | `app.rs:1229,1241` | OS clipboard / pairing state | `app.rs:451,1523-1530` | WORKS (Copy feedback: UI-01) |
| 45 | `settings_view.rs:360-361` | Save Settings | `SaveSettings` → `app.rs:1381,1426` | c | — | PARTIAL (UI-02; a failure looks like a dead button: UI-01) |

There are no keyboard shortcuts, drag-and-drop or window-event handlers (grep for `keyboard`, `window::Event`, `FileDropped`, `events_with`, `event::listen` in `src/gui` and `src/main.rs`: 0 hits).
