//! A command that opens with an assignment runs in a tab as it runs typed at
//! a shell, whether or not its assignments can be split from its program.

use super::exec_command;
use crate::fork_lock::Fork as _;

/// Lines whose assignments' end can't be told, each with `pp` as its program.
const UNSPLIT: [&str; 8] = [
    "A=$(case x in (x) echo hi;; esac) pp x",
    "A=$(case x in x) echo hi;; esac) pp x",
    "A=$(echo hi # there\n) pp x",
    "A=$(cat <<E\nhi\nE\n) pp x",
    "A=$(cat <<<hi\n) pp x",
    "A=1; pp x",
    "A=1 && pp x",
    "A=1\npp x",
];

/// Lines whose assignments can be split, a `$'…'` that ends in an escaped
/// backslash among them.
const SPLIT: [(&str, &str); 3] = [
    ("A=$'a\\\\' pp x", "A=$'a\\\\' exec pp x"),
    ("A=$'\\\\\\\\' B=2 pp x", "A=$'\\\\\\\\' B=2 exec pp x"),
    ("A=\"a b\" pp x", "A=\"a b\" exec pp x"),
];

/// `line` run by `shell`: its exit code and output.
fn run(shell: &str, line: &str, dir: &std::path::Path) -> (Option<i32>, String) {
    let out = std::process::Command::new(shell)
        .args(["-c", line])
        .env_clear()
        .env(crate::test_jars::LIFELINE, crate::test_jars::lifeline())
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .env("HOME", dir)
        .env("ZDOTDIR", dir)
        .current_dir(dir)
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code(), said)
}

/// `exec` ahead of an assignment has the shell look for a program named
/// `A=…`, and the tab end at once with 127.
#[test]
fn exec_never_goes_before_an_assignment() {
    for line in UNSPLIT {
        assert_eq!(exec_command(line), line);
    }
    for line in ["A='open pp", "A+=1 pp", "  A=(a b); pp"] {
        assert_eq!(exec_command(line), line);
    }
    for (line, with_exec) in SPLIT {
        assert_eq!(exec_command(line), with_exec);
    }
    // Only a line that opens with one: the rest take their `exec` as ever.
    for line in ["pp A=1", "pp x; A=1", "env A=1 pp", "--a=b", "a/b=c"] {
        assert_eq!(exec_command(line), format!("exec {line}"));
    }
}

/// Each line has the output and the exit code in a tab that it has typed at
/// the shell, in each shell this machine has.
#[test]
fn a_line_that_opens_with_an_assignment_runs_as_typed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let pp = "#!/bin/sh\nprintf 'A<%s> B<%s> <%s>' \"$A\" \"$B\" \"$*\"\nexit 7\n";
    crate::fork_lock::write_program(dir.join("pp"), pp).unwrap();
    let mut apart = Vec::new();
    let mut ran = 0;
    for shell in ["/bin/sh", "/bin/bash", "/bin/zsh"] {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        for line in UNSPLIT.into_iter().chain(SPLIT.map(|(line, _)| line)) {
            let typed = run(shell, line, &dir);
            let tab = run(shell, &exec_command(line), &dir);
            ran += usize::from(typed.0 == Some(7));
            if typed != tab {
                apart.push(format!("{shell} {line:?}: typed {typed:?}, tab {tab:?}"));
            }
        }
    }
    assert!(ran >= UNSPLIT.len(), "only {ran} lines started the program");
    assert!(apart.is_empty(), "{apart:#?}");
}
