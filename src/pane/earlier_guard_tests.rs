//! Guard (#1792): only a start's welcome, or its spawn's pid, names a tab's
//! program. The type closes it first: a `JarFacts`'s program and a
//! `PtyHost`'s `jar_facts` are private, so no code outside `crate::pane`
//! writes either, by any means (an assignment, `clone_from`,
//! `Option::replace`, `mem::replace`, a write through a `&mut`), and a
//! program comes only from `JarFacts::welcomed` or `JarFacts::spawned`. This
//! scan reads the rest: each write of a `JarFacts` or a `Jarred` program in
//! production code, or of a whole `jar_facts`, and each call of those two
//! constructors, is one of the welcome's or the spawn's; a write of `None`
//! names nothing and isn't counted. The program a refused start keeps looking
//! for (#1910) is set only where a look has just found it, or what it left,
//! running, or where a start failed before it looked (#2494); one whose end a
//! restart never saw (#2025) is kept apart, to name and never to start by.
//! Read with `syn` from `guard_support::production_half`'s copy of each file.

use std::collections::BTreeSet;
use std::path::Path;

use syn::visit::Visit;

/// The writes of a tab's program found, by file and function, and each
/// place that says a start ran nothing, with whether it is a spawn's `Err`
/// arm.
struct Writes {
    file: String,
    func: Vec<String>,
    impl_of: Vec<String>,
    in_err_arm: usize,
    found: BTreeSet<(String, String)>,
    ran_nothing: Vec<(String, String, bool)>,
    /// Each call of a constructor that names a program, by file, function
    /// and constructor.
    named_by: BTreeSet<(String, String, String)>,
    /// Each place that has a tab look on for a program.
    looked_for: BTreeSet<(String, String)>,
    /// Each place that has a start's mark name one (`Marked::runs`).
    marked_by: BTreeSet<(String, String)>,
}

impl Writes {
    fn note(&mut self) {
        let func = self.func.last().cloned().unwrap_or_default();
        self.found.insert((self.file.clone(), func));
    }
}

/// Whether `e` is `None`.
fn is_none(e: &syn::Expr) -> bool {
    matches!(e, syn::Expr::Path(p) if p.path.is_ident("None"))
}

/// Whether `attrs` put an item under a test cfg.
fn under_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| match &a.meta {
        syn::Meta::List(l) => l.path.is_ident("cfg") && l.tokens.to_string().contains("test"),
        _ => false,
    })
}

/// Whether `m` is the field `name`.
fn named(m: &syn::Member, name: &str) -> bool {
    matches!(m, syn::Member::Named(n) if n == name)
}

impl<'ast> Visit<'ast> for Writes {
    fn visit_item_mod(&mut self, i: &'ast syn::ItemMod) {
        if !under_test(&i.attrs) {
            syn::visit::visit_item_mod(self, i);
        }
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if under_test(&i.attrs) {
            return;
        }
        let of = match &*i.self_ty {
            syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
            _ => None,
        };
        self.impl_of.push(of.unwrap_or_default());
        syn::visit::visit_item_impl(self, i);
        self.impl_of.pop();
    }

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        if under_test(&i.attrs) {
            return;
        }
        self.func.push(i.sig.ident.to_string());
        syn::visit::visit_item_fn(self, i);
        self.func.pop();
    }

    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.func.push(i.sig.ident.to_string());
        syn::visit::visit_impl_item_fn(self, i);
        self.func.pop();
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        let err = matches!(&arm.pat, syn::Pat::TupleStruct(t) if t.path.is_ident("Err"));
        self.in_err_arm += usize::from(err);
        syn::visit::visit_arm(self, arm);
        self.in_err_arm -= usize::from(err);
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            let names: Vec<String> = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            if let [.., ty, f] = names.as_slice()
                && ty == "JarFacts"
                && matches!(f.as_str(), "welcomed" | "spawned")
            {
                let func = self.func.last().cloned().unwrap_or_default();
                self.named_by.insert((self.file.clone(), func, f.clone()));
            }
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        if m.method == "nothing_ran" || m.method == "never_asked" {
            let func = self.func.last().cloned().unwrap_or_default();
            self.ran_nothing
                .push((self.file.clone(), func, self.in_err_arm > 0));
        }
        if m.method == "keep_looking_for" || m.method == "keep_earlier" {
            let func = self.func.last().cloned().unwrap_or_default();
            self.looked_for.insert((self.file.clone(), func));
        }
        // A look at whether something runs takes nothing.
        if m.method == "runs" && !m.args.is_empty() {
            let func = self.func.last().cloned().unwrap_or_default();
            self.marked_by.insert((self.file.clone(), func));
        }
        syn::visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_assign(&mut self, a: &'ast syn::ExprAssign) {
        if let syn::Expr::Field(f) = &*a.left
            && (named(&f.member, "program") || named(&f.member, "jar_facts"))
            && !is_none(&a.right)
        {
            self.note();
        }
        syn::visit::visit_expr_assign(self, a);
    }

    fn visit_expr_struct(&mut self, s: &'ast syn::ExprStruct) {
        let mut ty = s
            .path
            .segments
            .last()
            .map_or_else(String::new, |x| x.ident.to_string());
        if ty == "Self" {
            ty = self.impl_of.last().cloned().unwrap_or_default();
        }
        if matches!(ty.as_str(), "JarFacts" | "Jarred") {
            let program = s.fields.iter().find(|f| named(&f.member, "program"));
            match program {
                Some(f) if !is_none(&f.expr) => self.note(),
                // `..other`: the other's program, copied; `..fresh()` makes one.
                None if s
                    .rest
                    .as_deref()
                    .is_some_and(|r| !matches!(r, syn::Expr::Call(_))) =>
                {
                    self.note();
                }
                _ => {}
            }
        }
        syn::visit::visit_expr_struct(self, s);
    }
}

/// Only a welcome (`jar::connect`, a take-back's `take` carrying it, its
/// facts made by `JarFacts::welcomed` in `jar_parts` and carried by
/// `set_jar`) or a spawn's pid (`JarFacts::spawned` in `PtyHost::spawn`)
/// names a tab's program.
#[test]
fn only_a_welcome_or_a_spawns_pid_names_a_tabs_program() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeSet::new();
    let mut ran_nothing = Vec::new();
    let mut named_by = BTreeSet::new();
    let mut looked_for = BTreeSet::new();
    let mut marked_by = BTreeSet::new();
    let mut files = 0;
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !matches!(name.as_str(), "harness_tests" | "tests") {
                    dirs.push(path);
                }
                continue;
            }
            let tests = name == "tests.rs"
                || name.ends_with("_tests.rs")
                || name == "test_dir.rs"
                || name == "test_support.rs";
            if path.extension().is_none_or(|x| x != "rs") || tests {
                continue;
            }
            let full = std::fs::read_to_string(&path).unwrap();
            // The production half, or, where cutting it leaves no whole file,
            // the file with its test items left out as it is read.
            let file = syn::parse_file(&crate::guard_support::production_half(&full))
                .or_else(|_| syn::parse_file(&full))
                .unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()));
            files += 1;
            let mut writes = Writes {
                file: path.strip_prefix(&root).unwrap().display().to_string(),
                func: Vec::new(),
                impl_of: Vec::new(),
                in_err_arm: 0,
                found: BTreeSet::new(),
                ran_nothing: Vec::new(),
                named_by: BTreeSet::new(),
                looked_for: BTreeSet::new(),
                marked_by: BTreeSet::new(),
            };
            writes.visit_file(&file);
            found.extend(writes.found);
            ran_nothing.extend(writes.ran_nothing);
            named_by.extend(writes.named_by);
            looked_for.extend(writes.looked_for);
            marked_by.extend(writes.marked_by);
        }
    }
    assert!(files > 100, "premise: the sources were read ({files})");
    let expected: BTreeSet<(String, String)> = [
        ("pane/jar/facts.rs", "spawned"),
        ("pane/jar/facts.rs", "welcomed"),
        ("pane/jar/mod.rs", "connect"),
        // Names none: another host's pids mean nothing here (#2182).
        ("pane/jar/remote.rs", "connected"),
        // A start's mark (#2541), told by the same welcomes and spawn.
        ("pane/jar/start_mark.rs", "runs"),
        ("pane/jar/take.rs", "take"),
        ("pane/pty_host.rs", "set_jar"),
        ("pane/pty_host.rs", "spawn"),
    ]
    .into_iter()
    .map(|(f, n)| (f.to_string(), n.to_string()))
    .collect();
    assert_eq!(
        found, expected,
        "what writes a tab's program, by file and function: only a welcome or a spawn's pid"
    );
    let constructed: BTreeSet<(String, String, String)> = [
        ("pane/pty_host/jarred.rs", "jar_parts", "welcomed"),
        ("pane/pty_host.rs", "spawn", "spawned"),
    ]
    .into_iter()
    .map(|(f, n, c)| (f.to_string(), n.to_string(), c.to_string()))
    .collect();
    assert_eq!(
        named_by, constructed,
        "what makes a tab's facts name a program: a welcome's stand-ins, or a spawn's pid"
    );
    let marks: BTreeSet<(String, String)> = [
        ("pane/jar/start_mark.rs", "connects"),
        ("pane/jar/take.rs", "try_once"),
    ]
    .into_iter()
    .map(|(f, n)| (f.to_string(), n.to_string()))
    .collect();
    assert_eq!(
        marked_by, marks,
        "what has a start's mark name a program: a welcome, or a take-back (#2563)"
    );
    // Beside a survivor the look has just found (#1910), in place of a start
    // that never looked (#2494) or that failed once its jar's welcome had named
    // its program, or where a restored tab's own jar can't be
    // reached (#2553) or has no token here, or for a tab a copy holds, whose
    // record names the original's (#2476), or, `had_run`, for one left ended, whose
    // next save names what ran (#2788), or for one put beside a survivor that has
    // ended since (#2815), and nowhere else; `PtyHost`'s own
    // hand it to its facts.
    let looks: BTreeSet<(String, String)> = [
        ("app/pane_starts/held.rs", "left_detached"),
        ("app/pane_starts/left_ended.rs", "free_to_start"),
        ("app/pane_starts/unseen.rs", "failed_start"),
        ("app/pane_starts/unseen.rs", "looking_on"),
        ("app/pane_starts/unseen.rs", "restored_beside_survivors"),
        ("app/session_restore/unsent.rs", "open_unstarted_tab"),
        ("pane/jar/facts.rs", "keep_earlier"),
        ("pane/pty_host/jarred.rs", "had_run"),
        ("pane/pty_host/jarred.rs", "keep_earlier"),
        ("pane/pty_host/jarred.rs", "keep_looking_for"),
    ]
    .into_iter()
    .map(|(f, n)| (f.to_string(), n.to_string()))
    .collect();
    assert_eq!(
        looked_for, looks,
        "what has a tab look on for a program: a refusal that found it running, a start that \
         failed before it looked or once it had run one, its own jar out of reach, a copy's \
         original, a command left ended, or a survivor that has ended since"
    );
    // "Nothing ran": at the spawn's own error, and where the jar ended with no
    // owner having asked it (#2532), or refused its first one, its program's
    // start having made no process.
    ran_nothing.sort();
    let says: Vec<(String, String, bool)> = [
        ("pane/earlier.rs", "never_asked", false),
        ("pane/earlier.rs", "start_program", true),
        ("pane/jar/start_mark.rs", "jar_ended", false),
    ]
    .into_iter()
    .map(|(f, n, err)| (f.to_string(), n.to_string(), err))
    .collect();
    assert_eq!(
        ran_nothing, says,
        "what says a start ran nothing: its spawn's Err arm, or its jar's end unasked or \
         refusing"
    );
}
