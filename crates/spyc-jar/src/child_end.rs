//! Whether a child has ended, asked without reaping it: the one place that
//! asks, for the jar's program, an upgrade's children and spyc's own tabs.
//!
//! Asked for an end alone (`WEXITED`), Linux's `waitid` answers for nothing
//! else. macOS's, given `WNOWAIT` too, also answers for a child that has
//! stopped, at once and every time it is asked, for as long as the child is
//! stopped. So a wait that took any answer for the end took a stop for one,
//! and a wait that asked again at once spun.
//!
//! [`see_stopped`] and [`is_stopped`] are the ones that ask for a stop.

use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, WaitId, WaitIdOptions, WaitIdStatus, waitid};

/// How often [`wait`] looks at a child that is stopped, when the system
/// answers for the stop. It looks at no other.
const STOPPED_POLL: Duration = Duration::from_millis(100);

/// How `pid`, a child of this process, ended, or `None` while it hasn't,
/// running or stopped. It is left to be reaped.
pub fn look(pid: Pid) -> Result<Option<WaitIdStatus>, Errno> {
    ask(pid, WaitIdOptions::NOHANG)
}

/// Wait for `pid`, a child of this process, to end, however long it runs or
/// is stopped, and say how it did. It is left to be reaped.
pub fn wait(pid: Pid) -> Result<WaitIdStatus, Errno> {
    loop {
        if let Some(end) = ask(pid, WaitIdOptions::empty())? {
            return Ok(end);
        }
        std::thread::sleep(STOPPED_POLL);
    }
}

/// How often [`see_stopped`] looks.
const STOP_POLL: Duration = Duration::from_millis(1);

/// How long [`see_stopped`] looks. A stop takes a moment to be acted on, and on a
/// machine short of processors more than the 100 ms it once had: its caller then
/// stopped a shell's job first, or never asked it to end. Running out says nothing of
/// the child, and the caller goes on: one held up in the kernel can't stop.
const STOP_SEEN: Duration = Duration::from_secs(2);

/// Wait a moment for `pid`, a child of this process that was sent a stop, to
/// have stopped, or ended.
pub fn see_stopped(pid: Pid) {
    let until = std::time::Instant::now() + STOP_SEEN;
    let options = WaitIdOptions::STOPPED
        | WaitIdOptions::EXITED
        | WaitIdOptions::NOWAIT
        | WaitIdOptions::NOHANG;
    while matches!(
        waitid(WaitId::Pid(pid), options),
        Ok(None) | Err(Errno::INTR)
    ) && std::time::Instant::now() < until
    {
        std::thread::sleep(STOP_POLL);
    }
}

/// Whether `pid`, a child of this process, is stopped now. "Can't tell" is no.
pub fn is_stopped(pid: Pid) -> bool {
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    waitid(WaitId::Pid(pid), options).is_ok_and(|seen| seen.is_some_and(|s| s.stopped()))
}

fn ask(pid: Pid, more: WaitIdOptions) -> Result<Option<WaitIdStatus>, Errno> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | more;
    loop {
        match waitid(WaitId::Pid(pid), options) {
            Err(Errno::INTR) => {}
            seen => return Ok(seen?.filter(is_an_end)),
        }
    }
}

/// Whether `status` tells of an end: an exit, or a signal's, with a core or
/// without.
fn is_an_end(status: &WaitIdStatus) -> bool {
    status.exited() || status.killed() || status.dumped()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::process::{Signal, kill_process};

    /// A stop is no end, whatever `waitid` answers for it: a look finds the
    /// child still there, and a wait goes on past the stop to the end.
    #[test]
    fn a_stopped_child_has_not_ended() {
        let mut child = std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("run cat");
        let pid = Pid::from_child(&child);
        kill_process(pid, Signal::STOP).expect("stop it");
        let stop = waitid(
            WaitId::Pid(pid),
            WaitIdOptions::STOPPED | WaitIdOptions::NOWAIT,
        );
        let looked = look(pid);
        // The status itself can't leave its thread: on macOS it holds a pointer.
        let ended_by = |s: &WaitIdStatus| s.terminating_signal();
        let thread = std::thread::spawn(move || wait(pid).as_ref().map(ended_by).map_err(|e| *e));
        child.kill().expect("end it");
        let waited = thread.join().expect("the wait");
        let after = look(pid);
        child.wait().expect("reap it");

        let stop = stop.expect("waitid").expect("its status");
        assert!(stop.stopped(), "premise: {stop:?}");
        assert!(!is_an_end(&stop), "a stop was taken for an end: {stop:?}");
        assert!(
            matches!(looked, Ok(None)),
            "a look at a stopped child: {looked:?}"
        );
        assert_eq!(waited, Ok(Some(9)), "the wait for a stopped child, killed");
        assert!(
            matches!(&after, Ok(Some(s)) if ended_by(s) == Some(9)),
            "a look at a child killed while stopped: {after:?}"
        );
    }

    /// A busy machine takes a while to act on a stop, or to send it: a caller that went
    /// on first would stop a shell's job before the shell, which then goes past it.
    #[test]
    fn a_stop_that_takes_a_while_is_waited_for() {
        let mut child = std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("run cat");
        let pid = Pid::from_child(&child);
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            kill_process(pid, Signal::STOP)
        });
        see_stopped(pid);
        let stopped = is_stopped(pid);
        late.join().expect("the stop").expect("stop it");
        child.kill().expect("end it");
        child.wait().expect("reap it");
        assert!(stopped, "it went on before the stop");
    }

    /// An exit is told with its code, and a child already reaped is an error,
    /// never a wait.
    #[test]
    fn an_exit_is_told_and_a_reaped_child_is_an_error() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 3"])
            .spawn()
            .expect("run sh");
        let pid = Pid::from_child(&child);
        let end = wait(pid);
        child.wait().expect("reap it");
        assert!(
            matches!(&end, Ok(s) if s.exit_status() == Some(3)),
            "{end:?}"
        );
        assert!(matches!(look(pid), Err(Errno::CHILD)));
        assert!(matches!(wait(pid), Err(Errno::CHILD)));
    }
}
