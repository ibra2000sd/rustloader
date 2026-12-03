# GUI and UX audit

**Method:** code reading on `0e3d23c`, plus the GUI fixes merged this cycle. **The GUI was not exercised by hand today**, so the findings here are about what the code does and does not do, not about visual quality.

## What exists

- **Three views:**
  - Main: URL input, quality and format pickers, active downloads.
  - History.
  - Settings.
- **Download rows:** progress, speed and ETA, plus a **Stalled** state with a Restart button (reachable since #85). Completed rows have Open File and Open Folder.
- **Design system:** a dark theme with a copper accent, the Geist and Geist Mono fonts (F-GUI-002), and a merged titlebar on macOS.
- **Opt-in features:** clipboard URL detection, browser bridge, and a launch-time update banner (notify only).
- **Error honesty, this cycle:**
  - a refused command is now shown (#90);
  - age gates are no longer reported as "private" (#96);
  - the folder picker no longer freezes the app (#98);
  - a task paused before a restart comes back visible and usable (#89).

## Findings

| ID | Finding | Effect on the user |
|---|---|---|
| AUD-04 | The concurrency and segment sliders apply only after a restart, without saying so | "I changed it and nothing happened" |
| AUD-09 | Resuming a download paused for more than 30 s shows "Stalled" at once | A false alarm right after the user's own action |
| AUD-17 | No localisation, no RTL; Arabic typed into the URL or path fields can render as tofu (B-GUI-002) | Arabic-speaking users get an English-only, left-to-right app |
| AUD-19 | No tray; closing the window ends downloads and the bridge | Users must keep the window open |
| AUD-22 | No keyboard shortcuts, not even paste-and-download or Delete | Slower power use; weaker accessibility |
| AUD-25 | Open File / Open Folder fail silently | A dead button when the file was moved |
| AUD-27 | The status line is never drawn; the main view ignores the status message | "Settings saved", save failures and startup dependency warnings are invisible |
| — | No drag-and-drop of a URL or link onto the window | Table stakes in IDM and FDM |
| — | Dark theme only; no light or system-follow mode | Minor |
| — | No subtitles or playlist selection in the GUI (CLI only) | Users must drop to the CLI |
| — | No completion notification | Users must watch the window |
| — | Accessibility not assessed | iced 0.12 has limited screen-reader support (to verify on the upgrade) |

## Recommendations

1. **Quick wins (S each):** AUD-04 labels or live update, AUD-09, AUD-25, Cmd/Ctrl+V-and-Enter, and a completion notification.
2. **Tray / background mode (AUD-19)**, so the bridge and the queue outlive the window.
3. **Plan i18n with Arabic and RTL first** alongside the iced 0.14 upgrade (AUD-06), since input shaping depends on it.
4. **Subtitles and a playlist picker in the GUI**, reusing the CLI's existing yt-dlp options.
