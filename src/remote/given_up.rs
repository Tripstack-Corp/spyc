//! An `ssh` waited for only while what asked for it is wanted (#2764).
//!
//! A tab's start says on its thread whether its tab is still there
//! (`spyc_jar::client::rest::while_wanted`). Once it isn't, the start ends the
//! `ssh` it waits for, its own child, and lands: a host that answers nothing
//! holds up neither the closed tab's project nor a handover. That ends nothing
//! on the host, and says nothing of what a script sent there did: a start given
//! up is one with no answer (SPYC-TRAP `remote-start-once`).
//!
//! A login is every connect's of its host, so it is given up only when no other
//! connect waits for it.

use std::io;
use std::process::{Child, ExitStatus};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use spyc_jar::client::rest::{may_be_unwanted, still_wanted};

use super::Failure;
use super::ssh::{Hosts, Master};

/// How often a script's `ssh` is looked at on a thread that may come to want it
/// no more.
const POLL: Duration = Duration::from_millis(10);

/// How the `ssh` `child`, which runs a script, ended: ended here once this
/// thread wants it no more.
pub(super) fn waited(child: &mut Child) -> io::Result<ExitStatus> {
    if !may_be_unwanted() {
        return child.wait();
    }
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if !still_wanted() {
            child.kill()?;
            return child.wait();
        }
        std::thread::sleep(POLL);
    }
}

/// What a connect whose tab has closed comes to.
pub(super) fn unwanted() -> Failure {
    Failure::CantConnect("its tab closed while it logged in".into())
}

impl Hosts {
    /// Whether this thread, which started `master` for host `name` and waits for
    /// its login, wants it no more and no other connect waits for it. It is ended
    /// under the lock a next one starts under, at the same socket.
    pub(super) fn login_given_up(&self, name: &str, master: &Arc<Master>) -> bool {
        if still_wanted() {
            return false;
        }
        // A connect takes its share of a master under this lock: beside the
        // registry's and this thread's own, each is a connect's.
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::strong_count(master) > 2 {
            return false;
        }
        if (masters.get(name)).is_some_and(|m| Arc::ptr_eq(m, master)) {
            masters.remove(name);
        }
        master.end_by_pid();
        drop(masters);
        true
    }
}
