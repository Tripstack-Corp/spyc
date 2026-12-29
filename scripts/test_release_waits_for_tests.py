"""A tag publishes nothing until the Linux tests have passed at its commit (#1447).

A GitHub release and a crates.io version can't be taken back, so each job of
release.yml that publishes must reach, through `needs`, the tests ci.yml runs
on a PR. Read as text: no YAML parser is a dependency, and a reading that finds
no publishing job, or no tests, is a fault.
"""

from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github/workflows"

# What a job that publishes runs.
PUBLISHING = ("gh release create", "cargo publish")
# release.yml's jobs that publish.
PUBLISHERS = {"publish", "crates"}
# ci.yml's job that stands for every Linux test, and the steps of the jobs it
# needs that run them. Each step is this line and a name, no more: an `if:`
# could skip it, and more after the command could pass when the tests fail.
TESTS = "Tests (cargo test --all-targets)"
TEST_STEPS = ("run: make test-shard SHARD=${{ matrix.part }}", "run: make test-scripts")
LEVELS = ("none", "read", "write")


def workflow(name):
    return (WORKFLOWS / name).read_text(encoding="utf-8")


def code(text):
    """`text`'s lines without comments or blank lines."""
    lines = (re.sub(r"(^|\s)#.*$", "", line).rstrip() for line in text.splitlines())
    return [line for line in lines if line]


def children(lines, key, at):
    """What `key:` holds at indent `at`: the rest of its line, and the lines
    under it. None when it isn't there."""
    for i, line in enumerate(lines):
        m = re.fullmatch(rf" {{{at}}}{re.escape(key)}:(.*)", line)
        if m:
            under = []
            for sub in lines[i + 1:]:
                if len(sub) - len(sub.lstrip()) <= at:
                    break
                under.append(sub)
            return m.group(1).strip(), under
    return None


def jobs(text):
    """Each job's lines, by its id."""
    _, body = children(code(text), "jobs", 0) or ("", [])
    ids = [m.group(1) for line in body if (m := re.fullmatch(r"  ([\w-]+):", line))]
    return {i: children(body, i, 2)[1] for i in ids}


def value(job, key):
    """The one-line value of a job's `key`, or None."""
    found = children(job, key, 4)
    return found[0] if found else None


def needs(job):
    inline, under = children(job, "needs", 4) or ("", [])
    return re.findall(r"[\w-]+", inline) + [line.strip().removeprefix("- ") for line in under]


def steps(job):
    """Each step of a job: its lines, without the dash that opens it."""
    found = []
    for line in (children(job, "steps", 4) or ("", []))[1]:
        if line.startswith("      - "):
            found.append([])
        found[-1].append(line[8:])
    return found


def permissions(lines, at):
    """The scopes a `permissions:` block at indent `at` grants, or None."""
    found = children(lines, "permissions", at)
    return dict(line.strip().split(": ") for line in found[1]) if found else None


def reached(all_jobs, start):
    """The jobs that must succeed before `start` runs. A job with an `if:`
    may run, or be skipped, whatever the jobs it needs did, so nothing is
    reached through one."""
    found, todo = set(), [start]
    while todo:
        job = all_jobs.get(todo.pop(), [])
        if value(job, "if") is None:
            todo += [n for n in needs(job) if n not in found]
            found.update(needs(job))
    return found


def called_faults(caller, granted, called):
    """What keeps the job `caller` of release.yml, whose workflow grants
    `granted`, from running the workflow `called`'s Linux tests."""
    faults = []
    lines = code(called)
    if children(children(lines, "on", 0)[1], "workflow_call", 2) is None:
        faults.append("the workflow it calls has no workflow_call trigger")
    called_jobs = jobs(called)
    stands = [i for i, job in called_jobs.items() if value(job, "name") == TESTS]
    parts = [called_jobs[n] for i in stands for n in needs(called_jobs[i])]
    whole = [[line for line in step if not line.startswith("name: ")] for job in parts for step in steps(job)]
    for step in TEST_STEPS:
        if [step] not in whole:
            faults.append(f"no job that {TESTS!r} needs has a step that is `{step}` and a name, no more")
    for job in parts:
        if not (value(job, "runs-on") or "").startswith("ubuntu-"):
            faults.append(f"{value(job, 'name')!r} isn't a Linux job")
        if value(job, "if") is not None or any("continue-on-error" in line for line in job):
            faults.append(f"{value(job, 'name')!r} can be skipped, or fail and count as passed")
    # A called job that asks for more than its caller grants makes the whole
    # of release.yml invalid: at the tag, nothing runs at all.
    grants = permissions(caller, 4) or granted
    asked = [permissions(lines, 0) or {}] + [permissions(job, 4) or {} for job in called_jobs.values()]
    for scope, level in ((s, lv) for block in asked for s, lv in block.items()):
        if LEVELS.index(level) > LEVELS.index(grants.get(scope, "none")):
            faults.append(f"the workflow it calls asks for `{scope}: {level}`, which it doesn't grant")
    return faults


def faults(release, read=workflow):
    """Each way a tag could publish with the Linux tests failed or not run."""
    found = []
    all_jobs = jobs(release)
    publishers = {i for i, job in all_jobs.items() if any(c in line for c in PUBLISHING for line in job)}
    if publishers != PUBLISHERS:
        found.append(f"the jobs that publish are {sorted(publishers)}, not {sorted(PUBLISHERS)}")
    granted = permissions(code(release), 0) or {}
    for publisher in sorted(publishers | PUBLISHERS):
        callers = [(i, m.group(1)) for i in sorted(reached(all_jobs, publisher))
                   if (m := re.fullmatch(r"\./\.github/workflows/(ci\.yml)", value(all_jobs.get(i, []), "uses") or ""))]
        if not callers:
            found.append(f"`{publisher}` waits for no Linux tests")
        for i, name in callers:
            if value(all_jobs[i], "if") is not None:
                found.append(f"`{publisher}` waits for `{i}`, which can be skipped")
            found += [f"`{publisher}` waits for `{i}`: {f}" for f in called_faults(all_jobs[i], granted, read(name))]
    return found


class ReleaseWaitsForTests(unittest.TestCase):
    maxDiff = None

    def edited(self, text, old, new):
        self.assertIn(old, text, "premise: the workflow holds what is edited")
        return text.replace(old, new, 1)

    def test_each_job_that_publishes_needs_the_linux_tests(self):
        self.assertEqual(faults(workflow("release.yml")), [])

    def test_the_crates_wait_for_the_release_and_never_hold_it(self):
        """A version on crates.io can't be taken back, so the crates go last (#2514)."""
        all_jobs = jobs(workflow("release.yml"))
        self.assertEqual(needs(all_jobs["crates"]), ["publish"])
        self.assertNotIn("crates", reached(all_jobs, "publish"))

    def test_each_way_past_the_tests_is_a_fault(self):
        release, ci = workflow("release.yml"), workflow("ci.yml")
        self.assertEqual(faults(release), [], "premise: the workflows as they stand pass")
        crates = "  crates:\n    name: Publish to crates.io\n"
        publish = "    name: Sign + publish release\n"
        calls = "    uses: ./.github/workflows/ci.yml\n"
        for old, new in (
            ("    needs: [tests, archives, ", "    needs: [archives, "),
            (crates + "    needs: publish\n", crates),
            (crates + "    needs: publish\n", crates + "    needs: [macos, linux]\n"),
            (crates, crates + "    if: always()\n"),
            (publish, publish + "    if: ${{ !cancelled() }}\n"),
            (crates, "  cargo:\n    name: Publish to crates.io\n"),
            ("cargo publish --locked", "cargo package --locked"),
            (calls, calls + "    if: github.ref_type == 'branch'\n"),
            (calls, "    uses: ./.github/workflows/vendored-archives.yml\n"),
            ("      actions: read\n", ""),
        ):
            with self.subTest(release=old, becomes=new):
                self.assertNotEqual(faults(self.edited(release, old, new)), [])
        part = "    name: Tests, ${{ matrix.part }}\n    needs: changes\n    runs-on: "
        every = "    needs: [changes, test-part, test-scripts]\n"
        shard = "        run: make test-shard SHARD=${{ matrix.part }}\n"
        scripts = "        run: make test-scripts\n"
        for old, new in (
            ("  workflow_call:\n", ""),
            (every, "    needs: [changes, test-scripts]\n"),
            (every, "    needs: [changes, test-part]\n"),
            (f"    name: {TESTS}\n", "    name: Tests\n"),
            (part + "ubuntu-latest\n", part + "macos-latest\n"),
            (part, "    continue-on-error: true\n" + part),
            (part, "    if: github.event_name == 'pull_request'\n" + part),
            ("      actions: read\n", "      actions: write\n"),
            # A step passed over, or one whose command passes whatever the tests did.
            (shard, "        if: github.event_name == 'pull_request'\n" + shard),
            (shard, shard.replace("\n", " || true\n")),
            (shard, shard + "          || true\n"),
            (scripts, "        if: github.ref_type == 'branch'\n" + scripts),
            (scripts, scripts.replace("\n", " || true\n")),
            (scripts, "        run: |\n          make test-scripts\n          true\n"),
        ):
            with self.subTest(ci=old, becomes=new):
                self.assertNotEqual(faults(release, lambda _: self.edited(ci, old, new)), [])


if __name__ == "__main__":
    unittest.main()
