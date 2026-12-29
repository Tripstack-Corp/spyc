"""The Homebrew formula asks for the macOS spyc is built for, installs spyc-jar
beside spyc and the other targets' programs where spyc looks, and keeps an Intel Mac on the last release built for one.

`.cargo/config.toml` sets `MACOSX_DEPLOYMENT_TARGET`, and
`.github/workflows/homebrew.yml` writes `depends_on macos: :$MACOS_MIN` into
the tap's formula on each release. These tests keep the two naming the same
macOS, and run the workflow's rewrite step on a formula shaped like the tap's
at 2.4.0, which named one universal macOS tarball for both Macs.
"""

from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github/workflows/homebrew.yml"

# Homebrew's names for macOS versions (`MacOSVersion::SYMBOLS`).
MACOS_NAMES = {"11": "big_sur", "12": "monterey", "13": "ventura", "14": "sonoma",
               "15": "sequoia", "26": "tahoe"}

FORMULA = """\
class Spyc < Formula
  desc "Terminal workspace for coding agents, built around a shared file commander"
  homepage "https://example.invalid/spyc"
  version "2.4.0"
  license "BSD-3-Clause"

  # `brew install --HEAD spyc` builds the CURRENT stream (main) from source.
  head do
    url "https://example.invalid/spyc.git", branch: "main"
    depends_on "rust" => :build
  end

  on_macos do
    # One universal binary (arm64 + x86_64) serves both Macs. Both arch blocks
    # name it because `on_macos` itself may not carry a url/sha256 (`brew audit`).
    on_arm do
      url "https://example.invalid/v#{version}/spyc-v#{version}-macos-universal.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000001"
    end
    on_intel do
      url "https://example.invalid/v#{version}/spyc-v#{version}-macos-universal.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000001"
    end
  end

  on_linux do
    on_intel do
      url "https://example.invalid/v#{version}/spyc-v#{version}-linux-x86_64.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000002"
    end
    on_arm do
      url "https://example.invalid/v#{version}/spyc-v#{version}-linux-aarch64.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000003"
    end
  end

  def install
    if build.head?
      system "cargo", "install", *std_cargo_args
    else
      bin.install "spyc"
    end
  end

  test do
    assert_match(/\\d+\\.\\d+\\.\\d+/, shell_output("#{bin}/spyc --version"))
  end
end
"""


def rewrite_step():
    """The `Rewrite Formula/spyc.rb` step: (its MACOS_MIN, its run script)."""
    text = WORKFLOW.read_text(encoding="utf-8")
    step = text[text.index("- name: Rewrite Formula/spyc.rb"):]
    step = step[:step.index("\n      - name:", 1)]
    macos = re.search(r"^ +MACOS_MIN: (\w+)$", step, re.M).group(1)
    body = step.split("run: |\n", 1)[1]
    script = "\n".join(line[10:] for line in body.splitlines())
    return macos, script


def write_sums(d, version="2.5.0"):
    """A SHA256SUMS naming each of `version`'s tarballs."""
    Path(d, "SHA256SUMS").write_text(
        "".join(f"{c * 64}  spyc-v{version}-{name}.tar.gz\n"
                for c, name in [("a", "macos-aarch64"), ("b", "linux-x86_64"),
                                ("c", "linux-aarch64")]), encoding="utf-8")


def rewritten(formula, *versions):
    """`formula` after a bump to each of `versions` in turn: (the last run's
    result, the formula it left)."""
    macos, script = rewrite_step()
    with tempfile.TemporaryDirectory() as d:
        Path(d, "tap/Formula").mkdir(parents=True)
        path = Path(d, "tap/Formula/spyc.rb")
        path.write_text(formula, encoding="utf-8")
        for v in versions:
            write_sums(d, v)
            r = subprocess.run(["bash", "-c", script.replace("${{ steps.ver.outputs.version }}", v)], cwd=d,
                               env={"MACOS_MIN": macos, "PATH": "/usr/bin:/bin"}, capture_output=True, text=True)
            if r.returncode != 0:
                break
        return r, path.read_text(encoding="utf-8")


# `on_macos` as a bump leaves it, but for the version an Intel Mac stays on.
ON_MACOS = """\
  on_macos do
    on_arm do
      url "https://example.invalid/v#{version}/spyc-v#{version}-macos-aarch64.tar.gz"
      sha256 "%s"
      depends_on macos: :%s
    end
    on_intel do
      # The last release built for Intel Macs: homebrew.yml in spyc leaves it as it is.
      version "2.4.0"
      url "https://example.invalid/v#{version}/spyc-v#{version}-macos-universal.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000001"
    end
  end
"""


class HomebrewMacosFloor(unittest.TestCase):
    def test_the_formula_asks_for_the_macos_spyc_is_built_for(self):
        # A pattern, not `tomllib`: that needs Python 3.11, and macOS ships 3.9.
        config = (ROOT / ".cargo/config.toml").read_text(encoding="utf-8")
        found = re.search(r'^MACOSX_DEPLOYMENT_TARGET = "([0-9.]+)"$', config, re.M)
        self.assertIsNotNone(found, "no MACOSX_DEPLOYMENT_TARGET line in .cargo/config.toml")
        target = found.group(1)
        major = target.split(".")[0]
        self.assertEqual(rewrite_step()[0], MACOS_NAMES[major],
                         f"MACOSX_DEPLOYMENT_TARGET is {target}: set MACOS_MIN in homebrew.yml to match")

    def test_the_rewrite_puts_one_requirement_in_on_macos_and_is_idempotent(self):
        macos, script = rewrite_step()
        script = script.replace("${{ steps.ver.outputs.version }}", "2.5.0")
        with tempfile.TemporaryDirectory() as d:
            Path(d, "tap/Formula").mkdir(parents=True)
            formula = Path(d, "tap/Formula/spyc.rb")
            formula.write_text(FORMULA, encoding="utf-8")
            Path(d, "SHA256SUMS").write_text(
                "".join(f"{c * 64}  spyc-v2.5.0-{name}.tar.gz\n"
                        for c, name in [("a", "macos-aarch64"), ("b", "linux-x86_64"),
                                        ("c", "linux-aarch64")]), encoding="utf-8")
            for run in (1, 2):
                r = subprocess.run(["bash", "-c", script], cwd=d, env={"MACOS_MIN": macos, "PATH": "/usr/bin:/bin"},
                                   capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, f"run {run}: {r.stdout}{r.stderr}")
                out = formula.read_text(encoding="utf-8")
                self.assertEqual(out.count("depends_on macos:"), 1, f"run {run}")
                # On `on_arm` alone: an Intel Mac's 2.x runs on older macOS too.
                self.assertIn(f'      sha256 "{"a" * 64}"\n      depends_on macos: :{macos}\n    end\n', out)
                self.assertNotIn("depends_on arch:", out)
                self.assertIn("on_linux do\n    on_intel do\n", out)
                self.assertIn('  version "2.5.0"', out)
            self.assertIn('depends_on "rust" => :build', out)

    def test_the_rewrite_moves_the_universal_macos_tarball_to_aarch64(self):
        # spyc ships no universal macOS tarball from 3.0 on: `on_arm`'s url
        # moves to the arm64 one and takes its sha256, and the comment about
        # one binary for both Macs goes.
        macos, script = rewrite_step()
        script = script.replace("${{ steps.ver.outputs.version }}", "2.5.0")
        with tempfile.TemporaryDirectory() as d:
            Path(d, "tap/Formula").mkdir(parents=True)
            formula = Path(d, "tap/Formula/spyc.rb")
            formula.write_text(FORMULA, encoding="utf-8")
            write_sums(d)
            for run in (1, 2):
                r = subprocess.run(["bash", "-c", script], cwd=d, env={"MACOS_MIN": macos, "PATH": "/usr/bin:/bin"},
                                   capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, f"run {run}: {r.stdout}{r.stderr}")
                out = formula.read_text(encoding="utf-8")
                self.assertNotIn("One universal binary", out, f"run {run}")
                self.assertIn(ON_MACOS % ("a" * 64, macos), out, f"run {run}")
                self.assertEqual(out.count("-macos-aarch64.tar.gz"), 1, f"run {run}")
                self.assertIn('shell_output("#{bin}/spyc --version")', out)

    def test_the_rewrite_installs_spyc_jar_and_the_other_targets_once(self):
        macos, script = rewrite_step()
        script = script.replace("${{ steps.ver.outputs.version }}", "2.5.0")
        with tempfile.TemporaryDirectory() as d:
            Path(d, "tap/Formula").mkdir(parents=True)
            formula = Path(d, "tap/Formula/spyc.rb")
            formula.write_text(FORMULA, encoding="utf-8")
            write_sums(d)
            for run in (1, 2):
                r = subprocess.run(["bash", "-c", script], cwd=d, env={"MACOS_MIN": macos, "PATH": "/usr/bin:/bin"},
                                   capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, f"run {run}: {r.stdout}{r.stderr}")
                out = formula.read_text(encoding="utf-8")
                # Not from 2.x's tarball, which has none and which an Intel Mac installs.
                self.assertIn('    else\n      bin.install "spyc"\n'
                              '      bin.install "spyc-jar" if version >= "3.0.0"\n'
                              # Nor before 3.1.0, whose archives are the first to carry them.
                              '      (lib/"spyc").install "lib/spyc/targets" if version >= "3.1.0"\n    end\n',
                              out, f"run {run}")
                self.assertEqual(out.count("bin.install"), 2, f"run {run}: {out}")

    def test_an_intel_mac_stays_on_the_version_the_first_3x_bump_found(self):
        r, out = rewritten(FORMULA, "3.0.0", "3.0.1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('\n  version "3.0.1"\n', out)
        self.assertIn(ON_MACOS % ("a" * 64, rewrite_step()[0]), out)

    def test_a_formula_of_the_arm64_only_shape_installs_the_jar_on_its_own_line(self):
        old = FORMULA.replace('bin.install "spyc"', 'bin.install "spyc", "spyc-jar"')
        self.assertNotEqual(old, FORMULA, "premise")
        self.assertEqual(rewritten(old, "3.0.0")[1], rewritten(FORMULA, "3.0.0")[1])

    def test_the_rewrite_fails_when_it_would_leave_an_intel_mac_with_no_build(self):
        universal = "-macos-universal.tar.gz"
        head, on_macos, rest = FORMULA.partition("  on_macos do\n")
        arm, on_intel, intel = rest.partition("    on_intel do\n")
        intel, linux, tail = intel.partition("  on_linux do\n")
        cases = {
            "no on_intel block": head + on_macos + arm + "  end\n\n" + linux + tail,
            "another tarball": head + on_macos + arm + on_intel
                               + intel.replace(universal, "-macos-aarch64.tar.gz") + linux + tail,
            "a 3.x to pin": FORMULA.replace('version "2.4.0"', 'version "3.0.0"'),
        }
        for name, formula in cases.items():
            with self.subTest(name):
                self.assertNotEqual(formula, FORMULA, "premise")
                r, out = rewritten(formula, "3.0.1")
                self.assertNotEqual(r.returncode, 0)
                self.assertIn("Intel", r.stdout)
                self.assertEqual(out, formula, "a refused bump leaves the formula alone")

    def test_the_rewrite_fails_without_a_bin_install_line(self):
        macos, script = rewrite_step()
        script = script.replace("${{ steps.ver.outputs.version }}", "2.5.0")
        with tempfile.TemporaryDirectory() as d:
            Path(d, "tap/Formula").mkdir(parents=True)
            Path(d, "tap/Formula/spyc.rb").write_text(
                FORMULA.replace('bin.install "spyc"', 'libexec.install "spyc"'), encoding="utf-8")
            write_sums(d)
            r = subprocess.run(["bash", "-c", script], cwd=d, env={"MACOS_MIN": macos, "PATH": "/usr/bin:/bin"},
                               capture_output=True, text=True)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("to install spyc-jar with", r.stdout)

    def test_the_rewrite_fails_without_an_on_macos_block(self):
        macos, script = rewrite_step()
        script = script.replace("${{ steps.ver.outputs.version }}", "2.5.0")
        with tempfile.TemporaryDirectory() as d:
            Path(d, "tap/Formula").mkdir(parents=True)
            Path(d, "tap/Formula/spyc.rb").write_text(FORMULA.replace("  on_macos do", "  on_mac do"),
                                                      encoding="utf-8")
            Path(d, "SHA256SUMS").write_text(
                "".join(f"{c * 64}  spyc-v2.5.0-{name}.tar.gz\n"
                        for c, name in [("a", "macos-aarch64"), ("b", "linux-x86_64"),
                                        ("c", "linux-aarch64")]), encoding="utf-8")
            r = subprocess.run(["bash", "-c", script], cwd=d, env={"MACOS_MIN": macos, "PATH": "/usr/bin:/bin"},
                               capture_output=True, text=True)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("no `on_macos do` block", r.stdout)


if __name__ == "__main__":
    unittest.main()
