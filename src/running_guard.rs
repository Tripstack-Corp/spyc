//! Guard: one place decides whether a process runs (#1968),
//! `crate::running`. `kill(pid, 0)` finds a zombie, which has ended, so a
//! `test_kill_process(` anywhere else, in spyc, its tests or the jar crate,
//! is a second judge that counts one as running. It reads code, not comments
//! or strings.

use crate::guard_support::code_only;
use crate::size_guard::rust_sources;
use std::path::Path;

/// The one file that asks.
const ONE_PLACE: &str = "src/running.rs";

/// The lines of `src` that ask the kernel for a process.
fn asks(src: &str) -> Vec<usize> {
    code_only(src)
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("test_kill_process("))
        .map(|(n, _)| n + 1)
        .collect()
}

#[test]
fn one_place_says_whether_a_process_runs() {
    let sources = rust_sources(Path::new(env!("CARGO_MANIFEST_DIR")));
    let elsewhere: Vec<String> = sources
        .iter()
        .filter(|(path, _)| path != ONE_PLACE)
        .flat_map(|(path, src)| asks(src).into_iter().map(move |n| format!("{path}:{n}")))
        .collect();
    assert!(
        elsewhere.is_empty(),
        "these ask `kill(pid, 0)` themselves, which counts a zombie as running: \
         ask `crate::running::runs` or `signalable`:\n{}",
        elsewhere.join("\n")
    );
    // A walk that finds nothing passes everything.
    for root in ["src/", "tests/", "crates/spyc-jar/src/"] {
        assert!(
            sources.iter().any(|(path, _)| path.starts_with(root)),
            "the walk read nothing under {root}"
        );
    }
    let one = sources.iter().find(|(path, _)| path == ONE_PLACE);
    assert!(
        one.is_some_and(|(_, src)| !asks(src).is_empty()),
        "{ONE_PLACE} doesn't ask, so the guard looks for the wrong call"
    );
}
