//! Why a session jar that answered won't take the spyc that is its program:
//! that spyc ends, saying why, since a plain one would start the session's
//! tabs a second time. Its jar ends with it, and the tabs run on in theirs.

use spyc_jar::client::{Refusal, met_in};
use spyc_jar::proto::reason::ROLE_NOT_PERMITTED;

use super::Parent;

/// Why spyc's own jar won't take it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WontTake {
    /// What the jar answered: it has too many connections, it only holds its
    /// program after a failed upgrade, or it is newer than spyc knows.
    Answered(String),
    /// The jar at its name has another program: another session took the
    /// name, its own jar's files gone.
    AnotherAnswers,
}

impl std::fmt::Display for WontTake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Answered(why) => f.write_str(why),
            Self::AnotherAnswers => f.write_str("another session's jar answers at its name"),
        }
    }
}

impl std::error::Error for WontTake {}

/// Why the jar that ended spyc's link with `e` won't take it. `None` when no
/// jar answered, or when it isn't spyc's: a spyc started by hand under a
/// session's spyc inherits the name of that session's jar, runs under a
/// shell, and is a plain one. With `parent` unread, the jar's word that spyc
/// isn't its program decides that.
pub(super) fn wont_take(e: &anyhow::Error, parent: Parent) -> Option<WontTake> {
    let refusal = e.downcast_ref::<Refusal>();
    if refusal.is_none() && met_in(e).is_none() {
        return None;
    }
    let not_its_program = refusal.is_some_and(|r| r.reason == ROLE_NOT_PERMITTED);
    match parent {
        Parent::Other => None,
        Parent::Unread if not_its_program => None,
        Parent::Jar if not_its_program => Some(WontTake::AnotherAnswers),
        Parent::Jar | Parent::Unread => Some(WontTake::Answered(
            refusal.map_or_else(|| format!("{e:#}"), |r| r.why.clone()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spyc_jar::proto::reason;

    fn refusal(reason: u16) -> anyhow::Error {
        Refusal {
            reason,
            why: "the jar's word".into(),
        }
        .into()
    }

    /// Only a spyc under a jar, or under a parent it can't read, is one its
    /// jar won't take; one under a shell is a plain spyc whatever is answered.
    #[test]
    fn a_refusal_is_its_own_jars_by_spycs_parent() {
        let answered = Some(WontTake::Answered("the jar's word".into()));
        for other in [reason::UNSPECIFIED, reason::INVALID, reason::UPGRADE_FAILED] {
            assert_eq!(wont_take(&refusal(other), Parent::Jar), answered);
            assert_eq!(wont_take(&refusal(other), Parent::Unread), answered);
            assert_eq!(wont_take(&refusal(other), Parent::Other), None);
        }
        let not_its = refusal(ROLE_NOT_PERMITTED);
        assert_eq!(
            wont_take(&not_its, Parent::Jar),
            Some(WontTake::AnotherAnswers)
        );
        assert_eq!(wont_take(&not_its, Parent::Unread), None);
        assert_eq!(wont_take(&not_its, Parent::Other), None);
    }

    /// A jar out of reach has answered nothing.
    #[test]
    fn a_jar_out_of_reach_refused_nothing() {
        let e = anyhow::anyhow!("connect: no such file");
        for parent in [Parent::Jar, Parent::Unread, Parent::Other] {
            assert_eq!(wont_take(&e, parent), None);
        }
    }
}
