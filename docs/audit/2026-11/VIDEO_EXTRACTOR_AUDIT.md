# Video and audio extraction audit

## Architecture

- **Extraction is yt-dlp's CLI**, spawned as an external process (`extractor/ytdlp.rs`). There are no working native extractors; `native/youtube.rs` is an unregistered stub (B-GUI-001).
- **Downloads** go through yt-dlp for streams (HLS/DASH), DASH-split video+audio, any output-format conversion, and direct URLs the native probe rejects. ffmpeg/ffprobe do merging and remuxing.
- **The macOS `.dmg` bundles** yt-dlp (onedir build), ffmpeg/ffprobe and Deno (the JS runtime YouTube's n-challenge needs). The bare Windows/Linux/macOS archives rely on whatever is on `PATH`.
- **Process safety:** every extraction is bounded at 60 s with a kill (I-1). Since #77 the download child is killed on pause/cancel. Production code never goes through a shell: every argument is an argv element (`cmd.args(&args)`), so a URL or title cannot inject a command. The only `sh -c` in `src/` is inside a unix test.

## Verified end-to-end (release build, 2026-11-28)

Only public or official test content was used. Outputs were checked with `ffprobe`.

| Source | Result | Output |
|---|---|---|
| YouTube — "Me at the zoo" (`jNQXAC9IVRw`, public) | ✅ 9 s | `Me at the zoo.webm`, AV1 320×240 + Opus, 19.03 s |
| Apple HLS test stream (`bipbop_4x3_variant.m3u8`) | ✅ 195 s | `.mp4`, H.264 960×720 + AAC, 1800 s |
| Direct 200 MiB file (local server) | ✅ | native segmented engine, sha256 matches |

Earlier sessions also verified TikTok and Facebook downloads (B-GUI-003/004 acceptance).

## Support classification

| Source | Status |
|---|---|
| YouTube | **Verified working** (above), plus quality caps 480/720/1080 verified by ffprobe in B-GUI-003/004 |
| Direct HLS | **Verified working** |
| Direct HTTP media | **Verified working** |
| TikTok, Facebook | Verified in an earlier session (July); not re-run today |
| Vimeo, Dailymotion, SoundCloud | **Extractor available, untested today** — yt-dlp lists extractors; listing is not support |
| Sites behind sign-in | **Need authorised cookies** (browser cookies or cookies file, I-7) |
| DRM-protected streams | **Out of scope by policy** — not attempted |

## Features

| Feature | GUI | CLI |
|---|---|---|
| Quality cap | Best / 1080 / 720 / 480 | `-q` |
| Output format | Original, MP4/WebM/MKV (remux), MP3/M4A/Opus/FLAC/WAV | `-f mp4\|mp3` |
| Playlists | Single video from a `watch?v=…&list=…` URL; a pure playlist URL gives a clear "this is a playlist" message (#88) | `--playlist` |
| Subtitles | **None** — no option in `src/gui` | `--subs` |
| Clip sections | none | `-s` / `-e` |

## Findings

- **AUD-07 (P3) — CLI `-f mp4` saves `.webm`.** Reproduced today ("Me at the zoo" became `.webm` with the default `mp4`). The CLI does not request a remux the way the GUI's MP4 choice does. Fix: map CLI `mp4` to `--remux-video mp4` (the B-GUI-005 mechanism).
- **PERF-1 (P2) — every direct-file download first runs yt-dlp** for a title (2.27 s measured). See `PERFORMANCE_BASELINE.md`.
- **Missing in the GUI:** subtitles and a real playlist view. Competitors with video support expose both.
- **yt-dlp advisories:** seven since 2025-07 (GitHub security advisories, fetched today). The yt-dlp bundled in the shipped v0.11.0 `.dmg` is **2026.07.04**, which is at or above every patched version, so the shipped bundle is not affected. Bare-binary users get whatever yt-dlp they installed; the startup check warns only on age, not on known-vulnerable versions.
- **The bundled yt-dlp ages in place.** Upstream is at 2026.11.23. There is no in-app updater, and the `.dmg` build script caches tool downloads (B-REL-001 #4). YouTube breakage is a matter of time; each fix needs a new Rustloader release.
