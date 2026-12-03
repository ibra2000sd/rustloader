#!/bin/bash
# usage: tools/bench/phases.sh <rustloader binary> <reps> [port]
# 200 MiB loopback download through the CLI. Prints wall time, the output
# hash check, CPU, and how long a `.merging` file existed (the merge before
# PERF-2; the whole download after it), seen by polling every 10 ms.
# The payload and outputs live in target/bench (macOS: /usr/bin/time -l).
T=$(cd "$(dirname "$0")" && pwd); RL=$1; REPS=$2; PORT=${3:-18731}
S=$(git -C "$T" rev-parse --show-toplevel)/target/bench
mkdir -p $S/src $S/out
[ -f $S/src/bench200.bin ] || head -c 209715200 /dev/urandom > $S/src/bench200.bin
WANT=$(shasum -a 256 $S/src/bench200.bin | awk '{print $1}')
python3 -I $T/range_server.py $S/src $PORT 0 2>/dev/null & SRV=$!; sleep 1
trap "kill $SRV 2>/dev/null" EXIT
for r in $(seq 1 $REPS); do
  out=$S/out/run; rm -rf $out; mkdir -p $out
  python3 -I - "$out" > $S/out/merge.txt <<'PY' & WATCH=$!
import os, sys, time
d = sys.argv[1]; seen = gone = None; end = time.time() + 120
while time.time() < end:
    merging = any(n.endswith('.merging') for n in os.listdir(d))
    now = time.time()
    if merging and seen is None: seen = now
    if seen is not None and not merging: gone = now; break
    time.sleep(0.01)
print(f"merge={gone - seen:5.2f}s" if seen and gone else "merge=none")
PY
  t0=$(python3 -c 'import time;print(time.time())')
  /usr/bin/time -l "$RL" "http://127.0.0.1:$PORT/bench200.bin" -o $out > $S/out/run.log 2> $S/out/run.err
  rc=$?; t1=$(python3 -c 'import time;print(time.time())')
  kill $WATCH 2>/dev/null; wait $WATCH 2>/dev/null
  f=$(ls $out | grep -v -E '\.(part[0-9]+|merging|rustloader-resume)$' | head -1)
  got=$( [ -n "$f" ] && shasum -a 256 "$out/$f" | awk '{print $1}')
  usr=$(awk '/ user /{for(i=1;i<=NF;i++) if($(i+1)=="user") print $i}' $S/out/run.err)
  sys=$(awk '/ sys/{for(i=1;i<=NF;i++) if($(i+1)=="sys") print $i}' $S/out/run.err)
  rss=$(awk '/maximum resident set size/{print int($1/1048576)}' $S/out/run.err)
  wall=$(python3 -c "print(f'{$t1-$t0:6.2f}')")
  echo "rc=$rc wall=${wall}s $(cat $S/out/merge.txt) cpu=${usr}u+${sys}s rss=${rss}MiB sha=$([ "$got" = "$WANT" ] && echo OK || echo MISMATCH)"
  rm -rf $out
done
