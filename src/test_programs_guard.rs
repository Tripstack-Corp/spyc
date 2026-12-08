//! Guard: an integration test writes a program it starts, and starts a
//! process, only through `tests/common/programs.rs` (#1883).
//!
//! That file's lock keeps a fork from holding a program open for writing,
//! which Linux then refuses to `exec` (`ETXTBSY`). Read with syn, in every
//! file under `tests/` but that one:
//!
//! - std's `spawn()`, `status()` and `output()` with no arguments are
//!   refused: `Fork`'s `fork_spawn`, `fork_status` and `fork_output` take
//!   the lock;
//! - portable-pty's `spawn_command` runs inside `forking(…)`;
//! - `fs::copy`, and a string that opens with `#!` (a script's first line),
//!   are inside `writing(…)`, `copy_program(…)` or `write_program(…)`: a
//!   script's text is made in the call that writes it;
//! - nothing that forks or writes is inside `forking(…)` or `writing(…)`:
//!   std's `RwLock` makes a new reader wait behind a waiting writer, so a
//!   nested one can wait for ever.
//!
//! A macro's arguments are read when they parse as expressions separated by
//! commas, as `format!`'s and `assert!`'s do. A string is judged where it
//! stands: a script kept in a constant or a `let` and written later is
//! refused, even through `write_program`.
//!
//! What it doesn't see:
//!
//! - a program written as bytes with no `#!` line and then made executable
//!   (`tests/jar_process/rewritten.rs` and `answers.rs` write theirs in
//!   `writing(…)` and `write_program(…)` by hand), a script as a byte string
//!   (`b"#!…"`), and one made by `concat!`;
//! - a call written as a path (`Command::spawn(c)`), and a copy under
//!   another name (`use std::fs::copy; copy(a, b)`, or `std::io::copy` into
//!   a new file);
//! - a macro body that doesn't parse as expressions separated by commas
//!   (`assert!(matches!(c.status(), Ok(s) if s.success()))`: a pattern isn't
//!   an expression);
//! - a fork or write inside a helper called from inside `forking(…)` or
//!   `writing(…)`, so a nesting through a helper;
//! - a process started another way (`CommandExt::exec`, libc).

use std::path::Path;

use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// The one file that writes and forks on its own terms: the lock's.
const HOME: &str = "tests/common/programs.rs";

/// Which of the lock's calls an expression is inside.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Inside {
    Nothing,
    Forking,
    Writing,
}

/// What one file breaks, and how much it was seen to do.
struct Checker<'a> {
    path: &'a str,
    inside: Inside,
    refused: Vec<String>,
    /// Starts and writes seen, so a reading that finds nothing fails.
    seen: usize,
}

impl Checker<'_> {
    fn refuse(&mut self, at: proc_macro2::Span, why: &str) {
        self.refused
            .push(format!("{}:{}: {why}", self.path, at.start().line));
    }

    /// Visit `args` as inside `inside`, refusing a nested call.
    fn within<'ast>(
        &mut self,
        inside: Inside,
        at: proc_macro2::Span,
        args: impl IntoIterator<Item = &'ast syn::Expr>,
    ) {
        self.seen += 1;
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
                self.seen += 1;
                if self.inside != Inside::Nothing {
                    self.refuse(at, "a fork nested in `forking(…)` or `writing(…)`");
                }
            }
            "spawn_command" if self.inside != Inside::Forking => {
                self.refuse(at, "`spawn_command` outside `forking(…)`");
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
        match path.last().map(String::as_str) {
            Some("forking") => return self.within(Inside::Forking, at, &call.args),
            Some("writing" | "copy_program" | "write_program") => {
                return self.within(Inside::Writing, at, &call.args);
            }
            Some("copy")
                if path.len() >= 2
                    && path[path.len() - 2] == "fs"
                    && self.inside != Inside::Writing =>
            {
                self.refuse(at, "`fs::copy` outside `writing(…)`: `copy_program`");
            }
            _ => {}
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        if lit.value().starts_with("#!") && self.inside != Inside::Writing {
            self.refuse(
                lit.span(),
                "a script written outside `writing(…)`: `write_program`",
            );
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let parser = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(parser) {
            for arg in &args {
                self.visit_expr(arg);
            }
        }
    }
}

/// What `src`, the file at `path`, breaks, and how many starts and writes
/// it was seen to make.
fn check(path: &str, src: &str) -> (Vec<String>, usize) {
    let file = syn::parse_file(src).unwrap_or_else(|e| panic!("parsing {path}: {e}"));
    let mut checker = Checker {
        path,
        inside: Inside::Nothing,
        refused: Vec::new(),
        seen: 0,
    };
    checker.visit_file(&file);
    (checker.refused, checker.seen)
}

#[test]
fn integration_tests_write_and_start_programs_through_the_lock() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut refused, mut seen, mut files) = (Vec::new(), 0, 0);
    for path in crate::guard_support::tracked_files(repo) {
        let Ok(name) = path.strip_prefix(repo) else {
            continue;
        };
        let name = name.display().to_string().replace('\\', "/");
        if !name.starts_with("tests/") || path.extension().is_none_or(|e| e != "rs") || name == HOME
        {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (found, saw) = check(&name, &src);
        refused.extend(found);
        seen += saw;
        files += 1;
    }
    // A walk or a reading that finds nothing passes everything.
    assert!(
        files >= 20 && seen >= 100,
        "read {files} files and {seen} starts and writes; the walk or the reading is broken"
    );
    assert!(
        refused.is_empty(),
        "start and write through tests/common/programs.rs (#1883):\n{}",
        refused.join("\n")
    );
}

#[test]
fn the_reading_refuses_each_shape_and_passes_the_lock() {
    let refused = |src: &str| check("t.rs", src).0;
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
