#!/usr/bin/env python3
"""Write the licences of the Rust crates compiled into the macOS binary.

Rustloader's executable contains its dependencies, and their licences (MIT,
Apache-2.0, BSD, MPL-2.0 and others) ask that the notice travels with a
binary. The app bundle and the command-line archives carry this file.

usage: scripts/crate-licenses.py OUT_FILE
"""
import hashlib
import json
import subprocess
import sys
from pathlib import Path

NAMES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")


def packages():
    """Every crate cargo resolves for either macOS target."""
    found = {}
    for target in ("x86_64-apple-darwin", "aarch64-apple-darwin"):
        out = subprocess.run(
            ["cargo", "metadata", "--locked", "--format-version", "1",
             "--filter-platform", target],
            check=True, capture_output=True, text=True,
        ).stdout
        meta = json.loads(out)
        nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
        # From Rustloader through ordinary dependencies only: what a test or
        # a build script needs is not in the binary.
        linked, todo = set(), [meta["resolve"]["root"]]
        while todo:
            crate = todo.pop()
            if crate not in linked:
                linked.add(crate)
                todo += [dep["pkg"] for dep in nodes[crate]["deps"]
                         if any(kind["kind"] is None for kind in dep["dep_kinds"])]
        for package in meta["packages"]:
            if package["id"] in linked:
                found[(package["name"], package["version"])] = package
    return [found[key] for key in sorted(found)]


def main(out_file):
    crates, texts = [], {}
    for package in packages():
        label = f"{package['name']} {package['version']}"
        if package["name"] == "rustloader":
            continue
        where = (f"https://crates.io/crates/{package['name']}/{package['version']}"
                 if package.get("source") else "in Rustloader's repository")
        folder = Path(package["manifest_path"]).parent
        shipped = [path for path in sorted(folder.iterdir())
                   if path.is_file() and path.name.upper().startswith(NAMES)]
        for path in shipped:
            text = path.read_text(errors="replace").strip()
            key = hashlib.sha256(" ".join(text.split()).encode()).hexdigest()
            texts.setdefault(key, (text, []))[1].append(label)
        crates.append(
            f"{label}  |  {package.get('license') or 'see its licence file'}  |  {where}"
            + ("" if shipped else "  |  ships no licence file")
        )

    lines = [
        "Rust crates compiled into Rustloader, each under the licence named",
        "beside it. Where a crate offers a choice, Rustloader uses it under the",
        "MIT or Apache-2.0 terms. The source of every crate is at the address",
        "given. The licence texts the crates ship follow the list. A crate that",
        "ships no licence file is under the standard terms of the licence named",
        "beside it. The Rust standard library, also compiled in, is under MIT or",
        "Apache-2.0 (https://github.com/rust-lang/rust).",
        "",
        *crates,
    ]
    for text, users in texts.values():
        lines += ["", "=" * 78, "Shipped with: " + ", ".join(users), "=" * 78, "", text]
    Path(out_file).write_text("\n".join(lines) + "\n")
    print(f"{out_file}: {len(crates)} crates, {len(texts)} licence texts")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
