#![cfg(unix)]
//! A state directory spyc can't trust stops spyc before it does anything
//! else: it says where, and runs nothing. A link put in place of the state
//! directory is one a single user can make; another user's is the
//! refuter's (SECURITY.md, "The state directory").
// Helpers outside `#[test]` fns, where `clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

#[path = "../src/fork_lock.rs"]
mod fork_lock;
#[path = "../src/test_jars.rs"]
mod test_jars;
use fork_lock::Fork;

#[test]
fn a_state_directory_that_is_a_link_stops_spyc() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let elsewhere = root.join("elsewhere");
    let state = root.join("state");
    for dir in [&elsewhere, &state, &root.join("home"), &root.join("run")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::os::unix::fs::symlink(&elsewhere, state.join("spyc")).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .current_dir(root)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .env("HOME", root.join("home"))
        .env("XDG_STATE_HOME", &state)
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("TMPDIR", root)
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .stdin(std::process::Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "spyc ran on: {said}");
    assert!(said.contains("isn't yours"), "it doesn't say why: {said}");
    assert!(
        said.contains(&state.join("spyc").display().to_string()),
        "it doesn't say where: {said}"
    );
    assert_eq!(
        std::fs::read_dir(&elsewhere).unwrap().count(),
        0,
        "spyc wrote through the link"
    );
}
