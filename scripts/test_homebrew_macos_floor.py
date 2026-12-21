"""The Homebrew formula asks for the macOS spyc is built for, and installs
spyc-jar beside spyc.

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
    # name it because `on_macos` itself may not carry a url/sha256 (brew audit).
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


def write_sums(d):
    """A SHA256SUMS naming each of 2.5.0's tarballs."""
    Path(d, "SHA256SUMS").write_text(
        "".join(f"{c * 64}  spyc-v2.5.0-{name}.tar.gz\n"
                for c, name in [("a", "macos-aarch64"), ("b", "linux-x86_64"),
                                ("c", "linux-aarch64")]), encoding="utf-8")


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
                self.assertEqual(out.count("depends_on arch: :arm64"), 1, f"run {run}")
                self.assertIn(
                    f"  on_macos do\n    depends_on macos: :{macos}\n    depends_on arch: :arm64\n    on_arm do\n",
                    out)
                # spyc ships no Intel macOS tarball: the rewrite drops on_macos's
                # on_intel block, but on_linux's own on_intel (the x86_64 build)
                # is a different block and must survive.
                self.assertNotIn("on_intel do", out.split("on_linux do")[0])
                self.assertIn("on_linux do\n    on_intel do\n", out)
                self.assertIn('  version "2.5.0"', out)
            self.assertIn('depends_on "rust" => :build', out)

    def test_the_rewrite_moves_the_universal_macos_tarball_to_aarch64(self):
        # spyc ships no universal macOS tarball from 3.0 on: the tap's url
        # moves to the arm64 one and takes its sha256, and the comment about
        # the universal binary goes with it.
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
                self.assertNotIn("universal", out, f"run {run}")
                mac = out.split("  on_macos do\n", 1)[1].split("\n  end\n", 1)[0]
                self.assertIn(
                    '    on_arm do\n'
                    '      url "https://example.invalid/v#{version}/spyc-v#{version}-macos-aarch64.tar.gz"\n'
                    f'      sha256 "{"a" * 64}"\n'
                    '    end', mac, f"run {run}")
                self.assertEqual(out.count("-macos-aarch64.tar.gz"), 1, f"run {run}")
                self.assertIn('shell_output("#{bin}/spyc --version")', out)

    def test_the_rewrite_installs_spyc_jar_beside_spyc_once(self):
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
                self.assertEqual(out.count('bin.install "spyc", "spyc-jar"\n'), 1, f"run {run}: {out}")
                self.assertNotIn('bin.install "spyc"\n', out)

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
