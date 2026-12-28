//! Guard: a test writes a program it starts, and starts a process, only
//! through the lock in `src/fork_lock.rs`, which the library's tests reach as
//! `crate::fork_lock` and an integration test includes (#1883, #1891); and
//! nothing but the write or the start runs while the lock is held.
//!
//! The lock keeps a fork from holding a program open for writing, which
//! Linux then refuses to `exec` (`ETXTBSY`). A holder that runs anything
//! else can wait on another lock whose holder waits to fork, for ever
//! (#1891). Read with syn, in every file under `tests/`, and in the library:
//! its test code is a test module's whole file (`size_guard::is_test_module`,
//! or a file declared under a test cfg), and elsewhere each item under
//! `#[cfg(test)]` or `#[test]`.
//!
//! In test code:
//!
//! - std's `spawn()`, `status()` and `output()` with no arguments are
//!   refused: `Fork`'s `fork_spawn`, `fork_status` and `fork_output` take
//!   the lock;
//! - portable-pty's `spawn_command` is refused: `spawn_on`; and its
//!   `CommandBuilder::new`: `pty_command` (#1325);
//! - each name of [`TERMINALS`], in a call, an import or a macro, is refused:
//!   a program started as a terminal is opened keeps it (`openpty_unforked`,
//!   or the library's `pty_host::pty_for_a_test`);
//! - `fork_lock::writing` and `fork_lock::forking`, called or imported, are
//!   refused: a test hands its path, bytes or command to the lock's helpers,
//!   never a closure, so what it computes runs before the lock is taken;
//! - under `tests/` and in [`SHARED`], `Command::new` of a name with no `/`
//!   is refused: `tool` finds its full path, since macOS makes a process for
//!   each directory of `PATH` it tries, and those that find nothing outlive
//!   the start and the lock (#2561);
//! - under `tests/`, `fs::copy` is refused (`copy_program`), and a string
//!   that opens with `#!` (a script's first line) stands in the arguments of
//!   `write_file`, `append_file` or `write_program`: a script's text is made in
//!   the call that writes it, and one kept in a constant or a `let` and written
//!   later is refused;
//! - in the library, where test code holds scripts in constants and compares
//!   them, only a `#!` string an `fs::write(…)`, `write!`, `writeln!` or
//!   `.write_all(…)` writes is refused, and `fs::copy` isn't read.
//!
//! In spyc's own code, under `src/`, std's `spawn()` and `output()` stand
//! only in the lock: an integration test calls that code in its own process
//! (`spyc::remote::connect`), where its forks hold a test's program open as a
//! test's do. Each `fork_lock::forking` is handed
//! `|| x.spawn()`, a built command and nothing more, and a
//! `fork_lock::writing` stands only in a file [`PRODUCTION_WRITES`] names,
//! calling only what it lists. Neither is imported, so every call names the
//! lock's path. A holder that takes the lock again panics at run time.
//!
//! A macro's arguments are read when they parse as expressions separated by
//! commas, as `format!`'s and `assert!`'s do.
//!
//! What it doesn't see:
//!
//! - a `status()` in spyc's own code, a name its own types use too, and
//!   spyc-jar's starts;
//! - a bare name a variable or a constant holds, and one the library's own
//!   tests start;
//! - a program written as bytes with no `#!` line and then made executable,
//!   a script as a byte string (`b"#!…"`), and one made by `concat!`; in the
//!   library, a script kept in a constant and written later;
//! - a call written as a path (`Command::spawn(c)`), a copy under another name
//!   (`use std::fs::copy; copy(a, b)`, or `std::io::copy` into a new file),
//!   and a lock function reached through an alias;
//! - a macro body that doesn't parse as expressions separated by commas
//!   (`assert!(matches!(c.status(), Ok(s) if s.success()))`: a pattern isn't
//!   an expression);
//! - what a helper a listed production write calls does;
//! - a process started another way (`CommandExt::exec`, libc), and a test
//!   item gated another way (`#[cfg(not(not(test)))]`).

use std::path::Path;

use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// The file that writes and forks on its own terms: the lock's.
const HOMES: &[&str] = &["src/fork_lock.rs"];

/// The files of spyc's own code that hold the lock for writing, and every
/// call each such closure may make: a file write and nothing else.
const PRODUCTION_WRITES: &[(&str, &[&str])] = &[(
    // A jar copied into the store, hashed as it is copied.
    "src/pane/jar/store.rs",
    &[
        "open",
        "open_executable",
        "with_context",
        "format",
        "display",
        "copy_hashing",
        "sync_all",
        "Ok",
    ],
)];

/// The library's files that integration tests include and that start programs.
const SHARED: &[&str] = &[
    "src/test_jars.rs",
    "src/test_programs.rs",
    "src/test_programs/jar_stand_ins.rs",
    "src/test_programs/over_ssh.rs",
];

/// The lock's helpers that write what they are handed.
const WRITERS: &[&str] = &["write_file", "append_file", "write_program", "copy_program"];

/// What opens a terminal and marks it close-on-exec only later, or never.
const TERMINALS: &[&str] = &[
    "native_pty_system",
    "openpty",
    "forkpty",
    "openpt",
    "posix_openpt",
];

/// How a file is read.
#[derive(Clone, Copy)]
struct Reading {
    /// Every `#!` string, not only one a write writes: `tests/`.
    strict: bool,
    /// The whole file is test code; else only its test items are.
    whole: bool,
    /// An integration test, or a file one includes ([`SHARED`]).
    shared: bool,
}

/// What one file breaks, and how much it was seen to do.
struct Checker<'a> {
    path: &'a str,
    reading: Reading,
    /// Inside the arguments of one of [`WRITERS`].
    in_writer: bool,
    /// How many test items the visit is in, for a file not wholly a test's.
    in_test: usize,
    /// Inside the arguments of a write.
    in_write: bool,
    /// Inside what the lock is handed.
    in_lock: bool,
    refused: Vec<String>,
    /// Starts and writes seen in test code, so a reading that finds nothing
    /// fails.
    seen: usize,
    /// Terminals test code opens through the lock, for the same reason.
    opened: usize,
    /// The lock taken in spyc's own code.
    production: usize,
}

impl Checker<'_> {
    /// Whether the visit is in test code.
    fn active(&self) -> bool {
        self.reading.whole || self.in_test > 0
    }

    fn refuse(&mut self, at: proc_macro2::Span, why: &str) {
        self.refused
            .push(format!("{}:{}: {why}", self.path, at.start().line));
    }

    fn refuse_in_test(&mut self, at: proc_macro2::Span, why: &str) {
        if self.active() {
            self.refuse(at, why);
        }
    }

    /// A name that test code uses: one that opens a terminal is refused.
    fn terminal(&mut self, name: &proc_macro2::Ident) {
        if TERMINALS.iter().any(|t| name == t) {
            self.refuse_in_test(
                name.span(),
                "a program started meanwhile keeps this terminal: `openpty_unforked`, or \
                 `pty_host::pty_for_a_test` for its descriptors",
            );
        }
    }

    /// [`Self::terminal`] for every name in a macro, parsed or not.
    fn terminals(&mut self, tokens: proc_macro2::TokenStream) {
        for token in tokens {
            match token {
                proc_macro2::TokenTree::Ident(name) => self.terminal(&name),
                proc_macro2::TokenTree::Group(group) => self.terminals(group.stream()),
                _ => {}
            }
        }
    }

    fn count(&mut self) {
        if self.active() {
            self.seen += 1;
        }
    }

    /// Visit `args` as what a write writes.
    fn writes<'ast>(&mut self, args: impl IntoIterator<Item = &'ast syn::Expr>) {
        let was = self.in_write;
        self.in_write = true;
        for arg in args {
            self.visit_expr(arg);
        }
        self.in_write = was;
    }

    /// Run `visit` as inside a test item when `attrs` make it one.
    fn item(&mut self, attrs: &[syn::Attribute], visit: impl FnOnce(&mut Self)) {
        let test = is_test(attrs);
        self.in_test += usize::from(test);
        visit(self);
        self.in_test -= usize::from(test);
    }

    /// A call of the lock itself, `which` (`forking` or `writing`).
    fn lock(
        &mut self,
        which: &str,
        at: proc_macro2::Span,
        args: &Punctuated<syn::Expr, syn::Token![,]>,
    ) {
        if self.active() {
            return self.refuse(
                at,
                &format!(
                    "`fork_lock::{which}` in a test: hand the path, bytes or command to \
                     `write_file`, `write_program`, `copy_program`, `spawn_on` or a `Fork` method"
                ),
            );
        }
        self.production += 1;
        let closure = match args.iter().collect::<Vec<_>>()[..] {
            [syn::Expr::Closure(c)] if c.inputs.is_empty() => c,
            _ => {
                return self.refuse(
                    at,
                    &format!("`{which}` is handed one closure with no arguments"),
                );
            }
        };
        if which == "forking" {
            let built = matches!(&*closure.body, syn::Expr::MethodCall(m)
                if m.method == "spawn" && m.args.is_empty()
                    && matches!(&*m.receiver, syn::Expr::Path(p) if p.path.get_ident().is_some()));
            if !built {
                self.refuse(
                    at,
                    "`forking` runs `|| command.spawn()` alone: build the command before it",
                );
            }
            return;
        }
        let Some((_, allowed)) = PRODUCTION_WRITES.iter().find(|(p, _)| *p == self.path) else {
            return self.refuse(at, "`writing` in a file `PRODUCTION_WRITES` doesn't name");
        };
        let mut names = Names(Vec::new());
        names.visit_expr(&closure.body);
        for name in names.0 {
            if !allowed.contains(&name.as_str()) {
                self.refuse(
                    at,
                    &format!("`writing` calls `{name}`, which `PRODUCTION_WRITES` doesn't list"),
                );
            }
        }
    }
}

/// Every name a closure's body calls: functions, methods and macros.
struct Names(Vec<String>);

impl<'ast> Visit<'ast> for Names {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.0.extend(callee(&call.func).last().cloned());
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.0.push(call.method.to_string());
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.0
            .extend(mac.path.segments.last().map(|s| s.ident.to_string()));
        let parser = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(parser) {
            for arg in &args {
                self.visit_expr(arg);
            }
        }
    }
}

/// Whether `attrs` make an item test code: `#[test]`, or a `cfg` naming
/// `test` and no `not`.
fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && matches!(&attr.meta, syn::Meta::List(list) if {
                    let tokens = list.tokens.to_string();
                    tokens.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "test")
                        && !tokens.contains("not")
                }))
    })
}

/// Whether `arg` is a program's name with no directory, as a literal.
fn bare_name(arg: &syn::Expr) -> bool {
    matches!(arg, syn::Expr::Lit(lit)
        if matches!(&lit.lit, syn::Lit::Str(name) if !name.value().contains('/')))
}

/// The path a call calls, as its segments' names.
fn callee(func: &syn::Expr) -> Vec<String> {
    match func {
        syn::Expr::Path(p) => p
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// Every name a `use` brings in from a `fork_lock` module, `*` for a glob.
fn lock_imports(tree: &syn::UseTree, under_lock: bool, out: &mut Vec<(String, proc_macro2::Span)>) {
    match tree {
        syn::UseTree::Path(p) => lock_imports(&p.tree, under_lock || p.ident == "fork_lock", out),
        syn::UseTree::Name(n) if under_lock => out.push((n.ident.to_string(), n.ident.span())),
        syn::UseTree::Rename(r) if under_lock => out.push((r.ident.to_string(), r.ident.span())),
        syn::UseTree::Glob(g) if under_lock => out.push(("*".to_string(), g.star_token.span)),
        syn::UseTree::Group(g) => {
            for t in &g.items {
                lock_imports(t, under_lock, out);
            }
        }
        _ => {}
    }
}

impl<'ast> Visit<'ast> for Checker<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.item(&item.attrs, |c| syn::visit::visit_item_fn(c, item));
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        self.item(&item.attrs, |c| syn::visit::visit_item_mod(c, item));
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        self.item(&item.attrs, |c| syn::visit::visit_item_impl(c, item));
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.item(&item.attrs, |c| syn::visit::visit_item_const(c, item));
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.item(&item.attrs, |c| syn::visit::visit_item_static(c, item));
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.item(&item.attrs, |c| syn::visit::visit_impl_item_fn(c, item));
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let mut names = Vec::new();
        lock_imports(&item.tree, false, &mut names);
        for (name, at) in names {
            if matches!(name.as_str(), "forking" | "writing" | "*") {
                self.refuse(at, &format!("`fork_lock::{name}` imported: name the lock's path, or hand data to its helpers"));
            }
        }
        syn::visit::visit_item_use(self, item);
    }

    fn visit_ident(&mut self, name: &'ast proc_macro2::Ident) {
        self.terminal(name);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        let at = call.method.span();
        match name.as_str() {
            "spawn" | "output" if call.args.is_empty() && !self.active() && !self.in_lock => {
                self.refuse(
                    at,
                    &format!(
                        "`.{name}()` in spyc's own code forks without the lock, in a test's process \
                         too: `fork_lock::forking(|| command.spawn())`"
                    ),
                );
            }
            "spawn" | "status" | "output" if call.args.is_empty() => {
                self.refuse_in_test(
                    at,
                    &format!("`.{name}()` forks without the lock: `.fork_{name}()`"),
                );
            }
            "fork_spawn" | "fork_status" | "fork_output" => self.count(),
            "spawn_command" => {
                self.refuse_in_test(at, "`spawn_command` forks without the lock: `spawn_on`");
            }
            "write_all" => {
                self.visit_expr(&call.receiver);
                return self.writes(&call.args);
            }
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let path = callee(&call.func);
        let at = match &*call.func {
            syn::Expr::Path(p) => p.path.segments.last().map(|s| s.ident.span()),
            _ => None,
        }
        .unwrap_or_else(proc_macro2::Span::call_site);
        let parent = |name: &str| path.len() >= 2 && path[path.len() - 2] == name;
        match path.last().map(String::as_str) {
            Some(which @ ("forking" | "writing")) if parent("fork_lock") => {
                let which = which.to_string();
                self.lock(&which, at, &call.args);
                let was = std::mem::replace(&mut self.in_lock, true);
                syn::visit::visit_expr_call(self, call);
                self.in_lock = was;
                return;
            }
            Some(name) if WRITERS.contains(&name) => {
                self.count();
                let was = self.in_writer;
                self.in_writer = true;
                syn::visit::visit_expr_call(self, call);
                self.in_writer = was;
                return;
            }
            Some("spawn_on") => self.count(),
            Some("openpty_unforked") if self.active() => self.opened += 1,
            Some("new" | "from_argv" | "new_default_prog") if parent("CommandBuilder") => {
                self.refuse_in_test(
                    at,
                    "`CommandBuilder` looks the user up in a buffer every thread shares: `pty_command`",
                );
            }
            Some("new")
                if parent("Command")
                    && self.reading.shared
                    && call.args.first().is_some_and(bare_name) =>
            {
                self.refuse_in_test(
                    at,
                    "a bare name makes a process for each directory of `PATH` on macOS: `tool`",
                );
            }
            Some("copy") if parent("fs") && self.reading.strict => {
                self.refuse_in_test(
                    at,
                    "`fs::copy` forks' programs open for writing: `copy_program`",
                );
            }
            Some("write") if parent("fs") => return self.writes(&call.args),
            _ => {}
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        if lit.value().starts_with("#!")
            && !self.in_writer
            && (self.reading.strict || self.in_write)
        {
            self.refuse_in_test(
                lit.span(),
                "a script written outside the lock: `write_program` or `write_file`",
            );
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.terminals(mac.tokens.clone());
        let parser = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(parser) {
            if mac.path.is_ident("write") || mac.path.is_ident("writeln") {
                self.writes(&args);
            } else {
                for arg in &args {
                    self.visit_expr(arg);
                }
            }
        }
    }
}

/// What `src`, the file at `path`, breaks, how many starts and writes its
/// test code was seen to make, and how often its own code takes the lock.
fn check(path: &str, src: &str, reading: Reading) -> (Vec<String>, usize, usize, usize) {
    let file = syn::parse_file(src).unwrap_or_else(|e| panic!("parsing {path}: {e}"));
    let mut checker = Checker {
        path,
        reading,
        in_writer: false,
        in_test: 0,
        in_write: false,
        in_lock: false,
        refused: Vec::new(),
        seen: 0,
        opened: 0,
        production: 0,
    };
    checker.visit_file(&file);
    // One line may name two of [`TERMINALS`].
    checker.refused.dedup();
    let Checker { seen, opened, .. } = checker;
    (checker.refused, seen, opened, checker.production)
}

/// What every file under `root` (`tests` or `src`) breaks, with how many
/// files were read, how many starts and writes its tests were seen to make,
/// and how often its own code takes the lock.
fn check_all(root: &str) -> (Vec<String>, usize, usize, usize, usize) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<(String, String)> = crate::size_guard::rust_sources(repo)
        .into_iter()
        .filter(|(p, _)| p.starts_with(&format!("{root}/")))
        .collect();
    // An integration test's `#[path]` modules lie outside `tests/`; every
    // file there is a test's.
    let test_files = if root == "tests" {
        std::collections::BTreeSet::new()
    } else {
        crate::guard_support::test_module_files(&sources, crate::size_guard::is_test_module)
    };
    let sources: Vec<&(String, String)> = sources
        .iter()
        .filter(|(p, _)| !HOMES.contains(&p.as_str()))
        .collect();
    let (mut refused, mut seen, mut opened, mut production) = (Vec::new(), 0, 0, 0);
    for (path, src) in &sources {
        let reading = Reading {
            strict: root == "tests",
            whole: root == "tests"
                || crate::size_guard::is_test_module(path)
                || test_files.contains(path),
            shared: root == "tests" || SHARED.contains(&path.as_str()),
        };
        let (found, saw, opens, took) = check(path, src, reading);
        refused.extend(found);
        seen += saw;
        opened += opens;
        production += took;
    }
    (refused, sources.len(), seen, opened, production)
}

#[test]
fn integration_tests_write_and_start_programs_through_the_lock() {
    let (refused, files, seen, opened, _) = check_all("tests");
    // A walk or a reading that finds nothing passes everything.
    assert!(
        files >= 20 && seen >= 100 && opened >= 10,
        "read {files} files, {seen} starts and writes and {opened} terminals; the walk or \
         the reading is broken"
    );
    assert!(
        refused.is_empty(),
        "start and write through src/fork_lock.rs (#1883, #1891):\n{}",
        refused.join("\n")
    );
}

#[test]
fn the_librarys_tests_write_and_start_programs_through_the_lock() {
    let (refused, files, seen, opened, production) = check_all("src");
    assert!(
        files >= 300 && seen >= 100 && opened >= 4 && production >= 10,
        "read {files} files, {seen} starts and writes and {opened} terminals in tests and \
         {production} takings of the lock in spyc's code; the walk or the reading is broken"
    );
    assert!(
        refused.is_empty(),
        "start and write through crate::fork_lock, and hold it for nothing else (#1891):\n{}",
        refused.join("\n")
    );
}

#[test]
fn the_reading_refuses_each_shape_and_passes_the_lock() {
    let strict = Reading {
        strict: true,
        whole: true,
        shared: false,
    };
    let refused = |src: &str| check("t.rs", src, strict).0;
    let bad = [
        r#"fn f() { Command::new("x").status().unwrap(); }"#,
        r"fn f() { let c = cmd.spawn(); }",
        r"fn f() { let o = cmd.arg(1).output(); }",
        r"fn f() { pair.slave.spawn_command(cmd); }",
        r"fn f() { let c = portable_pty::CommandBuilder::new(p); }",
        r"fn f() { std::fs::copy(a, b).unwrap(); }",
        r##"fn f() { std::fs::write(p, format!("#!/bin/sh\n{x}")).unwrap(); }"##,
        r"fn f() { fork_lock::forking(|| cmd.fork_status()); }",
        r"fn f() { crate::fork_lock::writing(|| std::fs::write(p, b)).unwrap(); }",
        r"use fork_lock::{Fork, writing};",
        r"use crate::fork_lock::*;",
        r##"fn f() { let s = "#!/bin/sh\n"; write_program(p, s).unwrap(); }"##,
        r"fn f() { assert!(cmd.status().unwrap().success()); }",
        r"fn f() { let p = native_pty_system().openpty(size).unwrap(); }",
        r"fn f() { let p = pty.openpty(size); }",
        r"use portable_pty::{PtySize, native_pty_system};",
        r"use portable_pty::native_pty_system as terminals;",
        r"fn f() { let r = unsafe { libc::openpty(m, s, n, t, w) }; }",
        r"fn f() { let m = rustix::pty::openpt(OpenptFlags::RDWR).unwrap(); }",
        r"fn f() { assert!(matches!(pty.openpty(size), Ok(p) if p.slave.is_some())); }",
    ];
    for src in bad {
        assert_eq!(refused(src).len(), 1, "{src}: {:?}", refused(src));
    }
    let good = [
        r"fn f() { cmd.fork_status().unwrap(); }",
        r"fn f() { spawn_on(&*pair.slave, cmd).unwrap(); }",
        r"fn f() { let c = pty_command(p); }",
        r"fn f() { let p = openpty_unforked(PtySize::default()).unwrap(); }",
        r"fn f() { copy_program(a, b).unwrap(); }",
        r##"fn f() { write_program(p, format!("#!/bin/sh\n{}", jar().display())).unwrap(); }"##,
        r##"fn f() { write_file(p, "#!/bin/sh\n").unwrap(); append_file(p, "x").unwrap(); }"##,
        r"use fork_lock::{Fork, copy_program, spawn_on, write_file};",
        r"fn f() { let s = out.status; child.wait(); thread::Builder::new().spawn(g); }",
    ];
    for src in good {
        assert!(refused(src).is_empty(), "{src}: {:?}", refused(src));
    }
}

/// Where integration tests start programs, a literal name with no directory is
/// refused, and a path or what `tool` found isn't.
#[test]
fn a_start_by_a_bare_name_is_refused_where_integration_tests_share_it() {
    let shared = Reading {
        strict: false,
        whole: true,
        shared: true,
    };
    let refused = |src: &str| check("t.rs", src, shared).0;
    let bad = [
        r#"fn f() { Command::new("ps").fork_output(); }"#,
        r#"fn f() { std::process::Command::new("mkfifo").arg(p).fork_status(); }"#,
        r#"fn f() { assert!(Command::new("true").fork_status().is_ok()); }"#,
    ];
    for src in bad {
        assert_eq!(refused(src).len(), 1, "{src}: {:?}", refused(src));
    }
    let good = [
        r#"fn f() { Command::new("/bin/ps").fork_output(); }"#,
        r#"fn f() { Command::new(crate::fork_lock::tool("ps")).fork_output(); }"#,
        r"fn f() { Command::new(binary).fork_output(); }",
    ];
    for src in good {
        assert!(refused(src).is_empty(), "{src}: {:?}", refused(src));
    }
    // The files named are there to be read.
    for path in SHARED {
        assert!(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(path).is_file(),
            "{path}"
        );
    }
}

/// The library's reading: only test items of a file that isn't wholly a
/// test's, a `#!` string only where a write writes it, and spyc's own
/// takings of the lock by their shape.
#[test]
fn the_librarys_reading_reads_test_code_and_a_script_where_it_is_written() {
    let library = Reading {
        strict: false,
        whole: false,
        shared: false,
    };
    let refused = |path: &str, src: &str| check(path, src, library).0;
    let bad = [
        r"#[cfg(test)] mod tests { fn t() { c.status(); } }",
        r"#[test] fn t() { c.spawn(); }",
        r##"#[test] fn t() { std::fs::write(p, "#!/bin/sh\n").unwrap(); }"##,
        r##"#[test] fn t() { writeln!(f, "#!/bin/sh").unwrap(); }"##,
        r##"#[test] fn t() { f.write_all(format!("#!/bin/sh {x}").as_bytes()).unwrap(); }"##,
        r"impl S { #[cfg(test)] fn t() { c.output(); } }",
        r"#[test] fn t() { crate::fork_lock::forking(start).unwrap(); }",
        r"fn spyc() { crate::fork_lock::forking(|| tied(c).spawn()) }",
        r"fn spyc() { crate::fork_lock::forking(|| { warm(); c.spawn() }) }",
        r"fn spyc() { crate::fork_lock::forking(start) }",
        r"fn spyc() { crate::fork_lock::writing(|| std::fs::write(p, b)) }",
        r"use crate::fork_lock::forking;",
        r"fn spyc() { c.spawn(); }",
        r"#[test] fn t() { let p = portable_pty::native_pty_system().openpty(size); }",
        r"#[cfg(not(test))] fn spyc() { c.output(); }",
    ];
    for src in bad {
        assert_eq!(
            refused("src/t.rs", src).len(),
            1,
            "{src}: {:?}",
            refused("src/t.rs", src)
        );
    }
    assert_eq!(
        refused(
            "src/pane/jar/store.rs",
            r"fn put() { crate::fork_lock::writing(|| { warmed(p); copy_hashing(a, b) }) }"
        )
        .len(),
        1,
        "a listed write that calls what its list doesn't name"
    );
    let good = [
        r"fn spyc() { let p = pty.openpty(size); }",
        r"fn spyc() { hooks.status(); thread::Builder::new().spawn(f); }",
        r##"#[test] fn t() { let s = "#!/bin/sh"; assert!(body.starts_with("#!/bin/sh")); }"##,
        r##"#[test] fn t() { crate::fork_lock::write_file(p, "#!/bin/sh\n").unwrap(); }"##,
        r"#[test] fn t() { std::fs::copy(a, b).unwrap(); }",
        r"fn spyc() { crate::fork_lock::forking(|| command.spawn()) }",
    ];
    for src in good {
        assert!(
            refused("src/t.rs", src).is_empty(),
            "{src}: {:?}",
            refused("src/t.rs", src)
        );
    }
    let store = refused(
        "src/pane/jar/store.rs",
        r"fn put() { crate::fork_lock::writing(|| { let h = copy_hashing(a, b)?; to.sync_all()?; Ok(h) }) }",
    );
    assert!(store.is_empty(), "{store:?}");
}
