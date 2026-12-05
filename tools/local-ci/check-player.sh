#!/bin/bash
# Check Rustloader's own player (src/gui/player.rs) the way a packaged app
# runs it: `examples/watch_window.rs` in a throwaway bundle that carries the
# app's own Info.plist and tools and is signed as the app is. Two things a
# run with `cargo run` cannot show, because macOS holds only an app to them:
# - The player reads a film from the app's loopback address, and from macOS
#   14 the system allows that only to an app whose Info.plist says so
#   (NSAllowsLocalNetworking).
# - AVKit starts the Mac's audio. For an unsigned app on an Intel Mac (macOS
#   13.7.8) macOS then asked for the microphone, and the film did not start
#   while the question stood; with the hardened runtime it asks nothing. A
#   program started from a terminal is judged as the terminal is.
# The throwaway bundle has a new identifier on every run, so an answer once
# given to that question cannot hide it.
#
# Two runs: a film that plays while it downloads (opened, played, a jump
# ahead of the download, closed, opened again, the download paused), and a
# file that is not a film (the window closes and another app is given the
# address; the other app is a stand-in). The film is made here with the
# app's ffmpeg. Under a temporary HOME; no network; needs a logged-in
# desktop. The bundle is unregistered and deleted at the end.
#
# usage: tools/local-ci/check-player.sh path/to/Rustloader.app path/to/watch_window
set -u
APP=${1:?usage: check-player.sh path/to/Rustloader.app path/to/watch_window}
CHECK=${2:?usage: check-player.sh path/to/Rustloader.app path/to/watch_window}
APP=$(cd "$APP" && pwd)
[ -x "$CHECK" ] || { echo "no program at $CHECK"; exit 2; }
W=$(mktemp -d "${TMPDIR:-/tmp}/rl-player.XXXXXX")
BUNDLE="$W/RustloaderPlayerCheck.app"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
fail=0
step() { printf '%-40s %s\n' "$1" "$2"; case "$2" in PASS*) ;; *) fail=1 ;; esac; }
finish() { pkill -f "$(basename "$W")/RustloaderPlayerCheck.app" 2>/dev/null; "$LSREGISTER" -u "$BUNDLE" >/dev/null 2>&1; rm -rf "$W"; }
trap finish EXIT

mkdir -p "$BUNDLE/Contents/MacOS" "$W/film" "$W/played" "$W/refused"
cp "$CHECK" "$BUNDLE/Contents/MacOS/Rustloader"
# A copy, not a link: a bundle is sealed with what is in it. (-c: without
# taking the space again, where the disk can.)
cp -Rc "$APP/Contents/Resources" "$BUNDLE/Contents/Resources" 2>/dev/null ||
  { rm -rf "$BUNDLE/Contents/Resources"; cp -R "$APP/Contents/Resources" "$BUNDLE/Contents/Resources"; }
# The app's Info.plist under another identifier, without the app's claim on
# magnet links and .torrent files.
cp "$APP/Contents/Info.plist" "$BUNDLE/Contents/Info.plist"
pb() { /usr/libexec/PlistBuddy -c "$1" "$BUNDLE/Contents/Info.plist" >/dev/null 2>&1; }
pb "Set :CFBundleIdentifier com.rustloader.playercheck.$(date +%s)"
pb 'Set :CFBundleName RustloaderPlayerCheck'
for key in CFBundleURLTypes CFBundleDocumentTypes UTImportedTypeDeclarations; do pb "Delete :$key"; done

echo "Rustloader player check — $APP — macOS $(sw_vers -productVersion) on $(uname -m)"
# Signed as the app is (scripts/build-macos-app.sh), or not at all if it is not.
flags=$(codesign -dv "$APP" 2>&1 | sed -n 's/.*flags=[^(]*(\(.*\)).*/\1/p')
case "$flags" in *runtime*) codesign --force --sign - --options runtime "$BUNDLE" 2> "$W/codesign.log" || flags="the check's bundle could not be signed: $(tail -1 "$W/codesign.log")" ;; esac
step "the app has the hardened runtime" "$([ "${flags#*runtime}" != "$flags" ] && echo PASS || echo "FAIL (${flags:-not signed}: macOS may ask for the microphone and hold the film)")"
local=$(/usr/libexec/PlistBuddy -c 'Print :NSAppTransportSecurity:NSAllowsLocalNetworking' "$BUNDLE/Contents/Info.plist" 2>/dev/null)
step "Info.plist allows the app's own address" "$([ "$local" = true ] && echo PASS || echo "FAIL (NSAllowsLocalNetworking: ${local:-absent})")"

# One minute, 640x360, about 900 kbit/s, silent, its index at the front.
"$APP/Contents/Resources/bin/ffmpeg" -hide_banner -loglevel error -y \
  -f lavfi -i "testsrc2=size=640x360:rate=25" \
  -f lavfi -i "anullsrc=channel_layout=stereo:sample_rate=44100" \
  -t 60 -c:v libx264 -preset veryfast -b:v 900k -maxrate 900k -bufsize 1800k \
  -pix_fmt yuv420p -c:a aac -b:a 96k -movflags +faststart "$W/film/Test Film.mp4" > "$W/ffmpeg.log" 2>&1
step "a test film was made" "$([ -s "$W/film/Test Film.mp4" ] && echo "PASS ($(stat -f %z "$W/film/Test Film.mp4") bytes)" || echo "FAIL ($(tail -1 "$W/ffmpeg.log"))")"
head -c 3000000 /dev/urandom > "$W/film/Not A Film.mp4"

# `open -W` returns when the app has quit; its verdict is its last line.
run() {
  perl -e 'alarm 600; exec @ARGV' open -W -n -a "$BUNDLE" --stdout "$W/$1.log" --stderr "$W/$1.err" --args "${@:2}"
  grep -q '^RESULT PASS$' "$W/$1.log" 2>/dev/null
}
show() { sed 's/^/    /' "$W/$1.log" 2>/dev/null | grep -v '^      [A-Z][a-z]* at ' | tail -60; tail -5 "$W/$1.err" 2>/dev/null | sed 's/^/    /'; }

# 150 kB/s: a little faster than the film plays, far slower than a jump ahead.
run played "$W/film/Test Film.mp4" 150000 "$W/played"
played=$?
step "a film plays while it downloads" "$([ $played = 0 ] && echo PASS || echo "FAIL (its output follows)")"
grep -h '^summary: \|first frame \|^full screen: \|landed at \|played from the seek point\|opened again' "$W/played.log" 2>/dev/null | sed 's/^/    /'
[ $played = 0 ] || show played

run refused "$W/film/Not A Film.mp4" 1500000 "$W/refused" unplayable
refused=$?
step "a file that is not a film goes elsewhere" "$([ $refused = 0 ] && echo PASS || echo "FAIL (its output follows)")"
[ $refused = 0 ] || show refused

# For whoever reads the run: the photographs the check took.
if [ -n "${PLAYER_CHECK_KEEP:-}" ]; then
  mkdir -p "$PLAYER_CHECK_KEEP" && cp "$W"/played/*.png "$W"/*.log "$W"/*.err "$PLAYER_CHECK_KEEP/" 2>/dev/null
fi

[ $fail = 0 ] && echo "RESULT PASS" || echo "RESULT FAIL"
exit $fail
