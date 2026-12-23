"""Each shipped binary is held to its size budget (#933) and carries no test's
variable: scripts/binary-size.sh, run on stand-in binaries of chosen sizes and
bytes against a budgets file of the test's own, and the checked-in budgets
file names every binary a release ships.
"""

from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts/binary-size.sh"


def run(budgets, binaries, summary=None):
    with tempfile.TemporaryDirectory() as d:
        budget_file = Path(d, "budgets")
        budget_file.write_text(budgets, encoding="utf-8")
        args = []
        for name, size in binaries:
            path = Path(d, name)
            if isinstance(size, bytes):
                path.write_bytes(size)
            elif size is not None:
                path.write_bytes(b"\0" * size)
            args.append(f"{name}={path}")
        env = {"PATH": "/usr/bin:/bin", "SPYC_SIZE_BUDGETS": str(budget_file)}
        if summary is not None:
            env["GITHUB_STEP_SUMMARY"] = str(Path(d, "summary"))
        r = subprocess.run(["bash", str(SCRIPT), *args], env=env, capture_output=True, text=True)
        written = Path(d, "summary").read_text(encoding="utf-8") if summary else ""
        return r, written

# Every debug knob a release build must not carry, as the refuter of #1793's
# rounds 2 and 3 found them: R1, a release pause point reading only
# SPYC_PAUSE; R2, a point compiled in with the variable that asks for it.
# Neither names a directory variable.
KNOBS_FOUND = (
    "SPYC_PAUSE", "SPYC_JAR_PAUSE", "SPYC_PANIC_AT", "SPYC_JAR_PANIC_AT",
)

# Names in debug-only code that are no knobs: release code holds them too, so
# a release binary may.
ALSO_IN_RELEASE = {"SPYC_JAR_SOCKET"}

NAME = re.compile(r"SPYC_[A-Z0-9_]+")
# The hidden argument that hands a debug spyc its knobs (`spyc_jar::knobs`).
ARG = "--spyc-debug-knob"
KEPT = re.compile(r"SPYC_[A-Z0-9_]+|--spyc-debug-knob=?")
RAW = re.compile(r'r(#*)"')
CHAR = re.compile(r"'(?:[^'\\\n]|\\.[^'\n]{0,8})'")
DEBUG_ATTR = re.compile(r"#\[cfg\((?:all\()?debug_assertions[^\]]*\]")
TEST_ATTR = re.compile(r"#\[cfg\(test\)\]")
MOD_DECL = re.compile(r"^\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")


def cleaned(text):
    """`text` with comments and char literals dropped and each string, raw or
    not, emptied, but for one that is a whole `SPYC_` name or the hidden
    argument; its lines kept."""
    out, i, n = [], 0, len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if text.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth:
                if text.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif text.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    out.append("\n" if text[i] == "\n" else "")
                    i += 1
            continue
        raw = RAW.match(text, i)
        if raw and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            end = '"' + raw.group(1)
            k = text.find(end, raw.end())
            k = n if k < 0 else k
            body = text[raw.end():k]
            out.append(f'"{body}"' if KEPT.fullmatch(body) else '""' + "\n" * body.count("\n"))
            i = k + len(end)
            continue
        if c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            body = text[i + 1:j]
            out.append(f'"{body}"' if KEPT.fullmatch(body) else '""' + "\n" * body.count("\n"))
            i = j + 1
            continue
        if c == "'":
            ch = CHAR.match(text, i)
            if ch:
                out.append("' '")
                i = ch.end()
                continue
        out.append(c)
        i += 1
    return "".join(out)


def item_end(s, i):
    """Where the item that starts at `i` (past its attribute) ends."""
    n = len(s)
    while True:
        while i < n and s[i].isspace():
            i += 1
        if not s.startswith("#[", i):
            break
        depth = 0
        while i < n:
            depth += {"[": 1, "]": -1}.get(s[i], 0)
            i += 1
            if depth == 0:
                break
    braces = parens = 0
    while i < n:
        c = s[i]
        if c in "([":
            parens += 1
        elif c in ")]":
            parens -= 1
        elif c == "{":
            braces += 1
        elif c == "}":
            braces -= 1
            if braces == 0:
                return i + 1
        elif c == ";" and braces == 0 and parens == 0:
            return i + 1
        i += 1
    return n


def spans(s, attr):
    return [(m.start(), item_end(s, m.end())) for m in attr.finditer(s)]


def production_names():
    """Each `"SPYC_…"` string of spyc's and the jar's production code, and
    each holding the hidden argument, with
    where it is and whether a debug build alone compiles it: inside an item
    under `#[cfg(debug_assertions)]`, or in a module declared under it.
    Test modules and files are left out."""
    listed = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "src/*.rs", "crates/spyc-jar/src/*.rs"],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    files = {}
    for f in listed:
        s = cleaned((ROOT / f).read_text(encoding="utf-8"))
        files[f] = (s, spans(s, TEST_ATTR), spans(s, DEBUG_ATTR))

    def modules_under(s, ranges, f):
        base = f.rsplit("/", 1)[0] + "/" if f.endswith(("/mod.rs", "/lib.rs", "/main.rs")) else f[:-3] + "/"
        for a, b in ranges:
            decl = MOD_DECL.match(s[a:b])
            if decl:
                yield base + decl.group(1)

    test_mods, debug_mods = set(), set()
    for f, (s, tests, debugs) in files.items():
        test_mods.update(modules_under(s, tests, f))
        debug_mods.update(modules_under(s, debugs, f))

    def under(f, mods):
        return any(f in (m + ".rs", m + "/mod.rs") or f.startswith(m + "/") for m in mods)

    out = []
    for f, (s, tests, debugs) in files.items():
        if under(f, test_mods) or "/tests/" in f or f.endswith("tests.rs"):
            continue
        whole = under(f, debug_mods)
        for m in re.finditer(r'"(SPYC_[A-Z0-9_]+|--spyc-debug-knob)=?"', s):
            at = m.start()
            if any(a <= at < b for a, b in tests):
                continue
            debug = whole or any(a <= at < b for a, b in debugs)
            out.append((m.group(1), f"{f}:{s.count(chr(10), 0, at) + 1}", debug))
    return out


def debug_only():
    script = SCRIPT.read_text(encoding="utf-8")
    listed = re.search(r'^debug_only="([^"]*)"$', script, re.M)
    assert listed, "binary-size.sh names what only a debug build holds"
    return listed.group(1).split()


class BinarySizeBudget(unittest.TestCase):
    def test_a_binary_within_its_budget_passes_and_says_the_room_left(self):
        r, summary = run("spyc-x 2048\n", [("spyc-x", 1024)], summary=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("left", r.stdout)
        self.assertIn("`spyc-x`", summary)

    def test_a_binary_over_its_budget_fails(self):
        r, _ = run("spyc-x 1000\n", [("spyc-x", 1001)])
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("OVER", r.stdout)

    def test_a_binary_with_no_budget_or_none_there_fails(self):
        r, _ = run("spyc-x 1000\n", [("spyc-y", 10)])
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("no budget", r.stdout)
        r, _ = run("spyc-x 1000\n", [("spyc-x", None)])
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("no binary", r.stdout)

    def test_a_binary_carrying_the_test_lifeline_fails(self):
        # A debug build's jar reads SPYC_JAR_TEST_LIFELINE, and a debug
        # spyc's tests set it: neither may reach a release binary.
        carrying = b"\0" * 100 + b"SPYC_JAR_TEST_LIFELINE" + b"\0" * 100
        r, _ = run("spyc-x 1000\nspyc-y 1000\n", [("spyc-x", carrying), ("spyc-y", 10)])
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("spyc-x: carries SPYC_JAR_TEST_LIFELINE", r.stdout)
        self.assertNotIn("spyc-y: carries", r.stdout)

    def test_a_binary_carrying_a_pause_points_variable_fails(self):
        # A pause point reads its FIFOs' directory from SPYC_PAUSE_DIR
        # (spyc's) or SPYC_JAR_PAUSE_DIR (the jar's): a release binary that
        # holds either has a pause point compiled in (#1793).
        for var in (b"SPYC_PAUSE_DIR", b"SPYC_JAR_PAUSE_DIR"):
            carrying = b"\0" * 100 + var + b"\0" * 100
            r, _ = run("spyc-x 1000\nspyc-y 1000\n", [("spyc-x", carrying), ("spyc-y", 10)])
            self.assertEqual(r.returncode, 1, r.stdout)
            self.assertIn(f"spyc-x: carries {var.decode()}", r.stdout)
            self.assertNotIn("spyc-y: carries", r.stdout)

    def test_every_pause_directory_variable_is_one_the_check_looks_for(self):
        # Fails closed: each set of pause variables crates/spyc-jar/src/pause.rs
        # defines has its directory's name checked, so a set added or renamed
        # there can't reach a release binary unseen.
        pause = (ROOT / "crates/spyc-jar/src/pause.rs").read_text(encoding="utf-8")
        dirs = re.findall(r'^\s*dir: "([A-Z_]+)",$', pause, re.M)
        self.assertGreaterEqual(len(dirs), 2, "premise: the jar's and spyc's pause variables")
        script = SCRIPT.read_text(encoding="utf-8")
        listed = re.search(r'^debug_only="([^"]*)"$', script, re.M)
        self.assertIsNotNone(listed, "binary-size.sh names what only a debug build holds")
        for d in dirs:
            self.assertIn(d, listed.group(1).split(), f"{d} isn't checked")

    def test_a_binary_carrying_a_debug_knob_fails(self):
        # A pause point or fault point compiled into a release build reads its
        # knob, whether or not it names a directory (#1793).
        for var in KNOBS_FOUND:
            carrying = b"\0" * 100 + var.encode() + b"\0" * 100
            r, _ = run("spyc-x 1000\nspyc-y 1000\n", [("spyc-x", carrying), ("spyc-y", 10)])
            self.assertEqual(r.returncode, 1, f"{var}: {r.stdout}")
            self.assertIn(f"spyc-x: carries {var}", r.stdout)
            self.assertNotIn("spyc-y: carries", r.stdout)

    def test_every_debug_knob_is_one_the_check_looks_for(self):
        # Fails closed: each variable a debug build alone reads (a name in an
        # item under #[cfg(debug_assertions)]) is one binary-size.sh looks
        # for, so a knob added the debug-only way can't reach a release
        # binary unseen. A name release code holds too is no knob, but each is
        # named here: it may as well be a knob read outside its cfg.
        names = production_names()
        knobs = {name: at for name, at, debug in names if debug}
        self.assertGreaterEqual(len(knobs), 15, f"premise: the debug knobs are found: {knobs}")
        unlisted = {name: at for name, at in knobs.items() if name not in debug_only()}
        release = {name for name, _, debug in names if not debug}
        self.assertEqual(unlisted.keys() & release, ALSO_IN_RELEASE, "names in debug-only and in release code")
        missing = sorted(f"{name} ({at})" for name, at in unlisted.items() if name not in ALSO_IN_RELEASE)
        self.assertEqual(missing, [], "debug knobs binary-size.sh doesn't look for")

    def test_a_knob_named_in_a_raw_string_is_found(self):
        # A knob read by its name in a raw string is found as one in a plain
        # string is, so a new one can't stay off the list the check looks for
        # (#1793, rref45's X8). A raw string that is not a whole name is
        # still emptied, its lines kept.
        for written in ('r"SPYC_NEW_KNOB"', 'r#"SPYC_NEW_KNOB"#'):
            s = cleaned(f"#[cfg(debug_assertions)]\nfn f() {{ std::env::var_os({written}); }}\n")
            self.assertIn('"SPYC_NEW_KNOB"', s, f"{written}: {s!r}")
        s = cleaned('let a = r"SPYC_A and more\n";\nlet b = 1;\n')
        self.assertNotIn("SPYC_A", s)
        self.assertEqual(s.count("\n"), 3, repr(s))

    def test_each_knob_the_check_looks_for_is_read_by_a_debug_build_alone(self):
        # The other half, run before any release build: a name binary-size.sh
        # fails a release binary for is never in code a release build compiles.
        names = production_names()
        listed = debug_only()
        self.assertTrue(
            any(debug and name in listed for name, _, debug in names),
            "premise: a knob is found in debug-only code",
        )
        outside = sorted(f"{name} at {at}" for name, at, debug in names if name in listed and not debug)
        self.assertEqual(outside, [], "a knob a release build compiles")

    def test_a_binary_carrying_the_hidden_argument_fails(self):
        # A debug spyc started with a knob in its environment execs itself
        # with the knob handed over as this argument: a release binary that
        # holds it has that restart compiled in.
        carrying = b"\0" * 100 + ARG.encode() + b"=SPYC_PAUSE=x" + b"\0" * 100
        r, _ = run("spyc-x 1000\nspyc-y 1000\n", [("spyc-x", carrying), ("spyc-y", 10)])
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn(f"spyc-x: carries {ARG}", r.stdout)
        self.assertNotIn("spyc-y: carries", r.stdout)

    def test_the_hidden_argument_is_in_debug_only_code_alone(self):
        # Fails closed: the argument is found where spyc builds and reads it,
        # in code a debug build alone compiles, and nowhere else.
        found = [(at, debug) for name, at, debug in production_names() if name == ARG]
        self.assertTrue(any(debug for _, debug in found), f"premise: {ARG} is found: {found}")
        self.assertEqual([at for at, debug in found if not debug], [], f"{ARG} in code a release build compiles")
        self.assertIn(ARG, debug_only(), f"binary-size.sh doesn't look for {ARG}")

    def test_every_knob_the_check_looks_for_is_one_spyc_takes(self):
        # Fails closed: each knob on the list is one a debug spyc takes out of
        # its environment (spyc_jar::knobs::NAMES), so a new knob can't reach
        # what spyc starts, and each one there is on the list.
        knobs = (ROOT / "crates/spyc-jar/src/knobs.rs").read_text(encoding="utf-8")
        names = re.search(r"pub const NAMES: \[&str; \d+\] = \[([^\]]*)\];", knobs)
        self.assertIsNotNone(names, "premise: spyc_jar::knobs::NAMES is found")
        taken = sorted(re.findall(r'"(SPYC_[A-Z0-9_]+)"', names.group(1)))
        listed = sorted(n for n in debug_only() if n != ARG)
        self.assertEqual(taken, listed, "the knobs spyc takes and the ones the check looks for")

    def test_every_binary_release_yml_ships_has_a_budget_and_is_checked(self):
        budgets = (ROOT / "scripts/binary-size-budgets").read_text(encoding="utf-8")
        named = {l.split()[0] for l in budgets.splitlines() if l.strip() and not l.startswith("#")}
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        checked = set(re.findall(r"\b(spyc(?:-jar)?-(?:macos-aarch64|linux-x86_64|linux-aarch64))=", release))
        shipped = {f"{b}-{p}" for b in ("spyc", "spyc-jar")
                   for p in ("macos-aarch64", "linux-x86_64", "linux-aarch64")}
        self.assertEqual(named, shipped, "a budget per shipped binary")
        self.assertEqual(checked, shipped, "release.yml checks every shipped binary")


if __name__ == "__main__":
    unittest.main()