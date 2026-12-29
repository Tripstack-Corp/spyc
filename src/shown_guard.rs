//! #1868: a name spyc didn't write reaches a question, a flash or a stand-in
//! line only through the one cleaner, `spyc_jar::clean`, where it is shown,
//! never where it is stored or compared. Two rules, over the production
//! half of every `.rs` file under `src/app/` and `src/pane/`; a tab's
//! label, which is stored as given and leaves its `TabLabel` only for a
//! reason `AsGiven` names, has two more in `label_guard`:
//!
//! - Every such name is cleaned where it is shown: a tab's label, a tab's, a
//!   saved tab's or an orphan jar's command, a task's or a capture's title
//!   (its command), a saved tab's label, a scope claim's tab, an orphan
//!   jar's fields, and a process's command line ([`SOURCES`]). No
//!   text-building call ([`SINKS`]) takes one, a name a `let` (a plain one
//!   or a tuple) or a `for` loop binds from one, or a parameter or a `for`
//!   loop's binding named for one ([`NAMED_PARAMS`]), or a name such a name
//!   is appended to ([`APPENDS`]), outside a cleaner's call ([`CLEANERS`]),
//!   save the calls [`SHOWN_RAW`] names.
//! - A path is cut at its front, through `clean::shown_path`, so its last
//!   component shows: no end-cutting cleaner takes an argument that reads
//!   as one ([`PATH_READS`], [`PATH_WORDS`]) or a `let` bound from one,
//!   and nothing imports a cleaner by name, so every call reads `clean::`.
//!
//! It matches words, so a shape it doesn't know passes. What it can't see:
//!
//! - the cleaner reached another way: `use spyc_jar::clean as c`, or a
//!   cleaner taken as a value (`let cut = clean::shown_name;`);
//! - a path read it doesn't list, bound by a `let`: `home.to_str()`,
//!   `String::from_utf8_lossy(…)`, `p.as_os_str()`;
//! - a field naming a path in a word [`PATH_WORDS`] doesn't split out:
//!   `dirs`, `workdir`, `anchor`, `workDir`;
//! - a name or path handed to a wrapper function under a parameter of
//!   another name, or returned by one and shown by its caller; a name bound
//!   by a closure's pattern (`|(_, s)|`); a name read through a field
//!   [`SOURCES`] doesn't list;
//! - a path shown with no cleaner at all, a `format!("{}", p.display())`:
//!   a path isn't among [`SOURCES`], and some 237 sites under `src/app` and
//!   `src/pane` show one so.
//!
//! What it flags wrongly: an identifier with a [`PATH_WORDS`] part that
//! names no path (`dir_count`, `socket_error`, `path_label`,
//! `cwd_changed`); a `use` of anything in `clean`, a constant
//! (`use spyc_jar::clean::NAME_AT_MOST`) or the module itself
//! (`use spyc_jar::clean::{self}`); and each name of a tuple bound from a
//! call that reads such a name (`let (a, b) = f(&info.label)`), though only
//! one may hold it.
//!
//! A wrapper type for text spyc didn't write, which only a cleaner turns into
//! text to show, would take the place of this word-matching.

use std::path::{Path, PathBuf};

/// The calls that build text a user sees, each ending in its `(`.
const SINKS: &[&str] = &[
    "format!(",
    "write!(",
    "writeln!(",
    "println!(",
    "format_args!(",
    "stderr_capture::say(",
    "stderr_capture::say_text(",
    // Split, so the flash guard in `app::mod_tests` doesn't read these as calls.
    concat!(".flash", "_info("),
    concat!(".flash", "_error("),
    concat!(".flash", "_hint("),
    concat!(".flash", "_progress("),
    concat!(".note", "_event("),
    concat!(".note", "_error("),
    "Prompt::simple(",
    "jar::detached(",
    "jar::ended_at(",
    "jar::ended(",
];

/// The reads of a name spyc didn't write. A field ends where an identifier
/// does, and isn't a method's call; one starts after a `_` too, so a
/// receiver named `tab_info` reads as `info` does.
const SOURCES: &[&str] = &[
    ".command",
    ".cmd_display",
    ".title",
    "tab.label",
    "o.label",
    "info.label",
    "active_info.label",
    "active_info().label",
    ".owner_label",
    "o.project",
    "proc_group::commands(",
    "proc_group::left_running(",
    ".as_given(",
];

/// A parameter, or a `for` loop's binding, by one of these names holds such
/// a name.
const NAMED_PARAMS: &[&str] = &["cmd", "command", "cmd_display", "title", "label"];

/// The calls that clean a name; what is inside one is clean.
const CLEANERS: &[&str] = &[
    "clean::shown(",
    "clean::shown_joined(",
    "clean::shown_name(",
    "clean::shown_name_joined(",
    "clean::shown_path(",
    "clean::shown_path_joined(",
    "clean::seen(",
    "shown_label(",
    "shown(",
];

/// What marks a cleaner's argument as a path, which [`CLEANERS`]' end cut
/// would lose the last component of: it goes through `clean::shown_path`.
const PATH_READS: &[&str] = &["display_tilde(", ".display()", ".to_string_lossy()"];

/// An identifier, a field's included, with one of these as a `_`-separated
/// part names a path: `dir`, `start_dir`, `jar_socket`.
const PATH_WORDS: &[&str] = &["dir", "cwd", "path", "socket"];

/// Text calls that show such a name as it is, each by its file and a piece
/// of its arguments, and why.
const SHOWN_RAW: &[(&str, &str, &str)] = &[
    (
        "src/app/activity_diagnostics.rs",
        "command: {}",
        "`:why-status`'s dump, a file the user opens to see the tab exactly",
    ),
    (
        "src/app/commands.rs",
        "{cmd}: expected task id",
        "`cmd` is the name of the `:` command typed",
    ),
    (
        "src/app/mcp.rs",
        "info.label.as_given(AsGiven::HeldStatusAnswer)",
        "`report_status`'s answer, which `mcp::answer` cleans on its way out and nothing cuts (#1977)",
    ),
    (
        "src/app/menus.rs",
        "{title}{}",
        "a menu's title, which each caller has cleaned: a tab's label by `TabLabel::shown()` (`tab_target`), a file's name by `clean::shown_path_joined` and a project's by `clean::shown_name_joined`",
    ),
    (
        "src/app/mouse/chord_hit/border.rs",
        " {title} ",
        "a which-key popup's title: the prefix spyc armed, or a menu's, which menus.rs's entry above accounts for",
    ),
    (
        "src/app/session_restore/shell_tab.rs",
        "{program}{rest}",
        "the command line a copy starts and its tab stores, never shown here; shown, it is a tab's command and cleaned as one",
    ),
    (
        "src/pane/jar/ps_name.rs",
        "\"spyc-jar {program}\"",
        "the jar's own name in the process table, not shown by spyc",
    ),
    (
        "src/pane/tabs.rs",
        "entry.info.label.as_given(AsGiven::ExitMarkStore)",
        "the label stored with spyc's `[exited N]`, shown through `shown_label`",
    ),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read a source directory") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A file only tests compile: `tests.rs`, `*_tests.rs`, `test_support.rs`,
/// or one under a `tests`, `*_tests` or `harness_tests` directory.
fn test_only(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let in_tests_dir = path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|n| n == "tests" || n.ends_with("_tests"))
    });
    name == "tests.rs" || name == "test_support.rs" || name.ends_with("_tests.rs") || in_tests_dir
}

/// A file's production half: its text, and the same with every comment and
/// literal blanked, char for char.
pub struct Source {
    pub path: String,
    pub text: Vec<char>,
    pub code: Vec<char>,
}

pub fn sources() -> Vec<Source> {
    sources_in(&["src/app", "src/pane"])
}

/// The production half of every `.rs` file under `dirs`, each a path from
/// the crate's root.
pub fn sources_in(dirs: &[&str]) -> Vec<Source> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in dirs {
        rust_files(&root.join(dir), &mut files);
    }
    files.sort();
    files
        .into_iter()
        .filter(|path| !test_only(path))
        .map(|path| {
            let src = std::fs::read_to_string(&path).expect("read a source file");
            let half = crate::guard_support::production_half(&src);
            let code: Vec<char> = crate::guard_support::code_only(&half).chars().collect();
            let text: Vec<char> = half.chars().collect();
            assert_eq!(
                code.len(),
                text.len(),
                "premise: code_only keeps each char's place"
            );
            let path = path
                .strip_prefix(root)
                .expect("under the crate")
                .display()
                .to_string();
            Source { path, text, code }
        })
        .collect()
}

pub fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `needle` starts in `hay`, each place.
pub fn find_all(hay: &[char], needle: &str) -> Vec<usize> {
    let needle: Vec<char> = needle.chars().collect();
    // The first char alone first: most places fail there, and a debug build is
    // slow to compare two slices.
    (0..hay.len().saturating_sub(needle.len() - 1))
        .filter(|&at| hay[at] == needle[0] && hay[at..at + needle.len()] == needle[..])
        .collect()
}

/// The `)` that closes the `(` at `open`, in code whose literals are blank.
fn closing(code: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, &c) in code.iter().enumerate().skip(open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `at` in `code` is inside a cleaner's call.
fn cleaned(code: &[char], at: usize) -> bool {
    CLEANERS.iter().any(|cleaner| {
        find_all(&code[..at], cleaner).into_iter().any(|start| {
            let whole = start == 0 || !ident(code[start - 1]) || cleaner.starts_with("clean::");
            let open = start + cleaner.chars().count() - 1;
            whole && closing(code, open).is_some_and(|close| close > at)
        })
    })
}

/// Each read of a [`SOURCES`] name in `code` not inside a cleaner's call.
fn raw_reads(code: &[char]) -> Vec<&'static str> {
    SOURCES
        .iter()
        .filter(|source| {
            find_all(code, source).into_iter().any(|at| {
                let end = at + source.chars().count();
                let field = !source.ends_with('(');
                let whole_before = source.starts_with('.')
                    || at == 0
                    || !ident(code[at - 1])
                    || code[at - 1] == '_';
                let whole_after = !field
                    || code.get(end).is_none_or(|&c| !ident(c))
                        && code[end..].iter().find(|c| !c.is_whitespace()) != Some(&'(');
                whole_before && whole_after && !cleaned(code, at)
            })
        })
        .copied()
        .collect()
}

/// The words of `code`, each with where it starts, a field's or a path's
/// tail left out.
fn words(code: &[char]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < code.len() {
        if ident(code[at]) && (at == 0 || !ident(code[at - 1])) {
            let end = (at..code.len())
                .find(|&i| !ident(code[i]))
                .unwrap_or(code.len());
            let after_dot = at > 0 && (code[at - 1] == '.' || code[at - 1] == ':');
            if !after_dot {
                out.push((at, code[at..end].iter().collect()));
            }
            at = end;
        } else {
            at += 1;
        }
    }
    out
}

/// Where the statement or expression starting `code` ends: its first `;`
/// outside brackets, or with `at_brace` its first such `{` too; else where
/// the block holding it closes, or the end of `code`.
fn expression_end(code: &[char], at_brace: bool) -> usize {
    let mut depth = 0usize;
    for (at, &c) in code.iter().enumerate() {
        match c {
            ';' if depth == 0 => return at,
            '{' if depth == 0 && at_brace => return at,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => match depth.checked_sub(1) {
                Some(outer) => depth = outer,
                None => return at,
            },
            _ => {}
        }
    }
    code.len()
}

/// The names `pattern` binds: its identifiers but a keyword, `_`, a
/// capitalized type or variant and a path's segment (`crate::`).
fn bound_names(pattern: &[char]) -> Vec<String> {
    let text: String = pattern.iter().collect();
    idents(pattern)
        .into_iter()
        .filter(|word| {
            !["mut", "ref", "_"].contains(&word.as_str())
                && word.starts_with(|c: char| c.is_lowercase() || c == '_')
                && !text.contains(&format!("{word}::"))
        })
        .collect()
}

/// A `let`'s pattern, its type cut off: what comes before its first `:`
/// outside brackets that isn't half of a `::`.
fn pattern_of(rest: &[char]) -> &[char] {
    let mut depth = 0usize;
    for (at, &c) in rest.iter().enumerate() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ':' if depth == 0
                && rest.get(at + 1) != Some(&':')
                && (at == 0 || rest[at - 1] != ':') =>
            {
                return &rest[..at];
            }
            _ => {}
        }
    }
    rest
}

/// The parts of the tuple `code` holds, its brackets around it all; `None`
/// for anything else.
fn tuple_parts(code: &[char]) -> Option<Vec<&[char]>> {
    let start = code.iter().position(|c| !c.is_whitespace())?;
    let end = code.iter().rposition(|c| !c.is_whitespace())?;
    if code[start] != '(' || closing(code, start) != Some(end) {
        return None;
    }
    let mut parts = Vec::new();
    let (mut depth, mut from) = (0usize, start + 1);
    for (at, &c) in code.iter().enumerate().take(end).skip(start + 1) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&code[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&code[from..end]);
    parts.retain(|part| part.iter().any(|c| !c.is_whitespace()));
    Some(parts)
}

/// Whether `code` reads a name spyc didn't write outside a cleaner's call:
/// a [`SOURCES`] read, or one of `names`.
fn reads_a_name(code: &[char], names: &[String]) -> bool {
    !raw_reads(code).is_empty()
        || words(code)
            .iter()
            .any(|(at, word)| names.contains(word) && !cleaned(code, *at))
}

/// Whether the `let` at `at` is a condition's (`if let`, `while let`,
/// `&& let`) rather than a statement.
fn in_condition(code: &[char], at: usize) -> bool {
    let end = code[..at]
        .iter()
        .rposition(|c| !c.is_whitespace())
        .map_or(0, |last| last + 1);
    let start = code[..end]
        .iter()
        .rposition(|&c| !ident(c))
        .map_or(0, |before| before + 1);
    let word: String = code[start..end].iter().collect();
    word == "if" || word == "while" || code[..end].ends_with(&['&', '&'])
}

/// The names the `let` at `at` binds from a name spyc didn't write: a plain
/// name, or a tuple's names, each matched to its own part of the tuples the
/// value builds, or all of them when it builds none; another pattern's
/// (`Some(title)`, `TabInfo { label, .. }`) all of them, else a struct
/// pattern's fields named for one ([`NAMED_PARAMS`]). A condition's `let`
/// ends where its block opens.
fn let_binds(code: &[char], at: usize, names: &[String]) -> Vec<String> {
    let rest = &code[at + 4..];
    let Some(eq) = rest.iter().position(|&c| c == '=' || c == ';') else {
        return Vec::new();
    };
    if rest[eq] != '=' {
        return Vec::new();
    }
    let pattern: String = pattern_of(&rest[..eq]).iter().collect();
    let pattern: Vec<char> = pattern
        .trim()
        .trim_start_matches("mut ")
        .trim()
        .chars()
        .collect();
    let init = &rest[eq + 1..];
    let init = &init[..expression_end(init, in_condition(code, at))];
    if !pattern.is_empty() && pattern.iter().all(|&c| ident(c)) {
        return if reads_a_name(init, names) {
            vec![pattern.iter().collect()]
        } else {
            Vec::new()
        };
    }
    let Some(parts) = tuple_parts(&pattern) else {
        let bound = bound_names(&pattern);
        return if reads_a_name(init, names) {
            bound
        } else if pattern.contains(&'{') {
            bound
                .into_iter()
                .filter(|name| NAMED_PARAMS.contains(&name.as_str()))
                .collect()
        } else {
            Vec::new()
        };
    };
    let values = match tuple_parts(init) {
        Some(whole) if whole.len() == parts.len() => vec![whole],
        _ => tuples_of(init, parts.len()),
    };
    if values.is_empty() {
        return if reads_a_name(init, names) {
            bound_names(&pattern)
        } else {
            Vec::new()
        };
    }
    parts
        .iter()
        .enumerate()
        .filter(|(i, _)| values.iter().any(|value| reads_a_name(value[*i], names)))
        .flat_map(|(_, part)| bound_names(part))
        .collect()
}

/// The tuples of `arity` parts `code` builds, as a block's or a branch's
/// value (`{ …; (a, b) }`, `=> (a, b)`): each bracket not opening a call's
/// arguments.
fn tuples_of(code: &[char], arity: usize) -> Vec<Vec<&[char]>> {
    let mut found = Vec::new();
    for (at, &c) in code.iter().enumerate() {
        if c != '(' {
            continue;
        }
        let before = code[..at].iter().rposition(|c| !c.is_whitespace());
        let builds = before.is_none_or(|p| {
            "=,;{}([|".contains(code[p]) || (code[p] == '>' && p > 0 && code[p - 1] == '=')
        });
        if builds
            && let Some(close) = closing(code, at)
            && let Some(parts) = tuple_parts(&code[at..=close])
            && parts.len() == arity
        {
            found.push(parts);
        }
    }
    found
}

/// The names the `for` loop at `at` binds from a name spyc didn't write:
/// each its pattern binds when it iterates over such a name, else those
/// named for one ([`NAMED_PARAMS`]).
fn for_binds(code: &[char], at: usize, names: &[String]) -> Vec<String> {
    let rest = &code[at + 4..];
    let mut depth = 0usize;
    let mut split = None;
    for (i, &c) in rest.iter().enumerate() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => match depth.checked_sub(1) {
                Some(outer) => depth = outer,
                None => break,
            },
            ';' => break,
            'i' if depth == 0
                && i > 0
                && !ident(rest[i - 1])
                && rest.get(i + 1) == Some(&'n')
                && rest.get(i + 2).is_some_and(|&c| !ident(c)) =>
            {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let Some(split) = split else {
        return Vec::new();
    };
    let bound = bound_names(&rest[..split]);
    let iterated = &rest[split + 2..];
    if reads_a_name(&iterated[..expression_end(iterated, true)], names) {
        bound
    } else {
        bound
            .into_iter()
            .filter(|name| NAMED_PARAMS.contains(&name.as_str()))
            .collect()
    }
}

/// The names in `code` (a function, up to a call) that hold a name spyc
/// didn't write: its parameters named for one, and each name a `let` or a
/// `for` loop binds from one or one is appended to, in order.
fn tainted(code: &[char]) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(open) = code.iter().position(|&c| c == '(')
        && let Some(close) = closing(code, open)
    {
        let params = &code[open..close];
        for (at, word) in words(params) {
            let typed = params[at + word.chars().count()..]
                .iter()
                .find(|c| !c.is_whitespace())
                == Some(&':');
            if typed && NAMED_PARAMS.contains(&word.as_str()) {
                names.push(word);
            }
        }
    }
    let mut binds: Vec<(usize, Bind)> = find_all(code, "let ")
        .into_iter()
        .map(|at| (at, Bind::Let))
        .chain(find_all(code, "for ").into_iter().map(|at| (at, Bind::For)))
        .filter(|&(at, _)| at == 0 || !ident(code[at - 1]))
        .chain(APPENDS.iter().flat_map(|append| {
            find_all(code, append)
                .into_iter()
                .map(|at| (at, Bind::Append))
        }))
        .collect();
    binds.sort_unstable_by_key(|&(at, _)| at);
    for (at, bind) in binds {
        let bound = match bind {
            Bind::Let => let_binds(code, at, &names),
            Bind::For => for_binds(code, at, &names),
            Bind::Append => append_binds(code, at, &names),
        };
        names.extend(bound);
    }
    names
}

/// How a name comes to hold another: bound by a `let` or a `for` loop, or
/// appended to ([`APPENDS`]).
#[derive(Clone, Copy)]
enum Bind {
    Let,
    For,
    Append,
}

/// What appends text to the name before it: `shown.push_str(&label)`,
/// `shown += &label`.
const APPENDS: &[&str] = &[".push_str(", ".push(", "+="];

/// The name the append at `at` ([`APPENDS`]) gives a name spyc didn't
/// write: its receiver, when what it appends reads one.
fn append_binds(code: &[char], at: usize, names: &[String]) -> Vec<String> {
    let end = code[..at]
        .iter()
        .rposition(|c| !c.is_whitespace())
        .map_or(0, |last| last + 1);
    let start = code[..end]
        .iter()
        .rposition(|&c| !ident(c))
        .map_or(0, |before| before + 1);
    if start == end || (start > 0 && code[start - 1] == '.') {
        return Vec::new();
    }
    let appended = if code[at] == '+' {
        let rest = &code[at + 2..];
        &rest[..expression_end(rest, false)]
    } else {
        let open = at + code[at..].iter().position(|&c| c == '(').unwrap_or(0);
        match closing(code, open) {
            Some(close) => &code[open..=close],
            None => return Vec::new(),
        }
    };
    if reads_a_name(appended, names) {
        vec![code[start..end].iter().collect()]
    } else {
        Vec::new()
    }
}

/// The tainted names `args` uses outside a cleaner's call: a bare word, or
/// a capture (`{name}`, `{name:?}`) in a literal.
fn used(args_code: &[char], args_text: &[char], names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = words(args_code)
        .into_iter()
        .filter(|(at, word)| names.contains(word) && !cleaned(args_code, *at))
        .map(|(_, word)| word)
        .collect();
    let text: String = args_text.iter().collect();
    for name in names {
        for capture in [format!("{{{name}}}"), format!("{{{name}:")] {
            if text.contains(&capture) && !text.contains(&format!("{{{capture}")) {
                out.push(name.clone());
            }
        }
    }
    out
}

/// Where `at` falls in `code`: the start of the function holding it.
pub fn function_start(code: &[char], at: usize) -> usize {
    find_all(&code[..at], "fn ")
        .into_iter()
        .rfind(|&start| start == 0 || !ident(code[start - 1]))
        .unwrap_or(0)
}

/// A text call that shows a name spyc didn't write uncleaned: the call, its
/// arguments as written, and the reads and names it shows.
struct RawShow {
    sink: &'static str,
    shown: String,
    raw: Vec<&'static str>,
    names: Vec<String>,
}

/// How many text calls `code` makes (`text` the same with its literals),
/// and each that shows a name spyc didn't write outside a cleaner's call.
fn raw_shows(code: &[char], text: &[char]) -> (usize, Vec<RawShow>) {
    let mut checked = 0;
    let mut found = Vec::new();
    for sink in SINKS {
        for at in find_all(code, sink) {
            if !sink.starts_with(['.', 'P', 'j']) && at > 0 && ident(code[at - 1]) {
                continue;
            }
            let open = at + sink.chars().count() - 1;
            let Some(close) = closing(code, open) else {
                continue;
            };
            checked += 1;
            let args_code = &code[open..=close];
            let args_text = &text[open..=close];
            let start = function_start(code, at);
            let names = tainted(&code[start..at]);
            let raw = raw_reads(args_code);
            let names = used(args_code, args_text, &names);
            if raw.is_empty() && names.is_empty() {
                continue;
            }
            found.push(RawShow {
                sink,
                shown: args_text.iter().collect(),
                raw,
                names,
            });
        }
    }
    (checked, found)
}

#[test]
fn no_text_spyc_builds_shows_a_name_it_didnt_write_uncleaned() {
    let files = sources();
    let mut checked = 0;
    let mut offenders = Vec::new();
    let mut excused = vec![false; SHOWN_RAW.len()];
    for file in &files {
        let (calls, found) = raw_shows(&file.code, &file.text);
        checked += calls;
        for show in found {
            if let Some(i) = SHOWN_RAW
                .iter()
                .position(|(path, piece, _)| *path == file.path && show.shown.contains(piece))
            {
                excused[i] = true;
                continue;
            }
            let shown: String = show.shown.split_whitespace().collect::<Vec<_>>().join(" ");
            offenders.push(format!(
                "{}: {}{} shows {:?} {:?} uncleaned",
                file.path,
                show.sink,
                shown.chars().take(90).collect::<String>(),
                show.raw,
                show.names
            ));
        }
    }
    assert!(
        files.len() > 150 && checked > 1000,
        "premise: the scan found {} files and {checked} text calls",
        files.len()
    );
    let stale: Vec<_> = SHOWN_RAW
        .iter()
        .zip(&excused)
        .filter(|(_, used)| !**used)
        .map(|((path, piece, _), _)| format!("{path}: {piece}"))
        .collect();
    assert!(
        stale.is_empty(),
        "SHOWN_RAW names calls that are gone: {stale:?}"
    );
    assert!(
        offenders.is_empty(),
        "a name spyc didn't write reaches the screen without spyc_jar::clean (#1868):\n{}",
        offenders.join("\n")
    );
}

/// Every identifier in `code`, a field's and a path's tail included.
fn idents(code: &[char]) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < code.len() {
        if ident(code[at]) && (at == 0 || !ident(code[at - 1])) {
            let end = (at..code.len())
                .find(|&i| !ident(code[i]))
                .unwrap_or(code.len());
            out.push(code[at..end].iter().collect());
            at = end;
        } else {
            at += 1;
        }
    }
    out
}

/// Whether `code` reads a path: a [`PATH_READS`] call, an identifier a
/// [`PATH_WORDS`] part names, or one of `names`.
fn reads_a_path(code: &[char], names: &[String]) -> bool {
    let text: String = code.iter().collect();
    PATH_READS.iter().any(|read| text.contains(read))
        || idents(code).iter().any(|word| {
            names.contains(word) || word.split('_').any(|part| PATH_WORDS.contains(&part))
        })
}

/// The names in `code` (a function, up to a call) a plain `let` binds from
/// a path.
fn path_names(code: &[char]) -> Vec<String> {
    let mut names = Vec::new();
    for at in find_all(code, "let ") {
        if at > 0 && ident(code[at - 1]) {
            continue;
        }
        let rest = &code[at + 4..];
        let Some(eq) = rest.iter().position(|&c| c == '=' || c == ';') else {
            continue;
        };
        let pattern: String = rest[..eq].iter().collect();
        let name = pattern
            .trim_start_matches("mut ")
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if rest[eq] != '=' || name.is_empty() || !name.chars().all(ident) {
            continue;
        }
        let init = &rest[eq + 1..];
        let end = init.iter().position(|&c| c == ';').unwrap_or(init.len());
        if reads_a_path(&init[..end], &names) {
            names.push(name);
        }
    }
    names
}

/// The end-cutting cleaners' calls in `code`, and each one that takes a
/// path; and each `use` that imports a cleaner by name, whose calls (under
/// any name) this rule couldn't find.
fn path_cut_offenders(code: &[char]) -> (usize, Vec<String>) {
    let mut end_cuts = 0;
    let mut offenders = Vec::new();
    for at in find_all(code, "use ") {
        if at > 0 && ident(code[at - 1]) {
            continue;
        }
        let end = code[at..]
            .iter()
            .position(|&c| c == ';')
            .map_or(code.len(), |n| at + n);
        let statement: String = code[at..end].iter().collect();
        if statement.contains("clean::") {
            offenders.push(statement.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    for cleaner in [
        "clean::shown(",
        "clean::shown_joined(",
        "clean::shown_name(",
        "clean::shown_name_joined(",
    ] {
        for at in find_all(code, cleaner) {
            let open = at + cleaner.chars().count() - 1;
            let Some(close) = closing(code, open) else {
                continue;
            };
            end_cuts += 1;
            let names = path_names(&code[function_start(code, at)..at]);
            if reads_a_path(&code[open..=close], &names) {
                let args: String = code[open..=close].iter().collect();
                let args = args.split_whitespace().collect::<Vec<_>>().join(" ");
                offenders.push(format!("{cleaner}{args}"));
            }
        }
    }
    (end_cuts, offenders)
}

/// Rule 2 reads each shape a name takes on its way to a text call.
#[test]
fn rule_two_reads_every_shape_of_a_name() {
    let offenders = |snippet: &str| {
        let code: Vec<char> = crate::guard_support::code_only(snippet).chars().collect();
        let text: Vec<char> = snippet.chars().collect();
        raw_shows(&code, &text).1.len()
    };
    let missed: Vec<&str> = [
        "fn f(info: &Info) -> String { let (shown, _n) = (info.label.clone(), 0); format!(\"tab '{shown}'\") }",
        "fn f(t: &Tabs) -> String { let (label, id) = { let info = t.get(); (info.label.clone(), info.id.clone()) }; format!(\"can't detach tab {label}: {id}\") }",
        "fn f(label: &str) -> String { format!(\"set for pane ({label})\") }",
        "fn f(info: &Info) { crate::stderr_capture::say(format_args!(\"{}\", info.label)); }",
        "fn f(info: &Info) { crate::stderr_capture::say(&info.label); }",
        "fn f(exited: Vec<(String, String)>) { for (_, label) in exited { let _ = format!(\"tab ended: {label}\"); } }",
        "fn f(tabs: &[Tab]) { for (id, name) in tabs.iter().map(|t| (t.id, t.info.label.clone())) { let _ = format!(\"{id} {name}\"); } }",
        "fn f(c: &Claim) -> String { format!(\"[{}] {}\", c.id, c.owner_label) }",
        "fn f(v: &V) -> String { let (name, n) = if v.ok { (v.info.label.clone(), 1) } else { (String::new(), 0) }; format!(\"{name} {n}\") }",
        "fn f(info: &Info) -> String { let label = info.label.as_given().to_owned(); let mut shown = String::new(); shown.push_str(&label); format!(\"tab '{shown}'\") }",
        "fn f(info: &Info) -> String { let tab_info = info; format!(\"{}\", tab_info.label.as_given()) }",
        // Split, so clippy doesn't read the snippet's `{:?}` as a format string.
        concat!(
            "fn f(info: &Info) -> String { let tab_info = info; format!(\"{",
            ":?}\", tab_info.label) }"
        ),
        "fn f(info: &Info) -> String { let TabInfo { label, .. } = info; format!(\"{}\", label.as_given()) }",
        "fn f(info: &Info) -> String { let TabInfo { label, .. } = info; format!(\"{label:?}\") }",
    ]
    .into_iter()
    .filter(|snippet| offenders(snippet) == 0)
    .collect();
    assert!(missed.is_empty(), "missed:\n{}", missed.join("\n"));
    for snippet in [
        "fn f(info: &Info) -> String { let (shown, _n) = (info.shown_label(), 0); format!(\"tab '{shown}'\") }",
        "fn f(info: &Info) -> String { let (shown, kept) = (info.shown_label(), info.label.clone()); format!(\"tab '{shown}'\") }",
        "fn f(label: &str) -> String { format!(\"({})\", crate::pane::tabs::shown_label(label)) }",
        "fn f(exited: Vec<(String, String, String)>) { for (id, label, mark) in exited { let _ = format!(\"{id}: {} [{mark}]\", shown_label(&label)); } }",
        "fn f(landed: Vec<Moved>) { for Moved { shown, name } in landed { let _ = format!(\"{shown} runs on as {name}\"); } }",
        "fn f(c: &Claim) -> String { format!(\"{}\", crate::pane::tabs::shown_label(&c.owner_label)) }",
        "fn f(v: &V) -> String { let (path, n) = if v.ok { (v.path.clone(), 1) } else { let title = v.title.clone(); (v.tmp.clone(), title.len()) }; format!(\"{path} {n}\") }",
        "fn f(info: &Info) -> String { let label = info.label.as_given().to_owned(); let mut shown = String::new(); shown.push_str(&shown_label(&label)); format!(\"tab '{shown}'\") }",
        "fn f(info: &Info) -> String { let tab_info = info; format!(\"{}\", tab_info.shown_label()) }",
        "fn f(info: &Info) -> String { let TabInfo { label, .. } = info; format!(\"{}\", shown_label(label.as_given())) }",
        "fn f(info: &Info) -> String { let Moved { shown, at } = info.moved(); format!(\"{shown} at {at}\") }",
    ] {
        assert_eq!(offenders(snippet), 0, "read as raw: {snippet}");
    }
}

/// Rule 3 reads each shape a path takes on its way to a cleaner.
#[test]
fn rule_three_reads_every_shape_of_a_path() {
    let offenders = |snippet: &str| {
        let code: Vec<char> = crate::guard_support::code_only(snippet).chars().collect();
        path_cut_offenders(&code).1
    };
    for snippet in [
        "fn f(o: &O) -> String { spyc_jar::clean::shown_name(&o.dir) }",
        "fn f(s: &Path) -> String { spyc_jar::clean::shown(&s.to_string_lossy(), 60) }",
        "use spyc_jar::clean::shown_name as name_of;\nfn f(p: &Path) -> String { name_of(&p.display().to_string()) }",
        "fn f(p: &Path) -> String { let s = p.display().to_string(); spyc_jar::clean::shown_name(&s) }",
    ] {
        assert!(!offenders(snippet).is_empty(), "missed: {snippet}");
    }
    for snippet in [
        "fn f(p: &Path) -> String { spyc_jar::clean::shown_path(&p.display().to_string(), 60) }",
        "fn f(o: &O) -> String { spyc_jar::clean::shown_name(&o.label) }",
    ] {
        assert!(offenders(snippet).is_empty(), "read as a path: {snippet}");
    }
}

/// A path is shown by its end (#1868): no end-cutting cleaner takes one.
#[test]
fn a_path_is_cut_so_its_end_shows() {
    let files = sources();
    let (mut end_cuts, mut path_cuts) = (0, 0);
    let mut offenders = Vec::new();
    for file in &files {
        path_cuts += find_all(&file.code, "clean::shown_path(").len();
        let (cuts, found) = path_cut_offenders(&file.code);
        end_cuts += cuts;
        offenders.extend(found.into_iter().map(|o| format!("{}: {o}", file.path)));
    }
    assert!(
        end_cuts > 20 && path_cuts >= 2,
        "premise: the scan found {end_cuts} end cuts and {path_cuts} path cuts"
    );
    assert!(
        offenders.is_empty(),
        "a path is cut at its end, losing its last component (#1868):\n{}",
        offenders.join("\n")
    );
}
