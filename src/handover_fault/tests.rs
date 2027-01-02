//! The fault points' tests, and the static guard that keeps a fault point
//! after each write and release of a handover (#1423), over every function in
//! `src/`.
#![cfg(debug_assertions)]

use super::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

mod lists;
use lists::*;

/// Every point, as the enum lists them.
const ALL: [Point; 25] = [
    Point::DetachSaved,
    Point::SessionTokenSaved,
    Point::DetachJarStarted,
    Point::DetachReleased,
    Point::DetachKept,
    Point::UpgradeSaved,
    Point::UpgradeReleased,
    Point::MoveSaved,
    Point::MoveReleased,
    Point::MoveResaved,
    Point::MoveJarStarted,
    Point::MoveTabSaved,
    Point::MoveTabReleased,
    Point::MoveTabResaved,
    Point::MoveKept,
    Point::ReleaseSaved,
    Point::ReleaseTokenForgotten,
    Point::ReleaseReleased,
    Point::ReleaseKept,
    Point::TakeSaved,
    Point::TakeRemoved,
    Point::TakeTabsSaved,
    Point::TakeTabsRemoved,
    Point::StartAsked,
    Point::StartForgotten,
];

/// A line of a function: its number, as written, with each string emptied,
/// and the names on it, each with the path's name before it.
type Line = (usize, String, String, Vec<(Option<String>, String)>);

/// A function of spyc's production code, as the guard reads it.
struct Func {
    file: String,
    name: String,
    /// The file's stem, a `mod.rs`'s directory: what a path names it by.
    stem: String,
    /// The modules its file imports whole (`use …::NAME::*`).
    globs: Vec<String>,
    /// Its signature, from `fn` to its body's `{`, with its strings and
    /// comments emptied.
    signature: String,
    /// What its file re-exports (`pub use`), by the name it goes by.
    reexported: Vec<(String, (Option<String>, String))>,
    /// Its lines: number, as written, with each string emptied, and the
    /// names on it, each with the path's name before it.
    lines: Vec<Line>,
    /// What [`Func::read`] reads in it once, for every case that looks.
    receiver: bool,
    point: bool,
    writes: Vec<bool>,
}

impl Func {
    /// The function whole, what every case asks of it answered once.
    fn read(mut self) -> Arc<Self> {
        static RECEIVER: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"\(\s*(?:&\s*(?:'\w+\s+)?)?(?:mut\s+)?self\s*[,):]").unwrap()
        });
        self.receiver = RECEIVER.is_match(&self.signature);
        self.point = self
            .lines
            .iter()
            .any(|(_, _, bare, _)| bare.contains("handover_fault::reached("));
        // After `point`, which [`writes_here`] asks.
        self.writes = self
            .lines
            .iter()
            .map(|(_, _, bare, _)| writes_here(&self, bare))
            .collect();
        Arc::new(self)
    }

    /// Whether it takes a receiver, so a method call can be it: one
    /// without (`tokens::save`) is never `x.save()`.
    const fn takes_self(&self) -> bool {
        self.receiver
    }

    /// Whether it is a step of a handover: it names a point.
    const fn has_point(&self) -> bool {
        self.point
    }
}

/// Whether `file` is test code, which no handover runs; `declared` is
/// [`declared_for_tests`]'s.
fn is_test_file(file: &str, declared: &mut HashMap<PathBuf, HashSet<String>>) -> bool {
    declared_for_tests(file, declared)
        || [
            "/tests/",
            "harness_tests",
            "test_harness",
            "test_dir",
            "test_support",
        ]
        .iter()
        .any(|t| file.contains(t))
        || file.ends_with("tests.rs")
}

/// Whether `file`'s module is declared `#[cfg(test)] mod NAME;` in the
/// file that holds it: code compiled only for tests. `declared` keeps each
/// such name a file declares, so a file that holds many modules is read once.
fn declared_for_tests(file: &str, declared: &mut HashMap<PathBuf, HashSet<String>>) -> bool {
    static DECLARED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;",
        )
        .unwrap()
    });
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = std::path::Path::new(file);
    let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
        return false;
    };
    let dir = path.parent().unwrap_or(std::path::Path::new(""));
    [
        dir.with_extension("rs"),
        dir.join("mod.rs"),
        dir.join("lib.rs"),
        dir.join("main.rs"),
    ]
    .into_iter()
    .any(|holder| {
        declared
            .entry(holder)
            .or_insert_with_key(|p| {
                let text = std::fs::read_to_string(root.join(p)).unwrap_or_default();
                DECLARED
                    .captures_iter(&text)
                    .map(|c| c[1].to_string())
                    .collect()
            })
            .contains(name)
    })
}

/// `text` with each string and character literal emptied and each
/// `//` comment dropped, its lines where they were: a string that spans
/// lines keeps its line breaks.
fn emptied(text: &str) -> String {
    static LITERAL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r##"(?s)r#".*?"#|r"[^"]*"|"(?:[^"\\]|\\.)*"|'(?:\\.|[^'\\])'|//[^\n]*"##)
            .unwrap()
    });
    LITERAL
        .replace_all(text, |c: &regex::Captures| {
            let lines = c[0].matches('\n').count();
            let kept = if c[0].starts_with("//") { "" } else { "\"\"" };
            format!("{kept}{}", "\n".repeat(lines))
        })
        .into_owned()
}

/// A file of `src/` as the guard reads it.
struct TreeFile {
    file: String,
    /// The types, traits and aliases it defines.
    types: Vec<String>,
    /// Its production code; none for a test file.
    code: Option<ProductionCode>,
}

/// A file's production code, read.
struct ProductionCode {
    funcs: Vec<Arc<Func>>,
    /// Its type aliases, each with the type it stands for.
    aliases: Vec<(String, String)>,
}

/// Every file of `src/`, read once for the process: the tree doesn't
/// change while the tests run, and reading it whole for each case took most
/// of the guards' time.
static TREE: LazyLock<Vec<TreeFile>> = LazyLock::new(|| {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let def =
        regex::Regex::new(r"\b(?:struct|enum|trait|union|type)\s+([A-Z][A-Za-z0-9_]*)").unwrap();
    let mut declared = HashMap::new();
    crate::guard_support::repo_files(root, &["rs"])
        .into_iter()
        .filter(|file| file.starts_with("src/"))
        .map(|file| {
            // Read whole: `production_half` counts the braces in strings
            // too, and ended a test module early (`src/app/tasks.rs`);
            // `test_modules` drops them from the text with its strings
            // emptied.
            let text = std::fs::read_to_string(root.join(&file)).unwrap();
            let bare = emptied(&text);
            TreeFile {
                types: def.captures_iter(&bare).map(|c| c[1].to_string()).collect(),
                code: (!is_test_file(&file, &mut declared)).then(|| ProductionCode {
                    funcs: functions_in(&file, &text, &bare),
                    aliases: aliases_in(&bare),
                }),
                file,
            }
        })
        .collect()
});

/// Every function of `src/`'s production code, `replaced` naming files
/// and the production code to read in place of the tree's.
fn functions(replaced: &[(&str, &str)]) -> Vec<Arc<Func>> {
    TREE.iter()
        .filter_map(|s| s.code.as_ref().map(|code| (&s.file, code)))
        .flat_map(
            |(file, code)| match replaced.iter().find(|(f, _)| f == file) {
                Some((_, src)) => functions_in(file, src, &emptied(src)),
                None => code.funcs.clone(),
            },
        )
        .collect()
}

/// Every function of the production code of `file`, whose text is `text`,
/// and `bare_text` with its strings and comments [`emptied`].
fn functions_in(file: &str, text: &str, bare_text: &str) -> Vec<Arc<Func>> {
    static FN_LINE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:unsafe\s+)?(?:extern\s+\S+\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    let mut out = Vec::new();
    let (aliases, globs) = imports(bare_text, false);
    let reexported: Vec<(String, (Option<String>, String))> =
        imports(bare_text, true).0.into_iter().collect();
    let stem = std::path::Path::new(file)
        .with_extension("")
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .rfind(|p| p != "mod")
        .unwrap_or_default();
    let bare_lines: Vec<&str> = bare_text.lines().collect();
    let tests = test_modules(&bare_lines);
    let bare_first = |i: usize| {
        let line = bare_lines.get(i).map_or("", |l| l.trim());
        line.split("//").next().unwrap_or_default().to_string()
    };
    let mut current: Option<(Func, String)> = None;
    for (i, line) in text.lines().enumerate() {
        if tests.contains(&i) {
            out.extend(current.take().map(|(f, _)| f.read()));
            continue;
        }
        let trimmed = line.trim();
        if !trimmed.starts_with("//")
            && let Some(c) = FN_LINE.captures(line)
        {
            out.extend(current.take().map(|(f, _)| f.read()));
            let func = Func {
                file: file.to_string(),
                name: c[2].to_string(),
                stem: stem.clone(),
                globs: globs.clone(),
                reexported: reexported.clone(),
                signature: bare_first(i),
                lines: Vec::new(),
                receiver: false,
                point: false,
                writes: Vec::new(),
            };
            current = Some((func, c[1].to_string()));
            continue;
        }
        let Some((func, indent)) = current.as_mut() else {
            continue;
        };
        let bare = bare_lines.get(i).map_or("", |l| l.trim()).to_string();
        let bare = bare.split("//").next().unwrap_or_default().to_string();
        if !func.signature.contains(['{', ';']) {
            func.signature.push(' ');
            func.signature.push_str(&bare);
        }
        let calls = names_on(&bare, &aliases);
        func.lines.push((i + 1, trimmed.to_string(), bare, calls));
        if trimmed == "}" && line.len() == indent.len() + 1 {
            out.extend(current.take().map(|(f, _)| f.read()));
        }
    }
    out.extend(current.take().map(|(f, _)| f.read()));
    out
}

/// The lines of each module `#[cfg(test)]` guards, whatever its
/// visibility (`production_half` drops only `mod` and `pub mod`), read
/// from `bare`, a file's lines with its strings and comments emptied.
fn test_modules(bare: &[&str]) -> HashSet<usize> {
    static MODULE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{").unwrap()
    });
    let mut out = HashSet::new();
    let mut i = 0;
    while i < bare.len() {
        if bare[i].trim_start().starts_with("#[cfg(test)]") {
            let mut j = i + 1;
            while j < bare.len()
                && (bare[j].trim().is_empty() || bare[j].trim_start().starts_with("#["))
            {
                j += 1;
            }
            if j < bare.len() && MODULE.is_match(bare[j]) {
                let mut depth = 0i64;
                let mut k = j;
                loop {
                    depth += i64::try_from(bare[k].matches('{').count()).unwrap_or(0);
                    depth -= i64::try_from(bare[k].matches('}').count()).unwrap_or(0);
                    out.insert(k);
                    k += 1;
                    if depth <= 0 || k >= bare.len() {
                        break;
                    }
                }
                out.extend(i..j);
                i = k;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// A file's imports: by the name each goes by in the file, the name it
/// stands for and the path's name before that.
type Aliases = HashMap<String, (Option<String>, String)>;

/// The names a `use` tree brings in, each as its path's segments (the
/// last the name, or `*`) and the name it goes by.
fn use_tree(prefix: &[String], tree: &str, out: &mut Vec<(Vec<String>, String)>) {
    let segments = |s: &str| -> Vec<String> {
        s.split("::")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    };
    let tree = tree.trim();
    if let Some(open) = tree.find('{') {
        let mut path = prefix.to_vec();
        path.extend(segments(&tree[..open]));
        let close = tree.rfind('}').filter(|&c| c > open).unwrap_or(tree.len());
        let inner = &tree[open + 1..close];
        let mut depth = 0;
        let mut start = 0;
        for (i, ch) in inner.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                ',' if depth == 0 => {
                    use_tree(&path, &inner[start..i], out);
                    start = i + 1;
                }
                _ => {}
            }
        }
        use_tree(&path, &inner[start..], out);
        return;
    }
    let (named, alias) = tree
        .split_once(" as ")
        .map_or((tree, None), |(p, a)| (p, Some(a.trim().to_string())));
    let mut path = prefix.to_vec();
    path.extend(segments(named));
    if path.last().is_some_and(|l| l == "self") {
        path.pop();
    }
    if let Some(last) = path.last().cloned() {
        out.push((path, alias.unwrap_or(last)));
    }
}

/// Every `use` item in `text`, `pub` ones alone when `public`: what each
/// name it brings in stands for ([`Aliases`]), and the modules it imports
/// whole (`use …::NAME::*`).
fn imports(text: &str, public: bool) -> (Aliases, Vec<String>) {
    static ITEM: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(\bpub(?:\([^)]*\))?\s+)?\buse\s+([^;]*);").unwrap());
    let mut out = HashMap::new();
    let mut globs = Vec::new();
    for used in ITEM.captures_iter(text) {
        if public && used.get(1).is_none() {
            continue;
        }
        let mut names = Vec::new();
        use_tree(&[], &used[2], &mut names);
        for (path, name) in names {
            let before = path.len().checked_sub(2).map(|i| path[i].clone());
            match path.last().map(String::as_str) {
                Some("*") => globs.extend(before),
                Some(last) => {
                    out.insert(name, (before, last.to_string()));
                }
                None => {}
            }
        }
    }
    (out, globs)
}

/// What [`reexports`] finds.
type Reexports<'a> = HashMap<(&'a str, &'a str), &'a (Option<String>, String)>;

/// Each `pub use` in `src/`'s production code, by the module that
/// re-exports and the name it goes by there: the name it stands for and
/// the path's name before that.
fn reexports(funcs: &[Arc<Func>]) -> Reexports<'_> {
    let mut out = HashMap::new();
    let mut seen = HashSet::new();
    for func in funcs {
        if seen.insert(func.file.as_str()) {
            for (name, real) in &func.reexported {
                out.insert((func.stem.as_str(), name.as_str()), real);
            }
        }
    }
    out
}

/// Every name on `bare` that may be a function's, called or not (a
/// method passed as a value names one too), with the path's name before
/// it, an imported alias read as what it stands for. A field (`.name`
/// not called), a macro and a value bound or used under the name aren't.
fn names_on(bare: &str, aliases: &Aliases) -> Vec<(Option<String>, String)> {
    static PATH: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"((?:[A-Za-z_][A-Za-z0-9_]*::)*)([A-Za-z_][A-Za-z0-9_]*)").unwrap()
    });
    let mut out = Vec::new();
    for c in PATH.captures_iter(bare) {
        let whole = c.get(0).map_or(0..0, |m| m.range());
        let rest = bare[whole.end..].trim_start();
        let before = &bare[..whole.start];
        let field = before.ends_with('.') && !rest.starts_with('(');
        // A value named like a function, never the function: a binding
        // (`let start = …`, `start: …`, `start = …`) or a receiver
        // (`start.encode()`).
        let binding = before.ends_with("let ")
            || before.ends_with("mut ")
            || (rest.starts_with(':') && !rest.starts_with("::"))
            || (rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=>"))
            || (rest.starts_with('.') && !rest.starts_with(".."));
        if field || binding || rest.starts_with('!') {
            continue;
        }
        let qualifier = if before.ends_with('.') {
            Some(".".to_string())
        } else {
            c[1].trim_end_matches("::")
                .rsplit("::")
                .next()
                .filter(|q| !q.is_empty())
                .map(str::to_string)
        };
        // A module under another name (`use …::tokens as t`) is the module.
        let qualifier = qualifier.map(|q| aliases.get(&q).map_or(q, |(_, real)| real.clone()));
        let name = c[2].to_string();
        // A method's name is its own: no import renames it.
        let method = qualifier.as_deref() == Some(".");
        out.push(match aliases.get(&name) {
            Some(real) if !method => real.clone(),
            _ => (qualifier, name),
        });
    }
    out
}

/// Whether `line` of `func` writes what a later spyc reads to find or
/// take a session, or lets a jar go: a change to a file where those are
/// kept (the session manifests, the jars' tokens, a session jar's socket
/// and name), the session jar started, a jar's connection ended, and a
/// change to any file in a step of a handover.
fn writes_here(func: &Func, line: &str) -> bool {
    const FS: &[&str] = &[
        "fs::write(",
        "fs::rename(",
        "fs::remove_file(",
        "fs::remove_dir",
        "File::create(",
        "OpenOptions::new()",
        "write_atomic(",
        "write_atomic_unsynced(",
        "write_atomic_with_permissions(",
        "write_durable(",
    ];
    let fs = FS.iter().any(|w| line.contains(w));
    let file = func.file.as_str();
    if file.starts_with("src/state/sessions/") || file == "src/pane/jar/tokens.rs" {
        // The state directory's write helper writes there too.
        return fs || line.contains("private::write(") || line.contains("private::remove(");
    }
    if file == "src/pane/jar/session.rs" && (fs || line.contains(".spawn()")) {
        return true;
    }
    if matches!(
        file,
        "src/pane/jar/mod.rs" | "src/pane/pty_host.rs" | "src/pane/pty_host/jarred.rs"
    ) && (line.contains(".sever()") || line.contains("out.abort()"))
    {
        return true;
    }
    fs && func.has_point()
}

/// What the guard looks names up in: every function, by name, and every
/// re-export.
struct Index<'a> {
    funcs: &'a [Arc<Func>],
    /// Each name's place in `defs`.
    by_name: HashMap<&'a str, usize>,
    defs: Vec<NameDefs>,
    /// For each function, its lines that may tell the guard something.
    read: Vec<Vec<SeenLine>>,
    /// For each [`Purpose`], the functions found by calls the guard
    /// resolves, a method call's one hop to a function by its name.
    hops: [HashSet<usize>; 3],
    reexports: Reexports<'a>,
}

/// The functions by one name: every one, and those that take a receiver
/// ([`Func::takes_self`]).
#[derive(Default)]
struct NameDefs {
    every: Vec<usize>,
    receivers: Vec<usize>,
}

/// A line of a function with a point, a write or a name the guard looks up:
/// the rest tell it nothing, and it goes over the lines many times.
struct SeenLine {
    /// Its place in [`Func::lines`].
    at: usize,
    point: bool,
    /// What [`writes_here`] says of it.
    writes: bool,
    /// Whether it is one of [`PROBES`].
    probe: bool,
    named: Vec<NamedCall>,
}

/// What a name on a line is ([`named`]), as far as the functions alone tell.
/// Where that depends on which of them write or start a thread, [`callees`]
/// says the rest.
enum NamedCall {
    /// This function.
    One(usize),
    /// A method call by a name (its place in [`Index::defs`]) no function with
    /// a receiver has.
    NoReceiver(usize),
    /// A method call by a name several functions with a receiver have.
    Method(usize),
    /// Another name several functions have, and whether its path is into a
    /// module that keeps what a handover writes; with how a finding spells it.
    Several(usize, bool, String),
    /// A path into such a module that names nothing there, as spelled.
    Nothing(String),
}

impl<'a> Index<'a> {
    fn new(funcs: &'a [Arc<Func>]) -> Self {
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        let mut defs: Vec<NameDefs> = Vec::new();
        for (i, f) in funcs.iter().enumerate() {
            let at = *by_name.entry(f.name.as_str()).or_insert_with(|| {
                defs.push(NameDefs::default());
                defs.len() - 1
            });
            defs[at].every.push(i);
            if f.takes_self() {
                defs[at].receivers.push(i);
            }
        }
        let mut idx = Self {
            funcs,
            by_name,
            defs,
            read: Vec::new(),
            hops: Default::default(),
            reexports: reexports(funcs),
        };
        idx.read = funcs.iter().map(|f| idx.lines_of(f)).collect();
        idx.hops = [reaching(&idx), writing(&idx), starting(&idx)];
        idx
    }

    /// The lines of `func` that may tell the guard something.
    fn lines_of(&self, func: &Func) -> Vec<SeenLine> {
        func.lines
            .iter()
            .enumerate()
            .map(|(at, (_, line, _, calls))| SeenLine {
                at,
                point: line.contains("handover_fault::reached("),
                writes: func.writes[at],
                probe: PROBES.iter().any(|(f, l)| *f == func.file && l == line),
                named: named(func, calls, self),
            })
            .filter(|r| r.point || r.writes || !r.named.is_empty())
            .collect()
    }
}

/// What a set of functions found by calls is for: the ones that write or
/// release with no point after (`reaching`), reach a marked write
/// (`writing`), or start a thread (`starting`).
#[derive(Clone, Copy)]
enum Purpose {
    Reach = 0,
    Write = 1,
    Start = 2,
}

/// What the names on a line of `func` are: a function by that name in
/// the module the path before it names (read through a re-export), else
/// in `func`'s own file or a module it imports whole, else the only one
/// by that name; a method call is only ever one that takes a receiver.
/// A name no function has is left out, but for a path into a module that
/// keeps what a handover writes, naming nothing there.
fn named(func: &Func, calls: &[(Option<String>, String)], idx: &Index) -> Vec<NamedCall> {
    let mut out = Vec::new();
    for (path, name) in calls {
        let (path, name) = path
            .as_ref()
            .and_then(|p| idx.reexports.get(&(p.as_str(), name.as_str())))
            .map_or((path, name), |(path, name)| (path, name));
        let defs = idx.by_name.get(name.as_str());
        // Most names are no function's: a value, a type, a keyword.
        if defs.is_none() && path.is_none() {
            continue;
        }
        // A path through a type spyc doesn't define (`Vec::new`) is one
        // of its functions only as a method it implements for that type.
        let foreign = path.as_deref().is_some_and(|q| {
            q.starts_with(|c: char| c.is_ascii_uppercase()) && !src_types().contains(q)
        });
        let method = path.as_deref() == Some(".") || foreign;
        if NAMES_NOT_WRITES
            .iter()
            .any(|(f, n, m, _)| *f == func.file && *n == func.name && *m == name)
        {
            continue;
        }
        let module = path
            .as_deref()
            .filter(|m| !foreign && !["Self", "self", "super", "crate", "."].contains(m));
        let watched = module.is_some_and(|m| WATCHED.contains(&m));
        let Some(&at) = defs else {
            if name.starts_with(|c: char| c.is_ascii_lowercase()) && watched {
                out.push(NamedCall::Nothing(format!(
                    "{}::{name}",
                    module.unwrap_or_default()
                )));
            }
            continue;
        };
        let defs = if method {
            if idx.defs[at].receivers.is_empty() {
                out.push(NamedCall::NoReceiver(at));
                continue;
            }
            &idx.defs[at].receivers
        } else {
            &idx.defs[at].every
        };
        let only = |pick: &dyn Fn(&Func) -> bool| {
            let mut hits = defs.iter().copied().filter(|&d| pick(&idx.funcs[d]));
            hits.next().filter(|_| hits.next().is_none())
        };
        let found = match module {
            Some(stem) => only(&|f| f.stem == stem),
            None => {
                only(&|f| f.file == func.file).or_else(|| only(&|f| func.globs.contains(&f.stem)))
            }
        }
        .or_else(|| (defs.len() == 1).then(|| defs[0]));
        out.push(match found {
            Some(found) => NamedCall::One(found),
            None if method => NamedCall::Method(at),
            None => NamedCall::Several(
                at,
                watched,
                module.map_or_else(|| name.clone(), |m| format!("{m}::{name}")),
            ),
        });
    }
    out
}

/// The functions the names on a line are, by what [`named`] made of them;
/// a method call the guard can't place counts as a write when any by its
/// name does. Beside them, each other name the guard can't place: a path into
/// a module that keeps what a handover writes naming nothing there, or a name
/// some function that reaches a write has, with several definitions and none
/// chosen.
fn callees(
    named: &[NamedCall],
    idx: &Index,
    reaching: &HashSet<usize>,
    purpose: Purpose,
) -> (Vec<usize>, Vec<String>) {
    let mut out = Vec::new();
    let mut unplaced = Vec::new();
    let every = |defs: &NameDefs| defs.every.iter().all(|d| reaching.contains(d));
    for name in named {
        match name {
            NamedCall::One(found) => out.push(*found),
            NamedCall::NoReceiver(at) => {
                if every(&idx.defs[*at]) {
                    out.push(idx.defs[*at].every[0]);
                }
            }
            // A method on a value the guard can't type: a possible write
            // when every function by its name reaches one, or any with a
            // receiver does by calls the guard resolves (#1423), unless
            // NAMES_NOT_WRITES names this call with why.
            NamedCall::Method(at) => {
                let defs = &idx.defs[*at];
                let hop = &idx.hops[purpose as usize];
                let every = every(defs);
                out.extend(defs.receivers.iter().find(|d| every || hop.contains(d)));
            }
            NamedCall::Several(at, watched, spelled) => {
                if *watched || idx.defs[*at].every.iter().any(|d| reaching.contains(d)) {
                    unplaced.push(spelled.clone());
                }
            }
            NamedCall::Nothing(spelled) => unplaced.push(spelled.clone()),
        }
    }
    (out, unplaced)
}

/// What `scan` finds in a function: the writes with no point after them,
/// by line and text (those a later write follows, and the one left at its
/// end), how many writes it makes, and the names it can't place, by line.
struct Scanned {
    superseded: Vec<(usize, String)>,
    left: Option<(usize, String)>,
    writes: usize,
    unplaced: Vec<(usize, String, String)>,
}

/// Each write `func` makes, by line, with no point after it before its
/// next write; then the one left at its end, if any.
fn scan(func: &Func, reaching: &HashSet<usize>, idx: &Index, me: usize) -> Scanned {
    let mut out = Scanned {
        superseded: Vec::new(),
        left: None,
        writes: 0,
        unplaced: Vec::new(),
    };
    for read in &idx.read[me] {
        let (n, line, _, _) = &func.lines[read.at];
        if line.starts_with("//") || read.probe {
            continue;
        }
        if read.point {
            out.left = None;
            continue;
        }
        let (calls, unplaced) = callees(&read.named, idx, reaching, Purpose::Reach);
        out.unplaced
            .extend(unplaced.into_iter().map(|name| (*n, line.clone(), name)));
        if read.writes || calls.iter().any(|c| *c != me && reaching.contains(c)) {
            out.writes += 1;
            out.superseded.extend(out.left.replace((*n, line.clone())));
        }
    }
    out
}

/// The functions that write or let a jar go with no point after it, each
/// itself or through a call: a caller has to place the point.
fn reaching(idx: &Index) -> HashSet<usize> {
    let mut set = HashSet::new();
    loop {
        let before = set.len();
        for i in 0..idx.funcs.len() {
            if !set.contains(&i) && scan(&idx.funcs[i], &set, idx, i).left.is_some() {
                set.insert(i);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

/// Each write or release in a step of a handover, `file`'s alone when
/// given, by file, line and text, with no point after it before the next
/// or the end of its function, but those kept; each name in a step the
/// guard can't place; each glob import of a watched module; and how many
/// writes were read. `replaced` reads a file's production code from the
/// caller.
fn offenders(
    file: Option<&str>,
    replaced: &[(&str, &str)],
) -> (Vec<String>, usize, Vec<Arc<Func>>, HashSet<usize>) {
    let funcs = functions(replaced);
    let (found, writes, reach) = {
        let idx = Index::new(&funcs);
        let reach = reaching(&idx);
        let starters = starting(&idx);
        let mut found = Vec::new();
        let mut writes = 0;
        // A glob import of a module that keeps what a handover writes hides
        // which of its names a file calls: the guard asks for the names.
        let mut globbed: Vec<String> = funcs
            .iter()
            .filter(|f| file.is_none_or(|g| g == f.file))
            .flat_map(|f| {
                f.globs
                    .iter()
                    .filter(|m| WATCHED.contains(&m.as_str()))
                    .map(move |m| format!("{}: `use …::{m}::*`: import the names it uses", f.file))
            })
            .collect();
        globbed.dedup();
        found.extend(globbed);
        found.extend(unmarked_writes(&funcs, file).1);
        for (i, func) in funcs.iter().enumerate() {
            if !func.has_point() || file.is_some_and(|f| f != func.file) {
                continue;
            }
            let scanned = scan(func, &reach, &idx, i);
            writes += scanned.writes;
            for (n, text) in scanned.superseded.into_iter().chain(scanned.left) {
                if !KEPT.iter().any(|(f, t, _)| *f == func.file && *t == text) {
                    found.push(format!("{}:{n}: {text}", func.file));
                }
            }
            found.extend(thread_starts(func));
            found.extend(starter_calls(func, i, &idx, &starters));
            for (n, text, name) in scanned.unplaced {
                found.push(format!(
                    "{}:{n}: {text}: the guard can't tell whether `{name}` writes what a \
                     handover keeps (a function by that name does): put a fault point \
                     after it, or name it in KEPT if it doesn't write",
                    func.file
                ));
            }
        }
        (found, writes, reach)
    };
    (found, writes, funcs, reach)
}

/// What starts a thread, or something that may: a step of a handover
/// starts one only through `app::landing::spawn_worker`, which gives it a
/// step of its own, so the run-time check sees its writes.
const THREAD_STARTS: &str =
    r"(?:\b|\.)(?:spawn|spawn_scoped|scope|build_parallel)\s*\(|thread::Builder";

/// Whether `func` starts a thread itself, read precisely: std's
/// `thread::spawn`, `thread::scope` or `thread::Builder` however its
/// file imports or renames them, a scope's `spawn_scoped`, or the
/// `ignore` crate's pool (`build_parallel`). `spawn_worker` is the one
/// way a step may start a thread, so it starts none here.
fn starts_a_thread(func: &Func) -> bool {
    if func.file == "src/app/landing.rs" && func.name == "spawn_worker" {
        return false;
    }
    starts_a_thread_itself(func) && !listed_thread(func)
}

/// Whether `func` is in [`NOT_HANDOVER_THREADS`].
fn listed_thread(func: &Func) -> bool {
    NOT_HANDOVER_THREADS
        .iter()
        .any(|(f, n, _, _)| *f == func.file && *n == func.name)
}

/// Whether `func`'s own lines start a thread (see [`starts_a_thread`]).
fn starts_a_thread_itself(func: &Func) -> bool {
    func.lines.iter().any(|(_, _, bare, calls)| {
        bare.contains("thread::Builder")
            || calls.iter().any(|(path, name)| {
                matches!(name.as_str(), "spawn_scoped" | "build_parallel")
                    || (path.as_deref() == Some("thread")
                        && matches!(name.as_str(), "spawn" | "scope"))
            })
    })
}

/// The index in `s`, which opens with `open`, of the `close` that
/// matches it, or `s`'s length.
fn closing(s: &str, open: char, close: char) -> usize {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    s.len()
}

/// `s` split at each `sep` outside brackets, blanks dropped.
fn top_level(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out.retain(|p| !p.trim().is_empty());
    out
}

/// Whether bounds `b` (`A + B<…> + 'a`) name a trait that runs code: any
/// but [`DATA_TRAITS`].
fn code_trait(b: &str) -> bool {
    top_level(b, '+').into_iter().any(|part| {
        let part = part.trim().trim_start_matches('?');
        let part = match part.strip_prefix("for") {
            Some(p) if p.trim_start().starts_with('<') => {
                let p = p.trim_start();
                p.get(closing(p, '<', '>') + 1..)
                    .unwrap_or_default()
                    .trim_start()
            }
            _ => part,
        };
        if part.starts_with('\'') {
            return false;
        }
        let path = part.split(['<', '(']).next().unwrap_or_default().trim();
        let name = path.rsplit("::").next().unwrap_or_default();
        !name.is_empty() && !DATA_TRAITS.contains(&name)
    })
}

/// Whether type `ty` hands code to run: a function pointer, `impl` or
/// `dyn` of a trait that runs code, a generic whose `bounds` name one, or
/// an alias in `callable`.
fn runs_code(ty: &str, bounds: &HashMap<String, String>, callable: &HashSet<String>) -> bool {
    static WORD: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[A-Za-z_][A-Za-z0-9_]*").unwrap());
    for w in WORD.find_iter(ty) {
        let name = w.as_str();
        if name == "fn" && ty[w.end()..].trim_start().starts_with('(') {
            return true;
        }
        if matches!(name, "impl" | "dyn") {
            let rest = &ty[w.end()..];
            let end = rest
                .char_indices()
                .scan(0i32, |depth, (i, c)| {
                    match c {
                        '(' | '<' | '[' => *depth += 1,
                        ')' | '>' | ']' => *depth -= 1,
                        _ => {}
                    }
                    Some((i, *depth < 0 || (*depth == 0 && c == ',')))
                })
                .find(|(_, done)| *done)
                .map_or(rest.len(), |(i, _)| i);
            if code_trait(&rest[..end]) {
                return true;
            }
        }
        if bounds.get(name).is_some_and(|b| code_trait(b)) || callable.contains(name) {
            return true;
        }
    }
    false
}

/// The parameters of `sig`, a function's signature, that hand it code to
/// run (see [`runs_code`]).
fn handed(sig: &str, callable: &HashSet<String>) -> Vec<String> {
    let sig = sig.replace("->", "\u{2192}");
    let Some(at) = sig.find("fn ") else {
        return Vec::new();
    };
    let rest = sig[at + 3..]
        .trim_start()
        .trim_start_matches(|c: char| c.is_alphanumeric() || c == '_')
        .trim_start();
    let (generics, rest) = if rest.starts_with('<') {
        let close = closing(rest, '<', '>');
        (
            rest.get(1..close).unwrap_or_default(),
            rest.get(close + 1..).unwrap_or_default(),
        )
    } else {
        ("", rest)
    };
    let Some(open) = rest.find('(') else {
        return Vec::new();
    };
    let r = &rest[open..];
    let close = closing(r, '(', ')');
    let params = r.get(1..close).unwrap_or_default();
    let tail = r.get(close + 1..).unwrap_or_default();
    let clause = tail.find("where").map_or("", |w| &tail[w + 5..]);
    let mut bounds: HashMap<String, String> = HashMap::new();
    for g in top_level(generics, ',')
        .into_iter()
        .chain(top_level(clause, ','))
    {
        if let Some((n, b)) = g.split_once(':') {
            let all = bounds.entry(n.trim().to_string()).or_default();
            all.push_str(" + ");
            all.push_str(b);
        }
    }
    top_level(params, ',')
        .into_iter()
        .filter_map(|p| p.split_once(':'))
        .map(|(pat, ty)| (pat.trim().trim_start_matches("mut ").trim(), ty))
        .filter(|(pat, ty)| *pat != "self" && runs_code(ty, &bounds, callable))
        .map(|(pat, _)| pat.to_string())
        .collect()
}

/// The names of the types, traits and aliases `src/` defines.
fn src_types() -> &'static HashSet<String> {
    static TYPES: LazyLock<HashSet<String>> =
        LazyLock::new(|| TREE.iter().flat_map(|s| s.types.clone()).collect());
    &TYPES
}

/// The type aliases in `bare`, a file's text [`emptied`], each with the type
/// it stands for.
fn aliases_in(bare: &str) -> Vec<(String, String)> {
    static ALIAS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\btype\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^=;]*>)?\s*=\s*([^;]+);")
            .unwrap()
    });
    ALIAS
        .captures_iter(bare)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect()
}

/// The type aliases in `src/` for a type that hands code to run, each
/// file's production code read from `replaced` when it is there.
fn callable_aliases(replaced: &[(&str, &str)]) -> HashSet<String> {
    let found: Vec<(String, String)> = TREE
        .iter()
        .filter_map(|s| s.code.as_ref().map(|code| (&s.file, code)))
        .flat_map(
            |(file, code)| match replaced.iter().find(|(f, _)| f == file) {
                Some((_, src)) => aliases_in(&emptied(src)),
                None => code.aliases.clone(),
            },
        )
        .collect();
    let mut callable = HashSet::new();
    loop {
        let before = callable.len();
        for (name, ty) in &found {
            if runs_code(ty, &HashMap::new(), &callable) {
                callable.insert(name.clone());
            }
        }
        if callable.len() == before {
            return callable;
        }
    }
}

/// #1423, fail closed: each parameter of a listed starter in `threads`
/// that hands its thread code to run is in `work` with a claim of what
/// that code does, and each entry of `work` still names one.
fn unnamed_handed_work(
    funcs: &[Arc<Func>],
    threads: &[(&str, &str, bool, &str)],
    work: &[(&str, &str, &str, &str)],
    callable: &HashSet<String>,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut takes: Vec<(String, String, String)> = Vec::new();
    for (f, n, _, _) in threads {
        for func in funcs
            .iter()
            .filter(|x| x.file == *f && x.name == *n && starts_a_thread_itself(x))
        {
            for p in handed(&func.signature, callable) {
                if !work
                    .iter()
                    .any(|(wf, wn, wp, _)| wf == f && wn == n && *wp == p)
                {
                    wrong.push(format!(
                        "{f}: `{n}` takes `{p}`, code its thread may run: start the thread \
                         through `app::landing::spawn_worker`, or name in HANDED_WORK what \
                         `{p}` does at each call site"
                    ));
                }
                takes.push(((*f).to_string(), (*n).to_string(), p));
            }
        }
    }
    for (f, n, p, what) in work {
        if !takes
            .iter()
            .any(|(tf, tn, tp)| tf == f && tn == n && tp == p)
        {
            wrong.push(format!(
                "{f}: `{n}`'s `{p}` is in HANDED_WORK, but no listed starter takes it"
            ));
        }
        if what.trim().is_empty() || VAGUE.iter().any(|v| what.contains(v)) {
            wrong.push(format!(
                "{f}: `{n}`'s `{p}`: say what its code does, not \"{what}\""
            ));
        }
    }
    wrong
}

/// The functions that reach a marked write (`handover_fault::wrote`),
/// each itself or through the functions it calls.
fn writing(idx: &Index) -> HashSet<usize> {
    let mut set: HashSet<usize> = (0..idx.funcs.len())
        .filter(|&i| {
            idx.funcs[i]
                .lines
                .iter()
                .any(|(_, _, bare, _)| bare.contains("handover_fault::wrote("))
        })
        .collect();
    loop {
        let before = set.len();
        for i in 0..idx.funcs.len() {
            if set.contains(&i) {
                continue;
            }
            let calls = idx.read[i]
                .iter()
                .flat_map(|r| callees(&r.named, idx, &set, Purpose::Write).0);
            if calls.into_iter().any(|c| c != i && set.contains(&c)) {
                set.insert(i);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

/// #1423, fail closed: every function in `src/` that starts a thread
/// itself is `spawn_worker` or in [`NOT_HANDOVER_THREADS`], whose entries
/// all still start one; and each entry says truly whether it reaches a
/// marked write, so a reason can't go stale when its thread starts
/// writing; and each parameter of one that hands its thread code to run
/// is in [`HANDED_WORK`] with what that code does.
#[test]
fn every_thread_start_is_spawn_worker_or_named_as_no_handovers() {
    let funcs = functions(&[]);
    let idx = Index::new(&funcs);
    let writes = writing(&idx);
    let starting: Vec<usize> = (0..funcs.len())
        .filter(|&i| starts_a_thread_itself(&funcs[i]))
        .filter(|&i| !(funcs[i].file == "src/app/landing.rs" && funcs[i].name == "spawn_worker"))
        .collect();
    assert!(
        starting.len() >= 40,
        "only {} thread starts read: the guard reads the wrong text",
        starting.len()
    );
    let mut wrong = Vec::new();
    for &i in &starting {
        let (f, n) = (&funcs[i].file, &funcs[i].name);
        match NOT_HANDOVER_THREADS
            .iter()
            .find(|(lf, ln, _, _)| lf == f && ln == n)
        {
            None => wrong.push(format!(
                "{f}: `{n}` starts a thread: start it through `app::landing::spawn_worker`, \
                 or name it in NOT_HANDOVER_THREADS with what its thread writes"
            )),
            Some((_, _, said, _)) if *said != writes.contains(&i) => wrong.push(format!(
                "{f}: `{n}` is listed as {} a marked write, but it {}",
                if *said { "reaching" } else { "not reaching" },
                if writes.contains(&i) {
                    "does"
                } else {
                    "doesn't"
                }
            )),
            Some(_) => {}
        }
    }
    wrong.extend(unnamed_handed_work(
        &funcs,
        NOT_HANDOVER_THREADS,
        HANDED_WORK,
        &callable_aliases(&[]),
    ));
    for (f, n, _, _) in NOT_HANDOVER_THREADS {
        if !starting
            .iter()
            .any(|&i| funcs[i].file == *f && funcs[i].name == *n)
        {
            wrong.push(format!(
                "{f}: `{n}` is in NOT_HANDOVER_THREADS but starts no thread"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// #1423: the parameters that hand a thread code to run are read from a
/// signature, however the code is typed.
#[test]
fn a_signature_says_which_parameters_hand_a_thread_code() {
    let aliases: HashSet<String> = ["Job".to_string()].into();
    for (sig, want) in [
        ("fn a(path: &Path, n: u32) {", vec![]),
        (
            "pub fn b<T: Send + 'static>(t: T, v: Vec<T>) -> T {",
            vec![],
        ),
        ("fn c(work: Box<dyn FnOnce() + Send>) {", vec!["work"]),
        (
            "fn d(&self, write: impl FnOnce() -> Result<(), String> + Send + 'static) {",
            vec!["write"],
        ),
        ("fn e(f: fn(u8) -> u8, g: Option<fn()>) {", vec!["f", "g"]),
        (
            "fn f<W>(wake: W, ceiling: Duration) -> Self where W: Fn() + Send + 'static, {",
            vec!["wake"],
        ),
        (
            "fn g<R: Refresh<Update = U>>(path: PathBuf, source: R) -> Self {",
            vec!["source"],
        ),
        (
            "fn h(mut writer: Box<dyn Write + Send>, n: Option<Box<dyn Write>>) {",
            vec!["writer", "n"],
        ),
        ("fn i(job: Job, other: Jobs) {", vec!["job"]),
        ("fn j(x: impl AsRef<Path>) {", vec!["x"]),
        ("fn k(x: impl Into<String> + Clone) {", vec!["x"]),
        (
            "fn l(x: &dyn std::fmt::Debug, y: Box<dyn Send + Sync>) {",
            vec![],
        ),
    ] {
        assert_eq!(handed(sig, &aliases), want, "{sig}");
    }
}

/// #1423, the round-9 rule: a listed starter that takes its thread's
/// work as a parameter fails the guard until the work is named, even
/// when the reach analysis can't see the work at all (a function pointer
/// named by a `static` in another file, passed by value from a step).
#[test]
fn a_listed_starter_handed_work_from_another_file_fails_until_it_is_named() {
    let util = crate::guard_support::production_half(include_str!("../app/util.rs"));
    let moved = crate::guard_support::production_half(include_str!("../app/project_move.rs"));
    let sessions = crate::guard_support::production_half(include_str!("../state/sessions/mod.rs"));
    let anchor = "        handover_fault::reached(Point::MoveResaved);\n    }\n";
    assert!(moved.contains(anchor), "let_project_go has its anchor");
    let util = format!(
        "{util}\npub(super) fn start_in_background(work: fn()) {{\n    std::thread::spawn(work);\n}}\n\n\
         pub(super) fn start_boxed(work: Box<dyn FnOnce() + Send>) {{\n    std::thread::spawn(work);\n}}\n"
    );
    let sessions = format!(
        "{sessions}\npub static RESAVE: fn() = || {{\n    let _ = save_session_durably(&Manifest::default());\n}};\n"
    );
    let moved = moved.replacen(
        anchor,
        "        handover_fault::reached(Point::MoveResaved);\n        \
         super::util::start_in_background(crate::state::sessions::RESAVE);\n    }\n",
        1,
    );
    let replaced = [
        ("src/app/util.rs", util.as_str()),
        ("src/app/project_move.rs", moved.as_str()),
        ("src/state/sessions/mod.rs", sessions.as_str()),
    ];
    let funcs = functions(&replaced);
    let idx = Index::new(&funcs);
    let (reach, writes) = (reaching(&idx), writing(&idx));
    let at = |file: &str, name: &str| {
        (0..funcs.len())
            .find(|&i| funcs[i].file == file && funcs[i].name == name)
            .unwrap()
    };
    let step = at("src/app/project_move.rs", "let_project_go");
    let scanned = scan(&funcs[step], &reach, &idx, step);
    assert!(
        scanned.left.is_none() && scanned.unplaced.is_empty(),
        "the reach analysis saw the work, so this case doesn't need the rule"
    );
    for name in ["start_in_background", "start_boxed"] {
        assert!(
            !writes.contains(&at("src/app/util.rs", name)),
            "{name} reaches no write, so a `false` flag holds"
        );
    }
    let mut threads = NOT_HANDOVER_THREADS.to_vec();
    threads.push((
        "src/app/util.rs",
        "start_in_background",
        false,
        "starts what it is given",
    ));
    threads.push((
        "src/app/util.rs",
        "start_boxed",
        false,
        "starts what it is given",
    ));
    let callable = callable_aliases(&replaced);
    let wrong = unnamed_handed_work(&funcs, &threads, HANDED_WORK, &callable);
    for name in ["start_in_background", "start_boxed"] {
        assert!(
            wrong
                .iter()
                .any(|w| w.contains(&format!("`{name}` takes `work`"))),
            "{name}'s handed work passed: {wrong:#?}"
        );
    }
    let mut work = HANDED_WORK.to_vec();
    work.push((
        "src/app/util.rs",
        "start_in_background",
        "work",
        "runs anything",
    ));
    work.push((
        "src/app/util.rs",
        "start_boxed",
        "work",
        "sends one wake to the loop",
    ));
    work.push((
        "src/app/util.rs",
        "gone",
        "work",
        "sends one wake to the loop",
    ));
    let wrong = unnamed_handed_work(&funcs, &threads, &work, &callable);
    assert_eq!(wrong.len(), 2, "{wrong:#?}");
    assert!(
        wrong.iter().any(|w| w.contains("say what its code does")),
        "{wrong:#?}"
    );
    assert!(
        wrong.iter().any(|w| w.contains("`gone`'s `work`")),
        "{wrong:#?}"
    );
}

/// The functions that start a thread, each itself or through a call to
/// one that does, as [`reaching`] finds the writes: a step may call none
/// of them but `spawn_worker`.
fn starting(idx: &Index) -> HashSet<usize> {
    let mut set: HashSet<usize> = (0..idx.funcs.len())
        .filter(|&i| starts_a_thread(&idx.funcs[i]))
        .collect();
    loop {
        let before = set.len();
        for i in 0..idx.funcs.len() {
            if set.contains(&i)
                || (idx.funcs[i].file == "src/app/landing.rs"
                    && idx.funcs[i].name == "spawn_worker")
            {
                continue;
            }
            let calls = idx.read[i]
                .iter()
                .flat_map(|r| callees(&r.named, idx, &set, Purpose::Start).0);
            if calls.into_iter().any(|c| c != i && set.contains(&c)) {
                set.insert(i);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

/// Each line of the step `func` that calls a function that starts a
/// thread ([`starting`]), or a name the guard can't place that one such
/// function has.
fn starter_calls(func: &Func, me: usize, idx: &Index, starters: &HashSet<usize>) -> Vec<String> {
    let mut found = Vec::new();
    for read in &idx.read[me] {
        if read.probe {
            continue;
        }
        let (n, line, _, _) = &func.lines[read.at];
        let (resolved, unplaced) = callees(&read.named, idx, starters, Purpose::Start);
        let starts = resolved.iter().any(|c| *c != me && starters.contains(c));
        if starts || !unplaced.is_empty() {
            found.push(format!(
                "{}:{n}: {line}: a step of a handover calls a function that starts a \
                 thread{}, which no step's check reaches: start it through \
                 `app::landing::spawn_worker`",
                func.file,
                if starts {
                    String::new()
                } else {
                    format!(
                        " (the guard can't tell which `{}` this is)",
                        unplaced.join("`, `")
                    )
                }
            ));
        }
    }
    found
}

/// Each line of the step `func` that starts, or may start, a thread other
/// than through `spawn_worker`: the session jar's process start in
/// `session::start_in` alone is kept, matched by its command, the
/// `spyc_jar::spawn::Spawn::new` the `let command` before it builds.
/// The session jar's start in `session::start_in`, as its line reads.
const SESSION_JAR_START: &str = "let mut jar = crate::fork_lock::forking(|| command.spawn())";

fn thread_starts(func: &Func) -> Vec<String> {
    static START: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(THREAD_STARTS).unwrap());
    let mut found = Vec::new();
    for (i, (n, line, bare, _)) in func.lines.iter().enumerate() {
        if !START.is_match(bare) {
            continue;
        }
        let command = func.file == "src/pane/jar/session.rs"
            && func.name == "start_in"
            && bare == SESSION_JAR_START
            && KEPT.iter().any(|(f, t, _)| *f == func.file && *t == bare)
            && func.lines[..i]
                .iter()
                .position(|(_, _, b, _)| b.starts_with("let command = tied("))
                .is_some_and(|at| {
                    func.lines[at..i]
                        .iter()
                        .take_while(|(_, _, b, _)| !b.ends_with(';'))
                        .chain(
                            func.lines[at..i]
                                .iter()
                                .find(|(_, _, b, _)| b.ends_with(';')),
                        )
                        .any(|(_, _, b, _)| b.contains("spyc_jar::spawn::Spawn::new("))
                });
        if !command {
            found.push(format!(
                "{}:{n}: {line}: a step of a handover starts a thread here, which no \
                 step's check reaches: start it through `app::landing::spawn_worker`",
                func.file
            ));
        }
    }
    found
}

/// [`offenders`] in `file`, read as `src`.
fn unmarked(file: &str, src: &str) -> (Vec<String>, usize) {
    let (found, writes, _, _) = offenders(Some(file), &[(file, src)]);
    (found, writes)
}

/// #1423: every write and release in a handover is followed by a named point,
/// so a test can crash spyc just after it. A write is known by what it
/// reaches, in any file: the guard reads every function in `src/` and follows
/// each call to the files that keep the sessions, tokens and jars. Fails
/// closed: it must find the handover's steps and the writes it knows are
/// there, and every kept site must still be one.
#[test]
fn every_handover_write_and_release_is_followed_by_a_fault_point() {
    let (found, writes, funcs, reach) = offenders(None, &[]);
    let steps = funcs.iter().filter(|f| f.has_point()).count();
    assert!(
        steps >= 10,
        "only {steps} handover steps read: the guard reads the wrong text"
    );
    assert!(
        writes >= 15,
        "only {writes} writes read: the guard reads the wrong text"
    );
    for (file, name) in [
        ("src/state/sessions/mod.rs", "save_session_durably"),
        ("src/state/sessions/mod.rs", "remove_session"),
        ("src/pane/jar/tokens.rs", "save"),
        ("src/pane/jar/tokens.rs", "forget"),
        ("src/pane/jar/session.rs", "start"),
        ("src/pane/jar/session.rs", "write_name"),
        ("src/pane/pty_host/jarred.rs", "sever_jar"),
    ] {
        assert!(
            reach
                .iter()
                .any(|&i| funcs[i].file == file && funcs[i].name == name),
            "{file}: {name} isn't known to write: the guard reads the wrong text"
        );
    }
    assert!(
        found.is_empty(),
        "a handover writes or lets a jar go with no fault point after it \
         (`handover_fault::reached`):\n{}",
        found.join("\n")
    );
    for (file, text, why) in KEPT {
        assert!(
            funcs
                .iter()
                .filter(|f| f.file == *file && f.has_point())
                .any(|f| f.lines.iter().any(|(_, l, _, _)| l == text)),
            "a kept site no longer matches: {file}: {text} ({why})"
        );
    }
}

/// The handovers' code: every file with a step of one, whole.
fn sources() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<String> = functions(&[])
        .into_iter()
        .filter(|f| f.has_point())
        .map(|f| f.file.clone())
        .collect();
    files.dedup();
    files
        .into_iter()
        .map(|file| {
            let text = std::fs::read_to_string(root.join(&file)).unwrap();
            let code = crate::guard_support::production_half(&text);
            (file, code)
        })
        .collect()
}

/// Every point is reached somewhere in the handovers' code, and the tests
/// crash spyc at each one: a point nothing reaches, or no test kills spyc at,
/// proves nothing.
#[test]
fn every_fault_point_is_placed_and_has_a_case() {
    let enum_body = include_str!("../handover_fault.rs");
    let at = enum_body.find("pub enum Point {").expect("the enum");
    let variants = enum_body[at..]
        .lines()
        .skip(1)
        .take_while(|l| l.trim() != "}")
        .count();
    assert_eq!(variants, ALL.len(), "`ALL` doesn't list every point");
    let code: String = sources().into_iter().map(|(_, s)| s).collect();
    let cases = [
        include_str!("../../tests/handover_faults.rs"),
        include_str!("../../tests/handover_faults/restarted.rs"),
        include_str!("../../tests/handover_faults/mark_kept.rs"),
    ];
    assert!(
        cases.iter().all(|c| c.contains("#[test]")),
        "no case read in tests/handover_faults.rs, its restarted.rs or its mark_kept.rs"
    );
    let cases = cases.concat();
    for point in ALL {
        let variant = format!("Point::{point:?}");
        assert!(
            code.contains(&variant),
            "{variant} is reached nowhere in the handovers"
        );
        let (whole, nth) = (
            format!("\"{}\"", point.name()),
            format!("\"{}:", point.name()),
        );
        assert!(
            cases.contains(&whole) || cases.contains(&nth),
            "no case in tests/handover_faults.rs kills spyc at {whole}"
        );
    }
}

/// #1423: the guard knows a write or a release by what it reaches, not by
/// how it is spelled. A write through `std::fs::write`, through a
/// session helper no list names (`write_name`), through a helper in
/// another file that ends a jar (`orphans::discard`), through a plain,
/// nested, renamed or glob import of a function, a type or a module, a
/// re-export, or a release passed as a value, each put in a handover with no
/// point after it, is found.
#[test]
fn the_guard_finds_a_write_by_what_it_reaches() {
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    let anchor = "        self.clean_all_staging();\n";
    assert!(detach.contains(anchor), "release_jars has its anchor");
    let mut missed = Vec::new();
    for (head, lines) in [
        ("", vec!["let _ = std::fs::write(\"x\", b\"x\");"]),
        (
            "",
            vec![
                "let _ = crate::pane::jar::session::write_name(std::path::Path::new(\"x\"), \"x\");",
            ],
        ),
        (
            "",
            vec!["let _ = crate::pane::jar::orphans::discard(None, std::path::Path::new(\"x\"));"],
        ),
        (
            "use crate::state::sessions::save_session_durably as keep_it;\n",
            vec!["let _ = keep_it(&manifest);"],
        ),
        (
            "",
            vec![
                "self.runtime.background_tasks.tasks.iter().map(|t| &t.host).for_each(crate::pane::pty_host::PtyHost::sever_jar);",
            ],
        ),
        (
            "use crate::pane::pty_host::PtyHost as Host;\n",
            vec![
                "self.runtime.background_tasks.tasks.iter().map(|t| &t.host).for_each(Host::sever_jar);",
            ],
        ),
        (
            "use crate::pane::jar::tokens as jar_tokens;\n",
            vec!["let _ = jar_tokens::save(place, &socket, &token);"],
        ),
        (
            "use crate::pane::jar::tokens::*;\n",
            vec!["let _ = save(place, &socket, &token);"],
        ),
        (
            "use crate::pane::jar::session::start;\n",
            vec!["let _ = start(&place, &name, &token);"],
        ),
        (
            "use crate::pane::jar::{session::{start}, place};\n",
            vec!["let _ = start(&place, &name, &token);"],
        ),
        (
            "use crate::pane::jar::{session::{start as begin}, place};\n",
            vec!["let _ = begin(&place, &name, &token);"],
        ),
        (
            "",
            vec![
                "let f = crate::pane::jar::session::start;",
                "let _ = f(&place, &name, &token);",
            ],
        ),
        (
            "",
            vec!["let _ = crate::pane::jar::start_session(&place, &name, &token);"],
        ),
        (
            "",
            vec![
                "let late = self.build_manifest();",
                "let _ = std::thread::Builder::new().spawn(move || { let _ = late.save(); });",
            ],
        ),
        (
            "",
            vec![
                "let late = self.build_manifest();",
                "std::thread::scope(|s| { s.spawn(|| { let _ = late.save(); }); });",
            ],
        ),
        (
            "fn in_background(work: impl FnOnce() + Send + 'static) {\n    std::thread::spawn(work);\n}\n",
            vec![
                "let late = self.build_manifest();",
                "in_background(move || { let _ = late.save(); });",
            ],
        ),
        (
            "fn stash_session(json: &str) {\n    if let Some(dir) = crate::state::sessions::sessions_dir() {\n        let _ = std::fs::write(dir.join(\"stash.tmp\"), json);\n    }\n}\n",
            vec!["stash_session(\"{}\");"],
        ),
    ] {
        let body = lines
            .iter()
            .fold(String::new(), |body, &l| body + "        " + l + "\n");
        let mutated = format!(
            "{head}{}",
            detach.replacen(anchor, &format!("{body}{anchor}"), 1)
        );
        let (found, _) = unmarked("src/app/detach.rs", &mutated);
        let heads: Vec<&str> = head
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if !found
            .iter()
            .any(|f| lines.iter().chain(&heads).any(|l| f.contains(l)))
        {
            missed.push(format!("{head}{}", lines.join(" ")));
        }
    }
    assert!(missed.is_empty(), "the guard missed: {missed:#?}");
}

/// What the tests below plant: a method that saves the session, by a name
/// other functions have (`Marks::save`, …).
const MANIFEST_SAVE: &str = "impl crate::state::sessions::Manifest {\n    \
    pub fn save(&self) -> std::io::Result<()> {\n        \
    crate::state::sessions::save_session_durably(self)\n    }\n}\n";

/// #1423: a method call that saves the session, by a name functions that
/// write nothing also have, is a write.
#[test]
fn a_method_call_that_writes_is_a_write_whatever_shares_its_name() {
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    let anchor = "        self.clean_all_staging();\n";
    assert!(detach.contains(anchor), "release_jars has its anchor");
    let write = "let _ = manifest.save();";
    let mutated = format!(
        "{MANIFEST_SAVE}{}",
        detach.replacen(anchor, &format!("        {write}\n{anchor}"), 1)
    );
    let (found, _) = unmarked("src/app/detach.rs", &mutated);
    assert!(
        found
            .iter()
            .any(|f| f.ends_with(write) && !f.contains("can't tell")),
        "the method's write wasn't read as one: {found:#?}"
    );
}

/// #1423: the method is planted in `manifest.rs`, the call in a handover's
/// step. The guard can't type `manifest` or `late`, so each is a write by its
/// one hop to a function by its name that writes.
#[test]
fn a_method_in_another_file_that_writes_is_a_write_by_its_name() {
    let manifest =
        crate::guard_support::production_half(include_str!("../state/sessions/manifest.rs"));
    let manifest = format!(
        "{manifest}\nimpl Manifest {{\n    pub fn save(&self) -> std::io::Result<()> {{\n        \
         super::save_session_durably(self)\n    }}\n}}\n"
    );
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    let moved = crate::guard_support::production_half(include_str!("../app/project_move.rs"));
    let (in_detach, in_move) = (
        "let _ = manifest.save();",
        "go(Box::new(move || { let _ = late.save(); }));",
    );
    let release = "        self.clean_all_staging();\n";
    let resaved = "        handover_fault::reached(Point::MoveResaved);\n    }\n";
    assert!(
        detach.contains(release) && moved.contains(resaved),
        "the anchors hold"
    );
    let detach = detach.replacen(release, &format!("        {in_detach}\n{release}"), 1);
    let moved = moved.replacen(
        resaved,
        &format!(
            "        handover_fault::reached(Point::MoveResaved);\n        \
             let late = self.build_manifest();\n        \
             if let Some(go) = super::util::START.get() {{\n            {in_move}\n        }}\n    }}\n"
        ),
        1,
    );
    for (file, src, write) in [
        ("src/app/detach.rs", &detach, in_detach),
        ("src/app/project_move.rs", &moved, in_move),
    ] {
        let (found, _, _, _) = offenders(
            Some(file),
            &[(file, src), ("src/state/sessions/manifest.rs", &manifest)],
        );
        assert!(
            found
                .iter()
                .any(|f| f.ends_with(write) && !f.contains("can't tell")),
            "{file}: the method's write wasn't read as one: {found:#?}"
        );
    }
}

/// #1423: a path through a type spyc doesn't define (`Box::new`) can
/// only be a method spyc implements for that type, so it is read as a
/// method call, not as a name the guard can't place; a path through one
/// of spyc's types still is one.
#[test]
fn a_path_through_a_type_spyc_doesnt_define_is_read_as_a_method() {
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    let anchor = "        self.clean_all_staging();\n";
    assert!(detach.contains(anchor), "release_jars has its anchor");
    let writer = "fn new(m: &Manifest) {\n    \
                  let _ = crate::state::sessions::save_session_durably(m);\n}\n";
    for (line, flagged) in [
        ("let _ = Box::new(0);", false),
        ("let _ = Manifest::new();", true),
    ] {
        let mutated = format!(
            "{writer}{}",
            detach.replacen(anchor, &format!("        {line}\n{anchor}"), 1)
        );
        let (found, _) = unmarked("src/app/detach.rs", &mutated);
        assert_eq!(
            found.iter().any(|f| f.contains(line)),
            flagged,
            "{line}: {found:#?}"
        );
    }
}

/// #1423: work handed to a starter through a function pointer the guard can't
/// follow, as a closure whose method call writes the session, is read as a
/// write of the step that names it.
#[test]
fn a_closure_handed_through_a_stored_starter_is_the_steps_own_write() {
    let moved = crate::guard_support::production_half(include_str!("../app/project_move.rs"));
    let anchor = "        handover_fault::reached(Point::MoveResaved);\n    }\n";
    assert!(moved.contains(anchor), "let_project_go has its anchor");
    let write = "go(Box::new(move || { let _ = late.save(); }));";
    let probe = format!(
        "        handover_fault::reached(Point::MoveResaved);\n        \
         let late = self.build_manifest();\n        \
         if let Some(go) = super::util::START.get() {{\n            {write}\n        }}\n    }}\n"
    );
    let mutated = format!("{MANIFEST_SAVE}{}", moved.replacen(anchor, &probe, 1));
    let (found, _) = unmarked("src/app/project_move.rs", &mutated);
    assert!(
        found
            .iter()
            .any(|f| f.ends_with(write) && !f.contains("can't tell")),
        "the handed closure's write wasn't read as the step's: {found:#?}"
    );
}

#[test]
fn a_glob_import_of_a_watched_module_fails_the_guard() {
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    for module in ["crate::pane::jar::tokens", "crate::state::sessions"] {
        let mutated = format!("use {module}::*;\n{detach}");
        let (found, _) = unmarked("src/app/detach.rs", &mutated);
        let name = module.rsplit("::").next().unwrap_or_default();
        assert!(
            found.iter().any(|f| f.contains(&format!("{name}::*"))),
            "a glob import of {module} passed: {found:?}"
        );
    }
}

/// #1423: a plain import and a re-export are read as what they name, so
/// a write through either is a write (with a point owed after it), not
/// only a name the guard can't place.
#[test]
fn imports_and_re_exports_resolve_to_what_they_name() {
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    let anchor = "        self.clean_all_staging();\n";
    for (head, write) in [
        (
            "use crate::pane::jar::session::start;\n",
            "let _ = start(&place, &name, &token);",
        ),
        (
            "pub use crate::pane::jar::session::start as start_session;\n",
            "let _ = crate::app::detach::start_session(&place, &name, &token);",
        ),
    ] {
        let mutated = format!(
            "{head}{}",
            detach.replacen(anchor, &format!("        {write}\n{anchor}"), 1)
        );
        let (found, _) = unmarked("src/app/detach.rs", &mutated);
        assert!(
            found
                .iter()
                .any(|f| f.ends_with(write) && !f.contains("can't tell")),
            "{head}{write} wasn't read as a write: {found:#?}"
        );
    }
}

/// #1423: a `pub use` in another file is read as what it names, so a
/// write called through the re-export is a write.
#[test]
fn a_re_export_in_another_file_resolves_to_what_it_names() {
    let detach = crate::guard_support::production_half(include_str!("../app/detach.rs"));
    let jar = crate::guard_support::production_half(include_str!("../pane/jar/mod.rs"));
    let anchor = "        self.clean_all_staging();\n";
    let write = "let _ = crate::pane::jar::start_session(&place, &name, &token);";
    let detach = detach.replacen(anchor, &format!("        {write}\n{anchor}"), 1);
    let jar = format!("pub use session::start as start_session;\n{jar}");
    let (found, _, _, _) = offenders(
        Some("src/app/detach.rs"),
        &[
            ("src/app/detach.rs", &detach),
            ("src/pane/jar/mod.rs", &jar),
        ],
    );
    assert!(
        found
            .iter()
            .any(|f| f.ends_with(write) && !f.contains("can't tell")),
        "the re-export wasn't read as a write: {found:#?}"
    );
}

/// What changes a file: std's calls, and spyc's write helpers.
const CHANGES: &[&str] = &[
    "fs::write(",
    "fs::rename(",
    "fs::remove_file(",
    "fs::remove_dir",
    "fs::create_dir",
    "fs::copy(",
    "fs::hard_link(",
    "fs::set_permissions(",
    "fs::symlink(",
    "File::create(",
    "DirBuilder::new()",
    "write_atomic",
    "write_durable",
    "copy_atomic",
    "NamedTempFile::new",
    ".persist(",
    ".tempdir()",
    "tempfile::tempdir(",
    "private::write(",
    "private::write_synced(",
    "private::write_new(",
    "private::write_new_telling(",
    "private::remove(",
    "private::remove_tree(",
    "private::rename(",
    "private::make_dir(",
    "private::make_link(",
    "private::link_new(",
    "private::open_file(",
    "private::copy_in(",
    "private::temp_dir(",
];

/// Whether line `i` of `func` changes a file: a call of [`CHANGES`], an
/// `OpenOptions` that writes, creates, appends or truncates, or in the
/// jar's own files a jar started or its connection ended.
fn changes_a_file(func: &Func, i: usize) -> bool {
    let bare = &func.lines[i].2;
    if CHANGES.iter().any(|c| bare.contains(c)) {
        return true;
    }
    if matches!(
        func.file.as_str(),
        "src/pane/jar/mod.rs" | "src/pane/jar/session.rs" | "src/pane/earlier.rs"
    ) && (bare.contains(".spawn()") || bare.contains("out.abort()"))
    {
        return true;
    }
    bare.contains("OpenOptions::new()")
        && func.lines[i..].iter().take(8).any(|(_, _, b, _)| {
            [
                ".write(true)",
                ".create(true)",
                ".append(true)",
                ".truncate(true)",
                ".create_new(true)",
            ]
            .iter()
            .any(|w| b.contains(w))
        })
}

/// The functions of `funcs` (`file`'s alone when given) that change a
/// file, each with the first line that does; and those that neither tell
/// the run-time check (`handover_fault::wrote`) nor are in
/// [`NOT_HANDOVER`].
fn unmarked_writes(
    funcs: &[Arc<Func>],
    file: Option<&str>,
) -> (Vec<(String, String)>, Vec<String>) {
    let mut changing = Vec::new();
    let mut unmarked = Vec::new();
    for func in funcs {
        if file.is_some_and(|f| f != func.file) {
            continue;
        }
        let Some(i) = (0..func.lines.len()).find(|&i| changes_a_file(func, i)) else {
            continue;
        };
        changing.push((func.file.clone(), func.name.clone()));
        let tells = func
            .lines
            .iter()
            .any(|(_, _, bare, _)| bare.contains("handover_fault::wrote("));
        let named = NOT_HANDOVER
            .iter()
            .any(|(f, n, _)| *f == func.file && *n == func.name);
        if !tells && !named {
            let (n, line, _, _) = &func.lines[i];
            unmarked.push(format!(
                "{}:{n}: {line}: `{}` changes a file and neither tells \
                 `handover_fault::wrote` nor is in NOT_HANDOVER with why it is no \
                 handover's write",
                func.file, func.name
            ));
        }
    }
    (changing, unmarked)
}

/// #1423, fail closed across `src/`: every function that writes, creates,
/// renames or removes a file (found by what it does, std's calls and
/// spyc's write helpers alike) either tells the run-time check
/// (`handover_fault::wrote`) or is named in [`NOT_HANDOVER`] with why
/// what it changes is no handover's. A write a handover makes through a
/// helper in any file is then either checked at run time or listed.
#[test]
fn every_file_write_is_marked_or_named_as_no_handovers() {
    let funcs = functions(&[]);
    let (changing, unmarked) = unmarked_writes(&funcs, None);
    assert!(
        changing.len() >= 100,
        "only {} functions that change a file read: the guard reads the wrong text",
        changing.len()
    );
    assert!(unmarked.is_empty(), "{unmarked:#?}");
    let stale: Vec<_> = NOT_HANDOVER
        .iter()
        .filter(|(f, n, _)| !changing.iter().any(|(cf, cn)| cf == f && cn == n))
        .collect();
    assert!(
        stale.is_empty(),
        "named in NOT_HANDOVER but changes no file: {stale:#?}"
    );
}

/// #1423: every step of a handover (a function that names a point) opens
/// a run-time check (`handover_fault::step`), but `session::start_in`,
/// whose caller's step covers it (its jar's point is the caller's).
#[test]
fn every_handover_step_is_checked_at_run_time() {
    let steps: Vec<Arc<Func>> = functions(&[])
        .into_iter()
        .filter(|f| f.has_point())
        .collect();
    assert!(steps.len() >= 10, "only {} steps read", steps.len());
    let unchecked: Vec<String> = steps
        .iter()
        .filter(|f| !(f.file == "src/pane/jar/session.rs" && f.name == "start_in"))
        .filter(|f| {
            !f.lines
                .iter()
                .any(|(_, _, bare, _)| bare.contains("handover_fault::step()"))
        })
        .map(|f| format!("{}: {}", f.file, f.name))
        .collect();
    assert!(
        unchecked.is_empty(),
        "steps with no run-time check: {unchecked:#?}"
    );
}

/// The run-time check: a write in a step with no point after it fails at
/// the next write; a point clears it; outside a step nothing is checked.
#[test]
fn a_write_with_no_point_after_it_fails_at_the_next() {
    wrote(Wrote::Session);
    wrote(Wrote::Session);
    let step = step();
    wrote(Wrote::Released);
    reached(Point::DetachReleased);
    wrote(Wrote::Released);
    reached(Point::DetachReleased);
    drop(step);
    let caught = std::panic::catch_unwind(|| {
        let _step = super::step();
        wrote(Wrote::Session);
        wrote(Wrote::Released);
    });
    assert!(caught.is_err(), "two writes with no point between passed");
    let caught = std::panic::catch_unwind(|| {
        let _step = super::step();
        wrote(Wrote::Token);
    });
    assert!(caught.is_err(), "a step ended with a write pending");
    kept();
}

#[test]
fn the_variable_names_a_point_and_which_time() {
    assert_eq!(
        asked(Some("detach.saved")),
        Some(("detach.saved".into(), 1))
    );
    assert_eq!(
        asked(Some("move.released:2")),
        Some(("move.released".into(), 2))
    );
    assert_eq!(asked(Some("move.released:0")), None);
    assert_eq!(asked(Some("")), None);
    assert_eq!(asked(None), None);
}
