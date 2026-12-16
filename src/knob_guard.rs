//! Guard: spyc and its jar read a debug knob only through
//! `spyc_jar::knobs::var` and `var_os` (#1793). A debug spyc started with
//! a knob in its environment `exec`s itself with every knob taken out of
//! the environment and kept in a snapshot that only those two read, so a
//! knob read any other way is never set in a spyc, and almost nothing
//! notices: a wait a test shortens just runs at its default.
//!
//! The scan reads the production half of every file under `src/` and
//! `crates/spyc-jar/src/` but `knobs.rs`, debug and release code alike,
//! its code and string literals and none of its comments. A knob's name (one
//! of `knobs.rs`'s `NAMES`) may stand only as the argument of a
//! `knobs::var` or `knobs::var_os` call, or as the value of a constant or a
//! field that such a call reads by name (`VAR`, `vars.points`); and no
//! other call named `var` or `var_os` (`std::env::var`, a helper, a
//! closure) may read a knob, by its name or by such a constant or field. A
//! name built at run time is left to review, as the release check leaves it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::guard_support::{production_half, test_module_files, without_comments};
use crate::size_guard::{is_test_module, rust_sources};

/// The one file that reads the environment for a knob.
const KNOBS: &str = "crates/spyc-jar/src/knobs.rs";

/// The calls that read a variable, each ending in its `(`.
const READERS: &[&str] = &["var(", "var_os("];

/// The knobs each constant or field set to a knob's name holds, by its name.
type Bindings = BTreeMap<String, BTreeSet<String>>;

const fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// A string literal of a file's code: where it starts and ends, by byte,
/// and the text between its quotes.
struct Literal {
    from: usize,
    to: usize,
    text: String,
}

/// A call to one of [`READERS`]: where its callee's path starts, the path
/// with the reader's name, its argument as written, and the literal that is
/// its whole argument, if one is.
struct Call {
    at: usize,
    callee: String,
    arg: String,
    literal: Option<usize>,
}

impl Call {
    /// Whether it is `knobs::var` or `knobs::var_os`, by any path.
    fn through_knobs(&self) -> bool {
        let path = (self.callee.strip_suffix("var_os")).or_else(|| self.callee.strip_suffix("var"));
        path.is_some_and(|p| p.ends_with("knobs::"))
    }

    /// The last name of its argument's path: `VAR` of `crate::x::VAR`,
    /// `points` of `vars.points`. `None` for any other argument.
    fn named(&self) -> Option<&str> {
        let path =
            !self.arg.is_empty() && (self.arg.chars()).all(|c| is_ident(c) || c == ':' || c == '.');
        path.then(|| self.arg.rsplit([':', '.']).next().unwrap_or_default())
    }
}

/// One file's production half, ready to scan.
struct Source {
    path: String,
    /// The production half, its comments blanked.
    code: String,
    /// Each line of `code`, by its line in the file.
    lines: Vec<usize>,
    literals: Vec<Literal>,
}

impl Source {
    fn new(path: &str, src: &str) -> Self {
        let production = production_half(src);
        let mut file_lines = src.lines().enumerate();
        let lines = (production.lines())
            .map(|kept| {
                (file_lines.find(|(_, line)| *line == kept)).map_or(0, |(index, _)| index + 1)
            })
            .collect();
        let code = without_comments(&production);
        let literals = literals(&code);
        Self {
            path: path.to_string(),
            code,
            lines,
            literals,
        }
    }

    /// The file's line at byte `at` of `code`.
    fn line(&self, at: usize) -> usize {
        let n = self.code[..at].matches('\n').count();
        self.lines.get(n).copied().unwrap_or(n + 1)
    }

    /// The constants and fields this file sets to a knob's name.
    fn bindings(&self, knobs: &[String]) -> Bindings {
        let mut out = Bindings::new();
        for lit in self.literals.iter().filter(|lit| knobs.contains(&lit.text)) {
            if let Some(name) = binding(&self.code[..lit.from]) {
                out.entry(name.to_string())
                    .or_default()
                    .insert(lit.text.clone());
            }
        }
        out
    }

    /// Each call to one of [`READERS`], a definition left out, in order.
    fn calls(&self) -> Vec<Call> {
        let ends: BTreeMap<usize, usize> = (self.literals.iter())
            .map(|lit| (lit.from, lit.to))
            .collect();
        let inside = |at: usize| (self.literals.iter()).any(|lit| lit.from <= at && at < lit.to);
        let bytes = self.code.as_bytes();
        let mut out = Vec::new();
        for reader in READERS {
            for (at, _) in self.code.match_indices(reader) {
                if inside(at) || self.code[..at].chars().next_back().is_some_and(is_ident) {
                    continue;
                }
                let start = (self.code[..at].char_indices().rev())
                    .find(|(_, ch)| !(is_ident(*ch) || *ch == ':'))
                    .map_or(0, |(index, ch)| index + ch.len_utf8());
                if self.code[..start].trim_end().ends_with("fn") {
                    continue;
                }
                let open = at + reader.len();
                let (mut close, mut depth) = (open, 1);
                while close < bytes.len() {
                    if let Some(&to) = ends.get(&close) {
                        close = to;
                        continue;
                    }
                    match bytes[close] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                    close += 1;
                }
                let arg = self.code[open..close.min(bytes.len())].trim();
                let arg = arg.trim_start_matches('&').trim();
                let literal = (self.literals.iter())
                    .position(|lit| lit.from >= open && &self.code[lit.from..lit.to] == arg);
                out.push(Call {
                    at: start,
                    callee: format!("{}{}", &self.code[start..at], reader.trim_end_matches('(')),
                    arg: arg.to_string(),
                    literal,
                });
            }
        }
        out.sort_by_key(|call| call.at);
        out
    }
}

/// The constant or field whose value is a literal right after `before`:
/// `NAME` of `const NAME: &str = `, `points` of `points: `.
fn binding(before: &str) -> Option<&str> {
    let mut rest = before.trim_end();
    if let Some(value) = rest.strip_suffix('=') {
        let typed = value.trim_end().strip_suffix("str")?.trim_end();
        let typed = typed.strip_suffix("'static").map_or(typed, str::trim_end);
        rest = typed.strip_suffix('&')?.trim_end();
    }
    let rest = rest.strip_suffix(':')?.trim_end();
    if rest.ends_with(':') {
        return None;
    }
    let start = (rest.char_indices().rev())
        .find(|(_, ch)| !is_ident(*ch))
        .map_or(0, |(index, ch)| index + ch.len_utf8());
    Some(&rest[start..]).filter(|name| !name.is_empty())
}

/// How many bytes the `'` at `i` starts: a whole char literal (`'"'`,
/// `'\\"'`), or the quote alone, a lifetime's.
fn quote_len(bytes: &[u8], i: usize) -> usize {
    if bytes.get(i + 1) == Some(&b'\\') {
        (bytes.get(i + 3..))
            .and_then(|rest| rest.iter().position(|byte| *byte == b'\''))
            .map_or(bytes.len() - i, |close| close + 4)
    } else if bytes.get(i + 2) == Some(&b'\'') {
        3
    } else {
        1
    }
}

/// Whether the `r` at `i` can start a raw string: no identifier runs into
/// it but a `b` or `c` prefix.
fn raw_start(bytes: &[u8], i: usize) -> bool {
    let ident_at = |at: Option<usize>| at.is_some_and(|at| is_ident(char::from(bytes[at])));
    !ident_at(i.checked_sub(1))
        || (i >= 1 && matches!(bytes[i - 1], b'b' | b'c') && !ident_at(i.checked_sub(2)))
}

/// Every string literal of `code`, plain, byte or raw, its comments already
/// blanked; a char literal's quote starts none.
fn literals(code: &str) -> Vec<Literal> {
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => i += quote_len(bytes, i),
            b'"' => {
                let mut end = i + 1;
                while end < bytes.len() && bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                let end = end.min(bytes.len());
                out.push(Literal {
                    from: i,
                    to: (end + 1).min(bytes.len()),
                    text: code[i + 1..end].to_string(),
                });
                i = end + 1;
            }
            b'r' if raw_start(bytes, i) => {
                let mut quote = i + 1;
                while bytes.get(quote) == Some(&b'#') {
                    quote += 1;
                }
                if bytes.get(quote) == Some(&b'"') {
                    let close = format!("\"{}", "#".repeat(quote - i - 1));
                    let body = quote + 1;
                    let end = code[body..]
                        .find(&close)
                        .map_or(bytes.len(), |at| body + at);
                    let to = (end + close.len()).min(bytes.len());
                    out.push(Literal {
                        from: i,
                        to,
                        text: code[body..end].to_string(),
                    });
                    i = to;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// What a scan found: each read or name outside `knobs::var`, the knobs
/// `knobs::var` reads, and how many of its calls there are.
#[derive(Default)]
struct Scan {
    offenders: Vec<String>,
    read: BTreeSet<String>,
    reads: usize,
}

/// Scan `sources` (path, contents) for `knobs`.
fn scan(sources: &[(String, String)], knobs: &[String]) -> Scan {
    let files: Vec<Source> = (sources.iter())
        .map(|(path, src)| Source::new(path, src))
        .collect();
    let per_file: Vec<Bindings> = files.iter().map(|file| file.bindings(knobs)).collect();
    let mut global = Bindings::new();
    for (name, held) in per_file.iter().flatten() {
        global
            .entry(name.clone())
            .or_default()
            .extend(held.iter().cloned());
    }
    let calls: Vec<Vec<Call>> = files.iter().map(Source::calls).collect();
    // The constants and fields a `knobs::var` call reads by name.
    let named: BTreeSet<&str> = (calls.iter().flatten())
        .filter(|call| call.through_knobs())
        .filter_map(Call::named)
        .collect();
    let mut found = Scan::default();
    for ((file, here), calls) in files.iter().zip(&per_file).zip(&calls) {
        let mut arguments = BTreeSet::new();
        for call in calls {
            let reads: BTreeSet<String> = if let Some(index) = call.literal {
                arguments.insert(index);
                let text = &file.literals[index].text;
                knobs.iter().filter(|knob| *knob == text).cloned().collect()
            } else {
                (call.named())
                    .and_then(|name| here.get(name).or_else(|| global.get(name)))
                    .cloned()
                    .unwrap_or_default()
            };
            if call.through_knobs() {
                found.reads += 1;
                found.read.extend(reads);
                continue;
            }
            for knob in reads {
                found.offenders.push(format!(
                    "{}:{}: `{}({})` reads {knob}, not through knobs::var",
                    file.path,
                    file.line(call.at),
                    call.callee,
                    call.arg
                ));
            }
        }
        for (index, lit) in file.literals.iter().enumerate() {
            if !knobs.contains(&lit.text) || arguments.contains(&index) {
                continue;
            }
            if binding(&file.code[..lit.from]).is_some_and(|name| named.contains(name)) {
                continue;
            }
            found.offenders.push(format!(
                "{}:{}: {} named where no knobs::var reads it",
                file.path,
                file.line(lit.from),
                lit.text
            ));
        }
    }
    found.offenders.sort();
    found
}

/// The knobs `knobs.rs` lists in `NAMES`.
fn knob_names(knobs: &str) -> Vec<String> {
    let code = without_comments(&production_half(knobs));
    let Some(at) = code.find("pub const NAMES") else {
        return Vec::new();
    };
    let list = &code[at..];
    let list = &list[..list.find("];").unwrap_or(list.len())];
    literals(list).into_iter().map(|lit| lit.text).collect()
}

#[test]
fn spyc_and_its_jar_read_each_knob_through_knobs_var_alone() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    let declared = test_module_files(&sources, is_test_module);
    let knobs = (sources.iter())
        .find(|(path, _)| path == KNOBS)
        .map_or_default(|(_, src)| knob_names(src));
    let production: Vec<(String, String)> = (sources.iter())
        .filter(|(path, _)| path.starts_with("src/") || path.starts_with("crates/spyc-jar/src/"))
        .filter(|(path, _)| path != KNOBS && !is_test_module(path) && !declared.contains(path))
        .cloned()
        .collect();
    let jar = (production.iter())
        .filter(|(path, _)| path.starts_with("crates/"))
        .count();
    assert!(
        knobs.len() >= 20 && production.len() > 200 && jar >= 20,
        "premise: {} knobs read from {KNOBS}, {} production files, {jar} of them the jar's: \
         the guard would check nothing",
        knobs.len(),
        production.len()
    );
    let found = scan(&production, &knobs);
    assert!(
        found.reads >= 20,
        "premise: the scan finds spyc's and the jar's knobs::var calls ({} found)",
        found.reads
    );
    assert!(
        found.offenders.is_empty(),
        "a knob read, or named, where knobs::var doesn't read it: a debug spyc takes every knob \
         out of its environment as it starts, so read it with spyc_jar::knobs::var or \
         var_os:\n{}",
        found.offenders.join("\n")
    );
    let unread: Vec<&String> = (knobs.iter())
        .filter(|knob| !found.read.contains(*knob))
        .collect();
    assert!(
        unread.is_empty(),
        "knobs in NAMES that no knobs::var call reads: {unread:?}"
    );
}

#[test]
fn the_scan_tells_a_read_through_knobs_var_from_any_other() {
    let knobs = ["SPYC_A".to_string(), "SPYC_B".to_string()];
    let file = |path: &str, src: &str| (path.to_string(), src.to_string());
    let clean = scan(
        &[
            file("a.rs", "fn f() {\n    crate::knobs::var(\"SPYC_A\");\n}\n"),
            file(
                "b.rs",
                "const VAR: &str = \"SPYC_B\";\nfn g() { spyc_jar::knobs::var_os(VAR); std::env::var(\"HOME\"); }\n",
            ),
            file(
                "c.rs",
                "// std::env::var(\"SPYC_A\")\nfn h(c: char) -> bool { c == '\"' || \"std::env::var(\\\"SPYC_A\\\")\".is_empty() }\npub fn var(name: &str) {}\n",
            ),
        ],
        &knobs,
    );
    assert_eq!(clean.offenders, Vec::<String>::new());
    assert_eq!(
        clean.read,
        knobs.iter().cloned().collect::<BTreeSet<String>>()
    );
    assert_eq!(clean.reads, 2);
    let caught = scan(
        &[
            file("a.rs", "fn f() {\n    std::env::var(\"SPYC_A\");\n}\n"),
            file(
                "b.rs",
                "const VAR: &str = \"SPYC_B\";\nfn g() { crate::knobs::var(VAR); }\nfn h() { std::env::var_os(VAR); }\n",
            ),
            file(
                "c.rs",
                "fn k() { let name = \"SPYC_A\"; envset::var(name); }\n",
            ),
            file(
                "d.rs",
                "const X: V = V { p: \"SPYC_B\" };\nfn m(v: &V) { crate::knobs::var(v.p); }\nfn n() { std::env::var_os(X.p); }\n",
            ),
            file("e.rs", "fn q() { std::env::var(r#\"SPYC_A\"#); }\n"),
        ],
        &knobs,
    );
    assert_eq!(
        caught.offenders,
        [
            "a.rs:2: `std::env::var(\"SPYC_A\")` reads SPYC_A, not through knobs::var",
            "b.rs:3: `std::env::var_os(VAR)` reads SPYC_B, not through knobs::var",
            "c.rs:1: SPYC_A named where no knobs::var reads it",
            "d.rs:3: `std::env::var_os(X.p)` reads SPYC_B, not through knobs::var",
            "e.rs:1: `std::env::var(r#\"SPYC_A\"#)` reads SPYC_A, not through knobs::var",
        ]
    );
}
