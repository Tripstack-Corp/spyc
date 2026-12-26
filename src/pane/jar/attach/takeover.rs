//! Who has a session attached, as its jar says. Only what is seen frees a
//! session: a client that detached, or whose process has ended. One its jar
//! dropped for silence is a stopped one or a sleeping computer's as likely, and
//! attaches again by itself.

use std::path::Path;

use spyc_jar::state::{OWNER_LEFT, OwnerLeft};

use super::super::place;

/// Who has a session, as its jar describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    /// No one.
    None,
    /// The client of this pid.
    Client(i32),
    /// One the jar gives no pid of: attached, or dropped for its silence.
    Unnamed,
}

/// Who has the session whose jar is at `socket`.
pub(super) fn owner_of(socket: &Path) -> anyhow::Result<Owner> {
    let fields = place::describe(socket)?;
    let field = |key: &str| (fields.iter().find(|(k, _)| k == key)).map(|(_, v)| v.as_str());
    if field("owner") == Some("connected") {
        let pid = field("owner_pid").and_then(|pid| pid.parse().ok());
        return Ok(pid.map_or(Owner::Unnamed, Owner::Client));
    }
    let left = field(OWNER_LEFT).and_then(OwnerLeft::from_word);
    Ok(match left {
        Some(OwnerLeft::Silent) => Owner::Unnamed,
        Some(OwnerLeft::Detached | OwnerLeft::Closed) | None => Owner::None,
    })
}

/// The pid of the client attached to the jar at `socket`, as it describes it.
pub(super) fn client_of(socket: &Path) -> anyhow::Result<Option<i32>> {
    Ok(match owner_of(socket)? {
        Owner::Client(pid) => Some(pid),
        Owner::None | Owner::Unnamed => None,
    })
}
