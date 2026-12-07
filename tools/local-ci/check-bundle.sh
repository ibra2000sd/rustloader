#!/bin/bash
# Check a built Rustloader.app the way a Mac runs it: the bundle's own
# executable, Finder's minimal PATH, a fresh HOME. Installs and publishes
# nothing. Only --youtube uses the network (one public 19-second video).
#
# usage: tools/local-ci/check-bundle.sh dist/Rustloader.app [--youtube]
set -u
APP=${1:?usage: check-bundle.sh path/to/Rustloader.app [--youtube]}
APP=$(cd "$APP" && pwd)
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
W=$(mktemp -d "${TMPDIR:-/tmp}/rl-bundle.XXXXXX")
EXE="$APP/Contents/MacOS/Rustloader"; BIN="$APP/Contents/Resources/bin"
FINDER_PATH=/usr/bin:/bin:/usr/sbin:/sbin
fail=0
step() { printf '%-40s %s\n' "$1" "$2"; case "$2" in PASS*) ;; *) fail=1 ;; esac; }
fakehome() { local h=$W/$1; mkdir -p "$h/Library/Preferences" "$h/Downloads"; echo "$h"; }
finder() { env -i PATH=$FINDER_PATH HOME="$1" "${@:2}"; }

echo "Rustloader bundle check — $APP — work: $W"
plist=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist" 2>/dev/null)
step "Info.plist version" "$([ -n "$plist" ] && echo "PASS ($plist)" || echo FAIL)"

# Every Mach-O the app runs carries both architectures.
for f in "$EXE" "$BIN/yt-dlp_dir/yt-dlp_macos" "$BIN/deno" "$BIN/ffmpeg" "$BIN/ffprobe"; do
  info=$(lipo -info "$f" 2>&1)
  step "universal: ${f#"$APP"/}" "$(echo "$info" | grep -q x86_64 && echo "$info" | grep -q arm64 && echo PASS || echo "FAIL ($info)")"
done

# Both halves have the hardened runtime (the build signs ad hoc; a Developer
# ID signature made as SIGNING.md says has it too): without it macOS asks
# for the microphone when the player window starts (check-player.sh).
for arch in x86_64 arm64; do
  flags=$(codesign -dv --arch "$arch" "$EXE" 2>&1 | sed -n 's/.*flags=[^(]*(\(.*\)).*/\1/p')
  step "hardened runtime: $arch" "$([ "${flags#*runtime}" != "$flags" ] && echo PASS || echo "FAIL (${flags:-not signed})")"
done

# No slice needs a newer macOS than the app says it does.
min=$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$APP/Contents/Info.plist" 2>/dev/null)
minos() { otool -l -arch "$2" "$1" | awk '/LC_BUILD_VERSION/{b=1} /LC_VERSION_MIN_MACOSX/{v=1} b&&$1=="minos"{print $2; exit} v&&$1=="version"{print $2; exit}'; }
worst=$(for f in "$EXE" "$BIN/yt-dlp_dir/yt-dlp_macos" "$BIN/deno" "$BIN/ffmpeg" "$BIN/ffprobe"; do minos "$f" x86_64; minos "$f" arm64; done | sort -V | tail -1)
newest=$(printf '%s\n' "$worst" "$min" | sort -V | tail -1)
step "minimum macOS ${min:-?}" "$([ -n "$min" ] && [ -n "$worst" ] && [ "$newest" = "$min" ] && echo "PASS (binaries need $worst)" || echo "FAIL (a binary needs ${worst:-?})")"

# The licences travel with the app, and the notices say where the GPL
# tools' source is.
R="$APP/Contents/Resources"
ok=yes
for f in LICENSE.txt THIRD-PARTY-NOTICES.txt RUST-CRATES-LICENSES.txt deno-LICENSE.txt; do [ -s "$R/$f" ] || ok="no ($f)"; done
grep -q 'Version 3, 29 June 2007' "$R/GPL-3.0.txt" 2>/dev/null || ok="no (GPL-3.0.txt)"
for tool in yt-dlp ffmpeg; do
  grep -q "releases/download/v$plist/$tool-.*-source.tar" "$R/THIRD-PARTY-NOTICES.txt" 2>/dev/null || ok="no (where the source of $tool is)"
done
step "licences and source addresses" "$([ "$ok" = yes ] && echo PASS || echo "FAIL: $ok")"

# The bundled tools answer under Finder's PATH.
H=$(fakehome tools)
v=$(finder "$H" "$BIN/yt-dlp" --version 2>/dev/null)
step "bundled yt-dlp" "$([ "$v" = 2026.11.23 ] && echo "PASS ($v)" || echo "FAIL ($v)")"
v=$(finder "$H" "$BIN/deno" --version 2>/dev/null | head -1)
step "bundled deno" "$([ -n "$v" ] && echo "PASS ($v)" || echo FAIL)"
v=$(finder "$H" "$BIN/ffmpeg" -version 2>/dev/null | head -1 | cut -d' ' -f1-3)
step "bundled ffmpeg" "$([ -n "$v" ] && echo "PASS ($v)" || echo FAIL)"
v=$(finder "$H" "$BIN/ffprobe" -version 2>/dev/null | head -1 | cut -d' ' -f1-3)
step "bundled ffprobe" "$([ -n "$v" ] && echo "PASS ($v)" || echo FAIL)"

# A direct download through the bundle's own executable arrives intact.
H=$(fakehome cli)
head -c 4194304 /dev/urandom > "$W/payload.bin"; want=$(shasum -a 256 "$W/payload.bin" | cut -c1-64)
python3 -I "$ROOT/tools/local-ci/http_fixture.py" "$W/payload.bin" 18301 --name bundle-check.bin > "$W/srv.log" 2>&1 & P=$!
sleep 1
finder "$H" perl -e 'alarm 150; exec @ARGV' "$EXE" "http://127.0.0.1:18301/dl" -o "$H/Downloads" > "$W/cli.log" 2>&1
kill $P 2>/dev/null; wait $P 2>/dev/null
got=$(find "$H/Downloads" -name 'bundle-check*' -type f -exec shasum -a 256 {} + | cut -c1-64 | head -1)
step "CLI download, Finder PATH" "$([ "$got" = "$want" ] && echo PASS || echo "FAIL (see $W/cli.log)")"

# The window starts, creates its data folder owner-only and stays up.
H=$(fakehome gui); D="$H/Library/Application Support/Rustloader"
# Not through finder(): $! of a backgrounded function is its subshell, so the
# kill below would miss the app and leave it running.
env -i PATH=$FINDER_PATH HOME="$H" "$EXE" > "$W/gui.log" 2>&1 & G=$!
sleep 15; alive=$(ps -p $G >/dev/null && echo yes || echo no); kill $G 2>/dev/null; wait $G 2>/dev/null
mode=$(stat -f '%Lp' "$D" 2>/dev/null)
step "GUI start, Finder PATH" "$([ "$alive" = yes ] && [ -e "$D/rustloader.db" ] && [ "$mode" = 700 ] && echo "PASS (data folder $mode)" || echo "FAIL (alive=$alive mode=$mode; see $W/gui.log)")"

# macOS is told the app opens magnet links and .torrent files, and what it
# hands over reaches the window.
P="$APP/Contents/Info.plist"; pb() { /usr/libexec/PlistBuddy -c "Print :$1" "$P" 2>/dev/null; }
ok=yes
[ "$(pb CFBundleURLTypes:0:CFBundleURLSchemes:0)" = magnet ] || ok="no (magnet scheme)"
[ "$(pb CFBundleDocumentTypes:0:LSItemContentTypes:0)" = org.bittorrent.torrent ] || ok="no (document type)"
[ "$(pb CFBundleDocumentTypes:0:LSHandlerRank)" = Alternate ] || ok="no (handler rank)"
[ "$(pb UTImportedTypeDeclarations:0:UTTypeTagSpecification:public.filename-extension:0)" = torrent ] || ok="no (imported type)"
step "Info.plist: magnet links, .torrent" "$([ "$ok" = yes ] && echo PASS || echo "FAIL: $ok")"
# The player window reads a film from the app's own address (check-player.sh).
step "Info.plist: the app's own address" "$([ "$(pb NSAppTransportSecurity:NSAllowsLocalNetworking)" = true ] && echo PASS || echo FAIL)"
"$ROOT/tools/local-ci/check-open-handler.sh" "$EXE" > "$W/open.log" 2>&1
opened=$?
step "links and files from macOS" "$([ $opened = 0 ] && echo PASS || echo "FAIL (its output follows)")"
# A CI runner's temporary folder goes with the job: the output is shown here.
[ $opened = 0 ] || sed 's/^/    /' "$W/open.log"
# Ended while a download through its own yt-dlp runs, the app leaves none of
# that download's processes (check-quit.sh). Shown either way: it also says
# what a forced quit leaves.
"$ROOT/tools/local-ci/check-quit.sh" "$EXE" > "$W/quit.log" 2>&1
quit=$?
step "ending the app stops its downloads" "$([ $quit = 0 ] && echo PASS || echo "FAIL (its output follows)")"
sed 's/^/    /' "$W/quit.log"

if [ "${2:-}" = "--youtube" ]; then
  # A real site, through the bundled yt-dlp, deno and ffmpeg.
  H=$(fakehome youtube)
  finder "$H" perl -e 'alarm 600; exec @ARGV' "$EXE" "https://www.youtube.com/watch?v=jNQXAC9IVRw" -q 480 -f mp4 -o "$H/Downloads" > "$W/yt.log" 2>&1
  f=$(find "$H/Downloads" -type f \( -name '*.mp4' -o -name '*.webm' -o -name '*.mkv' \) | head -1)
  dur=$([ -n "$f" ] && finder "$H" "$BIN/ffprobe" -v error -show_entries format=duration -of csv=p=0 "$f")
  # An MP4 must play on any Mac: H.264 video, AAC audio.
  codecs=$([ -n "$f" ] && finder "$H" "$BIN/ffprobe" -v error -show_entries stream=codec_name -of csv=p=0 "$f" | sort | tr '\n' ' ')
  ok=$(awk -v d="${dur:-0}" 'BEGIN { exit !(d > 18 && d < 20) }' && [ "$codecs" = "aac h264 " ] && echo yes)
  step "YouTube jNQXAC9IVRw MP4, Finder PATH" "$([ "$ok" = yes ] && echo "PASS (${codecs}${dur}s)" || echo "FAIL (${codecs:-no file}; see $W/yt.log)")"
fi

# Everything above ran the bundle's programs: its seal still holds.
sealed=$(codesign --verify --deep --strict "$APP" 2>&1); seal=$?
step "the signature's seal" "$([ $seal = 0 ] && echo PASS || echo "FAIL ($sealed)")"

[ $fail = 0 ] && echo "RESULT PASS" || echo "RESULT FAIL"
exit $fail
