//! Who has a session attached, as its jar says, and what `spyc attach` does
//! about it. With no `-d` it leaves the session there and says so, as
//! `screen -r` does; with `-d` it takes the session over. Only what is seen
//! frees a session: a client that detached, or whose process has ended. One its
//! jar dropped for silence is a stopped one or a sleeping computer's as likely,
//! and attaches again by itself.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::state::{OWNER_LEFT, OwnerLeft};

use super::super::place::{self, SocketState, socket_state};
use super::{
    Identity, Running, TAKEOVER_POLL, TAKEOVER_WAIT, TERM_GRACE, ended, identity, no_process,
    way_on,
};

/// How long after it saw a client `spyc attach` with no `-d` looks once more:
/// one just detached with `^d` is named until it has been sent the last of what
/// the session drew.
const LOOK_AGAIN: Duration = Duration::from_millis(300);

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

/// Who has a session, as one look at its jar sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seen {
    /// No one: it needs no `-d`.
    Free,
    /// A terminal, whose client runs.
    Attached,
    /// Someone the jar gives no pid of, or it didn't answer.
    CantTell,
}

/// Who has the session at `socket`, looked at once.
pub(super) fn seen(socket: &Path) -> Seen {
    match owner_of(socket) {
        Ok(Owner::None) => Seen::Free,
        Ok(Owner::Client(pid)) if no_process(pid) => Seen::Free,
        Ok(Owner::Client(_)) => Seen::Attached,
        Ok(Owner::Unnamed) | Err(_) => Seen::CantTell,
    }
}

/// Leave `session` to a terminal attached to it, an error, or with `detach` take
/// it over. When the session ended meanwhile, the error says what its tabs
/// still run and that `spyc -r` brings them back (`way_on::left_hint`): its
/// spyc's `exec` of a new image may have failed.
pub(super) fn take_or_leave(session: &Running, detach: bool) -> anyhow::Result<()> {
    let settled = if detach {
        take_over(session)
    } else {
        unless_attached(session)
    };
    settled.map_err(|e| {
        let over = matches!(
            socket_state(&session.socket),
            SocketState::Stale | SocketState::Missing
        ) || ended(&session.socket);
        match way_on::left_hint(&session.name).filter(|_| over) {
            Some(hint) => anyhow::anyhow!("{e:#}; {hint}"),
            None => e,
        }
    })
}

/// Nothing, once no terminal has `session`; an error that says what takes it
/// while one does. One whose process has ended is waited for, until the jar has
/// let it go; any other is looked at once more ([`LOOK_AGAIN`]).
fn unless_attached(session: &Running) -> anyhow::Result<()> {
    let until = Instant::now() + TAKEOVER_WAIT;
    let mut looked = false;
    loop {
        unless_over(session)?;
        let mut wait = TAKEOVER_POLL;
        let mut ending = "";
        match unless_met(owner_of(&session.socket))? {
            Some(Owner::None) => return Ok(()),
            Some(Owner::Client(pid)) if no_process(pid) => {
                ending = "its terminal has gone and its jar names it still";
            }
            Some(Owner::Client(_) | Owner::Unnamed) if !looked => {
                looked = true;
                wait = LOOK_AGAIN;
            }
            Some(Owner::Client(_) | Owner::Unnamed) => {
                anyhow::bail!(way_on::is_attached(&session.name));
            }
            None => ending = "can't tell which terminal is attached to it",
        }
        anyhow::ensure!(
            Instant::now() < until,
            "{0}: {ending}; `spyc attach {0}` again in a moment",
            session.name
        );
        std::thread::sleep(wait);
    }
}

/// An error saying so once `session`'s jar has gone, or holds only its spyc's
/// exit.
fn unless_over(session: &Running) -> anyhow::Result<()> {
    let gone = matches!(
        socket_state(&session.socket),
        SocketState::Stale | SocketState::Missing
    );
    anyhow::ensure!(
        !gone && !ended(&session.socket),
        "{} ended while `spyc attach` asked; nothing to attach to",
        session.name
    );
    Ok(())
}

/// The client attached to `session` now, read from its jar after any
/// question, and when it started: `None` with none attached. A pid is the
/// jar's client only while the jar names it, so the jar is asked on each
/// side of reading the start time. A session whose jar has gone, or holds
/// only its spyc's exit, ended while `spyc attach` asked.
fn attached_now(session: &Running) -> anyhow::Result<Option<(i32, Identity)>> {
    let until = Instant::now() + TAKEOVER_WAIT;
    loop {
        unless_over(session)?;
        if let Some(first) = unless_met(client_of(&session.socket))? {
            let Some(pid) = first else {
                return Ok(None);
            };
            if let Some(started) = u32::try_from(pid).ok().and_then(identity)
                && unless_met(client_of(&session.socket))?.flatten() == Some(pid)
            {
                return Ok(Some((pid, started)));
            }
        }
        anyhow::ensure!(
            Instant::now() < until,
            "can't tell which terminal is attached to {}; run `spyc attach` again",
            session.name
        );
        std::thread::sleep(TAKEOVER_POLL);
    }
}

/// `answer`, a lookup of a session's jar, unless the client rule closed it on
/// a critical kind spyc doesn't know (SPYC-TRAP `jar-client-rule`): that ends
/// the takeover, naming the kind, and the jar isn't asked again.
fn unless_met<T>(answer: anyhow::Result<T>) -> anyhow::Result<Option<T>> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(e) if spyc_jar::client::met_in(&e).is_some() => Err(e),
        Err(_) => Ok(None),
    }
}

/// End the client attached to `session` now, if one is, and wait until its
/// jar has let it go. A client still attached [`TERM_GRACE`] after its
/// SIGTERM gets SIGKILL: the session is taken back from a client that doesn't
/// let go, never waited on (#2189).
pub(super) fn take_over(session: &Running) -> anyhow::Result<()> {
    use rustix::process::Signal;
    let Some((pid, started)) = attached_now(session)? else {
        return Ok(());
    };
    crate::stderr_capture::say(format_args!(
        "spyc: {} is attached elsewhere (pid {pid}); taking it over",
        session.name
    ));
    signal_client(session, pid, started, Signal::TERM)?;
    let until = Instant::now() + TAKEOVER_WAIT;
    let mut kill_at = Some(Instant::now() + TERM_GRACE);
    loop {
        unless_over(session)?;
        match client_of(&session.socket) {
            Ok(Some(still)) if still == pid => {
                if kill_at.is_some_and(|at| Instant::now() >= at) {
                    kill_at = None;
                    crate::stderr_capture::say(format_args!(
                        "spyc: the client attached to {} (pid {pid}) didn't end on SIGTERM; ending it",
                        session.name
                    ));
                    signal_client(session, pid, started, Signal::KILL)?;
                }
            }
            Ok(Some(other)) => anyhow::bail!(
                "another terminal attached to {0} meanwhile (pid {other}); `spyc attach -d {0}` takes \
                 it from there",
                session.name
            ),
            Ok(None) => return Ok(()),
            Err(e) if spyc_jar::client::met_in(&e).is_some() => return Err(e),
            Err(_) => {}
        }
        anyhow::ensure!(
            Instant::now() < until,
            "the client attached to {} (pid {pid}) didn't let go",
            session.name
        );
        std::thread::sleep(TAKEOVER_POLL);
    }
}

/// Send `signal` to the client `pid` the jar of `session` named, started at
/// `started`.
fn signal_client(
    session: &Running,
    pid: i32,
    started: Identity,
    signal: rustix::process::Signal,
) -> anyhow::Result<()> {
    let target = rustix::process::Pid::from_raw(pid)
        .with_context(|| format!("{} names no client pid", session.name))?;
    // SPYC-TRAP(takeover-signals-the-client-now): the process the jar named,
    // by its start time, just before the signal; one gone since needs none.
    let signalled = if u32::try_from(pid).ok().and_then(identity) == Some(started) {
        rustix::process::kill_process(target, signal)
    } else {
        Ok(())
    };
    match signalled {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(e) => Err(e)
            .with_context(|| format!("end the client attached to {} (pid {pid})", session.name)),
    }
}
