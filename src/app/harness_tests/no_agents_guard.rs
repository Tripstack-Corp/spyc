//! Guard: a test never starts a real agent, and one that tries fails, named.
//!
//! What a test does by mistake would end the run it is in, so each case here
//! runs in a test binary of its own, with `tests/no-agents/users` on `PATH`:
//! it holds what stands for the `claude` a user has.

use super::*;
use crate::fork_lock::Fork;

/// Set in the copy of the test binary that runs a case.
const CASE: &str = "SPYC_TEST_NO_AGENTS_CASE";

/// The file `tests/no-agents/users/claude` adds a line to when it is run.
const REACHED: &str = "SPYC_TEST_REACHED";

/// What a case's run came to.
struct Ran {
    passed: bool,
    said: String,
    /// What the user's `claude` was started with, if it was.
    reached: Option<String>,
}

/// Run this module's test `case` alone, as on a machine whose user has a
/// `claude`.
fn run(case: &str) -> Ran {
    let dir = tempfile::tempdir().expect("a directory");
    let reached = dir.path().join("reached");
    let users = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-agents/users");
    let mut path = vec![users];
    path.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(std::path::PathBuf::from));
    let mut command = std::process::Command::new(std::env::current_exe().expect("this binary"));
    command
        .args(["--exact", "--ignored", "--nocapture"])
        .arg(format!("{}::{case}", module_path!().split_once("::").expect("a path").1))
        .env("PATH", std::env::join_paths(path).expect("a PATH"))
        .env(CASE, "1")
        .env(REACHED, &reached);
    let out = crate::test_jars::in_this_slot(&mut command)
        .fork_output()
        .expect("run the case");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("running 1 test"), "premise: the case ran: {said}");
    Ran {
        passed: out.status.success(),
        said,
        reached: std::fs::read_to_string(reached).ok(),
    }
}

/// An app whose tab runs `command` in a stand-in jar, waited for until the
/// program has ended.
fn a_tab_runs(command: &str) {
    if std::env::var_os(CASE).is_none() {
        return;
    }
    let jars = super::jar_start::short_dir();
    let dir = std::fs::canonicalize(jars.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let mut app = App::test_app_in_jars(dir.clone(), &jars);
        assert!(app.open_landed_tab_in(command, &dir), "{:?}", app.flash_text());
        crate::patience::until(
            "the tab's program to end",
            std::time::Duration::from_millis(20),
            || {
                app.drain_pane_output();
                let tabs = app.runtime.project().pane_tabs.as_ref();
                tabs.is_some_and(|tabs| tabs.active().exit_status().is_some())
            },
        );
    });
}

#[test]
#[ignore = "a case of a_tab_that_runs_claude_fails_its_test_by_name"]
fn case_claude() {
    a_tab_runs("claude --resume");
}

/// A harness tab that runs `claude` with no stand-in of its own.
#[test]
fn a_tab_that_runs_claude_fails_its_test_by_name() {
    let ran = run("case_claude");
    assert_eq!(ran.reached, None, "the user's claude ran: {}", ran.said);
    assert!(!ran.passed, "the test passed: {}", ran.said);
    assert!(
        ran.said.contains("no_agents_guard::case_claude started claude --resume"),
        "the test and the agent aren't named: {}",
        ran.said
    );
    assert!(
        !ran.said.contains("hang guard"),
        "it failed by a time limit: {}",
        ran.said
    );
}
