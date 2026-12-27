//! Which terminal has a session, as `:attach` in another spyc looks before it
//! takes the session. The rule is `spyc attach`'s ([`takeover`](super::takeover)),
//! with one answer more: that it couldn't be told.

use std::path::Path;
use std::time::Duration;

use super::takeover::{Owner, owner_of};
use super::{Identity, identity, no_process};

/// How long after it saw a client [`settled`] looks once more: one just detached
/// with `^d` is named until it has been sent the last of what the session drew.
const LOOK_AGAIN: Duration = Duration::from_millis(300);

/// A process, told by its start from another given its pid later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pid: u32,
    /// `None` when it couldn't be read.
    started: Option<Identity>,
}

impl Process {
    pub fn of(pid: u32) -> Self {
        Self {
            pid,
            started: identity(pid),
        }
    }
}

/// The terminal that has a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    /// None: it was detached, or its client's process has ended.
    Gone,
    /// That of this client, which runs.
    Client(Process),
    /// One whose client the jar gives no pid of, as one it dropped for silence.
    Unnamed,
    /// The jar didn't say.
    Untold,
}

/// The terminal that has the session whose jar is at `socket`, now.
pub fn terminal(socket: &Path) -> Terminal {
    match owner_of(socket) {
        Ok(Owner::None) => Terminal::Gone,
        Ok(Owner::Client(pid)) if no_process(pid) => Terminal::Gone,
        Ok(Owner::Client(pid)) => {
            u32::try_from(pid).map_or(Terminal::Unnamed, |pid| Terminal::Client(Process::of(pid)))
        }
        Ok(Owner::Unnamed) => Terminal::Unnamed,
        Err(e) => {
            crate::spyc_debug!("attach: {} didn't say who has it: {e:#}", socket.display());
            Terminal::Untold
        }
    }
}

/// Whether no session answers at `socket`: no jar listens there, or it holds only
/// its spyc's exit. A socket file a cleaner took reads so too, its session
/// running on (SPYC-TRAP `jar-gone-on-evidence`).
pub fn unanswered(socket: &Path) -> bool {
    use super::super::place::{SocketState, socket_state};
    matches!(
        socket_state(socket),
        SocketState::Stale | SocketState::Missing
    ) || super::ended(socket)
}

/// [`terminal`], looked at once more unless none has it.
pub fn settled(socket: &Path) -> Terminal {
    let first = terminal(socket);
    if first == Terminal::Gone {
        return first;
    }
    std::thread::sleep(LOOK_AGAIN);
    terminal(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A jar that can't be asked says nothing of who has it, which is no word
    /// that no one does.
    #[test]
    fn a_jar_that_cant_be_asked_doesnt_free_its_session() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(terminal(&dir.path().join("GONE.sock")), Terminal::Untold);
        assert_eq!(settled(&dir.path().join("GONE.sock")), Terminal::Untold);
    }

    /// A pid another process has since is another process.
    #[test]
    fn a_process_is_told_by_its_start_too() {
        let me = Process::of(std::process::id());
        assert_eq!(me, Process::of(std::process::id()));
        let (secs, exact) = me.started.expect("premise: this process's start reads");
        let later = Process {
            started: Some((secs + 1, exact)),
            ..me
        };
        assert_ne!(me, later);
    }
}
