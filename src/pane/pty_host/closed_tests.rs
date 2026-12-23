//! A host whose terminal has closed while its program runs on (#1936): a
//! program that closes its standard streams, as a daemon started in the
//! foreground does. Ending the host ends the program, asked first, and reaps
//! it; what the host has reaped already it signals no more, since the pid may
//! be another process's.

use std::io;
use std::sync::mpsc;
use std::time::Duration;

use portable_pty::{Child, ChildKiller, ExitStatus};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use super::reap_tests::{Seen, look};
use super::{ExitOutcome, ProgramEnd, PtyHost, PtySpec, stray_tests::spec};
use crate::patience::{HANG_GUARD, until, until_seen};
use crate::test_programs::{
    LETS_GO_SHELL, drops_a_terminal_that_stays_open, drops_its_terminal, echoes_lines_quietly, sh_c,
};

const EVERY: Duration = Duration::from_millis(10);

/// A host whose program let go of its terminal and runs on.
struct LetGo {
    host: PtyHost,
    program: Pid,
    /// The program's child, in its process group.
    child: u32,
    dir: tempfile::TempDir,
}

fn pid_of(host: &PtyHost) -> Pid {
    (host.process_id())
        .and_then(|p| i32::try_from(p).ok())
        .and_then(Pid::from_raw)
        .expect("the program's pid")
}

/// `command` on a PTY of spyc's, under a shell that lets its terminal close.
fn started(command: &str) -> PtyHost {
    PtyHost::spawn(PtySpec {
        command,
        exec_replace: true,
        shell: Some(LETS_GO_SHELL),
        ..spec()
    })
    .expect("start the program on a PTY")
}

/// [`started`], the host drained until its terminal closed.
fn drained_to_its_close(command: &str) -> PtyHost {
    let mut host = started(command);
    until("the program's terminal to close", EVERY, || {
        host.drain(|_| {});
        host.closed
    });
    host
}

/// A host told its terminal closed, its program running on.
fn closed(deaf: bool) -> LetGo {
    let dir = tempfile::tempdir().unwrap();
    let host = drained_to_its_close(&drops_its_terminal(dir.path(), deaf));
    let_go(host, dir)
}

/// The same program in a session that opened `/dev/tty`: macOS keeps its
/// terminal open, so its host is never told of a close. Linux closes it.
fn still_open(deaf: bool) -> LetGo {
    let dir = tempfile::tempdir().unwrap();
    let host = started(&drops_a_terminal_that_stays_open(dir.path(), deaf));
    let mut c = let_go(host, dir);
    if cfg!(target_os = "macos") {
        c.host.drain(|_| {});
        assert!(!c.host.closed, "premise: the terminal stays open");
    }
    c
}

/// `host`, once its program has said in `dir` that it let go.
fn let_go(host: PtyHost, dir: tempfile::TempDir) -> LetGo {
    let program = pid_of(&host);
    let mut child = None;
    until("the program to say it let go", EVERY, || {
        let said = std::fs::read_to_string(dir.path().join("let-go")).unwrap_or_default();
        child = said.split_whitespace().nth(1).and_then(|p| p.parse().ok());
        said.ends_with('\n')
    });
    assert_eq!(look(program), Seen::Running, "premise: the program runs on");
    assert!(host.exit_status.is_none(), "premise: with no exit seen");
    LetGo {
        host,
        program,
        child: child.expect("the child's pid"),
        dir,
    }
}

fn until_reaped(program: Pid) {
    until_seen(
        "the program to end and be reaped",
        EVERY,
        || look(program) == Seen::Reaped,
        || format!("{:?}", look(program)),
    );
}

/// `child` ended: its parent has gone, so nothing here reaps it.
fn until_gone(child: u32) {
    until("the program's child to end", EVERY, || {
        crate::test_jars::started_at(child).is_none()
    });
}

/// A tab closed: the host is dropped, and its program ignores the hangup,
/// as its child in its group does.
#[test]
fn a_closed_hosts_program_that_ignores_the_hangup_ends_and_is_reaped() {
    let c = closed(true);
    drop(c.host);
    until_reaped(c.program);
    until_gone(c.child);
}

/// One stopped by `^Z` can't act on the hangup.
#[test]
fn a_closed_hosts_stopped_program_ends_and_is_reaped() {
    let c = closed(false);
    kill_process_group(c.program, Signal::STOP).expect("stop the program");
    drop(c.host);
    until_reaped(c.program);
    until_gone(c.child);
}

/// A quit: spyc is about to go, so the program has ended once the call
/// returns.
#[test]
fn a_closed_hosts_program_has_ended_once_a_shutdown_returns() {
    let mut c = closed(true);
    c.host.shutdown(Duration::ZERO);
    assert_eq!(look(c.program), Seen::Reaped);
    let end = c.host.exit_status.as_ref().map(ProgramEnd::of);
    assert!(
        matches!(
            end,
            Some(ProgramEnd::NamedSignal(_) | ProgramEnd::Signal(9))
        ),
        "{end:?}"
    );
    until_gone(c.child);
}

/// The hangup comes first, and a program that ends on it isn't killed.
#[test]
fn a_shutdown_asks_a_closed_hosts_program_to_end_first() {
    let mut c = closed(false);
    c.host.shutdown(HANG_GUARD);
    let end = c.host.exit_status.as_ref().map(ProgramEnd::of);
    assert_eq!(end, Some(ProgramEnd::Code(0)));
    let asked = std::fs::read_to_string(c.dir.path().join("asked")).unwrap();
    assert_eq!(asked.trim(), c.program.as_raw_nonzero().to_string());
    until_gone(c.child);
}

/// A dropped host's does too: the hangup is spyc's own, its terminal held
/// open here, and what ends in the grace isn't killed.
#[test]
fn a_dropped_hosts_program_is_asked_to_end_first() {
    let mut c = closed(false);
    let _open = c.host.master.try_clone_reader().unwrap();
    let program = std::mem::replace(&mut c.host.child, Box::new(super::reap::HandedOff));
    super::reap::end_beside(program, HANG_GUARD);
    until_reaped(c.program);
    let asked = std::fs::read_to_string(c.dir.path().join("asked")).unwrap();
    assert_eq!(asked.trim(), c.program.as_raw_nonzero().to_string());
    until_gone(c.child);
}

/// A program that has ended, its exit not yet taken when the tab closes.
#[test]
fn a_closed_host_dropped_as_its_program_ended_leaves_no_zombie() {
    let c = closed(false);
    kill_process_group(c.program, Signal::KILL).expect("end the program");
    until("the program to end", EVERY, || {
        look(c.program) == Seen::Zombie
    });
    drop(c.host);
    assert_eq!(look(c.program), Seen::Reaped);
}

/// A quit, or a tab's close, where the terminal still reads as open: the ask
/// to end comes first.
#[test]
fn a_shutdown_asks_a_program_that_let_go_of_an_open_terminal_to_end_first() {
    let mut c = still_open(false);
    c.host.shutdown(HANG_GUARD);
    let end = c.host.exit_status.as_ref().map(ProgramEnd::of);
    assert_eq!(end, Some(ProgramEnd::Code(0)));
    let asked = std::fs::read_to_string(c.dir.path().join("asked")).unwrap();
    assert_eq!(asked.trim(), c.program.as_raw_nonzero().to_string());
    until_gone(c.child);
}

/// One deaf to the ask and to the hangup is killed, and so is its child.
#[test]
fn a_deaf_program_that_let_go_of_an_open_terminal_has_ended_once_a_shutdown_returns() {
    let mut c = still_open(true);
    c.host.shutdown(Duration::ZERO);
    assert_eq!(look(c.program), Seen::Reaped);
    until_gone(c.child);
}

/// So is one whose host is dropped with no shutdown.
#[test]
fn a_dropped_hosts_deaf_program_that_let_go_of_an_open_terminal_ends_and_is_reaped() {
    let c = still_open(true);
    drop(c.host);
    until_reaped(c.program);
    until_gone(c.child);
}

/// Another tab's program, which answers each line it's sent.
struct Other(PtyHost);

impl Other {
    fn start(command: &str) -> Self {
        let host = PtyHost::spawn(PtySpec {
            command: &sh_c(command),
            exec_replace: true,
            ..spec()
        })
        .expect("start another tab's program");
        let mut other = Self(host);
        other.answers("premise");
        other
    }

    fn pid(&self) -> u32 {
        self.0.process_id().expect("its pid")
    }

    fn answers(&mut self, line: &str) {
        let mut said = String::new();
        self.0.write_all(format!("{line}\n").as_bytes()).unwrap();
        until(&format!("an answer to {line}"), EVERY, || {
            self.0.drain(|b| said.push_str(&String::from_utf8_lossy(b)));
            assert!(!self.0.closed, "another tab's program was ended: {line}");
            said.contains(&format!("got={line}"))
        });
    }
}

/// A program that has gone, whose pid names another process now: what each
/// look for its exit gives, the last one repeated.
#[derive(Debug)]
struct Gone {
    pid: u32,
    looks: Vec<Result<Option<ExitStatus>, Errno>>,
    /// Closes once whatever holds this has let go of it.
    _held: mpsc::SyncSender<()>,
}

impl ChildKiller for Gone {
    fn kill(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(super::reap::HandedOff)
    }
}

impl Child for Gone {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let look = if self.looks.len() > 1 {
            self.looks.remove(0)
        } else {
            self.looks[0].clone()
        };
        Ok(look?)
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(ExitStatus::with_exit_code(0))
    }
    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }
}

/// Once its program was waited for, here or by the system (spyc started with
/// `SIGCHLD` ignored), a closed host signals nothing: the pid may be another
/// tab's program's, which still answers. Where the program was still there at
/// the first look, that one ignores the hangup the look allows.
#[test]
fn a_closed_host_whose_program_has_gone_signals_no_other() {
    let taken = || Ok(Some(ExitStatus::with_exit_code(0)));
    let mut hears_all = Other::start(&echoes_lines_quietly());
    let mut deaf = Other::start(&format!("trap \"\" HUP; {}", echoes_lines_quietly()));
    for (when, looks) in [
        ("taken", vec![taken()]),
        ("reaped-by-the-system", vec![Err(Errno::CHILD)]),
        ("gone-since-the-hangup", vec![Ok(None), Err(Errno::CHILD)]),
        ("ended-since-the-hangup", vec![Ok(None), taken()]),
    ] {
        let other = if matches!(looks[0], Ok(None)) {
            &mut deaf
        } else {
            &mut hears_all
        };
        for shut_down in [false, true] {
            let mut host = drained_to_its_close("true");
            host.child.wait().expect("reap it");
            host.exit_status = None;
            let (held, let_go) = mpsc::sync_channel(0);
            host.child = Box::new(Gone {
                pid: other.pid(),
                looks: looks.clone(),
                _held: held,
            });
            if shut_down {
                host.shutdown(HANG_GUARD);
            }
            drop(host);
            assert!(let_go.recv().is_err(), "nothing is sent on it");
            other.answers(&format!("{when}-{shut_down}"));
        }
    }
}

/// A jarred program is its jar's to end: the pid the jar told of is never
/// signalled from here, though no exit has come.
#[test]
fn a_closed_jarred_host_signals_no_pid_itself() {
    let mut other = Other::start(&echoes_lines_quietly());
    let (_jar, mut host) = crate::pane::jar::fake::host_in_fake_jar(other.pid());
    host.closed = true;
    drop(host);
    other.answers("jarred");
}

/// A program whose exit a first look misses, as on macOS, where the terminal
/// closes during it.
#[derive(Debug)]
struct EndsLate {
    looks: u32,
}

impl ChildKiller for EndsLate {
    fn kill(&mut self) -> io::Result<()> {
        panic!("it has ended: nothing is to be killed");
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(super::reap::HandedOff)
    }
}

impl Child for EndsLate {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.looks += 1;
        Ok((self.looks > 1).then(|| ExitStatus::with_exit_code(3)))
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        Ok(ExitStatus::with_exit_code(3))
    }
    fn process_id(&self) -> Option<u32> {
        None
    }
}

/// #2330: a task's or capture's drain at the close misses the exit, and the
/// loop's reap right after it takes it.
#[test]
fn a_task_whose_exit_the_close_missed_shows_it() {
    let mut host = PtyHost::spawn(PtySpec {
        command: "true",
        exec_replace: true,
        ..spec()
    })
    .expect("start the program on a PTY");
    host.child.wait().expect("reap it");
    host.child = Box::new(EndsLate { looks: 0 });
    until("the terminal's close", EVERY, || {
        host.drain(|_| {}).newly_closed
    });
    assert!(host.exit_status.is_none(), "premise: the drain missed it");
    assert!(matches!(
        host.reap_exit(),
        ExitOutcome::Ended(ProgramEnd::Code(3))
    ));
}
