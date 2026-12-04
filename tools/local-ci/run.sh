#!/bin/zsh
# Local CI for Rustloader: the four CI gates, and with --e2e the release-binary
# end-to-end checks. Logs go to target/local-ci/<timestamp>/.
# Every check that touches app data runs under a temporary HOME; the user's real
# data folder is never used.
set -u
ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel) || exit 1
cd "$ROOT"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target} CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4} CARGO_INCREMENTAL=0
STAMP=$(date +%Y%m%d-%H%M%S); LOG=$CARGO_TARGET_DIR/local-ci/$STAMP; mkdir -p "$LOG"
fail=0; step() { printf "%-28s %s\n" "$1" "$2" | tee -a "$LOG/summary.txt"; }
echo "rustloader local CI — $(git rev-parse --short HEAD) $(git branch --show-current) — logs: $LOG" | tee "$LOG/summary.txt"
df -h / | tail -1 | awk '{print "disk free: "$4}' | tee -a "$LOG/summary.txt"

# Another checkout with the same Cargo.toml/Cargo.lock may have left a build
# Cargo would reuse as "Fresh"; drop this crate's artifacts and fingerprints.
for prof in debug release; do
  for d in deps .fingerprint; do
    [ -d "$CARGO_TARGET_DIR/$prof/$d" ] || continue
    find "$CARGO_TARGET_DIR/$prof/$d" -maxdepth 1 \( -name 'rustloader-*' -o -name 'librustloader-*' \
      -o -name 'cli_test-*' -o -name 'execution_test-*' -o -name 'integration-*' -o -name 'orphan_cleanup_test-*' \
      -o -name 'persistence_test-*' -o -name 'quality_acceptance-*' -o -name 'stress_test-*' \) -exec rm -rf {} +
  done
done

cargo test --all > "$LOG/test.log" 2>&1; t=$?
counts=$(grep -E "^test result:" "$LOG/test.log" | awk '{p+=$4; f+=$6} END {print p" passed, "f" failed"}')
step "cargo test --all" "$([ $t -eq 0 ] && echo PASS || echo FAIL) ($counts)"; [ $t -eq 0 ] || fail=1
cargo clippy --all-targets --all-features -- -D warnings > "$LOG/clippy.log" 2>&1; c=$?
step "clippy -D warnings" "$([ $c -eq 0 ] && echo PASS || echo FAIL)"; [ $c -eq 0 ] || fail=1
cargo fmt --all -- --check > "$LOG/fmt.log" 2>&1; f=$?
step "fmt --check" "$([ $f -eq 0 ] && echo PASS || echo FAIL)"; [ $f -eq 0 ] || fail=1
cargo audit > "$LOG/audit.log" 2>&1; a=$?
step "cargo audit" "$([ $a -eq 0 ] && echo PASS || echo FAIL) ($(sed -E 's/\x1b\[[0-9;]*m//g' "$LOG/audit.log" | grep -oE '[0-9]+ (vulnerabilit[a-z]+|allowed warnings?)' | tr '\n' ' '))"; [ $a -eq 0 ] || fail=1

if [ "${1:-}" = "--e2e" ]; then
  cargo build -q --release > "$LOG/release.log" 2>&1 || { step "release build" FAIL; exit 1; }
  B=$CARGO_TARGET_DIR/release/rustloader; W=$LOG/e2e; mkdir -p "$W"
  sqlite_new=$(strings -a "$B" | grep -c '^2026-10-16 14:45:20 555e07ef'); sqlite_old=$(strings -a "$B" | grep -c '^2024-05-23 13:25:27 96c92aba')
  step "release: SQLite 3.54.1 only" "$([ $sqlite_new -ge 1 ] && [ $sqlite_old -eq 0 ] && echo PASS || { fail=1; echo FAIL; })"
  head -c 4194304 /dev/urandom > "$W/payload.bin"; want=$(shasum -a 256 "$W/payload.bin" | cut -c1-64)
  # The server must not hold the $(...) pipe open, or the substitution waits for it to exit.
  srv() { python3 -I "$ROOT/tools/local-ci/http_fixture.py" "$W/payload.bin" "$@" > "$W/srv-$1.log" 2>&1 & echo $!; }
  fakehome() { local h=$W/$1; mkdir -p "$h/Library/Preferences" "$h/Downloads"; echo "$h"; }

  # A server-named rustloader.db-wal aimed at the data folder is refused.
  H=$(fakehome home1); D="$H/Library/Application Support/Rustloader"; P=$(srv 18201 --name rustloader.db-wal); sleep 1
  HOME=$H perl -e 'alarm 150; exec @ARGV' "$B" "http://127.0.0.1:18201/dl" -o "$D" > "$W/e1.log" 2>&1
  e1=$([ ! -e "$D/rustloader.db-wal" ] && grep -q "refusing to use output directory" "$W/e1.log" && echo PASS || echo FAIL)
  HOME=$H perl -e 'alarm 150; exec @ARGV' "$B" "http://127.0.0.1:18201/dl" -o "$H/Downloads" > "$W/e1b.log" 2>&1
  got=$(shasum -a 256 "$H/Downloads/rustloader.db-wal" 2>/dev/null | cut -c1-64); kill $P
  step "e2e: data-folder write refused" "$e1"; step "e2e: same file elsewhere saves" "$([ "$got" = "$want" ] && echo PASS || echo FAIL)"
  [ "$e1" = PASS ] && [ "$got" = "$want" ] || fail=1

  # A yt-dlp.conf in the working directory is not loaded (harmless marker).
  if command -v yt-dlp >/dev/null; then
    mkdir -p "$W/cwd" "$W/out"; printf -- '--print-to-file "%%(id)s" %s\n' "$W/MARKER" > "$W/cwd/yt-dlp.conf"
    P=$(srv 18202 --page); sleep 1
    # Sanity: plain yt-dlp in that folder does load the config, so the check below can fail.
    (cd "$W/cwd" && perl -e 'alarm 60; exec @ARGV' yt-dlp --dump-json --no-download "http://127.0.0.1:18202/page.html" >/dev/null 2>&1)
    sane=$([ -e "$W/MARKER" ] && echo yes || echo no); rm -f "$W/MARKER"
    (cd "$W/cwd" && perl -e 'alarm 150; exec @ARGV' "$B" "http://127.0.0.1:18202/page.html" -o "$W/out" > "$W/e4.log" 2>&1); kill $P
    ran=$(grep -c "yt-dlp" "$W/e4.log")
    e4=$([ "$sane" = yes ] && [ ! -e "$W/MARKER" ] && [ -n "$(ls "$W/out" 2>/dev/null)" ] && echo PASS || echo FAIL)
    step "e2e: cwd yt-dlp.conf ignored" "$e4 (sanity=$sane, saved=$(ls "$W/out" | head -1))"; [ "$e4" = PASS ] || fail=1
  else step "e2e: cwd yt-dlp.conf ignored" "SKIPPED (no yt-dlp)"; fi

  # GUI start refuses a stray WAL (database never opened, file untouched).
  H=$(fakehome home2); D="$H/Library/Application Support/Rustloader"; mkdir -p "$D"; head -c 4096 /dev/urandom > "$D/rustloader.db-wal"; h0=$(shasum -a 256 "$D/rustloader.db-wal")
  HOME=$H "$B" > "$W/e2.log" 2>&1 & G=$!; sleep 8; kill $G 2>/dev/null; wait $G 2>/dev/null
  e2=$(grep -q "^ERROR: Rustloader found a file it did not create" "$W/e2.log" && [ ! -e "$D/rustloader.db" ] && [ "$(shasum -a 256 "$D/rustloader.db-wal")" = "$h0" ] && echo PASS || echo FAIL)
  step "e2e: stray WAL refused" "$e2"; [ "$e2" = PASS ] || fail=1

  # A database file that isn't one: reported, then the dialog waits on screen.
  # Left alone, the file stays exactly as it was, with only the instance lock
  # (I-14) beside it. Answered OK, the file is renamed aside and the app
  # restarts itself (stopped here by its exact path).
  H=$(fakehome home4); D="$H/Library/Application Support/Rustloader"; mkdir -p "$D"; chmod 700 "$D"; head -c 8192 /dev/urandom > "$D/rustloader.db"; h0=$(shasum -a 256 "$D/rustloader.db")
  HOME=$H "$B" > "$W/e5.log" 2>&1 & G=$!; sleep 8; kill $G 2>/dev/null; wait $G 2>/dev/null
  moved=$(ls "$D" | grep -c '^rustloader\.db\.unreadable-')
  if [ "$moved" -gt 0 ]; then sleep 4; pkill -xf "$B"; sleep 1; fi
  e5=$(grep -q "^ERROR: Rustloader could not open its database" "$W/e5.log" && ! grep -q "panicked" "$W/e5.log" \
    && { { [ "$moved" = 0 ] && [ "$(shasum -a 256 "$D/rustloader.db")" = "$h0" ] && [ "$(ls -A "$D" | tr '\n' ' ')" = "rustloader.db rustloader.lock " ]; } \
      || { [ "$moved" = 1 ] && grep -q "^Moved the unreadable database" "$W/e5.log" && [ -s "$D/rustloader.db" ]; }; } && echo PASS || echo FAIL)
  step "e2e: unreadable DB reported" "$e5 ($([ "$moved" = 0 ] && echo "dialog left open" || echo "OK chosen: moved aside, restarted"))"; [ "$e5" = PASS ] || fail=1

  # Normal GUI start creates its data, folder owner-only.
  H=$(fakehome home3); D="$H/Library/Application Support/Rustloader"; mkdir -p "$D"; chmod 755 "$D"
  HOME=$H "$B" > "$W/e3.log" 2>&1 & G=$!; sleep 12; alive=$(ps -p $G >/dev/null && echo yes || echo no); kill $G 2>/dev/null; wait $G 2>/dev/null
  mode=$(stat -f '%Lp' "$D" 2>/dev/null || stat -c '%a' "$D")
  e3=$([ "$alive" = yes ] && [ -e "$D/rustloader.db" ] && [ "$mode" = 700 ] && echo PASS || echo FAIL)
  step "e2e: normal start, 0700" "$e3 (mode $mode)"; [ "$e3" = PASS ] || fail=1
fi
step "RESULT" "$([ $fail -eq 0 ] && echo PASS || echo FAIL)"
exit $fail
