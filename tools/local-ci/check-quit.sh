#!/bin/bash
# Check that Rustloader, when it ends, leaves none of a download's processes
# running (B-DL-011). A download that goes through yt-dlp is started in the
# app, and the app is ended: asked to quit as the Dock asks, and by SIGTERM,
# SIGINT and SIGHUP. Each time yt-dlp's process group must be empty
# afterwards.
#
# The program is run inside a throwaway bundle with its own identifier and a
# fresh HOME, as check-open-handler.sh does it: the installed Rustloader and
# its data are not touched. The download is asked for through the browser
# bridge (src/bridge), switched on in that HOME with a token made here, and
# its file comes from a server on this Mac, slowly, so that it is still under
# way when the app ends. Needs a logged-in desktop. The bundle is
# unregistered and deleted at the end.
#
# A packaged app's program gets the app's own tools (Contents/Resources); any
# other program needs yt-dlp on this Mac, and gets this shell's PATH.
#
# yt-dlp gets a companion in its process group. A yt-dlp left to itself ends
# within seconds of its app (seen with a forced quit), and its empty group
# would then say nothing about the app; a stopped one is ended by macOS when
# its app goes (the rule for an orphaned group). So the throwaway bundle's
# Resources/bin, which the app puts first on its PATH, has a `yt-dlp` that
# starts a `sleep`, which ends only when it is killed, and then becomes the
# real yt-dlp. If the group is empty after the app's end, that end has
# emptied it.
#
# A round that could not be made fails the check like one that found
# something left: also the request to quit, where macOS does not take it.
#
# A forced quit (SIGKILL) comes last and fails nothing: no code of the app
# runs then (B-DL-012). The check says what was left.
#
# usage: tools/local-ci/check-quit.sh [path/to/rustloader]
set -u
EXE=${1:-target/debug/rustloader}
[ -x "$EXE" ] || { echo "no program at $EXE"; exit 2; }
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
W=$(mktemp -d "${TMPDIR:-/tmp}/rl-quit.XXXXXX")
APP="$W/RustloaderQuitCheck.app"
RUN="$APP/Contents/MacOS/Rustloader"
# The running app, however macOS spells the temporary folder in front.
PROC="$(basename "$W")/RustloaderQuitCheck.app/Contents/MacOS/Rustloader"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
DB="$W/home/Library/Application Support/Rustloader/rustloader.db"
PORT=18302
GROUPS_SEEN=()
fail=0
step() { printf '%-40s %s\n' "$1" "$2"; case "$2" in PASS*) ;; *) fail=1 ;; esac; }

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/bin" "$W/home/Library/Preferences"
ln "$EXE" "$RUN" 2>/dev/null || cp "$EXE" "$RUN"
case "$EXE" in
  */Contents/MacOS/*)
    ENVIRONMENT=()
    # The packaged app's own Resources, all of them but its yt-dlp.
    OWN=$(cd "$(dirname "$EXE")/../Resources" && pwd)
    for f in "$OWN"/*; do [ "$(basename "$f")" = bin ] || ln -s "$f" "$APP/Contents/Resources/"; done
    for f in "$OWN"/bin/*; do [ "$(basename "$f")" = yt-dlp ] || ln -s "$f" "$APP/Contents/Resources/bin/"; done
    YTDLP="$OWN/bin/yt-dlp" ;;
  *) ENVIRONMENT=(--env "PATH=$PATH"); YTDLP=$(command -v yt-dlp) ;;
esac
# The bundle's yt-dlp: a companion first, then the real one.
cat > "$APP/Contents/Resources/bin/yt-dlp" << STANDIN
#!/bin/sh
sleep 600 < /dev/null > /dev/null 2>&1 &
echo \$! >> "$W/companions"
exec "$YTDLP" "\$@"
STANDIN
chmod +x "$APP/Contents/Resources/bin/yt-dlp"
cat > "$APP/Contents/Info.plist" << 'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>RustloaderQuitCheck</string>
    <key>CFBundleIdentifier</key>
    <string>com.rustloader.quitcheck</string>
    <key>CFBundleVersion</key>
    <string>0</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>Rustloader</string>
</dict>
</plist>
EOF

# A file that takes minutes to arrive, behind a page: the page makes the
# download one for yt-dlp (http_fixture.py).
head -c 8388608 /dev/urandom > "$W/clip.mp4"
python3 -I "$ROOT/tools/local-ci/http_fixture.py" "$W/clip.mp4" $PORT --page --cap 0.02 > "$W/srv.log" 2>&1 &
SERVER=$!

launch() {
  : > "$W/out.log"
  open -g -a "$APP" --env "HOME=$W/home" --env RUSTLOADER_TORRENT_PEERS=127.0.0.1:9 \
    ${ENVIRONMENT[@]+"${ENVIRONMENT[@]}"} --stdout "$W/out.log" --stderr "$W/err.log"
}
saw() { for _ in $(seq 1 60); do grep -q "$1" "$W/out.log" 2>/dev/null && return 0; sleep 1; done; return 1; }
app_pid() { pgrep -f "$PROC" | head -1; }
running() { pgrep -f "$PROC" >/dev/null; }
# Whether the app is gone within so many seconds.
gone() { for _ in $(seq 1 "$1"); do running || return 0; sleep 1; done; ! running; }
# Whether a process group has nobody left within so many seconds.
group_empty() { for _ in $(seq 1 "$2"); do pgrep -g "$1" >/dev/null || return 0; sleep 1; done; ! pgrep -g "$1" >/dev/null; }
# The companion in a process group, if it has one.
companion() {
  local pid
  for pid in $(cat "$W/companions" 2>/dev/null); do
    [ "$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ')" = "$1" ] && { echo "$pid"; return 0; }
  done
  return 1
}
finish() {
  pkill -KILL -f "$PROC" 2>/dev/null
  for g in ${GROUPS_SEEN[@]+"${GROUPS_SEEN[@]}"}; do kill -KILL -- "-$g" 2>/dev/null; done
  # Every yt-dlp the app ran had a companion, also those outside a group.
  for pid in $(cat "$W/companions" 2>/dev/null); do
    [ "$(ps -o ucomm= -p "$pid" 2>/dev/null | tr -d ' ')" = sleep ] && kill -KILL "$pid" 2>/dev/null
  done
  kill "$SERVER" 2>/dev/null; wait "$SERVER" 2>/dev/null
  "$LSREGISTER" -u "$APP" >/dev/null 2>&1
  rm -rf "$W"
  # macOS keeps a window's state by the bundle's identifier, in the real
  # HOME whatever the app was given (B-PKG-002).
  rm -rf "${HOME:?}/Library/Saved Application State/com.rustloader.quitcheck.savedState"
}
trap finish EXIT
result() { "$@" && echo PASS || echo "FAIL (see the log printed below)"; }

# This run's server, and not one that another run left on its port.
serving() {
  for _ in $(seq 1 20); do
    kill -0 "$SERVER" 2>/dev/null || return 1
    curl -s -m 2 -o /dev/null "http://127.0.0.1:$PORT/page.html" && return 0
    sleep 1
  done
  return 1
}

echo "Rustloader quit check — $EXE"
[ -x "$YTDLP" ] || { echo "no yt-dlp for the app (looked for: ${YTDLP:-one on PATH})"; exit 2; }
serving || { echo "no server for the file on port $PORT: $(tail -1 "$W/srv.log")"; exit 2; }
# The first start makes the data folder and its database.
launch
step "the app starts" "$(result saw 'BackendActor started')"
grep -o 'Found yt-dlp at: .*' "$W/out.log" | head -1
pkill -TERM -f "$PROC" 2>/dev/null
step "the app ends on SIGTERM" "$(result gone 10)"
# The bridge, for this HOME only. The token is made here and shown nowhere.
umask 077
token=$(uuidgen)
printf 'header = "Authorization: Bearer %s"\n' "$token" > "$W/auth"
# From a file: a command line is there for every process to read.
printf "INSERT OR REPLACE INTO settings(key, value) VALUES ('browser_bridge', 'true'), ('bridge_token', '%s');\n" "$token" > "$W/sql"
sqlite3 "$DB" < "$W/sql" 2> "$W/sqlite.err"
step "the bridge is switched on" "$([ ! -s "$W/sqlite.err" ] && echo PASS || echo "FAIL ($(head -1 "$W/sqlite.err"))")"

# The port on which this app's bridge listens, by the app's pid: another
# Rustloader may have the first ones, and is sent nothing.
bridge() {
  local port
  for _ in $(seq 1 40); do
    port=$(lsof -nP -a -p "$1" -iTCP -sTCP:LISTEN -Fn 2>/dev/null | sed -n 's/^n.*:\(4615[0-4]\)$/\1/p' | head -1)
    if [ -n "$port" ] && curl -s -m 2 -K "$W/auth" "http://127.0.0.1:$port/api/v1/ping" 2>/dev/null | grep -q '"paired":true'; then
      echo "$port"; return 0
    fi
    sleep 1
  done
  return 1
}
# The queue's yt-dlp: a child of the app that leads a process group.
ytdlp_group() {
  local pid
  for _ in $(seq 1 90); do
    for pid in $(pgrep -P "$1"); do
      [ "$(ps -o pgid= -p "$pid" | tr -d ' ')" = "$pid" ] && { echo "$pid"; return 0; }
    done
    sleep 1
  done
  return 1
}
# The file is arriving: yt-dlp writes it under a name that ends in .part.
arriving() { for _ in $(seq 1 60); do find "$W/home" -name '*.part' -size +0 2>/dev/null | grep -q . && return 0; sleep 1; done; return 1; }

# Start the app and a download in it; sets `app` and `group`.
start_download() {
  app=""; group=""
  find "$W/home" -name '*.part' -delete 2>/dev/null
  launch
  saw 'BackendActor started' || return 1
  app=$(app_pid); [ -n "$app" ] || return 1
  local port; port=$(bridge "$app") || return 1
  curl -s -m 5 -K "$W/auth" -H 'Content-Type: application/json' \
    -d "{\"url\":\"http://127.0.0.1:$PORT/page.html\",\"output_format\":\"mkv\"}" \
    "http://127.0.0.1:$port/api/v1/download" | grep -q '"accepted":true' || return 1
  group=$(ytdlp_group "$app") || return 1
  GROUPS_SEEN+=("$group")
  arriving && companion "$group" > /dev/null
}
# What the Dock's Quit sends. No click, and nothing asks to control the app.
# Whether macOS took the request: `terminate` says so.
ask_to_quit() {
  perl -e 'alarm 15; exec @ARGV' osascript -l JavaScript -e \
    'ObjC.import("AppKit"); var apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier("com.rustloader.quitcheck"); apps.count > 0 && apps.objectAtIndex(0).terminate' \
    2> /dev/null | grep -qx true
}

for how in quit TERM INT HUP; do
  name="ended by SIG$how"; [ $how = quit ] && name="asked to quit"
  if ! start_download; then
    step "$name: a download through yt-dlp" "FAIL (see the log printed below)"
    pkill -KILL -f "$PROC" 2>/dev/null; gone 5
    continue
  fi
  members=$(pgrep -g "$group" | wc -l | tr -d ' ')
  sent=yes
  if [ $how = quit ]; then ask_to_quit || sent=no; else kill "-$how" "$app"; fi
  if [ $sent = no ] || ! gone 10; then
    if [ $sent = no ]; then
      # Nothing about the app, and nothing checked either.
      step "$name" "FAIL (not checked: macOS did not take the request to quit)"
    else
      step "$name" "FAIL (the app is still running)"
    fi
    pkill -KILL -f "$PROC" 2>/dev/null; gone 5
    kill -KILL -- "-$group" 2>/dev/null
    continue
  fi
  if group_empty "$group" 5; then
    step "$name" "PASS (yt-dlp's group of $members is gone)"
  else
    step "$name" "FAIL (left running: $(pgrep -g "$group" | tr '\n' ' '))"
    ps -o pid,ppid,pgid,stat,etime,command -p "$(pgrep -g "$group" | paste -sd, -)" 2>/dev/null | sed 's/^/    /'
    kill -KILL -- "-$group" 2>/dev/null
  fi
done

# A forced quit: what is left then, for the record (B-DL-012).
if start_download; then
  kill -KILL "$app"; gone 5
  lasted=0
  while [ $lasted -lt 20 ] && kill -0 "$group" 2>/dev/null; do sleep 1; lasted=$((lasted+1)); done
  if kill -0 "$group" 2>/dev/null; then ytdlp="yt-dlp still runs after 20 s"; else ytdlp="yt-dlp ended by itself within $lasted s"; fi
  echo "a forced quit (SIGKILL)                  $ytdlp; left of its group: $(pgrep -g "$group" | wc -l | tr -d ' '), stopped here (B-DL-012)"
  kill -KILL -- "-$group" 2>/dev/null
fi

if [ $fail != 0 ]; then
  echo "--- macOS $(sw_vers -productVersion) on $(uname -m); the app's processes:"
  pgrep -fl "$PROC" || echo "(none)"
  ls -l "$W"/*.log 2>&1
  echo "--- what the app wrote"
  # Without the graphics adapters, which the window lists over many lines.
  grep -v 'iced_wgpu\|wgpu_core\|wgpu_hal\|naga\|^[[:space:]]\|^[]})]' "$W/out.log" | tail -40
  echo "--- yt-dlp's companions (pid, group, state)"
  for pid in $(cat "$W/companions" 2>/dev/null); do ps -o pid=,pgid=,stat=,ucomm= -p "$pid" 2>/dev/null; done
  tail -20 "$W/err.log" 2>/dev/null
fi
[ $fail = 0 ] && echo "RESULT PASS" || echo "RESULT FAIL"
exit $fail
