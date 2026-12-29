//! macOS's own bash told from every other program ([`super::silent_shell`]), by
//! real ones, each leading a group of its own.

use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::silent_shell::never_asks;
use crate::fork_lock::Fork;
use crate::patience::until;

/// A program in a group of its own, which ends with the test: its input
/// stays open till then.
struct Leads(Child);

impl Leads {
    fn run(line: &[&str]) -> Self {
        let child = Command::new(line[0])
            .args(&line[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .fork_spawn();
        Self(child.expect("the program starts"))
    }

    fn reads(&mut self, line: &str) {
        let input = self.0.stdin.as_mut().expect("its input");
        input.write_all(line.as_bytes()).expect("it reads");
    }
}

impl Drop for Leads {
    fn drop(&mut self) {
        // A `cat` beside it reads the same input, and ends with that.
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn macoss_bash_and_sh_with_nothing_to_run_never_ask() {
    for line in [
        &["/bin/bash", "--norc"][..],
        &["/bin/bash", "--rcfile", "none"],
        &["/bin/sh"],
    ] {
        let shell = Leads::run(line);
        // `/bin/sh` is itself for a moment before it is a bash.
        until("the bash known", Duration::from_millis(5), || {
            never_asks(shell.0.id(), true)
        });
        assert!(never_asks(shell.0.id(), false), "{line:?}");
    }
}

/// Any of these may have asked, or reads the terminal for itself.
#[test]
fn no_other_program_is_taken_for_it() {
    for line in [
        &["/bin/zsh", "-f"][..],
        &["/bin/cat"],
        &["/bin/bash", "-c", "read x; true"],
        &["/bin/bash", "/dev/fd/0"],
    ] {
        let other = Leads::run(line);
        for marks_on in [true, false] {
            assert!(!never_asks(other.0.id(), marks_on), "{line:?}");
        }
    }
    assert!(!never_asks(u32::MAX, false), "nobody");
}

/// `x=$(fzf)`, or `tmux` in a startup file, is in the bash's group: marks that
/// are on may be its. With none on it may be what helps to make the prompt.
#[test]
fn a_program_in_the_bashs_group_has_its_paste_while_marks_are_on() {
    let mut shell = Leads::run(&["/bin/bash", "--norc"]);
    let group = shell.0.id();
    until("the bash known", Duration::from_millis(5), || {
        never_asks(group, true)
    });
    shell.reads("x=$(exec cat)\n");
    until("the program beside it", Duration::from_millis(5), || {
        crate::proc_group::group_pids(group).len() > 1
    });
    assert!(!never_asks(group, true), "the marks may be the program's");
    assert!(never_asks(group, false), "the bash reads next");
}
