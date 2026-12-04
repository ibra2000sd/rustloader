# Releasing Rustloader

How a release actually ships, split into what CI does on its own and what
the maintainer does by hand. Written for v0.10.0; the process is the same
for later versions (substitute the version).

**macOS only.** v0.12.0 was the last release with Windows and Linux
archives. Its release page and assets stay as published; later releases
build macOS artifacts only.

## What CI does automatically (on tag push)

`.github/workflows/release.yml` triggers on any `v*` tag and creates a
**draft** GitHub release (nothing is public until the maintainer publishes
it) containing:

- `rustloader-macos-arm64.tar.gz`
- `rustloader-macos-x86_64.tar.gz`
- `rustloader-chrome-extension-v<version>.zip` (since v0.10.0 — the
  `extension/chrome/` files only, zipped at the archive root so the
  unzipped folder is directly Load-unpacked-able)
- `SHA256SUMS.txt` covering all of the above

These are **bare binaries**, not the macOS `.app` bundle. Hyphenated tags
(`v0.10.0-rc.1`) publish as pre-releases.

## What the maintainer does by hand

### 1. Tag (after the release PR is merged and CI is green)

```sh
git checkout main && git pull
git tag v0.10.0
git push origin v0.10.0
```

Then watch the "Release Build" workflow and verify the release page shows
all four assets listed above.

Never re-run that workflow for a tag whose release has been edited or
published: the upload step replaces assets of the same name, so a re-run
would swap out files people may already have downloaded and checked.

### 2. macOS `.app` / `.dmg` (manual — CI does not build this)

The self-contained universal (x86_64 + arm64) `Rustloader.app` — bundling
yt-dlp (onedir), ffmpeg/ffprobe, and deno — is built locally on a Mac, from
the tag:

```sh
git checkout v0.11.1
DEPS=target/bundle-deps-v0.11.1 ./scripts/build-macos-app.sh   # empty cache: every tool fetched and verified
```

Every bundled tool is a pinned version checked against its publisher's
SHA-256 (and Apple signature for deno and ffmpeg/ffprobe) — see the pins in
the script. Output: `dist/Rustloader.app`, `dist/Rustloader-<version>.dmg`,
and `dist/bundled-tools-<version>.sha256` (the exact bundled binaries). The
script stops if the packaged binary doesn't report the version being built,
and a build of anything but the tag is named
`Rustloader-<version>-dev-<commit>.dmg`: never upload one of those. At the
tag, the script stops if a tracked file differs from it. Check the
result with `tools/local-ci/check-bundle.sh dist/Rustloader.app --youtube`.
The app contains GPLv3+ builds of yt-dlp and ffmpeg, with a notices file
(BLK-5 in `docs/engineering/next-generation/BLOCKERS_AND_DECISIONS.md`). The
bundle is unsigned; signing/notarization (Developer ID required) is in
[`SIGNING.md`](SIGNING.md).

### 3. Finish and publish the draft

```sh
V=0.11.1
gh release upload v$V dist/Rustloader-$V.dmg
# SHA256SUMS.txt is made by CI before the dmg exists: add the dmg to it.
gh release download v$V -p SHA256SUMS.txt -D /tmp/rl-$V
(cd dist && shasum -a 256 Rustloader-$V.dmg) >> /tmp/rl-$V/SHA256SUMS.txt
gh release upload v$V /tmp/rl-$V/SHA256SUMS.txt --clobber
gh release edit v$V --title "Rustloader $V" --notes-file <release notes>
gh release edit v$V --draft=false          # publish: only with approval
```

The `.dmg` is required: a release without it has no app for most users.
Start the release notes by saying the release is for macOS only. v0.12.0 on
Windows and Linux checks GitHub for a newer release and will show its users
the update notice, and those notes are where they learn there is no file for
them.

> History: no published release up to and including v0.9.0 carried an
> `.app`/`.dmg` asset — v0.9.0 shipped the four CI archives plus
> `SHA256SUMS.txt` only. The `.app` path has always been this manual script
> (added in #55, made universal in #58, launcher fix in #60).

### 4. After the release page is live

- Verify the asset list (the four CI assets and the dmg).
- Download the extension zip, unzip it, and Load-unpacked it once as a
  smoke test.
- Post any planned announcement/outreach comments (drafts live in
  `docs/drafts/`).
