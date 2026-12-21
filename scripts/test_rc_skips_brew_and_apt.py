"""An rc tag updates neither the Homebrew tap nor the apt archive, and a dry
run rehearses either one for any tag without publishing.

Runs `scripts/release-channel-mode.sh`, and homebrew.yml's and apt.yml's own
steps taken from the workflow files, with a stand-in `gh` that lists or
describes synthetic releases.
"""

from pathlib import Path
import os
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github/workflows"
MODE = ROOT / "scripts/release-channel-mode.sh"

# The releases as they stand: 2.0.0 to 2.4.0, and 2.4.0's three rcs.
TODAY = ["v2.4.0", "v2.4.0-rc.3", "v2.4.0-rc.2", "v2.4.0-rc.1", "v2.3.0", "v2.2.0",
         "v2.1.1", "v2.1.0", "v2.0.3", "v2.0.2", "v2.0.0"]
TODAY_STABLE = sorted(t for t in TODAY if "-" not in t)
SOAK = [f"v3.0.0-rc.{k}" for k in range(5, 0, -1)]


def step_script(workflow, name):
    """The `run: |` script of the step called `name` in `workflow`."""
    text = (WORKFLOWS / workflow).read_text(encoding="utf-8")
    m = re.search(rf"^      - name: {re.escape(name)}\n(?:        (?!run:).*\n)*        run: \|\n((?:          .*\n|\n)+)",
                  text, re.M)
    if m is None:
        raise AssertionError(f"{workflow} has no step {name!r} with a run script")
    return "\n".join(line[10:] for line in m.group(1).splitlines())


def fake_gh(bindir, releases, prerelease):
    """A `gh` that lists `releases` (newest first) and says whether a tag's
    release is a prerelease."""
    gh = Path(bindir, "gh")
    gh.write_text(
        "#!/bin/sh\n"
        'case "$1 $2" in\n'
        f"  'release list') printf '%s\\n' {' '.join(releases)} ;;\n"
        f"  'release view') echo {'true' if prerelease else 'false'} ;;\n"
        '  *) echo "unexpected gh $*" >&2; exit 3 ;;\n'
        "esac\n", encoding="utf-8")
    gh.chmod(0o755)


def run_step(script, cwd, bindir, env):
    full = {"PATH": f"{bindir}:/usr/bin:/bin", "GITHUB_REPOSITORY": "example/spyc",
            "GITHUB_EVENT_NAME": "workflow_dispatch", **env}
    return subprocess.run(["bash", "-euo", "pipefail", "-c", script], cwd=cwd, env=full,
                          capture_output=True, text=True)


def outputs(path):
    return dict(line.split("=", 1) for line in Path(path).read_text(encoding="utf-8").splitlines())


class ChannelMode(unittest.TestCase):
    def mode(self, tag, prerelease, dry_run):
        return subprocess.run([str(MODE), tag, prerelease, dry_run], capture_output=True, text=True)

    def test_a_stable_tag_publishes(self):
        r = self.mode("v3.0.0", "false", "false")
        self.assertEqual((r.returncode, r.stdout), (0, "publish\n"), r.stderr)

    def test_an_rc_is_refused_unless_it_is_a_dry_run(self):
        for tag, prerelease in (("v3.0.0-rc.1", "false"), ("v3.0.0-rc.1", "true"),
                                ("v3.0.0-beta.2", "false"), ("v3.0.0", "true")):
            with self.subTest(tag=tag, prerelease=prerelease):
                r = self.mode(tag, prerelease, "false")
                self.assertEqual((r.returncode, r.stdout), (1, ""))
                self.assertIn("dry_run=true", r.stderr)

    def test_a_dry_run_takes_any_tag(self):
        for tag, prerelease in (("v3.0.0-rc.1", "true"), ("v3.0.0", "false")):
            with self.subTest(tag=tag):
                r = self.mode(tag, prerelease, "true")
                self.assertEqual((r.returncode, r.stdout), (0, "dry-run\n"), r.stderr)

    def test_bad_arguments_are_refused(self):
        for args in (("3.0.0", "false", "false"), ("v3.0.0", "yes", "false"), ("v3.0.0", "false", "")):
            with self.subTest(args=args):
                self.assertEqual(self.mode(*args).returncode, 2)


class DispatchedWorkflowsRefuseAnRc(unittest.TestCase):
    """Each workflow's mode step, as dispatched: an rc fails the run before
    anything is built, and a dry run goes ahead."""

    CASES = (("homebrew.yml", "spyc/scripts"), ("apt.yml", "scripts"))

    def resolve(self, workflow, scripts_at, tag, prerelease, dry_run):
        with tempfile.TemporaryDirectory() as d:
            Path(d, scripts_at).parent.mkdir(parents=True, exist_ok=True)
            Path(d, scripts_at).symlink_to(ROOT / "scripts")
            fake_gh(d, [], prerelease)
            out = Path(d, "out")
            out.touch()
            r = run_step(step_script(workflow, "Resolve tag, version + mode"), d, d,
                         {"TAG": tag, "DRY_RUN": dry_run, "EVENT_PRERELEASE": "", "GITHUB_OUTPUT": str(out)})
            return r, outputs(out) if r.returncode == 0 else {}

    def test_an_rc_dispatch_fails(self):
        for workflow, scripts_at in self.CASES:
            for tag, prerelease in (("v3.0.0-rc.1", True), ("v3.0.0", True)):
                with self.subTest(workflow=workflow, tag=tag):
                    r, _ = self.resolve(workflow, scripts_at, tag, prerelease, "false")
                    self.assertNotEqual(r.returncode, 0, r.stdout)
                    self.assertIn("is a prerelease", r.stderr)

    def test_an_rc_dry_run_and_a_stable_publish_go_ahead(self):
        for workflow, scripts_at in self.CASES:
            for tag, prerelease, dry_run, mode in (("v3.0.0-rc.1", True, "true", "dry-run"),
                                                   ("v3.0.0", False, "false", "publish")):
                with self.subTest(workflow=workflow, tag=tag):
                    r, out = self.resolve(workflow, scripts_at, tag, prerelease, dry_run)
                    self.assertEqual(r.returncode, 0, r.stderr)
                    self.assertEqual(out, {"tag": tag, "version": tag[1:], "mode": mode})


class AptArchiveHoldsStableReleasesOnly(unittest.TestCase):
    """apt.yml's plan step, over a release list: which tags it builds."""

    def plan(self, releases, tag, mode):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "scripts").symlink_to(ROOT / "scripts")
            fake_gh(d, releases, False)
            script = step_script("apt.yml", "Decide which versions the archive holds")
            script = script.replace("${{ github.repository }}", "example/spyc")
            r = run_step(script, d, d, {"TAG": tag, "MODE": mode})
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            return sorted(Path(d, "build-tags.txt").read_text(encoding="utf-8").split())

    def test_today_the_archive_holds_every_stable_release(self):
        self.assertEqual(self.plan(TODAY, "v2.4.0", "publish"), TODAY_STABLE)

    def test_a_stable_release_during_a_soak_adds_no_rc(self):
        releases = ["v2.4.1"] + SOAK + TODAY
        self.assertEqual(self.plan(releases, "v2.4.1", "publish"), sorted(TODAY_STABLE + ["v2.4.1"]))

    def test_the_stable_release_after_its_rcs_drops_none_of_the_others(self):
        releases = ["v3.0.0"] + SOAK + TODAY
        self.assertEqual(self.plan(releases, "v3.0.0", "publish"), sorted(TODAY_STABLE + ["v3.0.0"]))

    def test_an_rc_dry_run_adds_that_rc_alone(self):
        releases = SOAK[-1:] + TODAY
        self.assertEqual(self.plan(releases, "v3.0.0-rc.1", "dry-run"), sorted(TODAY_STABLE + ["v3.0.0-rc.1"]))


class NothingPublishesOutsidePublishMode(unittest.TestCase):
    """The steps that publish run only in `publish` mode, and release.yml
    dispatches neither channel for an rc."""

    def test_the_publishing_steps_are_gated(self):
        brew = (WORKFLOWS / "homebrew.yml").read_text(encoding="utf-8")
        self.assertRegex(brew, r"- name: Commit \+ push to the tap\n        if: steps\.ver\.outputs\.mode == 'publish'\n")
        apt = (WORKFLOWS / "apt.yml").read_text(encoding="utf-8")
        self.assertRegex(apt, r"- name: Upload the archive as the Pages artifact\n        if: steps\.ver\.outputs\.mode == 'publish'\n")
        self.assertRegex(apt, r"  deploy:\n(?:    .*\n)*?    if: needs\.build\.outputs\.mode == 'publish'\n")

    def test_a_published_prerelease_runs_neither_channel(self):
        skip = ("    if: github.event_name != 'release' || "
                "!(github.event.release.prerelease || contains(github.event.release.tag_name, '-'))\n")
        for workflow in ("homebrew.yml", "apt.yml"):
            with self.subTest(workflow=workflow):
                self.assertIn(skip, (WORKFLOWS / workflow).read_text(encoding="utf-8"))

    def test_release_yml_dispatches_no_channel_for_an_rc(self):
        text = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")
        m = re.search(r"- name: Bump downstream channels.*\n(?:        #.*\n)*        if: (.*)\n", text)
        self.assertIsNotNone(m, "the dispatch step carries an `if`")
        self.assertEqual(m.group(1), "${{ !contains(github.ref_name, '-') }}")


class PrunePolicy(unittest.TestCase):
    def test_prune_drops_every_rc_and_keeps_every_stable(self):
        with tempfile.TemporaryDirectory() as d:
            names = [f"spyc_{v}_{a}.deb" for v in ("2.4.0", "2.4.1", "2.4.0~rc.3", "3.0.0~rc.1", "3.0.0~rc.2")
                     for a in ("amd64", "arm64")]
            for n in names:
                Path(d, n).touch()
            dry = subprocess.run([str(ROOT / "scripts/prune-apt-repo.sh"), "--dry-run", d],
                                 capture_output=True, text=True, check=True)
            self.assertEqual(sorted(os.listdir(d)), sorted(names), "a dry run removes nothing")
            self.assertEqual(dry.stdout.count("would remove"), 7, dry.stdout)
            subprocess.run([str(ROOT / "scripts/prune-apt-repo.sh"), d], capture_output=True, check=True)
            self.assertEqual(sorted(os.listdir(d)), sorted(n for n in names if "~" not in n))


if __name__ == "__main__":
    unittest.main()
