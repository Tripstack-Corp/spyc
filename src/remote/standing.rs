//! How each host stands, for the picker to say (`Space h`), and the user's own
//! end of a host's connection.
//!
//! A host the user disconnected stays so ([`Hosts::cut_off`]): no tab's wait, no
//! close and no agent's read there makes a connection to it until the user asks
//! for one ([`Hosts::ask_for`]).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError, TryLockError};
use std::time::Instant;

use super::own_session::Leader;
use super::ssh::Hosts;
use super::{Failure, Ready, Target};
use crate::pane::jar::steps::Steps;

/// How a host stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// Connected and readied: the system there, what `ssh` was given for it, and the
    /// address the connection goes to, where `ssh` could say (`super::said`).
    Connected {
        system: Target,
        alias: String,
        at: Option<IpAddr>,
    },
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

/// Another thread has the connections just now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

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
            Some(master) if !master.leaving.load(Ordering::SeqCst) => {
                let process = free(master.process.try_lock())?;
                process.as_ref().is_some_and(Leader::alive)
            }
            _ => false,
        };
        let away = self.away.look(name);
        if away.cut_off {
            return Some(Standing::CutOff);
        }
        if alive
            && let Some(master) = master
            && let Some((_, ready)) = self.readied().get(name)
        {
            return Some(Standing::Connected {
                system: ready.target,
                alias: master.alias.clone(),
                at: master.at.get().copied().flatten(),
            });
        }
        if away.connecting {
            return Some(Standing::Connecting);
        }
        let (next, failed) = (away.next, away.failed);
        Some(Standing::Not { next, failed })
    }

    /// The steps of the connection to host `name`, for a tab that waits for it to
    /// show; `None` with no connection made or under way. `Err` while another
    /// thread starts or ends one.
    pub fn steps(&self, name: &str) -> Result<Option<Arc<Steps>>, Busy> {
        let masters = free(self.masters.try_lock()).ok_or(Busy)?;
        let steps = masters.get(name).map(|m| Arc::clone(&m.steps));
        drop(masters);
        Ok(steps)
    }

    /// When a tab that waits for host `name`, which can't be reached, tries it
    /// next; `None` while one does.
    pub fn next_try(&self, name: &str) -> Option<Instant> {
        let away = self.away.look(name);
        away.next.filter(|_| !away.connecting)
    }

    fn readied(&self) -> MutexGuard<'_, HashMap<String, (super::Link, Ready)>> {
        self.readied.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user disconnects host `name`, and the machines it left: from here on
    /// nothing connects them but [`Self::ask_for`]. Their connections are ended by
    /// [`Self::end_cut_off`].
    pub fn cut_off(&self, name: &str) {
        self.away.cut_off(name);
        for left in self.left_by(name) {
            self.away.cut_off(&left);
        }
    }

    /// End the connections of host `name`, unless the user has asked for it again
    /// since [`Self::cut_off`]: whether not. It may wait for `ssh` to end.
    pub fn end_cut_off(&self, name: &str) -> bool {
        for left in self.left_by(name) {
            self.end_one_cut_off(&left);
        }
        self.end_one_cut_off(name)
    }

    fn end_one_cut_off(&self, name: &str) -> bool {
        let masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.is_cut_off(name) {
            return false;
        }
        let master = masters.get(name).cloned();
        if let Some(master) = &master {
            master.leaving.store(true, Ordering::SeqCst);
        }
        drop(masters);
        // It stays registered until it has ended: the host's next master has the
        // same socket, which this one's end removes, so it waits for that end.
        if let Some(master) = master {
            self.forget_master(name, &master);
        }
        true
    }

    /// How many times the user has disconnected host `name`.
    pub(super) fn cuts(&self, name: &str) -> u64 {
        self.away.look(name).cuts
    }

    /// Whether the user has disconnected host `name`.
    pub fn is_cut_off(&self, name: &str) -> bool {
        self.away.look(name).cut_off
    }

    /// The user asks for host `name`: it may be connected again, as may the
    /// machines it left, and whoever waits for them tries them at once.
    pub fn ask_for(&self, name: &str) {
        for name in std::iter::once(name.to_string()).chain(self.left_by(name)) {
            self.away.asked_for(&name);
            self.hurry(&name);
        }
    }

    /// The hosts held as a thread that starts or ends a connection holds them:
    /// [`Hosts::standing`] says `None` until this drops.
    #[cfg(test)]
    pub fn held_as_by_a_connect(&self) -> impl Sized + '_ {
        self.masters.lock().unwrap_or_else(PoisonError::into_inner)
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
            ..super::super::Ssh::system(dir.path().join("ctl"))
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

    /// An `ssh` in `dir` whose master runs `body`, `$c` being its control socket:
    /// it knows every option, and says that any master answers.
    fn ssh(dir: &std::path::Path, body: &str) -> super::super::Ssh {
        let program = dir.join("ssh");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *' -V'|*'-O '*) exit 0;; esac\n\
             c=\"$*\"; c=\"${{c#*ControlPath=}}\"; c=\"${{c%% *}}\"\necho \"$c\" >> {} || exit 1\n{body}\n",
            dir.join("masters").display()
        );
        crate::fork_lock::write_program(&program, script).unwrap();
        super::super::Ssh {
            program,
            ..super::super::Ssh::system(dir.join("ctl"))
        }
    }

    /// The control socket of each master `ssh` has started.
    fn masters(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let said = std::fs::read_to_string(dir.join("masters")).unwrap_or_default();
        said.lines().map(Into::into).collect()
    }

    fn ready() -> Ready {
        Ready {
            target: Target::LinuxX86_64,
            runtime: String::new(),
            state: String::new(),
            entry: String::new(),
            jar: String::new(),
            jar_sha256: String::new(),
            spyc_sha256: String::new(),
            sockets: String::new(),
            home: String::new(),
            here: String::new(),
            pushed: false,
        }
    }

    /// Whether host `name` has a connection that isn't being ended.
    fn runs(hosts: &Hosts, name: &str) -> bool {
        let masters = hosts.masters.lock().unwrap();
        masters.get(name).is_some_and(|m| m.alive())
    }

    /// `D` then `c` at once: the old connection takes its time to end, and its
    /// end leaves the new one's socket, which has the same path.
    #[test]
    fn a_connection_made_as_the_last_one_ends_keeps_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        // It ignores the signal that asks it to end, as an `ssh` that hangs does.
        let ssh = ssh(
            dir.path(),
            "trap '' TERM; : > \"$c\" || exit 1; exec sleep 60",
        );
        let hosts = Hosts::default();
        assert_eq!(hosts.master(&ssh, "a", "x").map(|_| ()), Ok(()));
        hosts.cut_off("a");
        std::thread::scope(|threads| {
            let ends = threads.spawn(|| hosts.end_cut_off("a"));
            let mut patience = crate::patience::Patience::new("the disconnect to begin");
            while runs(&hosts, "a") {
                patience.tick(|| "the old connection still counts".into());
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            hosts.ask_for("a");
            let next = hosts.master(&ssh, "a", "x").unwrap();
            hosts.note_ready("a", next.link(&ssh), ready());
            ends.join().unwrap();
        });
        assert!(hosts.connected("a").is_some(), "the new one isn't found");
        let started = masters(dir.path());
        assert_eq!(started.len(), 2, "{started:?}");
        assert_eq!(started[0], started[1], "premise: they share a path");
        assert!(started[1].exists(), "the new connection's socket went");
        assert!(runs(&hosts, "a"), "the new connection was ended");
    }

    /// `c`, `D` and `c` again while the first connect logs in: that connect, which
    /// the disconnect cut short, goes on for the second `c`.
    #[test]
    fn a_connect_cut_short_is_made_again_once_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let once = dir.path().join("once");
        let body = format!(
            "mkdir {} 2>/dev/null && exec sleep 60\necho refused >&2; exit 1",
            once.display()
        );
        let ssh = ssh(dir.path(), &body);
        let hosts = Hosts::default();
        let none = |_| Err(Failure::Other("no build is wanted".into()));
        std::thread::scope(|threads| {
            let connects =
                threads.spawn(|| super::super::connect(&hosts, &ssh, "a", "x", &none).map(|_| ()));
            let mut patience = crate::patience::Patience::new("the first connect to log in");
            while !once.exists() {
                patience.tick(|| "no master".into());
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            hosts.cut_off("a");
            hosts.ask_for("a");
            hosts.end("a");
            let went = connects.join().unwrap();
            assert_eq!(went, Err(Failure::CantConnect("refused".into())));
        });
        assert_eq!(masters(dir.path()).len(), 2);
    }

    /// The same with the first connect made just before the disconnect ended it:
    /// what it says of the host is of a connection that has gone.
    #[test]
    fn a_connect_ended_as_it_was_made_is_made_again() {
        let hosts = Hosts::default();
        let mut made = 0;
        let went = super::super::bootstrap::until_uncut(&hosts, "a", || {
            made += 1;
            if made == 1 {
                hosts.cut_off("a");
                hosts.ask_for("a");
            }
            Ok(ready())
        });
        assert!(went.is_ok());
        assert_eq!(made, 2);
    }
}
