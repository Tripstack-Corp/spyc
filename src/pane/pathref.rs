//! Extract file-path references from terminal output.
//!
//! When Claude (or any tool) prints paths like `src/app.rs:172` in the
//! pane, `gf` / `gF` need to find and parse them. This module scans
//! lines of text for path-like tokens and returns the best candidate.
//!
//! Recognized patterns:
//!   - `path/to/file.rs`
//!   - `path/to/file.rs:42`         (path:line)
//!   - `path/to/file.rs:42:5`       (path:line:col — col ignored)
//!   - `./relative/path`, `~/path`
//!   - Paths inside backticks, quotes, or after common prefixes
//!     (Reading, Editing, Created, →, etc.)
//!   - A path wrapped onto the next row(s), by the terminal or by the
//!     agent's own line wrapping
//!   - `is it notes.md?`: a file named `notes.md?`, or else `notes.md`

use std::path::{Path, PathBuf};

/// A path reference extracted from terminal output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRef {
    pub path: PathBuf,
    pub line: Option<usize>,
}

/// [`extract_path_ref_under`] with one base. Test-only: production always
/// has several.
#[cfg(test)]
pub fn extract_path_ref(lines: &[String], resolve_base: &Path) -> Option<PathRef> {
    extract_path_ref_under(lines, &[resolve_base])
}

/// Scan recent terminal lines for the most relevant path reference.
///
/// `lines` should be the visible screen lines (and optionally a few
/// scrollback lines), ordered top-to-bottom. We scan **bottom-up** so
/// the most recent output wins. `bases` are the directories to resolve
/// relative paths against, best first. The newest row that resolves under
/// any of them wins, so an older path under an earlier base can't beat a
/// newer one; within a row, a path wrapped onto it is tried under every base
/// before the row's own tokens, since a wrapped path's tail alone can name
/// some other file under an earlier base.
pub fn extract_path_ref_under<P: AsRef<Path>>(lines: &[String], bases: &[P]) -> Option<PathRef> {
    // Scan bottom-to-top: most recent output is most relevant.
    (0..lines.len()).rev().find_map(|i| {
        first_there(&wrapped_texts(&lines[..=i]), bases)
            .or_else(|| first_there(&candidates(&lines[i]), bases))
    })
}

/// The first of `texts` that is under the first of `bases` to hold one. Of the
/// readings of one text the earlier wins, whichever base holds it.
fn first_there<P: AsRef<Path>>(texts: &[Vec<Reading>], bases: &[P]) -> Option<PathRef> {
    bases.iter().enumerate().find_map(|(at, base)| {
        texts.iter().find_map(|readings| {
            let mut tried = readings.iter().enumerate();
            let (nth, found) = tried.find_map(|(nth, r)| Some((nth, r.under(base)?)))?;
            let later = &bases[at + 1..];
            let mut before = readings[..nth].iter();
            let better = before.find_map(|r| later.iter().find_map(|base| r.under(base)));
            Some(better.unwrap_or(found))
        })
    })
}

/// The first `most` distinct paths `lines` may name, in the order
/// [`extract_path_ref_under`] tries them: for a reader that can't look at each
/// as it goes, another host's. `resolve` makes a printed path a whole one, or
/// refuses it. It is told whether the path is only a guess: the end of a row
/// and the start of the next, put together in case it was wrapped there, or a
/// name with the mark after it, in case that is its own.
pub fn every_path_ref(
    lines: &[String],
    most: usize,
    resolve: impl Fn(&str, bool) -> Option<PathBuf>,
) -> Vec<PathRef> {
    let mut found: Vec<PathRef> = Vec::new();
    for i in (0..lines.len()).rev() {
        let mut texts = wrapped_texts(&lines[..=i]);
        let wrapped = texts.len();
        texts.extend(candidates(&lines[i]));
        for (nth, readings) in texts.iter().enumerate() {
            for (at, Reading { raw, line }) in readings.iter().enumerate() {
                if !looks_like_path(raw) {
                    continue;
                }
                let guess = nth < wrapped || at + 1 < readings.len();
                let Some(path) = resolve(raw, guess) else {
                    continue;
                };
                if found.iter().any(|known| known.path == path) {
                    continue;
                }
                found.push(PathRef { path, line: *line });
                if found.len() == most {
                    return found;
                }
            }
        }
    }
    found
}

/// What `text`, one path as it was picked or typed, may name: all of it, then
/// the path before a `:line`.
pub fn named_refs(text: &str, resolve: impl Fn(&str) -> Option<PathBuf>) -> Vec<PathRef> {
    let (before, line) = split_path_line(text);
    let mut found = Vec::new();
    if let Some(path) = resolve(text) {
        found.push(PathRef { path, line: None });
    }
    if line.is_some()
        && let Some(path) = resolve(before)
    {
        found.push(PathRef { path, line });
    }
    found
}

/// The marks that end a sentence, and may end a file's own name.
pub const MARKS: [char; 2] = ['?', '!'];

/// What `name`, a path with the marks printed after it, may name, the first to
/// try first: all of it, it without its last mark, and it without any.
fn with_its_marks(name: &str) -> Vec<&str> {
    let mut names = vec![name];
    let one_less = name.strip_suffix(MARKS).unwrap_or(name);
    for shorter in [one_less, name.trim_end_matches(MARKS)] {
        if names.last() != Some(&shorter) {
            names.push(shorter);
        }
    }
    names
}

/// What a path picked from the screen may name, the first to try first:
/// [`with_its_marks`], then it without the full stops that end a sentence. In
/// `../..` they are a name of their own.
pub fn picked_names(raw: &str) -> Vec<&str> {
    let mut names = with_its_marks(raw);
    let bare = raw.trim_end_matches(|c| c == '.' || MARKS.contains(&c));
    if !bare.is_empty() && !bare.ends_with('/') && !names.contains(&bare) {
        names.push(bare);
    }
    names
}

/// One path that a printed text may be, and the line given with it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    raw: String,
    line: Option<usize>,
}

impl Reading {
    /// It as a reference, if it looks like a path and one exists under `base`.
    fn under(&self, base: impl AsRef<Path>) -> Option<PathRef> {
        if !looks_like_path(&self.raw) {
            return None;
        }
        let path = resolve_path(&self.raw, base.as_ref());
        path.exists().then_some(PathRef {
            path,
            line: self.line,
        })
    }
}

/// The paths that `token` may be, the first to try first ([`with_its_marks`]).
fn readings(token: &str) -> Vec<Reading> {
    let printed = strip_decorations(token);
    let bare = printed.trim_end_matches(MARKS);
    // A mark after a closing quote or a full stop is the sentence's alone.
    let inner = strip_decorations(bare);
    if inner != bare {
        return readings(inner);
    }
    // And so is one after a `:line`.
    let ends_in_a_line = split_path_line(bare).0 != bare;
    let (path, line) = split_path_line(if ends_in_a_line { bare } else { printed });
    let named = with_its_marks(path).into_iter().map(String::from);
    named.map(|raw| Reading { raw, line }).collect()
}

/// Rows one wrapped path may span: a 130-column task-output path in a
/// 45-column pane.
const MAX_WRAPPED_ROWS: usize = 4;

/// What a path wrapped onto more than one row may be, the shortest first. It is
/// looked for at the row it ends on — the last of `rows` — because that's the
/// one a bottom-up scan reaches first, and its tail alone can resolve to some
/// other file (`src/main.rs` under the pane's cwd). The tail is this row's first
/// token, prefixed by the last token of each row above for as long as that row
/// held nothing else.
fn wrapped_texts(rows: &[String]) -> Vec<Vec<Reading>> {
    let mut texts = Vec::new();
    let Some((last, above)) = rows.split_last() else {
        return texts;
    };
    let last = strip_ansi(last);
    let Some(tail) = last.split_whitespace().next() else {
        return texts;
    };
    let mut joined = tail.to_string();
    for row in above.iter().rev().take(MAX_WRAPPED_ROWS - 1) {
        let row = strip_ansi(row);
        let mut tokens = row.split_whitespace();
        let Some(head) = tokens.next_back() else {
            break;
        };
        joined.insert_str(0, head);
        texts.push(readings(&joined));
        if tokens.next().is_some() {
            break;
        }
    }
    texts
}

/// The first path that a single line of text names under `base`.
#[cfg(test)]
fn extract_from_line(line: &str, base: &Path) -> Option<PathRef> {
    first_there(&candidates(line), &[base])
}

/// Split `path:line` or `path:line:col` into (path, Option<line>).
fn split_path_line(s: &str) -> (&str, Option<usize>) {
    // A *trailing* colon is never a separator — it's the punctuation
    // gcc/clang put after the location in a diagnostic
    // (`file.c:3:7: error: …`). Left in place, the `rsplitn(3, ':')` below
    // sees an empty final field and folds the real line number into the
    // path (`file.c:3`, line 7), which then fails to resolve and `gf`
    // misses the file. Strip it first.
    let s = s.trim_end_matches(':');
    // Try splitting from the right to handle `path:line:col` and `path:line`.
    // Be careful not to split Windows drive letters (C:\...) — but we don't
    // support Windows, so this is safe.
    let mut parts = s.rsplitn(3, ':');
    let _col = parts.next().unwrap_or("");
    let mid = parts.next();
    let first = parts.next();

    // path:line:col
    if let (Some(path), Some(line_str)) = (first, mid)
        && let Ok(line) = line_str.parse::<usize>()
        && line > 0
    {
        return (path, Some(line));
    }

    // path:line (two parts)
    let mut parts = s.rsplitn(2, ':');
    let maybe_line = parts.next().unwrap_or("");
    let maybe_path = parts.next();
    if let Some(path) = maybe_path
        && let Ok(line) = maybe_line.parse::<usize>()
        && line > 0
    {
        return (path, Some(line));
    }

    // No line number — whole string is the path.
    (s, None)
}

/// Generate candidate path tokens from a line of text.
///
/// Strips common decorations (backticks, quotes, ANSI prefixes,
/// leading/trailing punctuation) and yields what each plausible token may be.
fn candidates(line: &str) -> Vec<Vec<Reading>> {
    let mut result = Vec::new();
    let stripped = strip_ansi(line);
    let cleaned = strip_prefixes(&stripped);

    // Strategy: split on whitespace, then for each token strip decorations.
    for token in cleaned.split_whitespace() {
        result.push(readings(token));
        // Also try extracting a path from inside parentheses/brackets
        // anywhere in the token — handles `Update(path/to/file)`,
        // `[path/to/file]`, etc.
        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            if let Some(start) = token.find(open)
                && let Some(end) = token[start..].find(close)
            {
                let inner = readings(&token[start + 1..start + end]);
                if !result.contains(&inner) {
                    result.push(inner);
                }
            }
        }
    }

    result
}

/// Remove ANSI escape sequences from a string. Delegates to the
/// `strip-ansi-escapes` crate (already a dependency) rather than the former
/// handrolled CSI/OSC scanner — same intent, broader and battle-tested
/// sequence coverage.
fn strip_ansi(s: &str) -> String {
    strip_ansi_escapes::strip_str(s)
}

/// Strip common prefixes that tools emit before paths.
fn strip_prefixes(s: &str) -> &str {
    let s = s.trim();
    // Common patterns from Claude Code and other tools:
    //   "Reading src/foo.rs"
    //   "Editing src/foo.rs"
    //   "Created src/foo.rs"
    //   "Modified src/foo.rs"
    //   "Deleted src/foo.rs"
    //   "  → src/foo.rs"
    //   "--- a/src/foo.rs"
    //   "+++ b/src/foo.rs"
    for prefix in &[
        // Claude Code output patterns
        "Read ",
        "Reading ",
        "Editing ",
        "Created ",
        "Modified ",
        "Deleted ",
        "Wrote ",
        "Updated ",
        "Update ",
        "Write ",
        "create mode 100644 ",
        "create mode 100755 ",
        // Arrow/pointer prefixes
        "→ ",
        "⎿ ",
        "=> ",
        "-> ",
        // Diff headers
        "--- a/",
        "+++ b/",
        "--- ",
        "+++ ",
        "diff --git a/",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    s
}

/// Strip backticks, quotes, parentheses, trailing punctuation from a token, but
/// not [`MARKS`], which may be the name's.
///
/// One kind can hide the other (`\`src/foo.rs\`,`), so it goes on until
/// neither is left.
fn strip_decorations(s: &str) -> &str {
    let stripped = strip_decorations_once(s);
    if stripped.len() == s.len() {
        s
    } else {
        strip_decorations(stripped)
    }
}

fn strip_decorations_once(s: &str) -> &str {
    let mut s = s;
    // Strip matched wrapping characters.
    for (open, close) in &[('`', '`'), ('"', '"'), ('\'', '\''), ('(', ')'), ('<', '>')] {
        if s.starts_with(*open) && s.ends_with(*close) && s.len() > 1 {
            s = &s[open.len_utf8()..s.len() - close.len_utf8()];
        }
    }
    // Strip trailing punctuation that's not part of a path.
    s = s.trim_end_matches([',', ';', '.', ')', ']', '}', '>', '\'']);
    // Strip leading punctuation.
    s = s.trim_start_matches(['(', '[', '{', '<', '\'']);
    s
}

/// Heuristic: does this string look like a file path?
fn looks_like_path(s: &str) -> bool {
    // Too short to be a meaningful path.
    if s.len() < 2 {
        return false;
    }
    // Must contain a slash or a dot (to have an extension).
    // Single words like "error" or "warning" should not match.
    if s.contains('/') {
        // Reject bare "/" or strings that are just slashes/dots, and the home
        // folder itself, which prose names as `~/`.
        let meaningful = s.trim_matches('/');
        return !meaningful.is_empty() && meaningful != "~";
    }
    // Dotfile or file with extension: ".gitignore", "foo.rs", "Cargo.toml"
    if s.contains('.') && !s.starts_with("..") {
        // Exclude things like "1.5" (pure numbers with dots)
        let has_alpha = s.chars().any(|c| c.is_ascii_alphabetic());
        return has_alpha;
    }
    false
}

/// Resolve a path string against a base directory; one from `~` or `/` needs
/// none.
fn resolve_path(raw: &str, base: &Path) -> PathBuf {
    base.join(crate::paths::expand_tilde(raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn setup_tree() -> tempfile::TempDir {
        let tmp = tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("src/app")).unwrap();
        fs::write(tmp.path().join("src/app/state.rs"), "// state").unwrap();
        fs::write(tmp.path().join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(tmp.path().join("Cargo.toml"), "[package]").unwrap();
        fs::write(tmp.path().join("README.md"), "# readme").unwrap();
        tmp
    }

    /// The list for another host is in the order a local look tries: the
    /// newest row first, a wrapped path before its own tail, each path once.
    #[test]
    fn every_path_is_listed_newest_first() {
        let lines: Vec<String> = ["see old.rs:9", "deep/", "src/main.rs:4", "old.rs"]
            .map(String::from)
            .into();
        let under = |raw: &str, _| Some(Path::new("/far").join(raw));
        let listed = |most| {
            let refs = every_path_ref(&lines, most, under);
            let refs = refs
                .into_iter()
                .map(|r| (r.path.display().to_string(), r.line));
            refs.collect::<Vec<_>>()
        };
        let all = listed(100);
        let at = |path: &str| all.iter().position(|(p, _)| p == path);
        assert_eq!(all.iter().filter(|(p, _)| p == "/far/old.rs").count(), 1);
        assert!(at("/far/old.rs") < at("/far/deep/src/main.rs"), "{all:?}");
        assert!(at("/far/deep/src/main.rs") < at("/far/src/main.rs"));
        assert!(all.contains(&("/far/src/main.rs".into(), Some(4))));
        assert_eq!(listed(1), all[..1]);
    }

    /// A picked path is taken whole before its `:line` is.
    #[test]
    fn a_named_path_is_itself_first_then_the_one_before_its_line() {
        let under = |raw: &str| Some(Path::new("/far").join(raw));
        let named = named_refs("a b:3", under);
        let named: Vec<_> = named.iter().map(|r| (r.path.to_str(), r.line)).collect();
        assert_eq!(
            named,
            [(Some("/far/a b:3"), None), (Some("/far/a b"), Some(3))]
        );
        assert_eq!(named_refs("a", under).len(), 1);
    }

    // ── several bases ─────────────────────────────────────────────

    /// A path wrapped across rows resolves under a later base before its own
    /// tail is taken under an earlier one: the tail alone names some other
    /// file.
    #[test]
    fn a_wrapped_path_under_a_later_base_beats_its_tail_under_an_earlier_one() {
        let near = setup_tree();
        let far = tempdir().unwrap();
        fs::create_dir_all(far.path().join("deep/src")).unwrap();
        fs::write(far.path().join("deep/src/main.rs"), "").unwrap();
        let lines = vec!["see deep/".to_string(), "src/main.rs".to_string()];
        let found = extract_path_ref_under(&lines, &[near.path(), far.path()]);
        assert_eq!(
            found.map(|r| r.path),
            Some(far.path().join("deep/src/main.rs"))
        );
    }

    #[test]
    fn within_a_row_the_earlier_base_wins() {
        let near = setup_tree();
        let far = setup_tree();
        let lines = vec!["src/main.rs".to_string()];
        let found = extract_path_ref_under(&lines, &[near.path(), far.path()]);
        assert_eq!(found.map(|r| r.path), Some(near.path().join("src/main.rs")));
    }

    // ── split_path_line ───────────────────────────────────────────

    #[test]
    fn split_bare_path() {
        assert_eq!(split_path_line("src/main.rs"), ("src/main.rs", None));
    }

    #[test]
    fn split_path_with_line() {
        assert_eq!(split_path_line("src/main.rs:42"), ("src/main.rs", Some(42)));
    }

    #[test]
    fn split_path_with_line_and_col() {
        assert_eq!(
            split_path_line("src/main.rs:42:5"),
            ("src/main.rs", Some(42))
        );
    }

    #[test]
    fn split_path_zero_line_ignored() {
        assert_eq!(split_path_line("src/main.rs:0"), ("src/main.rs:0", None));
    }

    #[test]
    fn split_strips_trailing_colon_from_diagnostics() {
        // gcc/clang emit "file.c:3:7: error: …"; the path token carries the
        // trailing colon. It must not fold the line number into the path.
        assert_eq!(
            split_path_line("src/main.rs:3:7:"),
            ("src/main.rs", Some(3))
        );
        assert_eq!(
            split_path_line("src/main.rs:42:"),
            ("src/main.rs", Some(42))
        );
    }

    // ── strip_ansi ────────────────────────────────────────────────

    #[test]
    fn strips_color_codes() {
        assert_eq!(strip_ansi("\x1b[32msrc/main.rs\x1b[0m"), "src/main.rs");
    }

    #[test]
    fn strips_bold_and_reset() {
        assert_eq!(
            strip_ansi("\x1b[1;33mwarning\x1b[0m: in \x1b[36msrc/app.rs\x1b[0m"),
            "warning: in src/app.rs"
        );
    }

    // ── strip_prefixes ────────────────────────────────────────────

    #[test]
    fn strips_reading_prefix() {
        assert_eq!(strip_prefixes("Reading src/app.rs"), "src/app.rs");
    }

    #[test]
    fn strips_arrow_prefix() {
        assert_eq!(strip_prefixes("  → src/main.rs:42"), "src/main.rs:42");
    }

    #[test]
    fn strips_diff_prefix() {
        assert_eq!(strip_prefixes("--- a/src/main.rs"), "src/main.rs");
        assert_eq!(strip_prefixes("+++ b/src/main.rs"), "src/main.rs");
    }

    // ── strip_decorations ─────────────────────────────────────────

    #[test]
    fn strips_backticks() {
        assert_eq!(strip_decorations("`src/main.rs`"), "src/main.rs");
    }

    #[test]
    fn strips_quotes() {
        assert_eq!(strip_decorations("\"src/main.rs\""), "src/main.rs");
    }

    #[test]
    fn strips_trailing_punctuation() {
        assert_eq!(strip_decorations("src/main.rs,"), "src/main.rs");
        assert_eq!(strip_decorations("src/main.rs."), "src/main.rs");
    }

    // ── looks_like_path ───────────────────────────────────────────

    #[test]
    fn path_with_slash() {
        assert!(looks_like_path("src/main.rs"));
        assert!(looks_like_path("./foo"));
    }

    #[test]
    fn file_with_extension() {
        assert!(looks_like_path("Cargo.toml"));
        assert!(looks_like_path("README.md"));
    }

    #[test]
    fn plain_word_is_not_path() {
        assert!(!looks_like_path("error"));
        assert!(!looks_like_path("warning"));
    }

    #[test]
    fn number_with_dot_is_not_path() {
        assert!(!looks_like_path("1.5"));
        assert!(!looks_like_path("3.14"));
    }

    // ── extract_from_line (integration) ───────────────────────────

    #[test]
    fn extracts_bare_path() {
        let tmp = setup_tree();
        let pr = extract_from_line("src/main.rs", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
        assert_eq!(pr.line, None);
    }

    #[test]
    fn extracts_path_with_line() {
        let tmp = setup_tree();
        let pr = extract_from_line("src/main.rs:42", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
        assert_eq!(pr.line, Some(42));
    }

    #[test]
    fn extracts_path_in_sentence() {
        let tmp = setup_tree();
        let pr = extract_from_line("Reading src/app/state.rs", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/app/state.rs"));
    }

    #[test]
    fn extracts_backticked_path() {
        let tmp = setup_tree();
        let pr = extract_from_line("I modified `src/main.rs:10`", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
        assert_eq!(pr.line, Some(10));
    }

    #[test]
    fn extracts_from_ansi_colored_output() {
        let tmp = setup_tree();
        let line = "\x1b[32mReading\x1b[0m src/main.rs:55".to_string();
        let pr = extract_from_line(&line, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
        assert_eq!(pr.line, Some(55));
    }

    /// A path in backticks or quotes at the end of a clause.
    #[test]
    fn extracts_a_quoted_path_before_punctuation() {
        let tmp = setup_tree();
        for line in [
            "see `src/main.rs`, then",
            "it is in `src/main.rs`.",
            "(\"src/main.rs\")",
            "is it 'src/main.rs'?",
        ] {
            let found = extract_from_line(line, tmp.path()).map(|r| r.path);
            assert_eq!(found, Some(tmp.path().join("src/main.rs")), "{line}");
        }
    }

    /// `names`, each a file in a new folder.
    fn holding(names: &[&str]) -> tempfile::TempDir {
        let tmp = tempdir().unwrap();
        fs::create_dir(tmp.path().join("src")).unwrap();
        for name in names {
            fs::write(tmp.path().join(name), "").unwrap();
        }
        tmp
    }

    /// #2778: a name that ends in `?` or `!` is found as it is printed, and
    /// with no such file the mark is the sentence's.
    #[test]
    fn a_mark_at_the_end_is_the_names_own_where_such_a_file_is() {
        let marked = holding(&["src/a.md", "src/a.md?", "wow.txt!", "why.md??"]);
        let plain = holding(&["src/a.md", "wow.txt", "why.md"]);
        let found = |line: &str, tmp: &tempfile::TempDir| {
            let found = extract_path_ref(&rows(&[line]), tmp.path())?;
            let name = found.path.strip_prefix(tmp.path()).unwrap();
            Some((name.display().to_string(), found.line))
        };
        for (line, as_marked, as_plain, at) in [
            ("shall I open src/a.md?", "src/a.md?", "src/a.md", None),
            ("open `src/a.md?`, then", "src/a.md?", "src/a.md", None),
            ("Update(src/a.md?)", "src/a.md?", "src/a.md", None),
            ("src/a.md?:12: error", "src/a.md?", "src/a.md", Some(12)),
            ("src/a.md?:12:5", "src/a.md?", "src/a.md", Some(12)),
            ("open src/a.md??", "src/a.md?", "src/a.md", None),
            ("open src/a.md?!", "src/a.md?", "src/a.md", None),
            ("see wow.txt!", "wow.txt!", "wow.txt", None),
            ("see why.md??", "why.md??", "why.md", None),
            ("is it `src/a.md`?", "src/a.md", "src/a.md", None),
            ("is it src/a.md:12?", "src/a.md", "src/a.md", Some(12)),
        ] {
            let is = |name: &str| Some((name.to_string(), at));
            assert_eq!(found(line, &marked), is(as_marked), "{line}");
            assert_eq!(found(line, &plain), is(as_plain), "{line}");
        }
    }

    /// The name as printed comes first under every base, and in a path that was
    /// wrapped.
    #[test]
    fn a_marked_name_under_a_later_base_beats_the_bare_one_under_an_earlier() {
        let (near, far) = (holding(&["src/a.md"]), holding(&["src/a.md?"]));
        let bases = [near.path(), far.path()];
        for lines in [&["open src/a.md?"][..], &["open src/", "a.md?"]] {
            let found = extract_path_ref_under(&rows(lines), &bases);
            let found = found.map(|r| r.path);
            assert_eq!(found, Some(far.path().join("src/a.md?")), "{lines:?}");
        }
    }

    /// Another host is asked for both, the name as printed first.
    #[test]
    fn a_marked_name_is_listed_before_the_bare_one() {
        let refs = every_path_ref(&rows(&["open a.md?"]), 9, |raw, _| Some(raw.into()));
        let refs: Vec<_> = refs.iter().map(|r| r.path.to_str().unwrap()).collect();
        assert_eq!(refs, ["a.md?", "a.md"]);
    }

    #[test]
    fn returns_none_for_no_path() {
        let tmp = setup_tree();
        assert!(extract_from_line("just some text", tmp.path()).is_none());
    }

    #[test]
    fn returns_none_for_nonexistent_path() {
        let tmp = setup_tree();
        assert!(extract_from_line("nope/not/here.rs:5", tmp.path()).is_none());
    }

    // ── extract_path_ref (multi-line) ─────────────────────────────

    #[test]
    fn prefers_most_recent_line() {
        let tmp = setup_tree();
        let lines = vec![
            "Reading src/main.rs:10".to_string(),
            "some other text".to_string(),
            "Editing src/app/state.rs:99".to_string(),
        ];
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        // Bottom line wins (most recent)
        assert_eq!(pr.path, tmp.path().join("src/app/state.rs"));
        assert_eq!(pr.line, Some(99));
    }

    #[test]
    fn skips_lines_without_paths() {
        let tmp = setup_tree();
        let lines = vec![
            "Reading src/main.rs".to_string(),
            "Done!".to_string(),
            "All good.".to_string(),
        ];
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
    }

    #[test]
    fn diff_header_paths() {
        let tmp = setup_tree();
        let pr = extract_from_line("--- a/src/main.rs", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
    }

    #[test]
    fn path_with_line_col() {
        let tmp = setup_tree();
        let pr = extract_from_line("src/main.rs:42:5", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
        assert_eq!(pr.line, Some(42));
    }

    #[test]
    fn gcc_clang_diagnostic_with_trailing_colon() {
        let tmp = setup_tree();
        // The classic compiler diagnostic shape — `gf` must land on the file
        // at the diagnostic's line, not miss it because of the trailing colon.
        let pr = extract_from_line("src/main.rs:3:7: error: expected ';'", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
        assert_eq!(pr.line, Some(3));
    }

    /// Claude names a file outside its folder from `~`.
    #[test]
    fn a_path_from_the_home_folder_resolves() {
        let home = setup_tree();
        let elsewhere = tempdir().unwrap();
        crate::envset::set("HOME", home.path().to_str().unwrap());
        for line in [
            "⏺ Write(~/src/main.rs)",
            "  see `~/src/main.rs:7`, please",
            "~/src/main.rs",
        ] {
            let found = extract_from_line(line, elsewhere.path()).map(|r| r.path);
            assert_eq!(found, Some(home.path().join("src/main.rs")), "{line}");
        }
        let split = rows(&["  written to ~/src/", "  main.rs"]);
        assert_eq!(
            extract_path_ref(&split, elsewhere.path()).map(|r| r.path),
            Some(home.path().join("src/main.rs"))
        );
    }

    /// `~` and `~/` in prose name no file, and `~user` is somebody else's.
    #[test]
    fn a_bare_tilde_is_not_a_path() {
        let home = setup_tree();
        crate::envset::set("HOME", home.path().to_str().unwrap());
        for line in ["a `~/` path", "about ~ 3 files", "~src/main.rs"] {
            assert_eq!(extract_from_line(line, home.path()), None, "{line}");
        }
    }

    // ── wrapped paths ─────────────────────────────────────────────

    fn rows(s: &[&str]) -> Vec<String> {
        s.iter().copied().map(String::from).collect()
    }

    /// `prefix` + `path` + `suffix`, with a row break after each of `widths`
    /// characters of the path and the continuation rows indented, the way an
    /// agent's own wrapping lays it out.
    fn wrapped(prefix: &str, path: &str, widths: &[usize], suffix: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = path;
        for (i, &w) in widths.iter().enumerate() {
            let (piece, tail) = rest.split_at(w);
            out.push(if i == 0 {
                format!("{prefix}{piece}")
            } else {
                format!("     {piece}")
            });
            rest = tail;
        }
        out.push(format!("     {rest}{suffix}"));
        out
    }

    #[test]
    fn a_path_wrapped_onto_the_next_row_resolves() {
        let tmp = setup_tree();
        let path = tmp.path().join("src/app/state.rs").display().to_string();
        let lines = wrapped("  Output: ", &path, &[path.len() - 6], ". Done.");
        assert_eq!(lines.len(), 2);
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/app/state.rs"));
    }

    #[test]
    fn a_path_wrapped_over_three_rows_resolves() {
        let tmp = setup_tree();
        let path = tmp.path().join("src/app/state.rs").display().to_string();
        let third = path.len() / 3;
        let lines = wrapped("Read ", &path, &[third, third], "");
        assert_eq!(lines.len(), 3);
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/app/state.rs"));
    }

    /// The tail on its own row names a real file under the cwd; the whole
    /// path names a different one, and that's the one printed.
    #[test]
    fn a_wrapped_path_beats_its_tail_resolving_on_its_own() {
        let tmp = setup_tree();
        fs::create_dir_all(tmp.path().join("nested/src")).unwrap();
        fs::write(tmp.path().join("nested/src/main.rs"), "").unwrap();
        let head = format!("{}/nested/", tmp.path().display());
        let lines = rows(&[&format!("wrote {head}"), "src/main.rs"]);
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("nested/src/main.rs"));
    }

    /// A row ending in a whole path isn't glued to the next row's first word.
    #[test]
    fn a_complete_path_at_a_row_end_stays_whole() {
        let tmp = setup_tree();
        let lines = rows(&["Read src/main.rs", "Cargo.toml updated"]);
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("Cargo.toml"));
        let lines = rows(&["Read src/main.rs", "and nothing else"]);
        let pr = extract_path_ref(&lines, tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
    }

    // ── Claude CLI output patterns ────────────────────────────────

    #[test]
    fn claude_update_parens() {
        let tmp = setup_tree();
        let pr = extract_from_line("⏺ Update(src/main.rs)", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
    }

    #[test]
    fn claude_create_mode() {
        let tmp = setup_tree();
        let pr = extract_from_line("     create mode 100644 src/main.rs", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
    }

    #[test]
    fn claude_read_file() {
        let tmp = setup_tree();
        let pr = extract_from_line("  Read src/main.rs", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("src/main.rs"));
    }

    #[test]
    fn claude_path_in_sentence() {
        let tmp = setup_tree();
        let pr = extract_from_line(
            "  Claude outputs src/app/state.rs:172 in the pane",
            tmp.path(),
        )
        .unwrap();
        assert_eq!(pr.path, tmp.path().join("src/app/state.rs"));
        assert_eq!(pr.line, Some(172));
    }

    #[test]
    fn claude_prefixed_path_with_slash() {
        let tmp = setup_tree();
        // "spyc/Cargo.toml" should match if spyc/ subdir exists
        fs::create_dir_all(tmp.path().join("spyc")).unwrap();
        fs::write(tmp.path().join("spyc/Cargo.toml"), "").unwrap();
        let pr = extract_from_line("⏺ Update(spyc/Cargo.toml)", tmp.path()).unwrap();
        assert_eq!(pr.path, tmp.path().join("spyc/Cargo.toml"));
    }

    #[test]
    fn bare_slash_is_not_a_path() {
        assert!(!looks_like_path("/"));
        assert!(!looks_like_path("//"));
    }

    #[test]
    fn short_tokens_rejected() {
        assert!(!looks_like_path("a"));
        assert!(!looks_like_path("."));
    }

    #[test]
    fn no_path_returns_none_not_root() {
        let tmp = setup_tree();
        // These lines have no valid paths — should return None
        assert!(extract_from_line("just some text with no paths", tmp.path()).is_none());
        assert!(extract_from_line("  ⎿  Added 1 line, removed 1 line", tmp.path()).is_none());
        assert!(extract_from_line("      3 -version = \"1.3.1\"", tmp.path()).is_none());
    }
}
