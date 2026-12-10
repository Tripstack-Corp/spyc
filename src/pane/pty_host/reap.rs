//! A dropped host's program, reaped on a thread of its own (#1915). `Drop`
//! runs on the UI thread, so it sends the kill but can't wait for the end;
//! the thread waits, however long the end takes, so no killed program is
//! left a zombie.

use std::io;

use portable_pty::{Child, ChildKiller, ExitStatus};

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

/// What a dropped host holds once its program went to [`reap_beside`].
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
