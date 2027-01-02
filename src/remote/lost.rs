//! Why a host's connection went, for a step that was under way through it.
//!
//! The `ssh` that runs a step through the master says nothing of its own when
//! the master ends: it exits 255, or tells of a pipe that broke. The master's
//! `ssh` knows why (the host stopped answering, or hung up), and writes that
//! before it lets go of the other. What the other says may be a far shell's, so it is
//! never given as why the connection went.

use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use super::Failure;
use super::own_session::{END_POLL, Leader};
use super::said::{after_login, why_ended};
use super::ssh::Master;

/// How long a master has to end once it has let go of a step's `ssh`. One that
/// runs on past it has no reason to give.
const ENDS_WITHIN: Duration = Duration::from_secs(1);

/// What to say of a step's `ssh` that ended as `status` says with no answer, having
/// said `err`: its reason ([`why_ended`]), else the signal that ended it here.
pub(super) fn words(status: ExitStatus, err: &str) -> String {
    let said = why_ended(err);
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
    /// It ended by itself, saying this since its login, or by a signal, which is said.
    Saying(String),
    /// spyc ended it.
    EndedHere,
    /// It runs on.
    Stands,
}

impl Master {
    /// `failure` of a step through this master, in the master's own words alone where
    /// it is the master that has gone, and as no lost connection where it runs on: the
    /// command alone ended, with what was said of that.
    pub(super) fn with_its_reason(&self, failure: Failure) -> Failure {
        match failure {
            Failure::Lost { step, said } if spyc_jar::client::rest::still_wanted() => {
                match self.gone(ENDS_WITHIN) {
                    Gone::Stands => Failure::Ended { step, said },
                    Gone::Saying(said) => Failure::Lost { step, said },
                    Gone::EndedHere => Failure::Lost {
                        step,
                        said: String::new(),
                    },
                }
            }
            other => other,
        }
    }

    /// Whether this master goes `within` that time, a step's `ssh` having ended with no
    /// answer.
    fn gone(&self, within: Duration) -> Gone {
        let until = Instant::now() + within;
        loop {
            let process = self.process.lock().unwrap_or_else(PoisonError::into_inner);
            let runs = process.as_ref().map(Leader::alive);
            let signal = process.as_ref().and_then(Leader::ended_by);
            drop(process);
            match runs {
                Some(false) => {
                    return Gone::Saying(signal.map_or_else(
                        || why_ended(&after_login(&self.said())),
                        |signal| format!("signal {signal} ended ssh here"),
                    ));
                }
                Some(true) if Instant::now() < until => std::thread::sleep(END_POLL),
                Some(true) => return Gone::Stands,
                None => return Gone::EndedHere,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::may_know::MayKnow;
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

    /// A warning, and what the user's configuration has `ssh` say of its workings, are
    /// left out of why a step's own `ssh` ended, as they are of a failed login's reason.
    #[test]
    fn a_warning_is_not_why_a_step_was_lost() {
        let noise = "echo 'Warning: a weak key' >&2; echo 'debug1: Exit status -1' >&2; exit 255";
        assert_eq!(step(&format!("echo why >&2; {noise}")), lost("why"));
        assert_eq!(step(noise), lost("Warning: a weak key"));
    }

    /// A master that has logged in to a host and then runs `body`.
    fn master(dir: &std::path::Path, body: &str) -> Master {
        let program = dir.join("ssh");
        let script = format!(
            "#!/bin/sh\necho 'Authenticated to box ([192.0.2.14]:22) using \"none\".' >&2\n{body}\n"
        );
        crate::fork_lock::write_program(&program, script).unwrap();
        let ssh = super::super::Ssh {
            program,
            ..super::super::Ssh::system(dir.to_path_buf())
        };
        let knows = MayKnow {
            foreground: &[],
            compression: &[],
        };
        Master::spawn(&ssh, "box", dir.join("c"), knows).expect("a master")
    }

    /// A master that lets go of a step's `ssh` and ends a while after is waited for.
    #[test]
    fn a_master_about_to_end_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let body = "sleep 0.3; echo 'Timeout, server box not responding.' >&2; exit 255";
        let master = master(dir.path(), body);
        let gone = master.gone(Duration::from_secs(60));
        let why = "Timeout, server box not responding.";
        assert!(matches!(gone, Gone::Saying(said) if said == why));
        master.end_by_pid();
    }

    /// Where the master went without a word, what the step's `ssh` said, a far shell's
    /// words maybe, is no reason for it.
    #[test]
    fn far_words_are_never_why_a_connection_went() {
        let dir = tempfile::tempdir().unwrap();
        let master = master(dir.path(), "exit 255");
        assert!(matches!(
            master.gone(Duration::from_secs(60)),
            Gone::Saying(_)
        ));
        assert_eq!(master.with_its_reason(lost("no locale")), lost(""));
        master.end_by_pid();
    }

    /// One that spyc ended for a closed tab is not said to have been ended by a signal.
    #[test]
    fn an_ssh_nobody_wants_any_more_is_named_by_no_signal() {
        let _asking = spyc_jar::client::rest::while_wanted(|| false);
        assert_eq!(step("exec sleep 600"), lost(""));
    }
}
