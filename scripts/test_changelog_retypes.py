"""Commits the release notes would drop or misfile are retyped by
`.config/cliff.toml`'s `commit_preprocessors`, and each lands where its PR
belongs.

git-cliff isn't installed everywhere these tests run, so this applies the
config as git-cliff does: each preprocessor's pattern replaced throughout the
message, in order, then the first `commit_parsers` entry whose pattern
matches decides the group, or drops the commit when it says `skip`.
"""

from pathlib import Path
import re
import tomllib
import unittest

ROOT = Path(__file__).resolve().parent.parent
CLIFF = ROOT / ".config/cliff.toml"

# (the subject on main, the line the notes should carry, its group)
RETYPED = [
    # #1558 dropped the Intel macOS build, the line Intel Mac users need, but
    # it is typed chore(release), which the notes skip as a version bump.
    ("chore(release): spyc no longer builds for Intel Macs (#1558)",
     "build(release): spyc no longer ships a macOS build for Intel Macs (#1558)",
     "Build & Tooling"),
    # #1504's subject is gh's stderr hint, which a merge script took for the title.
    ("hint: if you need to wait for this pull request to be reviewed, merged, or closed before "
     "continuing, use this instead of polling:     gh event listen --resource "
     "https://github.com/Tripstack-Corp/spyc/pull/1504 --event "
     "com.github.pull_request.review.submitted.v1,com.github.pull_request.state.changed.v1   "
     "- It prints the first event as a JSON line on stdout and exits.",
     "test(jar): red case for a new image held up by its holder",
     "Tests"),
]


def config():
    return tomllib.loads(CLIFF.read_text(encoding="utf-8"))["git"]


def preprocess(message, git):
    for p in git["commit_preprocessors"]:
        # A replacement goes in as written: git-cliff would expand a `$` in it.
        assert "$" not in p["replace"], p
        message = re.sub(p["pattern"], lambda _m, r=p["replace"]: r, message)
    return message


def group(message, git):
    """The notes' group for `message`, or None when it is skipped or matches no
    parser (git-cliff drops both)."""
    for p in git["commit_parsers"]:
        if re.search(p["message"], message):
            return None if p.get("skip") else re.sub(r"<!--.*?-->", "", p["group"]).strip()
    return None


class ChangelogRetypes(unittest.TestCase):
    def test_each_retyped_commit_lands_in_its_group(self):
        git = config()
        for subject, line, want in RETYPED:
            with self.subTest(subject=subject[:60]):
                got = preprocess(subject, git)
                self.assertEqual(got, line)
                self.assertEqual(group(got, git), want, f"{got!r} files under {want}")

    def test_a_release_bump_is_still_skipped(self):
        git = config()
        for subject in ("chore(release): v2.4.0 (#1090)", "chore(release): main becomes 2.5.0-CURRENT (#1097)"):
            self.assertIsNone(group(preprocess(subject, git), git), subject)


if __name__ == "__main__":
    unittest.main()
