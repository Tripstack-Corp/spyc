//! Guard: every hang guard installs the hang sampler before it can fire
//! (#1944). On a macOS CI runner the sampler takes the test's stacks when a
//! hang guard fails (`spyc_jar::patience::install_hang_sampler`); a hang
//! guard that never installed it fails with no stacks, if no other test in
//! its process installed it first.
//!
//! A hang guard is a string literal that holds "hang guard" or "not a
//! verdict" once its line continuations (a `\` ending a line) are taken out.
//! In every `.rs` file under `size_guard`'s roots, each one:
//!
//! - holds "hang guard, not a verdict" whole, the words the sampler's hook
//!   looks for, so a message built from pieces by `format!` or `concat!` is
//!   refused;
//! - comes after a call `install_hang_sampler();` that is a statement of its
//!   own, in a block the hang guard is inside: no brace closes between the
//!   two that the call is within. Comments and strings are left out
//!   (`guard_support::code_only`). So a call in another function, a nested
//!   `fn`, a closure, an `if` (`if false` too) or a loop doesn't count, nor
//!   one in a function above a module-level `const` or a `macro_rules!` that
//!   holds the hang guard.
//!
//! Their number is pinned ([`SITES`]), so a hang guard that drops out of
//! the scan (a root lost, its words split so neither part is in one
//! literal) fails it as surely as one left unsampled. Add a hang guard and
//! raise it; remove one and lower it.
//!
//! Files are read whole, test code and production alike: most hang guards
//! are in test modules, and `guard_support::production_half` would drop them.
//!
//! What it can't see, being a text scan: a `return` or a `#[cfg]` that
//! skips a call standing where it should, and a new hang guard none of
//! whose literals holds either part of its words (an existing one rewritten
//! so lowers the count, and fails).

use crate::guard_support::{code_only, string_literals};
use crate::size_guard::rust_sources;
use std::path::Path;

/// What a hang guard's message says, whole.
const SAYS: &str = "hang guard, not a verdict";

/// Either part of [`SAYS`] marks a literal as a hang guard, so one whose
/// words are split over a `format!` or a `concat!` is still found.
const PARTS: [&str; 2] = ["hang guard", "not a verdict"];

/// The install, as a statement.
const INSTALL: &str = "install_hang_sampler();";

/// How many hang guards there are, outside [`EXEMPT`].
const SITES: usize = 24;

/// Files that name a hang guard's words without being one: the sampler looks
/// for them, `deadline_guard` says them in its advice and checks
/// `patience`'s message, and this guard holds them in its fixtures.
const EXEMPT: &[&str] = &[
    "crates/spyc-jar/src/patience/sampler.rs",
    "src/deadline_guard.rs",
    "src/hang_sampler_guard.rs",
];

/// What is wrong with a hang guard.
#[derive(Debug, PartialEq, Eq)]
enum Fault {
    /// Its words aren't whole in one literal: the hook may not see them.
    Split,
    /// No install runs before it.
    Unsampled,
}

/// `text`, a literal as source spells it, with each line continuation (a
/// `\` ending a line, the line break and the next line's leading
/// whitespace) taken out. Any other escape is kept as it is.
fn joined(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('\n' | '\r') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
            Some(_) => {
                out.push(c);
                out.extend(chars.next());
            }
            None => out.push(c),
        }
    }
    out
}

/// Whether a line of code is the install as a statement of its own, by its
/// path or not.
fn is_install(line: &str) -> bool {
    line.trim().strip_suffix(INSTALL).is_some_and(|path| {
        path.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ':')
    })
}

/// For each line of `code`, the depth of braces at its start and the lowest
/// the depth comes to on it.
fn depths(lines: &[&str]) -> Vec<(i64, i64)> {
    let mut depth = 0;
    let mut found = Vec::with_capacity(lines.len());
    for line in lines {
        let start = depth;
        let mut lowest = depth;
        for c in line.chars() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    lowest = lowest.min(depth);
                }
                _ => {}
            }
        }
        found.push((start, lowest));
    }
    found
}

/// Whether the install on line `call` runs before a hang guard on line
/// `site` (0-based): every block the call is in is still open where the
/// hang guard is, counting the braces that close at the start of its line.
fn reaches(lines: &[&str], depth: &[(i64, i64)], call: usize, site: usize) -> bool {
    let within = depth[call].0;
    let closing = lines[site]
        .chars()
        .take_while(|c| c.is_whitespace() || matches!(c, '}' | ')'))
        .filter(|&c| c == '}')
        .count();
    let open = depth[site].0 - i64::try_from(closing).unwrap_or(i64::MAX);
    (call..site).all(|k| depth[k].1 >= within) && open >= within
}

/// How many hang guards `src` holds, and the 1-based line and fault of
/// each that is wrong.
fn unsampled(src: &str) -> (usize, Vec<(usize, Fault)>) {
    let code = code_only(src);
    let lines: Vec<&str> = code.split('\n').collect();
    let depth = depths(&lines);
    let mut sites = 0;
    let mut wrong = Vec::new();
    for (line, text) in string_literals(src) {
        let text = joined(&text);
        if !PARTS.iter().any(|part| text.contains(part)) {
            continue;
        }
        sites += 1;
        let site = line - 1;
        if !text.contains(SAYS) {
            wrong.push((line, Fault::Split));
        } else if !(0..site)
            .any(|call| is_install(lines[call]) && reaches(&lines, &depth, call, site))
        {
            wrong.push((line, Fault::Unsampled));
        }
    }
    (sites, wrong)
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
    let mut wrong = Vec::new();
    for (path, src) in sources
        .iter()
        .filter(|(p, _)| !EXEMPT.contains(&p.as_str()))
    {
        let (found, faults) = unsampled(src);
        if found > 0 {
            files.push(path.as_str());
        }
        sites += found;
        wrong.extend(faults.into_iter().map(|(line, fault)| {
            let what = match fault {
                Fault::Split => "its words aren't whole in one string: write \"hang guard, not a verdict\" in one literal, which the sampler's hook looks for",
                Fault::Unsampled => "no install before it: call spyc_jar::patience::install_hang_sampler(); as a statement ahead of the wait, in a block the hang guard is inside",
            };
            format!("    {path}:{line}: {what}")
        }));
    }
    assert!(
        files.contains(&"crates/spyc-jar/src/patience.rs"),
        "patience's own hang guard wasn't found, in {files:?}: the guard would check little"
    );
    assert_eq!(
        sites, SITES,
        "found {sites} hang guard(s), pinned at {SITES}, in {files:?}: raise SITES for one \
         you added, lower it for one you removed; one that fell out of the scan (a root \
         lost, its words split) must come back"
    );
    assert!(
        wrong.is_empty(),
        "hang guards the sampler wouldn't sample:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_hang_guard_with_no_install_before_it_is_found() {
    let src = "fn wait() {\n    rx.recv_timeout(G).expect(\"hang guard, not a verdict: x\");\n}\n";
    assert_eq!(unsampled(src), (1, vec![(2, Fault::Unsampled)]));
}

#[test]
fn an_install_earlier_in_its_function_is_enough() {
    let src = "pub(crate) fn wait() {\n\
               \x20   spyc_jar::patience::install_hang_sampler();\n\
               \x20   let got = rx.recv_timeout(G).unwrap_or_else(|e| {\n\
               \x20       panic!(\"a hang guard, not a verdict, ends this: {e}\")\n\
               \x20   });\n\
               \x20   if got {\n\
               \x20   } else {\n\
               \x20       panic!(\"hang guard, not a verdict\")\n\
               \x20   }\n\
               }\n";
    assert_eq!(unsampled(src), (2, vec![]));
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
    assert_eq!(unsampled(src), (1, vec![(5, Fault::Unsampled)]));
}

#[test]
fn a_comment_or_a_string_is_no_install_and_a_comment_no_hang_guard() {
    let src = "fn wait() {\n\
               \x20   // install_hang_sampler();\n\
               \x20   let s = \"install_hang_sampler();\";\n\
               \x20   x.expect(\"hang guard, not a verdict\");\n\
               }\n\
               // hang guard, not a verdict\n";
    assert_eq!(unsampled(src), (1, vec![(4, Fault::Unsampled)]));
}

/// The refuter's re-wrap of `tests/session_jar.rs`: a line continuation
/// between "not" and "a verdict".
#[test]
fn a_hang_guard_wrapped_over_lines_is_found() {
    let src = "fn connect() {\n\
               \x20   x.expect(\"no welcome (a hang guard, not \\\n\
               \x20            a verdict, bounds it)\");\n\
               }\n";
    assert_eq!(unsampled(src), (1, vec![(2, Fault::Unsampled)]));
    let installed = src.replace("{\n", "{\n    install_hang_sampler();\n");
    assert_eq!(unsampled(&installed), (1, vec![]));
}

/// The refuter's `format!` of `exit_ack_tests.rs`, and a `concat!`: found,
/// and refused, since only the words whole in one literal show the hook
/// will see them.
#[test]
fn a_hang_guard_built_from_pieces_is_found_and_refused() {
    let src = "fn wait() {\n\
               \x20   install_hang_sampler();\n\
               \x20   x.expect(&format!(\"hang guard, not a {}: x\", \"verdict\"));\n\
               \x20   y.expect(concat!(\"hang guard, \", \"not a verdict\"));\n\
               }\n";
    assert_eq!(
        unsampled(src),
        (
            3,
            vec![(3, Fault::Split), (4, Fault::Split), (4, Fault::Split)]
        )
    );
}

/// The refuter's fixtures that passed: an install that doesn't run before
/// the hang guard, in each shape.
#[test]
fn an_install_in_a_block_the_hang_guard_is_outside_is_not_enough() {
    for (shape, src) in [
        (
            "a const below a function that installs",
            "fn f() {\n    install_hang_sampler();\n}\nconst M: &str = \"hang guard, not a verdict\";\n",
        ),
        (
            "a nested fn never called",
            "fn f() {\n    fn g() {\n        install_hang_sampler();\n    }\n    x.expect(\"hang guard, not a verdict\");\n}\n",
        ),
        (
            "a closure never called",
            "fn f() {\n    let arm = || {\n        install_hang_sampler();\n    };\n    x.expect(\"hang guard, not a verdict\");\n}\n",
        ),
        (
            "a closure on one line",
            "fn f() {\n    let arm = || install_hang_sampler();\n    x.expect(\"hang guard, not a verdict\");\n}\n",
        ),
        (
            "if false",
            "fn f() {\n    if false {\n        install_hang_sampler();\n    }\n    x.expect(\"hang guard, not a verdict\");\n}\n",
        ),
        (
            "a macro below a function that installs",
            "fn f() {\n    install_hang_sampler();\n}\nmacro_rules! m {\n    () => {\n        x.expect(\"hang guard, not a verdict\")\n    };\n}\n",
        ),
    ] {
        let (sites, wrong) = unsampled(src);
        assert_eq!(sites, 1, "{shape}");
        assert!(
            matches!(wrong.as_slice(), [(_, Fault::Unsampled)]),
            "{shape}: {wrong:?}"
        );
    }
}

#[test]
fn a_continuation_is_taken_out_and_an_escaped_backslash_kept() {
    assert_eq!(joined("not \\\n      a verdict"), "not a verdict");
    assert_eq!(joined("a\\\\b\\n"), "a\\\\b\\n");
    assert_eq!(joined("end\\"), "end\\");
}
