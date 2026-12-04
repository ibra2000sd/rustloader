"""usage: [CAP=<MB/s per connection>] tools/bench/ab.py <rounds> <seed> <name=binary> [<name=binary> ...]
Compares binaries on the benchmark download (200 MiB over loopback through the
CLI, a fresh server per run, the output hash checked). Inside each round the
binaries run in a random order, so a periodic disturbance can't fall on one of
them every time, and every failed segment request is counted from the run's
own log: one costs a retry of 2 s or more. Give the same binary twice, under
two names, to see how far two identical arms differ. Each run also reports the
process's own peak memory (macOS `/usr/bin/time -l`). A run that fails or saves
the wrong bytes is left out of the summary and makes the script exit 1.
Payload and outputs: target/bench."""
import hashlib, os, random, re, shutil, statistics, subprocess, sys, tempfile, time
HERE = os.path.dirname(os.path.abspath(__file__))
S = os.path.join(HERE, '..', '..', 'target', 'bench'); SRC = S + '/src'; OUT = S + '/out/ab'
rounds, seed = int(sys.argv[1]), int(sys.argv[2])
arms = dict(a.split('=', 1) for a in sys.argv[3:])
PORT = 18733; CAP = os.environ.get('CAP', '0')
def sha(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for block in iter(lambda: f.read(1 << 20), b''): h.update(block)
    return h.hexdigest()
os.makedirs(SRC, exist_ok=True)
if not os.path.isfile(SRC + '/bench200.bin'):
    with open(SRC + '/bench200.bin', 'wb') as f: f.write(os.urandom(209715200))
want = sha(SRC + '/bench200.bin')
home = tempfile.mkdtemp(prefix='benchhome.')
os.makedirs(home + '/Library/Preferences'); os.makedirs(home + '/Downloads')
env = dict(os.environ, HOME=home)
print('seed', seed, 'cap', CAP, 'MB/s per connection (0 = none), load', os.getloadavg(), flush=True)
for name, binary in arms.items(): print(name, '=', binary, sha(binary)[:16], flush=True)
rng = random.Random(seed); good = {name: {} for name in arms}; bad = 0
for r in range(1, rounds + 1):
    order = list(arms); rng.shuffle(order)
    for name in order:
        shutil.rmtree(OUT, ignore_errors=True); os.makedirs(OUT)
        server = subprocess.Popen([sys.executable, '-I', HERE + '/range_server.py', SRC, str(PORT), CAP],
                                  stderr=subprocess.DEVNULL)
        time.sleep(1)
        start = time.time()
        p = subprocess.run(['/usr/bin/time', '-l', arms[name], f'http://127.0.0.1:{PORT}/bench200.bin', '-o', OUT],
                           capture_output=True, env=env)
        wall = time.time() - start
        server.terminate(); server.wait()
        log = re.sub(r'\x1b\[[0-9;]*m', '', (p.stdout + p.stderr).decode(errors='replace'))
        fails = re.findall(r'(Segment \d+) download failed \((attempt \d+, \d+ bytes)', log)
        peak = re.search(r'(\d+)\s+peak memory footprint', log)
        mem = int(peak.group(1)) / 1048576 if peak else float('nan')
        files = [f for f in os.listdir(OUT) if not re.search(r'\.(part\d+|merging|rustloader-resume)$', f)]
        ok = bool(files) and sha(os.path.join(OUT, files[0])) == want
        if ok and p.returncode == 0: good[name][r] = (wall, len(fails), mem)
        else: bad += 1
        print(f"r{r:02d} {name} rc={p.returncode} wall={wall:5.2f}s fails={len(fails)} mem={mem:.1f}MiB "
              f"sha={'OK' if ok else 'MISMATCH'}" + ''.join(f' [{s}, {a}]' for s, a in fails), flush=True)
shutil.rmtree(OUT, ignore_errors=True); shutil.rmtree(home, ignore_errors=True)
first = next(iter(arms))
for name, rs in good.items():
    if not rs: continue
    walls = [w for w, _, _ in rs.values()]; mems = [m for _, _, m in rs.values()]
    print(f'{name}: n={len(rs)} median {statistics.median(walls):.2f}s mean {statistics.mean(walls):.2f}s '
          f'min {min(walls):.2f}s max {max(walls):.2f}s, runs with a failed request: '
          f'{sum(1 for _, f, _ in rs.values() if f)}, peak memory {min(mems):.1f}-{max(mems):.1f} MiB')
    d = [rs[r][0] - good[first][r][0] for r in rs if r in good[first]]
    if name != first and len(d) > 1:
        print(f'  {name} - {first}, paired by round: mean {statistics.mean(d):+.3f}s, '
              f'standard error {statistics.stdev(d) / len(d) ** 0.5:.3f}s, n={len(d)}')
print('end load', os.getloadavg(), '| runs left out:', bad)
sys.exit(1 if bad else 0)
