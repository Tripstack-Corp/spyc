//! The jar's tests run on macOS in CI (F3 of the pre-3.0 review). The jar's
//! macOS-only paths (the upgrade's holder, `getpeereid` and `LOCAL_PEERPID`,
//! `SO_NOSIGPIPE`, sockets under `$TMPDIR`) are tested nowhere else in CI, so
//! a workflow runs `make test` on a macOS runner on every version tag, by hand,
//! and on each PR that changes the jar's code or its tests (until 3.0.0, every
//! PR that changes Rust code or a Cargo file). Read as text: no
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

/// The paths a pull request's change to one of runs `src`.
fn pull_request_paths(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let on = block(&lines, 0, "on").unwrap_or_default();
    let pr = block(&on, 2, "pull_request").unwrap_or_default();
    block(&pr, 4, "paths")
        .unwrap_or_default()
        .iter()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(|p| p.trim().trim_matches('"').trim_matches('\'').to_string())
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
/// on a PR that changes any part of the jar or its tests.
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
    assert!(
        src.lines().any(|l| l.trim() == "tags: [\"v*\"]"),
        "{}: on every version tag",
        path.display()
    );
    assert!(
        src.lines().any(|l| l.trim() == "workflow_dispatch:"),
        "{}: by hand",
        path.display()
    );
    let paths = pull_request_paths(src);
    let missed: Vec<String> = jar_changes()
        .into_iter()
        .filter(|change| !paths.iter().any(|p| glob(p, change)))
        .collect();
    assert!(
        missed.is_empty(),
        "{}: a PR changing these runs no macOS test: {missed:?} (paths {paths:?})",
        path.display()
    );
}

/// The guard's reading of a workflow and of its paths.
#[test]
fn the_guard_reads_a_workflows_macos_tests_and_paths() {
    let src = "on:\n  pull_request:\n    paths:\n      - \"crates/spyc-jar/**\"\n      - tests/jar_*.rs\n  workflow_dispatch:\n\njobs:\n  lint:\n    runs-on: macos-latest\n    steps:\n      - run: make lint\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make test\n";
    assert!(
        !runs_make_test_on_macos(src),
        "make test on Linux, lint on macOS"
    );
    let macos = src.replace("ubuntu-latest", "macos-latest");
    assert!(runs_make_test_on_macos(&macos));
    assert_eq!(
        pull_request_paths(src),
        ["crates/spyc-jar/**", "tests/jar_*.rs"]
    );
    assert!(glob(
        "crates/spyc-jar/**",
        "crates/spyc-jar/src/jar/accept.rs"
    ));
    assert!(glob("tests/jar_*.rs", "tests/jar_attach.rs"));
    assert!(!glob("tests/jar_*.rs", "tests/jar_process/upgrade.rs"));
    assert!(!glob("src/pane/jar/**", "src/pane/jarless.rs"));
}
