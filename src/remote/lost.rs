//! Why a host's connection went, for a step that was under way through it.
//!
//! The `ssh` that runs a step through the master says nothing of its own when
//! the master ends: it exits 255, or tells of a pipe that broke. The master's
//! `ssh` knows why (the host stopped answering, or hung up), and writes that
//! before it lets go of the other.

use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use super::Failure;
use super::own_session::{END_POLL, Leader};
use super::said::{after_login, why_ended};
use super::ssh::{Master, last_line};

/// How long a master has to end once it has let go of a step's `ssh`. One that
/// runs on past it has no reason to give.
const ENDS_WITHIN: Duration = Duration::from_secs(1);

/// What to say of a step's `ssh` that ended as `status` says with no answer, having
/// said `err`: its last words, else the signal that ended it here.
pub(super) fn words(status: ExitStatus, err: &str) -> String {
    let said = last_line(err);
    match status.signal() {
        // One that spyc ended, as nobody wanted its answer any more, has no story.
        Some(signal) if said.is_empty() && spyc_jar::client::rest::still_wanted() => {
            format!("signal {signal} ended ssh here")
        }
        _ => said,
    }
}

/// What became of a master.
enum Gone {
    /// It ended by itself, saying this since its login.
    Saying(String),
    /// spyc ended it.
    EndedHere,
    /// It runs on.
    Stands,
}

impl Master {
    /// `failure` of a step through this master, in the master's own words where
    /// it is the master that has gone, and as no lost connection where it runs on and
    /// the step's `ssh` had nothing to say: the host ended the command alone.
    pub(super) fn with_its_reason(&self, failure: Failure) -> Failure {
        match failure {
            Failure::Lost { step, said } if spyc_jar::client::rest::still_wanted() => {
                match self.gone() {
                    Gone::Stands if said.is_empty() => Failure::Ended { step },
                    Gone::Saying(why) if !why.is_empty() => Failure::Lost { step, said: why },
                    _ => Failure::Lost { step, said },
                }
            }
            other => other,
        }
    }

    /// Whether this master has gone, a step's `ssh` having ended with no answer.
    fn gone(&self) -> Gone {
        let until = Instant::now() + ENDS_WITHIN;
        loop {
            let process = self.process.lock().unwrap_or_else(PoisonError::into_inner);
            let runs = process.as_ref().map(Leader::alive);
            drop(process);
            match runs {
                Some(false) => return Gone::Saying(why_ended(after_login(&self.said()))),
                Some(true) if Instant::now() < until => std::thread::sleep(END_POLL),
                Some(true) => return Gone::Stands,
                None => return Gone::EndedHere,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ssh::{Link, Unrun};
    use super::*;

    /// A step whose `ssh` runs `body` in its place: why it failed.
    fn step(body: &str) -> Failure {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("ssh");
        crate::fork_lock::write_program(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
        let (args, env) = (Vec::new(), Vec::new());
        let link = Link {
            program,
            args,
            env,
            control: None,
            alias: "box".into(),
        };
        let cut = link.run_script("true", b"", "looking");
        cut.map_err(Unrun::into_failure).expect_err("it answered")
    }

    fn lost(said: &str) -> Failure {
        let said = said.into();
        Failure::Lost {
            step: "looking",
            said,
        }
    }

    /// An `ssh` that a signal ends says nothing, so spyc says which; its own words
    /// come first where it has any.
    #[test]
    fn a_signal_that_ended_ssh_is_named() {
        assert_eq!(step("kill -9 $$"), lost("signal 9 ended ssh here"));
        assert_eq!(step("echo why >&2; kill -9 $$"), lost("why"));
        assert_eq!(step("exit 255"), lost(""));
    }

    /// One that spyc ended for a closed tab is not said to have been ended by a signal.
    #[test]
    fn an_ssh_nobody_wants_any_more_is_named_by_no_signal() {
        let _asking = spyc_jar::client::rest::while_wanted(|| false);
        assert_eq!(step("exec sleep 600"), lost(""));
    }
}
