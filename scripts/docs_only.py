#!/usr/bin/env python3
"""Tells documentation from code, for CI's short run of a docs-only pull request.

    scripts/docs_only.py                 what the pull request changes: writes
                                         `docs_only` and `parts` (the parts of
                                         scripts/test-shard.sh to run) to
                                         $GITHUB_OUTPUT
    scripts/docs_only.py --watch CMD...  runs CMD, and fails if it opened a doc

Anything but a pull request whose every changed file is a doc gets the full run:
a push, a tag, a run by hand, an empty list, a list git couldn't make. A rename
counts as both its names, so a file renamed out of the code is a change to it.

`--watch` is what keeps the short run whole. It runs the `docs` part and no
other, so a test elsewhere that reads a doc would never see the pull request that
breaks it: scripts/test-shard.sh runs every other part under `--watch`, on Linux
(inotify), and a doc one of them opens fails it.
"""

import ctypes
import json
import os
from pathlib import Path
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent

DOCS_PARTS = ["docs"]
ALL_PARTS = [
    "docs",
    "guards",
    "remote",
    "lib-slow",
    "lib-harness",
    "lib-app",
    "lib-rest",
    "programs-sessions",
    "programs-rest",
]

# Compiled into spyc, so a change to one changes the program.
# scripts/test_docs_only.py holds this list to the code's `include_str!`s.
EMBEDDED = {"docs/ABOUT.md"}

IN_OPEN = 0x20
IN_Q_OVERFLOW = 0x4000


def is_doc(path):
    """Whether the file at `path`, from the checkout's root, is documentation."""
    *dirs, name = path.split("/")
    if path in EMBEDDED or name.endswith(".rs"):
        return False
    if dirs and dirs[0] == "docs":
        return True
    # The skill's pages, the tests' fixtures and the fuzzer's seeds are data.
    return name.endswith(".md") and not {"src", "tests", "fuzz"} & set(dirs)


def docs_only(paths):
    """Whether `paths` is a list of docs. An empty one isn't."""
    return bool(paths) and all(is_doc(p) for p in paths)


def git(repo, *args):
    out = subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)
    return out.stdout.decode("utf-8", "surrogateescape")


def changed(repo):
    """What the pull request checked out at `repo` changes.

    The checkout is GitHub's merge of the pull request: its first parent is the
    base branch, so the diff from there is what merging changes. Without a second
    parent it is some other commit, and git fails.
    """
    git(repo, "rev-parse", "--verify", "--quiet", "HEAD^2")
    names = git(repo, "diff", "--name-only", "--no-renames", "-z", "HEAD^1", "HEAD")
    return [n for n in names.split("\0") if n]


def decide(event, repo):
    """`(docs_only, why)` for a run started by `event` on the checkout at `repo`."""
    if event != "pull_request":
        return False, f"started by {event or 'nothing named'}, not by a pull request"
    try:
        paths = changed(repo)
    except (OSError, subprocess.CalledProcessError) as e:
        said = getattr(e, "stderr", None) or b""
        return False, f"the changed files can't be listed: {e} {said.decode(errors='replace')}"
    code = [p for p in paths if not is_doc(p)]
    if code:
        return False, "not documentation: " + ", ".join(code[:10])
    if not docs_only(paths):
        return False, "no changed file"
    return True, "documentation: " + ", ".join(paths[:10])


def main_decide():
    yes, why = decide(os.environ.get("GITHUB_EVENT_NAME", ""), ROOT)
    print(f"{'The docs part' if yes else 'The full run'}: {ascii(why)}")
    out = f"docs_only={str(yes).lower()}\nparts={json.dumps(DOCS_PARTS if yes else ALL_PARTS)}\n"
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
        f.write(out)
    return 0


class Watch:
    """The files of a set that anything opens, by inotify."""

    def __init__(self, paths):
        self.libc = ctypes.CDLL(None, use_errno=True)
        self.fd = self.libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        if self.fd < 0:
            raise OSError(ctypes.get_errno(), "inotify_init1")
        self.names = {}
        for path in paths:
            wd = self.libc.inotify_add_watch(self.fd, os.fsencode(path), IN_OPEN)
            if wd < 0:
                raise OSError(ctypes.get_errno(), f"inotify_add_watch {path}")
            self.names[wd] = path

    def opened(self):
        """The files opened since the last call."""
        found = set()
        while True:
            try:
                data = os.read(self.fd, 1 << 16)
            except BlockingIOError:
                return found
            at = 0
            while at < len(data):
                wd, mask, _, size = struct.unpack_from("iIII", data, at)
                at += struct.calcsize("iIII") + size
                if mask & IN_Q_OVERFLOW:
                    raise OSError("inotify dropped events")
                if mask & IN_OPEN:
                    found.add(self.names[wd])


def watch(repo, cmd):
    """`cmd`'s exit status, or 1 when it opened a doc of the checkout at `repo`."""
    if not sys.platform.startswith("linux"):
        print("docs_only: not Linux, so a doc a test opens isn't noticed", file=sys.stderr)
        return subprocess.run(cmd, check=False).returncode
    # A file as new as the index is read again by any test that asks git for the
    # repo's status; `git status` writes the index anew.
    git(repo, "status", "--porcelain")
    docs = [Path(repo) / p for p in git(repo, "ls-files", "-z").split("\0") if p and is_doc(p)]
    docs = [p for p in docs if p.is_file()]
    seen = Watch(docs)
    # Nothing to watch, or an open that goes unseen, would pass every run.
    docs[0].read_bytes()
    if seen.opened() != {docs[0]}:
        raise OSError(f"opening {docs[0]} went unseen")
    status = subprocess.run(cmd, check=False).returncode
    opened = sorted(str(p.relative_to(repo)) for p in seen.opened())
    if not opened:
        return status
    print(
        "\nThese tests read documentation, and a pull request that changes only that"
        " runs only the `docs` part.\nAdd the test that reads it to `docs` in"
        " scripts/test-shard.sh:\n  " + "\n  ".join(opened),
        file=sys.stderr,
    )
    return status or 1


if __name__ == "__main__":
    if sys.argv[1:2] == ["--watch"] and sys.argv[2:]:
        sys.exit(watch(ROOT, sys.argv[2:]))
    if sys.argv[1:]:
        sys.exit(__doc__)
    sys.exit(main_decide())
