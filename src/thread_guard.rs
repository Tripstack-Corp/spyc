//! Guard: a bare `std::thread::spawn` stays off the loop.
//!
//! It panics when no thread is to be had, as at the user's limit on processes,
//! and a panic on spyc's first thread ends spyc and every tab with no jar
//! (#2688). What the loop starts goes through `app::landing::spawn_worker`, or
//! through `std::thread::Builder` with the refusal said. [`BARE`] names each
//! bare start left, and why none of them is the running loop's: a file has as
//! many as its entry says, and an entry with none is deleted.

use std::collections::BTreeMap;
use std::path::Path;

use crate::guard_support::{code_only, production_half, test_module_files, test_spans};
use crate::size_guard::{is_test_module, rust_sources};

/// The bare starts in production code: the file, how many, and what they are
/// started by.
const BARE: &[(&str, usize, &str)] = &[
    (
        "src/agent/tail/native.rs",
        2,
        "the HUD collector's thread, or spyc's start for `:stderr`",
    ),
    (
        "src/agent/tail/watch.rs",
        2,
        "the HUD collector's thread, or spyc's start for `:stderr`",
    ),
    ("src/app/bootstrap.rs", 1, "spyc's start, before the loop"),
    ("src/app/run.rs", 2, "spyc's start, before the loop"),
    ("src/app/watch.rs", 2, "spyc's start, before the loop"),
    (
        "src/clipboard.rs",
        3,
        "the clipboard worker: a panic there lands as the copy's failure",
    ),
    ("src/fs/finder.rs", 1, "an MCP call's thread"),
    ("src/fs/grep.rs", 1, "an MCP call's thread, or Lua's"),
    ("src/mcp/follow.rs", 2, "the proxy, a process of its own"),
    ("src/mcp/protocol.rs", 1, "an MCP connection's thread"),
    ("src/mcp/proxy.rs", 1, "the proxy, a process of its own"),
    (
        "src/mcp/server.rs",
        2,
        "spyc's start, then the server's own thread",
    ),
    (
        "src/mcp/statusline.rs",
        1,
        "the status line's command, a process of its own",
    ),
];

/// The bare starts in `src`'s production code.
fn bare(src: &str) -> usize {
    // `production_half` keeps the body of a `#[cfg(test)] fn`.
    let tests = test_spans(src);
    let lines = src.split('\n').enumerate();
    let kept: Vec<&str> = lines
        .filter(|(i, _)| !tests.iter().any(|test| test.contains(i)))
        .map(|(_, line)| line)
        .collect();
    code_only(&production_half(&kept.join("\n")))
        .matches("thread::spawn(")
        .count()
}

#[test]
fn a_bare_thread_spawn_stays_off_the_loop() {
    let sources = rust_sources(Path::new(env!("CARGO_MANIFEST_DIR")));
    let tests = test_module_files(&sources, is_test_module);
    let read: Vec<_> = (sources.iter())
        .filter(|(p, _)| p.starts_with("src/") && !is_test_module(p) && !tests.contains(p))
        .collect();
    assert!(
        read.len() > 300,
        "read {} files: nothing is checked",
        read.len()
    );
    let found: BTreeMap<&str, usize> = (read.iter())
        .map(|(path, src)| (path.as_str(), bare(src)))
        .filter(|(_, n)| *n > 0)
        .collect();
    let mut wrong = Vec::new();
    for (path, n) in &found {
        let known = BARE.iter().find(|(p, ..)| p == path).map_or(0, |b| b.1);
        if *n != known {
            wrong.push(format!(
                "{path}: {n} bare `thread::spawn`, {known} known: start it with `spawn_worker`, \
                 or `std::thread::Builder` and say its refusal"
            ));
        }
    }
    for (path, ..) in BARE {
        if !found.contains_key(path) {
            wrong.push(format!("{path}: it has none: delete its entry"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_bare_start_is_told_from_a_comment_and_a_test() {
    assert_eq!(bare("fn f() {\n    std::thread::spawn(|| ());\n}\n"), 1);
    assert_eq!(bare("// thread::spawn(\nfn f() {}\n"), 0);
    for test in [
        "#[cfg(test)]\nmod tests {\n    fn g() { thread::spawn(|| ()); }\n}\n",
        "#[cfg(test)]\nfn g() {\n    thread::spawn(|| ());\n}\n",
    ] {
        assert_eq!(bare(test), 0, "{test}");
    }
}
