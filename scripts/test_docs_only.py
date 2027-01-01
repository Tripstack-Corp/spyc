"""Tests for scripts/docs_only.py and what ci.yml does with it: `make test-scripts`."""

import contextlib
import io
import os
from pathlib import Path
import posixpath
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docs_only  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
ENV = {
    **{k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_NOSYSTEM": "1",
    **{f"GIT_{who}_{what}": "t" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")},
}


def git(repo, *args):
    subprocess.run(["git", *args], cwd=repo, env=ENV, check=True, capture_output=True)


def commit(repo, files, message):
    """Write `files` (name to text, None to remove it) and commit them."""
    for name, text in files.items():
        path = repo / name
        if text is None:
            path.unlink()
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "--allow-empty", "-m", message)


BASE = {
    "README.md": "read\n",
    "docs/TOUR.md": "a tour\n",
    "src/lib.rs": "//! code, long enough for git to see it renamed\n",
    "src/skill/assets/SKILL.md": "the skill\n",
}


def merged(tmp, change):
    """A checkout as GitHub makes one for a pull request making `change`, on a
    base that has moved on in the code since."""
    repo = Path(tmp)
    git(repo, "init", "-q", "-b", "main")
    commit(repo, BASE, "base")
    git(repo, "checkout", "-q", "-b", "pr")
    commit(repo, change, "the change")
    git(repo, "checkout", "-q", "main")
    commit(repo, {"src/other.rs": "// main's own\n"}, "main moves on")
    git(repo, "merge", "-q", "--no-ff", "-m", "merge", "pr")
    return repo


class WhatADocIs(unittest.TestCase):
    def test_each_path_is_on_its_side(self):
        for path, doc in {
            "README.md": True,
            "AGENTS.md": True,
            "crates/spyc-jar/README.md": True,
            ".github/PULL_REQUEST_TEMPLATE.md": True,
            "spikes/vt-engine/README.md": True,
            "docs/KEYBINDINGS.md": True,
            "docs/assets/demo.gif": True,
            "docs/drafts/review/tests/run.py": True,
            "docs/ABOUT.md": False,
            "docs/drafts/review/src/lib.rs": False,
            "src/skill/assets/SKILL.md": False,
            "src/skill/assets/references/git.md": False,
            "crates/spyc-jar/src/notes.md": False,
            "crates/spyc-jar/tests/notes.md": False,
            "tests/fixtures/jar-record.md": False,
            "fuzz/seeds/README.md": False,
            "src/lib.rs": False,
            "Cargo.toml": False,
            "LICENSE": False,
            ".github/workflows/ci.yml": False,
            "docsx/a.txt": False,
            "a.md/b": False,
        }.items():
            with self.subTest(path):
                self.assertEqual(docs_only.is_doc(path), doc)

    def test_no_file_compiled_into_a_program_or_a_test_is_a_doc(self):
        found = set()
        listed = subprocess.run(
            ["git", "ls-files", "-z", "*.rs"], cwd=ROOT, check=True, capture_output=True, text=True
        )
        for name in filter(None, listed.stdout.split("\0")):
            # Kept for the record, and compiled by nothing.
            if name.startswith("docs/"):
                continue
            text = (ROOT / name).read_text(encoding="utf-8")
            for target in re.findall(r'include_(?:str|bytes)!\(\s*"([^"]+)"', text):
                found.add(posixpath.normpath(posixpath.join(posixpath.dirname(name), target)))
        self.assertGreater(len(found), 40, "the reader is broken")
        self.assertLessEqual(docs_only.EMBEDDED, found, "listed, and compiled in nowhere")
        self.assertEqual([p for p in sorted(found) if docs_only.is_doc(p)], [], "add to EMBEDDED")


class WhatAPullRequestIs(unittest.TestCase):
    def decide(self, change):
        with tempfile.TemporaryDirectory() as tmp:
            return docs_only.decide("pull_request", merged(tmp, change))

    def test_the_table(self):
        skill = "src/skill/assets/SKILL.md"
        workflow = ".github/workflows/ci.yml"
        for what, change, want in [
            ("docs", {"README.md": "x\n", "docs/new.md": "x\n"}, True),
            ("a doc removed", {"docs/TOUR.md": None}, True),
            ("a doc renamed", {"docs/TOUR.md": None, "docs/WALK.md": "a tour\n"}, True),
            ("a doc whose name git would quote", {'docs/café "1".md': "x\n"}, True),
            ("docs and code", {"README.md": "x\n", "src/lib.rs": "// new\n"}, False),
            ("code", {"src/lib.rs": "// new\n"}, False),
            ("code renamed to a doc", {"src/lib.rs": None, "docs/lib.md": BASE["src/lib.rs"]}, False),
            ("the skill", {skill: "x\n"}, False),
            ("the skill renamed to a doc", {skill: None, "docs/SKILL.md": BASE[skill]}, False),
            ("the about page", {"docs/ABOUT.md": "x\n"}, False),
            ("a workflow", {workflow: "x\n"}, False),
            ("docs and a workflow", {"README.md": "x\n", workflow: "x\n"}, False),
            ("this script", {"scripts/docs_only.py": "x\n"}, False),
            ("nothing", {}, False),
        ]:
            with self.subTest(what):
                yes, why = self.decide(change)
                self.assertEqual(yes, want, why)

    def test_anything_but_a_pull_request_is_the_full_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = merged(tmp, {"README.md": "x\n"})
            self.assertTrue(docs_only.decide("pull_request", repo)[0], "premise")
            for event in ["push", "workflow_dispatch", "schedule", ""]:
                self.assertFalse(docs_only.decide(event, repo)[0], event)

    def test_a_list_git_cant_make_is_the_full_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            yes, why = docs_only.decide("pull_request", repo)
            self.assertFalse(yes)
            self.assertIn("can't be listed", why)
            # A checkout that is no merge: its last commit isn't the whole change.
            git(repo, "init", "-q")
            commit(repo, BASE, "base")
            commit(repo, {"README.md": "x\n"}, "docs")
            yes, why = docs_only.decide("pull_request", repo)
            self.assertFalse(yes)
            self.assertIn("can't be listed", why)


class WhatCiDoes(unittest.TestCase):
    def test_the_parts_are_the_shard_scripts(self):
        shards = (ROOT / "scripts/test-shard.sh").read_text(encoding="utf-8")
        named = re.search(r"^parts=\((.*)\)$", shards, re.MULTILINE)
        self.assertEqual(named.group(1).split(), docs_only.ALL_PARTS)
        self.assertLess(set(docs_only.DOCS_PARTS), set(docs_only.ALL_PARTS))

    def test_the_workflow_is_told_what_was_decided(self):
        for change, said in [
            ({"README.md": "x\n"}, 'docs_only=true\nparts=["docs"]\n'),
            (
                {"README.md": "x\n", "src/lib.rs": "// new\n"},
                'docs_only=false\nparts=["docs", "guards", "remote", "lib-slow", "lib-harness",'
                ' "lib-app", "lib-rest", "programs-sessions", "programs-rest"]\n',
            ),
        ]:
            with self.subTest(said), tempfile.TemporaryDirectory() as tmp:
                repo = merged(tmp, change)
                out = repo / "github-output"
                env = {"GITHUB_EVENT_NAME": "pull_request", "GITHUB_OUTPUT": str(out)}
                with (
                    mock.patch.object(docs_only, "ROOT", repo),
                    mock.patch.dict(os.environ, env),
                    contextlib.redirect_stdout(io.StringIO()),
                ):
                    self.assertEqual(docs_only.main_decide(), 0)
                self.assertEqual(out.read_text(encoding="utf-8"), said)

    def test_the_required_check_passes_only_when_all_it_stands_for_did(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = ci[ci.index("    name: Tests (cargo test --all-targets)\n") :]
        self.assertIn("    if: always()\n    needs: [changes, test-part, test-scripts]\n", job)
        run = r"      - name: Every part succeeded\n.*?        run: \|\n((?: {10}[^\n]*\n)+)"
        script = textwrap.dedent(re.search(run, job, re.DOTALL).group(1))
        good = {"CHANGES": "success", "DOCS_ONLY": "true", "PARTS": "success", "SCRIPTS": "success"}

        def passes(**over):
            env = {"PATH": os.environ["PATH"], **good, **over}
            done = subprocess.run(["bash", "-e", "-c", script], env=env, capture_output=True)
            return done.returncode == 0

        self.assertTrue(passes())
        self.assertTrue(passes(DOCS_ONLY="false"))
        for said in ["", "yes", "True"]:
            self.assertFalse(passes(DOCS_ONLY=said), f"decided {said!r}")
        for needed in ["CHANGES", "PARTS", "SCRIPTS"]:
            for result in ["failure", "cancelled", "skipped", ""]:
                self.assertFalse(passes(**{needed: result}), f"{needed} {result!r}")


@unittest.skipUnless(sys.platform.startswith("linux"), "the watch is inotify's")
class TheWatch(unittest.TestCase):
    def watch(self, files, script):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            git(repo, "init", "-q")
            commit(repo, files, "base")
            with contextlib.redirect_stderr(io.StringIO()):
                return docs_only.watch(repo, ["sh", "-c", f"cd '{repo}' && {{ {script}; }} >/dev/null 2>&1"])

    def test_a_command_that_opens_a_doc_fails(self):
        for script in ["cat docs/TOUR.md", "cat README.md docs/TOUR.md; true"]:
            self.assertEqual(self.watch(BASE, script), 1, script)

    def test_a_command_that_opens_none_ends_as_it_does(self):
        listing = "ls docs; cat src/lib.rs src/skill/assets/SKILL.md"
        self.assertEqual(self.watch(BASE, listing), 0)
        self.assertEqual(self.watch(BASE, "exit 7"), 7)
        self.assertEqual(self.watch(BASE, "cat README.md; exit 7"), 7)

    def test_a_checkout_with_no_doc_to_watch_is_an_error(self):
        with self.assertRaises(IndexError):
            self.watch({"src/lib.rs": "x\n"}, "true")


if __name__ == "__main__":
    unittest.main()
