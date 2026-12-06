#!/usr/bin/env python3
"""Drive every released `spyc` and `spyc-jar` with this build (the 3.0 review's A8, F4).

A released jar is an old image for as long as its program runs, and a
released spyc, its MCP proxy and its `spyc attach` run on beside a later
install, so every release from 3.0.0-rc.1 on, rcs included, is a fixture:
its `spyc` and `spyc-jar` fetched from the release's own tarball for this
machine (macOS on Apple silicon, Linux's static musl build), kept under
`--cache`, and handed to `tests/jar_compat.rs` as `SPYC_JAR_OLD_BIN` and
`SPYC_OLD_BIN`, one `cargo test` each. `release.yml` prunes no release from
3.0.0-rc.1 on, so a release tag with no release, or a release whose tarball
can't be had, fails the run rather than skip it. With no release yet, the
tests run once against this build's own binaries. `make test-jar-compat`
runs it; it needs `gh`.
"""

import argparse
import json
import os
import platform
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

REPO = "Tripstack-Corp/spyc"
# The variables tests/jar_compat.rs reads for the released binaries to drive.
ENV = "SPYC_JAR_OLD_BIN"
SPYC_ENV = "SPYC_OLD_BIN"
# The one it reads for a jar built to differ (`make test-jar-differ`).
DIFFER_ENV = "SPYC_JAR_DIFFER_BIN"
# The binaries a release's tarball holds that are fixtures.
BINARIES = ("spyc", "spyc-jar")
# The first release that ships a jar: 3.0.0-rc.1.
FIRST = (3, 0, 0, 0, 1)


def version_of(tag):
    """`tag`'s place in release order, a release after each of its rcs; None
    for a tag that is neither a release nor an rc (`-alpha`, `-beta`)."""
    m = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?", tag)
    if not m:
        return None
    major, minor, patch, rc = m.groups()
    stable = rc is None
    return (int(major), int(minor), int(patch), 1 if stable else 0, 0 if stable else int(rc))


def is_fixture(tag):
    return (version_of(tag) or (0,)) >= FIRST


def fixture_tags(releases):
    """Every release and rc from `FIRST` on, oldest first, from
    `gh release list --json tagName,isPrerelease,isDraft`."""
    tags = [r["tagName"] for r in releases if not r.get("isDraft") and is_fixture(r["tagName"])]
    return sorted(tags, key=version_of)


def missing(tags, released):
    """The tags from `FIRST` on with no release."""
    return sorted((t for t in tags if is_fixture(t) and t not in released), key=version_of)


def publishing(runs):
    """Whether `release.yml`'s runs for a tag, from
    `gh run list --json status`, are still publishing it: one not yet
    completed. A tag with no release and no such run has lost its fixture."""
    return any(r.get("status") != "completed" for r in runs)


def release_runs(tag):
    """`release.yml`'s runs for `tag`."""
    return gh_json(["run", "list", "--repo", REPO, "--workflow", "release.yml",
                    "--branch", tag, "--limit", "20", "--json", "status,conclusion"])


def asset(tag, system, machine):
    """The release tarball that holds this machine's `spyc` and `spyc-jar`."""
    if system == "Darwin":
        if machine not in ("arm64", "aarch64"):
            raise SystemExit(f"no release tarball for Intel Macs ({machine}): spyc no longer ships one")
        return f"spyc-{tag}-macos-aarch64.tar.gz"
    arch = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}.get(machine)
    if system == "Linux" and arch:
        return f"spyc-{tag}-linux-{arch}.tar.gz"
    raise SystemExit(f"no release tarball for {system} {machine}")


def fetch(tag, cache):
    """`tag`'s binaries, fetched into `cache` once: a map from each name in
    `BINARIES` to its path."""
    found = {name: cache / tag / name for name in BINARIES}
    if all(p.is_file() for p in found.values()):
        return found
    name = asset(tag, platform.system(), platform.machine())
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["gh", "release", "download", tag, "--repo", REPO,
                        "--pattern", name, "--dir", d], check=True)
        with tarfile.open(Path(d) / name) as t:
            for binary, path in found.items():
                try:
                    member = t.extractfile(binary)
                except KeyError:
                    member = None
                if member is None:
                    raise SystemExit(f"{tag}: {name} holds no {binary}")
                path.parent.mkdir(parents=True, exist_ok=True)
                part = path.with_suffix(".part")
                part.write_bytes(member.read())
                part.chmod(0o755)
                part.rename(path)
    return found


def gh_json(args):
    out = subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout
    return json.loads(out)


def remote_tags():
    """Every `v` tag on GitHub."""
    refs = gh_json(["api", "--paginate", f"repos/{REPO}/git/matching-refs/tags/v"])
    return [r["ref"].removeprefix("refs/tags/") for r in refs]


def compat(env, label):
    """`tests/jar_compat.rs`, its ignored tests too, under `env`."""
    print(f"→ {label}", flush=True)
    r = subprocess.run(["cargo", "test", "--locked", "--test", "jar_compat", "--",
                        "--include-ignored"], env=env)
    if r.returncode != 0:
        print(f"{label}: jar_compat failed", file=sys.stderr)
    return r.returncode


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--cache", required=True, type=Path)
    p.add_argument("--differ", required=True, type=Path,
                   help="a spyc-jar built to differ, for the downgrade it refuses")
    args = p.parse_args()
    if not args.differ.is_file():
        raise SystemExit(f"no jar built to differ at {args.differ}")
    base = dict(os.environ, **{DIFFER_ENV: str(args.differ)})
    releases = gh_json(["release", "list", "--repo", REPO, "--limit", "1000",
                        "--json", "tagName,isPrerelease,isDraft"])
    tags = fixture_tags(releases)
    unreleased = missing(remote_tags(), tags)
    lost = [t for t in unreleased if not publishing(release_runs(t))]
    if lost:
        raise SystemExit(f"release tags with no release, their fixtures lost: {', '.join(lost)}")
    for tag in unreleased:
        print(f"{tag}: release.yml is still publishing it; its fixture is driven once published")
    if not tags:
        print("no release from 3.0.0-rc.1 on yet: driving this build's own binaries")
        return compat(base, "this build")
    for tag in tags:
        found = fetch(tag, args.cache)
        env = dict(base, **{ENV: str(found["spyc-jar"]), SPYC_ENV: str(found["spyc"])})
        code = compat(env, f"{tag}: {found['spyc']}, {found['spyc-jar']}")
        if code != 0:
            return code
    return 0


if __name__ == "__main__":
    sys.exit(main())
