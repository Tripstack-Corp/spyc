//! Jars no spyc owns: live jars whose owner went without a successor, whose
//! token this spyc keeps, each as it describes itself and by what it holds. A
//! jar a running spyc is still starting has no owner yet either, and is left
//! to that spyc (#1781, `start_mark`). One whose start failed was told to end,
//! and is offered to nobody (#2050). One a running spyc's saved session lists
//! is that spyc's (#1793), unless that spyc, asked (`spyc/holds`), answers
//! that it doesn't hold it (#2037). Kept, it is found held by that spyc
//! ([`Orphan::held_by`]), to be shown and never restored or discarded: one
//! stopped past its lease, which answers nothing, or one taking it back. A
//! spyc's start offers to restore or discard the rest (`app::orphan_jars`); a
//! discard ends one and its program.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::proto::{JarSignal, Msg};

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
    /// The running spyc whose saved session lists it and which didn't answer
    /// that it doesn't hold it: the jar is that spyc's.
    pub held_by: Option<u32>,
    /// That spyc answered that it holds the jar; else it said nothing of it.
    pub holder_answered: bool,
    /// The saved session that lists it, which no spyc runs; empty for none.
    pub session: String,
}

#[cfg(not(test))]
fn this_users() -> Option<Place> {
    Place::for_this_user().ok()
}

/// No unit test looks for jars in the user's own runtime directory.
#[cfg(test)]
const fn this_users() -> Option<Place> {
    None
}

/// The jars in `place` (this user's when `None`) that no spyc owns. Waits
/// on the store's check, for a place, and on each jar's answer: never on the
/// loop.
pub fn find(place: Option<Place>) -> Vec<Orphan> {
    let Some(place) = place.or_else(this_users) else {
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
    let sockets: Vec<&Path> = found.iter().map(|o| o.socket.as_path()).collect();
    let asked = asked_of_listers(&sockets, &listed);
    found
        .into_iter()
        .map(|mut o| {
            let listers = (o.socket.file_name())
                .and_then(|n| listed.get(n))
                .map_or(&[][..], Vec::as_slice);
            let holder = holder(listers, &asked, &o.socket);
            o.held_by = holder.map(|(pid, _)| pid);
            o.holder_answered = holder.is_some_and(|(_, answered)| answered);
            if let Some(pid) = o.held_by {
                let why = if o.holder_answered {
                    "says it holds it"
                } else {
                    "didn't say it doesn't hold it"
                };
                crate::spyc_debug!(
                    "orphans: {} held by spyc {pid}, whose saved session lists it and which {why}",
                    o.socket.display()
                );
            } else if !listers.is_empty() {
                crate::spyc_debug!(
                    "orphans: {} listed by spyc {listers:?}, each saying it doesn't hold it",
                    o.socket.display()
                );
            }
            o
        })
        .collect()
}

/// The jars the saved sessions of spycs still running list, each by its
/// socket's name, with those spycs' pids: judged as a restore judges a
/// session (`Manifest::running`). A socket's name is the jar's in any
/// spelling of its directory.
fn listed_by_running_spycs() -> HashMap<OsString, Vec<u32>> {
    let mut listed: HashMap<OsString, Vec<u32>> = HashMap::new();
    for m in crate::state::sessions::load_manifests() {
        let Some(pid) = m.pid.filter(|_| m.running()) else {
            continue;
        };
        for name in m.jar_sockets().filter_map(Path::file_name) {
            let pids = listed.entry(name.to_os_string()).or_default();
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    listed
}

/// How long the look waits for a listing spyc's answer to `spyc/holds`. Its
/// end decides nothing: a spyc that hasn't answered by then keeps its jars.
const HOLDS_WAIT: Duration = Duration::from_secs(5);

/// What a spyc whose saved session lists jars the look found was asked of
/// them (`spyc/holds`), and its answer.
struct Asked {
    sockets: Vec<PathBuf>,
    answer: anyhow::Result<Vec<bool>>,
}

/// Ask each running spyc in `listed` whether it holds the jars at `found`
/// its saved session lists (#2037), by its pid. A jar
/// whose path isn't text isn't asked about, and stays its.
fn asked_of_listers(found: &[&Path], listed: &HashMap<OsString, Vec<u32>>) -> HashMap<u32, Asked> {
    let mut asks: HashMap<u32, Vec<&str>> = HashMap::new();
    for socket in found {
        let (Some(name), Some(path)) = (socket.file_name(), socket.to_str()) else {
            continue;
        };
        for pid in listed.get(name).into_iter().flatten() {
            asks.entry(*pid).or_default().push(path);
        }
    }
    asks.into_iter()
        .map(|(pid, sockets)| {
            let answer = crate::mcp::ask_holds(pid, &sockets, HOLDS_WAIT);
            if let Err(e) = &answer {
                crate::spyc_debug!("orphans: spyc {pid} said nothing of the jars it holds: {e:#}");
            }
            let sockets = sockets.into_iter().map(PathBuf::from).collect();
            (pid, Asked { sockets, answer })
        })
        .collect()
}

/// The listing spyc of `listers` that holds the jar at `socket`, and
/// whether it answered that it does (#2037): one that says it
/// holds it, else the first that didn't say it doesn't. `None` only once
/// every one of them has said it doesn't hold the jar.
fn holder(listers: &[u32], asked: &HashMap<u32, Asked>, socket: &Path) -> Option<(u32, bool)> {
    let says_mine = |pid: &u32| answer_for(asked.get(pid), socket) == Some(true);
    let keeps = |pid: &u32| !says_not_mine(asked.get(pid), socket);
    if let Some(pid) = (listers.iter().copied()).find(says_mine) {
        return Some((pid, true));
    }
    (listers.iter().copied())
        .find(keeps)
        .map(|pid| (pid, false))
}

/// Whether a listing spyc, `asked`, said it doesn't hold the jar at
/// `socket`: only its answer `false` for that jar says so. An error in its
/// place, no answer, or a jar it wasn't asked about keeps the jar its.
fn says_not_mine(asked: Option<&Asked>, socket: &Path) -> bool {
    answer_for(asked, socket) == Some(false)
}

/// What a listing spyc, `asked`, answered of the jar at `socket`: `None`
/// for an error in its place, no answer, or a jar it wasn't asked about.
fn answer_for(asked: Option<&Asked>, socket: &Path) -> Option<bool> {
    let a = asked?;
    let at = a.sockets.iter().position(|s| s == socket)?;
    a.answer.as_ref().ok()?.get(at).copied()
}

/// The jar at `socket`, when it runs, has no owner, its token is here, no
/// mark says a failed start told it to end, and no running spyc's says it is
/// starting it. The jar is asked before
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
    if !unowned(&fields) {
        return None;
    }
    if super::start_mark::told_to_end(Some(place), &socket) {
        crate::spyc_debug!(
            "orphans: {} was told to end by a start that failed",
            socket.display()
        );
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
        ended: exited(&fields),
        held_by: None,
        holder_answered: false,
        session: String::new(),
    })
}

/// Whether the jar at `socket` still says it has no owner: asked again after
/// [`find`], a jar a spyc has taken since says it is owned. One that no
/// longer answers isn't offered.
pub fn still_ownerless(socket: &Path) -> bool {
    super::place::describe(socket).is_ok_and(|fields| unowned(&fields))
}

/// `orphan` as its jar says now, asked again before a person is asked
/// whether to discard it: with its program's end (#2149), and `None` once a
/// spyc owns it. One that doesn't answer stays as it last said. Never on the
/// loop.
pub fn asked_again(orphan: Orphan) -> Option<Orphan> {
    let Ok(fields) = super::place::describe(&orphan.socket) else {
        return Some(orphan);
    };
    unowned(&fields).then(|| Orphan {
        ended: exited(&fields),
        ..orphan
    })
}

/// Whether a jar that says `fields` has no owner.
fn unowned(fields: &[(String, String)]) -> bool {
    (fields.iter()).any(|(k, v)| k == "owner" && v.starts_with("none"))
}

/// Whether the program of a jar that says `fields` has ended, its exit kept
/// for an owner.
fn exited(fields: &[(String, String)]) -> bool {
    fields.iter().any(|(k, _)| k == "exit")
}

/// The running spyc that holds the jar at `socket`, asked as [`find`] asks,
/// just before a discard ends it (#2380), with whether it answered that it
/// does: one whose mark in `place` (this user's when `None`) says it is taking
/// the jar, as a `-r` pick made since the look does (#2360); else one whose
/// saved session, read again, lists it and that doesn't answer that it doesn't
/// hold it. `None` once every listing spyc has said it doesn't hold the jar,
/// or none lists it. The mark first: the save that takes it lists the jar.
pub fn held_now(place: Option<&Place>, socket: &Path) -> Option<(u32, bool)> {
    let marked = super::place::tokens_of(place)
        .and_then(|dir| super::start_mark::starter_running_in(&dir, socket));
    if let Some(pid) = marked {
        return Some((pid, true));
    }
    let listed = listed_by_running_spycs();
    let listers = (socket.file_name())
        .and_then(|n| listed.get(n))
        .map_or(&[][..], Vec::as_slice);
    if listers.is_empty() {
        return None;
    }
    let asked = asked_of_listers(&[socket], &listed);
    holder(listers, &asked, socket)
}

/// How long a discarded program has to end on a hangup before it's killed.
const HANGUP_GRACE: Duration = Duration::from_secs(2);
/// How long a discard waits on the jar: to connect, then for its program's
/// exit once killed.
const DISCARD_WAIT: Duration = Duration::from_secs(5);
/// How often a discard looks for the program's exit, within [`DISCARD_WAIT`].
const DISCARD_POLL: Duration = Duration::from_millis(200);

/// Own the jar at `socket`, connecting for at most `wait`, to hear its
/// program's exit: that comes in the stream an owner asks for, and nothing
/// the program printed before is wanted. Refused while the jar has an owner.
/// `tokens` is where the jar's token and its start's mark are kept.
pub(super) fn own_for_its_exit(
    tokens: &Path,
    socket: &Path,
    token: &[u8],
    wait: Duration,
) -> anyhow::Result<spyc_jar::client::Client> {
    let (jar, welcome) = super::place::connect_owner(tokens, socket, wait, token)?;
    let head = match welcome {
        Msg::Welcome { head, .. } => head,
        _ => 0,
    };
    jar.send(&Msg::Replay { from: head })?;
    // SPYC-TRAP(new-owner-caught-up): without it, a jar whose program printed
    // past the window since its last owner never reads on to the exit.
    jar.send(&Msg::Ack { offset: head })?;
    Ok(jar)
}

/// End the jar at `socket` in `place` (this user's when `None`), and its
/// program: a hangup, then a kill if it hasn't ended, its exit collected so
/// the jar ends. Its token and its start's mark go once the jar is known gone
/// (#2522): a restore that meets it meanwhile waits for it by them. Blocks:
/// never on the loop.
pub fn discard(place: Option<Place>, socket: &Path) -> anyhow::Result<()> {
    let place = match place {
        Some(place) => place,
        None => Place::for_this_user()?,
    };
    let token = super::tokens::load(&place, socket)
        .with_context(|| format!("no token here for the jar at {}", socket.display()))?;
    let mut jar = own_for_its_exit(&place.tokens, socket, &token, DISCARD_WAIT)?;
    jar.send(&Msg::Signal {
        signal: JarSignal::Hangup as i32,
    })?;
    let hung_up = Instant::now();
    let mut killed: Option<Instant> = None;
    loop {
        match jar.recv(DISCARD_POLL)? {
            Some(Msg::Exited { .. }) => {
                let _ = jar.send(&Msg::AckExit);
                break;
            }
            // What it prints as it ends, dropped: the jar reads on.
            Some(Msg::Output { offset, bytes }) => {
                let _ = jar.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            _ => {}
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
    drop(jar);
    if !(seen_gone(socket, DISCARD_WAIT) && super::start_token::forget_gone(&place, socket, &token))
    {
        crate::spyc_debug!(
            "orphans: {} hasn't gone though its program ended, or a start has taken its place: \
             the token there stays",
            socket.display()
        );
    }
    Ok(())
}

/// Whether the jar at `socket`, ending, is seen to have gone, on its lock's
/// evidence, within `wait`, which only bounds the looking.
fn seen_gone(socket: &Path, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    loop {
        if super::place::gone(socket) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(super::ENDING_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(answer: anyhow::Result<Vec<bool>>) -> Asked {
        Asked {
            sockets: vec![PathBuf::from("/j/a.sock"), PathBuf::from("/j/b.sock")],
            answer,
        }
    }

    /// #2037: a jar a running spyc's saved session lists
    /// is given up only by that spyc's answer that it doesn't hold it. Its
    /// answer that it does, an error in its place, no ask, or a jar it wasn't
    /// asked about keeps the jar its.
    #[test]
    fn only_a_listing_spycs_answer_that_it_doesnt_hold_a_jar_gives_it_up() {
        let (a, b) = (Path::new("/j/a.sock"), Path::new("/j/b.sock"));
        let answered = asked(Ok(vec![true, false]));
        assert!(!says_not_mine(Some(&answered), a), "it said it holds a");
        assert!(
            says_not_mine(Some(&answered), b),
            "it said it doesn't hold b"
        );
        assert!(
            !says_not_mine(Some(&answered), Path::new("/j/c.sock")),
            "it wasn't asked about c"
        );
        let refused = asked(Err(anyhow::anyhow!("Method not found: spyc/holds")));
        assert!(!says_not_mine(Some(&refused), b), "an error for an answer");
        assert!(!says_not_mine(None, b), "never asked");
    }

    /// #2037: a jar two listing spycs hold is held by the one that says it
    /// holds it, named as answering; by one that says nothing, as not
    /// answering, only when none says it holds it; and given up only once
    /// every listing spyc has said it doesn't hold it.
    #[test]
    fn a_jar_is_held_by_a_listing_spyc_that_says_so_before_one_that_says_nothing() {
        let (a, b) = (Path::new("/j/a.sock"), Path::new("/j/b.sock"));
        let (silent, holds_a, gives_a_up) = (1, 2, 3);
        let asks = HashMap::from([
            (holds_a, asked(Ok(vec![true, false]))),
            (gives_a_up, asked(Ok(vec![false, false]))),
        ]);
        assert_eq!(holder(&[silent, holds_a], &asks, a), Some((holds_a, true)));
        assert_eq!(holder(&[silent], &asks, a), Some((silent, false)));
        assert_eq!(
            holder(&[gives_a_up, silent], &asks, a),
            Some((silent, false)),
            "one listing spyc gave it up, another said nothing"
        );
        assert_eq!(holder(&[gives_a_up, holds_a], &asks, b), None);
    }
}
