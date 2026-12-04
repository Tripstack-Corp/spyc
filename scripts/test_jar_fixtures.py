"""`scripts/jar_fixtures.py` picks every release and rc from 3.0.0-rc.1 on,
fails on a release tag left with no release, and fetches this machine's
`spyc` and `spyc-jar` from the tarball that holds them."""

import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location(
    "jar_fixtures", Path(__file__).resolve().parent / "jar_fixtures.py")
jar_fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(jar_fixtures)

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

    def test_the_binaries_are_handed_over_by_the_names_the_test_reads(self):
        test = (ROOT / "tests/jar_compat.rs").read_text(encoding="utf-8")
        self.assertIn(f'const OLD_BIN: &str = "{jar_fixtures.ENV}";', test)
        self.assertIn(f'const OLD_SPYC: &str = "{jar_fixtures.SPYC_ENV}";', test)
        self.assertIn(f'const DIFFER_BIN: &str = "{jar_fixtures.DIFFER_ENV}";', test)

    def test_the_names_match_what_release_yml_packs(self):
        text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        for name in ("macos-aarch64", "linux-x86_64", "linux-aarch64"):
            self.assertIn(f'"spyc-${{GITHUB_REF_NAME}}-{name}.tar.gz" spyc spyc-jar', text)

    def test_release_yml_prunes_no_fixture(self):
        text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        prune = text[text.index("Prune old RC pre-releases"):]
        self.assertIn('(.tagName|test("^v[0-2]\\\\."))', prune)


if __name__ == "__main__":
    unittest.main()
