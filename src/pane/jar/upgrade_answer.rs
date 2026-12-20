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

/// What an upgrade names to the jar (R33): an entry of this spyc's store, or,
/// for a remote tab's jar, the entry spyc put in its host's store, as a path
/// there (#2182).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeTarget {
    Here(std::path::PathBuf),
    There(String),
}

impl UpgradeTarget {
    /// The path the jar is told, or the refusal of one that can't be named.
    /// A local entry is named through the held state root
    /// (`state::private::jar_path`); a far one as its host has it, which no
    /// file system here can name.
    pub(super) fn named(&self) -> Result<String, UpgradeAnswer> {
        match self {
            Self::Here(binary) => crate::state::private::jar_path(binary)
                .map(|named| named.display().to_string())
                .map_err(|e| UpgradeAnswer::Refused(format!("{}: {e:#}", binary.display()))),
            Self::There(far) => Ok(far.clone()),
        }
    }

    /// The build the entry holds, as its directory names it and the jar's
    /// `upgraded` frame does.
    pub fn build(&self) -> String {
        let path = match self {
            Self::Here(binary) => binary.clone(),
            Self::There(far) => std::path::PathBuf::from(far),
        };
        path.parent()
            .and_then(std::path::Path::file_name)
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::UpgradeTarget;

    /// #2182: a remote jar's upgrade names its host's store entry as a path
    /// there, never one of this machine's: the spike's upgrade named the
    /// local store to a far jar, which refused it and stopped every jar's
    /// upgrades.
    #[test]
    fn a_far_entry_is_named_as_its_hosts_path() {
        let far = "/home/me/.local/state/spyc/jar-bin/3.0.0-0123456789ab/spyc-jar";
        let target = UpgradeTarget::There(far.into());
        assert_eq!(target.named(), Ok(far.to_string()));
        assert_eq!(target.build(), "3.0.0-0123456789ab");
    }
}
