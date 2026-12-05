#!/bin/bash
# Check that a magnet link and a .torrent file handed over by macOS reach
# Rustloader's window (src/utils/opened.rs): at launch and while it runs.
#
# The program is run inside a throwaway bundle with its own identifier, so
# the installed Rustloader, its data and the system's choice of app for
# magnet links are not touched. It gets a fresh HOME and no torrent network.
# Needs a logged-in desktop. The bundle is unregistered and deleted at the
# end.
#
# A packaged app's program gets the app's own tools (Contents/Resources); any
# other program needs yt-dlp on this Mac, and gets this shell's PATH to find
# it. Without yt-dlp the app's download service does not start, and nothing
# that is handed over is read.
#
# usage: tools/local-ci/check-open-handler.sh [path/to/rustloader]
set -u
EXE=${1:-target/debug/rustloader}
[ -x "$EXE" ] || { echo "no program at $EXE"; exit 2; }
W=$(mktemp -d "${TMPDIR:-/tmp}/rl-open.XXXXXX")
APP="$W/RustloaderOpenCheck.app"
RUN="$APP/Contents/MacOS/Rustloader"
# The running app, however macOS spells the temporary folder in front.
PROC="$(basename "$W")/RustloaderOpenCheck.app/Contents/MacOS/Rustloader"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
fail=0
step() { printf '%-40s %s\n' "$1" "$2"; case "$2" in PASS*) ;; *) fail=1 ;; esac; }

mkdir -p "$APP/Contents/MacOS" "$W/home/Library/Preferences"
ln "$EXE" "$RUN" 2>/dev/null || cp "$EXE" "$RUN"
case "$EXE" in
  */Contents/MacOS/*) ENVIRONMENT=(); ln -s "$(cd "$(dirname "$EXE")/../Resources" && pwd)" "$APP/Contents/Resources" ;;
  *) ENVIRONMENT=(--env "PATH=$PATH") ;;
esac
cat > "$APP/Contents/Info.plist" << 'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>RustloaderOpenCheck</string>
    <key>CFBundleIdentifier</key>
    <string>com.rustloader.opencheck</string>
    <key>CFBundleVersion</key>
    <string>0</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>Rustloader</string>
</dict>
</plist>
EOF

# A one-piece torrent of one small file, in a name with a space and an accent.
TORRENT="$W/Open check é.torrent"
piece=$(printf 'rustloader open check\n' | shasum -a 1 | cut -c1-40)
{
  printf 'd4:infod6:lengthi22e4:name9:check.txt12:piece lengthi16384e6:pieces20:'
  printf '%s' "$piece" | xxd -r -p
  printf 'ee'
} > "$TORRENT"

launch() {
  open -g -a "$APP" --env "HOME=$W/home" --env RUSTLOADER_TORRENT_PEERS=127.0.0.1:9 \
    ${ENVIRONMENT[@]+"${ENVIRONMENT[@]}"} --stdout "$W/out.log" --stderr "$W/err.log" "$@"
}
# The lines `Message::OpenedBySystem` logs (src/gui/app.rs).
saw() { for _ in $(seq 1 40); do grep -q "$1" "$W/out.log" 2>/dev/null && return 0; sleep 1; done; return 1; }
running() { pgrep -f "$PROC" >/dev/null; }
quit() {
  pkill -TERM -f "$PROC" 2>/dev/null
  for _ in $(seq 1 10); do running || return 0; sleep 1; done
  pkill -KILL -f "$PROC" 2>/dev/null
  for _ in $(seq 1 5); do running || return 0; sleep 1; done
  return 1
}
finish() { quit; "$LSREGISTER" -u "$APP" >/dev/null 2>&1; rm -rf "$W"; }
trap finish EXIT
result() { "$@" && echo PASS || echo "FAIL (see the log printed below)"; }

echo "Rustloader open-handler check — $EXE"
launch 'magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=open-check'
step "a magnet link, at launch" "$(result saw 'macOS asked to open a magnet link')"
# Without this, "the app quit" below would pass for an app it never found.
step "the app is found running" "$(result running)"
# The line the backend logs once it runs (src/backend/actor.rs).
step "the download service started" "$(result saw 'BackendActor started')"
grep -o 'Found yt-dlp at: .*' "$W/out.log" | head -1

open -g -a "$APP" "$TORRENT"
step "a .torrent file, while running" "$(result saw 'macOS asked to open a .torrent file')"
kept() { for _ in $(seq 1 20); do ls "$W/home/Library/Application Support/Rustloader/torrents/"*.torrent >/dev/null 2>&1 && return 0; sleep 1; done; return 1; }
step "the file was read" "$(result kept)"

# A .torrent file that is not one inside: read, refused (the line
# `handle_inspect_torrent` logs, src/backend/actor.rs), nothing kept.
printf 'not a torrent' > "$W/broken.torrent"
open -g -a "$APP" "$W/broken.torrent"
broken() { saw "broken\.torrent.* can't be added" && [ "$(ls "$W/home/Library/Application Support/Rustloader/torrents/"*.torrent | wc -l)" -eq 1 ] && running; }
step "a broken .torrent file is refused" "$(result broken)"

open -g -a "$APP" "$W/out.log"
step "another file is refused" "$(result saw 'macOS asked to open something that is not a torrent')"

step "the app quit" "$(result quit)"
: > "$W/out.log"
launch "$TORRENT" 2> "$W/open.err"
cat "$W/open.err"
# A start, not a hand-over to an app that was still there.
cold() { [ ! -s "$W/open.err" ] && saw 'BackendActor started' && saw 'macOS asked to open a .torrent file'; }
step "a .torrent file, at launch" "$(result cold)"

if [ $fail != 0 ]; then
  echo "--- macOS $(sw_vers -productVersion) on $(uname -m); the app's processes:"
  pgrep -fl "$PROC" || echo "(none)"
  ls -l "$W"/*.log 2>&1
  echo "--- what the app wrote"
  grep -v 'iced_wgpu\|wgpu_core\|wgpu_hal\|naga' "$W/out.log" | tail -40
  tail -20 "$W/err.log" 2>/dev/null
fi
[ $fail = 0 ] && echo "RESULT PASS" || echo "RESULT FAIL"
exit $fail
