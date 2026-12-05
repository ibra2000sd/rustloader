#!/usr/bin/env python3
"""Start a packaged Rustloader under a temporary HOME and print how long it
takes to start and what it uses at rest. The user's own data folder is never
touched, and nothing is downloaded. Needs a logged-in desktop.

usage: tools/bench/app_at_rest.py path/to/Rustloader.app [seconds at rest]

The numbers it printed are in docs/engineering/m2/PERFORMANCE.md.
"""
import os
import plistlib
import subprocess
import sys
import tempfile
import time

app = os.path.abspath(sys.argv[1])
rest = float(sys.argv[2]) if len(sys.argv) > 2 else 30.0
with open(os.path.join(app, "Contents/Info.plist"), "rb") as plist:
    program = os.path.join(app, "Contents/MacOS", plistlib.load(plist)["CFBundleExecutable"])


def run(*command):
    return subprocess.run(command, capture_output=True, text=True, timeout=60).stdout


with tempfile.TemporaryDirectory(prefix="rl-rest.") as home:
    os.makedirs(os.path.join(home, "Library/Preferences"))
    log = os.path.join(home, "out.log")
    # The program itself, not `open`: macOS then registers nothing for it.
    with open(log, "wb") as out:
        started = time.monotonic()
        child = subprocess.Popen([program], env={**os.environ, "HOME": home}, stdout=out, stderr=out)
    try:
        seen = {}
        marks = {"download service": "BackendActor started", "first log line": ""}
        while len(seen) < len(marks) and time.monotonic() - started < 120 and child.poll() is None:
            with open(log, errors="replace") as text:
                text = text.read()
            for name, mark in marks.items():
                if name not in seen and text and mark in text:
                    seen[name] = time.monotonic() - started
            time.sleep(0.01)
        if child.poll() is not None:
            sys.exit(f"the app ended with {child.returncode}; its output:\n{open(log, errors='replace').read()[-2000:]}")
        for name in marks:
            print(f"{name + ' after':28} {seen.get(name, float('nan')):.2f} s")
        time.sleep(rest)
        pid = str(child.pid)
        rss, cpu = run("ps", "-o", "rss=,time=", "-p", pid).split()
        print(f"{'memory at rest':28} {int(rss) / 1024:.0f} MiB after {rest:.0f} s")
        print(f"{'processor time so far':28} {cpu}")
        print(f"{'open files':28} {len(run('lsof', '-p', pid).splitlines()) - 1}")
        # The second sample is the one that covers an interval.
        top = run("top", "-l", "2", "-s", "5", "-pid", pid, "-stats", "cpu,power").split()
        print(f"{'over five seconds at rest':28} {top[-2]} % of one core, top's power figure {top[-1]}")
    finally:
        child.terminate()
        asked = time.monotonic()
        try:
            child.wait(timeout=15)
            print(f"{'ended after SIGTERM':28} {time.monotonic() - asked:.2f} s")
        except subprocess.TimeoutExpired:
            child.kill()
            print("the app did not end 15 s after SIGTERM and was killed")
