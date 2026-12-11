//! Guard: a test that clears a command's environment gives it the lifeline
//! (`test_jars::LIFELINE`) after. A jar, or a spyc that starts one, is tied
//! to the test that started it by that variable, and `env_clear` drops it
//! with the rest: a lifeline set before the clear ties nothing, on a
//! `std::process::Command` and on portable-pty's `CommandBuilder` alike.
//! So in test code each `env_clear()` is followed by `LIFELINE` before
//! the command starts (`.spawn(`, `spawn_command(`, `.output(`,
//! `.status(`, and `crate::fork_lock`'s `.fork_spawn(`, `.fork_status(` and
//! `.fork_output(`) or, when nothing starts it in that file, before the file
//! ends. It reads code, not comments or strings, of every test module.

use crate::guard_support::code_only;
use crate::size_guard::{is_test_module, rust_sources};
use std::path::Path;

/// What starts a command.
const STARTS: &[&str] = &[
    ".spawn(",
    "spawn_command(",
    ".output(",
    ".status(",
    ".fork_spawn(",
    ".fork_status(",
    ".fork_output(",
];

/// The lines of `src` where an environment is cleared and no lifeline is
/// set again before the command starts.
fn untied_clears(src: &str) -> Vec<usize> {
    let code = code_only(src);
    let mut found = Vec::new();
    for (at, _) in code.match_indices("env_clear()") {
        let rest = &code[at..];
        let until = STARTS
            .iter()
            .filter_map(|start| rest.find(start))
            .min()
            .unwrap_or(rest.len());
        if !rest[..until].contains("LIFELINE") {
            found.push(code[..at].matches('\n').count() + 1);
        }
    }
    found
}

#[test]
fn every_cleared_environment_in_a_test_gets_the_lifeline_back() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<(String, String)> = rust_sources(repo)
        .into_iter()
        .filter(|(p, _)| is_test_module(p))
        .collect();
    let clears: usize = sources
        .iter()
        .map(|(_, src)| code_only(src).matches("env_clear()").count())
        .sum();
    assert!(
        sources.len() > 100 && clears > 10,
        "read {} test files and {clears} clears: the guard would check nothing",
        sources.len()
    );
    let found: Vec<String> = sources
        .iter()
        .flat_map(|(p, src)| {
            untied_clears(src)
                .into_iter()
                .map(move |line| format!("{p}:{line}"))
        })
        .collect();
    assert!(
        found.is_empty(),
        "an environment cleared and the lifeline not set again before the command starts: \
         set `test_jars::LIFELINE` to `test_jars::lifeline()` after the `env_clear()`, or a \
         jar the command starts outlives a killed test:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scan_tells_a_lifeline_set_after_the_clear_from_one_before() {
    let after = "let c = Command::new(x)\n    .env_clear()\n    .env(LIFELINE, lifeline())\n    .spawn();\n";
    assert!(untied_clears(after).is_empty(), "{after}");
    let before =
        "cmd.env(LIFELINE, lifeline());\ncmd.env_clear();\npair.slave.spawn_command(cmd);\n";
    assert_eq!(untied_clears(before), vec![2], "{before}");
    let late = "c.env_clear();\nc.output();\nc.env(LIFELINE, l);\n";
    assert_eq!(untied_clears(late), vec![1], "set after the start: {late}");
    let unstarted = "fn cmd() -> Command {\n    let mut c = Command::new(x);\n    c.env_clear();\n    c.env(LIFELINE, l);\n    c\n}\n";
    assert!(untied_clears(unstarted).is_empty(), "{unstarted}");
    let commented = "c.env_clear(); // LIFELINE\nc.spawn();\n";
    assert_eq!(untied_clears(commented), vec![1], "a comment sets nothing");
}
