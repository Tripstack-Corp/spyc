"""`make ignored-tests` names every test landed red, in Rust and in Python.

A red Rust test lands `#[ignore = "red until …"]`; a red test of the
scripts' lands `@unittest.skip("red until …")`. The gate's count is read
from the source, so a red test left in place after its fix shows there,
whichever language it is in (#1369).
"""

from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


def ignored_tests(files):
    """What `make ignored-tests` prints for a repository holding `files`."""
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp)
        for name, text in files.items():
            path = repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        env.pop("GIT_DIR", None)
        env.pop("GIT_WORK_TREE", None)
        subprocess.run(["git", "init", "-q"], cwd=repo, env=env, check=True)
        subprocess.run(["git", "add", "-A"], cwd=repo, env=env, check=True)
        out = subprocess.run(
            ["make", "-s", "--no-print-directory", "-f", str(ROOT / "Makefile"), "ignored-tests"],
            cwd=repo,
            env=env,
            check=True,
            capture_output=True,
            text=True,
        )
        return out.stdout


class IgnoredTestsNamesEveryRedTest(unittest.TestCase):
    @unittest.skip("red until #1369 and fix/ignored-tests-python-1369")
    def test_a_red_python_test_is_counted_and_named_beside_a_red_rust_test(self):
        out = ignored_tests(
            {
                "src/lib.rs": '#[test]\n#[ignore = "red until #1 and fix/one"]\nfn one() {}\n',
                "scripts/test_two.py": (
                    "import unittest\n\n\nclass Two(unittest.TestCase):\n"
                    '    @unittest.skip("red until #2 and fix/two")\n'
                    "    def test_two(self):\n        pass\n"
                ),
            }
        )
        self.assertIn("ignored tests: 2, 2 of them red until a fix", out)
        self.assertIn("  - red until #1 and fix/one\n", out)
        self.assertIn("  - red until #2 and fix/two\n", out)

    @unittest.skip("red until #1369 and fix/ignored-tests-python-1369")
    def test_a_skip_that_is_not_red_is_counted_and_not_named(self):
        out = ignored_tests(
            {
                "scripts/test_three.py": (
                    "import unittest\n\n\nclass Three(unittest.TestCase):\n"
                    '    @unittest.skip("needs a network")\n'
                    "    def test_three(self):\n        pass\n"
                ),
            }
        )
        self.assertIn("ignored tests: 1, 0 of them red until a fix", out)
        self.assertNotIn("needs a network", out)


if __name__ == "__main__":
    unittest.main()
