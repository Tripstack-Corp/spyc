//! A process of an ended program's that forks and exits as it is looked at
//! hides nothing (#2659): its child is in no list made before the fork.

use std::cell::RefCell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;

use super::{AS_LISTED, NONE_LISTED, left_of_exactly};
use crate::fork_lock::Fork as _;
use crate::pane::jar::JarProcess;

/// A program that leads its own group, told by a line each to go one step on,
/// until dropped.
struct Program {
    child: Child,
    /// Beside the child, whose `wait` would close it.
    told: ChildStdin,
    says: BufReader<ChildStdout>,
    saved: JarProcess,
}

impl Program {
    fn start(script: &str) -> Self {
        let mut child = Command::new("sh")
            .args(["-c", script])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .fork_spawn()
            .expect("a program starts");
        Self {
            told: child.stdin.take().expect("piped"),
            says: BufReader::new(child.stdout.take().expect("piped")),
            saved: crate::pane::jar::process_of(child.id())
                .expect("premise: the program's start reads"),
            child,
        }
    }

    /// Tell the process that waits to fork: its child's pid.
    fn forks(&mut self) -> u32 {
        writeln!(self.told).expect("the program reads");
        let mut line = String::new();
        self.says.read_line(&mut line).expect("it names its child");
        line.trim().parse().expect("a pid")
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let group = i32::try_from(self.saved.pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .expect("a pid");
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.child.wait();
    }
}

fn has_gone(pid: u32) {
    crate::patience::until(
        "the process that forked to have gone",
        std::time::Duration::from_millis(5),
        || !super::alive(pid),
    );
}

/// The program forks and exits once a look has listed it, and is read as
/// ended: the look finds the child it left.
#[test]
fn a_child_forked_as_its_program_is_looked_at_is_found() {
    let program = Program::start("read x; sleep 600 & echo $!");
    let saved = program.saved;
    let program = Rc::new(RefCell::new(program));
    let child = Rc::new(RefCell::new(None));
    let (forks, forked) = (Rc::clone(&program), Rc::clone(&child));
    AS_LISTED.with_borrow_mut(|steps| {
        steps.push_back(Box::new(move || {
            let mut program = forks.borrow_mut();
            *forked.borrow_mut() = Some(program.forks());
            program.child.wait().expect("the program ends");
        }));
    });
    let left = left_of_exactly(saved.pid, saved.started, saved.exact).pids;
    let child = child.borrow().expect("premise: it forked as it was listed");
    assert!(super::alive(child), "premise: its child runs");
    assert_eq!(left, [child], "a restart would start beside it");
}

/// The same twice over: that child forks and exits as the next look has listed
/// it. No number of looks says that nothing runs while each lists another.
#[test]
fn a_grandchild_forked_as_the_next_look_is_made_is_found() {
    let script = "exec 3<&0; read x; (read y <&3; sleep 600 & echo $!) & echo $!";
    let program = Program::start(script);
    let saved = program.saved;
    let program = Rc::new(RefCell::new(program));
    let pids = Rc::new(RefCell::new(Vec::new()));
    for step in 0..2 {
        let (forks, forked) = (Rc::clone(&program), Rc::clone(&pids));
        AS_LISTED.with_borrow_mut(|steps| {
            steps.push_back(Box::new(move || {
                let mut program = forks.borrow_mut();
                let pid = program.forks();
                if step == 0 {
                    program.child.wait().expect("the program ends");
                } else {
                    has_gone(forked.borrow()[0]);
                }
                forked.borrow_mut().push(pid);
            }));
        });
    }
    let left = left_of_exactly(saved.pid, saved.started, saved.exact).pids;
    AS_LISTED.with_borrow_mut(std::collections::VecDeque::clear);
    let pids = pids.borrow().clone();
    assert_eq!(pids.len(), 2, "a second look wasn't made: {left:?}");
    assert!(super::alive(pids[1]), "premise: the grandchild runs");
    assert_eq!(left, [pids[1]], "a restart would start beside it");
}

/// A look that can't list what runs says nothing of it: the program that has
/// gone may have left something, and a start beside that is refused.
#[test]
fn a_look_that_can_list_nothing_never_says_that_nothing_runs() {
    let mut program = Program::start("read x; sleep 600 & echo $!");
    let saved = program.saved;
    let child = program.forks();
    program.child.wait().expect("the program ends");
    let left = || left_of_exactly(saved.pid, saved.started, saved.exact);
    assert_eq!(left().pids, [child], "premise: its child runs");
    NONE_LISTED.set(true);
    let unlisted = left();
    NONE_LISTED.set(false);
    assert!(!unlisted.is_empty(), "a restart would start beside {child}");
    assert!(unlisted.named().is_empty(), "{unlisted:?}");
    assert_eq!(unlisted.untied(), Some(super::Untied::Unsure));
    assert_eq!(left().untied(), Some(super::Untied::Runs));
}

/// A process whose `/proc` files can't be read has gone, or is hidden from this
/// user, only when the kernel says so: with no file left to open, any may run.
#[test]
fn a_process_unread_for_want_of_a_file_isnt_gone() {
    use rustix::io::Errno;
    let gone = |e: Errno| super::looks::gone_or_hidden(&e.into());
    let says = [Errno::NOENT, Errno::SRCH, Errno::ACCESS, Errno::PERM].map(gone);
    assert_eq!(says, [true; 4]);
    let says_nothing = [Errno::MFILE, Errno::NFILE, Errno::NOMEM].map(gone);
    assert_eq!(says_nothing, [false; 3]);
}
