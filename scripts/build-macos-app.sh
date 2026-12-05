#!/bin/bash
# Build a standalone UNIVERSAL (x86_64 + arm64) macOS Rustloader.app + .dmg.
#
# Layout (matches what the code expects at runtime):
#   Rustloader.app/Contents/MacOS/Rustloader       <- universal release binary
#                                                     (lipo), CFBundleExecutable
#   Rustloader.app/Contents/Resources/bin/         <- bundled yt-dlp, ffmpeg, ffprobe, deno
#
# The Rust binary is the CFBundleExecutable directly — no shell launcher. The
# PATH-prepend the launcher used to do (Finder launches apps with a minimal
# PATH; yt-dlp is spawned by name and finds ffmpeg/deno on PATH) lives in
# main.rs::setup_bundled_tools_path(), which puts Contents/Resources/bin on
# PATH before anything spawns. The binary is named "Rustloader" (capital R)
# because macOS derives the app-menu title (About/Quit …) from the process
# name.
#
# Universal strategy per binary:
#   rustloader      cargo build --release for x86_64-apple-darwin AND
#                   aarch64-apple-darwin (both rustup targets required),
#                   then `lipo -create`.
#   yt-dlp          the official onedir build (yt-dlp_macos.zip) is already
#                   universal2 — every Mach-O in it carries both slices
#                   (verified exhaustively; the script re-asserts the main
#                   binary). Kept as-is.
#   ffmpeg/ffprobe  static per-arch builds from https://ffmpeg.martin-riedl.de
#                   (same version for both arches), then `lipo -create`.
#                   (evermeet.cx, used previously, publishes x86_64 only.)
#   deno            official per-arch release zips, then `lipo -create`.
#
# Output: dist/Rustloader.app and dist/Rustloader-<version>.dmg, or under
# $DIST instead (DIST=dist/preview builds beside an existing app, untouched).
# A build of anything but the version's tag is a development build: its .dmg
# is Rustloader-<version>-dev-<commit>.dmg, never a release's name.
# The .app has no Developer ID signature and is not notarized — macOS refuses
# the first launch until it is allowed in System Settings > Privacy &
# Security > Open Anyway (or, before macOS 15, Control-click > Open). For the
# signing + notarization procedure (Developer ID required), see SIGNING.md.
# It is signed ad hoc with the hardened runtime; step [3/7] says why.
#
# Every bundled tool is a pinned, reviewed version checked against its
# publisher's checksum (and Apple signature, where the publisher signs)
# before use; nothing is fetched as "latest". Downloads are cached in
# target/bundle-deps/ (or $DEPS) and reused only for the same pin.
#
# yt-dlp is the onedir build, NOT the onefile yt-dlp_macos binary: onefile
# re-extracts itself on every run, and on macOS each freshly extracted library
# re-pays the Gatekeeper first-run scan — measured at ~55s PER yt-dlp
# invocation on an Intel Mac. The onedir build pays that scan once per
# installed file and then starts in ~1s. Resources/bin/yt-dlp is a relative
# symlink into the onedir tree so both the app's bundled-path lookup and the
# PATH lookup find it under the expected name.
#
# Deno (single static binary, MIT) is bundled as yt-dlp's JavaScript runtime
# (B-DL-009): YouTube's web client — which yt-dlp selects whenever cookies
# are configured — needs a JS runtime to solve the n-challenge, and a
# Finder-launched app has no node/deno on PATH. The main.rs PATH-prepend
# makes the bundled deno visible to yt-dlp AND to the app's own
# depcheck::has_js_runtime() startup check.

set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME="Rustloader"
VERSION="$(grep '^version' Cargo.toml | head -1 | cut -d'"' -f2)"
DEPS="${DEPS:-target/bundle-deps}"
UNI="$DEPS/universal"
DIST="${DIST:-dist}"
# Which source this is: a release is a build of its version's tag; anything
# else is a development build, named by its commit (also in --version and
# the app's About lines, through build.rs, which decides the same way).
COMMIT="$(git rev-parse HEAD 2>/dev/null || echo unknown)"
SHORT="$(git rev-parse --short=7 HEAD 2>/dev/null || true)"
# Without git nothing says which source this is.
[ -n "$SHORT" ] || { echo "ERROR: build from a git checkout"; exit 1; }
TAG="$(git describe --tags --exact-match HEAD 2>/dev/null || true)"
if [ "${TAG#v}" = "$VERSION" ]; then
    BUILD_NOTE=""
else
    BUILD_NOTE=" (development build $SHORT)"
fi
if [ -n "$(git status --porcelain --untracked-files=no 2>/dev/null)" ]; then
    # A release's name promises the tag's source and nothing else. (Files
    # git doesn't track are not looked at.)
    [ -n "$BUILD_NOTE" ] \
        || { echo "ERROR: a release build needs a clean checkout of the tag"; exit 1; }
    echo "WARNING: uncommitted changes; the build is labelled with $COMMIT but contains them"
fi
APP="$DIST/$APP_NAME.app"
DMG="$DIST/$APP_NAME-$VERSION${BUILD_NOTE:+-dev-$SHORT}.dmg"
# Where cargo puts its output.
TARGET="${CARGO_TARGET_DIR:-target}"

# Every Mach-O placed in the bundle must carry both slices.
assert_universal() {
    lipo -info "$1" | grep -q "x86_64" && lipo -info "$1" | grep -q "arm64" \
        || { echo "ERROR: $1 is not universal: $(lipo -info "$1")"; exit 1; }
}

echo "Building $APP_NAME v$VERSION$BUILD_NOTE universal standalone app"

echo "[1/7] cargo build --release (x86_64 + aarch64) + lipo"
rustup target list --installed | grep -q x86_64-apple-darwin \
    || rustup target add x86_64-apple-darwin
rustup target list --installed | grep -q aarch64-apple-darwin \
    || rustup target add aarch64-apple-darwin
cargo build --locked --release --target x86_64-apple-darwin
cargo build --locked --release --target aarch64-apple-darwin
mkdir -p "$TARGET/universal"
lipo -create -output "$TARGET/universal/rustloader" \
    "$TARGET/x86_64-apple-darwin/release/rustloader" \
    "$TARGET/aarch64-apple-darwin/release/rustloader"
assert_universal "$TARGET/universal/rustloader"

echo "[2/7] fetching bundled dependencies (cache: $DEPS)"
# The pins, each with its publisher's checksum:
#   yt-dlp          the zip's line in the release's SHA2-256SUMS, which is
#                   signed with yt-dlp's key;
#   deno            the release's .sha256sum files (binaries signed by Deno);
#   ffmpeg/ffprobe  the builder's .sha256 files (binaries signed by the builder).
YTDLP_VERSION="2026.11.23"
YTDLP_SHA256="43fc87fc581f64b48c366ce20b9cacb9c2949cc1ac4b9eca56fe25ac52dbb63b"
DENO_VERSION="2.9.8"
DENO_SHA256_x86_64="4b2f5edd2639b7470f034238b321d7002d8dfb4726d8558f52c17afac370eb2c"
DENO_SHA256_aarch64="9f0bf660393da2eaff044cdc7444cb08c73f235849b61d224d825a194ce7c98e"
FFMPEG_VERSION="9.1"
FFMPEG_BUILD_amd64="1795212433_9.1"
FFMPEG_BUILD_arm64="1795207104_9.1"
FFMPEG_SHA256_ffmpeg_amd64="35b3d82cccc2c1d644d49d15f5e57eb913a08ef68f798042c90eecec62c51f1e"
FFMPEG_SHA256_ffmpeg_arm64="1f66e9a690a7f1c9e60b012379f8869c11818d1797f45b21dbb2f2564ba61ae1"
FFMPEG_SHA256_ffprobe_amd64="41ca7b7cba7992e33f1da3f1bf54db8ec103a4d387b1bfac3162062e8b1074ad"
FFMPEG_SHA256_ffprobe_arm64="6ef2df5f575042923a28537ab37adf936f28bf3e7b85de23a1447ed447ec1dbd"

# fetch_verified URL FILE SHA256: download, or stop if it isn't that file.
fetch_verified() {
    curl -fsSL -o "$2" "$1"
    echo "$3  $2" | shasum -a 256 -c - >/dev/null \
        || { echo "ERROR: $2 does not match its pinned SHA-256 ($1)"; rm -f "$2"; exit 1; }
}

mkdir -p "$DEPS" "$UNI"
if [ "$(cat "$DEPS/ytdlp_onedir.version" 2>/dev/null)" != "$YTDLP_VERSION" ]; then
    rm -rf "${DEPS:?}/ytdlp_onedir"
    fetch_verified "https://github.com/yt-dlp/yt-dlp/releases/download/$YTDLP_VERSION/yt-dlp_macos.zip" \
        "$DEPS/yt-dlp_macos.zip" "$YTDLP_SHA256"
    unzip -o -q "$DEPS/yt-dlp_macos.zip" -d "$DEPS/ytdlp_onedir"
    rm "$DEPS/yt-dlp_macos.zip"
    echo "$YTDLP_VERSION" > "$DEPS/ytdlp_onedir.version"
fi
[ "$("$DEPS/ytdlp_onedir/yt-dlp_macos" --version)" = "$YTDLP_VERSION" ] \
    || { echo "ERROR: bundled yt-dlp is not $YTDLP_VERSION"; exit 1; }
if [ "$(cat "$UNI/deno.version" 2>/dev/null)" != "$DENO_VERSION" ]; then
    for arch in x86_64 aarch64; do
        sha_var="DENO_SHA256_$arch"
        fetch_verified "https://github.com/denoland/deno/releases/download/v$DENO_VERSION/deno-$arch-apple-darwin.zip" \
            "$DEPS/deno-$arch.zip" "${!sha_var}"
        rm -rf "${DEPS:?}/deno-$arch"
        unzip -o -q "$DEPS/deno-$arch.zip" -d "$DEPS/deno-$arch"
        rm "$DEPS/deno-$arch.zip"
        codesign --verify --strict "$DEPS/deno-$arch/deno"
    done
    lipo -create -output "$UNI/deno" "$DEPS/deno-x86_64/deno" "$DEPS/deno-aarch64/deno"
    echo "$DENO_VERSION" > "$UNI/deno.version"
fi
for tool in ffmpeg ffprobe; do
    if [ "$(cat "$UNI/$tool.version" 2>/dev/null)" != "$FFMPEG_VERSION" ]; then
        for arch in amd64 arm64; do
            build_var="FFMPEG_BUILD_$arch"
            sha_var="FFMPEG_SHA256_${tool}_$arch"
            fetch_verified "https://ffmpeg.martin-riedl.de/download/macos/$arch/${!build_var}/$tool.zip" \
                "$DEPS/$tool-$arch.zip" "${!sha_var}"
            rm -rf "${DEPS:?}/$tool-$arch"
            unzip -o -q "$DEPS/$tool-$arch.zip" -d "$DEPS/$tool-$arch"
            rm "$DEPS/$tool-$arch.zip"
            codesign --verify --strict "$DEPS/$tool-$arch/$tool"
        done
        lipo -create -output "$UNI/$tool" "$DEPS/$tool-amd64/$tool" "$DEPS/$tool-arm64/$tool"
        echo "$FFMPEG_VERSION" > "$UNI/$tool.version"
    fi
done
chmod +x "$DEPS/ytdlp_onedir/yt-dlp_macos" "$UNI/deno" "$UNI/ffmpeg" "$UNI/ffprobe"
echo "  yt-dlp  $("$DEPS/ytdlp_onedir/yt-dlp_macos" --version)"
echo "  ffmpeg  $("$UNI/ffmpeg" -version | head -1 | awk '{print $3}')"
echo "  deno    $("$UNI/deno" --version | head -1 | awk '{print $2}')"

echo "[3/7] assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/bin"

cp "$TARGET/universal/rustloader" "$APP/Contents/MacOS/Rustloader"
cp -R "$DEPS/ytdlp_onedir" "$APP/Contents/Resources/bin/yt-dlp_dir"
ln -s "yt-dlp_dir/yt-dlp_macos" "$APP/Contents/Resources/bin/yt-dlp"
cp "$UNI/ffmpeg" "$UNI/ffprobe" "$UNI/deno" "$APP/Contents/Resources/bin/"
cp assets/icons/AppIcon.icns "$APP/Contents/Resources/"

# Licences travel with the app: Rustloader's own, those of the Rust crates
# compiled into it, and those of the bundled tools, which are other
# projects' programs. Two of the tools are GPL builds: the notices say where
# their source is (the release's source archives, scripts/bundled-tools-source.py).
cp LICENSE "$APP/Contents/Resources/LICENSE.txt"
cp assets/licenses/GPL-3.0.txt "$APP/Contents/Resources/GPL-3.0.txt"
cp assets/licenses/deno-LICENSE.txt "$APP/Contents/Resources/deno-LICENSE.txt"
python3 scripts/crate-licenses.py "$APP/Contents/Resources/RUST-CRATES-LICENSES.txt"
SOURCES="https://github.com/ibra2000sd/rustloader/releases/download/v$VERSION"
cat > "$APP/Contents/Resources/THIRD-PARTY-NOTICES.txt" << EOF
Rustloader $VERSION is MIT licensed (https://github.com/ibra2000sd/rustloader):
LICENSE.txt beside this file. The Rust crates compiled into it, with their
licences, are listed in RUST-CRATES-LICENSES.txt.

Contents/Resources/bin holds separate programs from other projects, which
Rustloader starts as its helpers. They are not part of Rustloader and keep
their own licences:

yt-dlp $YTDLP_VERSION (official macOS build, unmodified)
  https://github.com/yt-dlp/yt-dlp/releases/tag/$YTDLP_VERSION
  yt-dlp itself is released under the Unlicense. This packaged build
  includes GPLv3+ licensed code, so as a whole it is licensed under the
  GNU General Public License, version 3 or later. Its components and their
  licences: bin/yt-dlp_dir/_internal/THIRD_PARTY_LICENSES.txt
  Source: $SOURCES/yt-dlp-$YTDLP_VERSION-source.tar

ffmpeg and ffprobe $FFMPEG_VERSION (the Intel build $FFMPEG_BUILD_amd64 and the
Apple Silicon build $FFMPEG_BUILD_arm64 from https://ffmpeg.martin-riedl.de,
joined into one file each, otherwise unmodified)
  Built with --enable-gpl --enable-version3: licensed under the GNU General
  Public License, version 3 or later. The build's configuration and
  libraries are printed by: bin/ffmpeg -version
  Source: $SOURCES/ffmpeg-$FFMPEG_VERSION-source.tar

deno $DENO_VERSION (the official Intel and Apple Silicon builds, joined into one
file, otherwise unmodified)
  https://github.com/denoland/deno/releases/tag/v$DENO_VERSION
  MIT licensed: deno-LICENSE.txt beside this file. It is built on V8 and
  other projects' code, which keep their own licences.

The GNU General Public License, version 3, is in GPL-3.0.txt beside this
file. The two source archives are files of the Rustloader $VERSION release,
beside the .dmg this app came in. The README.txt inside each says what it
holds, where each part came from, and what it leaves out.
EOF
chmod +x "$APP/Contents/MacOS/Rustloader" "$APP/Contents/Resources/bin/"*

cat > "$APP/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Rustloader</string>
    <key>CFBundleDisplayName</key>
    <string>Rustloader</string>
    <key>CFBundleIdentifier</key>
    <string>com.rustloader.app</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleGetInfoString</key>
    <string>Rustloader $VERSION$BUILD_NOTE</string>
    <key>RustloaderSourceCommit</key>
    <string>$COMMIT</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>Rustloader</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.utilities</string>
    <!-- The player window (src/gui/player.rs) reads a film from the app's
         own loopback address. From macOS 14 the system refuses plain
         connections to an IP address unless the app says this. -->
    <key>NSAppTransportSecurity</key>
    <dict>
        <key>NSAllowsLocalNetworking</key>
        <true/>
    </dict>
    <!-- What macOS may hand to the app (src/utils/opened.rs): magnet links,
         and .torrent files. The file type is another project's (its
         identifier is the one Transmission exports), so it is imported and
         Rustloader ranks itself as an alternate, not the owner. -->
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key>
            <string>BitTorrent magnet link</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>CFBundleURLSchemes</key>
            <array>
                <string>magnet</string>
            </array>
        </dict>
    </array>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>BitTorrent file</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>org.bittorrent.torrent</string>
            </array>
        </dict>
    </array>
    <key>UTImportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key>
            <string>org.bittorrent.torrent</string>
            <key>UTTypeDescription</key>
            <string>BitTorrent file</string>
            <key>UTTypeConformsTo</key>
            <array>
                <string>public.data</string>
            </array>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key>
                <array>
                    <string>torrent</string>
                </array>
                <key>public.mime-type</key>
                <array>
                    <string>application/x-bittorrent</string>
                </array>
            </dict>
        </dict>
    </array>
</dict>
</plist>
EOF
echo "APPL????" > "$APP/Contents/PkgInfo"

# Signed ad hoc, with the hardened runtime, for the player window
# (src/gui/player.rs). AVKit starts the Mac's audio when it plays; for an
# unsigned app on an Intel Mac (macOS 13.7.8, 2026-12-05) macOS then asked
# for the microphone, and the film did not start while the question stood.
# An app with the hardened runtime and no audio-input entitlement is refused
# the microphone without a question, and the film plays
# (tools/local-ci/check-player.sh). No --deep: the bundled tools keep their
# publishers' signatures. This is not a Developer ID signature: Gatekeeper
# treats the app as before.
codesign --force --sign - --options runtime "$APP"

echo "[4/7] asserting every bundled tool is universal"
assert_universal "$APP/Contents/MacOS/Rustloader"
assert_universal "$APP/Contents/Resources/bin/deno"
assert_universal "$APP/Contents/Resources/bin/ffmpeg"
assert_universal "$APP/Contents/Resources/bin/ffprobe"
assert_universal "$APP/Contents/Resources/bin/yt-dlp_dir/yt-dlp_macos"

echo "[5/7] verifying bundle layout (native slice)"
# The native slice reports this version and commit: a target folder shared
# with another checkout can hand back that checkout's build.
BUILT="$("$APP/Contents/MacOS/Rustloader" --version)"
echo "$BUILT"
[ "$BUILT" = "rustloader $VERSION$BUILD_NOTE" ] \
    || { echo "ERROR: the packaged binary is not $VERSION$BUILD_NOTE"; exit 1; }
test -x "$APP/Contents/Resources/bin/yt-dlp"

(cd "$APP/Contents/Resources/bin" \
    && shasum -a 256 yt-dlp_dir/yt-dlp_macos deno ffmpeg ffprobe) > "$DIST/bundled-tools-$VERSION.sha256"
# The steps above ran the bundle's programs: its seal must still hold.
codesign --verify --deep --strict "$APP"
echo "[6/7] creating $DMG"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE" -ov -format UDZO "$DMG" > /dev/null

echo "[7/7] done"
du -sh "$APP" "$DMG"
