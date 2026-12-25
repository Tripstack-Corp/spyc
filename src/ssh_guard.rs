//! Every `ssh` spyc runs is made by one function,
//! `remote::ssh::ssh_command`, which puts `NO_FORWARDING` (no agent and no
//! X11 forwarding) first on its command line, so a new `ssh` can't miss it.
//!
//! Scans the production half of every `.rs` file under `src/` and
//! `crates/*/src/`, and fails on a `Command::new(` that could run `ssh` or
//! `scp` anywhere else: one in `src/remote/ssh.rs` outside the builder, or
//! one elsewhere whose program names `ssh` or `scp`, or, in `src/`, is a
//! `program` field (how `Ssh` and `Link` hold theirs). In `src/`, a literal
//! `"ssh"` or `"scp"`, or a path ending in one, outside that file fails too,
//! as a program named by a variable; and in that file, a literal `-A`, `-X`
//! or `-Y`, which turns forwarding on whatever came before. It reads
//! `Command::new(` calls and literals: an `ssh` inside a shell command line
//! is beyond it. It fails closed: it wants the builder, with one
//! `Command::new(` in it and `NO_FORWARDING` put on before the caller's
//! arguments, and the options it names.

use std::path::{Path, PathBuf};

use crate::guard_support::{production_half, string_literals, without_comments};

/// The file every `ssh` is made in, from the crate's root.
const BUILDER_FILE: &str = "src/remote/ssh.rs";
/// The builder's head.
const BUILDER: &str = "fn ssh_command(";
/// The call that makes a process.
const NEW: &str = "Command::new(";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A file only tests compile: `tests.rs`, `*_tests.rs`, `test_support.rs`,
/// `*_test_support.rs`, or one under a `tests` or `*_tests` directory.
fn test_only(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let in_tests_dir = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "tests" || n.ends_with("_tests"));
    name == "tests.rs"
        || name.ends_with("test_support.rs")
        || name.ends_with("_tests.rs")
        || in_tests_dir
}

/// The text from `open`, the index of an opening bracket `(` or `{`, to its
/// match, both included; to the end when it has none.
fn bracketed(code: &str, open: usize) -> &str {
    let (opener, closer) = match code.as_bytes().get(open) {
        Some(b'{') => (b'{', b'}'),
        _ => (b'(', b')'),
    };
    let mut depth = 0usize;
    for (i, b) in code.bytes().enumerate().skip(open) {
        if b == opener {
            depth += 1;
        } else if b == closer {
            depth -= 1;
            if depth == 0 {
                return &code[open..=i];
            }
        }
    }
    &code[open..]
}

/// Each `Command::new(` in `code`: where it is and its argument.
fn processes(code: &str) -> Vec<(usize, &str)> {
    code.match_indices(NEW)
        .map(|(at, _)| (at, bracketed(code, at + NEW.len() - 1)))
        .collect()
}

/// Whether a `Command::new(` whose argument is `arg` could run `ssh`, in
/// spyc's own crate (`in_spyc`), where `Ssh` and `Link` are, or another.
fn runs_ssh(arg: &str, in_spyc: bool) -> bool {
    let lower = arg.to_lowercase();
    lower.contains("ssh") || lower.contains("scp") || (in_spyc && arg.contains(".program"))
}

/// The 1-based line of byte `at` in `code`.
fn line_of(code: &str, at: usize) -> usize {
    code[..at].matches('\n').count() + 1
}

/// The offences in one production file, `rel` its path from the root and
/// `code` its production half without comments.
fn offences(rel: &str, code: &str) -> Vec<String> {
    let mut found = Vec::new();
    if rel == BUILDER_FILE {
        let builder = code.find(BUILDER).and_then(|at| {
            let open = at + code[at..].find('{')?;
            Some(open..open + bracketed(code, open).len())
        });
        for (at, arg) in processes(code) {
            if !builder.as_ref().is_some_and(|b| b.contains(&at)) {
                found.push(format!(
                    "{rel}:{}: Command::new{arg} outside `{BUILDER}`",
                    line_of(code, at)
                ));
            }
        }
        // ssh's `-A`, `-X` and `-Y` turn forwarding on whatever came before.
        for (line, text) in string_literals(code) {
            if ["-A", "-X", "-Y"].contains(&text.as_str()) {
                found.push(format!(
                    "{rel}:{line}: \"{text}\" turns forwarding on past NO_FORWARDING"
                ));
            }
        }
        return found;
    }
    let in_spyc = rel.starts_with("src/");
    for (at, arg) in processes(code) {
        if runs_ssh(arg, in_spyc) {
            found.push(format!(
                "{rel}:{}: Command::new{arg}: an ssh not made by `{BUILDER}`",
                line_of(code, at)
            ));
        }
    }
    if in_spyc {
        for (line, text) in string_literals(code) {
            let named = ["ssh", "scp"]
                .iter()
                .any(|p| text == *p || text.ends_with(&format!("/{p}")));
            if named {
                found.push(format!(
                    "{rel}:{line}: \"{text}\": a program named outside `{BUILDER_FILE}`"
                ));
            }
        }
    }
    found
}

#[test]
fn every_ssh_spyc_runs_is_made_by_the_one_builder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    if let Ok(crates) = std::fs::read_dir(root.join("crates")) {
        for krate in crates.flatten() {
            rust_files(&krate.path().join("src"), &mut files);
        }
    }
    let this = root.join("src/ssh_guard.rs");
    let mut scanned = 0;
    let mut offenders = Vec::new();
    let mut builder = None;
    for path in files.iter().filter(|p| **p != this && !test_only(p)) {
        let rel = path
            .strip_prefix(root)
            .expect("under the root")
            .to_string_lossy()
            .into_owned();
        let src = std::fs::read_to_string(path).expect("read a source file");
        let code = without_comments(&production_half(&src));
        scanned += 1;
        offenders.extend(offences(&rel, &code));
        if rel == BUILDER_FILE {
            builder = Some(code);
        }
    }
    assert!(scanned > 100, "scanned only {scanned} files");
    let code = builder.expect("the guard found src/remote/ssh.rs");
    let at = code
        .find(BUILDER)
        .expect("the guard found the one ssh builder, `fn ssh_command(`");
    let open = at + code[at..].find('{').expect("the builder's body");
    let body = bracketed(&code, open);
    assert_eq!(
        processes(body).len(),
        1,
        "the builder makes its one process: {body}"
    );
    let first = body.find(".args(NO_FORWARDING)");
    let then = body.find(".args(args)");
    assert!(
        first.zip(then).is_some_and(|(first, then)| first < then),
        "the builder puts NO_FORWARDING on every ssh, before its arguments: {body}"
    );
    let options = code
        .find("const NO_FORWARDING")
        .map(|at| &code[at..at + code[at..].find("];").unwrap_or(0)])
        .expect("the guard found NO_FORWARDING");
    for wanted in ["\"ForwardAgent=no\"", "\"ForwardX11=no\""] {
        assert!(options.contains(wanted), "NO_FORWARDING lacks {wanted}");
    }
    assert!(
        offenders.is_empty(),
        "an ssh made outside `{BUILDER}`, which asks for no forwarding:\n{}",
        offenders.join("\n")
    );
}

/// What the guard reads as an `ssh` made elsewhere, and what it lets be.
#[test]
fn the_guard_knows_an_ssh_when_it_sees_one() {
    let elsewhere = |code: &str| offences("src/app/other.rs", code);
    assert_eq!(elsewhere("Command::new(\"ssh\")").len(), 2);
    assert_eq!(elsewhere("Command::new(&link.program)").len(), 1);
    assert_eq!(elsewhere("std::process::Command::new(\"scp\")").len(), 2);
    assert_eq!(elsewhere("let p = \"ssh\"; Command::new(p)").len(), 1);
    assert_eq!(
        elsewhere("Command::new(\"sleep\"); Command::new(&binary)"),
        Vec::<String>::new()
    );
    let jar = offences(
        "crates/spyc-jar/src/spawn.rs",
        "Command::new(&spawn.program)",
    );
    assert_eq!(jar, Vec::<String>::new(), "the jar's own program");
    let builder = "fn ssh_command(p: &Path) -> Command { let c = Command::new(p); c }";
    assert_eq!(offences(BUILDER_FILE, builder), Vec::<String>::new());
    let outside = format!("{builder} fn other() {{ Command::new(&self.program) }}");
    assert_eq!(offences(BUILDER_FILE, &outside).len(), 1);
    let forwards = format!("{builder} fn other(c: &mut Command) {{ c.arg(\"-A\"); }}");
    assert_eq!(offences(BUILDER_FILE, &forwards).len(), 1);
    assert_eq!(elsewhere("let p = \"/usr/bin/ssh\";").len(), 1);
}
