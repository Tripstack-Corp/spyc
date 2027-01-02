//! Messages keep the simple rules of CONTRIBUTING.md → "Messages": a real plural, never
//! "file(s)"; a question ends in `[y/N]` or `[Y/n]`; no dash between two parts; `can't`,
//! never `cannot`; a chord as `^a c`; Canadian spelling.
//!
//! It reads the string literals of spyc's own code with a space in them, tests and what
//! only agents read (`src/mcp/`) aside, and passes those of a debug line or a panic. The
//! reports in [`REPORTS`] are for a bug's finder and set out as a dump is.

use crate::guard_support::{production_half, repo_files, string_literals, test_module_files};

/// Files whose text is a report or is read only by agents.
const REPORTS: &[&str] = &[
    "src/app/activity_diagnostics.rs",
    "src/app/commands/why_git.rs",
    "src/app/mcp_routing.rs",
];

/// A literal among the arguments of one of these, begun on its line or the two before,
/// is no message.
const NOT_SAID: &[&str] = &[
    "debug!(",
    "mcp_log(",
    "expect(",
    "panic!(",
    "assert!(",
    "unreachable!(",
    "reason =",
];

/// Text that breaks a rule's letter and not the rule, and why.
const EXCEPT: &[(&str, &str)] = &[
    ("http(s)", "the two schemes, not a plural"),
    ("[colors]", "a setting's name"),
    ("a — has no folder", "names the mark a row shows"),
    (" — scope registry @ ", "the scope dump's first line"),
    ("{named} — {}", "a row of the scope dump"),
    (" — agents @ ", "the agent list's first line"),
];

/// Whether code that reads `before` up to a literal is still inside one of [`NOT_SAID`].
fn not_said(before: &str) -> bool {
    NOT_SAID.iter().any(|call| {
        before.match_indices(call).any(|(at, _)| {
            let mut open = 1;
            before[at + call.len()..].chars().all(|c| {
                open += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                open > 0
            })
        })
    })
}

/// Which rule `text` breaks.
fn broken(text: &str) -> Option<&'static str> {
    let mut text = text.to_owned();
    for (piece, _) in EXCEPT {
        text = text.replace(piece, "");
    }
    if text.contains(' ') && (text.contains('\u{2014}') || text.contains(r"\u{2014}")) {
        return Some("no dash: a semicolon, a colon or brackets");
    }
    // A value spyc fills in isn't its words.
    while let Some((from, len)) =
        (text.find('{')).and_then(|from| Some((from, text[from..].find('}')?)))
    {
        text.replace_range(from..=from + len, "0");
    }
    if !text.contains(' ') {
        return None;
    }
    let after_a_letter = |tail: &str| {
        (text.match_indices(tail))
            .any(|(at, _)| text[..at].ends_with(|c: char| c.is_ascii_lowercase()))
    };
    if after_a_letter("(s)") || after_a_letter("(es)") {
        return Some("a real plural: crate::words::counted");
    }
    if ["(y/N)", "(Y/n)", "(y/n)"].iter().any(|c| text.contains(c)) {
        return Some("a question ends in [y/N] or [Y/n]");
    }
    let mut words = text.split(|c: char| !c.is_ascii_alphanumeric());
    if words.any(|w| matches!(w, "cannot" | "color" | "colors" | "center" | "centered")) {
        return Some("can't, colour and centre");
    }
    let chord = |at: usize| {
        let next = text.as_bytes().get(at + 1..at + 4);
        next.is_some_and(|n| {
            n[0].is_ascii_lowercase() && n[1] == b'-' && n[2].is_ascii_alphabetic()
        })
    };
    if (text.match_indices('^')).any(|(at, _)| chord(at)) {
        return Some("a chord is ^a c");
    }
    None
}

#[test]
fn messages_keep_the_simple_rules() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<(String, String)> = repo_files(root, &["rs"])
        .into_iter()
        .filter(|file| file.starts_with("src/"))
        .map(|file| {
            let text = std::fs::read_to_string(root.join(&file)).expect("a source file");
            (file, text)
        })
        .collect();
    let tests = test_module_files(&sources, |path| {
        path.ends_with("tests.rs") || path.contains("tests/")
    });
    let (mut looked_at, mut wrong) = (0, Vec::new());
    for (path, text) in &sources {
        let skipped = path.starts_with("src/mcp/") || REPORTS.contains(&path.as_str());
        if skipped || tests.contains(path) || path.contains("tests") {
            continue;
        }
        let code = production_half(text);
        let lines: Vec<&str> = code.lines().collect();
        for (line, said) in string_literals(&code) {
            let (own, above) = (lines[line - 1], &lines[line.saturating_sub(3)..line - 1]);
            let starts = said.lines().next().and_then(|first| own.rfind(first));
            let before = format!(
                "{}\n{}",
                above.join("\n"),
                &own[..starts.unwrap_or(own.len())]
            );
            if not_said(&before) {
                continue;
            }
            looked_at += 1;
            if let Some(rule) = broken(&said) {
                wrong.push(format!("{path}: {rule}: {said:?}"));
            }
        }
    }
    assert!(
        looked_at > 3_000,
        "only {looked_at} literals: is it reading spyc's code?"
    );
    assert!(
        wrong.is_empty(),
        "a message breaks a rule of CONTRIBUTING.md, \"Messages\":\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_call_passes_its_own_text_and_not_its_neighbours() {
    for inside in [
        "debug!(",
        "x.expect(",
        "debug!(\n  (a, b),\n  ",
        "#[expect(x, reason = ",
    ] {
        assert!(not_said(inside), "{inside}");
    }
    for after in [
        "held.expect(\"present\");\nself.flash_info(",
        "debug!(\"{}\", at(1));\nself.flash_info(",
        "self.flash_info(",
    ] {
        assert!(!not_said(after), "{after}");
    }
}

#[test]
fn each_rule_finds_what_breaks_it() {
    for bad in [
        "removed {n} file(s)",
        "two patch(es)",
        "remove it? (y/N) ",
        "gone — try again",
        r"gone \u{2014} try again",
        "cannot open it",
        "no color here",
        "^a-c opens one",
    ] {
        assert!(broken(bad).is_some(), "{bad}");
    }
    for good in [
        "removed {} files",
        "only http(s) pages",
        "remove it? [y/N] ",
        "gone; try again",
        "{}: [colors] is no table",
        "^a c opens one",
        "{color} is {center}",
    ] {
        assert_eq!(broken(good), None, "{good}");
    }
}
