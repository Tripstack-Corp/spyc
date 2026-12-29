"""`scripts/jar_fixtures.py` picks every release and rc from 3.0.0-rc.1 on,
fails on a release tag left with no release, and fetches this machine's
`spyc` and `spyc-jar` from the tarball that holds them."""

import contextlib
import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock



def script(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).resolve().parent / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


jar_fixtures = script("jar_fixtures")
release_archives = script("release_archives")

ROOT = Path(__file__).resolve().parent.parent


def release(tag, pre=False, draft=False):
    return {"tagName": tag, "isPrerelease": pre, "isDraft": draft}


class JarFixtures(unittest.TestCase):
    def test_every_release_and_rc_from_3_0_0_rc_1_on_oldest_first(self):
        releases = [release("v3.1.0"), release("v2.4.0"), release("v3.0.0"),
                    release("v3.0.0-rc.2", pre=True), release("v3.0.0-rc.10", pre=True),
                    release("v3.0.0-rc.1", pre=True), release("v2.4.0-rc.3", pre=True),
                    release("v3.2.0", draft=True), release("v10.0.0"),
                    release("v3.1.0-beta.1", pre=True), release("nightly", pre=True)]
        self.assertEqual(jar_fixtures.fixture_tags(releases),
                         ["v3.0.0-rc.1", "v3.0.0-rc.2", "v3.0.0-rc.10", "v3.0.0",
                          "v3.1.0", "v10.0.0"])

    def test_none_before_the_first_jar(self):
        self.assertEqual(jar_fixtures.fixture_tags(
            [release("v2.4.0"), release("v2.3.1"), release("v2.4.0-rc.1", pre=True)]), [])

    def test_a_release_tag_with_no_release_is_a_lost_fixture(self):
        tags = ["v2.4.0-rc.1", "v3.0.0-rc.1", "v3.0.0-rc.2", "v3.0.0", "v3.1.0-alpha.1"]
        self.assertEqual(jar_fixtures.missing(tags, ["v3.0.0-rc.2", "v3.0.0"]), ["v3.0.0-rc.1"])
        self.assertEqual(jar_fixtures.missing(tags, ["v3.0.0-rc.1", "v3.0.0-rc.2", "v3.0.0"]), [])

    def test_the_tarball_for_each_platform(self):
        self.assertEqual(jar_fixtures.asset("v3.0.0-rc.1", "Darwin", "arm64"),
                         "spyc-v3.0.0-rc.1-macos-aarch64.tar.gz")
        self.assertEqual(jar_fixtures.asset("v3.0.0", "Linux", "x86_64"),
                         "spyc-v3.0.0-linux-x86_64.tar.gz")
        self.assertEqual(jar_fixtures.asset("v3.0.0", "Linux", "aarch64"),
                         "spyc-v3.0.0-linux-aarch64.tar.gz")
        with self.assertRaises(SystemExit):
            jar_fixtures.asset("v3.0.0", "FreeBSD", "amd64")
        with self.assertRaises(SystemExit):
            jar_fixtures.asset("v3.0.0", "Darwin", "x86_64")

    def test_both_binaries_come_out_of_the_tarball(self):
        def download(cmd, check):
            d = Path(cmd[cmd.index("--dir") + 1])
            name = cmd[cmd.index("--pattern") + 1]
            with tarfile.open(d / name, "w:gz") as t:
                for binary in ("spyc", "spyc-jar", "LICENSE"):
                    data = f"#!/bin/sh\n# {binary}\n".encode()
                    info = tarfile.TarInfo(binary)
                    info.size = len(data)
                    t.addfile(info, io.BytesIO(data))
        with tempfile.TemporaryDirectory() as cache, \
                mock.patch.object(jar_fixtures.subprocess, "run", side_effect=download), \
                mock.patch.object(jar_fixtures.platform, "system", return_value="Linux"), \
                mock.patch.object(jar_fixtures.platform, "machine", return_value="x86_64"):
            found = jar_fixtures.fetch("v3.0.0-rc.1", Path(cache))
            self.assertEqual(sorted(found), ["spyc", "spyc-jar"])
            for binary, path in found.items():
                self.assertEqual(path, Path(cache) / "v3.0.0-rc.1" / binary)
                self.assertIn(f"# {binary}", path.read_text())
                self.assertTrue(path.stat().st_mode & 0o100, f"{binary} is executable")

    def test_a_tarball_without_both_binaries_fails(self):
        def download(cmd, check):
            d = Path(cmd[cmd.index("--dir") + 1])
            with tarfile.open(d / cmd[cmd.index("--pattern") + 1], "w:gz") as t:
                info = tarfile.TarInfo("spyc")
                info.size = 0
                t.addfile(info, io.BytesIO(b""))
        with tempfile.TemporaryDirectory() as cache, \
                mock.patch.object(jar_fixtures.subprocess, "run", side_effect=download), \
                mock.patch.object(jar_fixtures.platform, "system", return_value="Darwin"), \
                mock.patch.object(jar_fixtures.platform, "machine", return_value="arm64"):
            with self.assertRaises(SystemExit) as raised:
                jar_fixtures.fetch("v3.0.0", Path(cache))
            self.assertIn("spyc-jar", str(raised.exception))

    def test_a_tag_still_publishing_waits_and_one_not_is_lost(self):
        self.assertTrue(jar_fixtures.publishing([{"status": "in_progress"}, {"status": "completed"}]))
        self.assertTrue(jar_fixtures.publishing([{"status": "queued"}]))
        self.assertFalse(jar_fixtures.publishing([{"status": "completed", "conclusion": "success"}]))
        self.assertFalse(jar_fixtures.publishing([]))

    def run_main(self, releases, tags, runs=(), codes=()):
        """`main()` against a GitHub of `releases` and `tags`, every release
        tag's runs `runs`, each `compat` run answering the next of `codes`:
        its result, what `compat` was asked, and what it printed, kept out of
        the test run's own output."""
        asked = []
        answers = iter(codes)

        def compat(env, label):
            asked.append((label, env.get(jar_fixtures.ENV), env.get(jar_fixtures.SPYC_ENV)))
            return next(answers, 0)

        def fetch(tag, cache):
            return {"spyc": cache / tag / "spyc", "spyc-jar": cache / tag / "spyc-jar"}

        out = io.StringIO()
        with tempfile.NamedTemporaryFile() as differ, contextlib.redirect_stdout(out), \
                mock.patch.object(jar_fixtures, "gh_json", return_value=releases), \
                mock.patch.object(jar_fixtures, "remote_tags", return_value=tags), \
                mock.patch.object(jar_fixtures, "release_runs", return_value=list(runs)), \
                mock.patch.object(jar_fixtures, "fetch", side_effect=fetch), \
                mock.patch.object(jar_fixtures, "compat", side_effect=compat), \
                mock.patch.object(jar_fixtures.sys, "argv",
                                  ["jar_fixtures.py", "--cache", "/c", "--differ", differ.name]):
            code = jar_fixtures.main()
        return code, asked, out.getvalue()

    def test_with_no_release_this_builds_own_binaries_are_driven(self):
        code, asked, printed = self.run_main([release("v2.4.0")], ["v2.4.0"])
        self.assertEqual(code, 0)
        self.assertEqual(asked, [("this build", None, None)])
        self.assertIn("no release from 3.0.0-rc.1 on yet", printed)

    def test_each_release_is_driven_and_the_first_failure_ends_the_run(self):
        releases = [release("v3.0.0-rc.1", pre=True), release("v3.0.0"), release("v3.1.0")]
        code, asked, _ = self.run_main(releases, ["v3.0.0-rc.1", "v3.0.0", "v3.1.0"], codes=(0, 3))
        self.assertEqual(code, 3)
        self.assertEqual([a[1] for a in asked], ["/c/v3.0.0-rc.1/spyc-jar", "/c/v3.0.0/spyc-jar"])
        self.assertEqual(asked[0][2], "/c/v3.0.0-rc.1/spyc")

    def test_a_release_tag_with_no_release_fails_the_run(self):
        with self.assertRaises(SystemExit) as raised:
            self.run_main([release("v3.0.0")], ["v3.0.0-rc.1", "v3.0.0"],
                          runs=[{"status": "completed", "conclusion": "success"}])
        self.assertIn("v3.0.0-rc.1", str(raised.exception))

    def test_a_tag_release_yml_still_publishes_is_not_lost(self):
        code, asked, printed = self.run_main([release("v3.0.0-rc.1", pre=True)], ["v3.0.0-rc.1", "v3.0.0-rc.2"],
                                              runs=[{"status": "in_progress"}])
        self.assertEqual(code, 0)
        self.assertEqual([a[1] for a in asked], ["/c/v3.0.0-rc.1/spyc-jar"])
        self.assertIn("v3.0.0-rc.2: release.yml is still publishing it", printed)

    def test_the_binaries_are_handed_over_by_the_names_the_test_reads(self):
        test = (ROOT / "tests/jar_compat.rs").read_text(encoding="utf-8")
        self.assertIn(f'const OLD_BIN: &str = "{jar_fixtures.ENV}";', test)
        self.assertIn(f'const OLD_SPYC: &str = "{jar_fixtures.SPYC_ENV}";', test)
        self.assertIn(f'const DIFFER_BIN: &str = "{jar_fixtures.DIFFER_ENV}";', test)

    def test_the_names_match_what_a_release_packs(self):
        packed = {release_archives.archive_name("v3.1.0", name) for name in release_archives.targets()}
        self.assertEqual({jar_fixtures.asset("v3.1.0", *on) for on in (
            ("Darwin", "arm64"), ("Linux", "x86_64"), ("Linux", "aarch64"))}, packed)

    def test_release_yml_prunes_no_fixture(self):
        text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        prune = text[text.index("Prune old RC pre-releases"):]
        self.assertIn('(.tagName|test("^v[0-2]\\\\."))', prune)


if __name__ == "__main__":
    unittest.main()
