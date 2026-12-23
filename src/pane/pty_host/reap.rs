//! A dropped host's program, reaped on a thread of its own (#1915). `Drop`
//! runs on the UI thread, so it sends the signal but can't wait for the end;
//! the thread waits, however long the end takes, so no program is left a
//! zombie. One that outlived its terminal is ended there too, as a jar ends
//! its own (#1936): the hangup, a moment to end, then the kill.

use std::io;
use std::time::{Duration, Instant};

use portable_pty::{Child, ChildKiller, ExitStatus};
use rustix::process::Signal;

use super::kill_group;

/// A host's program.
pub(super) type Program = Box<dyn Child + Send + Sync>;

/// Wait for `program` on a detached thread, which reaps it when it ends. A
/// thread that can't start leaves it to be reaped at spyc's exit.
pub(super) fn reap_beside(mut program: Program) {
    let _ = std::thread::Builder::new()
        .name("spyc-reap".into())
        .spawn(move || {
            let _ = program.wait();
        });
}

/// How long a program has to end on the hangup before it is killed: as long
/// as a jar gives its own (`END_GRACE`, crates/spyc-jar/src/jar/life.rs).
pub(super) const END_GRACE: Duration = Duration::from_secs(2);
/// How often [`end_beside`] looks for the program's end.
const END_POLL: Duration = Duration::from_millis(20);

/// Hang up `program`'s process group, and see to its end on a detached
/// thread: killed once `grace` has passed without it, and reaped. The caller
/// has just looked, and found it running. Nothing else waits for it, so its
/// pid, its group's too, is no other process's before a look here takes its
/// exit, and no signal follows one that does. With no thread to see to it,
/// it is killed at once.
pub(super) fn end_beside(mut program: Program, grace: Duration) {
    let Some(pid) = program.process_id() else {
        return;
    };
    let signal = move |sig| kill_group(pid, sig);
    signal(Signal::HUP);
    let thread = std::thread::Builder::new()
        .name("spyc-end".into())
        .spawn(move || {
            let until = Instant::now() + grace;
            while matches!(program.try_wait(), Ok(None)) {
                if Instant::now() >= until {
                    signal(Signal::KILL);
                    let _ = program.wait();
                    return;
                }
                std::thread::sleep(END_POLL);
            }
        });
    if thread.is_err() {
        signal(Signal::KILL);
    }
}

/// What a dropped host holds once its program went to a thread here.
#[derive(Debug)]
pub(super) struct HandedOff;

impl ChildKiller for HandedOff {
    fn kill(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self)
    }
}

impl Child for HandedOff {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(None)
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        Err(io::Error::other("the program went to its reaper"))
    }
    fn process_id(&self) -> Option<u32> {
        None
    }
}
