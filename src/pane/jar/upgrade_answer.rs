//! What a jar answers to an upgrade, as `Signals::upgrade` returns it.

/// A jar's answer to an upgrade spyc asked for (S3), or how the wait for one
/// ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeAnswer {
    /// It runs the new binary now, which names this build.
    Upgraded(String),
    /// It couldn't start or finish now and runs on: worth asking again.
    Busy(String),
    /// The new binary was rejected, or the upgrade failed: the jar runs on, or
    /// holds its program and serves nothing else.
    Refused(String),
    /// The connection was lost before an answer.
    Lost,
    /// The tab ended before an answer: its program did, as its jar said, or
    /// spyc closed it. Or it had before it was asked. It says nothing of the
    /// new binary.
    Ended,
    /// No answer within [`super::UPGRADE_WAIT`].
    NoAnswer,
}

impl UpgradeAnswer {
    /// What a `refused` answers, when its reason is an upgrade's.
    pub fn refused(reason: u16, why: String) -> Option<Self> {
        use spyc_jar::proto::reason::{UPGRADE_BUSY, UPGRADE_FAILED, UPGRADE_REJECTED};
        match reason {
            UPGRADE_BUSY => Some(Self::Busy(why)),
            UPGRADE_REJECTED | UPGRADE_FAILED => Some(Self::Refused(why)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeJar, Heard, host_in_fake_jar};
    use super::UpgradeAnswer;
    use crate::pane::pty_host::PtyHost;
    use spyc_jar::proto::{Msg, reason};
    use std::path::Path;
    use std::time::Duration;

    /// Ask `host`'s jar for an upgrade and have `jar` do `then` once it has
    /// the request: what the wait for the answer came to, and what `then` gave.
    fn asked<T>(
        jar: FakeJar,
        host: &PtyHost,
        then: impl FnOnce(FakeJar) -> T,
    ) -> (UpgradeAnswer, T) {
        let signals = host.jar_signals().expect("a jarred host's signals");
        let asking = std::thread::spawn(move || {
            signals.upgrade(Path::new("/nowhere/spyc-jar"), super::super::UPGRADE_WAIT)
        });
        loop {
            match jar.heard_for("the upgrade's request") {
                Heard::Frame(Msg::Upgrade { .. }) => break,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("the connection closed"),
            }
        }
        let done = then(jar);
        (asking.join().expect("the asker"), done)
    }

    #[test]
    fn a_jar_that_goes_without_a_word_is_lost_and_one_whose_program_ended_is_not() {
        let (jar, host) = host_in_fake_jar(std::process::id());
        assert_eq!(asked(jar, &host, FakeJar::vanish).0, UpgradeAnswer::Lost);
        let (jar, host) = host_in_fake_jar(std::process::id());
        let exited = |mut jar: FakeJar| {
            jar.send(&Msg::Exited {
                code: 0,
                signaled: false,
            });
            jar
        };
        let (answer, _connected) = asked(jar, &host, exited);
        assert_eq!(answer, UpgradeAnswer::Ended);
        let signals = host.jar_signals().expect("a jarred host's signals");
        assert_eq!(
            signals.upgrade(Path::new("/nowhere/spyc-jar"), Duration::ZERO),
            UpgradeAnswer::Ended,
            "a tab that had ended is asked nothing, its connection open still"
        );
    }

    /// An answer that comes after the wait for it is kept for whoever waits on.
    #[test]
    fn an_answer_after_the_wait_is_heard_by_the_late_one() {
        let (mut jar, host) = host_in_fake_jar(std::process::id());
        let signals = host.jar_signals().expect("a jarred host's signals");
        let short = signals.upgrade(Path::new("/nowhere/spyc-jar"), Duration::ZERO);
        assert_eq!(short, UpgradeAnswer::NoAnswer);
        jar.send(&Msg::Refused {
            reason: reason::UPGRADE_REJECTED,
            why: "not this one".into(),
        });
        assert_eq!(
            signals.late_upgrade_answer(),
            UpgradeAnswer::Refused("not this one".into())
        );
    }
}
