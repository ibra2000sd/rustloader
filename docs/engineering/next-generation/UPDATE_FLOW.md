# Update flow (redesign mission M5, and the 2026-12-02 update experience)

**Status (2026-12-02):**
- M5a is done: truthful status and diagnostics.
- M5b is done on macOS: updating the video engine (`src/utils/engine_update.rs`). On Windows and Linux the release archives contain only Rustloader, which uses the yt-dlp installed on the system (v0.12.0 was the last release with those archives).
- The update experience is done: plain-language states, a launch check for the download component, Update Now on New Download, and signed checksums (DEC-19).
- After 0.12.0 (2026-12-04, not released): one Rustloader runs per data folder (invariant I-14), and each launch clears what a cut-short install left (see "Known limits").

## The update experience (2026-12-02)

What a person sees, with no component names or versions:

| Where | Rustloader itself (notify only) | Download compatibility (installed in the app, macOS) |
|---|---|---|
| New Download, under the link bar | "Update available. A newer version of Rustloader is available." Buttons: Download Update (the browser downloads the release's file for this platform: the `.dmg` on macOS, the system's archive elsewhere, the release page if there is none). Only `https://github.com/ibra2000sd/rustloader/releases/…` addresses open, judged after parsing, so `../`, a port, a user or another host is refused, Later (hidden until the next check) | Update available: "An update is available to improve download compatibility." Buttons: Update Now, Later. Then Updating… (no buttons), then either Update complete ("It takes effect the next time you open Rustloader", with OK) or "Unable to update: <reason>. Nothing was changed." (Try Again, Later) |
| Settings › Updates | The build ("This is Rustloader 0.11.0 (development build 6a0287a)."); Not checked yet / Checking for updates… / Up to date / Rustloader X is available (and "You skipped this version.") / Unable to check, with Check Now, View Update (the release page) and Skip This Version (also after Later; that version is not offered again) | Not checked yet / Checking for updates… / Up to date / An update is available… (Update Now) / Updating… / Update complete / Unable to update (Try Again after a failed install) |

Behind those words:
- **When checks run.** At launch, both checks run when "Check for updates on launch" is on, which is the default. With it off, nothing is requested. Check Now runs both checks, each at most once a minute. Nothing is retried on its own.
- **Update Now is real.** It downloads, verifies and installs the update beside the included engine (the flow below), and the update is used from the next launch. Rustloader's own update is downloaded by the browser and installed by the person; nothing claims to install it.
- **Seen in the real window** against mocked release metadata (`examples/update_shots.rs`, nothing published): a newer release, the same version (and its `304`), an older one, no connection, a server error, a rate limit, a skipped version, and Download Update pressed for real (it ran `/usr/bin/open` on the release's `.dmg` address).
- **Technical details** live in Settings › Advanced › Diagnostics: which yt-dlp is in use, whether an update is installed, and "Use the included version" (the way back).
- **Development builds** name their commit in the sidebar footer, Settings, Diagnostics and `--version` (`build.rs`, `utils::version`). The bundle's `Info.plist` carries `RustloaderSourceCommit` and `CFBundleGetInfoString`. A development build compares as its `Cargo.toml` version, so the release it grew from (or an older one) is not offered, and a newer official release is.

## Rules from the owner

- Use official release sources, verified checksums or signatures, staging, atomic replacement where supported, and rollback.
- Never run a downloaded binary just because a remote version number is newer. Never overwrite an in-use binary. Don't update from untrusted sources. Don't publish application updates without the owner.
- No "Update Now" that does nothing, and no state the app hasn't verified.

## M5a: what the app says (done)

**Rustloader's own updates stay notify-only.** Installing the app over itself needs signed and notarised releases, which is an owner decision (signing identity, notarisation, Sparkle or similar).

Settings › Updates shows the running version and what the last check found: Not checked yet, Checking…, Up to date (with the time), "Rustloader X is available" with Open release page, or "Couldn't check: <reason>".
- The reasons are: no internet connection; GitHub didn't answer in time; GitHub is limiting update checks; an unexpected answer.
- Check now runs one request, at most once a minute, and nothing is retried.
- A `304` means still up to date: the ETag is saved only after an up-to-date answer.
- The page opened must be one of this project's GitHub release pages.

Settings › Advanced › Diagnostics, on request only, lists the yt-dlp the app uses and the deno, node, ffmpeg and ffprobe found on `PATH`, each with its path and version.
- Each probe is bounded (20 s) and killed on timeout (I-1), and probes run one at a time.
- yt-dlp runs isolated from stray config files.
- The report stays on the machine unless the user copies it.

## M5b: updating the video engine (built)

Facts, checked 2026-12-01:
- The app bundles yt-dlp's official onedir build at `Contents/Resources/bin/yt-dlp_dir/`, with `bin/yt-dlp` a symlink to `yt-dlp_dir/yt-dlp_macos`. `scripts/build-macos-app.sh` pins version 2026.11.23 and its SHA-256.
- `main.rs` puts `Resources/bin` first on `PATH`. The extractor finds yt-dlp by path (`platform::ytdlp_path`: next to the executable, then the bundle, then `PATH`). The download engine runs `yt-dlp` by name.
- yt-dlp's own updater (`yt_dlp/update.py`, 2026.11.23) does not update onedir builds ("Auto-update is not supported for unpackaged executables; Re-download the latest release").
- yt-dlp's own updater fetches `releases/latest` from the GitHub API and downloads assets from `github.com/yt-dlp/yt-dlp/releases/download/<tag>/`. It checks the asset's SHA-256 against the release's `SHA2-256SUMS` and does not check `SHA2-256SUMS.sig`.
- The official onedir zip unpacks to about 124 MB with no symbolic links. There is no zip crate in the lockfile; macOS has `/usr/bin/ditto`.
- A binary macOS hasn't seen before can take about a minute on its first run (observed on this Mac).

The flow. Installing starts only from the user's Update Now; checking also runs at launch when enabled:
1. Ask the GitHub API for yt-dlp's latest release and compare it with the version in use.
2. Download `SHA2-256SUMS` and `SHA2-256SUMS.sig` from that release, over HTTPS from `github.com/yt-dlp/yt-dlp` only. Refuse unless the signature is a valid OpenPGP signature of that file by yt-dlp's key, pinned in the build (fingerprint `AC0C BBE6 848D 6A87 3464 AF4E 57CF 6593 3B5A 7581`, `assets/keys/`; `utils::openpgp`, DEC-19).
3. Download `yt-dlp_macos.zip` and refuse it if its SHA-256 doesn't match its line in the verified `SHA2-256SUMS`.
4. Unpack with `ditto` (bounded, killed on timeout) into a new staging folder.
5. Refuse symbolic links and any path outside the staging folder, and require `yt-dlp_macos` inside.
6. Run the staged copy's `--version`, bounded and isolated; it must print the expected version.
7. Rename the staging folder into place, then switch a `current` pointer atomically.
8. Put the active component first on `PATH` and in `ytdlp_path` from the next launch. "Restart to use it" is the honest state: nothing is swapped under a running download.
9. Keep the previous component and the bundled copy. "Use the bundled version" rolls back.

Where it lives: a `components/` folder in the private (0700) data folder. Its names are fixed, so nothing can collide with SQLite's `-wal`/`-journal` siblings. I-12's wording ("downloads never land in the data directory") must be amended in the same change.

Further rules in the build:
- Redirects are followed only over HTTPS to `github.com`, `api.github.com` or a `*.githubusercontent.com` host, at most 5. Assets redirect to `release-assets.githubusercontent.com` (observed).
- Sizes are capped: 1 MB for the checksum list, 300 MB for the download, 1 GiB unpacked (from `zipinfo -t`).
- The version check runs the staged engine with a 150 s limit, because a new binary's first run took about a minute here.
- A version string is used as a folder name only after it passes `is_version`: four-digit year, digits only.
- Nothing about the data folder is created just to look for an update (`existing_app_support_dir`).
- The engine is resolved once per launch (`engine_update::in_use`). `PATH`, the extractor and Settings use the same one until the next launch.
- The version this launch runs from is never pruned or replaced. Choosing it again only repoints `current`.
- Before anything is unpacked, every entry in the archive's `zipinfo` listing must be a Unix-made regular file or folder, one line per entry. The real 2026.11.23 zip has 162 entries, all `unx`: 134 files and 28 folders.
- Settings says "Restart Rustloader to use it" after an install. "Use the included version" takes effect after a restart too.

Verified:
- Unit tests cover:
  - versions, redirects, the checksum line, unsafe entries, links in the listing and the unpacked total;
  - on macOS, end-to-end installs from a loopback server with releases built in the test (`ditto`): installed and used; a mismatched checksum installs nothing; an engine reporting another version installs nothing; a release with a link is refused before unpacking (the listing check); the running version survives later installs and going back to the included engine (this one failed with the protection removed).
- The real release (an ignored test, `cargo test --lib -- --ignored real_release`, run twice on 2026-12-01, the second time with the link check): yt-dlp 2026.11.23 was downloaded from GitHub, matched its checksum, unpacked, and answered `2026.11.23`, in 58–60 s.
- The GUI test drives Settings › Updates with check results handed in, never downloading.

Known limits:
- A check that finishes after "Use the included version" replaces that confirmation with the check's result, such as "An update is available". The switch back still happens. Accepted from the 2026-12-02 review, because the check results the GUI test hands in can't be told apart from late ones.
- Failure reasons shown outside Diagnostics are limited to plain ones ("no internet connection", "the update couldn't be verified", and so on); anything with a path, version or component name reads "the update couldn't be installed". The full reason is logged and shown in Diagnostics.
- Two Rustloader windows running at once don't know each other's launch version, so one's install could prune the other's. Closed after 0.12.0 by the single-instance lock (invariant I-14). 0.12.0 itself takes no lock, so 0.12.0 and a newer build running together still have this limit.
- A crashed or force-quit install left `.staging-*` folders, `.download-*` files or `.current.tmp` in `components/yt-dlp/`. After 0.12.0 each launch of the app (not the command line) removes exactly those names (`engine_update::sweep_leftovers`) once the entry itself was last changed an hour or more ago (DEC-26). The launch holds the instance lock, but 0.12.0 and older take none, so a recent file may belong to an install running in one of them. An install already removed them after its own failures.
- Not checked, by decision (2026-12-04):
  - The signature's creation time. It is signed data, but checking it adds no protection here and would refuse a valid update on a Mac whose clock is wrong. Replaying an old signed checksum list is bounded another way: the staged engine must report the version that was asked for, and an older version is never offered.
  - Key expiry and revocation. The pinned key is a bare key packet in the build; expiry and revocation live in self-signatures that would have to be fetched from a place an attacker in that position also controls. Rotating or withdrawing the key is a Rustloader release.
  - yt-dlp's nightly version names are refused (`is_version`); only stable releases are installed.
- Re-installing the kept previous version removes it before the new copy is moved into place, so a failure in between loses that rollback copy (the included engine remains).
- Unit tests that build an extractor now also see an update installed on the developer's machine, as they already see whatever yt-dlp is on `PATH`.

Decision (DEC-15, superseded by DEC-19 on 2026-12-02): the checksum list is now trusted only once its OpenPGP signature verifies with yt-dlp's pinned key. That is stronger than yt-dlp's own updater, which checks only the checksum (`yt_dlp/update.py`, read 2026-12-02). The RSA math is ring's, already in the tree through rustls; `utils::openpgp` parses only the one packet form yt-dlp publishes.

Tests added on 2026-12-02:
- **OpenPGP:** yt-dlp 2026.11.23's real `SHA2-256SUMS.sig` verifies with the pinned key. Changed data, a changed signature, every truncation and trailing data are refused, and so are signatures from another key, in both directions.
- **Updater:**
  - a bad or missing signature installs nothing, and so does a genuine-key mismatch;
  - an interrupted download installs nothing;
  - a failed install keeps the previous update in use;
  - with the signature check removed, the bad-signature test fails.
- **Checks:** the latest component release is found; rate limits (403, 429), a 500 answer, bad metadata and offline each give their reason; the app check handles 429, 500 and a release without a tag; a development build is offered only newer releases.
- **GUI:** both banners at once, Later on each, Skip remembered, no versions or component names on the ordinary pages, the Diagnostics line and the way back.

Correction: the M5a commit (`98494be`) said probing tools together made a quick one look hung. The later test showed the cause was macOS assessing newly written test executables on their first run; the diagnostics test now uses signed system tools.
