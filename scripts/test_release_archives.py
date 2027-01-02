"""Each release archive carries the programs of the other targets, whole, of
one build, and the same bytes everywhere (scripts/release_archives.py), and
every way of installing one leaves no other build's beside spyc.

Stand-in programs throughout: a stand-in spyc-jar prints its build-info. The
`.deb` is made by a stand-in dpkg-deb that keeps the tree, and by the real one
where it is installed (CI's Linux runners).
"""

import hashlib
import io
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts/release_archives.py"
RELEASE = ROOT / ".github/workflows/release.yml"
APT = ROOT / ".github/workflows/apt.yml"
SHA = "0123456789abcdef0123456789abcdef01234567"
TAG = "v9.9.9"
NOTICES = "THIRD-PARTY-LICENSES"
TRIPLES = {"linux-x86_64": "x86_64-unknown-linux-musl", "linux-aarch64": "aarch64-unknown-linux-musl",
           "macos-aarch64": "aarch64-apple-darwin"}


def run(*args, **kw):
    return subprocess.run([sys.executable, str(SCRIPT), *map(str, args)], capture_output=True, text=True, **kw)


def stand_in(path, name, target, commit=SHA[:9], built=None, build="1"):
    """A program of `target`'s: a script, which as `spyc-jar` says its build."""
    built = built or f"2026-12-28 1{build}:00:0{len(target) % 10} UTC"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"#!/bin/sh\n# {name} for {target}, build {build}\n"
                    f'[ "$1" = build-info ] && printf "%s\\n" "{commit}" "{built}"\n', encoding="utf-8")
    path.chmod(0o755)
    return path


def stage(d, target, **kw):
    """Stage `target`'s stand-ins into `d`/staged."""
    built = Path(d, "built", target)
    return run("stage", target, "--spyc", stand_in(built / "spyc", "spyc", target, **kw),
               "--jar", stand_in(built / "spyc-jar", "spyc-jar", target, **kw), "--commit", SHA, "--out", Path(d, "staged"))


LOCK = hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest()


def beside(d, triples=TRIPLES.values(), lock=LOCK, texts="TEXTS\nEND\n"):
    """The files that go beside the programs: stand-ins."""
    at = Path(d, "beside")
    at.mkdir(exist_ok=True)
    for name in ("LICENSE", "README.md"):
        (at / name).write_text(f"the {name}\n", encoding="utf-8")
    (at / NOTICES).write_text(f"What is built into spyc for\n{', '.join(triples)}.\n\nCargo.lock {lock}\n\nPARTS\n{texts}",
                              encoding="utf-8")
    return at


def pack(d, tag=TAG, **kw):
    return run("pack", "--tag", tag, "--commit", SHA, "--staged", Path(d, "staged"), "--out", Path(d, "dist"),
               "--beside", beside(d, **kw))


def check(d, tag=TAG):
    return run("check", "--tag", tag, "--commit", SHA, "--dir", Path(d, "dist"))


def rewrite(archive, change):
    """`archive` with each member passed through `change(info, data)`, which
    returns what goes in its place, or None to leave it out."""
    with tarfile.open(archive) as t:
        members = [(m, t.extractfile(m).read() if m.isfile() else b"") for m in t.getmembers()]
    with tarfile.open(archive, "w:gz") as t:
        for info, data in filter(None, (change(m, data) for m, data in members)):
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))


class Case(unittest.TestCase):
    def setUp(self):
        held = tempfile.TemporaryDirectory()
        self.addCleanup(held.cleanup)
        self.d = Path(held.name)

    def ok(self, r):
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r

    def refused(self, r, *words):
        said = r.stdout + r.stderr
        self.assertNotEqual(r.returncode, 0, said)
        self.assertNotIn("Traceback", said)
        for word in words:
            self.assertIn(word, said)

    def staged(self, **kw):
        for target in TRIPLES:
            self.ok(stage(self.d, target, **kw))

    def packed(self, tag=TAG, **kw):
        self.staged(**kw)
        self.ok(pack(self.d, tag))
        return {t: self.d / "dist" / f"spyc-{tag}-{t}.tar.gz" for t in TRIPLES}


class Archives(Case):
    def test_each_archive_holds_its_own_programs_and_the_other_targets(self):
        for target, archive in self.packed().items():
            want = {"LICENSE": 0o644, "README.md": 0o644, NOTICES: 0o644, "spyc": 0o755, "spyc-jar": 0o755}
            source = {"spyc": (target, "spyc"), "spyc-jar": (target, "spyc-jar")}
            for other in TRIPLES.keys() - {target}:
                at = f"lib/spyc/targets/{TRIPLES[other]}"
                want.update({f"{at}/spyc": 0o755, f"{at}/spyc-jar": 0o755, f"{at}/build-info": 0o644})
                source.update({f"{at}/spyc": (other, "spyc"), f"{at}/spyc-jar": (other, "spyc-jar")})
            with self.subTest(target), tarfile.open(archive) as t:
                files = [m for m in t.getmembers() if not m.isdir()]
                self.assertEqual({m.name: m.mode for m in files}, want)
                self.assertEqual(len(files), len(want), "each once")
                self.assertTrue(all(m.isfile() for m in files))
                self.assertEqual(t.extractfile(NOTICES).read(), (self.d / "beside" / NOTICES).read_bytes())
                for name, (of, program) in source.items():
                    self.assertEqual(t.extractfile(name).read(), (self.d / "built" / of / program).read_bytes(), name)
                for other in TRIPLES.keys() - {target}:
                    said = t.extractfile(f"lib/spyc/targets/{TRIPLES[other]}/build-info").read().decode()
                    self.assertRegex(said, rf"\A{SHA[:9]}\n2026-12-28 [^\n]+ UTC\n\Z")
        self.ok(check(self.d))

    def test_a_missing_target_or_file_packs_nothing(self):
        for lost in (TRIPLES["linux-aarch64"], TRIPLES["macos-aarch64"] + "/spyc-jar",
                     TRIPLES["linux-x86_64"] + "/build-info", TRIPLES["linux-x86_64"] + "/SHA256SUMS"):
            with self.subTest(lost):
                shutil.rmtree(self.d / "staged", ignore_errors=True)
                self.staged()
                at = self.d / "staged" / lost
                shutil.rmtree(at) if at.is_dir() else at.unlink()
                self.refused(pack(self.d), lost.split("/")[0])
                self.assertEqual(list(self.d.glob("dist/*")), [])

    def test_notices_that_leave_a_target_out_pack_nothing(self):
        """Each archive carries every target's programs."""
        self.staged()
        self.refused(pack(self.d, triples=[TRIPLES["macos-aarch64"], TRIPLES["linux-x86_64"]]), NOTICES,
                     TRIPLES["linux-aarch64"])
        self.assertEqual(list(self.d.glob("dist/*")), [])

    def test_notices_cut_short_or_of_other_crates_pack_nothing(self):
        """Ones an earlier build left behind are of another Cargo.lock, which
        a new version or a new crate each change."""
        self.staged()
        for name, kw, why in (("of other crates", {"lock": "0" * 64}, "Cargo.lock"), ("cut short", {"texts": ""}, "cut short"),
                              ("cut short in a text", {"texts": "TEXTS\nPermission is"}, "cut short")):
            with self.subTest(name):
                self.refused(pack(self.d, **kw), NOTICES, why)
                self.assertEqual(list(self.d.glob("dist/*")), [])

    def test_a_program_other_than_the_staged_one_packs_nothing(self):
        self.staged()
        with open(self.d / "staged" / TRIPLES["linux-aarch64"] / "spyc", "a", encoding="utf-8") as f:
            f.write("# changed\n")
        self.refused(pack(self.d), TRIPLES["linux-aarch64"], "spyc")
        self.assertEqual(list(self.d.glob("dist/*")), [])

    def test_a_target_of_another_commit_is_refused(self):
        # By the job that stages it, and by the pack over what it was handed.
        self.refused(stage(self.d, "linux-x86_64", commit="fedcba987"), "fedcba987")
        self.assertFalse((self.d / "staged" / TRIPLES["linux-x86_64"]).exists())
        self.staged()
        other = self.d / "other"
        r = run("stage", "linux-x86_64", "--spyc", stand_in(other / "spyc", "spyc", "x", commit="fedcba987"),
                "--jar", stand_in(other / "spyc-jar", "spyc-jar", "x", commit="fedcba987"),
                "--commit", "fedcba987" + "0" * 31, "--out", self.d / "elsewhere")
        self.ok(r)
        at = TRIPLES["linux-x86_64"]
        shutil.rmtree(self.d / "staged" / at)
        shutil.copytree(self.d / "elsewhere" / at, self.d / "staged" / at)
        self.refused(pack(self.d), at, "fedcba987")
        self.assertEqual(list(self.d.glob("dist/*")), [])

    def test_a_jar_that_doesnt_say_its_build_is_not_staged(self):
        for said in ("", "unknown", SHA[:9], SHA[:4] + "\\n2026", SHA[:9] + "\\n\\n", SHA[:9] + "\\na\\nb"):
            with self.subTest(said):
                jar = self.d / "bad/spyc-jar"
                jar.parent.mkdir(exist_ok=True)
                jar.write_text(f"#!/bin/sh\nprintf '{said}\\n'\n", encoding="utf-8")
                self.refused(run("stage", "linux-x86_64", "--spyc", jar, "--jar", jar, "--commit", SHA,
                                 "--out", self.d / "staged"), "build-info")
        jar.write_text("#!/bin/sh\nexit 3\n", encoding="utf-8")
        self.refused(run("stage", "linux-x86_64", "--spyc", jar, "--jar", jar, "--commit", SHA,
                         "--out", self.d / "staged"), "build-info")

    def test_check_refuses_an_archive_that_isnt_what_a_release_ships(self):
        arm = f"lib/spyc/targets/{TRIPLES['linux-aarch64']}"

        def renamed(m, data):
            m.name = m.name.replace("targets/aarch64-unknown", "targets/arm64-unknown")
            return m, data

        def unrunnable(m, data):
            m.mode = 0o644
            return m, data

        def a_link(m, data):
            if m.name == f"{arm}/spyc":
                m.type, m.linkname = tarfile.SYMTYPE, "/bin/sh"
                return m, b""
            return m, data

        cases = {
            "the notices left out": lambda m, data: None if m.name == NOTICES else (m, data),
            "notices without a target":
                lambda m, data: (m, data.replace(TRIPLES["linux-aarch64"].encode(), b"") if m.name == NOTICES else data),
            "notices of other crates":
                lambda m, data: (m, data.replace(LOCK.encode(), b"0" * 64) if m.name == NOTICES else data),
            "a file left out": lambda m, data: None if m.name == f"{arm}/build-info" else (m, data),
            "a target left out": lambda m, data: None if m.name.startswith(arm) else (m, data),
            "spyc-jar left out": lambda m, data: None if m.name == "spyc-jar" else (m, data),
            "another name": renamed,
            "a program that can't run": unrunnable,
            "a link": a_link,
            "other bytes": lambda m, data: (m, data + b"#\n" if m.name == f"{arm}/spyc" else data),
            "another build's build-info":
                lambda m, data: (m, b"fedcba987\n2026-01-01\n" if m.name == f"{arm}/build-info" else data),
        }
        kept = self.d / "kept"
        self.packed()
        shutil.copytree(self.d / "dist", kept)
        for name, change in cases.items():
            with self.subTest(name):
                shutil.rmtree(self.d / "dist")
                shutil.copytree(kept, self.d / "dist")
                self.ok(check(self.d))
                rewrite(self.d / "dist" / f"spyc-{TAG}-macos-aarch64.tar.gz", change)
                self.refused(check(self.d), "macos-aarch64")
        shutil.rmtree(self.d / "dist")
        shutil.copytree(kept, self.d / "dist")
        (self.d / "dist" / f"spyc-{TAG}-linux-aarch64.tar.gz").unlink()
        self.refused(check(self.d), "linux-aarch64")
        shutil.copytree(kept, self.d / "dist", dirs_exist_ok=True)
        shutil.copy(kept / f"spyc-{TAG}-macos-aarch64.tar.gz", self.d / "dist/spyc-v9.9.8-macos-aarch64.tar.gz")
        self.refused(check(self.d), "v9.9.8")

    def test_check_refuses_three_whole_archives_of_another_commit(self):
        self.packed()
        self.refused(run("check", "--tag", TAG, "--commit", "fedcba987" + "0" * 31, "--dir", self.d / "dist"),
                     "fedcba987", SHA[:9])

    def test_a_program_is_dated_by_its_packing(self):
        """spyc tells an upgrade from the file it started by inode and time, so
        no two releases' files may share a time by design."""
        archives = self.packed()
        with tarfile.open(archives["linux-x86_64"]) as t:
            self.assertGreater(min(m.mtime for m in t.getmembers()), 1_700_000_000)


class Workflow(unittest.TestCase):
    """release.yml puts the archives together with the script, from the
    programs its build jobs made, and publishes no other."""

    def setUp(self):
        self.text = RELEASE.read_text(encoding="utf-8")

    def job(self, name):
        m = re.search(rf"^  {name}:\n((?:    .*\n|\n| *#.*\n)+)", self.text, re.M)
        self.assertIsNotNone(m, f"release.yml has no `{name}` job")
        return m.group(1)

    def test_every_target_is_staged_where_its_jar_runs(self):
        runners = {"macos": "macos-latest", "linux": "ubuntu-latest", "linux-arm": "ubuntu-24.04-arm"}
        staged = {}
        for job, runner in runners.items():
            body = self.job(job)
            self.assertIn(f"runs-on: {runner}\n", body)
            for target in re.findall(r"release_archives\.py stage (\S+)", body):
                self.assertIn(f"name: target-{target}\n", body)
                staged[target] = job
        self.assertEqual(staged, {"macos-aarch64": "macos", "linux-x86_64": "linux", "linux-aarch64": "linux-arm"})
        self.assertNotIn("--read-build-info", self.text)

    def test_the_archives_are_packed_once_and_built_nowhere(self):
        body = self.job("archives")
        self.assertRegex(body, r"needs: \[macos, linux, linux-arm\]")
        self.assertIn("release_archives.py pack", body)
        self.assertIn("pattern: target-*\n", body)
        self.assertNotRegex(body, r"cargo|make release")
        self.assertEqual(self.text.count("release_archives.py pack"), 1)
        self.assertNotIn("tar -czf", self.text)

    def test_the_notices_are_made_for_the_tags_commit_and_packed(self):
        made = self.job("licences")
        self.assertLess(made.index("cargo fetch --locked\n"), made.index("make licences\n"))
        self.assertIn("name: licence-notices\n          path: dist/THIRD-PARTY-LICENSES*\n", made)
        packed = self.job("archives")
        # Into the checkout, where `pack` reads LICENSE and README.md too.
        self.assertIn("name: licence-notices\n          path: .\n", packed)
        self.assertLess(packed.index("licence-notices"), packed.index("release_archives.py pack"))

    def test_every_program_is_built_with_the_notices_in_it(self):
        """`spyc --licenses` of a release prints the file its archive has."""
        for job, build in (("macos", "make release-macos\n"), ("linux", "make release-linux-x86\n")):
            with self.subTest(job):
                body = self.job(job)
                self.assertIn("needs: licences\n", body)
                self.assertIn("SPYC_LICENCES: ${{ github.workspace }}/notices/THIRD-PARTY-LICENSES.gz\n", body)
                self.assertLess(body.index("name: licence-notices\n          path: notices\n"), body.index(build))
                self.assertLess(body.index(build), body.index("--licenses | cmp - notices/THIRD-PARTY-LICENSES\n"))

        # aarch64's is built in `linux` and runs here.
        arm = self.job("linux-arm")
        found = [arm.index(step) for step in ("name: licence-notices\n          path: notices\n",
                                              "release_archives.py stage linux-aarch64",
                                              "--licenses | cmp - notices/THIRD-PARTY-LICENSES\n")
                 if step in arm]
        self.assertEqual((len(found), found), (3, sorted(found)))

    def test_a_pull_request_makes_the_notices_too(self):
        """A crate with no text fails there, not at the tag."""
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertLess(text.index("cargo fetch --locked\n"), text.index("make licences\n"))

    def test_what_is_published_is_what_was_packed_and_checked(self):
        body = self.job("publish")
        self.assertRegex(body, r"needs: \[[^\]]*\barchives\b")
        self.assertIn("name: release-archives\n", body)
        found = [body.index(step) for step in ("release_archives.py check", "> SHA256SUMS", "attest-build-provenance",
                                               "gh release create")]
        self.assertEqual(found, sorted(found))


class InstalledByHand(Case):
    def test_install_md_leaves_no_other_builds_programs(self):
        """INSTALL.md's own commands, for one release over another."""
        text = (ROOT / "INSTALL.md").read_text(encoding="utf-8")
        blocks = [b for b in re.findall(r"```sh\n(.*?)```", text, re.S) if "tar xzf spyc-<tag>-<platform>" in b]
        self.assertEqual(len(blocks), 1, "the commands that unpack and install a tarball")
        home = self.d / "home"
        home.mkdir()
        old = home / ".local/lib/spyc/targets/riscv64-unknown-linux-musl/spyc"
        for build, tag in (("1", "v9.9.8"), ("2", "v9.9.9")):
            for made in ("staged", "dist"):
                shutil.rmtree(self.d / made, ignore_errors=True)
            archive = self.packed(tag, build=build)["macos-aarch64"]
            work = self.d / f"down-{build}"
            work.mkdir()
            shutil.copy(archive, work)
            script = blocks[0].replace("<tag>", tag).replace("<platform>", "macos-aarch64")
            self.ok(subprocess.run(["bash", "-euo", "pipefail", "-c", script], cwd=work, capture_output=True, text=True,
                                   env={"HOME": str(home), "PATH": "/usr/bin:/bin"}))
            if build == "1":
                old.parent.mkdir(parents=True)
                old.write_text("a target no longer shipped")
        self.assertFalse(old.exists())
        found = {str(p.relative_to(home / ".local")) for p in (home / ".local").rglob("*") if p.is_file()}
        want = {"bin/spyc", "bin/spyc-jar"} | {f"lib/spyc/targets/{TRIPLES[t]}/{f}" for t in ("linux-x86_64", "linux-aarch64")
                                               for f in ("spyc", "spyc-jar", "build-info")}
        self.assertEqual(found, want)
        for name in want - {n for n in want if n.endswith("build-info")}:
            self.assertIn("build 2", (home / ".local" / name).read_text(encoding="utf-8"), name)


class LocalBuild(Case):
    def make(self, target, *args):
        return subprocess.run(["make", "--no-print-directory", target, *args], cwd=ROOT, capture_output=True, text=True)

    def test_make_install_and_uninstall_take_away_another_builds_programs(self):
        for target in ("install", "uninstall"):
            with self.subTest(target):
                plan = self.ok(self.make(target, "-n", f"PREFIX={self.d}/p", "CI=1", "CARGO_TARGET_DIR=/t")).stdout
                gone = plan.index(f"rm -rf {self.d}/p/lib/spyc/targets")
                if target == "install":
                    self.assertLess(gone, plan.index(f"{self.d}/p/bin/spyc-jar"), "before the new spyc is there")

    def test_make_install_targets_puts_this_builds_beside_it_and_no_others(self):
        head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
        for target in ("linux-x86_64", "linux-aarch64"):
            for name in ("spyc", "spyc-jar"):
                stand_in(self.d / "t" / TRIPLES[target] / "release" / name, name, target, commit=head[:9])
        old = self.d / "p/lib/spyc/targets/old/spyc"
        old.parent.mkdir(parents=True)
        old.write_text("another build's")
        args = ("install-targets", "-o", "release-linux-x86", "-o", "release-linux-arm", f"PREFIX={self.d}/p", "CI=1",
                f"CARGO_TARGET_DIR={self.d}/t", "INSTALL_TARGETS=linux-x86_64 linux-aarch64")
        stand_in(self.d / "p/bin/spyc-jar", "spyc-jar", "here", commit="fedcba987")
        self.refused(self.make(*args), "another build")
        self.assertTrue(old.exists(), "refused before anything goes")
        stand_in(self.d / "p/bin/spyc-jar", "spyc-jar", "here", commit=head[:9])
        self.ok(self.make(*args))
        targets = self.d / "p/lib/spyc/targets"
        self.assertEqual({str(p.relative_to(targets)) for p in targets.rglob("*") if p.is_file()},
                         {f"{TRIPLES[t]}/{f}" for t in ("linux-x86_64", "linux-aarch64") for f in ("spyc", "spyc-jar", "build-info")})

    def test_a_jar_that_cant_run_here_is_read_for_a_local_build_alone(self):
        """A local build's far programs can't run here, so their build is read
        out of the file; a release's stage never reads it."""
        jar = self.d / "jar"
        jar.write_bytes(b"\x7fELF not for here\0" + SHA[:9].encode() + b"2026-12-28 11:12:13 UTC\0rest")
        jar.chmod(0o755)
        args = ("stage", "linux-x86_64", "--spyc", jar, "--jar", jar, "--commit", SHA, "--out", self.d / "staged")
        self.refused(run(*args), "build-info")
        self.ok(run(*args, "--read-build-info"))
        said = (self.d / "staged" / TRIPLES["linux-x86_64"] / "build-info").read_text(encoding="utf-8")
        self.assertEqual(said, f"{SHA[:9]}\n2026-12-28 11:12:13 UTC\n")
        # The time follows the commit with nothing between, and its first digit
        # may be the commit's next one.
        commit = SHA[:9] + "2" * 31
        args = tuple(commit if arg == SHA else arg for arg in args)
        self.ok(run(*args, "--read-build-info"))
        said = (self.d / "staged" / TRIPLES["linux-x86_64"] / "build-info").read_text(encoding="utf-8")
        self.assertEqual(said, f"{SHA[:9]}\n2026-12-28 11:12:13 UTC\n")
        jar.write_bytes(b"\x7fELF 2026-12-28 11:12:13 UTC 2026-12-28 11:12:14 UTC " + SHA[:9].encode())
        self.refused(run(*args, "--read-build-info"), "build-info")


class Debs(Case):
    """`spyc-targets`, a package of its own beside `spyc`."""

    def unpacked(self, tag=TAG):
        archive = self.packed(tag)["linux-x86_64"]
        at = self.d / "unpacked"
        with tarfile.open(archive) as t:
            t.extractall(at)
        return at

    def deb(self, version, targets, path=None):
        env = dict(os.environ, PATH=f"{path}:{os.environ['PATH']}") if path else None
        return subprocess.run(["make", "--no-print-directory", "_deb-targets", "ARCH=amd64", f"TARGETS={targets}",
                               f"VERSION={version}", f"DIST_DIR={self.d}/dist", f"NOTICES={self.d}/beside"], cwd=ROOT,
                              capture_output=True, text=True, env=env)

    def copyright_is_whole(self, tree, package):
        """Debian has a package say its licences in this file, uncompressed."""
        said = (tree / f"usr/share/doc/{package}/copyright").read_text(encoding="utf-8")
        for part in ("https://github.com/Tripstack-Corp/spyc", (ROOT / "LICENSE").read_text(encoding="utf-8"),
                     (self.d / "beside" / NOTICES).read_text(encoding="utf-8")):
            self.assertIn(part, said)

    def keeps_the_tree(self):
        """A stand-in dpkg-deb: the tree it was to pack goes to `DEB.tree`."""
        tool = self.d / "tools/dpkg-deb"
        tool.parent.mkdir()
        tool.write_text('#!/bin/sh\nwhile [ $# -gt 2 ]; do shift; done\ncp -R "$1" "$2.tree" && : > "$2"\n',
                        encoding="utf-8")
        tool.chmod(0o755)
        return tool.parent

    def test_the_package_holds_the_targets_where_spyc_looks_and_goes_with_one_spyc(self):
        at = self.unpacked()
        self.ok(self.deb("9.9.9-rc.1", at / "lib/spyc/targets", self.keeps_the_tree()))
        tree = self.d / "dist/spyc-targets_9.9.9~rc.1_amd64.deb.tree"
        files = {str(p.relative_to(tree)): p.stat().st_mode & 0o777 for p in tree.rglob("*") if p.is_file()}
        control = files.pop("DEBIAN/control")
        self.assertIsNotNone(control)
        want = {}
        for t in ("linux-aarch64", "macos-aarch64"):
            where = f"usr/lib/spyc/targets/{TRIPLES[t]}"
            want.update({f"{where}/spyc": 0o755, f"{where}/spyc-jar": 0o755, f"{where}/build-info": 0o644})
        want["usr/share/doc/spyc-targets/copyright"] = 0o644
        self.assertEqual(files, want)
        self.copyright_is_whole(tree, "spyc-targets")
        said = (tree / "DEBIAN/control").read_text(encoding="utf-8")
        self.assertIn("Package: spyc-targets\n", said)
        self.assertIn("Version: 9.9.9~rc.1\n", said)
        self.assertIn("Depends: spyc (= 9.9.9~rc.1)\n", said)

    def test_a_release_from_3_1_on_needs_its_targets_and_an_older_one_has_none(self):
        tools = self.keeps_the_tree()
        for version in ("2.4.0", "3.0.0-rc.1", "3.0.3"):
            with self.subTest(version):
                self.ok(self.deb(version, self.d / "none", tools))
        self.assertEqual(list(self.d.glob("dist/*.deb")), [])
        for version in ("3.1.0-rc.1", "3.1.0", "3.10.0", "4.0.0"):
            with self.subTest(version):
                self.refused(self.deb(version, self.d / "none", tools), "carries")
        at = self.unpacked() / "lib/spyc/targets"
        (self.d / "beside" / NOTICES).unlink()
        self.refused(self.deb("9.9.9", at, tools), NOTICES)
        beside(self.d)
        (at / TRIPLES["macos-aarch64"] / "build-info").unlink()
        self.refused(self.deb("9.9.9", at, tools), "build-info")

    def test_apt_yml_builds_the_package_from_the_releases_own_archive(self):
        m = re.search(r"- name: Build every deb the archive holds\n        run: \|\n((?:          .*\n|\n)+)",
                      APT.read_text(encoding="utf-8"))
        script = "\n".join(line[10:] for line in m.group(1).splitlines())
        script = script.replace("${{ github.repository }}", "o/r")
        archives = self.packed()
        tools = self.keeps_the_tree()
        work = self.d / "work"
        shutil.copytree(ROOT / "scripts", work / "scripts")
        for name in ("Makefile", "Cargo.toml", "LICENSE"):
            shutil.copy(ROOT / name, work)
        (work / "build-tags.txt").write_text(f"{TAG}\n")
        gh = tools / "gh"
        gh.write_text(f"#!/bin/sh\ncp {archives['linux-x86_64']} {archives['linux-aarch64']} tarballs/\n")
        gh.chmod(0o755)
        self.ok(subprocess.run(["bash", "-c", script], cwd=work, capture_output=True, text=True,
                               env={"PATH": f"{tools}:{os.environ['PATH']}", "HOME": str(self.d), "CI": "1",
                                    "CARGO_TARGET_DIR": "target"}))
        self.assertEqual(sorted(p.name for p in (work / "aptrepo").iterdir()),
                         [f"{p}_9.9.9_{a}.deb" for p in ("spyc-targets", "spyc") for a in ("amd64", "arm64")])
        for package in ("spyc", "spyc-targets"):
            for arch in ("amd64", "arm64"):
                self.copyright_is_whole(work / f"dist/{package}_9.9.9_{arch}.deb.tree", package)

    def test_spycs_own_package_needs_the_notices_from_3_1_on(self):
        tools = self.keeps_the_tree()
        beside(self.d)
        for name in ("spyc", "spyc-jar"):
            stand_in(self.d / "built" / name, name, "linux-x86_64")

        def deb(version):
            return subprocess.run(["make", "--no-print-directory", "_deb", "ARCH=amd64", f"SRC={self.d}/built/spyc",
                                   f"VERSION={version}", f"DIST_DIR={self.d}/dist", f"NOTICES={self.d}/beside"], cwd=ROOT,
                                  capture_output=True, text=True, env=dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}"))

        self.ok(deb("3.1.0"))
        self.copyright_is_whole(self.d / "dist/spyc_3.1.0_amd64.deb.tree", "spyc")
        for lost in (lambda at: at.write_bytes(b""), Path.unlink):
            lost(self.d / "beside" / NOTICES)
            for version in ("3.1.0-rc.1", "3.1.1", "3.10.0", "4.0.0"):
                with self.subTest(version):
                    self.refused(deb(version), NOTICES)
        # apt.yml rebuilds each older release's, whose archive has none.
        for version in ("2.4.0", "3.0.3"):
            with self.subTest(version):
                self.ok(deb(version))
                said = self.d / f"dist/spyc_{version}_amd64.deb.tree/usr/share/doc/spyc/copyright"
                self.assertIn((ROOT / "LICENSE").read_text(encoding="utf-8"), said.read_text(encoding="utf-8"))

    def test_a_package_made_by_hand_refuses_notices_pack_would(self):
        """`make licences` writes them to dist/, where an old file may lie.
        Those of a release's own archive are of its Cargo.lock, not this one."""
        tools = self.keeps_the_tree()
        dist = self.d / "dist"
        dist.mkdir()
        for name in ("spyc", "spyc-jar"):
            stand_in(self.d / "built" / name, name, "linux-x86_64")

        def deb(*more):
            return subprocess.run(["make", "--no-print-directory", "_deb", "ARCH=amd64", f"SRC={self.d}/built/spyc",
                                   "VERSION=9.9.9", f"DIST_DIR={dist}", *more], cwd=ROOT, capture_output=True, text=True,
                                  env=dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}"))

        def notices(**kw):
            shutil.copy(beside(self.d, **kw) / NOTICES, dist / NOTICES)

        notices()
        self.ok(deb())
        for name, kw, why in (("of other crates", {"lock": "0" * 64}, "Cargo.lock"), ("cut short", {"texts": ""}, "cut short"),
                              ("cut short in a text", {"texts": "TEXTS\nPermission is"}, "cut short"),
                              ("without a target", {"triples": [TRIPLES["macos-aarch64"]]}, TRIPLES["linux-x86_64"])):
            with self.subTest(name):
                notices(**kw)
                self.refused(deb(), NOTICES, why)
        beside(self.d, lock="0" * 64)
        self.ok(deb(f"NOTICES={self.d}/beside"))
        beside(self.d, texts="TEXTS\nPermission is")
        self.refused(deb(f"NOTICES={self.d}/beside"), NOTICES, "cut short")

    @unittest.skipUnless(shutil.which("dpkg-deb"), "needs dpkg-deb")
    def test_the_real_package_lists_the_targets(self):
        self.ok(self.deb("9.9.9", self.unpacked() / "lib/spyc/targets"))
        deb = self.d / "dist/spyc-targets_9.9.9_amd64.deb"
        listing = subprocess.run(["dpkg-deb", "-c", deb], capture_output=True, text=True, check=True).stdout
        for name in ("spyc", "spyc-jar", "build-info"):
            self.assertIn(f"./usr/lib/spyc/targets/{TRIPLES['macos-aarch64']}/{name}\n", listing)
        said = subprocess.run(["dpkg-deb", "-f", deb, "Depends"], capture_output=True, text=True, check=True).stdout
        self.assertEqual(said, "spyc (= 9.9.9)\n")


if __name__ == "__main__":
    unittest.main()
