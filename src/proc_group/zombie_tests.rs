//! #1968: a zombie has ended, though `kill(pid, 0)` finds it. Its parent
//! may never reap it: in a container with no init, pid 1 doesn't.

use super::{Saved, alive, left_of_exactly, read_of, saved_exactly, saved_without_start};
use crate::fork_lock::Fork;
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
use std::os::unix::process::CommandExt;

/// A question to ask until it says yes: has the killed group `pgid` gone?
///
/// No process in the group says so, where someone reaps its orphans. Where
/// nobody does, as in a container with no init, a signal finds what has ended,
/// so the group has gone too once two listings in a row find only processes
/// that have ended, the second none that the first didn't: what has ended
/// forks no more.
pub fn killed_group_gone(pgid: u32) -> impl FnMut() -> bool {
    let group = Pid::from_raw(i32::try_from(pgid).unwrap()).unwrap();
    let mut ended_before: Vec<u32> = Vec::new();
    move || {
        if rustix::process::test_kill_process_group(group) == Err(rustix::io::Errno::SRCH) {
            return true;
        }
        let listed = super::group_pids(pgid);
        let ended = !listed.is_empty() && !listed.iter().any(|p| crate::running::runs(*p));
        let known = listed.iter().all(|p| ended_before.contains(p));
        ended_before = if ended { listed } else { Vec::new() };
        ended && known
    }
}

/// Its first thread calls `pthread_exit`; its other thread runs on until its
/// input ends.
#[cfg(target_os = "linux")]
const FIRST_THREAD_ENDS: &str = "import ctypes, os, sys, threading
def on(): sys.stdin.buffer.read(); os._exit(0)
threading.Thread(target=on, daemon=True).start()
ctypes.CDLL(None).pthread_exit(None)";

/// A program whose first thread has ended while another runs, ended and
/// reaped as this drops.
#[cfg(target_os = "linux")]
pub struct FirstThreadEnded {
    child: std::process::Child,
    pub pid: u32,
    pub started: u64,
    pub exact: super::Exact,
}

#[cfg(target_os = "linux")]
impl FirstThreadEnded {
    pub fn start() -> Self {
        let child = std::process::Command::new("python3")
            .args(["-c", FIRST_THREAD_ENDS])
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .fork_spawn()
            .expect("python3 starts");
        let pid = child.id();
        let read = read_of(pid);
        let super::Start::At(started) = read.start else {
            panic!("premise: a running child's start reads: {read:?}");
        };
        let stat = || std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        crate::patience::until_seen(
            "the program's first thread to end",
            std::time::Duration::from_millis(10),
            || {
                stat()
                    .rsplit_once(") ")
                    .is_some_and(|(_, rest)| rest.starts_with('Z'))
            },
            stat,
        );
        Self {
            child,
            pid,
            started,
            exact: read.exact,
        }
    }

    /// Whether its other thread still runs.
    pub fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

#[cfg(target_os = "linux")]
impl Drop for FirstThreadEnded {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

/// A program whose first thread has ended while another runs has not ended,
/// though Linux shows it in a zombie's state, `Z`, for as long as it runs:
/// taken for ended, a restart would start a second copy beside it.
#[cfg(target_os = "linux")]
#[test]
fn a_program_whose_first_thread_has_ended_runs_while_another_does() {
    let mut program = FirstThreadEnded::start();
    let (pid, started, exact) = (program.pid, program.started, program.exact);
    let judged = [
        ("alive", alive(pid)),
        ("pid_alive", crate::sysinfo::pid_alive(pid)),
        (
            "saved_exactly",
            saved_exactly(pid, started, exact) == Saved::Ours,
        ),
        (
            "saved_without_start",
            saved_without_start(pid, exact) == Saved::Ours,
        ),
        (
            "left_of_exactly",
            left_of_exactly(pid, started, exact).pids == [pid],
        ),
    ];
    assert!(
        program.runs(),
        "premise: its other thread ran as it was judged"
    );
    let wrong: Vec<&str> = judged
        .iter()
        .filter(|(_, runs)| !*runs)
        .map(|(judge, _)| *judge)
        .collect();
    assert!(
        wrong.is_empty(),
        "these say a running program has ended: {wrong:?}"
    );
}

/// Every judge of whether a process runs says that a zombie has ended.
#[test]
fn a_zombie_has_ended_whoever_asks() {
    let mut child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .fork_spawn()
        .expect("a child starts");
    let pid = child.id();
    let read = read_of(pid);
    let super::Start::At(started) = read.start else {
        panic!("premise: a running child's start reads: {read:?}");
    };
    let judged = || {
        [
            ("alive", alive(pid)),
            ("pid_alive", crate::sysinfo::pid_alive(pid)),
            (
                "saved_exactly",
                saved_exactly(pid, started, read.exact) != Saved::Gone,
            ),
            (
                "saved_without_start",
                saved_without_start(pid, read.exact) != Saved::Gone,
            ),
            (
                "left_of_exactly",
                !left_of_exactly(pid, started, read.exact).is_empty(),
            ),
        ]
    };
    let running = judged();
    // Its input's end ends it; seen, and left for the test to reap below.
    drop(child.stdin.take());
    let ended = waitid(
        WaitId::Pid(Pid::from_raw(i32::try_from(pid).unwrap()).unwrap()),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    );
    let zombie = judged();
    child.wait().expect("reap");
    assert!(matches!(ended, Ok(Some(_))), "premise: it ended: {ended:?}");
    assert!(
        running.iter().all(|(_, runs)| *runs),
        "premise: each says a running child runs: {running:?}"
    );
    let wrong: Vec<&str> = zombie
        .iter()
        .filter(|(_, runs)| *runs)
        .map(|(judge, _)| *judge)
        .collect();
    assert!(wrong.is_empty(), "these say a zombie runs: {wrong:?}");
}

/// `cat`, reading until its input's end, in `group` (0: one of its own).
fn cat_in(group: u32) -> std::process::Child {
    std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .process_group(i32::try_from(group).expect("a group"))
        .fork_spawn()
        .expect("a child starts")
}

/// A zombie elsewhere in a program's group is nothing the program left,
/// while the program runs or after. Counted, it would block `^a R` for as
/// long as nothing reaps it.
#[test]
fn a_zombie_in_its_group_is_nothing_a_program_left() {
    let mut leader = cat_in(0);
    let pid = leader.id();
    let mut member = cat_in(pid);
    let read = read_of(pid);
    let super::Start::At(started) = read.start else {
        panic!("premise: a running child's start reads: {read:?}");
    };
    let left = || left_of_exactly(pid, started, read.exact).pids;
    let both = left();
    drop(member.stdin.take());
    let ended = waitid(
        WaitId::Pid(Pid::from_child(&member)),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    );
    let beside_it = left();
    drop(leader.stdin.take());
    leader.wait().expect("reap the program");
    let after_it = left();
    let member_pid = member.id();
    member.wait().expect("reap the member");
    let mut running = vec![pid, member_pid];
    running.sort_unstable();
    assert_eq!(both, running, "premise: a running member counts");
    assert!(matches!(ended, Ok(Some(_))), "premise: it ended: {ended:?}");
    assert_eq!(beside_it, [pid], "the zombie counts while the program runs");
    assert_eq!(after_it, [0_u32; 0], "the zombie counts after the program");
}
