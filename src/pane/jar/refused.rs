//! Why a session jar's start refuses its name: another session's jar is
//! bound there ([`NameTaken`]), or who holds it can't be read
//! ([`CantTell`]). [`super::session`] returns them, and its callers tell
//! them apart by type.

use std::path::Path;

/// A session jar's start refused because another session's jar is bound at
/// its name, or may be: a session goes by a name once its socket is bound
/// there, and another one is bound (#1742).
#[derive(Debug)]
pub struct NameTaken(pub String);

impl std::fmt::Display for NameTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} already runs in a jar of its own", self.0)
    }
}

impl std::error::Error for NameTaken {}

/// A session jar's start that couldn't read who holds its name: refused,
/// since the name may be another live session's, and not taken, since it
/// may be no one's (#1742).
#[derive(Debug)]
pub struct CantTell {
    pub name: String,
    pub why: String,
}

impl CantTell {
    /// The refusal, as the start's error.
    pub(super) fn error(name: &str, why: &str) -> anyhow::Error {
        Self {
            name: name.to_string(),
            why: why.to_string(),
        }
        .into()
    }
}

impl std::fmt::Display for CantTell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "can't tell who holds {}: {}", self.name, self.why)
    }
}

impl std::error::Error for CantTell {}

/// The name's lock at `socket` is there, but who holds it can't be read: its
/// file isn't a regular file, or can't be opened.
pub(super) fn unreadable_lock(name: &str, socket: &Path) -> anyhow::Error {
    CantTell::error(
        name,
        &format!(
            "its jar's lock can't be read ({})",
            spyc_jar::lock::path(socket).display()
        ),
    )
}
