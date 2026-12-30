//! An `ssh` waited for only while what asked for it is wanted (#2350, #2764).
//!
//! A tab's start says on its thread whether its tab is still there
//! (`spyc_jar::client::rest::while_wanted`). Once it isn't, the start ends the
//! `ssh` it waits for, its own child, and lands: a host that answers nothing
//! holds up neither a quit, a handover nor a closed project. That ends nothing
//! on the host, and says nothing of what a script sent there did: a start given
//! up is one with no answer (SPYC-TRAP `remote-start-once`).
//!
//! A login is every connect's of its host. So whoever may use it holds a
//! [`Wanting`], one who only waits for its turn and a closed tab's end among them,
//! and the login is ended as the last of them lets go. One who leaves it
//! before then leaves it to the others.

use std::io;
use std::process::{Child, ExitStatus};
use std::sync::PoisonError;
use std::time::Duration;

use spyc_jar::client::rest::{may_be_unwanted, still_wanted};

use super::Failure;
use super::ssh::Hosts;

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

/// Whether a try that failed with `failure` was given up here, which says
/// nothing of its host: its login was left, or a script's `ssh` ended.
pub(super) fn was_given_up(failure: &Failure) -> bool {
    let ended = matches!(failure, Failure::Lost { .. } | Failure::Ended { .. });
    *failure == unwanted() || (ended && !still_wanted())
}

/// One who may use the login of a host, until this drops.
pub struct Wanting<'a> {
    hosts: &'a Hosts,
    name: String,
}

impl std::fmt::Debug for Wanting<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Wanting").field(&self.name).finish()
    }
}

impl Hosts {
    /// Have a login of host `name` go on for as long as this is held.
    pub fn wanting(&self, name: &str) -> Wanting<'_> {
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        *wanted.entry(name.to_string()).or_default() += 1;
        drop(wanted);
        Wanting {
            hosts: self,
            name: name.to_string(),
        }
    }
}

impl Drop for Wanting<'_> {
    fn drop(&mut self) {
        // Held from the last look at who wants it until the login has ended: a
        // next one starts under this lock, at the same socket.
        let mut masters = (self.hosts.masters.lock()).unwrap_or_else(PoisonError::into_inner);
        let mut wanted = (self.hosts.wanted.lock()).unwrap_or_else(PoisonError::into_inner);
        if let Some(others) = wanted.get_mut(&self.name).filter(|n| **n > 1) {
            *others -= 1;
            return;
        }
        wanted.remove(&self.name);
        drop(wanted);
        if masters.get(&self.name).is_some_and(|m| m.logs_in())
            && let Some(master) = masters.remove(&self.name)
        {
            master.end_by_pid();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script's `ssh` is ended once its thread wants it no more, and waited
    /// out by a thread that was never asked.
    #[test]
    fn a_scripts_ssh_ends_with_the_want_of_it() {
        use crate::fork_lock::Fork as _;
        let run = |script: &str| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]).fork_spawn().expect("a shell")
        };
        let how = waited(&mut run("exit 3")).expect("its end");
        assert_eq!(how.code(), Some(3));
        let _asking = spyc_jar::client::rest::while_wanted(|| false);
        let how = waited(&mut run("exec sleep 600")).expect("its end");
        assert_eq!(how.code(), None, "it wasn't ended: {how:?}");
    }

    /// A try given up says nothing of its host; a refusal does, whoever asked.
    #[test]
    fn only_what_was_given_up_here_says_nothing_of_the_host() {
        let refused = Failure::CantConnect("Connection refused".into());
        let lost = Failure::Lost {
            step: "looking",
            said: String::new(),
        };
        assert!(was_given_up(&unwanted()));
        let ended = Failure::Ended {
            step: "looking",
            said: String::new(),
        };
        assert!(!was_given_up(&refused) && !was_given_up(&lost) && !was_given_up(&ended));
        let _asking = spyc_jar::client::rest::while_wanted(|| false);
        assert!(!was_given_up(&refused));
        assert!(was_given_up(&lost) && was_given_up(&ended));
    }
}
