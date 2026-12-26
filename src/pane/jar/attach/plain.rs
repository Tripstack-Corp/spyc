//! `spyc attach` of a session that was never detached: its spyc runs, or ran,
//! straight in its terminal, in no session jar, each tab in a jar of its own.
//!
//! - **Its terminal has gone** (the window closed, the SSH link was cut): the
//!   kernel hung it up, its spyc ended and its tabs' programs run on. Its pid
//!   names no process and a tab's jar says its program runs with no owner. The
//!   session's jar is started from its save, as the spyc's own `^d` would have,
//!   and nothing is started again (SPYC-TRAP `handover-starts-no-ended-tab`).
//!   Two attaches at once start one jar: the name's lock is the second's
//!   refusal.
//! - **It is alive**, as far as this machine can tell: one whose SSH link hangs
//!   or whose computer sleeps is open here too, and no silence says otherwise.
//!   Refused, unless `-d` asks its spyc to hand the session over
//!   (`mcp::let_go`).

use std::io::IsTerminal as _;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;

use super::super::place::{SocketState, socket_state, this_users_sessions};
use super::super::session::{self, NameTaken, Program, StartNotes};
use super::{NEEDS_A_TERMINAL, Running, TAKEOVER_POLL, client_of, named_elsewhere, restorable};
use crate::mcp::{By, Kept, Moved};
use crate::state::sessions::{Manifest, load_manifests};

/// How long a spyc whose MCP socket has gone is given to end: one whose
/// terminal has just closed is letting its jars go.
const ENDING_WAIT: Duration = Duration::from_secs(5);

/// How long a session whose spyc went without saying where it moved is looked
/// for.
const MOVED_WAIT: Duration = Duration::from_secs(10);

/// Where a session never detached is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// Its terminal has gone, and a program of it runs on.
    NoTerminal,
    /// Its spyc runs in a terminal.
    ATerminal,
}

/// The session `name` means, never detached, or with none the one there is, in
/// a jar of its own now: `None` when there is none this may take.
pub(super) fn taken(name: Option<&str>, detach: bool) -> anyhow::Result<Option<Running>> {
    let until = Instant::now() + ENDING_WAIT;
    let found = found(load_manifests(), name, |m| at(m, until));
    let may: Vec<(Manifest, At)> = {
        let gone = found.iter().any(|(_, at)| *at == At::NoTerminal);
        let wanted = |at| at == At::NoTerminal || (detach && !gone);
        found.into_iter().filter(|(_, at)| wanted(*at)).collect()
    };
    if may.is_empty() {
        return Ok(None);
    }
    if !std::io::stdin().is_terminal() {
        // With no flag, what `spyc -r` does for it is said instead.
        anyhow::ensure!(!detach, "{NEEDS_A_TERMINAL}");
        return Ok(None);
    }
    let (session, at) = one_of(may)?;
    match at {
        At::NoTerminal => in_its_own_jar(&session),
        At::ATerminal => handed_over(&session),
    }
    .map(Some)
}

/// The sessions of `saved`, newest first, that `name` means and `at` places: the
/// first by that name, or with none each.
fn found(
    saved: Vec<Manifest>,
    name: Option<&str>,
    at: impl Fn(&Manifest) -> Option<At>,
) -> Vec<(Manifest, At)> {
    let mut found = saved
        .into_iter()
        .filter(|m| !m.name.is_empty() && name.is_none_or(|n| super::way_on::named(m, n)))
        .filter_map(|m| at(&m).map(|at| (m, at)));
    match name {
        Some(_) => found.next().into_iter().collect(),
        None => found.collect(),
    }
}

/// Where `session` is; `None` for one that is neither, as one in a session jar,
/// saved on another machine or with nothing running.
fn at(session: &Manifest, until: Instant) -> Option<At> {
    if session.saved_elsewhere() {
        return None;
    }
    if open_in_a_terminal(session) && !ends_by(session, until) {
        return Some(At::ATerminal);
    }
    (!restorable(std::slice::from_ref(session)).is_empty()).then_some(At::NoTerminal)
}

/// Whether a spyc in no session jar has `session` open.
pub(super) fn open_in_a_terminal(session: &Manifest) -> bool {
    session.running() && !named_elsewhere(&this_users_sessions(), &session.name, None)
}

/// Whether the spyc of `session`, which has let its MCP socket go, ends by
/// `until`. One that listens isn't waited for.
fn ends_by(session: &Manifest, until: Instant) -> bool {
    while session.running() {
        if session.pid.is_none_or(crate::mcp::listens) || Instant::now() >= until {
            return false;
        }
        std::thread::sleep(TAKEOVER_POLL);
    }
    true
}

/// The one of `sessions`, or the one the user picks.
fn one_of(mut sessions: Vec<(Manifest, At)>) -> anyhow::Result<(Manifest, At)> {
    if sessions.len() == 1 {
        return Ok(sessions.remove(0));
    }
    let listed: Vec<Running> = (sessions.iter())
        .map(|(m, _)| Running {
            name: m.name.clone(),
            address: m.name.clone(),
            socket: std::path::PathBuf::new(),
            client: None,
        })
        .collect();
    let picked = super::ask(
        &listed,
        "Attach to which? ",
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    )?;
    let at = listed.iter().position(|one| std::ptr::eq(one, picked));
    Ok(sessions.swap_remove(at.context("no such session")?))
}

/// What the start of a session's jar tells the user as it waits.
struct Told;

impl StartNotes for Told {
    fn waiting(&mut self) {
        eprintln!("spyc: waiting for another session's jar to start");
    }
    fn slow(&mut self, secs: u64) {
        eprintln!("spyc: its jar hasn't answered after {secs} s: waiting on");
    }
}

/// Start the jar of `session`, whose terminal has gone, its spyc restoring the
/// save.
fn in_its_own_jar(session: &Manifest) -> anyhow::Result<Running> {
    let name = &session.name;
    let shown = spyc_jar::clean::shown_name(name);
    eprintln!(
        "spyc: {shown}'s spyc has ended, as when its terminal closes: taking the session over"
    );
    super::super::shutdown::free_ended(&this_users_sessions(), name);
    let exe = crate::paths::installed_spyc()?;
    let cwd = (session.active().map(|p| p.anchor().to_path_buf()))
        .filter(|dir| dir.is_dir())
        .map_or_else(std::env::current_dir, Ok)
        .context("this directory")?;
    let argv = crate::app::detach::taken_argv(&exe, session.id);
    let size = crossterm::terminal::size().map_or((24, 80), |(cols, rows)| (rows, cols));
    let program = Program(argv, Vec::new());
    let socket = session::start_noting(None, name, program, &cwd, size, Told).map_err(|e| {
        if e.is::<NameTaken>() {
            return anyhow::anyhow!(
                "another terminal attached to {shown} meanwhile; `spyc attach {shown}` takes it over"
            );
        }
        e.context(format!("start {shown} in a jar of its own"))
    })?;
    Ok(running_at(name, &socket))
}

/// The session `name`, its jar at `socket`.
fn running_at(name: &str, socket: &Path) -> Running {
    Running {
        client: client_of(socket).ok().flatten(),
        name: name.to_owned(),
        address: super::address_of(socket).unwrap_or_else(|| name.to_owned()),
        socket: socket.to_path_buf(),
    }
}

/// Have the spyc that has `session` open in a terminal hand it to a jar.
fn handed_over(session: &Manifest) -> anyhow::Result<Running> {
    let shown = spyc_jar::clean::shown_name(&session.name);
    let pid = session.pid.context("its save names no spyc")?;
    let here = std::env::var_os("SPYC_JAR_SOCKET").map(std::path::PathBuf::from);
    let owner = here.and_then(|jar| client_of(&jar).ok().flatten());
    anyhow::ensure!(
        owner.and_then(|o| u32::try_from(o).ok()) != Some(pid),
        "this shell runs in a tab of {shown}, which would show inside itself here: take it from \
         a terminal outside it"
    );
    let asked = crate::mcp::ask_detach(pid, session.id, &this_terminal(), || {
        eprintln!("spyc: {shown} is moving here from the terminal it was open in");
    });
    let sessions = this_users_sessions();
    match asked {
        Ok(Moved::To(name)) => Ok(running_at(&name, &session::socket_in(&sessions, &name)?)),
        Ok(Moved::Unsaid) => moved_to(session, &sessions).with_context(|| {
            format!("its spyc went without a word: `spyc attach {shown}` again in a moment")
        }),
        Err(kept) => Err(anyhow::anyhow!("{}", why_kept(&kept, &shown, pid))),
    }
}

/// This process and its terminal, for the terminal a session is taken from.
fn this_terminal() -> By {
    let tty = rustix::termios::ttyname(std::io::stdin(), Vec::new()).ok();
    By {
        pid: std::process::id(),
        tty: tty.map(|t| t.to_string_lossy().into_owned()),
        ssh: std::env::var_os("SSH_CONNECTION").is_some(),
    }
}

/// Where `session` went, by what is there: its save's name, and a session jar
/// that runs at it.
fn moved_to(session: &Manifest, sessions: &Path) -> Option<Running> {
    let until = Instant::now() + MOVED_WAIT;
    loop {
        let saved = load_manifests().into_iter().find(|m| m.id == session.id);
        if let Some(m) = saved
            && let Ok(socket) = session::socket_in(sessions, &m.name)
            && socket_state(&socket) == SocketState::Live
        {
            return Some(running_at(&m.name, &socket));
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(TAKEOVER_POLL);
    }
}

/// Why the session `shown` wasn't taken from its spyc `pid`, and the way on.
fn why_kept(kept: &Kept, shown: &str, pid: u32) -> String {
    let again = format!("`spyc attach -d {shown}` again");
    match kept {
        Kept::Said(why) => format!("{shown} stays in the terminal it is open in: {why}"),
        Kept::Older => format!(
            "{shown} is open in another terminal, in an older spyc that can't be asked to let it \
             go: `^d` there leaves it running for `spyc attach`. From here, `kill {pid}` ends \
             that spyc and what it runs outside a jar, its other tabs running on, and `spyc \
             attach {shown}` then takes it"
        ),
        Kept::Silent => format!(
            "{shown} stays where it is: its spyc (pid {pid}) doesn't answer, as one that is \
             suspended. `fg` there, or `kill -CONT {pid}`, then {again}"
        ),
        Kept::Busy => format!(
            "{shown} stays where it is: its spyc (pid {pid}) didn't answer in time, as when a \
             program there has its terminal, an editor or a `$` shell. Once that has ended, {again}"
        ),
        Kept::Unreached => format!(
            "{shown} stays where it is: its spyc (pid {pid}) can't be reached at its MCP socket, \
             as when it starts or ends. In a moment, {again}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: u64, name: &str) -> Manifest {
        Manifest::one_project(id, 0, name, "/tmp", Vec::new())
    }

    /// The session asked for by name is the newest by it, spelled as `:name`
    /// would; with no name, each one there is.
    #[test]
    fn the_session_found_is_the_newest_by_its_name() {
        let all = || vec![saved(3, "ANISE"), saved(2, "CLOVE"), saved(1, "ANISE")];
        let ids = |name: Option<&str>, skip: u64| -> Vec<u64> {
            found(all(), name, |m| (m.id != skip).then_some(At::ATerminal))
                .iter()
                .map(|(m, _)| m.id)
                .collect()
        };
        assert_eq!(ids(Some("anise"), 0), [3]);
        assert_eq!(ids(Some("ANISE"), 3), [1], "the newest is neither");
        assert_eq!(ids(None, 0), [3, 2, 1]);
        assert_eq!(ids(Some("SAGE"), 0), [] as [u64; 0]);
    }

    /// Each refusal names the session and what to do.
    #[test]
    fn each_refusal_says_the_way_on() {
        for (kept, way) in [
            (Kept::Older, "`^d` there"),
            (Kept::Silent, "`kill -CONT 7`"),
            (Kept::Busy, "Once that has ended"),
            (Kept::Unreached, "In a moment"),
            (Kept::Said("it is quitting".into()), "it is quitting"),
        ] {
            let said = why_kept(&kept, "ANISE", 7);
            assert!(said.contains(way) && said.starts_with("ANISE"), "{said}");
        }
    }
}
