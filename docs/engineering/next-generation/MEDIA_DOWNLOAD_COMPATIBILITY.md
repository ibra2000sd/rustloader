# Media download compatibility

**Status: M1 done (2026-12-01), merged into `dev/next-generation` at `c02bc27`.** Root causes for the YouTube and Vimeo failures in the owner's screenshots are established below. The error wording was refined in M2/M3 (`classify_error`, checked against yt-dlp 2026.11.23's own messages).

Scope: compatibility matrix from authorized tests only; format/quality/subtitle/playlist selection; extractor update strategy with integrity checks.

## Setup on this Mac (OBSERVED 2026-12-01)

- Installed app: `/Applications/Rustloader.app` v0.11.0, built 2026-07-07. Bundles yt-dlp **2026.07.04** (official onedir build, with `yt_dlp_ejs` 0.8.0 and curl_cffi), deno 2.9.1, ffmpeg and ffprobe 8.1.2.
- Its saved settings (`rustloader.db`, read-only query) include `cookies_from_browser = chrome`, so every app extraction uses Chrome's cookies.
- Dev builds (`cargo run`) take yt-dlp from `PATH`: `/Library/Frameworks/Python.framework/Versions/3.12/bin/yt-dlp` **2026.06.09**, then `/usr/local/bin/yt-dlp` 2025.02.19.
- Newest yt-dlp: **2026.11.23** (published 2026-11-23). yt-dlp-ejs: 0.8.0.

## YouTube — root cause (OBSERVED)

1. The bundled yt-dlp 2026.07.04 can no longer solve YouTube's JavaScript challenges: with a Finder-like `PATH` (bundle dir + `/usr/bin:/bin:/usr/sbin:/sbin`), its solver fails inside the bundled deno (`TypeError: a.addOnDisposeCa…`), and yt-dlp reports "Signature solving failed" and "n challenge solving failed: Some formats may be missing". yt-dlp 2026.11.23 solves the same challenges with the same deno and finds 49 formats instead of 31.
2. Through Rustloader's own CLI (`rustloader <url> -q 480 -f mp4`, release build, Finder-like PATH, bundled deno/ffmpeg), `dQw4w9WgXcQ` **fails** on 2026.07.04 with `ERROR: unable to download video data: HTTP Error 403: Forbidden`, and **succeeds** on 2026.11.23 (both the pip build and the official `yt-dlp_macos` onedir build): an MP4 with 480p AV1 video and Opus audio, 213.05 s, checked with ffprobe.
3. Why it went stale: `scripts/build-macos-app.sh` downloaded `releases/latest` once, cached it for good, and verified nothing. Fixed: the script now pins a version and its SHA-256 (from the release's `SHA2-256SUMS`), refuses a mismatch, and re-fetches when the pin changes. GPG verification of `SHA2-256SUMS.sig` was not possible here (no gpg installed).
4. INFERRED, not tested: the screenshot's "No downloadable formats were found" appears at extraction. With Chrome cookies, yt-dlp uses signed-in YouTube clients whose formats need the challenges solved, so a failed solve can leave nothing. Testing it needs the owner's Chrome cookies, which were not used without permission.

## Vimeo — root cause (OBSERVED + DOCUMENTED)

- Every Vimeo video tested fails without sign-in, with every yt-dlp version: the screenshot's `722109655`, Vimeo's own staff video `76979871`, and `1084537`. yt-dlp 2026.07.04 and 2026.06.09: `Unable to download macos API JSON: HTTP Error 401: Unauthorized`. yt-dlp 2026.11.23 (with impersonation available): `The web client only works when logged-in`.
- Cause, documented by yt-dlp: Vimeo began returning 401 for the cached `ios`/`macos` API tokens (yt-dlp #17290, 2026-07-23); 2026.08.19 removed those clients, and the remaining web client needs an account.
- Rustloader's part: the error matched no rule and was shown as "Unable to process this URL. Please try a different video" (reproduced by a unit test). It is now reported as a sign-in requirement, with where to choose a browser's sign-in. Whether Vimeo then works with a signed-in browser is NOT TESTED (owner credentials).

## Compatibility matrix (2026-12-01)

Live-site results come from this Mac and its network on this date; they can change without any Rustloader change. Deterministic coverage (loopback servers, stub yt-dlp) is in `cargo test` and `tools/local-ci/run.sh --e2e`.

| Source | yt-dlp | Extraction | Download through Rustloader | File check | Notes |
|---|---|---|---|---|---|
| YouTube `jNQXAC9IVRw` (19 s) | 2026.07.04 | OK, 11 formats | OK | WebM, video + audio, 19.02 s | |
| YouTube `jNQXAC9IVRw` | 2026.11.23 | OK, 25 formats | OK | same | |
| YouTube `dQw4w9WgXcQ`, 480p, MP4 | 2026.07.04 | OK with solver failures, 31 formats | **FAIL** (HTTP 403) | none | stale extractor |
| YouTube `dQw4w9WgXcQ`, 480p, MP4 | 2026.11.23 | OK, 49 formats | OK | MP4, AV1 480p + Opus, 213.05 s | before the MP4 fix below |
| YouTube `jNQXAC9IVRw`, 480p, MP4 (bundle, Finder `PATH`) | 2026.11.23 | OK | OK | before the fix: AV1 + Opus, 19.01 s, which AVFoundation refused; after: H.264 + AAC, 19.06 s, which AVFoundation accepted | MP4 fix, 2026-12-01 |
| Vimeo `722109655`, `76979871`, `1084537` | all | FAIL (sign-in required) | not attempted | none | platform change (#17290) |
| Vimeo `56015672` (yt-dlp test video) | all | FAIL (HTTP 404) | — | — | removed |
| YouTube `BaW_jenozKc` (yt-dlp test video) | all | FAIL ("unavailable") | — | — | removed |
| Direct MP4, loopback | n/a | probe | OK | byte-identical | `tests/gui_headless.rs`, local CI |

**Rebuilt app bundle (2026-12-01, `scripts/build-macos-app.sh` on `fix/m1-media-compat`):** `dist/Rustloader.app` bundles yt-dlp 2026.11.23 (pinned, SHA-256 verified), deno 2.9.8 and ffmpeg 9.1. Run from its own executable with only Finder's `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`): it found its bundled yt-dlp, `dQw4w9WgXcQ` at 480p MP4 downloaded in 22 s (AV1 + Opus, 213.05 s, ffprobe), and Vimeo `722109655` ended with the new sign-in message. deno and ffmpeg are still fetched unpinned and unverified (follow-up). The bundle was not installed over `/Applications/Rustloader.app`.

**MP4 plays on a Mac (fixed 2026-12-01).** Observed on this Intel Mac (macOS 13.7.8):
- An "MP4" from YouTube held AV1 video and Opus audio. Apple's media framework (`avconvert`, AVFoundation) refused it with "invalid configuration".
- The same clip re-encoded to H.264/AAC converted fine.
- MP4 output now prefers H.264 video and AAC audio, and falls back to the old choice when a site has none:
  - GUI: `select_format` keeps only H.264 video when the site offers it;
  - queue fallback: `+bestaudio[acodec^=mp4a]` first;
  - CLI: `[vcodec^=avc1]` and `[acodec^=mp4a]` first.
- After the change the same download was H.264 + AAC, and AVFoundation accepted it.
- MKV, WebM and "Best" keep the sharpest format.

NOT TESTED yet: HLS and DASH live streams, audio-only (`-f mp3`), playlists, private and age-restricted videos, Vimeo with a signed-in browser, YouTube with the owner's cookies, live rate limiting.
