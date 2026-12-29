//! Guard: a test never starts a real agent, and one that tries fails, named.
//!
//! What a test does by mistake would end the run it is in, so each case here
//! runs in a test binary of its own, started as cargo starts one
//! (`scripts/test-runner.sh`), with `tests/no-agents/users` on `PATH`: it holds
//! what stands for the `claude` a user has.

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

/// Run this module's test `case` alone, as cargo does on a machine whose user
/// has a `claude`.
fn run(case: &str) -> Ran {
    let runner = repo().join("scripts/test-runner.sh");
    let mut command = std::process::Command::new("/usr/bin/env");
    command.arg(format!("PATH={}", users_path())).arg(runner);
    run_by(command, case)
}

/// Run `case` by `command`, which takes the test binary and its arguments and
/// gives it its `PATH`: one set here would be mended as it is started.
fn run_by(mut command: std::process::Command, case: &str) -> Ran {
    let dir = tempfile::tempdir().expect("a directory");
    let reached = dir.path().join("reached");
    command
        .arg(std::env::current_exe().expect("this binary"))
        .args(["--exact", "--ignored", "--nocapture"])
        .arg(format!(
            "{}::{case}",
            module_path!().split_once("::").expect("a path").1
        ))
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
    assert!(
        said.contains("running 1 test"),
        "premise: the case ran: {said}"
    );
    Ran {
        passed: out.status.success(),
        said,
        reached: std::fs::read_to_string(reached).ok(),
    }
}

/// Waits as it is dropped, as a harness that ends its jars does.
struct WaitsAtTheEnd;

impl Drop for WaitsAtTheEnd {
    fn drop(&mut self) {
        crate::patience::until("nothing", std::time::Duration::from_millis(1), || true);
    }
}

/// An app whose tab runs `command` in a stand-in jar, waited for until the
/// program has ended.
fn a_tab_runs(command: &str, first: impl FnOnce(&mut App)) {
    if std::env::var_os(CASE).is_none() {
        return;
    }
    let _waits = WaitsAtTheEnd;
    let jars = super::jar_start::short_dir();
    let dir = std::fs::canonicalize(jars.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let mut app = App::test_app_in_jars(dir.clone(), &jars);
        first(&mut app);
        assert!(
            app.open_landed_tab_in(command, &dir),
            "{:?}",
            app.flash_text()
        );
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

fn repo() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The user's folder on [`run`]'s `PATH`, and a `PATH` that starts with it.
fn users() -> std::path::PathBuf {
    repo().join("tests/no-agents/users")
}

fn users_path() -> String {
    format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", users().display())
}

/// `case`, a test that starts `claude --resume`, fails, `saying` so, and the
/// user's `claude` never runs.
fn fails(case: &str, saying: &str) -> Ran {
    let ran = run(case);
    assert_eq!(ran.reached, None, "the user's claude ran: {}", ran.said);
    assert!(!ran.passed, "the test passed: {}", ran.said);
    assert!(
        ran.said.contains(saying),
        "it doesn't say {saying:?}: {}",
        ran.said
    );
    ran
}

/// [`fails`] by the panic of the test's own wait, at once: a wait that ran out
/// has other words, and the runner's have a tab between the two names. A second
/// panic, from a wait as the test unwinds, would abort the whole test binary.
fn fails_by_name(case: &str) {
    let ran = fails(
        case,
        &format!("no_agents_guard::{case} started claude --resume"),
    );
    assert!(ran.said.contains("test result: FAILED"), "{}", ran.said);
}

#[test]
#[ignore = "a case of a_tab_that_runs_claude_fails_its_test_by_name"]
fn case_claude() {
    a_tab_runs("claude --resume", |_| ());
}

/// A harness tab that runs `claude` with no stand-in of its own.
#[test]
fn a_tab_that_runs_claude_fails_its_test_by_name() {
    fails_by_name("case_claude");
}

#[test]
#[ignore = "a case of a_project_with_the_users_path_finds_no_agent"]
fn case_projects_path() {
    a_tab_runs("claude --resume", |app| {
        app.dispatch_command(&format!("setenv PATH={}", users_path()));
    });
}

/// The same in a project that sets the user's own `PATH`.
#[test]
fn a_project_with_the_users_path_finds_no_agent() {
    fails_by_name("case_projects_path");
}

#[test]
#[ignore = "a case of a_login_shell_finds_no_agent"]
fn case_login_shell() {
    a_tab_runs("zsh -l -i -c 'claude --resume; true'", |_| ());
}

/// The same behind a login shell, whose system start-up files put folders of
/// their own first on `PATH` (macOS's `path_helper`).
#[test]
fn a_login_shell_finds_no_agent() {
    if !crate::fork_lock::tool("zsh").is_absolute() {
        eprintln!("not run: no zsh here");
        return;
    }
    fails_by_name("case_login_shell");
}

#[test]
#[ignore = "a case of an_agent_no_wait_sees_fails_the_run"]
fn case_no_wait() {
    if std::env::var_os(CASE).is_none() {
        return;
    }
    let mut command = std::process::Command::new("/bin/sh");
    command
        .env_clear()
        .env(crate::test_jars::LIFELINE, "")
        .env("PATH", users_path())
        .args(["-c", "claude --resume"]);
    assert!(!command.fork_status().expect("run sh").success());
}

/// A program a test starts itself, its environment cleared and the user's
/// `PATH` given, in a test that ends without another wait.
#[test]
fn an_agent_no_wait_sees_fails_the_run() {
    fails(
        "case_no_wait",
        "no_agents_guard::case_no_wait\tclaude --resume",
    );
}

/// A test binary run by hand, without the runner, starts nothing: its first
/// start says how to run it.
#[test]
fn a_test_binary_without_the_runner_starts_nothing() {
    let mut command = std::process::Command::new("/usr/bin/env");
    command
        .args(["-u", "SPYC_TEST_NO_AGENTS"])
        .arg(format!("PATH={}", users_path()));
    let ran = run_by(command, "case_no_wait");
    assert_eq!(ran.reached, None, "the user's claude ran: {}", ran.said);
    assert!(!ran.passed, "the test passed: {}", ran.said);
    assert!(ran.said.contains("scripts/test-runner.sh"), "{}", ran.said);
}

/// `cargo run` starts the program itself, with the `PATH` it was given; only a
/// test binary, whose name ends in cargo's hash, gets another.
#[test]
fn the_runner_leaves_cargo_run_alone() {
    let dir = tempfile::tempdir().expect("a directory");
    let seen = |name: &str| {
        let program = dir.path().join(name);
        crate::fork_lock::write_program(&program, "#!/bin/sh\necho \"$PATH\"\nexit 3\n")
            .expect("a program");
        let out = std::process::Command::new("/usr/bin/env")
            .arg(format!("PATH={}", users_path()))
            .arg(repo().join("scripts/test-runner.sh"))
            .arg(program)
            .fork_output()
            .expect("run it");
        assert_eq!(out.status.code(), Some(3), "{name}: its own exit status");
        String::from_utf8(out.stdout).expect("a PATH")
    };
    assert_eq!(seen("spyc"), format!("{}\n", users_path()));
    let ours = crate::fork_lock::no_agents::folder();
    assert_eq!(
        seen("spyc-0123456789abcdef"),
        format!("{}:{}\n", ours.display(), users_path())
    );
}

/// A stand-in a test made is found before the refusing one, and that one before
/// a folder of the user's; a `PATH` of a test's folders alone gets none.
#[test]
fn a_tests_own_stand_in_comes_first() {
    use crate::fork_lock::no_agents::{folder, guarded};
    let own = tempfile::tempdir().expect("a directory");
    let (own, ours) = (own.path().display().to_string(), folder());
    let ours = ours.display();
    let with = |path: &str| guarded(path.as_ref()).into_string().expect("a PATH");
    let users = users_path();
    assert_eq!(
        with(&format!("{own}:{users}")),
        format!("{own}:{ours}:{users}")
    );
    assert_eq!(
        with(&format!("{own}:{ours}:{users}")),
        format!("{own}:{ours}:{users}")
    );
    assert_eq!(with(&own), own);
}

/// Each agent spyc hosts has a refusing one.
#[test]
fn every_agent_spyc_hosts_is_refused() {
    let agents: Vec<_> = crate::agent::REGISTRY
        .iter()
        .map(|agent| agent.binary())
        .collect();
    assert!(agents.len() >= 4, "premise: the agents: {agents:?}");
    for agent in agents {
        let refusing = crate::fork_lock::tool(agent);
        assert_eq!(
            refusing,
            crate::fork_lock::no_agents::folder().join(agent),
            "a test finds another {agent}: add it to tests/no-agents/bin"
        );
        assert!(refusing.is_file(), "{agent}");
    }
}

/// A test crate without `fork_lock` has no refusing agents, so it may start
/// nothing, itself or through spyc.
#[test]
fn a_test_crate_without_the_lock_starts_nothing() {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut with = 0;
    for entry in std::fs::read_dir(tests).expect("tests/").flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a test crate");
        if text.contains("fork_lock.rs") {
            with += 1;
            continue;
        }
        for start in ["Command", "CARGO_BIN_EXE", "portable_pty", "spawn("] {
            assert!(
                !text.contains(start),
                "{} has `{start}` and doesn't include src/fork_lock.rs",
                path.display()
            );
        }
    }
    assert!(with > 10, "premise: the test crates are read: {with}");
}
