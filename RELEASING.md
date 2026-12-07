# Releasing Rustloader

How a release ships, split into what CI does on its own and what the
maintainer does by hand. Substitute the version in the examples.

**macOS only.** v0.12.0 was the last release with Windows and Linux
archives. Its release page and assets stay as published; later releases
build macOS artifacts only.

## What CI does automatically (on tag push)

`.github/workflows/release.yml` triggers on any `v*` tag and creates a
**draft** GitHub release (nothing is public until the maintainer publishes
it) containing:

- `Rustloader-<version>.dmg`: the universal (x86_64 + arm64) `Rustloader.app`
  with yt-dlp (onedir), ffmpeg/ffprobe and deno inside, built by
  `scripts/build-macos-app.sh` (since v0.13.0; before that the maintainer
  built it on a Mac)
- `rustloader-macos-arm64.tar.gz` and `rustloader-macos-x86_64.tar.gz`: the
  bare `rustloader` program, with `LICENSE` and `THIRD-PARTY-LICENSES.txt`
- `rustloader-chrome-extension-v<version>.zip` (the `extension/chrome/`
  files only, zipped at the archive root so the unzipped folder is directly
  Load-unpacked-able)
- `SHA256SUMS.txt` covering all of the above

Every bundled tool is a pinned version checked against its publisher's
SHA-256 (and Apple signature for deno and ffmpeg/ffprobe): see the pins in
the script. The build stops if the packaged program doesn't report the
version being built, or if a tracked file differs from the tag.

Before the draft is made, `tools/local-ci/check-bundle.sh` runs on the app
twice: on the Apple Silicon runner that built it, and on an Intel runner
from the mounted `.dmg`. It checks that every program carries both
architectures and needs no newer macOS than the app declares, that the
licences are inside, that the bundled tools start, that the packaged program
downloads a file intact, that the window starts, and that a magnet link and
a `.torrent` file handed over by macOS reach it
(`tools/local-ci/check-open-handler.sh`, which runs the program in a
throwaway bundle of its own), and that the app, ended while a download
through its own yt-dlp runs, leaves none of that download's processes
running (`tools/local-ci/check-quit.sh`, in the same way). A failed check
means no draft.

Hyphenated tags (`v0.13.0-rc.1`) publish as pre-releases.

**Dry run.** The workflow can be started by hand on any branch (Actions →
Release Build → Run workflow, or `gh workflow run release.yml --ref
<branch>`). It builds and checks everything and keeps the files as workflow
artifacts, without making a release. A build of anything but the tag is
named `Rustloader-<version>-dev-<commit>.dmg` and says "development build"
in `--version`: never upload one of those.

## What the maintainer does by hand

### 1. Tag (after the release PR is merged and CI is green)

```sh
git checkout main && git pull
git tag v0.13.0
git push origin v0.13.0
```

Then watch the "Release Build" workflow and verify the draft shows the five
files listed above.

Never re-run that workflow for a tag whose release has been edited or
published: the upload step replaces assets of the same name, so a re-run
would swap out files people may already have downloaded and checked.

### 2. Check the draft's `.dmg` on a Mac

```sh
V=0.13.0
gh release download v$V -D /tmp/rl-$V
(cd /tmp/rl-$V && shasum -a 256 -c SHA256SUMS.txt)
hdiutil verify /tmp/rl-$V/Rustloader-$V.dmg
hdiutil attach -nobrowse -readonly -mountpoint /tmp/rl-$V/mnt /tmp/rl-$V/Rustloader-$V.dmg
/tmp/rl-$V/mnt/Rustloader.app/Contents/MacOS/Rustloader --version    # rustloader 0.13.0
tools/local-ci/check-bundle.sh /tmp/rl-$V/mnt/Rustloader.app --youtube
hdiutil detach /tmp/rl-$V/mnt
```

`--youtube` downloads one public video through the bundled tools, which the
workflow does not do. The bundle is signed ad hoc with the hardened runtime
(`scripts/build-macos-app.sh` says why) and has no Developer ID signature;
signing with one and notarization are in [`SIGNING.md`](SIGNING.md).

### 3. Add the source of the GPL tools

The app's yt-dlp and ffmpeg builds are licensed under the GPL, version 3 or
later. `THIRD-PARTY-NOTICES.txt` inside the app says their source is on the
release page, as `yt-dlp-<version>-source.tar` and
`ffmpeg-<version>-source.tar`. **A release that has the `.dmg` and not those
two files must not be published** (invariant I-9).

```sh
python3 scripts/bundled-tools-source.py /tmp/rl-src      # about 560 MB; nothing it fetches is run
gh release upload v$V /tmp/rl-src/ffmpeg-*-source.tar /tmp/rl-src/yt-dlp-*-source.tar
(cd /tmp/rl-src && shasum -a 256 *-source.tar) >> /tmp/rl-$V/SHA256SUMS.txt
gh release upload v$V /tmp/rl-$V/SHA256SUMS.txt --clobber
```

For rav1e's crates, the Python packages, the libraries of curl-impersonate
and of python.org's Python, and the JavaScript libraries in yt_dlp_ejs, the
script checks each file against the checksum its own project records. Every
file is also checked against `scripts/bundled-tools-source.sha256`, which
records what was fetched for the current pins: for the other files that is
the only check. Each archive's `README.txt` says what it holds and what it
leaves out. Keep both archives on the release for as long as its `.dmg` is
there.

The archives depend only on the tool pins, so the same two files can go on
every release until a pin changes. When one does, in
`scripts/build-macos-app.sh`:

- **ffmpeg builds**: set `BUILD_SCRIPT_COMMIT` in
  `scripts/bundled-tools-source.py` to the last commit of the builder's
  build script before the two builds were made, and `X264_COMMIT` to x264's
  master at that time. The script stops if the build script's `version/`
  files disagree with the builds' `versions.txt`.
- **yt-dlp**: set `PYTHON_VERSION` to the Python inside the new build
  (`Contents/Resources/bin/yt-dlp_dir/_internal/Python.framework`), and
  `PYTHON_ZSTD_VERSION` to the version `otool -L` shows for
  `_internal/libzstd.1.dylib`.
- Run the script: it stops with a line for each file that is not in
  `scripts/bundled-tools-source.sha256` yet. Check where each came from, add
  those lines, remove the ones of files no longer fetched, and run it again.
- Update the expected yt-dlp version in `tools/local-ci/check-bundle.sh`.

If yt-dlp replaces or revokes the key it signs releases with, replace
`assets/keys/yt-dlp.gpg` (see `assets/keys/README.md`) and release: the app
trusts the key it was built with until then.

### 4. Finish and publish the draft

```sh
gh release edit v$V --title "Rustloader $V" --notes-file <release notes>
gh release edit v$V --draft=false --latest       # publish: only with approval
```

The release notes:

- start by saying the release is for macOS only. v0.12.0 on Windows and
  Linux checks GitHub for a newer release and will show its users the update
  notice, and those notes are where they learn there is no file for them;
- say the app has no Developer ID signature and is not notarized, and how to
  open it the first time (README, "First run on macOS");
- say that the app contains GPL builds of yt-dlp and ffmpeg, and that the two
  source archives on the same page are their source.

> History: no published release up to and including v0.9.0 carried an
> `.app`/`.dmg` asset. From v0.10.0 to v0.12.0 the `.dmg` was built on the
> maintainer's Mac with the same script and uploaded by hand.

### 5. After the release page is live

- Verify the asset list (the five CI files and the two source archives) and
  that `https://github.com/ibra2000sd/rustloader/releases/latest` is the new
  release.
- Download every file without signing in and check it against
  `SHA256SUMS.txt`.
- Download the extension zip, unzip it, and Load-unpacked it once as a
  smoke test.
- Post any planned announcement/outreach comments (drafts live in
  `docs/drafts/`).
