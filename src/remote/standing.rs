//! How each host stands, for the picker to say (`Space h`), and the user's own
//! end of a host's connection.
//!
//! A host the user disconnected stays so ([`Hosts::cut_off`]): no tab's wait, no
//! close and no agent's read there makes a connection to it until the user asks
//! for one ([`Hosts::ask_for`]).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{MutexGuard, PoisonError, TryLockError};
use std::time::Instant;

use super::own_session::Leader;
use super::ssh::Hosts;
use super::{Failure, Ready, Target};

/// How a host stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// Connected and readied, the system there, and the address the connection
    /// goes to, where `ssh` could say (`super::said`).
    Connected(Target, Option<IpAddr>),
    Connecting,
    /// The user disconnected it.
    CutOff,
    /// Not connected: when a tab that waits for it tries it next, and why the
    /// last try failed, if either is so.
    Not {
        next: Option<Instant>,
        failed: Option<Failure>,
    },
}

/// `lock` as it is, `None` while another holds it.
pub(super) fn free<'a, T>(
    lock: Result<MutexGuard<'a, T>, TryLockError<MutexGuard<'a, T>>>,
) -> Option<MutexGuard<'a, T>> {
    match lock {
        Ok(held) => Some(held),
        Err(TryLockError::Poisoned(held)) => Some(held.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

impl Hosts {
    /// How host `name` stands. It waits for nothing, as the loop asks it:
    /// `None` while another thread starts or ends a connection.
    pub fn standing(&self, name: &str) -> Option<Standing> {
        let master = free(self.masters.try_lock())?.get(name).cloned();
        let alive = match &master {
            Some(master) => {
                let process = free(master.process.try_lock())?;
                process.as_ref().is_some_and(Leader::alive)
            }
            None => false,
        };
        let away = self.away.look(name);
        if away.cut_off {
            return Some(Standing::CutOff);
        }
        if alive && let Some((_, ready)) = self.readied().get(name) {
            let at = master.and_then(|m| m.at.get().copied().flatten());
            return Some(Standing::Connected(ready.target, at));
        }
        if away.connecting {
            return Some(Standing::Connecting);
        }
        let (next, failed) = (away.next, away.failed);
        Some(Standing::Not { next, failed })
    }

    fn readied(&self) -> MutexGuard<'_, HashMap<String, (super::Link, Ready)>> {
        self.readied.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user disconnects host `name`: from here on nothing connects it but
    /// [`Self::ask_for`]. Its connection is ended by [`Self::end_cut_off`].
    pub fn cut_off(&self, name: &str) {
        self.away.cut_off(name);
    }

    /// End the connection of host `name`, unless the user has asked for it again
    /// since [`Self::cut_off`]. It may wait for `ssh` to end.
    pub fn end_cut_off(&self, name: &str) {
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.is_cut_off(name) {
            return;
        }
        let master = masters.remove(name);
        self.readied().remove(name);
        drop(masters);
        if let Some(master) = master {
            master.end_by_pid();
        }
    }

    /// Whether the user has disconnected host `name`.
    pub fn is_cut_off(&self, name: &str) -> bool {
        self.away.look(name).cut_off
    }

    /// The user asks for host `name`: it may be connected again, and whoever waits
    /// for it tries it at once.
    pub fn ask_for(&self, name: &str) {
        self.away.asked_for(name);
        self.hurry(name);
    }
}

/// `hosts`' connect of `name`, noted from its start to its end, with how it went.
pub(super) struct Connecting<'a> {
    hosts: &'a Hosts,
    name: &'a str,
    pub(super) failed: Option<Failure>,
}

impl<'a> Connecting<'a> {
    pub(super) fn new(hosts: &'a Hosts, name: &'a str) -> Self {
        hosts.away.connects(name);
        Self {
            hosts,
            name,
            failed: None,
        }
    }
}

impl Drop for Connecting<'_> {
    fn drop(&mut self) {
        self.hosts.away.connect_ended(self.name, self.failed.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused() -> Failure {
        Failure::CantConnect("Connection refused".into())
    }

    /// A host reads as connecting for as long as a connect of it runs, then by
    /// how that went, until the next begins.
    #[test]
    fn a_host_stands_as_its_last_connect_went() {
        let hosts = Hosts::default();
        let not = |failed| Some(Standing::Not { next: None, failed });
        assert_eq!(hosts.standing("a"), not(None));
        let mut first = Connecting::new(&hosts, "a");
        assert_eq!(hosts.standing("a"), Some(Standing::Connecting));
        assert_eq!(hosts.standing("b"), not(None), "another host's connect");
        first.failed = Some(refused());
        drop(first);
        assert_eq!(hosts.standing("a"), not(Some(refused())));
        let second = Connecting::new(&hosts, "a");
        assert_eq!(hosts.standing("a"), Some(Standing::Connecting));
        drop(second);
        assert_eq!(hosts.standing("a"), not(None));
    }

    /// The loop's look waits for no thread that starts or ends a connection.
    #[test]
    fn a_look_at_a_host_waits_for_no_lock() {
        let hosts = Hosts::default();
        let held = hosts.masters.lock().unwrap();
        assert_eq!(hosts.standing("a"), None);
        drop(held);
        assert!(hosts.standing("a").is_some());
    }

    /// A disconnected host is refused before any `ssh` runs, until it is asked
    /// for; the hurry of a tab or a changed setting doesn't ask for it.
    #[test]
    fn only_the_user_connects_a_disconnected_host() {
        let hosts = Hosts::default();
        let dir = tempfile::tempdir().unwrap();
        let ssh = super::super::Ssh {
            program: "/nowhere/ssh".into(),
            args: Vec::new(),
            env: Vec::new(),
            control_dir: dir.path().join("ctl"),
            alive: super::super::Alive::default(),
        };
        let master = || hosts.master(&ssh, "a", "a.example").map(|_| ());
        hosts.cut_off("a");
        assert_eq!(hosts.standing("a"), Some(Standing::CutOff));
        assert_eq!(master(), Err(Failure::CutOff));
        hosts.hurry("a");
        assert_eq!(master(), Err(Failure::CutOff));
        hosts.ask_for("a");
        assert!(matches!(master(), Err(Failure::CantConnect(_))));
        // One asked for again meanwhile isn't ended.
        hosts.end_cut_off("a");
        assert_ne!(hosts.standing("a"), Some(Standing::CutOff));
    }
}
