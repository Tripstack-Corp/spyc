//! Guard: no shell loop in a test outside `crate::test_programs`. A loop
//! (`while`, `until` or `for`, with its `do` and `done`) in a string a
//! test hands a shell is a program that may outlive its terminal: one that
//! ignores the hangup, or prints on to a dead terminal, which bash 3.2 (macOS's
//! `/bin/sh`) buffers without end. The module names each program and holds
//! it to ending with its terminal; this keeps new ones from being written
//! anywhere else.
//!
//! It reads every string literal of the test code under `src`, `crates`
//! and `tests`: all of a test module's (`size_guard::is_test_module`), and
//! of any other file the literals `guard_support::production_half` drops.
//! What it can't see, being a scan of literals: a loop built from pieces
//! (`format!("while {cond}; {body}")` is seen, `["while x", "; do y; done"]
//! .concat()` isn't), and a loop in a file a test runs that isn't Rust.

use crate::guard_support::{production_half, string_literals};
use crate::size_guard::{is_test_module, rust_sources};
use std::path::Path;

/// The module the programs live in, and this guard, which names the shapes.
const EXEMPT: &[&str] = &[
    "src/test_programs.rs",
    "src/test_programs/cleans_up.rs",
    "src/test_programs/jar_stand_ins.rs",
    "src/test_programs/leaves_jobs.rs",
    "src/test_programs/over_ssh.rs",
    "src/test_program_guard.rs",
];

/// `text` as a shell reads a Rust literal of it: its escapes resolved
/// (`\n`, `\t`, `\"`, `\\`), a line continuation dropped.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\n') => {
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Whether `script` holds a shell loop: a command starting `while`, `until`
/// or `for`, one starting `do` and one starting `done`, a command being
/// what a `;`, a newline, `&`, `|`, `(` or `)` starts, or a quote, so a
/// loop in an `sh -c '…'` on a command line is seen too.
fn is_shell_loop(script: &str) -> bool {
    let firsts: Vec<&str> = script
        .split([';', '\n', '&', '|', '(', ')', '\'', '"'])
        .filter_map(|command| command.split_whitespace().next())
        .collect();
    let has = |word: &str| firsts.contains(&word);
    (has("while") || has("until") || has("for")) && has("do") && has("done")
}

/// The shell loops among `src`'s literals: their lines and texts.
fn loops_in(src: &str) -> Vec<(usize, String)> {
    string_literals(src)
        .into_iter()
        .filter(|(_, text)| is_shell_loop(&unescaped(text)))
        .collect()
}

/// The shell loops in `path`'s test code.
fn loops_in_tests(path: &str, src: &str) -> Vec<(usize, String)> {
    let all = loops_in(src);
    if is_test_module(path) {
        return all;
    }
    let mut production: Vec<String> = loops_in(&production_half(src))
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    all.into_iter()
        .filter(|(_, text)| {
            production
                .iter()
                .position(|p| p == text)
                .map(|at| production.swap_remove(at))
                .is_none()
        })
        .collect()
}

/// Whether `before`, the text ahead of a word, leaves that word first in a
/// command: nothing, a separator, a quote, or a keyword that a command
/// follows.
fn starts_a_command(before: &str) -> bool {
    let before = before.trim_end();
    before.is_empty()
        || before.ends_with([';', '\n', '&', '|', '(', '\'', '"', '{'])
        || ["then", "do", "else"].iter().any(|k| {
            before.strip_suffix(k).is_some_and(|b| {
                b.is_empty() || b.ends_with(char::is_whitespace) || b.ends_with(';')
            })
        })
}

/// The `echo` and `printf` commands in `script` whose failed write doesn't
/// end it: each runs to the next `;`, newline or lone `&`, and an
/// `|| exit` there ends the program on a failed write. Other commands that
/// write (`cat`, `head`, `tr`, `yes`) end at a failed write themselves.
fn unchecked_writes(script: &str) -> Vec<String> {
    let mut found = Vec::new();
    for word in ["echo", "printf"] {
        for (at, _) in script.match_indices(word) {
            let after = &script[at + word.len()..];
            let a_word = after.is_empty() || after.starts_with([' ', ';', '\n', '\t']);
            if !a_word || !starts_a_command(&script[..at]) {
                continue;
            }
            let rest = &script[at..];
            let bytes = rest.as_bytes();
            let end = (0..bytes.len())
                .find(|&i| {
                    let lone_amp = bytes[i] == b'&'
                        && bytes.get(i + 1) != Some(&b'&')
                        && (i == 0 || bytes[i - 1] != b'&')
                        && bytes.get(i + 1) != Some(&b'>')
                        && (i == 0 || bytes[i - 1] != b'>');
                    bytes[i] == b';' || bytes[i] == b'\n' || lone_amp
                })
                .unwrap_or(rest.len());
            if !rest[..end].contains("|| exit") {
                found.push(rest[..end].to_string());
            }
        }
    }
    found
}

/// Whether `script` ignores the hangup a dead terminal sends.
fn ignores_the_hangup(script: &str) -> bool {
    ["trap '' HUP", "trap \"\" HUP"]
        .iter()
        .any(|t| script.contains(t))
}

/// Every program the module holds checks its writes: a failed `echo` or
/// `printf` ends it, so it never prints on to a dead terminal.
#[test]
fn every_test_program_checks_its_writes() {
    let programs = crate::test_programs::catalog(Path::new("/nowhere"));
    assert!(programs.len() > 10, "premise: the catalogue was read");
    let found: Vec<String> = programs
        .iter()
        .flat_map(|p| {
            unchecked_writes(&p.script)
                .into_iter()
                .map(move |w| format!("{}: {w}", p.name))
        })
        .collect();
    assert!(
        found.is_empty(),
        "a write whose failure doesn't end its program: follow it with `|| exit 1`:\n{}",
        found.join("\n")
    );
}

/// The module holds what may outlive its terminal and only that: a loop, a
/// wait, a flood or a program that ignores the hangup. A single command
/// (`cat`, `exec cat`, `sleep N`) stays in the test that runs it.
#[test]
fn every_test_program_loops_or_ignores_the_hangup() {
    let programs = crate::test_programs::catalog(Path::new("/nowhere"));
    assert!(programs.len() > 10, "premise: the catalogue was read");
    let single: Vec<&str> = programs
        .iter()
        .map(|p| (p.name, p.script.replace(crate::test_programs::CAP_JOB, "")))
        .filter(|(_, script)| !is_shell_loop(script) && !ignores_the_hangup(script))
        .map(|(name, _)| name)
        .collect();
    assert!(
        single.is_empty(),
        "single commands in src/test_programs.rs: run each from its test: {single:?}"
    );
}

#[test]
fn the_write_scan_tells_a_checked_write_from_one_that_isnt() {
    for checked in [
        "while read l; do echo got=$l || exit 1; done",
        "printf ready || exit 1; while :; do sleep 1; done",
        "(while :; do echo tick || exit 1; sleep 0.1; done) & exec cat",
        "[ $i -ne 0 ] || echo $i > f || exit 1; printf x || exit 1",
        "set -m; sh -c \"x\" & echo \"bg=$!\" || exit 1; exit 3",
        "cat; head -c 10 /dev/zero | tr '\\0' a",
    ] {
        assert!(unchecked_writes(checked).is_empty(), "{checked}");
    }
    for (unchecked, write) in [
        ("while read l; do echo got=$l; done", "echo got=$l"),
        (
            "printf ready-mark; while :; do sleep 1; done",
            "printf ready-mark",
        ),
        ("sh -c 'printf ready; exec cat'", "printf ready"),
        (
            "if [ -e go ]; then printf back && rm go; fi",
            "printf back && rm go",
        ),
        ("echo $i 2>&1 > f", "echo $i 2>&1 > f"),
    ] {
        assert_eq!(
            unchecked_writes(unchecked),
            vec![write.to_string()],
            "{unchecked}"
        );
    }
    assert!(ignores_the_hangup("trap '' HUP; sleep 1"));
    assert!(!ignores_the_hangup("trap 'exit 130' INT; sleep 1"));
}

#[test]
fn no_test_writes_a_shell_loop_outside_the_programs_module() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    let programs = sources
        .iter()
        .find(|(p, _)| p == "src/test_programs.rs")
        .map_or_default(|(_, src)| loops_in(src).len());
    assert!(
        sources.len() > 300 && programs > 10,
        "read {} files, and {programs} loops in src/test_programs.rs: the guard would check nothing",
        sources.len()
    );
    let found: Vec<String> = sources
        .iter()
        .filter(|(p, _)| !EXEMPT.contains(&p.as_str()))
        .flat_map(|(p, src)| {
            loops_in_tests(p, src)
                .into_iter()
                .map(move |(line, text)| format!("{p}:{line}: {text}"))
        })
        .collect();
    assert!(
        found.is_empty(),
        "a shell loop in a test: name the program in src/test_programs.rs, which holds \
         each to ending with its terminal, and run it from there:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_scan_tells_a_shell_loop_from_prose() {
    for script in [
        "while read l; do echo got=$l; done",
        "stty -echo; (i=0; while :; do echo n=$i; done) & exec cat",
        "#!/bin/sh\nfor a in \"$@\"; do\n case $a in -r) ;; esac\ndone\n",
        "until grep -q x f; do\n sleep 0.1\n done",
        "sh -c 'printf ready; while :; do sleep 1; done'",
        "{} -c 'trap \"exit 130\" INT; while :; do printf .; sleep 1 & wait $!; done'\r",
    ] {
        assert!(is_shell_loop(script), "{script}");
    }
    for text in [
        "a done the user hasn't seen",
        "while true do end",
        "what to do while it's done",
        "sleep 0.05; done",
        "spyc --report-status done 2>/dev/null || true",
        "it's done while you do",
    ] {
        assert!(!is_shell_loop(text), "{text}");
    }
    assert_eq!(unescaped(r#"a\nb\\c\"d"#), "a\nb\\c\"d");
    assert_eq!(unescaped("x\\\n     y"), "xy");
    let src = "fn f() { g(\"while a; do b; done\"); }\n// \"while a; do b; done\"\n";
    assert_eq!(loops_in(src).len(), 1, "a comment's loop isn't a literal");
    let production = "fn f() { g(\"while a; do b; done\"); }\n";
    assert!(
        loops_in_tests("src/x.rs", production).is_empty(),
        "production's own loop isn't a test's"
    );
    let tested = format!(
        "{production}#[cfg(test)]\nmod tests {{\n    const P: &str = \"while a; do b; done\";\n}}\n"
    );
    assert_eq!(loops_in_tests("src/x.rs", &tested).len(), 1);
    assert_eq!(loops_in_tests("tests/x.rs", production).len(), 1);
}
