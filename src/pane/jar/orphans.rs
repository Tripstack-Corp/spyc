//! Jars no spyc owns (S2c): live jars whose owner went without a successor,
//! whose token this spyc keeps, each as it describes itself (R31) and by
//! what it holds (R18). A jar a running spyc is still starting has no owner
//! yet either, and is left to that spyc (#1781, `start_mark`). One a
//! running spyc's saved session lists is that spyc's, stopped past its lease
//! (#1793): it is found held by that spyc ([`Orphan::held_by`]), to be shown
//! and never restored or discarded. A spyc's start offers to restore or
//! discard the rest (`app::orphan_jars`); a discard ends one and its program.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::proto::{JarSignal, Msg, Role};

use super::Place;
use super::place::{SocketState, socket_state};

/// A jar no spyc owns, as it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub socket: PathBuf,
    /// `pane`, `task` or `capture`; empty for a jar never told.
    pub is: String,
    pub label: String,
    /// What its tab or task ran; empty for a jar never told.
    pub command: String,
    /// The program it runs, as the jar started it: for a tab, spyc's launch
    /// wrapper, never a name to show.
    pub program: String,
    pub agent: String,
    pub project: String,
    pub project_home: String,
    pub pane_id: String,
    /// Where its program started.
    pub cwd: String,
    /// That directory has since gone.
    pub cwd_gone: bool,
    /// Its program has ended, as the jar says: it keeps the exit for an
    /// owner to collect (#2050).
    pub ended: bool,
    /// The running spyc whose saved session lists it, which isn't answering
    /// it: the jar is that spyc's.
    pub held_by: Option<u32>,
}

/// The jars in `place` (this user's when `None`) that no spyc owns. Waits
/// on the store's check, for a place, and on each jar's answer: never on the
/// loop.
pub fn find(place: Option<Place>) -> Vec<Orphan> {
    let Some(place) = place.or_else(|| Place::for_this_user().ok()) else {
        return Vec::new();
    };
    // A test holds the look here, before it reads any jar.
    crate::pause::at("orphans-before-reads");
    let sockets = match super::place::sockets_in(place.sockets()) {
        Ok(sockets) => sockets,
        Err(e) => {
            crate::spyc_debug!("orphans: none looked for: {e:#}");
            return Vec::new();
        }
    };
    let found: Vec<Orphan> = sockets
        .into_iter()
        .filter_map(|socket| orphan(&place, socket))
        .collect();
    // A test holds the look here, between its two reads.
    crate::pause::at("orphans-between-reads");
    if found.is_empty() {
        crate::spyc_debug!("orphans: none found");
        return found;
    }
    // SPYC-TRAP(jar-look-reads-sessions-last): read once every jar has said
    // it has no owner and been found unmarked. A spyc drops a jar's mark only
    // after a save lists the jar, and an ownerless jar's spyc has stopped
    // past its lease, so a jar of a running spyc is listed by now. Sessions
    // read first could miss a save made between.
    let listed = listed_by_running_spycs();
    found
        .into_iter()
        .map(|mut o| {
            o.held_by = o.socket.file_name().and_then(|n| listed.get(n)).copied();
            if let Some(pid) = o.held_by {
                crate::spyc_debug!(
                    "orphans: {} held by spyc {pid}, whose saved session lists it",
                    o.socket.display()
                );
            }
            o
        })
        .collect()
}

/// The jars the saved sessions of spycs still running list, each by its
/// socket's name, with that spyc's pid: judged as a restore judges a
/// session (`Manifest::running`). A socket's name is the jar's in any
/// spelling of its directory.
fn listed_by_running_spycs() -> HashMap<OsString, u32> {
    crate::state::sessions::load_manifests()
        .iter()
        .filter(|m| m.running())
        .filter_map(|m| Some((m.pid?, m)))
        .flat_map(|(pid, m)| {
            m.jar_sockets()
                .filter_map(|s| s.file_name().map(OsStr::to_os_string))
                .map(move |name| (name, pid))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The jar at `socket`, when it runs, has no owner, its token is here, and
/// no running spyc's mark says it is starting it. The jar is asked before
/// its mark is read, for [`find`]'s order.
fn orphan(place: &Place, socket: PathBuf) -> Option<Orphan> {
    if socket_state(&socket) != SocketState::Live {
        return None;
    }
    super::tokens::load(place, &socket)?;
    let fields = super::place::describe(&socket).ok()?;
    let get = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map_or_else(String::new, |(_, v)| v.clone())
    };
    if !get("owner").starts_with("none") {
        return None;
    }
    if let Some(pid) = super::start_mark::starter_running(place, &socket) {
        crate::spyc_debug!(
            "orphans: {} left to spyc {pid}, which is starting it",
            socket.display()
        );
        return None;
    }
    Some(Orphan {
        socket,
        is: get("is"),
        label: get("label"),
        command: get("command"),
        program: get("program"),
        agent: get("agent"),
        project: get("project"),
        project_home: get("project_home"),
        pane_id: get("pane_id"),
        cwd_gone: {
            let cwd = get("cwd");
            !cwd.is_empty() && !Path::new(&cwd).is_dir()
        },
        cwd: get("cwd"),
        ended: fields.iter().any(|(k, _)| k == "exit"),
        held_by: None,
    })
}

/// Whether the jar at `socket` still says it has no owner: asked again after
/// [`find`], a jar a spyc has taken since says it is owned. One that no
/// longer answers isn't offered.
pub fn still_ownerless(socket: &Path) -> bool {
    super::place::describe(socket).is_ok_and(|fields| {
        fields
            .iter()
            .any(|(k, v)| k == "owner" && v.starts_with("none"))
    })
}

/// How long a discarded program has to end on a hangup before it's killed.
const HANGUP_GRACE: Duration = Duration::from_secs(2);
/// How long a discard waits on the jar: to connect, then for its program's
/// exit once killed.
const DISCARD_WAIT: Duration = Duration::from_secs(5);
/// How often a discard looks for the program's exit, within [`DISCARD_WAIT`].
const DISCARD_POLL: Duration = Duration::from_millis(200);

/// End the jar at `socket` in `place` (this user's when `None`), and its
/// program: a hangup, then a kill if it hasn't ended, its exit collected so
/// the jar ends. Blocks: never on the loop.
pub fn discard(place: Option<Place>, socket: &Path) -> anyhow::Result<()> {
    let place = match place {
        Some(place) => place,
        None => Place::for_this_user()?,
    };
    let token = super::tokens::load(&place, socket)
        .with_context(|| format!("no token here for the jar at {}", socket.display()))?;
    let (mut jar, welcome) = super::place::connect(socket, Role::Owner, DISCARD_WAIT, &token)?;
    // The program's exit comes in the stream an owner asks for; nothing it
    // printed before is wanted.
    let head = match welcome {
        Msg::Welcome { head, .. } => head,
        _ => 0,
    };
    jar.send(&Msg::Replay { from: head })?;
    jar.send(&Msg::Signal {
        signal: JarSignal::Hangup as i32,
    })?;
    let hung_up = Instant::now();
    let mut killed: Option<Instant> = None;
    loop {
        if let Some(Msg::Exited { .. }) = jar.recv(DISCARD_POLL)? {
            let _ = jar.send(&Msg::AckExit);
            break;
        }
        match killed {
            None if hung_up.elapsed() >= HANGUP_GRACE => {
                jar.send(&Msg::Signal {
                    signal: JarSignal::Kill as i32,
                })?;
                killed = Some(Instant::now());
            }
            Some(at) if at.elapsed() >= DISCARD_WAIT => {
                anyhow::bail!("the program in the jar at {} didn't end", socket.display())
            }
            _ => {}
        }
    }
    super::tokens::forget(&place, socket);
    Ok(())
}
