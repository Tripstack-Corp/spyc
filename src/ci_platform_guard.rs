//! The jar's tests run on macOS in CI (F3 of the pre-3.0 review). The jar's
//! macOS-only paths (the upgrade's holder, `getpeereid` and `LOCAL_PEERPID`,
//! `SO_NOSIGPIPE`, sockets under `$TMPDIR`) are tested nowhere else in CI, so
//! a workflow runs `make test` on a macOS runner on every version tag, by hand,
//! and on each PR that changes the jar's code or its tests (until 3.0.0, every
//! PR that changes Rust code or a Cargo file). The workflow starts on every
//! PR and skips its tests on one that changes none of those paths, so its
//! check reports on each PR and can be required. Read as text: no
//! YAML parser is a dependency, and the reading fails closed.

use std::path::{Path, PathBuf};

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn workflows() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(repo().join(".github/workflows"))
        .expect("read .github/workflows")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml"))
        .collect();
    found.sort();
    assert!(
        found.len() > 3,
        "premise: the workflows are read ({found:?})"
    );
    found
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The lines of the block that `key:` opens at indent `at`, from `lines`:
/// those after it indented past it, up to the next line at its indent or less.
fn block<'a>(lines: &[&'a str], at: usize, key: &str) -> Option<Vec<&'a str>> {
    let start = lines
        .iter()
        .position(|l| indent(l) == at && l.trim() == format!("{key}:"))?;
    Some(
        lines[start + 1..]
            .iter()
            .take_while(|l| l.trim().is_empty() || indent(l) > at)
            .copied()
            .collect(),
    )
}

/// Whether a job of `src`'s runs `make test` on a macOS runner.
fn runs_make_test_on_macos(src: &str) -> bool {
    let lines: Vec<&str> = src.lines().collect();
    let Some(jobs) = block(&lines, 0, "jobs") else {
        return false;
    };
    let mut job: Vec<&str> = Vec::new();
    let mut found = false;
    for line in jobs.iter().chain(std::iter::once(&"end:")) {
        if !line.trim().is_empty() && indent(line) <= 2 {
            let macos = job.iter().any(|l| l.trim().starts_with("runs-on: macos-"));
            let tests = job
                .iter()
                .any(|l| l.trim().trim_start_matches("- ") == "run: make test");
            found |= macos && tests;
            job.clear();
        }
        job.push(line);
    }
    found
}

/// Whether `src` starts on every pull request: a `pull_request` trigger with
/// no path filter, so a check of it reports on each PR (a required check that
/// never reports holds its PR forever).
fn runs_on_every_pull_request(src: &str) -> bool {
    let lines: Vec<&str> = src.lines().collect();
    let Some(on) = block(&lines, 0, "on") else {
        return false;
    };
    let Some(pr) = on
        .iter()
        .position(|l| indent(l) == 2 && l.trim() == "pull_request:")
    else {
        return false;
    };
    let filter = |l: &&str| {
        let key = l.trim().split(':').next().unwrap_or_default();
        key == "paths" || key == "paths-ignore"
    };
    !on[pr + 1..]
        .iter()
        .take_while(|l| l.trim().is_empty() || indent(l) > 2)
        .any(filter)
}

/// The paths a pull request must change to run `src`'s tests: the lines of
/// its `MACOS_TEST_PATHS: |` block.
fn macos_test_paths(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let Some(at) = lines.iter().position(|l| l.trim() == "MACOS_TEST_PATHS: |") else {
        return Vec::new();
    };
    lines[at + 1..]
        .iter()
        .take_while(|l| !l.trim().is_empty() && indent(l) > indent(lines[at]))
        .map(|l| l.trim().to_string())
        .collect()
}

/// Whether `path` matches the glob `pattern`: `*` within a segment, `**`
/// across them.
fn glob(pattern: &str, path: &str) -> bool {
    match pattern.strip_prefix("**") {
        Some(rest) => (0..=path.len()).any(|i| path.is_char_boundary(i) && glob(rest, &path[i..])),
        None => match pattern.chars().next() {
            None => path.is_empty(),
            Some('*') => (0..=path.len())
                .take_while(|i| !path[..*i].contains('/'))
                .any(|i| path.is_char_boundary(i) && glob(&pattern[1..], &path[i..])),
            Some(c) => path.starts_with(c) && glob(&pattern[c.len_utf8()..], &path[c.len_utf8()..]),
        },
    }
}

/// What a change to the jar touches: its crate, spyc's half of it, the jar's
/// entry point, the dependencies, the tests' patience, and each of the jar's
/// test files (`tests/` and `src/app/harness_tests/` names with `jar` in
/// them, and the handover's), read from the tree so a new one is covered or
/// fails.
fn jar_changes() -> Vec<String> {
    let mut changes = vec![
        "crates/spyc-jar/src/jar/accept.rs".to_string(),
        "crates/spyc-jar/tests/wire_v1.rs".to_string(),
        "src/pane/jar/take.rs".to_string(),
        "src/bin/spyc-jar.rs".to_string(),
        "src/app/orphan_jars.rs".to_string(),
        "src/app/jar_info.rs".to_string(),
        "src/app/detach.rs".to_string(),
        "src/app/detach/upgrade.rs".to_string(),
        "src/patience.rs".to_string(),
        "Cargo.lock".to_string(),
    ];
    let mut harness = 0;
    for entry in std::fs::read_dir(repo().join("src/app/harness_tests"))
        .expect("read the harness tests")
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains("jar") || name.starts_with("handover") {
            harness += 1;
            changes.push(format!("src/app/harness_tests/{name}"));
        }
    }
    assert!(
        harness > 5,
        "premise: the jar's harness tests are found ({changes:?})"
    );
    let mut tests = 0;
    for entry in std::fs::read_dir(repo().join("tests"))
        .expect("read tests")
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.contains("jar") || name.starts_with("handover")) {
            continue;
        }
        tests += 1;
        changes.push(if entry.path().is_dir() {
            format!("tests/{name}/upgrade.rs")
        } else {
            format!("tests/{name}")
        });
    }
    assert!(
        tests > 5,
        "premise: the jar's test files are found ({changes:?})"
    );
    changes
}

/// A workflow runs `make test` on macOS, on every version tag, by hand, and
/// on a PR that changes any part of the jar or its tests; and it starts on
/// every PR, so its check reports on each.
#[test]
fn the_jar_tests_run_on_macos_in_ci() {
    let found: Vec<(PathBuf, String)> = workflows()
        .into_iter()
        .map(|p| {
            let src = std::fs::read_to_string(&p).expect("read workflow");
            (p, src)
        })
        .filter(|(_, src)| runs_make_test_on_macos(src))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "one workflow runs make test on a macOS runner: {:?}",
        found.iter().map(|(p, _)| p).collect::<Vec<_>>()
    );
    let (path, src) = &found[0];
    let faults = macos_test_faults(src);
    assert!(faults.is_empty(), "{}: {faults:#?}", path.display());
}

/// What is wrong with `src`, the workflow that runs `make test` on macOS:
/// each way it misses a version tag, a run by hand, a PR, or a change to the
/// jar. Empty when it has none.
fn macos_test_faults(src: &str) -> Vec<String> {
    let mut faults = Vec::new();
    if !src.lines().any(|l| l.trim() == "tags: [\"v*\"]") {
        faults.push("runs on no version tag".to_string());
    }
    if !src.lines().any(|l| l.trim() == "workflow_dispatch:") {
        faults.push("can't be run by hand".to_string());
    }
    if !runs_on_every_pull_request(src) {
        faults.push("doesn't start on every PR, so its required check can hold one".to_string());
    }
    let paths = macos_test_paths(src);
    if paths.is_empty() {
        faults.push("names no paths in `MACOS_TEST_PATHS: |`".to_string());
    }
    let missed: Vec<String> = jar_changes()
        .into_iter()
        .filter(|change| !paths.iter().any(|p| glob(p, change)))
        .collect();
    if !missed.is_empty() {
        faults.push(format!(
            "a PR changing these runs no macOS test: {missed:?} (paths {paths:?})"
        ));
    }
    faults
}

/// The workflow that runs `make test` on macOS, as read from the tree.
fn macos_workflow() -> String {
    std::fs::read_to_string(repo().join(".github/workflows/macos-test.yml"))
        .expect("read macos-test.yml")
}

/// `src` with the first `from` made `to`, which it must have.
fn edited(src: &str, from: &str, to: &str) -> String {
    assert!(src.contains(from), "premise: the workflow has {from:?}");
    src.replacen(from, to, 1)
}

/// A `**` not next to a `/` stays within a directory in git's `:(glob)`, the
/// matching the workflow's `changes` step does, so a list of `**.rs` runs no
/// test on a change to the jar's nested Rust files, and the guard says so.
#[test]
fn a_double_star_off_a_slash_covers_no_nested_rust_file() {
    let src = macos_workflow();
    assert!(
        macos_test_faults(&src).is_empty(),
        "premise: the shipped list passes"
    );
    let star_star = edited(&src, "        *.rs\n        **/*.rs\n", "        **.rs\n");
    let faults = macos_test_faults(&star_star);
    assert!(
        faults
            .iter()
            .any(|f| f.contains("crates/spyc-jar/src/jar/accept.rs")),
        "{faults:#?}"
    );
}

/// A filter under `pull_request:`, of event types or of branches, stops the
/// workflow starting on some PRs, so its required check never reports there.
#[test]
fn a_filter_under_pull_request_is_a_fault() {
    let src = macos_workflow();
    for filter in [
        "    types: [opened, reopened]\n",
        "    branches: [main]\n",
        "    branches-ignore: [\"release/**\"]\n",
    ] {
        let filtered = edited(
            &src,
            "  pull_request:\n",
            &format!("  pull_request:\n{filter}"),
        );
        assert!(!macos_test_faults(&filtered).is_empty(), "{filter}");
    }
}

/// The `changes` step reads each line of `MACOS_TEST_PATHS` whole, so a
/// trailing space is part of its pathspec and matches no file: each line of
/// the list, given one, is a fault.
#[test]
fn a_trailing_space_on_a_path_is_a_fault() {
    let src = macos_workflow();
    let paths = macos_test_paths(&src);
    assert!(paths.len() > 3, "premise: the list is read ({paths:?})");
    for path in &paths {
        let line = format!("        {path}\n");
        let spaced = edited(&src, &line, &format!("        {path} \n"));
        assert!(
            !macos_test_faults(&spaced).is_empty(),
            "{path:?} with a trailing space"
        );
    }
}

/// Each path pattern matches the files a `git diff --name-only` with its
/// `:(glob)` pathspec lists, as the workflow's `changes` step runs it, over a
/// scratch repo whose one commit adds jar-like paths.
#[test]
fn a_path_matches_as_the_steps_git_diff_matches_it() {
    let files = [
        "build.rs",
        "lib.rs.orig",
        "tools.rs/notes.txt",
        "Cargo.toml",
        "Cargo.lock",
        "src/lib.rs",
        "src/pane/jarless.rs",
        "src/pane/jar/take.rs",
        "crates/spyc-jar/Cargo.toml",
        "crates/spyc-jar/src/jar/accept.rs",
        "tests/jar_attach.rs",
        "tests/jar_process/upgrade.rs",
        ".github/workflows/macos-test.yml",
    ];
    let patterns = [
        "*.rs",
        "**.rs",
        "**/*.rs",
        "***.rs",
        "src/**.rs",
        "src/**/*.rs",
        "src/**/take.rs",
        "src**",
        "src***",
        "src**/lib.rs",
        "src**/*.rs",
        "src/pa**",
        "*/pa**",
        "src/*a**",
        "tests/jar**",
        "src",
        "src*",
        "src/pane",
        "src/pane/jar*",
        "s?c/lib.rs",
        "?.rs",
        "src/**",
        "src/***/take.rs",
        "**/jar/**",
        "**/jar",
        "crates/spyc-jar/**",
        "crates/**/Cargo.toml",
        "**/Cargo.toml",
        "Cargo.*",
        "tests/jar_*.rs",
        "tests/**/upgrade.rs",
        "**",
        ".github/workflows/macos-test.yml",
    ];
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path();
    let git = |args: &[&str]| crate::git::test_support::run_git(repo, args);
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    for file in files {
        let path = repo.join(file);
        std::fs::create_dir_all(path.parent().expect("a file has a parent")).expect("mkdir");
        std::fs::write(path, "").expect("write");
    }
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "change"]);
    assert_eq!(
        git(&["diff", "--name-only", "HEAD^1", "HEAD"])
            .lines()
            .count(),
        files.len(),
        "premise: the commit changes every file"
    );
    let differ: Vec<(&str, Vec<&str>, Vec<&str>)> = patterns
        .into_iter()
        .filter_map(|pattern| {
            let ours: Vec<&str> = files.into_iter().filter(|f| glob(pattern, f)).collect();
            let listed = git(&[
                "diff",
                "--name-only",
                "HEAD^1",
                "HEAD",
                "--",
                &format!(":(glob){pattern}"),
            ]);
            let gits: Vec<&str> = files
                .into_iter()
                .filter(|f| listed.lines().any(|l| l == *f))
                .collect();
            (ours != gits).then_some((pattern, ours, gits))
        })
        .collect();
    assert!(
        differ.is_empty(),
        "(pattern, the guard's, git's): {differ:#?}"
    );
}

/// The guard's reading of a workflow and of its paths.
#[test]
fn the_guard_reads_a_workflows_macos_tests_and_paths() {
    let src = "on:\n  pull_request:\n  workflow_dispatch:\n\njobs:\n  changes:\n    runs-on: ubuntu-latest\n    env:\n      MACOS_TEST_PATHS: |\n        crates/spyc-jar/**\n        tests/jar_*.rs\n    steps:\n      - run: git diff\n  lint:\n    runs-on: macos-latest\n    steps:\n      - run: make lint\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make test\n";
    assert!(
        !runs_make_test_on_macos(src),
        "make test on Linux, lint on macOS"
    );
    let macos = src.replace(
        "  test:\n    runs-on: ubuntu-latest",
        "  test:\n    runs-on: macos-latest",
    );
    assert!(runs_make_test_on_macos(&macos));
    assert_eq!(
        macos_test_paths(src),
        ["crates/spyc-jar/**", "tests/jar_*.rs"]
    );
    assert!(runs_on_every_pull_request(src));
    for filtered in [
        "  pull_request:\n    paths:\n      - \"**/*.rs\"\n",
        "  pull_request:\n    paths-ignore: [\"**/*.md\"]\n",
    ] {
        let src = src.replace("  pull_request:\n", filtered);
        assert!(!runs_on_every_pull_request(&src), "{filtered}");
    }
    assert!(!runs_on_every_pull_request(
        "on:\n  push:\n    tags: [\"v*\"]\n"
    ));
    assert!(glob(
        "crates/spyc-jar/**",
        "crates/spyc-jar/src/jar/accept.rs"
    ));
    assert!(glob("tests/jar_*.rs", "tests/jar_attach.rs"));
    assert!(!glob("tests/jar_*.rs", "tests/jar_process/upgrade.rs"));
    assert!(!glob("src/pane/jar/**", "src/pane/jarless.rs"));
}
