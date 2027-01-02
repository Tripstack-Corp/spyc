#!/usr/bin/env python3
"""The release archives: each holds its own target's spyc and spyc-jar, and
carries every other target's under lib/spyc/targets/<triple>, where spyc looks
for what to put on a remote host of that target (src/remote/binaries.rs).
LICENSE, README.md and THIRD-PARTY-LICENSES, the notices of what is built into
all of those programs (scripts/licence_notices.py), go beside them.

    release_archives.py stage NAME --spyc FILE --jar FILE --commit SHA --out DIR
    release_archives.py pack  --tag TAG --commit SHA --staged DIR --out DIR
    release_archives.py check --tag TAG --commit SHA --dir DIR
    release_archives.py notices DIR [--of-a-release]

`stage` runs where NAME's programs can run: it copies the two into
DIR/<triple>, writes what that spyc-jar's own `build-info` printed beside them,
and a SHA256SUMS of the three. `pack` builds nothing: it takes every target's
staged directory, checks each file against that SHA256SUMS, and packs the
archives. `check` reads the archives back, and fails unless there is one for
each target in scripts/release-targets.toml, each holds exactly the files it should,
a target's programs are the same bytes in all of them, every build-info names
the commit SHA, and the notices are for every target. `pack` ends with it too.
`notices` checks DIR/THIRD-PARTY-LICENSES as `pack` does, for `make deb`; with
`--of-a-release`, for apt.yml, only that the file is whole.

`stage --read-build-info` is for a local build (`make install-targets`): the
build of a spyc-jar that can't run here is read out of the file. A release
never uses it.
"""

import argparse
import hashlib
import io
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import time

ROOT = Path(__file__).resolve().parent.parent
CARRIED = "lib/spyc/targets"
PROGRAMS = ("spyc", "spyc-jar")
# What a target's directory holds, and each file's mode.
FILES = {"spyc": 0o755, "spyc-jar": 0o755, "build-info": 0o644}
NOTICES = "THIRD-PARTY-LICENSES"
BESIDE = ("LICENSE", "README.md", NOTICES)
SUMS = "SHA256SUMS"


def targets():
    """Every target a release ships: its triple by its name."""
    # A pattern, not `tomllib`: that needs Python 3.11, and macOS ships 3.9.
    text = (ROOT / "scripts/release-targets.toml").read_text(encoding="utf-8")
    return dict(re.findall(r'^([\w-]+) = "([\w-]+)"$', text, re.M))


def archive_name(tag, target):
    return f"spyc-{tag}-{target}.tar.gz"


def fail(why):
    sys.exit(f"release_archives: {why}")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def checked_build(said, commit, whose):
    """`said`, when it is a build-info of `commit`: the commit it was built
    from, shortened as git does, and when."""
    lines = said.splitlines()
    if len(lines) != 2 or not all(line.strip() for line in lines):
        fail(f"{whose}: build-info isn't two lines, a commit and a time: {said!r}")
    if len(lines[0]) < 7 or not commit.startswith(lines[0]):
        fail(f"{whose}: build-info names the commit {lines[0]}, not {commit}")
    return said


def checked_notices(data, whose, of_a_release=False):
    """Fails unless the notices are whole, made from this checkout's Cargo.lock
    and for every target, as an archive's programs are. Those `of_a_release`
    are of its own Cargo.lock and targets."""
    head, _, rest = data.decode(errors="replace").partition("\nPARTS\n")
    if "\nTEXTS\n" not in "\n" + rest or not rest.endswith("\nEND\n"):
        fail(f"{whose}: {NOTICES} is cut short: it lacks its PARTS, its TEXTS or its END")
    if of_a_release:
        return
    if f"Cargo.lock {sha256((ROOT / 'Cargo.lock').read_bytes())}\n" not in head:
        fail(f"{whose}: {NOTICES} is of another Cargo.lock: run `make licences` again")
    left_out = [triple for triple in targets().values() if triple not in head]
    if left_out:
        fail(f"{whose}: {NOTICES} isn't for {', '.join(left_out)}")


def read_build(jar, commit):
    """The build-info of a spyc-jar that can't run here, read from the file.
    Only a guess: the far side runs the program and compares."""
    data = jar.read_bytes()
    times = set(re.findall(rb"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC", data))
    # The time may follow the commit with nothing between: its digits are no
    # part of the commit.
    for built in times:
        data = data.replace(built, b"\0")
    commits = {commit[:n] for n in range(7, 41) if commit[:n].encode() in data}
    if len(times) != 1 or not commits:
        fail(f"{jar}: no one build-info can be read from it for {commit}")
    return f"{max(commits, key=len)}\n{times.pop().decode()}\n"


def stage(args):
    triple = targets().get(args.target) or fail(f"{args.target} is not in scripts/release-targets.toml")
    at = Path(args.out) / triple
    shutil.rmtree(at, ignore_errors=True)
    at.mkdir(parents=True)
    try:
        for name, source in (("spyc", args.spyc), ("spyc-jar", args.jar)):
            shutil.copyfile(source, at / name)
            (at / name).chmod(FILES[name])
        try:
            r = subprocess.run([str((at / "spyc-jar").resolve()), "build-info"], capture_output=True, text=True)
            said, why = (r.stdout, f"it ended with {r.returncode}: {r.stderr.strip()}") if r.returncode else (r.stdout, "")
        except (OSError, UnicodeDecodeError) as e:
            said, why = "", str(e)
        if why and args.read_build_info:
            said, why = read_build(at / "spyc-jar", args.commit), ""
        if why:
            fail(f"{args.target}: spyc-jar build-info doesn't run here: {why}")
        (at / "build-info").write_text(checked_build(said, args.commit, args.target), encoding="utf-8")
        sums = "".join(f"{sha256((at / name).read_bytes())}  {name}\n" for name in FILES)
        (at / SUMS).write_text(sums, encoding="utf-8")
    except (SystemExit, OSError):
        shutil.rmtree(at, ignore_errors=True)
        raise
    print(f"{at}:\n{sums}{said}", end="")


def staged(directory, triple, commit):
    """The files staged for `triple`, each as its SHA256SUMS says."""
    at = Path(directory) / triple
    try:
        sums = dict(reversed(line.split("  ", 1)) for line in (at / SUMS).read_text(encoding="utf-8").splitlines())
        files = {name: (at / name).read_bytes() for name in FILES}
    except (OSError, ValueError) as e:
        fail(f"{triple} is not staged whole: {e}")
    for name, data in files.items():
        if sums.get(name) != sha256(data):
            fail(f"{triple}/{name} isn't the file that was staged: it is {sha256(data)}, not {sums.get(name)}")
    checked_build(files["build-info"].decode(errors="replace"), commit, triple)
    return files


def pack(args):
    known = targets()
    files = {target: staged(args.staged, triple, args.commit) for target, triple in known.items()}
    try:
        beside = {name: (Path(args.beside) / name).read_bytes() for name in BESIDE}
    except OSError as e:
        fail(f"{e} (`make licences` makes {NOTICES})")
    checked_notices(beside[NOTICES], args.beside)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    now = int(time.time())
    for target in known:
        held = [(name, files[target][name], FILES[name]) for name in PROGRAMS]
        held += [(name, data, 0o644) for name, data in beside.items()]
        held += [(f"{CARRIED}/{known[other]}/{name}", files[other][name], mode)
                 for other in known if other != target for name, mode in FILES.items()]
        with tarfile.open(out / archive_name(args.tag, target), "w:gz", format=tarfile.USTAR_FORMAT) as t:
            for name, data, mode in held:
                info = tarfile.TarInfo(name)
                info.size, info.mode, info.mtime = len(data), mode, now
                t.addfile(info, io.BytesIO(data))
    check(argparse.Namespace(tag=args.tag, commit=args.commit, dir=out))


def contents(archive):
    """Each file in `archive`: its bytes and mode, by name."""
    found = {}
    try:
        with tarfile.open(archive) as t:
            for m in t.getmembers():
                if not m.isfile() or m.name in found:
                    fail(f"{archive.name}: {m.name} isn't one plain file")
                found[m.name] = (t.extractfile(m).read(), m.mode)
    except (OSError, tarfile.TarError) as e:
        fail(f"{archive.name}: {e}")
    return found


def check(args):
    known = targets()
    want = {archive_name(args.tag, target) for target in known}
    there = {p.name for p in Path(args.dir).glob("spyc-*")}
    if there != want:
        fail(f"{args.dir} holds {sorted(there)}, not {sorted(want)}")
    # Each target's files as the first archive that has them holds them.
    first = {}
    for target in known:
        name = archive_name(args.tag, target)
        found = contents(Path(args.dir) / name)
        modes = {program: FILES[program] for program in PROGRAMS} | {beside: 0o644 for beside in BESIDE}
        of = {program: (target, program) for program in PROGRAMS}
        for other, triple in known.items():
            if other != target:
                modes.update({f"{CARRIED}/{triple}/{file}": mode for file, mode in FILES.items()})
                of.update({f"{CARRIED}/{triple}/{file}": (other, file) for file in FILES})
        if found.keys() != modes.keys():
            fail(f"{name}: missing {sorted(modes.keys() - found.keys())}, "
                 f"not wanted {sorted(found.keys() - modes.keys())}")
        checked_notices(found[NOTICES][0], name)
        for path, (data, mode) in found.items():
            if mode != modes[path]:
                fail(f"{name}: {path} has the mode {mode:o}, not {modes[path]:o}")
            if path in of and first.setdefault(of[path], (name, sha256(data)))[1] != sha256(data):
                fail(f"{name}: {path} isn't the {' '.join(of[path])} that {first[of[path]][0]} holds")
            if path.endswith("/build-info"):
                checked_build(data.decode(errors="replace"), args.commit, f"{name}: {path}")
        size = (Path(args.dir) / name).stat().st_size
        print(f"{name}: {size / 1e6:.1f} MB, {sum(len(data) for data, _ in found.values()) / 1e6:.1f} MB unpacked")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    p = commands.add_parser("stage")
    p.add_argument("target")
    for option in ("--spyc", "--jar", "--commit", "--out"):
        p.add_argument(option, required=True)
    p.add_argument("--read-build-info", action="store_true")
    p.set_defaults(run=stage)
    p = commands.add_parser("pack")
    for option in ("--tag", "--commit", "--staged", "--out"):
        p.add_argument(option, required=True)
    p.add_argument("--beside", default=ROOT, help=f"where {', '.join(BESIDE)} are (the checkout)")
    p.set_defaults(run=pack)
    p = commands.add_parser("check")
    for option in ("--tag", "--commit", "--dir"):
        p.add_argument(option, required=True)
    p.set_defaults(run=check)
    p = commands.add_parser("notices")
    p.add_argument("dir")
    p.add_argument("--of-a-release", action="store_true")
    p.set_defaults(run=lambda a: checked_notices((Path(a.dir) / NOTICES).read_bytes(), a.dir, a.of_a_release))
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
