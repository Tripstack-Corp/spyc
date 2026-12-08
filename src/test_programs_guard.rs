//! Guard: a test writes a program it starts, and starts a process, only
//! through the lock in `src/fork_lock.rs`, which the library's tests reach as
//! `crate::fork_lock` and an integration test includes (#1883, #1891).
//!
//! The lock keeps a fork from holding a program open for writing, which
//! Linux then refuses to `exec` (`ETXTBSY`). Read with syn, in every file
//! under `tests/`, and in the library's test code: a test
//! module's whole file (`size_guard::is_test_module`, or a file declared
//! under a test cfg), and elsewhere each item under `#[cfg(test)]` or
//! `#[test]`. spyc's own code is never read; its starts go through
//! `fork_lock::forking` by hand.
//!
//! - std's `spawn()`, `status()` and `output()` with no arguments are
//!   refused: `Fork`'s `fork_spawn`, `fork_status` and `fork_output` take
//!   the lock;
//! - portable-pty's `spawn_command` runs inside `forking(…)`;
//! - under `tests/`, `fs::copy`, and a string that opens with `#!` (a
//!   script's first line), are inside `writing(…)`, `copy_program(…)` or
//!   `write_program(…)`: a script's text is made in the call that writes it.
//!   A string is judged where it stands: a script kept in a constant or a
//!   `let` and written later is refused, even through `write_program`;
//! - in the library, where test code holds scripts in constants and compares
//!   them, only a `#!` string an `fs::write(…)`, `write!`, `writeln!` or
//!   `.write_all(…)` writes is refused outside `writing(…)` and
//!   `write_program(…)`, and `fs::copy` isn't read;
//! - nothing that forks or writes is inside `forking(…)` or `writing(…)`:
//!   std's `RwLock` makes a new reader wait behind a waiting writer, so a
//!   nested one can wait for ever.
//!
//! A macro's arguments are read when they parse as expressions separated by
//! commas, as `format!`'s and `assert!`'s do.
//!
//! What it doesn't see:
//!
//! - a program written as bytes with no `#!` line and then made executable
//!   (`tests/jar_process/rewritten.rs` and `answers.rs` write theirs in
//!   `writing(…)` and `write_program(…)` by hand), a script as a byte string
//!   (`b"#!…"`), and one made by `concat!`; in the library, a script kept in
//!   a constant and written later (the library's are written in
//!   `writing(…)` by hand);
//! - a call written as a path (`Command::spawn(c)`), and a copy under
//!   another name (`use std::fs::copy; copy(a, b)`, or `std::io::copy` into
//!   a new file);
//! - a macro body that doesn't parse as expressions separated by commas
//!   (`assert!(matches!(c.status(), Ok(s) if s.success()))`: a pattern isn't
//!   an expression);
//! - a fork or write inside a helper called from inside `forking(…)` or
//!   `writing(…)`, so a nesting through a helper;
//! - a process started another way (`CommandExt::exec`, libc), and a test
//!   item gated another way (`#[cfg(not(not(test)))]`).

use std::path::Path;

use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// The file that writes and forks on its own terms: the lock's.
const HOMES: &[&str] = &["src/fork_lock.rs"];

/// Which of the lock's calls an expression is inside.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Inside {
    Nothing,
    Forking,
    Writing,
}

/// How a file is read.
#[derive(Clone, Copy)]
struct Reading {
    /// Every `#!` string, not only one a write writes: `tests/`.
    strict: bool,
    /// The whole file is test code; else only its test items are read.
    whole: bool,
}

/// What one file breaks, and how much it was seen to do.
struct Checker<'a> {
    path: &'a str,
    reading: Reading,
    inside: Inside,
    /// How many test items the visit is in, for a file not wholly a test's.
    in_test: usize,
    /// Inside the arguments of a write.
    in_write: bool,
    refused: Vec<String>,
    /// Starts and writes seen, so a reading that finds nothing fails.
    seen: usize,
}

impl Checker<'_> {
    fn active(&self) -> bool {
        self.reading.whole || self.in_test > 0
    }

    fn refuse(&mut self, at: proc_macro2::Span, why: &str) {
        if self.active() {
            self.refused
                .push(format!("{}:{}: {why}", self.path, at.start().line));
        }
    }

    /// Visit `args` as inside `inside`, refusing a nested call.
    fn within<'ast>(
        &mut self,
        inside: Inside,
        at: proc_macro2::Span,
        args: impl IntoIterator<Item = &'ast syn::Expr>,
    ) {
        if self.active() {
            self.seen += 1;
        }
        if self.inside != Inside::Nothing {
            self.refuse(at, "a fork or write nested in `forking(…)` or `writing(…)`");
        }
        let was = self.inside;
        self.inside = inside;
        for arg in args {
            self.visit_expr(arg);
        }
        self.inside = was;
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

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        let at = call.method.span();
        match name.as_str() {
            "spawn" | "status" | "output" if call.args.is_empty() => {
                self.refuse(
                    at,
                    &format!("`.{name}()` forks without the lock: `.fork_{name}()`"),
                );
            }
            "fork_spawn" | "fork_status" | "fork_output" => {
                if self.active() {
                    self.seen += 1;
                }
                if self.inside != Inside::Nothing {
                    self.refuse(at, "a fork nested in `forking(…)` or `writing(…)`");
                }
            }
            "spawn_command" if self.inside != Inside::Forking => {
                self.refuse(at, "`spawn_command` outside `forking(…)`");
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
        let in_fs = path.len() >= 2 && path[path.len() - 2] == "fs";
        match path.last().map(String::as_str) {
            Some("forking") => return self.within(Inside::Forking, at, &call.args),
            Some("writing" | "copy_program" | "write_program") => {
                return self.within(Inside::Writing, at, &call.args);
            }
            Some("copy") if in_fs && self.reading.strict && self.inside != Inside::Writing => {
                self.refuse(at, "`fs::copy` outside `writing(…)`: `copy_program`");
            }
            Some("write") if in_fs => return self.writes(&call.args),
            _ => {}
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        if lit.value().starts_with("#!")
            && self.inside != Inside::Writing
            && (self.reading.strict || self.in_write)
        {
            self.refuse(
                lit.span(),
                "a script written outside `writing(…)`: `write_program`",
            );
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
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

/// What `src`, the file at `path`, breaks, and how many starts and writes
/// it was seen to make.
fn check(path: &str, src: &str, reading: Reading) -> (Vec<String>, usize) {
    let file = syn::parse_file(src).unwrap_or_else(|e| panic!("parsing {path}: {e}"));
    let mut checker = Checker {
        path,
        reading,
        inside: Inside::Nothing,
        in_test: 0,
        in_write: false,
        refused: Vec::new(),
        seen: 0,
    };
    checker.visit_file(&file);
    (checker.refused, checker.seen)
}

/// What every file under `root` (`tests` or `src`) breaks, with how many
/// files were read and how many starts and writes were seen.
fn check_all(root: &str) -> (Vec<String>, usize, usize) {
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
    let (mut refused, mut seen) = (Vec::new(), 0);
    for (path, src) in &sources {
        let reading = Reading {
            strict: root == "tests",
            whole: root == "tests"
                || crate::size_guard::is_test_module(path)
                || test_files.contains(path),
        };
        let (found, saw) = check(path, src, reading);
        refused.extend(found);
        seen += saw;
    }
    (refused, sources.len(), seen)
}

#[test]
fn integration_tests_write_and_start_programs_through_the_lock() {
    let (refused, files, seen) = check_all("tests");
    // A walk or a reading that finds nothing passes everything.
    assert!(
        files >= 20 && seen >= 100,
        "read {files} files and {seen} starts and writes; the walk or the reading is broken"
    );
    assert!(
        refused.is_empty(),
        "start and write through src/fork_lock.rs (#1883):\n{}",
        refused.join("\n")
    );
}

#[test]
fn the_librarys_tests_write_and_start_programs_through_the_lock() {
    let (refused, files, seen) = check_all("src");
    assert!(
        files >= 300 && seen >= 100,
        "read {files} files and {seen} starts and writes; the walk or the reading is broken"
    );
    assert!(
        refused.is_empty(),
        "start and write through crate::fork_lock (#1891):\n{}",
        refused.join("\n")
    );
}

#[test]
fn the_reading_refuses_each_shape_and_passes_the_lock() {
    let strict = Reading {
        strict: true,
        whole: true,
    };
    let refused = |src: &str| check("t.rs", src, strict).0;
    let bad = [
        r#"fn f() { Command::new("x").status().unwrap(); }"#,
        r"fn f() { let c = cmd.spawn(); }",
        r"fn f() { let o = cmd.arg(1).output(); }",
        r"fn f() { pair.slave.spawn_command(cmd); }",
        r"fn f() { std::fs::copy(a, b).unwrap(); }",
        r##"fn f() { std::fs::write(p, format!("#!/bin/sh\n{x}")).unwrap(); }"##,
        r"fn f() { forking(|| cmd.fork_status()); }",
        r"fn f() { writing(|| copy_program(a, b)); }",
        r"fn f() { assert!(cmd.status().unwrap().success()); }",
    ];
    for src in bad {
        assert_eq!(refused(src).len(), 1, "{src}: {:?}", refused(src));
    }
    let good = [
        r"fn f() { cmd.fork_status().unwrap(); }",
        r"fn f() { forking(|| pair.slave.spawn_command(cmd)).unwrap(); }",
        r"fn f() { copy_program(a, b).unwrap(); }",
        r##"fn f() { write_program(p, format!("#!/bin/sh\n{x}")).unwrap(); }"##,
        r"fn f() { writing(|| std::fs::copy(a, b)).unwrap(); }",
        r"fn f() { let s = out.status; child.wait(); thread::Builder::new().spawn(g); }",
    ];
    for src in good {
        assert!(refused(src).is_empty(), "{src}: {:?}", refused(src));
    }
}

/// The library's reading: only test items of a file that isn't wholly a
/// test's, and a `#!` string only where a write writes it.
#[test]
fn the_librarys_reading_reads_test_code_and_a_script_where_it_is_written() {
    let library = Reading {
        strict: false,
        whole: false,
    };
    let refused = |src: &str| check("src/t.rs", src, library).0;
    let bad = [
        r"#[cfg(test)] mod tests { fn t() { c.status(); } }",
        r"#[test] fn t() { c.spawn(); }",
        r##"#[test] fn t() { std::fs::write(p, "#!/bin/sh\n").unwrap(); }"##,
        r##"#[test] fn t() { writeln!(f, "#!/bin/sh").unwrap(); }"##,
        r##"#[test] fn t() { f.write_all(format!("#!/bin/sh {x}").as_bytes()).unwrap(); }"##,
        r"impl S { #[cfg(test)] fn t() { c.output(); } }",
    ];
    for src in bad {
        assert_eq!(refused(src).len(), 1, "{src}: {:?}", refused(src));
    }
    let good = [
        r"fn spyc() { c.status(); c.spawn(); }",
        r"#[cfg(not(test))] fn spyc() { c.output(); }",
        r##"#[test] fn t() { let s = "#!/bin/sh"; assert!(body.starts_with("#!/bin/sh")); }"##,
        r##"#[test] fn t() { writing(|| std::fs::write(p, "#!/bin/sh\n")).unwrap(); }"##,
        r"#[test] fn t() { std::fs::copy(a, b).unwrap(); }",
    ];
    for src in good {
        assert!(refused(src).is_empty(), "{src}: {:?}", refused(src));
    }
}
