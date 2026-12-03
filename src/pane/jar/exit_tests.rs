//! The jar binary's exit statuses, each with one meaning (review finding
//! A2): the guard that keeps the holder's busy status apart from every
//! other exit of `spyc-jar`.

use std::collections::HashSet;
use std::path::Path;

use syn::visit::Visit;

use spyc_jar::cli::WIRE_NOT_SERVED;
use spyc_jar::upgrade::HOLDER_BUSY;

/// `jar::end`'s status for a panicking jar thread, which the guard reads by
/// name in `jar/end.rs`: `panicked_is_101` checks the file still sets it so.
const PANICKED: i32 = 101;

/// What a file's `use` items call `std::process` and its `exit`, and the
/// jar's `end` module and its `end`; and the functions the file defines.
#[derive(Default)]
struct Names {
    process: HashSet<String>,
    exit: HashSet<String>,
    end: HashSet<String>,
    end_module: HashSet<String>,
    defined: HashSet<String>,
}

impl Names {
    fn uses(&mut self, prefix: &mut Vec<String>, tree: &syn::UseTree) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.uses(prefix, &p.tree);
                prefix.pop();
            }
            syn::UseTree::Name(n) => self.name(prefix, &n.ident, &n.ident),
            syn::UseTree::Rename(r) => self.name(prefix, &r.ident, &r.rename),
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    self.uses(prefix, t);
                }
            }
            syn::UseTree::Glob(_) => {
                if prefix.last().is_some_and(|l| l == "process") {
                    self.exit.insert("exit".into());
                }
                if prefix.last().is_some_and(|l| l == "end") {
                    self.end.insert("end".into());
                }
            }
        }
    }

    fn name(&mut self, prefix: &[String], ident: &syn::Ident, called: &syn::Ident) {
        let last = prefix.last().map(String::as_str);
        if ident == "process" || (ident == "self" && last == Some("process")) {
            self.process.insert(called.to_string());
        }
        if ident == "exit" && last == Some("process") {
            self.exit.insert(called.to_string());
        }
        if ident == "end" && last == Some("end") {
            self.end.insert(called.to_string());
        } else if ident == "end" {
            self.end_module.insert(called.to_string());
        } else if ident == "self" && last == Some("end") {
            let called = called.to_string();
            self.end_module.insert(if called == "self" {
                "end".into()
            } else {
                called
            });
        }
    }
}

impl<'ast> Visit<'ast> for Names {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.uses(&mut Vec::new(), &item.tree);
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.defined.insert(item.sig.ident.to_string());
        syn::visit::visit_item_fn(self, item);
    }
}

struct Scan {
    file: String,
    names: Names,
    /// The function the visit is in.
    function: Option<String>,
    /// Each exit's status, or what it was given instead, and where.
    exits: Vec<(Result<i32, String>, String)>,
    holder: Vec<String>,
    /// Where `jar::end::end` hands its `code` to `exit`.
    helper: Vec<String>,
}

impl Scan {
    fn is_exit(&self, path: &syn::Path) -> bool {
        let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        match names.as_slice() {
            [one] => self.names.exit.contains(one),
            [.., module, last] => {
                last == "exit" && (module == "process" || self.names.process.contains(module))
            }
            [] => false,
        }
    }

    /// A call of `jar::end::end(socket, code)`, which exits with `code`:
    /// by its path, by a name a `use` gives it, or through a name a `use`
    /// gives its module.
    fn is_end(&self, path: &syn::Path) -> bool {
        let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        match names.as_slice() {
            [one] => self.names.end.contains(one),
            [.., module, last] => {
                last == "end" && (module == "end" || self.names.end_module.contains(module))
            }
            [] => false,
        }
    }

    /// A call named `end` that is neither the jar's `end` as far as the
    /// guard can tell nor a function of the file's own: one it can't place.
    fn is_unplaced_end(&self, path: &syn::Path) -> bool {
        let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        match names.as_slice() {
            [one] => one == "end" && !self.names.defined.contains(one),
            [.., last] => last == "end",
            [] => false,
        }
    }

    /// Whether `arg` is `end`'s own `code`, handed on to `exit`.
    fn is_ends_code(&self, arg: Option<&syn::Expr>) -> bool {
        self.file.ends_with("jar/end.rs")
            && self.function.as_deref() == Some("end")
            && matches!(arg, Some(syn::Expr::Path(a)) if a.path.is_ident("code"))
    }

    fn status(&mut self, arg: Option<&syn::Expr>, site: String) {
        let status = match arg {
            Some(syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Int(i),
                ..
            })) => i.base10_parse::<i32>().map_err(|e| e.to_string()),
            Some(syn::Expr::Path(a)) => {
                let last = a.path.segments.last().map(|s| s.ident.to_string());
                match last.as_deref() {
                    Some("HOLDER_BUSY") => {
                        self.holder.push(site);
                        return;
                    }
                    Some("WIRE_NOT_SERVED") => Ok(WIRE_NOT_SERVED),
                    // jar::end's panic status, in its own file only;
                    // `panicked_is_101` pins the value.
                    Some("PANICKED")
                        if a.path.segments.len() == 1 && self.file.ends_with("jar/end.rs") =>
                    {
                        Ok(PANICKED)
                    }
                    _ => Err(format!("a status named {}", last.unwrap_or_default())),
                }
            }
            _ => Err("a status that is neither a literal nor a name".into()),
        };
        self.exits.push((status, site));
    }
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let outer = self.function.replace(item.sig.ident.to_string());
        syn::visit::visit_item_fn(self, item);
        self.function = outer;
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*call.func {
            let line = p
                .path
                .segments
                .first()
                .map_or(0, |s| s.ident.span().start().line);
            let site = format!("{}:{line}", self.file);
            if self.is_exit(&p.path) {
                if self.is_ends_code(call.args.first()) {
                    self.helper.push(site);
                } else {
                    self.status(call.args.first(), site);
                }
            } else if self.is_end(&p.path) {
                self.status(call.args.iter().nth(1), site);
            } else if self.is_unplaced_end(&p.path) {
                self.exits.push((
                    Err("a call named `end` the guard can't place: call `…end::end`".into()),
                    site,
                ));
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

/// `text`, the production half of `file`, as the guard reads it: each exit
/// and each call of `jar::end::end`, with its status.
fn scan(file: &str, text: &str) -> Scan {
    let parsed = syn::parse_file(text).unwrap_or_else(|e| panic!("parsing {file}: {e}"));
    let mut names = Names::default();
    names.visit_file(&parsed);
    // The jar's own `end`, where it is defined: a bare call there is the
    // jar's end, not a function of the file's own.
    if file.ends_with("spyc-jar/src/jar/end.rs") {
        names.end.insert("end".into());
    }
    let mut scan = Scan {
        file: file.to_string(),
        names,
        function: None,
        exits: Vec::new(),
        holder: Vec::new(),
        helper: Vec::new(),
    };
    scan.visit_file(&parsed);
    scan
}

/// Each exit status the jar's binary gives means one thing (review finding
/// A2): a jar reads a holder that exits [`spyc_jar::upgrade::HOLDER_BUSY`]
/// before it answers as busy (reason 5), and any other early exit as failed
/// (7). A binary that exits with that status for another reason (an unknown
/// subcommand exits `WIRE_NOT_SERVED`, so a later binary without
/// `hold-handover` would) would be read as busy by every jar of this build.
/// So the holder's status is used at one `exit` only, and it differs from
/// every other status the binary gives: each `std::process::exit(..)` in
/// `crates/spyc-jar/src` and `src/bin/spyc-jar.rs`, 1 for `main`'s error,
/// 101 for a panic, and the shell's 126 and up.
///
/// Read from each file's syntax (`syn`), production code only. An exit is a
/// call of `process::exit` (`std::process` under any name a `use` gives
/// it) or of `exit` under any name a `use` of `std::process::exit`, or a
/// glob of `std::process`, gives it. Its status must be a literal,
/// `HOLDER_BUSY`, `WIRE_NOT_SERVED`, or `PANICKED` in `jar/end.rs` (pinned at
/// 101 by `panicked_is_101`); an exit whose status it can't read fails it. `jar::end::end(socket, code)`, which exits with `code`, is read
/// at each of its calls, by its path, by a name a `use` gives it or through a
/// name a `use` gives its module, and its own `exit(code)` is the one exit
/// whose status may be a variable. A call named `end` it can place neither as
/// the jar's nor as a function of the file's own fails it.
///
/// It can't see an exit inside a macro's tokens, `std::process::abort`, or a
/// `main` that returns an `ExitCode`; another helper that takes the status
/// as an argument fails it.
#[test]
fn the_holders_busy_status_is_no_other_exit_of_the_jar() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("src/bin/spyc-jar.rs")];
    let mut dirs = vec![root.join("crates/spyc-jar/src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "rs") {
                files.push(path);
            }
        }
    }
    // main's `Err`, and a panic.
    let mut others = vec![
        (1, "main returning an error".to_string()),
        (101, "a panic".to_string()),
    ];
    let mut holder_sites = Vec::new();
    let mut helper_sites = Vec::new();
    let mut unread = Vec::new();
    for path in &files {
        let text = crate::guard_support::production_half(&std::fs::read_to_string(path).unwrap());
        let scan = scan(&path.display().to_string(), &text);
        holder_sites.extend(scan.holder);
        helper_sites.extend(scan.helper);
        for (status, site) in scan.exits {
            match status {
                Ok(v) => others.push((v, site)),
                Err(what) => unread.push(format!("{site}: {what}")),
            }
        }
    }
    assert!(
        files.len() > 10 && others.len() >= 6,
        "only {} exits read in {} files: the guard reads the wrong text",
        others.len(),
        files.len()
    );
    assert_eq!(
        helper_sites.len(),
        1,
        "`jar::end::end` hands its code to one exit, read at its callers: {helper_sites:?}"
    );
    assert!(
        unread.is_empty(),
        "exits whose status the guard can't read: {unread:?}"
    );
    assert_eq!(
        holder_sites.len(),
        1,
        "the holder's busy status is given at one exit, the holder's: {holder_sites:?}"
    );
    assert!(
        (2..126).contains(&HOLDER_BUSY),
        "the holder's busy status {HOLDER_BUSY} is one a shell or a signal gives"
    );
    let same: Vec<_> = others.iter().filter(|(v, _)| *v == HOLDER_BUSY).collect();
    assert!(
        same.is_empty(),
        "the holder's busy status {HOLDER_BUSY} is also given by: {same:?}"
    );
}

/// `PANICKED` is read only in `jar/end.rs`, and only as a bare name; that
/// file still sets it to the value the guard reads it as.
#[test]
fn panicked_is_101() {
    let end = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/spyc-jar/src/jar/end.rs"),
    )
    .unwrap();
    assert!(
        end.contains("pub const PANICKED: i32 = 101;"),
        "jar/end.rs no longer sets PANICKED to {PANICKED}"
    );
    let read = |file: &str, src: &str| -> Vec<Result<i32, String>> {
        scan(file, src).exits.into_iter().map(|(s, _)| s).collect()
    };
    let call = "fn f() { std::process::exit(PANICKED); std::process::exit(x::PANICKED); }";
    assert_eq!(
        read("crates/spyc-jar/src/jar/end.rs", call),
        [Ok(PANICKED), Err("a status named PANICKED".into())]
    );
    assert_eq!(
        read("crates/spyc-jar/src/jar/conn.rs", call),
        [
            Err("a status named PANICKED".into()),
            Err("a status named PANICKED".into())
        ]
    );
}

/// `jar::end::end` is read at each call, however a `use` names it; a
/// function of the same name that isn't the jar's end is not (#1378).
#[test]
fn an_end_named_by_a_use_is_read_at_its_call() {
    for src in [
        "use super::end::end as finish; fn f(s: &Path) { finish(s, 71); }",
        "use super::end::end; fn f(s: &Path) { end(s, 71); }",
        "use crate::jar::end::{end}; fn f(s: &Path) { end(s, 71); }",
        "use super::end::{self as gone, end as finish}; fn f(s: &Path) { finish(s, 71); }",
        "use super::end::*; fn f(s: &Path) { end(s, 71); }",
        "use super::end as gone; fn f(s: &Path) { gone::end(s, 71); }",
        "use super::end::{self as gone}; fn f(s: &Path) { gone::end(s, 71); }",
        "use super::end; fn f(s: &Path) { end::end(s, 71); }",
    ] {
        let read = scan("crates/spyc-jar/src/jar/x.rs", src);
        let statuses: Vec<_> = read.exits.iter().map(|(s, _)| s.clone()).collect();
        assert_eq!(statuses, vec![Ok(71)], "{src}");
    }
    let read = scan(
        "crates/spyc-jar/src/held.rs",
        "fn end(h: &H) {} fn f(h: &H) { end(h); }",
    );
    assert!(read.exits.is_empty(), "a function of its own called end");
    // In the jar's own end.rs, its `end` is the jar's end.
    let read = scan(
        "crates/spyc-jar/src/jar/end.rs",
        "pub fn end(s: &Path, code: i32) {} fn f(s: &Path) { end(s, 71); }",
    );
    let statuses: Vec<_> = read.exits.iter().map(|(s, _)| s.clone()).collect();
    assert_eq!(statuses, vec![Ok(71)], "a bare end in the jar's end.rs");
    // A call named `end` the guard can't place fails it, rather than pass
    // unread.
    for src in [
        "fn f(s: &Path) { end(s, 71); }",
        "use other::thing as gone; fn f(s: &Path) { gone::end(s, 71); }",
    ] {
        let read = scan("crates/spyc-jar/src/jar/x.rs", src);
        assert!(
            read.exits.iter().any(|(s, _)| s.is_err()),
            "{src}: {:?}",
            read.exits
        );
    }
}
