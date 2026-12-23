//! What a jar says of itself, with the process the kernel names at the
//! jar's end of the connection it was asked over (#2410): a pid in a jar's
//! description is of the process table the jar runs in, and only one the
//! jar's own pid is of too is this process's.

use std::path::Path;
use std::time::{Duration, Instant};

use spyc_jar::client::Client;
use spyc_jar::proto::{Msg, Role};

use super::place;

/// How long a take-back waits to reach a jar it asks who owns it, and then
/// for the answer, as `place::describe` does. Running out is no answer: the
/// jar is asked again.
const ASK_WAIT: Duration = Duration::from_secs(2);

/// A jar's description.
pub(super) struct Described {
    pub(super) fields: Vec<(String, String)>,
    /// The process at the jar's end of the connection, as the kernel gives
    /// it in this process table; `None` when it gives none.
    listening: Option<u32>,
}

impl Described {
    /// What the jar at `socket` says, once the ownership check trusts it.
    pub(super) fn by(socket: &Path) -> anyhow::Result<Self> {
        place::trusted(socket)?;
        let (mut client, _) = place::connect(socket, Role::Lookup, ASK_WAIT, &[])?;
        Self::over(&mut client, ASK_WAIT)
    }

    /// [`Self::by`], in `wait` at most.
    pub(super) fn within(socket: &Path, wait: Duration) -> anyhow::Result<Self> {
        let until = Instant::now() + wait;
        let (mut client, _) = place::connect_within(socket, Role::Lookup, wait)?;
        Self::over(&mut client, until.saturating_duration_since(Instant::now()))
    }

    /// [`Self::within`], given up at `wait` whatever the jar does.
    pub(super) fn at_most(socket: &Path, wait: Duration) -> anyhow::Result<Self> {
        let until = Instant::now() + wait;
        let (mut client, _) = place::connect_at_most(socket, Role::Lookup, wait, &[])?;
        Self::over(&mut client, until.saturating_duration_since(Instant::now()))
    }

    /// What the jar at the other end of `client` says, each of its frames
    /// waited for as long as `wait`.
    pub(super) fn over(client: &mut Client, wait: Duration) -> anyhow::Result<Self> {
        let listening = client.peer_pid().ok().filter(|pid| *pid != 0);
        client.send(&Msg::Describe)?;
        loop {
            match client.recv(wait)? {
                Some(Msg::Description { fields }) => return Ok(Self { fields, listening }),
                Some(_) => {}
                None => anyhow::bail!("the jar didn't describe itself"),
            }
        }
    }

    /// The value of `key`, when the jar gives it.
    pub(super) fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The pid `key` gives.
    pub(super) fn pid(&self, key: &str) -> Option<u32> {
        self.field(key)?.parse().ok()
    }

    /// Whether the jar runs on this process table, so the pids it gives are
    /// this table's: the process at its end of the connection is the one it
    /// says it is. Through an ssh forward that process is the forwarding one,
    /// and in another pid namespace the kernel gives another pid, or none. A
    /// host's name says nothing of it: two machines can have one name.
    pub(super) fn is_here(&self) -> bool {
        self.listening.is_some() && self.listening == self.pid("pid")
    }
}
