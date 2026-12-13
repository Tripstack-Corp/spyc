//! What a jar answers to an upgrade, as `Signals::upgrade` returns it.

/// A jar's answer to an upgrade spyc asked for (S3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeAnswer {
    /// It runs the new binary now, which names this build.
    Upgraded(String),
    /// It couldn't start or finish now and runs on: worth asking again.
    Busy(String),
    /// The new binary was rejected, or the upgrade failed: the jar runs on, or
    /// holds its program and serves nothing else.
    Refused(String),
    /// The connection ended before an answer.
    Lost,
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
