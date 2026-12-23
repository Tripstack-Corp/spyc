//! A host dropped without a shutdown reaps its program (#1915). A program
//! killed and never waited for stays a zombie until spyc exits, and a run
//! that drops thousands of hosts runs out of processes. The wait is never on
//! the thread that drops the host: that is the UI thread.

use std::io;
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread::{self, ThreadId};
use std::time::Duration;

use portable_pty::{Child, ChildKiller, ExitStatus};
use rustix::io::Errno;
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

use super::PtyHost;
use super::reap::Program;
use super::stray_tests::spec;

/// What `pid`, a child of this process, is now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Seen {
    Running,
    /// Ended and not yet waited for.
    Zombie,
    /// Waited for: no longer a child of this process.
    Reaped,
    Unread(Errno),
}

/// A look that waits for nothing and reaps nothing (`NOWAIT`), so the
/// zombie stays for whatever reaps it.
pub(super) fn look(pid: Pid) -> Seen {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(pid), options) {
        Ok(None) => Seen::Running,
        Ok(Some(_)) => Seen::Zombie,
        Err(Errno::CHILD) => Seen::Reaped,
        Err(e) => Seen::Unread(e),
    }
}

#[test]
fn a_host_dropped_without_a_shutdown_leaves_no_zombie() {
    let host = PtyHost::spawn(super::PtySpec {
        command: "cat",
        ..spec()
    })
    .expect("start cat on a PTY");
    let pid = host
        .process_id()
        .and_then(|p| i32::try_from(p).ok())
        .and_then(Pid::from_raw)
        .expect("cat's pid");
    assert_eq!(look(pid), Seen::Running, "cat runs until the drop");
    drop(host);
    crate::patience::until_seen(
        "the dropped host's program to be reaped",
        Duration::from_millis(10),
        || look(pid) == Seen::Reaped,
        || format!("{:?}", look(pid)),
    );
}

/// What the test sees of a dropped host and its program's wait.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Dropped,
    WaitEntered(ThreadId),
    WaitReturned,
}

/// A program whose wait blocks until the test lets it go, as one in
/// uninterruptible sleep does after SIGKILL.
#[derive(Debug)]
struct Held {
    pid: u32,
    steps: mpsc::Sender<Step>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl ChildKiller for Held {
    fn kill(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(super::reap::HandedOff)
    }
}

impl Child for Held {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(None)
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        let _ = self.steps.send(Step::WaitEntered(thread::current().id()));
        let _ = self
            .release
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv();
        let _ = self.steps.send(Step::WaitReturned);
        Ok(ExitStatus::with_exit_code(0))
    }
    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }
}

/// A host running `cat`, whose exit is [`Held`]'s: what the test lets it go
/// with, and `cat` to reap.
fn host_whose_exit_is_held(steps: mpsc::Sender<Step>) -> (PtyHost, mpsc::Sender<()>, Program) {
    let mut host = PtyHost::spawn(super::PtySpec {
        command: "cat",
        ..spec()
    })
    .expect("start cat on a PTY");
    let pid = host.process_id().expect("cat's pid");
    let (release, held) = mpsc::channel();
    let held = Held {
        pid,
        steps,
        release: Mutex::new(held),
    };
    let cat = std::mem::replace(&mut host.child, Box::new(held));
    (host, release, cat)
}

/// A quit ends a tab whose terminal has closed so: its program's exit, held
/// (as macOS holds it on output nobody reads), doesn't hold the quit.
#[test]
fn a_closed_hosts_program_the_kill_doesnt_end_holds_no_shutdown() {
    let (steps_tx, steps) = mpsc::channel();
    let (mut host, release, mut cat) = host_whose_exit_is_held(steps_tx.clone());
    host.closed = true;
    let quits = thread::spawn(move || {
        host.shutdown(Duration::ZERO);
        assert!(host.exit_status.is_none(), "an exit was made up");
        drop(host);
        let _ = steps_tx.send(Step::Dropped);
        thread::current().id()
    });
    let mut seen = Vec::new();
    crate::patience::until(
        "the host to be ended and dropped, and its program waited for",
        Duration::from_millis(10),
        || {
            seen.extend(steps.try_iter());
            seen.contains(&Step::Dropped) && seen.iter().any(|s| matches!(s, Step::WaitEntered(_)))
        },
    );
    let quit = quits.join().expect("the thread that ends the host");
    assert!(
        !seen.contains(&Step::WaitEntered(quit)),
        "ending the host waits for its program for ever: {seen:?}"
    );
    release.send(()).expect("release the program's wait");
    let _ = cat.kill();
    cat.wait().expect("reap cat");
}

/// A closed tab's program the kill doesn't end holds no quit for ever, and is
/// named to it by its tab and pid.
#[test]
fn a_closed_tabs_program_the_kill_doesnt_end_is_named() {
    let (steps_tx, _steps) = mpsc::channel();
    let (host, release, mut cat) = host_whose_exit_is_held(steps_tx);
    let pid = host.process_id().expect("cat's pid");
    let closes = crate::pane::Closes::default();
    closes.end_off_loop(Duration::ZERO, "tab cat".into(), host.into());
    let unseen = closes.wait();
    let _ = release.send(());
    let _ = cat.kill();
    cat.wait().expect("reap cat");
    let named: Vec<&str> = unseen.iter().map(|u| u.what.as_str()).collect();
    assert_eq!(named, [format!("tab cat (pid {pid})")]);
}

/// A quit ends a task so: a program the kill doesn't end, as one in an
/// uninterruptible call, is left without an exit, and the host's drop has a
/// thread wait for it.
#[test]
fn a_program_the_kill_doesnt_end_is_left_to_the_hosts_drop() {
    let (steps_tx, steps) = mpsc::channel();
    let (mut host, release, mut cat) = host_whose_exit_is_held(steps_tx.clone());
    let quits = thread::spawn(move || {
        host.shutdown_or_leave(Duration::ZERO, || {});
        assert!(!host.closed, "it was told as ended");
        assert!(host.exit_status.is_none(), "an exit was made up");
        drop(host);
        let _ = steps_tx.send(Step::Dropped);
        thread::current().id()
    });
    let mut seen = Vec::new();
    crate::patience::until(
        "the host to be ended and dropped, its program's wait held",
        Duration::from_millis(10),
        || {
            seen.extend(steps.try_iter());
            seen.contains(&Step::Dropped)
        },
    );
    let quit = quits.join().expect("the thread that ends the host");
    assert!(
        !seen.contains(&Step::WaitEntered(quit)),
        "ending the host waits for its program for ever: {seen:?}"
    );
    release.send(()).expect("release the program's wait");
    let _ = cat.kill();
    cat.wait().expect("reap cat");
}

#[test]
fn a_dropped_host_returns_while_its_programs_wait_still_blocks() {
    let (steps_tx, steps) = mpsc::channel();
    let (host, release, mut cat) = host_whose_exit_is_held(steps_tx.clone());
    let dropper = thread::Builder::new()
        .name("drops-the-host".into())
        .spawn(move || {
            drop(host);
            let _ = steps_tx.send(Step::Dropped);
        })
        .expect("start the thread that drops the host");
    let dropper_id = dropper.thread().id();

    let seen = std::cell::RefCell::new(Vec::new());
    let look = |want: &Step| {
        let mut seen = seen.borrow_mut();
        seen.extend(steps.try_iter());
        assert!(
            !seen.contains(&Step::WaitEntered(dropper_id)),
            "Drop waits for its program on the thread that dropped the host: {seen:?}"
        );
        seen.contains(want)
    };
    crate::patience::until_seen(
        "the dropped host's Drop to return",
        Duration::from_millis(10),
        || look(&Step::Dropped),
        || format!("Drop has not returned; seen {:?}", seen.borrow()),
    );
    assert!(
        !seen.borrow().contains(&Step::WaitReturned),
        "the wait is held until the test releases it"
    );

    release.send(()).expect("release the program's wait");
    crate::patience::until_seen(
        "the program's wait to return once released",
        Duration::from_millis(10),
        || look(&Step::WaitReturned),
        || format!("seen {:?}", seen.borrow()),
    );
    dropper.join().expect("the dropping thread ends");
    let seen = seen.into_inner();
    let entered = seen
        .iter()
        .filter(|s| matches!(s, Step::WaitEntered(_)))
        .count();
    assert_eq!(
        entered, 1,
        "the program is waited for once, off the dropping thread: {seen:?}"
    );
    let _ = cat.kill();
    cat.wait().expect("reap cat");
}
