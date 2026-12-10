//! Guard: every hang guard installs the hang sampler before it can fire
//! (#1944). On a macOS CI runner the sampler takes the test's stacks when a
//! hang guard fails (`spyc_jar::patience::install_hang_sampler`); a hang
//! guard that never installed it fails with no stacks, if no other test in
//! its process installed it first.
//!
//! A hang guard is a string literal holding "hang guard, not a verdict".
//! Each one, in every `.rs` file under `size_guard`'s roots, needs a call
//! to `install_hang_sampler(` in the code of its function before it: from
//! the nearest line above it that opens a `fn` down to its own line,
//! comments and strings left out (`guard_support::code_only`). Files are
//! read whole, test code and production alike: most hang guards are in test
//! modules, and `guard_support::production_half` would drop them.
//!
//! What it can't see, being a text scan: an install on a branch the wait
//! doesn't take, an install in a helper the function calls (it is refused,
//! and wants the call moved), a `fn` opened inside a macro or over two
//! lines, and a hang guard whose text is built from pieces.

use crate::guard_support::{code_only, string_literals};
use crate::size_guard::rust_sources;
use std::path::Path;

/// What a hang guard's message says.
const SAYS: &str = "hang guard, not a verdict";

/// The install, as code calls it.
const INSTALL: &str = "install_hang_sampler(";

/// Files that name a hang guard's words without being one: the sampler looks
/// for them, `deadline_guard` says them in its advice and checks
/// `patience`'s message, and this guard holds them in its fixtures.
const EXEMPT: &[&str] = &[
    "crates/spyc-jar/src/patience/sampler.rs",
    "src/deadline_guard.rs",
    "src/hang_sampler_guard.rs",
];

/// Whether a line of code opens a function: `fn` and then its name.
fn opens_fn(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    words
        .windows(2)
        .any(|pair| pair[0] == "fn" && pair[1].starts_with(|c: char| c.is_alphabetic() || c == '_'))
}

/// How many hang guards `src` holds, and the 1-based lines of those whose
/// function doesn't install the sampler before them.
fn unsampled(src: &str) -> (usize, Vec<usize>) {
    let code = code_only(src);
    let lines: Vec<&str> = code.split('\n').collect();
    let mut sites = 0;
    let mut missing = Vec::new();
    for (line, text) in string_literals(src) {
        if !text.contains(SAYS) {
            continue;
        }
        sites += 1;
        let at = line - 1;
        let installed = (0..=at)
            .rev()
            .find(|&i| opens_fn(lines[i]))
            .is_some_and(|start| lines[start..=at].iter().any(|l| l.contains(INSTALL)));
        if !installed {
            missing.push(line);
        }
    }
    (sites, missing)
}

#[test]
fn every_hang_guard_installs_the_sampler_before_it() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    assert!(
        sources.len() > 300,
        "read {} files: the guard would check nothing",
        sources.len()
    );
    for exempt in EXEMPT {
        assert!(
            sources.iter().any(|(p, _)| p == exempt),
            "{exempt} is exempt and gone: delete its entry"
        );
    }
    let mut sites = 0;
    let mut files = Vec::new();
    let mut missing = Vec::new();
    for (path, src) in sources
        .iter()
        .filter(|(p, _)| !EXEMPT.contains(&p.as_str()))
    {
        let (found, unsampled) = unsampled(src);
        if found > 0 {
            files.push(path.as_str());
        }
        sites += found;
        missing.extend(
            unsampled
                .into_iter()
                .map(|line| format!("    {path}:{line}")),
        );
    }
    assert!(
        files.contains(&"crates/spyc-jar/src/patience.rs") && sites >= 10,
        "found {sites} hang guard(s), in {files:?}, and not patience's own: \
         the guard would check nothing"
    );
    assert!(
        missing.is_empty(),
        "hang guards whose function doesn't install the sampler before them: \
         call spyc_jar::patience::install_hang_sampler() ahead of the wait\n{}",
        missing.join("\n")
    );
}

#[test]
fn a_hang_guard_with_no_install_before_it_is_found() {
    let src = "fn wait() {\n    rx.recv_timeout(G).expect(\"hang guard, not a verdict: x\");\n}\n";
    assert_eq!(unsampled(src), (1, vec![2]));
}

#[test]
fn an_install_earlier_in_its_function_is_enough() {
    let src = "pub(crate) fn wait() {\n\
               \x20   spyc_jar::patience::install_hang_sampler();\n\
               \x20   let got = rx.recv_timeout(G).unwrap_or_else(|e| {\n\
               \x20       panic!(\"a hang guard, not a verdict, ends this: {e}\")\n\
               \x20   });\n\
               }\n";
    assert_eq!(unsampled(src), (1, vec![]));
}

#[test]
fn an_install_after_it_or_in_another_function_is_not() {
    let src = "fn first() {\n\
               \x20   install_hang_sampler();\n\
               }\n\
               fn second() {\n\
               \x20   x.expect(\"hang guard, not a verdict\");\n\
               \x20   install_hang_sampler();\n\
               }\n";
    assert_eq!(unsampled(src), (1, vec![5]));
}

#[test]
fn a_comment_or_a_string_is_no_install_and_a_comment_no_hang_guard() {
    let src = "fn wait() {\n\
               \x20   // install_hang_sampler();\n\
               \x20   let s = \"install_hang_sampler()\";\n\
               \x20   x.expect(\"hang guard, not a verdict\");\n\
               }\n\
               // hang guard, not a verdict\n";
    assert_eq!(unsampled(src), (1, vec![4]));
}

#[test]
fn a_function_is_opened_by_fn_and_its_name() {
    assert!(opens_fn("fn a() {"));
    assert!(opens_fn("    pub(crate) unsafe fn _b<T>(x: T) {"));
    assert!(!opens_fn("    let f: fn(u8) = g;"));
    assert!(!opens_fn("    where F: FnOnce(),"));
}
