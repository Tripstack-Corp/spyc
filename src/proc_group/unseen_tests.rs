//! A program that can't be looked at, or ends as it is looked at, hides
//! nothing of what runs (#2533): each would let a restart start a second copy.

use std::io::BufRead as _;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use super::{
    NOT_PERMITTED, PROC_HIDDEN, SHOWN_ONCE, Saved, Start, left_of_exactly, saved_exactly, start_of,
};
use crate::fork_lock::Fork as _;
use crate::pane::jar::JarProcess;

/// A program leading its own group, and a member it started, until dropped.
struct Program {
    child: Child,
    member: u32,
    saved: JarProcess,
}

impl Program {
    fn start() -> Self {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 600 & echo $!; read _"])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .fork_spawn()
            .expect("a program starts");
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the program names its member");
        Self {
            member: line.trim().parse().expect("a pid"),
            saved: crate::pane::jar::process_of(child.id())
                .expect("premise: the program's start reads"),
            child,
        }
    }

    fn end(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }

    fn left(&self) -> Vec<u32> {
        left_of_exactly(self.saved.pid, self.saved.started, self.saved.exact).pids
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let group = i32::try_from(self.saved.pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .expect("a pid");
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        self.end();
    }
}

/// Where `/proc` doesn't show a program that a signal finds, it can't be
/// told from the one saved, so it counts as left; one no signal finds has
/// gone.
#[test]
fn a_program_proc_doesnt_show_is_not_taken_for_ended() {
    let mut program = Program::start();
    let judged = || {
        let saved = program.saved;
        saved_exactly(saved.pid, saved.started, saved.exact)
    };
    assert_eq!(judged(), Saved::Ours, "premise");
    PROC_HIDDEN.set(true);
    let (hidden, left) = (judged(), program.left());
    PROC_HIDDEN.set(false);
    assert_eq!(hidden, Saved::Unconfirmed);
    assert!(
        left.contains(&program.saved.pid),
        "a restart would start a copy: {left:?}"
    );
    program.end();
    PROC_HIDDEN.set(true);
    let ended = {
        let saved = program.saved;
        saved_exactly(saved.pid, saved.started, saved.exact)
    };
    PROC_HIDDEN.set(false);
    assert_eq!(ended, Saved::Gone);
}

/// Nor is one that spyc may not signal, as another user's: it runs, its
/// start unread. A read that says it has gone would free what it holds.
#[test]
fn a_pid_spyc_may_not_signal_has_not_gone_where_proc_hides_it() {
    let me = std::process::id();
    assert!(matches!(start_of(me), Start::At(_)), "premise");
    PROC_HIDDEN.set(true);
    NOT_PERMITTED.set(Some(me));
    let start = start_of(me);
    NOT_PERMITTED.set(None);
    PROC_HIDDEN.set(false);
    assert_eq!(start, Start::Unreadable);
}

/// A program that ends once its start has been read hides nothing it left.
/// The test shows the start of one that has gone, as that read found it.
#[test]
fn a_program_that_ends_as_it_is_read_hides_no_member_it_left() {
    let mut program = Program::start();
    let pid = program.saved.pid;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("its stat reads");
    program.end();
    assert_eq!(program.left(), [program.member], "premise: its member runs");
    SHOWN_ONCE.set(Some(stat));
    assert_eq!(program.left(), [program.member]);
    assert_eq!(SHOWN_ONCE.take(), None, "premise: its start was read");
}
