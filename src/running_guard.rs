//! Guard: one place decides whether a process runs (#1968),
//! `crate::running`. `kill(pid, 0)` finds a zombie, which has ended, so a
//! `test_kill_process(` anywhere else, in spyc, its tests or the jar crate,
//! is a second judge that counts one as running. It reads code, not comments
//! or strings.
//!
//! A spyc has ended once its first thread has, and a program hasn't while
//! another thread of it runs, so a judge of a pid must know which it has: the
//! second guard lists every file that asks, and whose pid it asks of.

use crate::guard_support::{code_only, production_half};
use crate::size_guard::{is_test_module, rust_sources};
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

/// Whose pid a file judges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// A spyc's: judged by its first thread (`saved_spyc`, `start_of_spyc`).
    Spyc,
    /// A jar's or a program's, or a start read to be saved.
    Other,
}

/// Every production file outside `proc_group` that judges a saved or named
/// pid. One given a spyc's asks `saved_spyc` or `start_of_spyc`
/// (SPYC-TRAP `spyc-ends-with-its-first-thread`).
const JUDGES: &[(&str, Whose)] = &[
    // The session's spyc; `identity` names a process by its start.
    ("src/pane/jar/attach.rs", Whose::Spyc),
    // A tab's jar.
    ("src/pane/jar/confirmed.rs", Whose::Other),
    // A tab's jar.
    ("src/pane/jar/mod.rs", Whose::Other),
    // A session's jar, by its lock's holder, or as this spyc started it.
    ("src/pane/jar/session.rs", Whose::Other),
    // The spyc a session's jar runs.
    ("src/pane/jar/session/named.rs", Whose::Spyc),
    // The session's spyc, which `spyc shutdown` asked to end.
    ("src/pane/jar/shutdown.rs", Whose::Spyc),
    // A jar's owner.
    ("src/pane/jar/take.rs", Whose::Spyc),
    // The spyc that saved a session.
    ("src/state/sessions/manifest.rs", Whose::Spyc),
];

const OF_A_SPYC: [&str; 2] = ["saved_spyc", "start_of_spyc"];
const OF_ANY: [&str; 4] = [
    "saved_exactly",
    "saved_without_start",
    "start_of",
    "read_of",
];

/// Whether `code` names one of `judges` as `proc_group`'s.
fn asks_one_of(code: &str, judges: &[&str]) -> bool {
    judges.iter().any(|judge| {
        code.match_indices(&format!("proc_group::{judge}"))
            .any(|(at, named)| {
                let after = code[at + named.len()..].chars().next();
                !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
    })
}

#[test]
fn every_judge_of_a_saved_pid_says_whose_it_is() {
    let sources = rust_sources(Path::new(env!("CARGO_MANIFEST_DIR")));
    let mut asking = Vec::new();
    for (path, src) in &sources {
        if !path.starts_with("src/") || path.starts_with("src/proc_group") || is_test_module(path) {
            continue;
        }
        let code = code_only(&production_half(src));
        let of_a_spyc = asks_one_of(&code, &OF_A_SPYC);
        if of_a_spyc || asks_one_of(&code, &OF_ANY) {
            asking.push((path.as_str(), of_a_spyc));
        }
    }
    asking.sort_unstable();
    let listed: Vec<(&str, bool)> = (JUDGES.iter())
        .map(|(path, whose)| (*path, *whose == Whose::Spyc))
        .collect();
    assert_eq!(
        asking, listed,
        "the files that judge a saved pid, and whether each asks as of a spyc's \
         (`proc_group::saved_spyc`, `start_of_spyc`), aren't the ones listed: say in \
         `JUDGES` whose pid it is"
    );
}
