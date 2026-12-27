//! Shared helper for the source-scanning guard tests.
//!
//! Several guards assert a policy over *production* source only — test fixtures
//! legitimately do things production must not (spawn `git`, write state
//! non-atomically, poke `state.left`). Each one therefore needs to know which
//! part of a file is production.
//!
//! They each used to answer that with `src.split("#[cfg(test)]").next()`, which
//! is wrong twice over:
//!
//! 1. A **comment merely mentioning** the attribute truncates the scan. Under
//!    that heuristic `src/app/render/mod.rs` reads as 22 production lines when
//!    it has 827 — line 23 is the prose "`#[cfg(test)]` modules below opt back
//!    out". Everything after is unscanned.
//! 2. A `#[cfg(test)]` item **in the middle** of a file truncates the rest.
//!    `src/git/worktree.rs` declares `#[cfg(test)] pub mod test_support;` at
//!    line 128 of 1,329, so 90% of it went unscanned.
//!
//! Both failures are silent, and both fail *open* — the guard passes while
//! checking almost nothing, which reads as assurance while providing none.
//!
//! [`production_half`] instead removes `#[cfg(test)]`-guarded items and keeps
//! the rest. Where it can't confidently identify an item's extent it keeps the
//! code, biasing to false positives: a spurious offender is loud and gets
//! fixed, a missed one is the failure mode this replaces.

/// Source with `#[cfg(test)]`-guarded items removed.
///
/// Handles the two shapes that actually appear: `#[cfg(test)] mod name { … }`
/// (brace-matched and dropped) and `#[cfg(test)] mod name;` (line dropped). Any
/// other guarded item keeps its body — see the module note on biasing toward
/// false positives.
///
/// Only an attribute that *starts* a line (ignoring indentation) counts, so
/// prose mentioning it in a comment is inert. The attribute and the braces that
/// end a module are read in [`code_only`]'s copy of the file, so a `"}"`, a
/// `'{'` or a comment's brace is text, not code (#1462).
pub fn production_half(src: &str) -> String {
    let code = code_only(src);
    let lines: Vec<&str> = code.split('\n').collect();
    let original: Vec<&str> = src.split('\n').collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim_start().starts_with("#[cfg(test)]") {
            // Find the item this attribute guards, skipping blank lines and
            // any further attributes stacked on it.
            let mut j = i + 1;
            while j < lines.len() {
                let t = lines[j].trim_start();
                if t.is_empty() || t.starts_with("#[") {
                    j += 1;
                } else {
                    break;
                }
            }
            if j < lines.len() {
                let item = lines[j].trim_start();
                let is_mod_decl = item.starts_with("mod ") || item.starts_with("pub mod ");
                if is_mod_decl && item.ends_with(';') {
                    i = j + 1; // `#[cfg(test)] mod name;`
                    continue;
                }
                if is_mod_decl && item.contains('{') {
                    // Brace-match the module body and drop the whole block.
                    let mut depth = 0i32;
                    let mut k = j;
                    loop {
                        depth += i32::try_from(lines[k].matches('{').count()).unwrap_or(0);
                        depth -= i32::try_from(lines[k].matches('}').count()).unwrap_or(0);
                        k += 1;
                        if depth <= 0 || k >= lines.len() {
                            break;
                        }
                    }
                    i = k;
                    continue;
                }
            }
            // Unrecognized guarded item — drop only the attribute line and keep
            // scanning its body. Conservative on purpose.
            i += 1;
            continue;
        }
        out.push(original[i]);
        i += 1;
    }
    out.join("\n")
}

/// One comment or literal of a file, by char index: `from..to` all of it,
/// and for a string or a raw string the chars between its quotes.
struct Span {
    from: usize,
    to: usize,
    inner: Option<(usize, usize)>,
}

/// Every comment, string, raw string and char literal of `chars`, in order.
fn spans(chars: &[char]) -> Vec<Span> {
    let ident = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let next = chars.get(i + 1).copied();
        let start = i;
        let mut inner = None;
        match chars[i] {
            '/' if next == Some('/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                let mut depth = 0;
                while i < chars.len() {
                    if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                        depth += 1;
                        i += 2;
                    } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            // A raw string: `r"…"`, `r#"…"#`, and with `b` or `c` before it.
            'r' if !ident(start.checked_sub(1).and_then(|p| chars.get(p)))
                || (start >= 1
                    && matches!(chars[start - 1], 'b' | 'c')
                    && !ident(start.checked_sub(2).and_then(|p| chars.get(p)))) =>
            {
                let mut j = i + 1;
                while chars.get(j) == Some(&'#') {
                    j += 1;
                }
                if chars.get(j) != Some(&'"') {
                    i += 1;
                    continue;
                }
                let hashes = j - i - 1;
                j += 1;
                let open = j;
                while j < chars.len() {
                    if chars[j] == '"' && (1..=hashes).all(|h| chars.get(j + h) == Some(&'#')) {
                        inner = Some((open, j));
                        j += 1 + hashes;
                        break;
                    }
                    j += 1;
                }
                i = j;
            }
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    i += if chars[i] == '\\' { 2 } else { 1 };
                }
                inner = Some((start + 1, i.min(chars.len())));
                i += 1;
            }
            // A char literal, not a lifetime: an escape, or one char and a quote.
            '\'' if next == Some('\\') => {
                i += 3;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '\'' if chars.get(i + 2) == Some(&'\'') => i += 3,
            _ => {
                i += 1;
                continue;
            }
        }
        found.push(Span {
            from: start,
            to: i.min(chars.len()),
            inner,
        });
    }
    found
}

/// `src` with the contents of every comment, string, raw string and char
/// literal blanked, each char a space and each line where it was: what is
/// left is code, line for line.
pub fn code_only(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = chars.clone();
    for span in spans(&chars) {
        for c in &mut out[span.from..span.to] {
            if *c != '\n' {
                *c = ' ';
            }
        }
    }
    out.into_iter().collect()
}

/// `src` with the contents of every comment blanked, each char a space and
/// each line where it was; its literals kept.
pub fn without_comments(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = chars.clone();
    for span in spans(&chars) {
        if span.inner.is_some() || chars[span.from] != '/' {
            continue;
        }
        for c in &mut out[span.from..span.to] {
            if *c != '\n' {
                *c = ' ';
            }
        }
    }
    out.into_iter().collect()
}

/// Every comment line of `src`: its 1-based line and its text from the
/// comment's start (a block comment's later lines whole).
pub fn comment_lines(src: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = src.chars().collect();
    let (mut line, mut counted) = (1, 0);
    let mut found = Vec::new();
    for span in spans(&chars) {
        line += chars[counted..span.from]
            .iter()
            .filter(|c| **c == '\n')
            .count();
        counted = span.from;
        if span.inner.is_some() || chars[span.from] != '/' {
            continue;
        }
        let text: String = chars[span.from..span.to].iter().collect();
        found.extend((line..).zip(text.split('\n').map(str::to_string)));
    }
    found
}

/// Every string and raw string literal in `src`, outside comments: the
/// 1-based line it starts on, and its text as source spells it, escapes
/// and all.
pub fn string_literals(src: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = src.chars().collect();
    let (mut line, mut counted) = (1, 0);
    let mut found = Vec::new();
    for span in spans(&chars) {
        line += chars[counted..span.from]
            .iter()
            .filter(|c| **c == '\n')
            .count();
        counted = span.from;
        if let Some((from, to)) = span.inner {
            found.push((line, chars[from..to].iter().collect()));
        }
    }
    found
}

/// Whether a line's `#[cfg(…)]` (or a file's `#![cfg(…)]`) compiles its item
/// only under test: `test`, or an `all(…)` with `test` among its terms. An
/// `any(…)` with `test` in it compiles outside tests too, so it isn't one.
pub fn cfg_is_test(line: &str) -> bool {
    let Some(at) = ["#[cfg(", "#![cfg("]
        .iter()
        .find_map(|open| line.find(open).map(|at| at + open.len()))
    else {
        return false;
    };
    let inner = &line[at..];
    let inner = &inner[..inner.rfind(")]").unwrap_or(inner.len())];
    let inner = inner.trim();
    if inner == "test" {
        return true;
    }
    inner
        .strip_prefix("all(")
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(|terms| top_level_terms(terms).any(|t| t.trim() == "test"))
}

/// `text` split at its commas outside any brackets.
fn top_level_terms(text: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0i32;
    let mut from = 0;
    let mut terms = Vec::new();
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                terms.push(&text[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    terms.push(&text[from..]);
    terms.into_iter()
}

/// The lines of each item of `src` compiled only under test ([`cfg_is_test`])
/// that has a body, and of each `#[test]` function: a `mod`, `fn` or `impl`,
/// from its attribute to its closing brace. A declaration (`#[cfg(test)] mod name;`) has no body here;
/// [`test_module_files`] finds its file. Braces are read in [`code_only`]'s
/// copy, so a brace in a string or comment is text.
pub fn test_spans(src: &str) -> Vec<std::ops::Range<usize>> {
    let code = code_only(src);
    let lines: Vec<&str> = code.split('\n').collect();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start();
        if line.starts_with("#[") && (cfg_is_test(line) || line.starts_with("#[test]")) {
            let rest = line[line.find(']').map_or(line.len(), |e| e + 1)..].trim();
            let mut item = i;
            if rest.is_empty() {
                item += 1;
                while lines.get(item).is_some_and(|l| {
                    let t = l.trim_start();
                    t.is_empty() || t.starts_with("#[")
                }) {
                    item += 1;
                }
            }
            if let Some(end) = item_end(&lines, item) {
                spans.push(i..end);
                i = end;
                continue;
            }
        }
        i += 1;
    }
    spans
}

/// The line after the body of the item starting at `first`, or `None` when
/// it has no body: a declaration, ending at a `;` before any brace, or a field
/// or variant, ending at a `,` or its enclosing `}`. A body never closed runs
/// to the end of the file.
fn item_end(lines: &[&str], first: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut opened = false;
    for (k, line) in lines.iter().enumerate().skip(first) {
        for c in line.chars() {
            match c {
                '{' => {
                    depth += 1;
                    opened = true;
                }
                '}' => depth -= 1,
                ';' if !opened => return None,
                _ => {}
            }
            if !opened && depth < 0 {
                return None;
            }
        }
        if opened && depth <= 0 {
            return Some(k + 1);
        }
        if !opened && line.trim_end().ends_with(',') {
            return None;
        }
    }
    Some(lines.len())
}

/// Every file of `sources` (repo-relative path, contents) that is compiled
/// only under test because of where it is declared or how it opens: a `mod
/// name;` under a test cfg ([`cfg_is_test`]), a file opening with
/// `#![cfg(test)]`, and every module a file found so declares.
/// `is_test_file` names the files already known to be test code (a guard's
/// naming convention); their modules are found too. A declaration that
/// resolves to no file of `sources` panics, since its file would otherwise go
/// unchecked.
pub fn test_module_files(
    sources: &[(String, String)],
    is_test_file: impl Fn(&str) -> bool,
) -> std::collections::BTreeSet<String> {
    let known: std::collections::HashSet<&str> = sources.iter().map(|(p, _)| p.as_str()).collect();
    let mut found = std::collections::BTreeSet::new();
    loop {
        let before = found.len();
        for (path, src) in sources {
            if is_test_only_file(src) {
                found.insert(path.clone());
            }
            let whole = is_test_file(path) || found.contains(path);
            for (name, explicit, gated) in module_declarations(src) {
                if !(whole || gated) {
                    continue;
                }
                match module_file(path, &name, explicit.as_deref(), &known) {
                    Some(file) => {
                        found.insert(file);
                    }
                    // An integration test's helper, included by a test here:
                    // every file under `tests/` is a test's, and some guards
                    // read `src` alone.
                    None if explicit.as_deref().is_some_and(|p| under_tests(path, p)) => {}
                    None => panic!("{path}: `mod {name};` names no file the guard read"),
                }
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Whether `src` opens with an inner `#![cfg(…)]` that makes it test-only.
fn is_test_only_file(src: &str) -> bool {
    code_only(src)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take_while(|l| l.starts_with("#!["))
        .any(cfg_is_test)
}

/// Each `mod name;` in `src`: its name, its `#[path]` if it has one, and
/// whether a test cfg gates it.
fn module_declarations(src: &str) -> Vec<(String, Option<String>, bool)> {
    let code = code_only(src);
    let code_lines: Vec<&str> = code.split('\n').collect();
    let raw_lines: Vec<&str> = src.split('\n').collect();
    let mut out = Vec::new();
    let mut attrs: Vec<usize> = Vec::new();
    for (i, line) in code_lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with("#[") {
            attrs.push(i);
            continue;
        }
        let decl = t
            .trim_start_matches("pub ")
            .trim_start_matches("pub(crate) ")
            .trim_start_matches("pub(super) ");
        if let Some(name) = decl.strip_prefix("mod ").and_then(|d| d.strip_suffix(';')) {
            let gated = attrs.iter().any(|a| cfg_is_test(code_lines[*a]));
            let explicit = attrs.iter().find_map(|a| {
                let raw = raw_lines[*a].trim();
                raw.strip_prefix("#[path = \"")
                    .and_then(|r| r.strip_suffix("\"]"))
                    .map(str::to_string)
            });
            out.push((name.trim().to_string(), explicit, gated));
        }
        if !t.is_empty() {
            attrs.clear();
        }
    }
    out
}

/// The file a `mod name;` in `declared_in` loads, among `known`.
fn module_file(
    declared_in: &str,
    name: &str,
    explicit: Option<&str>,
    known: &std::collections::HashSet<&str>,
) -> Option<String> {
    let file = std::path::Path::new(declared_in);
    let parent = file.parent().unwrap_or_else(|| std::path::Path::new(""));
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let owns_dir = matches!(stem, "mod" | "lib" | "main") || declared_in == "build.rs";
    let dir = if owns_dir {
        parent.to_path_buf()
    } else {
        parent.join(stem)
    };
    let candidates = explicit.map_or_else(
        || {
            vec![
                dir.join(format!("{name}.rs")),
                dir.join(name).join("mod.rs"),
            ]
        },
        |p| vec![parent.join(p)],
    );
    candidates.into_iter().find_map(|c| {
        let joined = without_dots(&c)?;
        known.contains(joined.as_str()).then_some(joined)
    })
}

/// `path` with its `.` and `..` worked out.
fn without_dots(path: &std::path::Path) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.to_str()?.split('/') {
        match part {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// Whether `#[path = "explicit"]` in the file `declared_in` names one under
/// `tests/`.
fn under_tests(declared_in: &str, explicit: &str) -> bool {
    let from = std::path::Path::new(declared_in).parent();
    from.and_then(|dir| without_dots(&dir.join(explicit)))
        .is_some_and(|file| file.starts_with("tests/"))
}

/// Every markdown file under `root`, as sorted repo-relative paths with `/`
/// separators, drawn from [`tracked_files`]; each guard drops whatever its own
/// policy exempts.
pub fn markdown_files(root: &std::path::Path) -> Vec<String> {
    repo_files(root, &["md"])
}

/// Every file under `root` with one of `extensions`, as [`markdown_files`]
/// lists markdown.
pub fn repo_files(root: &std::path::Path, extensions: &[&str]) -> Vec<String> {
    tracked_files(root)
        .iter()
        .filter(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| extensions.contains(&x))
        })
        .filter_map(|p| p.strip_prefix(root).ok())
        .map(|p| p.display().to_string().replace('\\', "/"))
        .collect()
}

/// Every file the repo at `root` holds, as sorted absolute paths: the index's
/// entries that exist on disk, so a staged new file counts and an untracked one
/// doesn't. An untracked file belongs to a tool or to the user (an agent's
/// memory directory, an editor's workspace file), and checking it fails a guard
/// on one machine that passes on every clean clone. With no `.git` at `root`
/// (a source tarball), or a repo with no index yet (one later `git init`ed),
/// it is every file a walk finds, build output and VCS metadata skipped, so a
/// guard there still checks everything. A `.git` that can't be opened, or an
/// index that can't be read, panics, as does finding nothing at all: the walk
/// would let untracked files through, and a guard handed an empty list would
/// pass while checking nothing.
pub fn tracked_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let walk = || {
        let mut found = Vec::new();
        walk_all(root, &mut found);
        found
    };
    // `try_index`, not `index_or_empty`: a repo with no index file must take
    // the walk, not yield an empty list.
    // `symlink_metadata`, not `exists`: a dangling `.git` symlink is broken
    // metadata to report, not an absent one to walk past.
    let no_git = std::fs::symlink_metadata(root.join(".git"))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let index = if no_git {
        None
    } else {
        gix::open(root)
            .unwrap_or_else(|e| panic!("{}: the git repo can't be opened: {e:#}", root.display()))
            .try_index()
            .unwrap_or_else(|e| panic!("{}: the git index can't be read: {e:#}", root.display()))
    };
    let mut out: Vec<std::path::PathBuf> = match index {
        Some(index) => index
            .entries()
            .iter()
            .map(|e| {
                let path = e.path(&index);
                root.join(gix::path::from_bstr(path).unwrap_or_else(|err| {
                    panic!(
                        "{}: index path {path} isn't a path here: {err:#}",
                        root.display()
                    )
                }))
            })
            .filter(|p| p.is_file())
            .collect(),
        None => walk(),
    };
    out.sort();
    out.dedup();
    assert!(
        !out.is_empty(),
        "no files under {} — a guard would check nothing",
        root.display()
    );
    out
}

/// Every repo-relative, `/`-separated path a link may point at: each of
/// [`tracked_files`], each directory holding one, and the root itself (`""`),
/// so a link into an untracked file fails here as it does in a clean clone.
pub fn tracked_paths(root: &std::path::Path) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::from([String::new()]);
    for file in tracked_files(root) {
        let Ok(rel) = file.strip_prefix(root) else {
            continue;
        };
        let mut path = rel.display().to_string().replace('\\', "/");
        loop {
            if !out.insert(path.clone()) {
                break;
            }
            match path.rfind('/') {
                Some(i) => path.truncate(i),
                None => break,
            }
        }
    }
    out
}

fn walk_all(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".cache"];
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if !SKIP_DIRS.contains(&name) {
                walk_all(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cfg_is_test, production_half, repo_files, test_module_files, test_spans, tracked_files,
        tracked_paths,
    };

    #[test]
    fn a_test_cfg_is_test_alone_or_all_with_test() {
        assert!(cfg_is_test("#[cfg(test)]"));
        assert!(cfg_is_test("    #[cfg(all(test, target_os = \"linux\"))]"));
        assert!(cfg_is_test("#[cfg(all(unix, test))] mod x;"));
        assert!(!cfg_is_test("#[cfg(any(test, target_os = \"linux\"))]"));
        assert!(!cfg_is_test("#[cfg(not(test))]"));
        assert!(!cfg_is_test("#[cfg(all(not(test), unix))]"));
        assert!(!cfg_is_test("#[cfg(feature = \"test\")]"));
    }

    #[test]
    fn a_test_span_runs_from_its_attribute_to_its_closing_brace() {
        let src = concat!(
            "fn production() {}\n",                   // 0
            "#[cfg(all(test, unix))]\n",              // 1
            "#[allow(dead_code)]\n",                  // 2
            "fn helper()\n",                          // 3
            "where\n",                                // 4
            "{\n",                                    // 5
            "    let s = \"}\";\n",                   // 6
            "}\n",                                    // 7
            "#[cfg(test)]\n",                         // 8
            "mod declared;\n",                        // 9
            "#[cfg(test)] mod tests { fn t() {} }\n", // 10
            "struct S {\n",                           // 11
            "    #[cfg(test)]\n",                     // 12
            "    seen: u32,\n",                       // 13
            "    #[cfg(test)]\n",                     // 14
            "    last: u32\n",                        // 15
            "}\n",                                    // 16
            "#[test]\n",                              // 17
            "fn bare() {}\n",                         // 18
            "fn after() {}\n",                        // 19
        );
        assert_eq!(test_spans(src), [1..8, 10..11, 17..19]);
    }

    #[test]
    fn a_module_declared_or_opening_under_a_test_cfg_is_a_test_file_with_its_children() {
        let sources: Vec<(String, String)> = [
            ("src/lib.rs", "#[cfg(test)]\nmod helper;\nmod prod;\n#[cfg(all(test, unix))]\npub mod unix_only;\n"),
            ("src/helper.rs", "mod inner;\n"),
            ("src/helper/inner.rs", ""),
            ("src/prod.rs", "#[cfg(test)]\n#[path = \"../tests/shared.rs\"]\nmod shared;\n"),
            ("src/unix_only/mod.rs", ""),
            ("tests/shared.rs", ""),
            ("tests/it.rs", "mod support;\n"),
            ("tests/it/support.rs", ""),
            ("src/hidden.rs", "//! Test-only.\n#![cfg(test)]\nmod deeper;\n"),
            ("src/hidden/deeper.rs", ""),
            ("src/open.rs", "#![allow(dead_code)]\nmod plain;\n"),
            ("src/open/plain.rs", ""),
        ]
        .iter()
        .map(|(p, s)| ((*p).to_string(), (*s).to_string()))
        .collect();
        let found = test_module_files(&sources, |p| p.starts_with("tests/"));
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            [
                "src/helper.rs",
                "src/helper/inner.rs",
                "src/hidden.rs",
                "src/hidden/deeper.rs",
                "src/unix_only/mod.rs",
                "tests/it/support.rs",
                "tests/shared.rs",
            ]
        );
    }

    #[test]
    #[should_panic(expected = "names no file")]
    fn a_test_module_with_no_file_fails_the_guard() {
        let sources = vec![(
            "src/lib.rs".to_string(),
            "#[cfg(test)]\nmod gone;\n".to_string(),
        )];
        test_module_files(&sources, |_| false);
    }
    use crate::git::test_support::run_git;

    #[test]
    fn a_comment_mentioning_the_attribute_does_not_truncate() {
        // The exact shape that blinded the old heuristic (render/mod.rs:23).
        let src = concat!(
            "// `#[cfg(test)]",
            "` modules below opt back out.\n",
            "fn production() { OFFENDER }\n",
        );
        assert!(
            production_half(src).contains("OFFENDER"),
            "prose mentioning the attribute must not end the scan"
        );
    }

    #[test]
    fn a_midfile_test_mod_does_not_truncate_the_rest() {
        // The shape in git/worktree.rs: a cfg(test) mod declaration at line 128
        // of 1,329, with production continuing after it.
        let src = concat!(
            "fn before() {}\n",
            "#[cfg(test)]\n",
            "pub mod test_support;\n",
            "fn after() { OFFENDER }\n",
        );
        let prod = production_half(src);
        assert!(
            prod.contains("OFFENDER"),
            "production after a cfg(test) mod must still be scanned"
        );
        assert!(
            !prod.contains("test_support"),
            "the guarded declaration itself must be dropped"
        );
    }

    #[test]
    fn a_test_module_body_is_dropped() {
        let src = concat!(
            "fn production() {}\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    fn fixture() { FIXTURE_ONLY }\n",
            "}\n",
        );
        let prod = production_half(src);
        assert!(prod.contains("production"));
        assert!(
            !prod.contains("FIXTURE_ONLY"),
            "test bodies must not be scanned — fixtures may do what production may not"
        );
    }

    #[test]
    fn nested_braces_in_a_test_module_are_matched() {
        let src = concat!(
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    fn a() { if x { y(); } }\n",
            "}\n",
            "fn after() { OFFENDER }\n",
        );
        let prod = production_half(src);
        assert!(
            prod.contains("OFFENDER"),
            "brace matching must find the real end of the module"
        );
    }

    /// Braces, and the attribute, inside a string, a char, a raw string or a
    /// comment are text, not code: a `"}"` in a test module doesn't end it,
    /// and a `"{"` doesn't swallow the production code after it (#1462).
    #[test]
    fn braces_and_the_attribute_in_literals_and_comments_are_not_code() {
        for (what, inside) in [
            ("a string", "let s = \"}\";"),
            ("a string", "let s = \"{\";"),
            ("an escaped quote", "let s = \"\\\" }\";"),
            ("a char", "let c = '}';"),
            ("a char", "let c = '{';"),
            ("a raw string", "let s = r#\"} \" {{\"#;"),
            ("a line comment", "// }"),
            ("a block comment", "/* { /* } */ */"),
        ] {
            let src = format!(
                "fn before() {{ BEFORE }}\n\
                 #[cfg(test)]\n\
                 mod tests {{\n\
                 \x20   fn fixture<'a>(x: &'a str) {{\n\
                 \x20       {inside}\n\
                 \x20       FIXTURE_ONLY\n\
                 \x20   }}\n\
                 }}\n\
                 fn after() {{ {inside} AFTER }}\n"
            );
            let prod = production_half(&src);
            assert!(
                prod.contains("BEFORE") && prod.contains("AFTER"),
                "{what}: production after the test module was swallowed:\n{prod}"
            );
            assert!(
                !prod.contains("FIXTURE_ONLY"),
                "{what}: the test module ended early:\n{prod}"
            );
        }
        // Production after a file's trailing test module is still read, a
        // `Duration` constant there among it.
        let src = concat!(
            "fn before() {}\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    #[test]\n",
            "    fn t() { assert!(true); }\n",
            "}\n",
            "\n",
            "const AFTER_THE_TESTS: Duration = Duration::from_secs(5);\n",
        );
        assert!(
            production_half(src).contains("AFTER_THE_TESTS"),
            "production after the trailing test module was dropped"
        );
        // An attribute starting a line of a string or a comment guards nothing.
        let src = concat!(
            "const DOC: &str = \"\n",
            "#[cfg(test)]\n",
            "mod tests { OFFENDER }\";\n",
            "/*\n",
            "#[cfg(test)]\n",
            "mod tests { OTHER }\n",
            "*/\n",
        );
        let prod = production_half(src);
        assert!(
            prod.contains("OFFENDER") && prod.contains("OTHER"),
            "an attribute inside a literal or a comment dropped code:\n{prod}"
        );
    }

    /// A guard reads what the repo holds: a committed file and a staged new
    /// one, never an untracked file a tool left in the checkout.
    #[test]
    fn a_guard_reads_tracked_and_staged_files_but_not_untracked_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run_git(root, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(root.join("committed.md"), "x\n").unwrap();
        run_git(root, &["add", "committed.md"]);
        run_git(
            root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "c",
            ],
        );
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/staged.md"), "x\n").unwrap();
        run_git(root, &["add", "docs/staged.md"]);
        std::fs::create_dir(root.join(".serena")).unwrap();
        std::fs::write(root.join(".serena/notes.md"), "x\n").unwrap();
        std::fs::write(root.join("untracked.md"), "x\n").unwrap();

        assert_eq!(
            repo_files(root, &["md"]),
            ["committed.md", "docs/staged.md"]
        );
    }

    /// Outside a git checkout there is no index to go by, so every file
    /// counts: the guard checks everything rather than nothing.
    #[test]
    fn outside_a_checkout_every_file_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("target")).unwrap();
        std::fs::write(root.join("target/built.md"), "x\n").unwrap();
        std::fs::write(root.join("a.md"), "x\n").unwrap();
        std::fs::write(root.join("b.rs"), "x\n").unwrap();

        assert_eq!(tracked_files(root), [root.join("a.md"), root.join("b.rs")]);
    }

    /// A repo with no index yet (a source tree `git init`ed, nothing added)
    /// has nothing to go by, so every file counts, as outside a checkout.
    #[test]
    fn a_repo_with_no_index_is_walked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run_git(root, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(root.join("a.md"), "x\n").unwrap();

        assert_eq!(tracked_files(root), [root.join("a.md")]);
    }

    /// Nothing to check is a broken walk, not a pass.
    #[test]
    #[should_panic(expected = "a guard would check nothing")]
    fn finding_no_files_panics() {
        let tmp = tempfile::tempdir().unwrap();
        tracked_files(tmp.path());
    }

    /// A link may point at a tracked file or a directory holding one, never at
    /// a file the repo doesn't hold.
    #[test]
    fn a_link_target_counts_once_it_is_tracked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run_git(root, &["init", "-q", "--initial-branch=main"]);
        std::fs::create_dir_all(root.join("docs/features")).unwrap();
        std::fs::write(root.join("docs/features/pane.md"), "x\n").unwrap();
        run_git(root, &["add", "docs/features/pane.md"]);
        std::fs::write(root.join("untracked.md"), "x\n").unwrap();

        let paths = tracked_paths(root);
        for want in ["docs/features/pane.md", "docs/features", "docs"] {
            assert!(paths.contains(want), "{want} missing from {paths:?}");
        }
        assert!(!paths.contains("untracked.md"));
    }

    /// An index that is there but can't be read stops the guard: walking would
    /// let untracked files count as the repo's.
    #[test]
    #[should_panic(expected = "the git index can't be read")]
    fn an_unreadable_index_panics() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        run_git(root, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(root.join("a.md"), "x\n").unwrap();
        // Longer than a hash, so gix reads it and reports the mismatch.
        std::fs::write(root.join(".git/index"), "not an index ".repeat(8)).unwrap();
        tracked_files(root);
    }

    /// A `.git` that is there but won't open stops the guard too: walking
    /// would let untracked files count as the repo's.
    #[test]
    #[should_panic(expected = "the git repo can't be opened")]
    fn a_git_dir_that_wont_open_panics() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join(".git"), "gitdir: /nonexistent/spyc-guard-test\n").unwrap();
        std::fs::write(root.join("a.md"), "x\n").unwrap();
        tracked_files(root);
    }

    /// A `.git` symlink whose target is gone is broken metadata, not absent:
    /// the guard stops rather than walking.
    #[cfg(unix)]
    #[test]
    #[should_panic(expected = "the git repo can't be opened")]
    fn a_dangling_git_symlink_panics() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::os::unix::fs::symlink(root.join("gone"), root.join(".git")).unwrap();
        std::fs::write(root.join("a.md"), "x\n").unwrap();
        tracked_files(root);
    }
}
