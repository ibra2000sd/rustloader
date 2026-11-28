#!/bin/bash
# usage: run_bench.sh <cap_MBps> <port> <reps>
S=$(cd "$(dirname "$0")" && pwd); CAP=$1; PORT=$2; REPS=$3
# Binary under test; build it first with `cargo build --release`.
RL=${RL:-$(git -C "$S" rev-parse --show-toplevel)/target/release/rustloader}
# 200 MiB of random bytes, generated once.
mkdir -p $S/src $S/out
[ -f $S/src/bench200.bin ] || head -c 209715200 /dev/urandom > $S/src/bench200.bin
URL="http://127.0.0.1:$PORT/bench200.bin"; WANT=$(shasum -a 256 $S/src/bench200.bin | awk '{print $1}')
python3 $S/range_server.py $S/src $PORT $CAP 2>/dev/null & SRV=$!; sleep 1
trap "kill $SRV 2>/dev/null" EXIT
run() { # name, command...
  local name=$1; shift; local out=$S/out/$name; rm -rf $out; mkdir -p $out
  local t0=$(python3 -c 'import time;print(time.time())')
  /usr/bin/time -l "$@" > $S/out/$name.log 2> $S/out/$name.time
  local rc=$?; local t1=$(python3 -c 'import time;print(time.time())')
  local f=$(ls -t $out 2>/dev/null | grep -v -E '\.(part[0-9]+|merging|rustloader-resume)$' | head -1)
  local got=$( [ -n "$f" ] && shasum -a 256 "$out/$f" | awk '{print $1}')
  local rss=$(awk '/maximum resident set size/{print int($1/1048576)}' $S/out/$name.time)
  local usr=$(awk '/ user /{for(i=1;i<=NF;i++) if($(i+1)=="user") print $i}' $S/out/$name.time)
  local sys=$(awk '/ sys/{for(i=1;i<=NF;i++) if($(i+1)=="sys") print $i}' $S/out/$name.time)
  python3 - "$name" "$t0" "$t1" "$rc" "$got" "$WANT" "$rss" "$usr" "$sys" <<'PY'
import sys
n,t0,t1,rc,got,want,rss,usr,sys_=sys.argv[1:]
el=float(t1)-float(t0)
print(f"{n:<14} rc={rc} {el:7.2f}s {200/el:7.1f} MiB/s  rss={rss}MiB  cpu(u+s)={usr}+{sys_}s  sha={'OK' if got==want else 'MISMATCH'}")
PY
  rm -rf $out
}
for r in $(seq 1 $REPS); do
  run "curl-1conn"   curl -s -o $S/out/curl-1conn/bench200.bin "$URL"
  run "aria2c-16"    aria2c -x16 -s16 -k1M --file-allocation=none --summary-interval=0 -q --allow-overwrite=true -d $S/out/aria2c-16 -o bench200.bin "$URL"
  run "rustloader"   $RL "$URL" -o $S/out/rustloader
done
