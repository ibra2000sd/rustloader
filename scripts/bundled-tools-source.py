#!/usr/bin/env python3
"""Collect the source code of the GPL tools the macOS app bundles.

The .dmg carries yt-dlp's packaged macOS build and the ffmpeg/ffprobe builds
from ffmpeg.martin-riedl.de. Both are licensed under the GPL, version 3 or
later, so each release offers their source beside the .dmg (GPLv3 section
6d). This script makes the two archives that are uploaded with a release:

    ffmpeg-<version>-source.tar    ffmpeg, the libraries its build script
                                   fetches, the crates of the one written in
                                   Rust, and that build script
    yt-dlp-<version>-source.tar    yt-dlp at its tag, the Python packages
                                   its macOS build pins, Python, and the
                                   libraries compiled into those

Run it once per set of pins (RELEASING.md). It only downloads and packs:
nothing it fetches is run. Some files are compared with a checksum their own
project records: rav1e's crates (its Cargo.lock), the Python packages
(PyPI), the libraries of curl-impersonate and of python.org's Python (their
build files) and the JavaScript libraries in yt_dlp_ejs (its
package-lock.json). Every file is also compared with
bundled-tools-source.sha256 beside this script, which records what an
earlier run fetched: for the other files (ffmpeg and its other libraries,
Python, the archives of tags) that is the only check. A file that is not
recorded there stops the run. Each archive holds SOURCES.sha256 and a README
that says what is in it and what is not.
If curl refuses a server's certificate on an older macOS, give it a current
certificate file: CURL_CA_BUNDLE=/path/to/cacert.pem.

usage: scripts/bundled-tools-source.py OUT_DIR
"""
import base64
import hashlib
import io
import json
import re
import subprocess
import sys
import tarfile
from pathlib import Path

# The builds these sources belong to. The tool versions are read from
# build-macos-app.sh; the rest names how those exact builds were made.
# The build script's last commit before both builds (2026-11-20).
BUILD_SCRIPT = "https://git.martin-riedl.de/ffmpeg/build-script.git"
BUILD_SCRIPT_COMMIT = "78d7b7d9ff77fe8442c727636c0386a8a23b6adf"
# The build script takes x264 from its master branch: this was master then.
X264_COMMIT = "0480cb05fa188d37ae87e8f4fd8f1aea3711f7ee"
# Python.framework inside the yt-dlp build.
PYTHON_VERSION = "3.14.7"
# What libzstd.1.dylib inside the yt-dlp build reports. Python's build
# script names its other libraries, not this one.
PYTHON_ZSTD_VERSION = "1.5.7"
# Build tools, not part of the programs; sdl is ffplay's; decklink is off;
# build.sh skips its own libiconv, so the programs use the one in macOS.
NOT_LINKED = {"cmake", "nasm", "ninja", "pkg-config", "sdl", "decklink", "libiconv"}

ROOT = Path(__file__).resolve().parent.parent
PINS = Path(__file__).with_suffix(".sha256")


def pin(name):
    text = (ROOT / "scripts/build-macos-app.sh").read_text()
    return re.search(rf'^{name}="([^"]+)"', text, re.M).group(1)


def fetch(url, dest):
    """Download url to dest. A file already there is kept: a run that failed
    part-way goes on from where it stopped."""
    if dest.exists():
        return True
    dest.parent.mkdir(parents=True, exist_ok=True)
    part = dest.with_name(dest.name + ".part")
    done = subprocess.run(
        ["curl", "-fsSL", "--retry", "3", "-A", "curl", "-o", str(part), url]
    )
    if done.returncode == 0 and part.stat().st_size > 0:
        part.rename(dest)
        return True
    part.unlink(missing_ok=True)
    return False


def checksum(path, algorithm="sha256"):
    digest = hashlib.new(algorithm)
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def fetch_checked(url, dest, recorded):
    """Download url and compare it with the checksum its own project records:
    SHA-256, MD5 where that is all the record has, or npm's sha512-<base64>."""
    if recorded.startswith("sha512-"):
        algorithm, recorded = "sha512", base64.b64decode(recorded[7:]).hex()
    else:
        algorithm = "md5" if len(recorded) == 32 else "sha256"
    if not fetch(url, dest) or checksum(dest, algorithm) != recorded:
        sys.exit(f"{url} is not the file its project records ({recorded})")


def anonymous(member):
    """No account name or id of the machine that packed the archive."""
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member


def pack(folder, readme, sources):
    """sources: (file name, where it came from) pairs, already in folder."""
    known = {}
    if PINS.exists():
        known = dict(line.split()[::-1] for line in PINS.read_text().splitlines()
                     if line and not line.startswith("#"))
    lines, unpinned = [], []
    for name, url in sources:
        found = checksum(folder / name)
        if known.get(name, found) != found:
            sys.exit(f"{name} from {url} is {found}: {PINS.name} has {known[name]}")
        # The build script's archive is made here, by git, from a pinned commit.
        if name not in known and not name.startswith("build-script-"):
            unpinned.append(f"{found}  {name}")
        lines.append(f"{found}  {name}  {url}")
    if unpinned:
        sys.exit(f"not in {PINS.name}: add these lines once you have checked "
                 "where each file came from\n" + "\n".join(unpinned))
    (folder / "SOURCES.sha256").write_text("\n".join(lines) + "\n")
    (folder / "README.txt").write_text(readme)
    out = folder.parent / f"{folder.name}.tar"
    with tarfile.open(out, "w") as tar:
        # Only what is listed: nothing else an earlier run left in the folder.
        for name in ["README.txt", "SOURCES.sha256"] + [name for name, _ in sources]:
            tar.add(folder / name, arcname=f"{folder.name}/{name}", filter=anonymous)
    print(f"{out}  {out.stat().st_size} bytes  sha256 {checksum(out)}")


def ffmpeg(out):
    version = pin("FFMPEG_VERSION")
    builds = [pin("FFMPEG_BUILD_amd64"), pin("FFMPEG_BUILD_arm64")]
    folder = out / f"ffmpeg-{version}-source"
    folder.mkdir(parents=True, exist_ok=True)
    sources = []

    script = folder / "build-script"
    subprocess.run(["rm", "-rf", str(script)], check=True)
    subprocess.run(["git", "clone", "-q", BUILD_SCRIPT, str(script)], check=True)
    subprocess.run(
        ["git", "-C", str(script), "checkout", "-q", BUILD_SCRIPT_COMMIT], check=True
    )
    name = f"build-script-{BUILD_SCRIPT_COMMIT[:7]}.tar.gz"
    subprocess.run(
        ["git", "-C", str(script), "archive", "--format=tar.gz",
         "--prefix=build-script/", "-o", str(folder / name), "HEAD"],
        check=True,
    )
    sources.append((name, f"{BUILD_SCRIPT} at {BUILD_SCRIPT_COMMIT}"))

    records = []
    for arch, build in zip(("amd64", "arm64"), builds):
        url = f"https://ffmpeg.martin-riedl.de/download/macos/{arch}/{build}/versions.txt"
        name = f"versions-{arch}-{build}.txt"
        if not fetch(url, folder / name):
            sys.exit(f"could not fetch {url}")
        sources.append((name, url))
        records.append((folder / name).read_text())

    # Every library, from the address and at the version its build script names.
    versions = {}
    for build_sh in sorted((script / "script").glob("build-*.sh")):
        lib = build_sh.stem[len("build-"):]
        if lib in NOT_LINKED:
            continue
        if lib == "x264":
            lib_version = X264_COMMIT[:7]
        else:
            lib_version = (script / "version" / lib).read_text().strip()
            versions[lib] = lib_version
        short = ".".join(lib_version.split(".")[:2])
        urls = re.findall(r'^\s*download\s+(\S+)\s+"?([^"\s]+)', build_sh.read_text(), re.M)
        for url, saved_as in urls:
            url = (url.replace("$VERSION_WITHOUT_PATCH", short)
                      .replace("$VERSION", lib_version)
                      .replace("master", X264_COMMIT if lib == "x264" else "master"))
            ext = saved_as[saved_as.index(".tar"):]
            name = f"{lib}-{lib_version}{ext}"
            if fetch(url, folder / name):
                sources.append((name, url))
                break
        else:
            sys.exit(f"could not fetch the source of {lib} {lib_version}")
    subprocess.run(["rm", "-rf", str(script)], check=True)
    if versions.get("ffmpeg") != version:
        sys.exit(f"the build script builds ffmpeg {versions.get('ffmpeg')}, not {version}")

    # The builder's record of each build has to name the same versions.
    for record in records:
        seen = dict(re.findall(r"^(\S+) +(\S+)$", record.lower(), re.M))
        differ = {lib: (mine, seen[lib]) for lib, mine in versions.items()
                  if lib in seen and seen[lib] != mine}
        if differ or len(versions.keys() & seen.keys()) < 20:
            sys.exit(f"the build script and versions.txt disagree: {differ}")

    # rav1e is written in Rust: cargo builds it from the crates its
    # Cargo.lock names, each with its checksum.
    rav1e = f"rav1e-{versions['rav1e']}"
    with tarfile.open(folder / f"{rav1e}.tar.gz") as tar:
        lock = tar.extractfile(f"{rav1e}/Cargo.lock").read().decode()
    crates = re.findall(
        r'name = "([^"]+)"\nversion = "([^"]+)"\n'
        r'source = "registry\+https://github\.com/rust-lang/crates\.io-index"\n'
        r'checksum = "([0-9a-f]{64})"', lock)
    if len(crates) != lock.count("\nchecksum = "):
        sys.exit("rav1e's Cargo.lock names a crate that is not from crates.io")
    for crate, crate_version, recorded in crates:
        name = f"{rav1e}-crates/{crate}-{crate_version}.crate"
        url = f"https://static.crates.io/crates/{crate}/{crate}-{crate_version}.crate"
        fetch_checked(url, folder / name, recorded)
        sources.append((name, url))

    pack(folder, f"""Source of the ffmpeg and ffprobe {version} programs inside Rustloader.app
(Contents/Resources/bin), licensed under the GNU General Public License,
version 3 or later.

They are the macOS builds {builds[0]} (Intel) and {builds[1]}
(Apple Silicon) from https://ffmpeg.martin-riedl.de, joined into one file each
with lipo and otherwise unmodified. Rustloader did not compile them, so this
is what the builder's own records name, not sources proved to be its inputs.

Here:
  build-script-*.tar.gz  the builder's build script at the commit both builds
                         were made from: it downloads, configures and builds
                         everything below
  versions-*.txt         the builder's record of each build: ffmpeg's
                         configuration and the versions of its libraries
  the other archives     ffmpeg and the libraries linked into it, each from
                         the address and at the version the build script
                         names. x264 is taken by the build script from its
                         master branch; the archive is the commit that was
                         master when the builds were made
  {rav1e}-crates/   the Rust crates rav1e's Cargo.lock names, from
                         crates.io, each checked against the checksum there.
                         The lock file also names crates only other systems
                         or rav1e's tests use
  SOURCES.sha256         each file's SHA-256 and where it was fetched from

Not here: the build tools the script uses unmodified (cmake, nasm, ninja,
pkg-config, meson, cargo and cargo-c, Apple's compiler); Rust's standard
library, which the Rust compiler builds into rav1e
(https://github.com/rust-lang/rust: the programs name the compiler's commit
in the /rustc/<commit>/ paths they contain); and the libraries of macOS
itself, libiconv among them.
""", sources)


def ytdlp(out):
    version = pin("YTDLP_VERSION")
    folder = out / f"yt-dlp-{version}-source"
    folder.mkdir(parents=True, exist_ok=True)
    sources = []

    url = f"https://github.com/yt-dlp/yt-dlp/archive/refs/tags/{version}.tar.gz"
    name = f"yt-dlp-{version}.tar.gz"
    if not fetch(url, folder / name):
        sys.exit(f"could not fetch {url}")
    sources.append((name, url))

    url = f"https://www.python.org/ftp/python/{PYTHON_VERSION}/Python-{PYTHON_VERSION}.tar.xz"
    python = f"Python-{PYTHON_VERSION}"
    if not fetch(url, folder / f"{python}.tar.xz"):
        sys.exit(f"could not fetch {url}")
    sources.append((f"{python}.tar.xz", url))

    # The packages the macOS build installs, at the versions it pins.
    pins = {}
    with tarfile.open(folder / f"yt-dlp-{version}.tar.gz") as tar:
        for req in ("macos.txt", "macos-curl_cffi.txt"):
            member = f"yt-dlp-{version}/bundle/requirements/{req}"
            text = io.TextIOWrapper(tar.extractfile(member)).read()
            for package, package_version, rest in re.findall(
                r"^([A-Za-z0-9_.-]+)==(\S+)(.*)$", text, re.M
            ):
                if "win32" in rest or "!= 'cpython'" in rest:
                    continue
                pins[package] = package_version
    without_sdist = []
    for package, package_version in sorted(pins.items()):
        api = f"https://pypi.org/pypi/{package}/{package_version}/json"
        listing = subprocess.run(
            ["curl", "-fsSL", "--retry", "3", api], check=True, capture_output=True
        ).stdout
        files = json.loads(listing)["urls"]
        sdist = next((f for f in files if f["packagetype"] == "sdist"), None)
        if sdist is None:
            without_sdist.append(f"{package} {package_version}")
            continue
        fetch_checked(sdist["url"], folder / sdist["filename"], sdist["digests"]["sha256"])
        sources.append((sdist["filename"], sdist["url"]))

    # PyPI's curl_cffi wheel holds a compiled libcurl-impersonate: its
    # Makefile names the release, whose CMakeLists.txt names each library it
    # builds, with a checksum.
    impersonate = impersonate_note = ""
    curl_cffi = f"curl_cffi-{pins['curl-cffi']}" if "curl-cffi" in pins else ""
    if curl_cffi:
        with tarfile.open(folder / f"{curl_cffi}.tar.gz") as tar:
            makefile = tar.extractfile(f"{curl_cffi}/Makefile").read().decode()
        impersonate = "curl-impersonate-" + re.search(r"^VERSION := (\S+)", makefile, re.M).group(1)
        tag = impersonate[len("curl-impersonate-"):]
        url = f"https://github.com/lexiforest/curl-impersonate/archive/refs/tags/v{tag}.tar.gz"
        if not fetch(url, folder / f"{impersonate}.tar.gz"):
            sys.exit(f"could not fetch {url}")
        sources.append((f"{impersonate}.tar.gz", url))
        with tarfile.open(folder / f"{impersonate}.tar.gz") as tar:
            cmake = tar.extractfile(f"{impersonate}/CMakeLists.txt").read().decode()
        values = dict(re.findall(r'^set\((\w+) "([^"]*)"\)', cmake, re.M))
        libraries = [key for key in values if key.endswith("_URL") and f"{key}_HASH" in values]
        if len(libraries) < 5:
            sys.exit(f"{impersonate}/CMakeLists.txt does not name its libraries as expected")
        for key in libraries:
            url = re.sub(r"\$\{(\w+)\}", lambda var: values[var.group(1)], values[key])
            library, file = key[:-len("_URL")].lower(), url.rsplit("/", 1)[1]
            name = f"{impersonate}-libraries/" + (file if file.startswith(library) else f"{library}-{file}")
            fetch_checked(url, folder / name, values[f"{key}_HASH"].split("=")[1])
            sources.append((name, url))
        impersonate_note = f"""
  {impersonate}.tar.gz and {impersonate}-libraries/
                           what the curl_cffi wheel has compiled in:
                           curl-impersonate at the release curl_cffi's
                           Makefile names, and the libraries its
                           CMakeLists.txt names, each checked against the
                           checksum there. The patches it applies to them are
                           in its patches/ folder"""

    # yt_dlp_ejs's solver script has JavaScript libraries built in: its
    # package.json names them and its package-lock.json the npm packages
    # used, with a checksum each. Those hold built files, so each project's
    # source at that version's tag goes beside them.
    ejs_note = ""
    if "yt-dlp-ejs" in pins:
        ejs = f"yt_dlp_ejs-{pins['yt-dlp-ejs']}"
        with tarfile.open(folder / f"{ejs}.tar.gz") as tar:
            package = json.load(tar.extractfile(f"{ejs}/package.json"))
            lock = json.load(tar.extractfile(f"{ejs}/package-lock.json"))["packages"]
        for library in sorted(package["dependencies"]):
            entry = lock[f"node_modules/{library}"]
            if entry.get("dependencies"):
                sys.exit(f"{library} in {ejs} has dependencies of its own: fetch them too")
            name = f"{ejs}-libraries/{entry['resolved'].rsplit('/', 1)[1]}"
            fetch_checked(entry["resolved"], folder / name, entry["integrity"])
            sources.append((name, entry["resolved"]))
            with tarfile.open(folder / name) as tar:
                repository = json.load(tar.extractfile("package/package.json"))["repository"]["url"]
            url = (re.sub(r"^git\+|\.git$", "", repository)
                   + f"/archive/refs/tags/v{entry['version']}.tar.gz")
            name = f"{ejs}-libraries/{library}-{entry['version']}-source.tar.gz"
            if not fetch(url, folder / name):
                sys.exit(f"could not fetch {url}")
            sources.append((name, url))
        ejs_note = f"""
  {ejs}-libraries/
                           the JavaScript libraries built into yt_dlp_ejs's
                           solver script, which its package.json names: the
                           npm packages its package-lock.json names, each
                           checked against the checksum there, and, because
                           those hold built files, each project's source at
                           the tag of that version"""

    # python.org's macOS Python has libraries compiled in: its build script
    # names them, with a checksum each. Tcl/Tk, which that script takes from
    # version variables, is not in yt-dlp's build.
    with tarfile.open(folder / f"{python}.tar.xz") as tar:
        recipes = tar.extractfile(f"{python}/Mac/BuildScript/build-installer.py").read().decode()
    recipes = re.findall(
        r'name="([^"]+)",\s*url="([^"]+)",\s*checksum=["\']([0-9a-f]+)["\']', recipes)
    recipes = [recipe for recipe in recipes if not recipe[0].startswith("Sleepycat")]  # Python 2's
    if len(recipes) < 4:
        sys.exit("Python's build-installer.py does not name its libraries as expected")
    for _, url, recorded in recipes:
        name = f"{python}-libraries/{url.rsplit('/', 1)[1]}"
        fetch_checked(url, folder / name, recorded)
        sources.append((name, url))
    url = (f"https://github.com/facebook/zstd/releases/download/v{PYTHON_ZSTD_VERSION}/"
           f"zstd-{PYTHON_ZSTD_VERSION}.tar.gz")
    name = f"{python}-libraries/zstd-{PYTHON_ZSTD_VERSION}.tar.gz"
    if not fetch(url, folder / name):
        sys.exit(f"could not fetch {url}")
    sources.append((name, url))

    pack(folder, f"""Source of the yt-dlp {version} program inside Rustloader.app
(Contents/Resources/bin/yt-dlp_dir). It is yt-dlp's official macOS build
(yt-dlp_macos.zip of that release), unmodified. yt-dlp itself is released
under the Unlicense; this packaged build includes GPLv3+ licensed code, so
as a whole it is licensed under the GNU General Public License, version 3 or
later. Its components and their licences are listed in
yt-dlp_dir/_internal/THIRD_PARTY_LICENSES.txt inside the app.

Rustloader did not compile it, so this is what yt-dlp's and its components'
own records name, not sources proved to be the build's inputs.

Here:
  yt-dlp-{version}.tar.gz  yt-dlp's repository at the release tag. Its
                           .github/workflows/build.yml (job "macos") and
                           bundle/ are how the build is made;
                           bundle/requirements/macos.txt and
                           macos-curl_cffi.txt pin every package it installs
  {python}.tar.xz   the Python the build embeds
  {python}-libraries/
                           the libraries python.org compiles into its macOS
                           Python, as Mac/BuildScript/build-installer.py in
                           the Python source names them, each checked against
                           the checksum there; and zstd {PYTHON_ZSTD_VERSION}, the version
                           the build's libzstd.1.dylib reports, which that
                           script does not name
  the other archives       the source release of each pinned package, as PyPI
                           lists it. The build installs them as PyPI's binary
                           wheels{impersonate_note}{ejs_note}
  SOURCES.sha256           each file's SHA-256 and where it was fetched from

Not here: the build tools (pip, Cython, the compilers), the libraries of macOS
itself, and Tcl/Tk, which python.org's installer carries and this build does
not.{" Pinned packages PyPI has no source release for: " + ", ".join(without_sdist) + "." if without_sdist else ""}
""", sources)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    target = Path(sys.argv[1])
    ffmpeg(target)
    ytdlp(target)
