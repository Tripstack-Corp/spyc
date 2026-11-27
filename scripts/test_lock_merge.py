"""A merge or rebase across two changes to Cargo.lock keeps both, or stops.

With `merge=ours` on Cargo.lock, and the `ours` driver spyc installs into a
repository's git config (`driver = true`, `src/merge_driver.rs`), a merge
keeps one side's lock whole and drops the other's entries without a
conflict. On rebases in the pre-3.0 remediation it dropped a branch's
`spyc-jar` version and a dev-dependency's entry; only `--locked` builds
caught it (#1363).
"""

from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent

BASE = """version = 4

[[package]]
name = "alpha"
version = "1.0.0"

[[package]]
name = "middle"
version = "1.0.0"

[[package]]
name = "omega"
version = "1.0.0"
"""


def git(repo, *args, check=True):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        env.pop(key, None)
    return subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", *args],
        cwd=repo,
        env=env,
        check=check,
        capture_output=True,
        text=True,
    )


def two_lock_changes(repo):
    """A repository with this tree's `.gitattributes`, a lock, and two
    branches that each change it apart: `first` and `second`."""
    (repo / ".gitattributes").write_text(
        (ROOT / ".gitattributes").read_text(encoding="utf-8"), encoding="utf-8"
    )
    (repo / "Cargo.lock").write_text(BASE, encoding="utf-8")
    git(repo, "init", "-q", "-b", "main")
    # As spyc's `merge_driver::ensure_installed` sets it up.
    git(repo, "config", "merge.ours.name", "keep our version (cargo regenerates the lock)")
    git(repo, "config", "merge.ours.driver", "true")
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "base")
    git(repo, "switch", "-q", "-c", "first")
    (repo / "Cargo.lock").write_text(BASE.replace('name = "alpha"\nversion = "1.0.0"', 'name = "alpha"\nversion = "1.1.0"'), encoding="utf-8")
    git(repo, "commit", "-q", "-am", "first")
    git(repo, "switch", "-q", "main")
    git(repo, "switch", "-q", "-c", "second")
    (repo / "Cargo.lock").write_text(BASE.replace('name = "omega"\nversion = "1.0.0"', 'name = "omega"\nversion = "2.0.0"'), encoding="utf-8")
    git(repo, "commit", "-q", "-am", "second")


class LockChangesSurviveAMerge(unittest.TestCase):
    def check(self, repo, done):
        lock = (repo / "Cargo.lock").read_text(encoding="utf-8")
        if done.returncode != 0:
            self.assertIn("CONFLICT", done.stdout + done.stderr, "stopped for something else")
            return
        self.assertIn('version = "1.1.0"', lock, "the first branch's change was dropped")
        self.assertIn('version = "2.0.0"', lock, "the second branch's change was dropped")

    @unittest.skip("red until #1363 and fix/lock-merge-ours-1363")
    def test_a_merge_keeps_both_lock_changes_or_stops(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            two_lock_changes(repo)
            git(repo, "switch", "-q", "first")
            self.check(repo, git(repo, "merge", "-q", "--no-edit", "second", check=False))

    @unittest.skip("red until #1363 and fix/lock-merge-ours-1363")
    def test_a_rebase_keeps_both_lock_changes_or_stops(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            two_lock_changes(repo)
            git(repo, "switch", "-q", "first")
            self.check(repo, git(repo, "rebase", "-q", "second", check=False))


if __name__ == "__main__":
    unittest.main()
