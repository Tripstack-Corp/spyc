//! Guard: a comment is written for a reader who wasn't there. It points to an
//! issue or PR by number, a trap by its slug or a doc by its section, never to
//! a private label (a finding's letter and number, a lettered slice, a
//! numbered phase), and it says why the code is as it is, never who found it
//! or in which check. A test's doc comment is held to it too.
//!
//! There is no list of exceptions: one hit fails.
//!
//! One set of labels can be looked up: `docs/JAR_PROTOCOL.md` leads to the
//! jar's numbered requirements and lettered decisions ([`ROW_PAGES`]). A
//! comment may cite one with that page named just before it ([`cited`]), and
//! only one those pages have. Without the page the same letters and numbers
//! have meant other things here, so they count.
//!
//! A real name shaped like a label is in [`REAL_NAMES`], or in backticks: a
//! code span isn't read.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

/// Where the comments are read.
const ROOTS: &[&str] = &["src/", "crates/", "tests/", "spikes/", "scripts/"];

/// Names shaped like a label that aren't one: the name, what stands near it
/// when it is meant (nothing: always), and what it is. One the scan never
/// meets is deleted.
const REAL_NAMES: &[(&str, &[&str], &str)] = &[
    ("C0", &[], "the C0 control characters"),
    (
        "C1",
        &["C0", " control", " CSI", " range"],
        "the C1 control characters",
    ),
    ("DA1", &[], "a terminal's primary device attributes"),
    ("DA3", &[], "a terminal's tertiary device attributes"),
    ("F1", &["SS3", "the help", "key bindings"], "a key"),
    ("F4", &["SS3"], "a key"),
    ("F5", &["F12", "tilde"], "a key"),
    ("F9", &[], "a key"),
    ("F10", &[], "a key"),
    ("F12", &[], "a key"),
    ("GB4", &[], "a Unicode grapheme break rule"),
    ("GB5", &[], "a Unicode grapheme break rule"),
    ("H2", &["run-together"], "a markdown heading"),
    ("PS1", &[], "the shell's prompt variable"),
    ("SS3", &[], "a terminal's single shift three"),
    ("VS16", &[], "the emoji variation selector"),
    ("X10", &[], "the X10 mouse protocol"),
    ("X11", &[], "the window system"),
];

/// A letter or two and a number: a finding, a stage, a requirement.
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[A-Z]{1,2}[0-9]{1,2}[a-z]?(?:-[0-9]+)?").expect("a pattern"));

/// A numbered or lettered part of a plan.
static PLAN_PART: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:[Ss]lice [A-Z0-9]|[Ww]ave [0-9]+|Phase [0-9][a-z]?|MVU [Ss]tage [0-9][A-Za-z]?",
        r"|Tier [0-9]|[Ss]tep [0-9][a-z]|PR [A-Z0-9]|[Dd]ecisions? [A-Z])\b",
    ))
    .expect("a pattern")
});

/// Who found it, who ruled on it, and in which check.
static HISTORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:[Rr]efuters?|[Rr]efute-[A-Z]|[Rr]ulings?",
        r"|[Tt]he owner['’]s (?:word|decisions?|choice|rule|report)",
        r"|[Oo]wner (?:decisions?|ruled|decided)",
        r"|(?:[0-9]\.[0-9]|2026|deep|vsplit) review|[Tt]he review['’]s",
        r"|[Rr]eview (?:[0-9]\.[0-9]|findings?|of 20[0-9]+|found|saw|caught|[A-H][0-9]+)",
        r"|[Ff]indings? [0-9]+|[Rr]ound [0-9]+[a-z]?|[Ss]urviving mutants?",
        r"|[Cc]ampaign|[Aa]ddendum['’]s|[Aa]udit)\b",
    ))
    .expect("a pattern")
});

/// The pages `docs/JAR_PROTOCOL.md` leads to that hold its rows: the
/// requirements' and the decisions'.
const ROW_PAGES: [&str; 2] = [
    "docs/architecture/jars/requirements.md",
    "docs/architecture/jars/decisions.md",
];

/// What stands before a label `docs/JAR_PROTOCOL.md` leads to when a comment
/// cites it: the page, then any other rows it cites with it.
static PAGE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"JAR_PROTOCOL\.md`?,? (?:decisions? )?",
        r"(?:(?:R[0-9]+[a-z]?|[A-Z])(?:, and |, | and | to ))*$",
    ))
    .expect("a pattern")
});

/// One label or piece of review history: its byte offset in its paragraph,
/// and its text.
type Hit = (usize, String);

/// How a file's comments are found.
#[derive(Clone, Copy)]
enum Syntax {
    /// `//` and `/* */`.
    Slashes,
    /// `#` to the end of the line.
    Hash,
    /// `#`, and a docstring.
    Python,
    /// `<!-- -->`.
    Markup,
}

/// How to read `path`'s comments, or `None` for a kind of file that has none. A
/// kind it doesn't know fails: its comments would go unread.
fn syntax(path: &str) -> Option<Syntax> {
    let file = Path::new(path);
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or(path);
    let kind = file.extension().and_then(|e| e.to_str()).unwrap_or(name);
    match kind {
        "rs" | "c" | "h" | "zig" | "go" | "mod" => Some(Syntax::Slashes),
        "sh"
        | "toml"
        | "mk"
        | ".gitignore"
        | "Containerfile"
        | "LIBC_SYMBOLS"
        | "binary-size-budgets"
        | "pre-commit"
        | ".zshenv"
        // The agents that refuse a test, each a shell script.
        | "refuse"
        | "agy"
        | "claude"
        | "codex"
        | "zot" => Some(Syntax::Hash),
        "py" | "record-claude-fixtures" => Some(Syntax::Python),
        "html" | "in" => Some(Syntax::Markup),
        "a" | "bin" | "gz" | "json" | "jsonl" | "lock" | "md" | "snap" | "tar" | "tsv" | "txt"
        | "zip" | "CHECKSUMS" | "LICENSE-ghostty" | "LICENSE-trash" | "REQUIRED_ZIG" => None,
        _ => panic!("{path}: say how its comments are read (src/comment_label_guard.rs)"),
    }
}

/// Where `line`'s `#` comment starts: a `#` at its start or after a space,
/// outside quotes. A quote that never closes on the line is an apostrophe.
fn hash_at(line: &str) -> Option<usize> {
    let mut at = 0;
    let mut spaced = true;
    while let Some(c) = line[at..].chars().next() {
        let next = at + c.len_utf8();
        match c {
            '#' if spaced => return Some(at),
            '"' | '\'' => {
                at = line[next..].find(c).map_or(next, |close| next + close + 1);
                spaced = false;
                continue;
            }
            _ => {}
        }
        spaced = c.is_whitespace();
        at = next;
    }
    None
}

/// Every `#` comment line of `src`, and with `docstrings` every line of a string
/// in triple quotes that starts its line.
fn hash_lines(src: &str, docstrings: bool) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut inside: Option<&str> = None;
    for (i, line) in src.lines().enumerate() {
        if let Some(quote) = inside {
            found.push((i + 1, line.to_string()));
            if line.contains(quote) {
                inside = None;
            }
            continue;
        }
        let text = line.trim_start().trim_start_matches(['r', 'b', 'f']);
        let opened = ["\"\"\"", "'''"].into_iter().find(|q| text.starts_with(q));
        if let Some(quote) = opened.filter(|_| docstrings) {
            let body = &text[quote.len()..];
            found.push((i + 1, body.to_string()));
            if !body.contains(quote) {
                inside = Some(quote);
            }
        } else if let Some(at) = hash_at(line)
            && !(i == 0 && line.starts_with("#!"))
        {
            found.push((i + 1, line[at..].to_string()));
        }
    }
    found
}

/// Every line of a `<!-- -->` comment of `src`.
fn markup_lines(src: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = src[at..].find("<!--").map(|o| at + o) {
        let end = src[open..].find("-->").map_or(src.len(), |e| open + e);
        let first = src[..open].matches('\n').count() + 1;
        found.extend((first..).zip(src[open + 4..end].lines().map(str::to_string)));
        at = end;
    }
    found
}

/// A run of comment lines with no blank one, joined: a phrase wrapped over
/// two lines is one phrase.
struct Paragraph {
    text: String,
    /// Each line's offset in `text`, and its number.
    lines: Vec<(usize, usize)>,
}

impl Paragraph {
    /// The line the text at `offset` is on.
    fn line_at(&self, offset: usize) -> usize {
        let after = self.lines.partition_point(|&(from, _)| from <= offset);
        self.lines[after.saturating_sub(1)].1
    }
}

/// The paragraphs of the comments of `src`.
fn paragraphs(src: &str, syntax: Syntax) -> Vec<Paragraph> {
    let lines = match syntax {
        Syntax::Slashes => crate::guard_support::comment_lines(src),
        Syntax::Hash => hash_lines(src, false),
        Syntax::Python => hash_lines(src, true),
        Syntax::Markup => markup_lines(src),
    };
    let mut found: Vec<Paragraph> = Vec::new();
    let mut last = None;
    for (line, raw) in lines {
        let text = raw
            .trim()
            .trim_start_matches(['/', '!', '*', '#'])
            .trim_end_matches("*/")
            .trim();
        if text.is_empty() {
            last = None;
            continue;
        }
        if last.is_none_or(|l| line > l + 1) {
            found.push(Paragraph {
                text: String::new(),
                lines: Vec::new(),
            });
        }
        last = Some(line);
        let here = found.last_mut().expect("pushed above");
        here.lines.push((here.text.len(), line));
        here.text.push_str(text);
        here.text.push(' ');
    }
    found
}

/// `text` with each code span blanked, every byte where it was. A backtick
/// with no partner is text.
fn without_code_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        let Some(close) = rest[open + 1..].find('`') else {
            break;
        };
        let end = open + 1 + close + 1;
        out.push_str(&rest[..open]);
        out.extend(std::iter::repeat_n(' ', end - open));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Whether the match at `from..to` is part of a longer word, a path, a code
/// point, a flag (`-M50%`) or a key as a keymap writes it (`<F6>`).
fn joined(text: &str, from: usize, to: usize) -> bool {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut before = text[..from].chars().rev();
    let (prev, prev2) = (before.next(), before.next());
    let mut after = text[to..].chars();
    let (next, next2) = (after.next(), after.next());
    word(prev)
        || matches!(prev, Some('_' | '.' | '+' | '-' | '#' | '\\'))
        || (prev == Some('<') && next == Some('>'))
        || (prev == Some(':') && prev2 == Some(':'))
        || word(next)
        || next == Some('_')
        || (matches!(next, Some('.' | ':')) && (word(next2) || next2 == Some(':')))
}

/// The real name `label` at `from` is, if it is one: listed, with what the
/// list wants near it within sixty characters.
fn real_name(text: &str, from: usize, label: &str) -> Option<&'static str> {
    let (name, near, _) = REAL_NAMES.iter().find(|(name, ..)| *name == label)?;
    let start = text[..from].char_indices().rev().take(60).last();
    let end = text[from..].char_indices().nth(60 + label.len());
    let around = &text[start.map_or(from, |(i, _)| i)..end.map_or(text.len(), |(i, _)| from + i)];
    (near.is_empty() || near.iter().any(|n| around.contains(n))).then_some(*name)
}

/// Whether `label` at `from` is a row of [`ROW_PAGES`] cited with
/// `JAR_PROTOCOL.md` named before it: a requirement, or a decision by its letter.
fn cited(text: &str, from: usize, label: &str, rows: &BTreeSet<String>) -> bool {
    let row = label.rsplit(' ').next().unwrap_or(label);
    rows.contains(row) && PAGE_BEFORE.is_match(&text[..from])
}

/// Every label and piece of history in one paragraph. The real names met are
/// added to `met`.
fn hits(text: &str, rows: &BTreeSet<String>, met: &mut BTreeSet<&'static str>) -> Vec<Hit> {
    let prose = without_code_spans(text);
    let mut found = Vec::new();
    for m in LABEL.find_iter(&prose) {
        if joined(&prose, m.start(), m.end()) {
            continue;
        }
        if let Some(name) = real_name(&prose, m.start(), m.as_str()) {
            met.insert(name);
        } else if !cited(text, m.start(), m.as_str(), rows) {
            found.push((m.start(), m.as_str().to_string()));
        }
    }
    for m in PLAN_PART.find_iter(&prose) {
        if !cited(text, m.start(), m.as_str(), rows) {
            found.push((m.start(), m.as_str().to_string()));
        }
    }
    for m in HISTORY.find_iter(&prose) {
        found.push((m.start(), m.as_str().to_string()));
    }
    found
}

/// The requirements and decisions `page` defines: a table row's
/// `| R21 |`, a list item's `- **M. `.
fn protocol_rows(page: &str) -> BTreeSet<String> {
    page.lines()
        .filter_map(|line| {
            if let Some(row) = line.strip_prefix("| R") {
                let id = row.split(' ').next()?;
                return id
                    .starts_with(|c: char| c.is_ascii_digit())
                    .then(|| format!("R{id}"));
            }
            let (letter, _) = line.strip_prefix("- **")?.split_once(". ")?;
            let one = letter.len() == 1 && letter.starts_with(|c: char| c.is_ascii_uppercase());
            one.then(|| letter.to_string())
        })
        .collect()
}

/// What the scan found.
#[derive(Default)]
struct Scan {
    files: usize,
    production: usize,
    tests: usize,
    met: BTreeSet<&'static str>,
    /// A line for each hit.
    found: Vec<String>,
}

impl Scan {
    /// Read the comments of `path`. Production's and tests' are held to the same
    /// rule; which one a hit is in goes in its line, and the scan has to have
    /// met both.
    fn read(&mut self, path: &str, src: &str, syntax: Syntax, rows: &BTreeSet<String>) {
        self.files += 1;
        let whole = crate::size_guard::is_test_module(path);
        let spans = if matches!(syntax, Syntax::Slashes) && !whole {
            crate::guard_support::test_spans(src)
        } else {
            Vec::new()
        };
        for paragraph in paragraphs(src, syntax) {
            // A test's doc comment ends on the line before its attribute.
            let first = paragraph.lines[0].1 - 1;
            let after = paragraph.lines[paragraph.lines.len() - 1].1;
            let test = whole || spans.iter().any(|s| s.contains(&first) || s.start == after);
            if test {
                self.tests += 1;
            } else {
                self.production += 1;
            }
            for (at, text) in hits(&paragraph.text, rows, &mut self.met) {
                let place = if test { " (test)" } else { "" };
                let line = paragraph.line_at(at);
                self.found.push(format!("{path}:{line}{place}: {text}"));
            }
        }
    }
}

/// A comment names no private label and tells no review history.
#[test]
fn comments_name_no_private_label_and_no_review_history() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut rows = BTreeSet::new();
    for page in ROW_PAGES {
        let text = std::fs::read_to_string(root.join(page))
            .unwrap_or_else(|e| panic!("premise: {page} reads: {e}"));
        rows.extend(protocol_rows(&text));
    }
    assert!(
        rows.contains("R21") && rows.contains("M"),
        "premise: the requirements and decisions of {ROW_PAGES:?} are read: {rows:?}"
    );
    let mut scan = Scan::default();
    for file in crate::guard_support::tracked_files(root) {
        let rel = file.strip_prefix(root).expect("under the root");
        let rel = rel.to_string_lossy().replace('\\', "/");
        if !ROOTS.iter().any(|r| rel.starts_with(r)) {
            continue;
        }
        let Some(syntax) = syntax(&rel) else { continue };
        let src = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("reading {rel}: {e}"));
        scan.read(&rel, &src, syntax, &rows);
    }
    assert!(
        scan.files > 500 && scan.production > 5_000 && scan.tests > 2_000,
        "premise: the scan read {} files, {} paragraphs of production's comments and {} of \
         tests'; it is looking in the wrong place",
        scan.files,
        scan.production,
        scan.tests
    );
    let mut problems = Vec::new();
    for (name, ..) in REAL_NAMES {
        if !scan.met.contains(name) {
            problems.push(format!(
                "{name}: in REAL_NAMES, but no comment has it. Delete it."
            ));
        }
    }
    problems.extend(scan.found);
    assert!(
        problems.is_empty(),
        "comments that name a private label or tell a review's history. Name the issue \
         (#NNNN), or state the reason itself (src/comment_label_guard.rs):\n{}",
        problems.join("\n")
    );
}

/// The hits in the comments of `src`, each as its line and text.
fn planted(src: &str, syntax: Syntax) -> Vec<(usize, String)> {
    let rows = ["R17", "R17c", "R21", "L", "M"].map(str::to_string).into();
    paragraphs(src, syntax)
        .iter()
        .flat_map(|p| {
            hits(&p.text, &rows, &mut BTreeSet::new())
                .into_iter()
                .map(|(at, text)| (p.line_at(at), text))
        })
        .collect()
}

#[test]
fn labels_and_history_are_caught() {
    for (comment, want) in [
        ("// the session takes its jar's name (S4)", "S4"),
        ("/// D2: a session jar that fails to start", "D2"),
        ("//! what a proxy asks (R30a)", "R30a"),
        ("// the visual bell (P3-9)", "P3-9"),
        ("/* slice J keeps it */", "slice J"),
        ("// wave 2 fixed it", "wave 2"),
        ("// MVU Phase 3c: a wake", "Phase 3c"),
        ("// Decision M: the program starts later", "Decision M"),
        ("// the refuter on it: a byte read as data", "refuter"),
        ("// (the owner's word)", "the owner's word"),
        ("// owner ruling, June", "ruling"),
        ("// ruling 77: a link", "ruling"),
        ("// in round 3", "round 3"),
        ("// the 3.0 review: none", "3.0 review"),
        ("// a review finding", "review finding"),
        // A name on the list, with nothing near it that makes it the name.
        ("// a restored tab left detached (C1)", "C1"),
        ("// the link is refused (F1)", "F1"),
        // The page's label without the page, and one the page doesn't have.
        ("// the owner's lease lapses (R21)", "R21"),
        ("// JAR_PROTOCOL.md R99", "R99"),
        // A backtick with no partner opens no code span.
        ("// it`s kept (S4)", "S4"),
    ] {
        let found = planted(comment, Syntax::Slashes);
        assert_eq!(found, [(1, want.to_string())], "{comment}");
    }
    // Wrapped over two lines, in a test's doc comment.
    let wrapped = "#[cfg(test)]\nmod t {\n    /// Kept, by the owner's\n    /// word.\n}\n";
    assert_eq!(
        planted(wrapped, Syntax::Slashes),
        [(3, "the owner's word".to_string())]
    );
    for (src, syntax, line) in [
        ("#!/bin/sh\necho \"#\" # S4\n", Syntax::Hash, 2),
        ("echo don't # S4\n", Syntax::Hash, 1),
        (
            "def f():\n    \"\"\"One.\n\n    S4 is here.\n    \"\"\"\n",
            Syntax::Python,
            4,
        ),
        ("x = 1  # S4\n", Syntax::Python, 1),
        ("<a>\n<!-- one\nS4 -->\n", Syntax::Markup, 3),
    ] {
        assert_eq!(planted(src, syntax), [(line, "S4".to_string())], "{src}");
    }
}

#[test]
fn names_code_and_citations_are_not_labels() {
    for comment in [
        "// the C1 control characters",
        "// U+FFF9, U+E0000, CP437, UTF-8, H.264, E0509",
        "// X11, and the F10 key",
        "// `S4` as a value, `src/S4.rs`, -M50%, map <F6> detach",
        "// foo::S4 and S4::new and a_S4",
        "// see docs/JAR_PROTOCOL.md R21",
        "// (`JAR_PROTOCOL.md`, R17 to R17c)",
        "// (`JAR_PROTOCOL.md`, decisions L and M)",
        "// #1848, SPYC-TRAP(jar-gone-on-evidence)",
        "// a slice of it, the owner's lease, one phase",
        "let s = \"S4, the refuter\";",
    ] {
        let found = planted(comment, Syntax::Slashes);
        assert!(found.is_empty(), "{comment}: {found:?}");
    }
    let quoted = planted("echo \"# S4\" $# 'S4'\n", Syntax::Hash);
    assert!(quoted.is_empty(), "{quoted:?}");
}

#[test]
#[should_panic(expected = "say how its comments are read")]
fn a_kind_of_file_it_doesnt_know_fails() {
    let _ = syntax("scripts/new.lua");
}
