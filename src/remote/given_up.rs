//! An `ssh` waited for only while what asked for it is wanted (#2350, #2764).
//!
//! A tab's start says on its thread whether its tab is still there
//! (`spyc_jar::client::rest::while_wanted`). Once it isn't, the start ends the
//! `ssh` it waits for, its own child, and lands: a host that answers nothing
//! holds up neither a quit, a handover nor a closed project. That ends nothing
//! on the host, and says nothing of what a script sent there did: a start given
//! up is one with no answer (SPYC-TRAP `remote-start-once`).
//!
//! A connect the user gives up is the same, as is one to a host that is being
//! disconnected. And where nobody gives it up, a connect ends by itself what hangs:
//! each thing it asks has a limit ([`Waits`]), past which spyc says that no answer
//! came, and no more than that.
//!
//! A login is every connect's of its host. So whoever may use it holds a
//! [`Wanting`], one who only waits for its turn and a closed tab's end among them,
//! and the login is ended as the last of them lets go. One who leaves it
//! before then leaves it to the others.
//!
//! So it is with the copy of spyc's programs, which takes long on a slow link
//! (#2874). One connect at a time readies a host, for all who wait
//! ([`super::ssh::Master::turn_to_ready`]). It goes on past its own tab's end for
//! as long as another tab waits for the host ([`Hosts::while_awaited`]): so
//! `^a R`, whose next start waits before the last one lets go, sends nothing
//! again.

use std::fs::File;
use std::io::{self, Seek as _};
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use spyc_jar::client::rest::{Asking, may_be_unwanted, still_wanted, while_wanted_too};

use super::Failure;
use super::ssh::Hosts;

/// How long a connect waits for an `ssh` that says nothing, for each thing it
/// asks. Past that spyc stops waiting, and has learnt nothing of the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waits {
    /// For this machine's own `ssh` to say which options it knows.
    pub options: Duration,
    /// For the host to answer a script.
    pub answer: Duration,
    /// For the same as this build goes there, from the last of it that `ssh`
    /// took: 2 MB of it may be on its way then, on a slow link. The `spyc` that
    /// follows its jar is counted from the last of it that the host had.
    pub push: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            options: Duration::from_secs(30),
            answer: Duration::from_secs(60),
            push: Duration::from_secs(180),
        }
    }
}

/// How often an `ssh` is looked at that may be given up.
const POLL: Duration = Duration::from_millis(10);

/// Why an `ssh` is waited for no longer, asked at every look at it.
pub(super) type Over<'a> = &'a mut dyn FnMut() -> Option<Failure>;

/// How the `ssh` `child` ended: ended here once this thread wants it no more. One
/// that is `over` is ended too, and that is why it gave no answer.
pub(super) fn waited(
    child: &mut Child,
    mut why_over: Option<Over<'_>>,
) -> io::Result<Result<ExitStatus, Failure>> {
    if why_over.is_none() && !may_be_unwanted() {
        return child.wait().map(Ok);
    }
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Ok(status));
        }
        if !still_wanted() {
            end_group(child)?;
            return child.wait().map(Ok);
        }
        if let Some(why) = why_over.as_mut().and_then(|why_over| why_over()) {
            end_group(child)?;
            child.wait()?;
            return Ok(Err(why));
        }
        std::thread::sleep(POLL);
    }
}

/// Kill `child`, not yet reaped, with what it started: it leads a process group of its
/// own (`own_session::apart`), and a wrapper of the user's may run `ssh` as its child.
pub(super) fn end_group(child: &mut Child) -> io::Result<()> {
    let group = rustix::process::Pid::from_child(child);
    rustix::process::kill_process_group(group, rustix::process::Signal::KILL)
        .or_else(|_| child.kill())
}

/// How long the host has said nothing to a step of a connect.
pub(super) struct Silence {
    step: &'static str,
    within: Duration,
    since: Instant,
    /// What the step sends, and how much of it `ssh` had taken at the last look: it
    /// reads that by an offset that this shares.
    sends: Option<(File, u64)>,
}

impl Silence {
    /// From now on, for a `step` that sends `input`, if anything.
    pub(super) fn begins(step: &'static str, waits: Waits, input: Option<&File>) -> Self {
        let sends = input.and_then(|input| Some((input.try_clone().ok()?, 0)));
        Self {
            step,
            within: if input.is_some() {
                waits.push
            } else {
                waits.answer
            },
            since: Instant::now(),
            sends,
        }
    }

    /// The same for the copy of `spyc` behind its jar ([`super::behind`]), which hears
    /// of each part of it that came: within as long as a push that stands still.
    pub(super) fn of_a_copy(step: &'static str, waits: Waits) -> Self {
        Self {
            within: waits.push,
            ..Self::begins(step, waits, None)
        }
    }

    /// The host has answered, or taken more: its time starts again.
    pub(super) fn goes_on(&mut self) {
        self.since = Instant::now();
    }

    /// That the host didn't answer, once its time is over.
    pub(super) fn no_answer(&mut self) -> Option<Failure> {
        if let Some((file, before)) = &mut self.sends
            && let Ok(at) = file.stream_position()
            && at != *before
        {
            *before = at;
            self.since = Instant::now();
        }
        (self.since.elapsed() >= self.within).then_some(Failure::NoAnswer {
            step: self.step,
            within: self.within.as_secs(),
        })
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

/// Who may use a host's login.
#[derive(Debug, Clone, Copy)]
pub(super) struct Wants {
    id: u64,
    /// A tab's start, or a closed tab's end: it needs spyc's programs there too.
    tab: bool,
}

/// One who may use the login of a host, until this drops. It is known by an id:
/// what the login is kept by changes when the host's name moves
/// ([`super::moved`]).
pub struct Wanting<'a> {
    hosts: &'a Hosts,
    id: u64,
}

impl std::fmt::Debug for Wanting<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Wanting").field(&self.id).finish()
    }
}

impl Hosts {
    /// Have a login of host `name`, and a copy of spyc's programs to it, go on for
    /// a tab, for as long as this is held.
    pub fn wanting(&self, name: &str) -> Wanting<'_> {
        self.wants(name, true)
    }

    /// Have a login of host `name` go on for as long as this is held.
    pub(super) fn wanting_login(&self, name: &str) -> Wanting<'_> {
        self.wants(name, false)
    }

    /// Have what this thread does at host `name` go on, though its own tab no
    /// longer wants it, while another tab waits for the host: this one's
    /// [`Wanting`] is held until its thread ends.
    pub(super) fn while_awaited(&self, name: &str) -> Asking {
        let (wanted, name) = (Arc::clone(&self.wanted), name.to_string());
        while_wanted_too(move || {
            let tabs = |by: &Vec<Wants>| by.iter().filter(|w| w.tab).count();
            let wanted = wanted.lock().unwrap_or_else(PoisonError::into_inner);
            wanted.get(&name).map_or(0, tabs) > 1
        })
    }

    fn wants(&self, name: &str, tab: bool) -> Wanting<'_> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted
            .entry(name.to_string())
            .or_default()
            .push(Wants { id, tab });
        drop(wanted);
        Wanting { hosts: self, id }
    }
}

impl Drop for Wanting<'_> {
    fn drop(&mut self) {
        // Held from the last look at who wants it until the login has ended: a
        // next one starts under this lock, at the same socket.
        let mut masters = (self.hosts.masters.lock()).unwrap_or_else(PoisonError::into_inner);
        let mut wanted = (self.hosts.wanted.lock()).unwrap_or_else(PoisonError::into_inner);
        let kept_by = (wanted.iter()).find(|(_, by)| by.iter().any(|w| w.id == self.id));
        let Some(name) = kept_by.map(|(name, _)| name.clone()) else {
            return;
        };
        if let Some(by) = wanted.get_mut(&name).filter(|by| by.len() > 1) {
            by.retain(|w| w.id != self.id);
            return;
        }
        wanted.remove(&name);
        drop(wanted);
        if masters.get(&name).is_some_and(|m| m.logs_in())
            && let Some(master) = masters.remove(&name)
        {
            master.end_by_pid();
        }
    }
}

#[cfg(test)]
#[path = "hangs_tests.rs"]
mod hangs;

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
        let how = waited(&mut run("exit 3"), None)
            .expect("its end")
            .expect("no limit");
        assert_eq!(how.code(), Some(3));
        let _asking = spyc_jar::client::rest::while_wanted(|| false);
        let how = waited(&mut run("exec sleep 600"), None)
            .expect("its end")
            .expect("no limit");
        assert_eq!(how.code(), None, "it wasn't ended: {how:?}");
    }

    /// A push that goes on is no silence, however long it takes: its time is counted
    /// from the last that `ssh`, which reads by the same offset, took of it.
    #[test]
    fn a_push_that_goes_on_is_not_given_up() {
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, b"build").unwrap();
        file.rewind().unwrap();
        let waits = Waits {
            push: Duration::from_millis(200),
            ..Waits::default()
        };
        let mut silence = Silence::begins("sending", waits, Some(&file));
        let mut sends = file.try_clone().unwrap();
        for _ in 0..2 {
            std::thread::sleep(waits.push);
            std::io::Read::read_exact(&mut sends, &mut [0; 1]).unwrap();
            assert_eq!(silence.no_answer(), None);
        }
        std::thread::sleep(waits.push);
        let (step, within) = ("sending", 0);
        assert_eq!(
            silence.no_answer(),
            Some(Failure::NoAnswer { step, within })
        );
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
