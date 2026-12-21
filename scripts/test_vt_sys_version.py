"""spyc-vt-sys's version moves whenever what it publishes does.

The release's `crates` job publishes `spyc-vt-sys` only when crates.io lacks
its version, and spyc's published manifest asks crates.io for it by that
version. So a change to the crate that keeps its version never reaches
crates.io: `cargo install spyc` builds against the copy published when the
version last moved, while every build from this repository, `make
package-check` and CI's Package job included, uses the workspace's own copy.
0.2.0 went out with 2.4.0-rc.1, then the pin, the archives and the bindings
moved under the same version.

This compares the crate with the newest release tag (CI's Tests job fetches the
tags), and fails while a file the crate publishes differs from that tag and its
version doesn't.
"""

from pathlib import Path
import re
import subprocess
import tomllib
import unittest

ROOT = Path(__file__).resolve().parent.parent
CRATE = "crates/spyc-vt-sys"
RELEASE = re.compile(r"v(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?")


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, check=True).stdout


def release_order(tag):
    """`tag`'s place in release order, a release after each of its rcs; None
    for a tag that is neither."""
    m = RELEASE.fullmatch(tag)
    if not m:
        return None
    major, minor, patch, rc = m.groups()
    return (int(major), int(minor), int(patch), 0 if rc else 1, int(rc or 0))


def last_release(tags):
    found = sorted((t for t in tags if release_order(t)), key=release_order)
    return found[-1] if found else None


def include_regex(glob):
    """One of Cargo's `include` globs as a regex over a path inside the crate:
    `**/` is any number of directories, `*` and `?` stay within one, and a
    glob with no `/` matches at any depth."""
    out, i = "", 0
    while i < len(glob):
        if glob.startswith("**/", i):
            out, i = out + "(?:.*/)?", i + 3
        elif glob.startswith("**", i):
            out, i = out + ".*", i + 2
        elif glob[i] == "*":
            out, i = out + "[^/]*", i + 1
        elif glob[i] == "?":
            out, i = out + "[^/]", i + 1
        else:
            out, i = out + re.escape(glob[i]), i + 1
    return re.compile(out if "/" in glob else "(?:.*/)?" + out)


def published(path, include):
    """Whether the crate's package carries `path` (relative to the crate):
    its manifest always, anything else when an `include` glob names it."""
    return path == "Cargo.toml" or any(include_regex(g).fullmatch(path) for g in include)


def manifest_at(rev):
    """The crate's manifest at `rev` (None: `HEAD`'s working copy), or None
    when the crate didn't exist there."""
    if rev is None:
        return tomllib.loads((ROOT / CRATE / "Cargo.toml").read_text(encoding="utf-8"))
    r = subprocess.run(["git", "show", f"{rev}:{CRATE}/Cargo.toml"], cwd=ROOT,
                       capture_output=True, text=True)
    return tomllib.loads(r.stdout) if r.returncode == 0 else None


class SpycVtSysVersionMoves(unittest.TestCase):
    def test_a_release_comes_after_its_rcs(self):
        self.assertEqual(last_release(["v2.4.0-rc.3", "v2.4.0", "v2.3.0", "v2.4.0-rc.1"]), "v2.4.0")
        self.assertEqual(last_release(["v2.4.0", "v3.0.0-rc.2", "v3.0.0-rc.10", "v3.0.0-rc.1"]),
                         "v3.0.0-rc.10")
        self.assertEqual(last_release(["v3.0.0-alpha", "nightly"]), None)

    def test_the_include_globs_read_as_cargo_reads_them(self):
        # A reading that matched nothing would pass every change: check it
        # against the crate's own files, both ways.
        include = manifest_at(None)["package"]["include"]
        for path in ("Cargo.toml", "build.rs", "src/lib.rs", "src/bindings.rs", "tools/gen_bindings.rs",
                     "vendor/CHECKSUMS", "vendor/aarch64-apple-darwin/libghostty-vt.a", "REQUIRED_ZIG"):
            self.assertTrue(published(path, include), f"{path} is in the package")
        for path in ("Cargo.lock", "vendor/LIBC_SYMBOLS", "vendor/x/other.a"):
            self.assertFalse(published(path, include), f"{path} is not in the package")

    def test_a_crate_that_changed_since_the_last_release_has_a_new_version(self):
        tag = last_release(git("tag", "-l", "v*").split())
        self.assertIsNotNone(
            tag,
            "no release tag in this checkout, so there is nothing to compare spyc-vt-sys with. "
            "Fetch the tags, then run this again: `git fetch --tags origin`; in a clone "
            "without that remote, `git fetch <a clone that has them> 'refs/tags/v*:refs/tags/v*'`",
        )
        then = manifest_at(tag)
        if then is None:
            return  # the crate is newer than the release, so nothing of it was published then
        now = manifest_at(None)["package"]["version"]
        include = manifest_at(None)["package"]["include"]
        prefix = CRATE + "/"
        changed = [p[len(prefix):] for p in git("diff", "--name-only", tag, "--", CRATE).split()
                   if p.startswith(prefix) and published(p[len(prefix):], include)]
        if then["package"]["version"] == now:
            self.assertEqual(
                changed, [],
                f"{CRATE} is still {now}, as at {tag}, but files it publishes differ from {tag}. "
                f"crates.io keeps the {now} published then, and `cargo install spyc` builds against it: "
                f"move {CRATE}'s version and spyc's requirement on it (Cargo.toml) past {now} "
                f"(docs/RELEASE_ENGINEERING.md, section 5a)")


if __name__ == "__main__":
    unittest.main()
