//! `spyc attach [NAME]` (S4): attach this terminal to a session's own jar
//! (`super::session`), found in the sessions directory by the name the
//! session goes by or by its address, the name it started as. With no name it
//! takes the one session running, or asks which of several; with none, it
//! says so and what to do (`or_restore`): `spyc -r` when a saved session's
//! programs still run in their jars or could start again, else `spyc`.
//! A session attached elsewhere is taken over: its client, the
//! `owner_pid` its jar describes, is sent SIGTERM, and a `spyc attach`
//! restores its terminal on the way out, as spyc does when killed, without
//! waiting on a terminal that has stopped reading. One still attached a
//! moment later is sent SIGKILL. A jar
//! accepts only its user's processes, so that pid is the user's own. The jar
//! is asked again once any question is answered, and the pid is signalled
//! only while the jar still names it and it is the same process, by its start
//! time (`take_over`): a pid read before a question may be another
//! process's by its answer.
//!
//! A session whose spyc finds a newer spyc installed where it runs from, as
//! `:upgrade` would, and runs from the file this one does, runs an install
//! it hasn't taken: `spyc attach` asks it (`spyc/behind`), which answers
//! with the path it runs from, compared and never run, and offers to have it
//! `:upgrade` first, by a request on its MCP socket, which it answers before
//! anything starts: a refusal, with why, is said and the terminal attaches
//! at once. No answer in time is no refusal: the session may be upgrading,
//! so `spyc attach` says it got none and leaves without attaching. A spyc
//! that predates the question, or answers no path, is offered nothing, and
//! the terminal attaches; the session's own `:upgrade` still takes an
//! install. Its jar's command line (`program`) decides nothing: it is text
//! for people to read (owner ruling 77).
//!
//! A session whose spyc can't be reached at its MCP socket while its jar
//! runs it may be between images, an upgrade in place having removed the
//! old one's socket before the new one binds its own (#1991). It then says so
//! in spyc's state (`mcp::restarting`), and is waited for however long its
//! new image takes (#2273); one that says nothing may have lost its socket
//! (#2052), or predate that word, and is waited for up to a clock. Whatever it
//! runs from, `spyc attach` says so and waits for it
//! before it asks anything or takes the session over, and an upgrade asked
//! of it then is no refusal either. A takeover and a question each wait,
//! and the session may go between its images meanwhile, so `spyc attach`
//! looks again just before it attaches, waits the same way, and takes over
//! a client that attached during that wait, or a jar silent then. A spyc
//! whose socket takes the question and gives no answer, as once its loop
//! is leaving for an upgrade (`mcp::leaving_for_upgrade`), is waited for
//! the same way, never taken for one that answered; a loop that waits on a
//! foreground child still answers, its socket thread answering for it. One
//! that never answers ends the attach after one wait. Its jar tells
//! it from a spyc that died: the jar is that spyc's parent, so the pid it
//! names with no exit recorded is the spyc's still, through the `exec`
//! that keeps it (`spyc_runs`); a spyc that died has its exit in its jar,
//! or its jar gone, and the wait ends. No clock decides it: when a bounded
//! wait runs out, `spyc attach` attaches nothing and asks
//! nothing, since a terminal attached then could type into a spyc as it
//! restarts. The wait for the new image of an upgrade it asked for ends the
//! same way.
//!
//! A session whose spyc ends with no quit of its own, a crash or a panic,
//! ends its jar; its tabs' jars run on, and `spyc attach`, its terminal given
//! back, says that the session ended and that `spyc -r` brings it back
//! (`session_over`).
//!
//! The terminal's SSH agent goes with it: `spyc attach` names it, and the
//! session's spyc points its tabs there (`pane::ssh_agent`).
//!
//! What the terminal is goes with it too (`terminal::named`): the session's
//! spyc draws on it by that, not by what the terminal it started in was.
//!
//! It refuses to run inside spyc, as tmux refuses to nest: from a pane, or
//! from anything a spyc or a pane's program started, the session would show
//! inside one of its own panes, and every key and every frame would go round.
//! `--force` attaches anyway, as `^d`'s handover does in the terminal spyc
//! already holds.

use std::io::{BufRead, IsTerminal as _, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;

use super::place::{SocketState, socket_state, this_users_sessions, tokens_dir};
use crate::state::sessions::Manifest;

mod offer;
mod restart;
mod way_on;

pub(super) use restart::between_images;
#[cfg(test)]
use restart::{OutOfReach, spyc_runs_by};
use restart::{Wait, after_restart, out_of_reach, spyc_runs, waited_for_restart};

/// How long a takeover waits for the old client to let go: past the longest
/// a jar is silent, parked for an upgrade (asserted in `super`), so a busy
/// jar isn't taken for one that kept its client.
pub(super) const TAKEOVER_WAIT: Duration = Duration::from_secs(20);

/// How long `spyc attach` waits for the session's spyc to take connections,
/// after an upgrade it asked for or before it asks anything, for one it
/// can't reach and that doesn't say it is restarting ([`Wait`]), before it
/// ends unattached. A spyc's start, not a wait on a jar.
const UPGRADE_WAIT: Duration = Duration::from_secs(20);

/// How often a takeover looks at the jar while it waits.
const TAKEOVER_POLL: Duration = Duration::from_millis(50);

/// How long a takeover leaves the old client to end on its SIGTERM before it
/// sends SIGKILL: a client ends on it at once, its terminal or not
/// (SPYC-TRAP `restore-write-never-waits`), so one still attached by then
/// isn't going to let go (#2189).
const TERM_GRACE: Duration = Duration::from_secs(3);

const _: () = assert!(TERM_GRACE.as_millis() < TAKEOVER_WAIT.as_millis());

/// A session whose own jar runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    /// The name it goes by.
    pub name: String,
    /// Its socket's name, the one it started as.
    pub address: String,
    pub socket: PathBuf,
    /// The pid of the client attached to it, when one is.
    pub client: Option<i32>,
}

/// `spyc attach [NAME]`: attach to the session `name`, or the one running,
/// until this terminal detaches or spyc quits.
pub fn run(name: Option<&str>, force: bool) -> anyhow::Result<()> {
    if !force && let Some(why) = inside_spyc_here() {
        anyhow::bail!(
            "{why}: attaching here would show spyc inside itself. `spyc attach --force` attaches anyway"
        );
    }
    let running = running_in(&this_users_sessions())?;
    let chosen = match choose(&running, name)
        .map_err(|why| anyhow::Error::msg(or_restore(why, &running, name, restorable)))?
    {
        Some(one) => one.clone(),
        None => ask(
            &running,
            "Attach to which? ",
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )?
        .clone(),
    };
    let token = super::tokens::load_in(&tokens_dir()?, &chosen.socket)
        .ok_or_else(|| anyhow::Error::msg(no_token("attach", &chosen)))?;
    // Before the takeover, which would end another terminal's client for one
    // that can't attach (#2194).
    anyhow::ensure!(
        std::io::stdin().is_terminal(),
        "`spyc attach` needs a terminal to attach: over SSH, `ssh -t HOST spyc attach` gives it one"
    );
    follow_this_agent(&chosen.address);
    // Before the takeover: an attach that ends here leaves the attached
    // client be, and a client attached during the wait is taken over.
    let offer = behind(&chosen.socket).map_err(|e| unattached(&chosen.name, &e))?;
    take_over_or_say(&chosen)?;
    if let Some(offer) = offer
        && offer.taken(
            &chosen.name,
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )?
    {
        attach_after_asking(
            &chosen.name,
            upgrade_first(
                &chosen.name,
                offer.pid,
                &token,
                crate::mcp::UPGRADE_ANSWER_WAIT,
                &chosen.socket,
            ),
        )?;
    }
    // The takeover and the question each wait, and the session may have
    // gone between its images meanwhile: looked at again just before the
    // attach, and a client attached during a wait for it is taken over.
    while waited_for_restart(&chosen.socket).map_err(|e| unattached(&chosen.name, &e))? {
        take_over_or_say(&chosen)?;
    }
    name_this_terminal(&chosen.socket);
    crate::terminal::restore_on_signal(&displaced(&chosen.name));
    let spyc = session_spyc(&chosen.socket);
    crate::pause::at("attach.connects");
    let attached = super::place::attach(&chosen.socket, &token);
    crate::pause::at("attach.ended");
    // The session's spyc may have ended without a quit of its own (killed,
    // crashed): its jar, holding only the exit, ends too. Judged on evidence:
    // the jar's lock, or the spyc it ran gone by its start time.
    if session_ended(&chosen.socket) || spyc.is_some_and(gone) {
        // A spyc that quits, or whose session moves into another, forgets the
        // token first, and says on this terminal what became of the session.
        let died = super::session::token_of(&chosen.socket).as_deref() == Some(token.as_slice());
        super::session::forget_this_token(&chosen.socket, &token);
        if let Some(said) = session_over(&chosen.name, died) {
            eprintln!("spyc: {said}");
        }
    }
    attached.map_err(|e| way_on::or_lost(&chosen.name, e))
}

/// What a terminal attached to the session `name` is left saying as SIGTERM
/// ends its client, which a takeover sends and so may anyone (#2191).
fn displaced(name: &str) -> String {
    let name = spyc_jar::clean::shown_name(name);
    format!(
        "spyc: {name} was detached here by SIGTERM, as when another terminal attaches to it; \
         `spyc attach {name}` takes it back"
    )
}

/// What a terminal is left saying of the session `name` it showed: that it
/// ended, when its spyc `died` and couldn't say so (#2008), and what its tabs
/// still run (`ended_hint`).
fn session_over(name: &str, died: bool) -> Option<String> {
    let hint = ended_hint(name);
    if !died {
        return hint;
    }
    let hint = hint.map_or_else(String::new, |hint| format!("; {hint}"));
    Some(format!("the session {name} ended{hint}"))
}

/// `e`, why `spyc attach` of the session `name` ends before it attaches,
/// with what to do about it.
fn unattached(name: &str, e: &anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "{name}: {e:#}; this terminal hasn't attached: `spyc attach {name}` again in a moment"
    )
}

/// The pid of the spyc the session's jar at `socket` names, for the last
/// look. A describe that fails is no pass: asked again for up to `wait`,
/// then an error. `None` when it names no program, or the session ended on
/// evidence (`session_ended`), which the attach finds.
fn jar_spyc(socket: &Path, wait: Duration) -> anyhow::Result<Option<u32>> {
    let until = Instant::now() + wait;
    loop {
        let e = match super::place::describe(socket) {
            Ok(fields) => {
                return Ok(fields
                    .iter()
                    .find(|(k, _)| k == "program_pid")
                    .and_then(|(_, v)| v.parse::<u32>().ok()));
            }
            Err(e) => e,
        };
        if session_ended(socket) {
            return Ok(None);
        }
        anyhow::ensure!(
            Instant::now() < until,
            "its jar still doesn't answer ({e:#})"
        );
        std::thread::sleep(TAKEOVER_POLL);
    }
}

/// [`take_over`], saying, when the session ended meanwhile, what its tabs
/// still run and that `spyc -r` brings them back (`ended_hint`): its
/// spyc's `exec` of a new image may have failed.
fn take_over_or_say(session: &Running) -> anyhow::Result<()> {
    take_over(session).map_err(|e| {
        let over = matches!(
            socket_state(&session.socket),
            SocketState::Stale | SocketState::Missing
        ) || ended(&session.socket);
        match ended_hint(&session.name).filter(|_| over) {
            Some(hint) => anyhow::anyhow!("{e:#}; {hint}"),
            None => e,
        }
    })
}

/// Whether the session at `socket` has ended, on evidence only
/// (`session::gone_on_evidence`, SPYC-TRAP jar-gone-on-evidence): a socket
/// file a cleaner removed, its jar holding its lock, is a session running.
fn session_ended(socket: &Path) -> bool {
    super::session::gone_on_evidence(socket)
}

/// The session's spyc, by its pid and start time, as its jar names it: what
/// `spyc attach` checks once it has returned, since the jar of a spyc that
/// died removes its socket and lock once its exit is read, and leaves
/// nothing else to judge.
fn session_spyc(socket: &Path) -> Option<(u32, u64, crate::proc_group::Exact)> {
    let fields = super::place::describe(socket).ok()?;
    let pid: u32 = fields
        .iter()
        .find(|(k, _)| k == "program_pid")?
        .1
        .parse()
        .ok()?;
    let (started, exact) = identity(pid)?;
    Some((pid, started, exact))
}

/// Whether the process `spyc` names has gone: no process at its pid, or
/// another, started at another time, as the one judge of a saved process
/// says (`proc_group::saved_spyc`, with its slack). A live one of this user's
/// whose start can't be read just now hasn't. An upgrade in place keeps both,
/// and its exact start (#1708).
fn gone((pid, started, exact): (u32, u64, crate::proc_group::Exact)) -> bool {
    use crate::proc_group::Saved;
    matches!(
        crate::proc_group::saved_spyc(pid, Some(started), exact),
        Saved::Gone | Saved::NotOurs
    )
}

/// Why this shell runs inside spyc, read from its environment: what
/// `spyc attach` and `spyc shutdown` both refuse on, by this one check. A
/// speed bump, not a boundary: a program can clear its environment.
pub(super) fn inside_spyc_here() -> Option<String> {
    let pane = std::env::var_os("SPYC_PANE_ID");
    let jar = std::env::var_os("SPYC_JAR_SOCKET").map(PathBuf::from);
    inside_spyc(pane.as_deref(), jar.as_deref())
}

/// Why this shell runs inside spyc, where attaching would nest a session in
/// itself: `pane` (`SPYC_PANE_ID`) is set, or `jar` (`SPYC_JAR_SOCKET`) names
/// a jar that runs, or one that can't be told from a gone one. `None` when
/// neither says so.
fn inside_spyc(pane: Option<&std::ffi::OsStr>, jar: Option<&Path>) -> Option<String> {
    if pane.is_some_and(|p| !p.is_empty()) {
        return Some("this shell runs in a spyc pane (`SPYC_PANE_ID` is set)".into());
    }
    let jar = jar.filter(|j| !j.as_os_str().is_empty())?;
    match socket_state(jar) {
        SocketState::Live => Some(format!("this shell runs in a spyc jar ({})", jar.display())),
        SocketState::Unknown => Some(format!(
            "this shell may run in a spyc jar ({}), which can't be told from a gone one",
            jar.display()
        )),
        SocketState::Stale | SocketState::Missing => None,
    }
}

/// Say what this terminal is where the spyc of the session at `socket` looks
/// as it hears it attach (#1864). Just before the attach, so one that ends
/// sooner leaves what the attached terminal said.
fn name_this_terminal(socket: &Path) {
    use crate::terminal::named;
    named::have_tmux_pass_on();
    if let Err(e) = super::session::name_terminal(socket, &named::Named::of_process()) {
        eprintln!("spyc: the session isn't told what terminal this is: {e:#}");
    }
}

/// Point the agent link of the session at `address` at this terminal's SSH
/// agent, which its spyc points its tabs at once this terminal attaches
/// (`pane::ssh_agent`). With no agent here, the tabs keep theirs.
fn follow_this_agent(address: &str) {
    use crate::pane::ssh_agent;
    let (Some(dir), Some(agent)) = (ssh_agent::links_dir(), ssh_agent::from_env()) else {
        return;
    };
    let link = ssh_agent::session_link(&dir, address);
    if let Err(e) = agent.and_then(|a| ssh_agent::point(&link, &a)) {
        eprintln!("spyc: the session's tabs keep the SSH agent they have: {e:#}");
    }
}

/// This spyc, offered to the session's ([`offer`]), when that spyc
/// answers that the file it runs from was replaced after it started (an
/// install it hasn't taken), and names a path that is this spyc's file now
/// ([`same_file`]). A spyc that predates the question, or names no path, is
/// offered nothing. A session's spyc that can't be asked at its MCP socket,
/// or doesn't answer there, while its jar runs it is waited for first,
/// whatever it runs from ([`after_restart`]): an error when that wait runs
/// out, before any takeover, so an attached client is left be (#1991).
fn behind(socket: &Path) -> anyhow::Result<Option<offer::Offer>> {
    let Ok(fields) = super::place::describe(socket) else {
        return Ok(None);
    };
    let pid = fields
        .iter()
        .find(|(k, _)| k == "program_pid")
        .and_then(|(_, v)| v.parse::<u32>().ok());
    let Some(pid) = pid else {
        return Ok(None);
    };
    // The spyc knows what it runs: an upgrade in place keeps its pid, and so
    // the start time below. Asked of every session's spyc, so that one out
    // of reach, or that doesn't answer, is waited for whatever it runs from.
    let answer = match crate::mcp::ask_behind(pid) {
        Ok(answer) => answer,
        Err(e) => match out_of_reach(&e, socket, pid) {
            Some(how) => after_restart(socket, pid, how)?,
            None => None,
        },
    };
    let Ok(here) = crate::paths::installed_spyc() else {
        return Ok(None);
    };
    let behind = answer.filter(|a| a.replaced && same_file(&a.runs_from, &here));
    Ok(behind.map(|a| offer::Offer::of(pid, here, a.version)))
}

/// Whether `answered`, the path a session's spyc says it runs from, and
/// `here`, this spyc's, are one file now: one device and inode, each path's
/// links followed. Not their text: a link and the file it names are one
/// install, and two paths that show alike can be two. Neither is run.
fn same_file(answered: &Path, here: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (std::fs::metadata(answered), std::fs::metadata(here)) {
        (Ok(a), Ok(h)) => (a.dev(), a.ino()) == (h.dev(), h.ino()),
        _ => false,
    }
}

/// Have the session's spyc `:upgrade`, and wait for the new one before the
/// terminal attaches, so no key is typed into a spyc as it restarts. The spyc
/// answers first (H7): a refusal, with why, is this function's error, and the
/// caller attaches at once. Once it has said it is upgrading, the old spyc
/// removes its MCP socket before its `exec` and the new one makes it again: a
/// socket newer than the one there now, taking a connection, is the new spyc.
/// The wait for it decides nothing: a spyc that died ends it by its jar at
/// `session`, and the terminal attaches to find the session's end; it goes on
/// while the spyc says it is between its images ([`Wait`]), and when it
/// runs out with the jar running the spyc still, the terminal doesn't attach
/// ([`BetweenImages`]). `answer_wait` bounds the wait for the answer itself. A spyc that can't
/// be reached at its socket, or whose listener went before the request was
/// sent, while its jar at `session` runs it, which may be restarting, is no
/// refusal either ([`BetweenImages`]).
fn upgrade_first(
    name: &str,
    pid: u32,
    token: &[u8],
    answer_wait: Duration,
    session: &Path,
) -> anyhow::Result<()> {
    let socket =
        crate::mcp::socket_path_for(pid).context("no state directory for spyc's socket")?;
    let made = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.ino(), m.ctime(), m.ctime_nsec()))
    };
    let before = made(&socket);
    crate::mcp::ask_upgrade(pid, token, answer_wait).map_err(|e| {
        if between_images(&e, session, pid) {
            e.context(BetweenImages)
        } else {
            e
        }
    })?;
    let mut wait = Wait::start();
    loop {
        let now = made(&socket);
        if now.is_some()
            && now != before
            && std::os::unix::net::UnixStream::connect(&socket).is_ok()
        {
            return Ok(());
        }
        if !spyc_runs(session, pid) {
            return Ok(());
        }
        if !wait.goes_on(pid) {
            return Err(anyhow::anyhow!(
                "{name}'s spyc accepted the upgrade, and the new one hasn't shown yet"
            )
            .context(BetweenImages));
        }
        std::thread::sleep(TAKEOVER_POLL);
    }
}

/// An upgrade asked of a session's spyc that can't be reached at its MCP
/// socket while its jar still runs it, or accepted by one whose new image
/// hasn't shown within the wait (#1991). No refusal: it may be upgrading.
/// Context on [`upgrade_first`]'s error, found with `downcast_ref`.
#[derive(Debug)]
struct BetweenImages;

impl std::fmt::Display for BetweenImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("its spyc can't be reached at its MCP socket, and may be restarting")
    }
}

/// What `spyc attach` does once it has asked the session's spyc to upgrade,
/// `asked` being [`upgrade_first`]'s outcome: `Ok` attaches, and an error
/// ends `spyc attach` unattached, saying why.
fn attach_after_asking(name: &str, asked: anyhow::Result<()>) -> anyhow::Result<()> {
    match asked {
        Ok(()) => Ok(()),
        // A clock bounds the wait and decides nothing: with no answer, the
        // session's spyc may be upgrading, and a terminal attached now would
        // type into it as it restarts (#1492). So with none to give, out of
        // reach at its socket while its jar runs it (#1991).
        Err(e)
            if e.downcast_ref::<crate::mcp::NoAnswer>().is_some()
                || e.downcast_ref::<BetweenImages>().is_some() =>
        {
            Err(anyhow::anyhow!(
                "{e:#}; {name} may be upgrading, so this terminal hasn't attached: \
                 `spyc attach {name}` again in a moment"
            ))
        }
        // A refusal is said, and the terminal attaches to the session as it is.
        Err(e) => {
            eprintln!("spyc: {name} isn't upgrading: {e:#}; attaching as it is");
            Ok(())
        }
    }
}

/// Ask `question` on `output` and read the answer from `input`: yes unless
/// it starts with `n`.
fn agrees(
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<bool> {
    write!(output, "{question}")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(!line.trim_start().to_ascii_lowercase().starts_with('n'))
}

/// This user's sessions whose own jars run, by name: none from a sessions
/// directory this user can't trust.
pub fn running_here() -> Vec<Running> {
    running(&this_users_sessions())
}

/// The sessions whose own jars run in `sessions`, by name: none from a
/// directory this user can't trust ([`running_in`] says why).
pub fn running(sessions: &Path) -> Vec<Running> {
    running_in(sessions).unwrap_or_default()
}

/// [`running`], or why `sessions` fails the ownership check
/// (`place::sockets_in`).
pub fn running_in(sessions: &Path) -> anyhow::Result<Vec<Running>> {
    let mut found: Vec<Running> = super::place::sockets_in(sessions)?
        .into_iter()
        .filter_map(|socket| {
            let address = address_of(&socket)?;
            if socket_state(&socket) != SocketState::Live || ended(&socket) {
                return None;
            }
            Some(Running {
                client: client_of(&socket).ok().flatten(),
                name: super::session::shown_name(&socket).unwrap_or_else(|| address.clone()),
                address,
                socket,
            })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// Whether the jar at `socket` holds only its program's exit: a session's jar
/// keeps that a while for an owner, once its spyc has quit.
pub(super) fn ended(socket: &Path) -> bool {
    super::place::describe(socket).is_ok_and(|fields| fields.iter().any(|(k, _)| k == "exit"))
}

/// Whether a session other than the one at `own` (an address) runs in
/// `sessions` going by `name` or at that address. Reads no jar, so a jar
/// that holds only its spyc's exit still counts.
pub fn named_elsewhere(sessions: &Path, name: &str, own: Option<&str>) -> bool {
    super::place::sockets_in(sessions)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|socket| Some((address_of(&socket)?, socket)))
        .filter(|(address, _)| Some(address.as_str()) != own)
        .filter(|(_, socket)| socket_state(socket) == SocketState::Live)
        .any(|(address, socket)| {
            address == name || super::session::shown_name(&socket).as_deref() == Some(name)
        })
}

/// Whether `running` is the session `name` means: the name it goes by or its
/// address, as typed or as `:name` would spell it.
fn answers_to(running: &Running, name: &str) -> bool {
    let spelled = crate::state::session_names::normalize(name);
    [Some(name), spelled.as_deref()]
        .into_iter()
        .flatten()
        .any(|n| running.name == n || running.address == n)
}

/// The address of the session a socket in the sessions directory holds: its
/// file's name.
fn address_of(socket: &Path) -> Option<String> {
    if socket.extension()? != "sock" {
        return None;
    }
    socket.file_stem()?.to_str().map(String::from)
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

/// When a process started: in epoch seconds, and exactly (#1708).
type Identity = (u64, crate::proc_group::Exact);

/// When process `pid` started, in epoch seconds and exactly: two reads
/// name one process only when they are equal, so a pid reused within the
/// same second is told apart. It names a process and doesn't say whether a
/// spyc runs, which [`gone`] does: so a spyc whose first thread has ended is
/// still named, by [`session_spyc`] and to the takeover that ends a client.
fn identity(pid: u32) -> Option<Identity> {
    let read = crate::proc_group::read_of(pid);
    match read.start {
        crate::proc_group::Start::At(secs) => Some((secs, read.exact)),
        crate::proc_group::Start::Gone | crate::proc_group::Start::Unreadable => None,
    }
}

/// The pid of the client attached to the jar at `socket`, as it describes it.
fn client_of(socket: &Path) -> anyhow::Result<Option<i32>> {
    let fields = super::place::describe(socket)?;
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    Ok((field("owner") == Some("connected"))
        .then(|| field("owner_pid")?.parse().ok())
        .flatten())
}

/// Which of `running` `name` means: `Ok(None)` when there are several and
/// no name, for the user to choose; an error says what there is instead, and
/// where a session of that name saved elsewhere last ran.
pub fn choose<'a>(
    running: &'a [Running],
    name: Option<&str>,
) -> Result<Option<&'a Running>, String> {
    let names = || {
        running
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match (name, running) {
        (Some(name), _) => match running.iter().find(|r| answers_to(r, name)) {
            Some(one) => Ok(Some(one)),
            None if let Some(saved) = saved_elsewhere(name) => Err(format!(
                "no session named {name} runs in the background here: it was {saved}, where it \
                 last ran"
            )),
            None if running.is_empty() => {
                Err(format!("no session named {name} runs in the background"))
            }
            None => Err(format!(
                "no session named {name} runs in the background; these do: {}",
                names()
            )),
        },
        (None, []) => Err("no session runs in the background".into()),
        (None, [one]) => Ok(Some(one)),
        (None, _) => Ok(None),
    }
}

/// [`way_on::no_token`], of `session`.
pub(super) fn no_token(command: &str, session: &Running) -> String {
    let pid = super::shutdown::program_pid(&session.socket);
    way_on::no_token(command, &session.name, pid)
}

/// `why` no session was chosen for the name `asked` and what to do: what
/// brings that session back, when it is saved here (#2542); else, when none
/// runs in a jar of its own, the saved sessions `spyc -r` brings back with
/// their programs still running (#1846), as `restorable` names them, since a
/// spyc that wasn't in a jar of its own, gone with its terminal, left its
/// tabs' jars running; with none, a session to restore or start (#2286).
fn or_restore(
    why: String,
    running: &[Running],
    asked: Option<&str>,
    restorable: impl Fn(&[Manifest]) -> Vec<String>,
) -> String {
    let saved = crate::state::sessions::load_manifests();
    if let Some(way_on) = asked.and_then(|a| way_on::of_asked(&saved, a, &restorable)) {
        return format!("{why}; {way_on}");
    }
    if !running.is_empty() {
        return why;
    }
    let way_on = restore_hint(&restorable(&saved))
        .unwrap_or_else(|| way_on::said(way_on::to_restore(&saved, asked).as_deref()));
    format!("{why}; {way_on}")
}

/// The names of the saved sessions in `manifests` that no spyc runs while a
/// tab's or task's jar, its token kept here, says its program still runs and
/// no spyc owns it: a jar lingers a while with its program's exit, one that
/// doesn't answer says nothing, and one another spyc took back stays with it
/// (`spyc -r` leaves its tab detached), so none of them counts.
fn restorable(manifests: &[Manifest]) -> Vec<String> {
    let mut names = holding(manifests.iter(), Manifest::running, |socket| {
        jar_said(socket).is_some_and(|fields| runs_unowned(&fields))
    });
    names.sort();
    names.dedup();
    names
}

/// What `spyc attach` says as the session `name` it was attached to ends
/// with no quit of its own, a crash or a panic, and `spyc shutdown` once it has
/// ended: that `spyc -r` brings back what its tabs still run.
pub(super) fn ended_hint(name: &str) -> Option<String> {
    ended_hint_in(&crate::state::sessions::load_manifests(), name)
}

/// Whether a jar the saved session `name` lists, that no spyc runs, may still
/// run its program and doesn't say, so [`ended_hint`] can't: one that is
/// stopped, or about to end.
pub(super) fn cant_tell(name: &str) -> bool {
    let saved = crate::state::sessions::load_manifests();
    let named = saved.iter().filter(|m| m.name == name);
    let silent = |socket: &Path| {
        super::token_known(None, socket) && way_on::may_run(socket) && jar_said(socket).is_none()
    };
    !holding(named, Manifest::running, silent).is_empty()
}

/// [`ended_hint`], the saved sessions `manifests`.
pub fn ended_hint_in(manifests: &[Manifest], name: &str) -> Option<String> {
    restore_hint(&left_running(manifests, name, Manifest::running, jar_said))
}

/// The saved session `name` in `manifests`, when no spyc runs it (`running`)
/// while a tab's or task's jar says (`said`) its program still runs. Its jars
/// may not yet have heard their owner go, so one that names it still counts.
fn left_running(
    manifests: &[Manifest],
    name: &str,
    running: impl Fn(&Manifest) -> bool,
    said: impl Fn(&Path) -> Option<Fields>,
) -> Vec<String> {
    let named = manifests.iter().filter(|m| m.name == name);
    holding(named, running, |socket| {
        said(socket).is_some_and(|fields| runs_on(&fields))
    })
}

/// A jar's description, as `describe` gives it.
type Fields = Vec<(String, String)>;

/// What the jar at `socket` says of itself, when this spyc keeps its token
/// and it answers.
fn jar_said(socket: &Path) -> Option<Fields> {
    super::token_known(None, socket)
        .then(|| super::place::describe(socket).ok())
        .flatten()
}

/// The names of `manifests` that no spyc runs (`running`) while a tab's or
/// task's jar `runs`.
fn holding<'a>(
    manifests: impl Iterator<Item = &'a Manifest>,
    running: impl Fn(&Manifest) -> bool,
    runs: impl Fn(&Path) -> bool,
) -> Vec<String> {
    manifests
        .filter(|m| !running(m))
        .filter(|m| {
            let tabs = m
                .projects
                .iter()
                .flat_map(|p| &p.tabs)
                .filter_map(|t| t.jar_socket.as_deref());
            let tasks = m.tasks.iter().map(|t| t.jar_socket.as_path());
            tabs.chain(tasks).any(&runs)
        })
        .map(|m| m.name.clone())
        .collect()
}

/// Whether a jar that says `fields` runs its program: it holds no exit.
fn runs_on(fields: &[(String, String)]) -> bool {
    !fields.iter().any(|(k, _)| k == "exit")
}

/// Whether a jar that says `fields` runs its program with no spyc owning
/// it: it holds no exit, and has no owner connected.
fn runs_unowned(fields: &[(String, String)]) -> bool {
    runs_on(fields) && !fields.iter().any(|(k, v)| k == "owner" && v == "connected")
}

/// What `spyc attach` adds for the saved sessions `names` (one unnamed is
/// empty): nothing when there are none.
fn restore_hint(names: &[String]) -> Option<String> {
    let named: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| !n.is_empty())
        .collect();
    let hint = match (names.len(), named.as_slice()) {
        (0, _) => return None,
        (1, [one]) => {
            format!("the saved session {one} still has programs running: `spyc -r` brings it back")
        }
        (1, _) => "a saved session still has programs running: `spyc -r` brings it back".into(),
        (_, []) => "saved sessions still have programs running: `spyc -r` brings one back".into(),
        (_, named) => format!(
            "the saved sessions {} still have programs running: `spyc -r` brings one back",
            named.join(", ")
        ),
    };
    Some(hint)
}

/// Where the newest session saved under `name` was saved, when it was on
/// another machine (#1848).
fn saved_elsewhere(name: &str) -> Option<String> {
    crate::state::sessions::load_manifests()
        .into_iter()
        .filter(|m| m.name == name)
        .max_by_key(|m| m.epoch_secs)?
        .saved_where()
}

/// List `running` on `output`, ask `question`, and read which one from
/// `input`: its number or its name.
pub fn ask<'a>(
    running: &'a [Running],
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<&'a Running> {
    for (i, r) in running.iter().enumerate() {
        let attached = if r.client.is_some() {
            "  (attached elsewhere)"
        } else {
            ""
        };
        let was = if r.name == r.address {
            String::new()
        } else {
            format!(" ({})", r.address)
        };
        writeln!(output, "{:>3}  {}{was}{attached}", i + 1, r.name)?;
    }
    write!(output, "{question}")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    let answer = line.trim();
    answer
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| running.get(i))
        .or_else(|| running.iter().find(|r| answers_to(r, answer)))
        .with_context(|| format!("{answer:?} is none of them"))
}

/// End the client attached to `session` now, if one is, and wait until its
/// jar has let it go. A client still attached [`TERM_GRACE`] after its
/// SIGTERM gets SIGKILL: the session is taken back from a client that doesn't
/// let go, never waited on (#2189).
fn take_over(session: &Running) -> anyhow::Result<()> {
    use rustix::process::Signal;
    let Some((pid, started)) = attached_now(session)? else {
        return Ok(());
    };
    eprintln!(
        "spyc: {} is attached elsewhere (pid {pid}); taking it over",
        session.name
    );
    signal_client(session, pid, started, Signal::TERM)?;
    let until = Instant::now() + TAKEOVER_WAIT;
    let mut kill_at = Some(Instant::now() + TERM_GRACE);
    loop {
        unless_over(session)?;
        match client_of(&session.socket) {
            Ok(Some(still)) if still == pid => {
                if kill_at.is_some_and(|at| Instant::now() >= at) {
                    kill_at = None;
                    eprintln!(
                        "spyc: the client attached to {} (pid {pid}) didn't end on SIGTERM; ending it",
                        session.name
                    );
                    signal_client(session, pid, started, Signal::KILL)?;
                }
            }
            Ok(Some(other)) => anyhow::bail!(
                "another terminal attached to {} meanwhile (pid {other}); `spyc attach` takes it over",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;

    /// A saved session `name` with one task, whose jar is at `/tmp/held.sock`.
    fn saved(name: &str) -> Manifest {
        let mut m = Manifest::one_project(1, 0, name, "/tmp", Vec::new());
        m.tasks.push(crate::state::sessions::SavedTask {
            title: "t".into(),
            cmd_display: "t".into(),
            jar_socket: PathBuf::from("/tmp/held.sock"),
        });
        m
    }

    /// What a jar says: `pairs` as its description.
    fn says(pairs: &[(&str, &str)]) -> Fields {
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    /// No session named.
    const NONE: [String; 0] = [];

    /// #1875: as an attached session's spyc crashes, its jars may still name
    /// it as their owner, not having heard it go: the hint counts a jar whose
    /// program runs, owned or not, and none that holds its program's exit.
    #[test]
    fn a_crashed_sessions_hint_counts_a_jar_that_still_names_its_owner() {
        let manifests = [saved("ANISE"), saved("CLOVE")];
        let ended_with = |fields: Option<Fields>| {
            left_running(&manifests, "ANISE", |_| false, move |_| fields.clone())
        };
        assert_eq!(
            ended_with(Some(says(&[("owner", "connected")]))),
            ["ANISE"],
            "a jar still owned by the crashed spyc isn't counted"
        );
        assert_eq!(ended_with(Some(says(&[("owner", "none")]))), ["ANISE"]);
        assert_eq!(
            ended_with(Some(says(&[("owner", "none"), ("exit", "0")]))),
            NONE
        );
        assert_eq!(
            ended_with(None),
            NONE,
            "a jar that doesn't answer is counted"
        );
    }

    /// #1875: a saved session a spyc runs is no session to bring back, whatever
    /// its jars say: neither the crash's hint nor the list `spyc attach` gives
    /// with no session running names it.
    #[test]
    fn a_session_a_spyc_runs_is_never_one_to_bring_back() {
        let manifests = [saved("ANISE")];
        let running = |runs: bool| {
            left_running(
                &manifests,
                "ANISE",
                move |_| runs,
                |_| Some(says(&[("owner", "none")])),
            )
        };
        assert_eq!(running(false), ["ANISE"], "premise: its jar runs on");
        assert_eq!(running(true), NONE, "a session a spyc runs is named");
    }

    /// The start_of refuter's m1: a live spyc whose start can't be read just
    /// now hasn't gone, so `spyc attach` keeps its session's token rather
    /// #1708: `take_over` signals the client only while its pid reads the
    /// identity the jar named, exactly: a process that took the pid within
    /// the same second reads another exact start and isn't signalled.
    #[test]
    fn a_client_whose_exact_start_differs_isnt_the_one_named() {
        let me = std::process::id();
        let (secs, exact) = identity(me).expect("premise: this process's start reads");
        assert_eq!(identity(me), Some((secs, exact)), "the same process");
        let later = crate::proc_group::Exact {
            start_ticks: exact.start_ticks.map(|t| t + 1),
            start_us: exact.start_us.map(|us| us + 1),
            ..exact
        };
        assert_ne!(
            identity(me),
            Some((secs, later)),
            "a later process, same second"
        );
    }

    /// than forget it.
    #[test]
    fn a_live_spyc_whose_start_cant_be_read_isnt_gone() {
        let me = std::process::id();
        let started =
            crate::proc_group::started_epoch_secs(me).expect("premise: this process's start reads");
        crate::proc_group::READ_FAILS.set(Some(rustix::io::Errno::AGAIN.raw_os_error()));
        let judged = gone((me, started, crate::proc_group::Exact::NONE));
        crate::proc_group::READ_FAILS.set(None);
        assert!(
            !judged,
            "a live spyc read as gone: its session's token forgotten"
        );
    }

    /// A session's spyc whose first thread has ended has gone, whatever other
    /// thread of it can't end yet: `spyc attach` says how to bring it back.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_spyc_whose_first_thread_has_ended_is_gone() {
        let mut spyc = crate::proc_group::zombie_tests::FirstThreadEnded::start();
        let judged = gone((spyc.pid, spyc.started, spyc.exact));
        assert!(
            spyc.runs(),
            "premise: its other thread ran as it was judged"
        );
        assert!(judged, "a spyc that has gone was taken to run its session");
    }

    /// The refuter's finding on D3's fix: a session whose jar ended while
    /// `spyc attach` asked which to take says so, rather than that it can't
    /// tell which terminal is attached.
    #[test]
    fn a_takeover_of_a_session_that_ended_meanwhile_says_it_ended() {
        let dir = tempfile::tempdir().unwrap();
        let gone = Running {
            name: "GONE".into(),
            address: "GONE".into(),
            socket: dir.path().join("GONE.sock"),
            client: None,
        };
        let said = take_over(&gone).map_err(|e| format!("{e:#}"));
        let said = said.expect_err("a takeover of a session that ended");
        assert!(said.contains("GONE ended"), "{said}");
    }

    /// A critical kind version 1 doesn't know, from a later session jar.
    const LATER_KIND: u8 = 251;

    /// A later session jar, `LATER`, in a private directory: it answers its
    /// first lookups with `first`, one each, then sends [`LATER_KIND`] to each
    /// lookup after, which it counts. It ends with its test.
    struct LaterSession {
        running: Running,
        met: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        jar: Option<std::thread::JoinHandle<()>>,
        _dir: tempfile::TempDir,
    }

    impl LaterSession {
        fn start(first: Vec<Vec<(String, String)>>) -> Self {
            use spyc_jar::proto::{self, Msg};
            use std::io::Write as _;
            use std::os::unix::fs::PermissionsExt as _;
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
            let dir = tempfile::tempdir().unwrap();
            let sessions = dir.path().join("s");
            std::fs::create_dir(&sessions).unwrap();
            for private in [dir.path(), sessions.as_path()] {
                std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let socket = sessions.join("LATER.sock");
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let met = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let (counted, stopped) = (Arc::clone(&met), Arc::clone(&stop));
            let jar = std::thread::spawn(move || {
                let mut first = first.into_iter();
                for conn in listener.incoming() {
                    if stopped.load(SeqCst) {
                        return;
                    }
                    let Ok(mut conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                    let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                        continue;
                    };
                    let welcome = Msg::Welcome {
                        version: proto::VERSION,
                        child_pid: 0,
                        head: 0,
                        base: 0,
                        rows: 24,
                        cols: 80,
                    };
                    if proto::write_msg(&mut conn, &welcome).is_err()
                        || !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe)))
                    {
                        continue;
                    }
                    if let Some(fields) = first.next() {
                        let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
                        continue;
                    }
                    counted.fetch_add(1, SeqCst);
                    let _ = conn.write_all(&[0, 0, 0, 2, LATER_KIND, proto::CRITICAL]);
                    while let Ok(Some(_)) = proto::read_msg(&mut conn) {}
                }
            });
            Self {
                running: Running {
                    name: "LATER".into(),
                    address: "LATER".into(),
                    socket,
                    client: None,
                },
                met,
                stop,
                jar: Some(jar),
                _dir: dir,
            }
        }

        /// The lookups that met the kind.
        fn met(&self) -> usize {
            self.met.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for LaterSession {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = std::os::unix::net::UnixStream::connect(&self.running.socket);
            if let Some(jar) = self.jar.take() {
                let _ = jar.join();
            }
        }
    }

    /// Whether `said`, a takeover's end, names the kind, and the jar met it
    /// on at most one lookup after the first: the verdict, or why not.
    fn stopped_naming_it(said: &anyhow::Result<()>, met: usize) -> Result<(), String> {
        let said = match said {
            Ok(()) => return Err(format!("the takeover went on ({met} lookups met the kind)")),
            Err(e) => format!("{e:#}"),
        };
        if met == 0 {
            return Err(format!("premise: no lookup met the kind: {said}"));
        }
        if !said.contains(&format!("kind {LATER_KIND}")) {
            return Err(format!(
                "the takeover doesn't name the kind it met: {said} ({met} lookups met it)"
            ));
        }
        if met > 2 {
            return Err(format!(
                "the takeover looked the jar up again after meeting the kind: {met} lookups met \
                 it; {said}"
            ));
        }
        Ok(())
    }

    /// #1790's rule at `spyc attach`'s takeover: a session jar that sends a
    /// critical kind version 1 doesn't know to each lookup of who is attached
    /// ends the takeover at the first, its error naming the kind, and isn't
    /// looked up again on a timer.
    #[test]
    fn a_takeover_whose_lookups_meet_an_unknown_critical_kind_stops_naming_it() {
        let later = LaterSession::start(Vec::new());
        let said = take_over(&later.running);
        stopped_naming_it(&said, later.met()).unwrap_or_else(|why| panic!("{why}"));
    }

    /// The same once the takeover has signalled the client attached: its
    /// wait for the jar to let that client go ends at the first lookup that
    /// meets the kind, naming it.
    #[test]
    fn a_takeovers_wait_for_the_client_to_go_stops_at_an_unknown_critical_kind() {
        let mut client = std::process::Command::new("sleep")
            .arg("60")
            .fork_spawn()
            .expect("a stand-in for the attached client");
        let attached = vec![
            ("owner".to_string(), "connected".to_string()),
            ("owner_pid".to_string(), client.id().to_string()),
        ];
        // The takeover asks whether the session ended, then who is attached,
        // twice, before it signals that client.
        let later = LaterSession::start(vec![attached.clone(), attached.clone(), attached]);
        let said = take_over(&later.running);
        let met = later.met();
        let _ = client.kill();
        let _ = client.wait();
        stopped_naming_it(&said, met).unwrap_or_else(|why| panic!("{why}"));
    }

    /// The same when the takeover's second look at who is attached, the one
    /// that confirms the client it read, meets the kind: it stops there.
    #[test]
    fn a_takeovers_second_look_at_the_client_stops_at_an_unknown_critical_kind() {
        let mut client = std::process::Command::new("sleep")
            .arg("60")
            .fork_spawn()
            .expect("a stand-in for the attached client");
        let attached = vec![
            ("owner".to_string(), "connected".to_string()),
            ("owner_pid".to_string(), client.id().to_string()),
        ];
        // The takeover asks whether the session ended, then who is attached;
        // its second look at who is attached meets the kind.
        let later = LaterSession::start(vec![attached.clone(), attached]);
        let said = take_over(&later.running);
        let met = later.met();
        let _ = client.kill();
        let _ = client.wait();
        stopped_naming_it(&said, met).unwrap_or_else(|why| panic!("{why}"));
    }

    /// `state` as spyc makes its state directory, `0700`: `spyc attach`
    /// connects to a spyc's socket in no other (`state::private::connect`).
    fn made_private(state: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(state, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// A spyc's MCP socket at `<state>/mcp-<pid>.sock` that answers the one
    /// request it gets with `error`, and a notification with nothing.
    fn spyc_answering(state: &Path, pid: u32, error: serde_json::Value) {
        spyc_replying(state, pid, "error", error);
    }

    /// A spyc's MCP socket that accepts the one upgrade asked of it, and
    /// stays as it is.
    fn spyc_accepting(state: &Path, pid: u32) {
        spyc_replying(
            state,
            pid,
            "result",
            serde_json::json!({ "upgrading": true }),
        );
    }

    /// A spyc's MCP socket at `<state>/mcp-<pid>.sock` that answers the one
    /// request it gets with `value` as its `field`, `result` or `error`.
    fn spyc_replying(state: &Path, pid: u32, field: &'static str, value: serde_json::Value) {
        use std::io::Read;
        made_private(state);
        let listener =
            std::os::unix::net::UnixListener::bind(state.join(format!("mcp-{pid}.sock"))).unwrap();
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !String::from_utf8_lossy(&got).contains('}') {
                match conn.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&got).into_owned();
            if !text.contains("\"id\"") {
                return;
            }
            let mut body = serde_json::json!({ "jsonrpc": "2.0", "id": 1 });
            body[field] = value;
            let body = body.to_string();
            let _ = write!(conn, "Content-Length: {}\r\n\r\n{body}", body.len());
            // Held open, as a spyc's socket is, until the client goes.
            let _ = conn.read(&mut buf);
        });
    }

    /// A session whose socket file a cleaner removed, its jar holding its
    /// lock, has not ended: `spyc attach` keeps its token (the refuter on
    /// E7, against SPYC-TRAP jar-gone-on-evidence). The lock is held by a
    /// process of the test's own, as a jar holds it.
    #[test]
    fn a_session_whose_socket_file_went_but_whose_lock_is_held_has_not_ended() {
        let dir = super::super::test_dir::TestDir::new("al");
        let socket = dir.path().join("HELD_TEST.sock");
        let lock = spyc_jar::lock::path(&socket);
        let mut holder = std::process::Command::new("python3")
            .args([
                "-I",
                "-c",
                "import fcntl, sys\nf = open(sys.argv[1], 'w')\nfcntl.lockf(f, fcntl.LOCK_EX)\n\
                 print('held', flush=True)\nsys.stdin.read()",
            ])
            .arg(&lock)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .unwrap();
        let mut said = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(holder.stdout.take().unwrap()),
            &mut said,
        )
        .unwrap();
        assert_eq!(said.trim(), "held", "premise: the lock is held");
        let ended = session_ended(&socket);
        let _ = holder.kill();
        let _ = holder.wait();
        assert!(!ended, "a session whose lock is held was taken for ended");
    }

    /// H7: a session's spyc that refuses the upgrade says why, and
    /// `spyc attach` hears it at once, rather than waiting out its wait and
    /// saying the upgrade is late.
    #[test]
    fn a_refused_upgrade_is_heard_from_the_session_spyc() {
        let dir = super::super::test_dir::TestDir::new("au");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_001;
            spyc_answering(
                dir.path(),
                pid,
                serde_json::json!({ "code": -32000, "message": "it won't upgrade: no newer spyc is installed" }),
            );
            let heard = upgrade_first(
                "CUMIN_TEST",
                pid,
                b"tok",
                crate::mcp::UPGRADE_ANSWER_WAIT,
                Path::new(NO_JAR),
            );
            let heard = heard.map_err(|e| format!("{e:#}"));
            assert!(
                heard
                    .as_ref()
                    .is_err_and(|why| why.contains("no newer spyc")),
                "the refusal wasn't heard: {heard:?}"
            );
        });
    }

    /// A session's spyc that doesn't know the request answers "method not
    /// found", and `spyc attach` says that.
    #[test]
    fn an_upgrade_a_spyc_doesnt_know_is_reported_as_such() {
        let dir = super::super::test_dir::TestDir::new("au");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_002;
            spyc_answering(
                dir.path(),
                pid,
                serde_json::json!({ "code": -32601, "message": "Method not found: spyc/upgrade" }),
            );
            let heard = upgrade_first(
                "CUMIN_TEST",
                pid,
                b"tok",
                crate::mcp::UPGRADE_ANSWER_WAIT,
                Path::new(NO_JAR),
            )
            .map_err(|e| format!("{e:#}"));
            assert!(
                heard.as_ref().is_err_and(|why| why.contains("predates")),
                "an old spyc's silence taken for an upgrade: {heard:?}"
            );
        });
    }

    /// A refusal still attaches: `spyc attach` says why, and goes on.
    #[test]
    fn a_refused_upgrade_still_attaches() {
        let dir = super::super::test_dir::TestDir::new("ar");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_003;
            spyc_answering(
                dir.path(),
                pid,
                serde_json::json!({ "code": -32000, "message": "it won't upgrade: a tab runs outside a jar" }),
            );
            // Its jar says it runs: a refusal is heard as one all the same.
            let jar = jar_running(pid);
            let asked = upgrade_first(
                "CUMIN_TEST",
                pid,
                b"tok",
                crate::mcp::UPGRADE_ANSWER_WAIT,
                &jar.running.socket,
            );
            let next = attach_after_asking("CUMIN_TEST", asked).map_err(|e| format!("{e:#}"));
            assert!(next.is_ok(), "a refusal ended `spyc attach`: {next:?}");
        });
    }

    /// A spyc's MCP socket at `<state>/mcp-<pid>.sock` that reads the one
    /// request it gets and never answers it, holding the connection open
    /// until the client goes.
    fn spyc_silent(state: &Path, pid: u32) {
        use std::io::Read;
        made_private(state);
        let listener =
            std::os::unix::net::UnixListener::bind(state.join(format!("mcp-{pid}.sock"))).unwrap();
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            while matches!(conn.read(&mut buf), Ok(n) if n > 0) {}
        });
    }

    /// #1492: a session's spyc that doesn't answer the upgrade in time may be
    /// upgrading all the same. `spyc attach` says it got no answer and what
    /// to do next, and doesn't attach.
    #[test]
    fn no_answer_to_the_upgrade_is_said_and_nothing_attaches() {
        let dir = super::super::test_dir::TestDir::new("an");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_004;
            spyc_silent(dir.path(), pid);
            let asked = upgrade_first(
                "CUMIN_TEST",
                pid,
                b"tok",
                Duration::from_millis(300),
                Path::new(NO_JAR),
            );
            let next = attach_after_asking("CUMIN_TEST", asked).map_err(|e| format!("{e:#}"));
            let said = next
                .as_ref()
                .expect_err("`spyc attach` attached with no answer to its upgrade");
            assert!(
                said.contains("no answer")
                    && said.contains("may be upgrading")
                    && said.contains("spyc attach CUMIN_TEST"),
                "what `spyc attach` said: {said}"
            );
        });
    }

    /// #1492: a session's spyc whose loop didn't answer the upgrade within
    /// the socket thread's wait answers with -32001, and its loop may yet
    /// upgrade: `spyc attach` takes that for no answer and doesn't attach.
    #[test]
    fn a_loop_that_didnt_answer_the_upgrade_in_time_attaches_nothing() {
        let dir = super::super::test_dir::TestDir::new("aq");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_005;
            spyc_answering(
                dir.path(),
                pid,
                serde_json::json!({ "code": -32001, "message": "spyc's loop didn't answer spyc/upgrade in time" }),
            );
            let asked = upgrade_first(
                "CUMIN_TEST",
                pid,
                b"tok",
                crate::mcp::UPGRADE_ANSWER_WAIT,
                Path::new(NO_JAR),
            );
            let next = attach_after_asking("CUMIN_TEST", asked).map_err(|e| format!("{e:#}"));
            let said = next
                .as_ref()
                .expect_err("`spyc attach` attached though the loop may yet upgrade");
            assert!(
                said.contains("may be upgrading") && said.contains("spyc attach CUMIN_TEST"),
                "what `spyc attach` said: {said}"
            );
        });
    }

    /// A session jar's socket where no jar is.
    const NO_JAR: &str = "/nonexistent/spyc-test/NONE.sock";

    /// What a session's jar describes while it runs the spyc `pid`.
    fn runs(pid: u32) -> Vec<(String, String)> {
        vec![("program_pid".to_string(), pid.to_string())]
    }

    /// A session jar that says it runs the spyc `pid`, to each lookup a test
    /// makes.
    fn jar_running(pid: u32) -> LaterSession {
        LaterSession::start(vec![runs(pid); 16])
    }

    /// #1991: an upgrade asked of a session's spyc between images, its MCP
    /// socket gone (or its file left with nothing listening) while its jar
    /// still runs it, is no refusal: `spyc attach` says it may be upgrading
    /// and doesn't attach.
    #[test]
    fn an_upgrade_asked_of_a_spyc_between_images_attaches_nothing() {
        for stale in [false, true] {
            let dir = super::super::test_dir::TestDir::new("ab");
            crate::state::with_state_root(dir.path(), || {
                made_private(dir.path());
                let pid = 999_006;
                if stale {
                    drop(
                        std::os::unix::net::UnixListener::bind(
                            dir.path().join(format!("mcp-{pid}.sock")),
                        )
                        .unwrap(),
                    );
                }
                let jar = jar_running(pid);
                let asked = upgrade_first(
                    "CUMIN_TEST",
                    pid,
                    b"tok",
                    crate::mcp::UPGRADE_ANSWER_WAIT,
                    &jar.running.socket,
                );
                let next = attach_after_asking("CUMIN_TEST", asked).map_err(|e| format!("{e:#}"));
                let Err(said) = next.as_ref() else {
                    panic!(
                        "`spyc attach` attached to a spyc between images (stale socket file: \
                         {stale})"
                    );
                };
                assert!(
                    said.contains("can't be reached at its MCP socket")
                        && said.contains("may be upgrading")
                        && said.contains("spyc attach CUMIN_TEST"),
                    "what `spyc attach` said: {said}"
                );
            });
        }
    }

    /// #1991: a session whose spyc died has no socket either, but its jar
    /// holds its exit, names another program, or has gone: that is no
    /// restart, and `spyc attach` attaches, to find the session ended.
    #[test]
    fn an_upgrade_asked_of_a_spyc_that_died_isnt_taken_for_a_restart() {
        let pid = 999_007;
        let mut exited = runs(pid);
        exited.push(("exit".to_string(), "137".to_string()));
        let jars = [
            Some(LaterSession::start(vec![exited; 16])),
            Some(LaterSession::start(vec![runs(pid + 1); 16])),
            None,
        ];
        for jar in &jars {
            let dir = super::super::test_dir::TestDir::new("ad");
            crate::state::with_state_root(dir.path(), || {
                made_private(dir.path());
                let socket = jar
                    .as_ref()
                    .map_or_else(|| PathBuf::from(NO_JAR), |j| j.running.socket.clone());
                let asked = upgrade_first(
                    "CUMIN_TEST",
                    pid,
                    b"tok",
                    crate::mcp::UPGRADE_ANSWER_WAIT,
                    &socket,
                );
                let next = attach_after_asking("CUMIN_TEST", asked).map_err(|e| format!("{e:#}"));
                assert!(
                    next.is_ok(),
                    "a spyc that died was taken for one between images (its jar at {}): {next:?}",
                    socket.display()
                );
            });
        }
    }

    /// #1991 (B3): a session's spyc whose socket thread took `spyc/behind`
    /// and whose loop didn't answer it (-32000, "spyc didn't answer") gave
    /// no answer, never the word of a spyc that predates the question: while
    /// its jar runs it, it is out of reach, and `spyc attach` waits for it;
    /// once its jar holds its exit, it isn't. A spyc that predates the
    /// question (-32601) still can't say.
    #[test]
    fn a_look_the_spycs_loop_doesnt_answer_is_no_answer() {
        let dir = super::super::test_dir::TestDir::new("aq");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_009;
            spyc_answering(
                dir.path(),
                pid,
                serde_json::json!({ "code": -32000, "message": "spyc didn't answer" }),
            );
            let asked = crate::mcp::ask_behind(pid);
            let Err(e) = asked.as_ref() else {
                panic!("a look the spyc's loop didn't answer was read as an answer: {asked:?}");
            };
            let jar = jar_running(pid);
            assert_eq!(
                out_of_reach(e, &jar.running.socket, pid),
                Some(OutOfReach::Unanswered),
                "{e:#}"
            );
            let mut exited = runs(pid);
            exited.push(("exit".to_string(), "137".to_string()));
            let dead = LaterSession::start(vec![exited; 16]);
            assert_eq!(
                out_of_reach(e, &dead.running.socket, pid),
                None,
                "a spyc that died was taken for one that doesn't answer: {e:#}"
            );
            let old = 999_010;
            spyc_answering(
                dir.path(),
                old,
                serde_json::json!({ "code": -32601, "message": "Method not found: spyc/behind" }),
            );
            let asked = crate::mcp::ask_behind(old).map_err(|e| format!("{e:#}"));
            assert!(
                matches!(asked, Ok(None)),
                "a spyc that predates the question was taken for one that doesn't answer: {asked:?}"
            );
        });
    }

    /// #1991 (B4): a look that failed in any way but no answer is out of
    /// reach while the jar runs the spyc, never a pass: a request whose send
    /// failed as its listener went (`EPIPE`, a reset), or that failed before
    /// it could be sent. An upgrade whose send failed so is no refusal.
    #[test]
    fn a_look_that_fails_in_any_way_is_no_pass() {
        use std::io::ErrorKind::{BrokenPipe, ConnectionReset};
        let pid = 999_011;
        let jar = jar_running(pid);
        let socket = &jar.running.socket;
        for kind in [BrokenPipe, ConnectionReset] {
            let e = anyhow::Error::new(std::io::Error::from(kind)).context("send spyc spyc/behind");
            assert_eq!(
                out_of_reach(&e, socket, pid),
                Some(OutOfReach::Unbound),
                "{e:#}"
            );
            assert!(
                between_images(&e, socket, pid),
                "an upgrade whose send failed was taken for a refusal: {e:#}"
            );
        }
        let unsent = anyhow::anyhow!("no state directory for spyc's socket");
        assert_eq!(
            out_of_reach(&unsent, socket, pid),
            Some(OutOfReach::Unbound),
            "{unsent:#}"
        );
    }

    /// #1991: a last look whose jar doesn't describe itself is no pass: the
    /// jar is asked again, and the attach ends once the wait runs out, rather
    /// than going on with no look at the spyc. A jar that answers names it.
    #[test]
    fn a_last_look_whose_jar_doesnt_describe_itself_is_no_pass() {
        let silent = LaterSession::start(Vec::new());
        let looked = jar_spyc(&silent.running.socket, Duration::from_millis(300))
            .map_err(|e| format!("{e:#}"));
        assert!(
            matches!(&looked, Err(said) if said.contains("jar still doesn't answer")),
            "a jar that didn't describe itself was read as a pass: {looked:?}"
        );
        let pid = 999_012;
        let jar = jar_running(pid);
        let looked =
            jar_spyc(&jar.running.socket, Duration::from_millis(300)).map_err(|e| format!("{e:#}"));
        assert_eq!(looked, Ok(Some(pid)));
    }

    /// #1991: a spyc that accepted the upgrade and died before its new image
    /// showed ends the wait by its jar, which holds its exit: `spyc attach`
    /// attaches, to find the session's end, rather than wait out its clock
    /// and say the session may be upgrading.
    #[test]
    fn an_accepted_upgrade_whose_spyc_died_ends_the_wait_by_its_jar() {
        let dir = super::super::test_dir::TestDir::new("ae");
        crate::state::with_state_root(dir.path(), || {
            let pid = 999_008;
            spyc_accepting(dir.path(), pid);
            let mut exited = runs(pid);
            exited.push(("exit".to_string(), "137".to_string()));
            let jar = LaterSession::start(vec![exited; 16]);
            let asked = upgrade_first(
                "CUMIN_TEST",
                pid,
                b"tok",
                crate::mcp::UPGRADE_ANSWER_WAIT,
                &jar.running.socket,
            );
            let next = attach_after_asking("CUMIN_TEST", asked).map_err(|e| format!("{e:#}"));
            assert!(
                next.is_ok(),
                "an upgrade accepted by a spyc that died kept the terminal out: {next:?}"
            );
        });
    }

    #[test]
    fn a_jar_runs_its_spyc_while_it_names_its_pid_and_holds_no_exit() {
        assert!(spyc_runs_by(&runs(42), 42));
        assert!(!spyc_runs_by(&runs(42), 43), "another program's pid");
        assert!(!spyc_runs_by(&[], 42), "no program named");
        let mut exited = runs(42);
        exited.push(("exit".to_string(), "0".to_string()));
        assert!(!spyc_runs_by(&exited, 42), "its exit held");
    }

    #[test]
    fn a_pane_or_a_jar_that_runs_says_this_shell_is_inside_spyc() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone.sock");
        assert!(inside_spyc(Some("pane-1".as_ref()), None).is_some());
        assert!(inside_spyc(Some("pane-1".as_ref()), Some(&gone)).is_some());
        assert_eq!(inside_spyc(Some("".as_ref()), None), None);
        assert_eq!(inside_spyc(None, Some(&gone)), None, "a jar long gone");
        assert_eq!(inside_spyc(None, Some(Path::new(""))), None);
        assert_eq!(inside_spyc(None, None), None);
    }

    fn session(name: &str, client: Option<i32>) -> Running {
        Running {
            name: name.into(),
            address: name.into(),
            socket: PathBuf::from(format!("/run/spyc/sessions/{name}.sock")),
            client,
        }
    }

    /// Session `address`, renamed `name`.
    fn renamed(address: &str, name: &str) -> Running {
        Running {
            name: name.into(),
            ..session(address, None)
        }
    }

    #[test]
    fn a_renamed_session_answers_to_its_name_and_its_address() {
        let running = [session("ANISE", None), renamed("CLOVE", "GENERAL_WORK")];
        assert_eq!(
            choose(&running, Some("GENERAL_WORK")),
            Ok(Some(&running[1]))
        );
        assert_eq!(
            choose(&running, Some("general work")),
            Ok(Some(&running[1]))
        );
        assert_eq!(choose(&running, Some("CLOVE")), Ok(Some(&running[1])));
        let err = choose(&running, Some("SAGE")).unwrap_err();
        assert!(err.contains("ANISE, GENERAL_WORK"), "{err}");
        let mut shown = Vec::new();
        let picked = ask(&running, "?", &mut &b"general_work\n"[..], &mut shown).unwrap();
        assert_eq!(picked.address, "CLOVE");
        let shown = String::from_utf8(shown).unwrap();
        assert!(shown.contains("  2  GENERAL_WORK (CLOVE)\n"), "{shown}");
    }

    #[test]
    fn a_name_is_taken_by_another_live_session_by_its_name_or_address() {
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), named_elsewhere_by_name_or_address);
    }

    fn named_elsewhere_by_name_or_address() {
        use std::os::unix::fs::DirBuilderExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("spyc").join("sessions");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        let live = |address: &str| {
            std::os::unix::net::UnixListener::bind(dir.join(format!("{address}.sock"))).unwrap()
        };
        let (_anise, _clove) = (live("ANISE"), live("CLOVE"));
        super::super::session::write_name(&dir.join("CLOVE.sock"), "GENERAL_WORK").unwrap();
        std::fs::write(dir.join("GONE.sock"), "").unwrap();
        let taken = |name: &str, own: Option<&str>| named_elsewhere(&dir, name, own);
        assert!(taken("GENERAL_WORK", Some("ANISE")));
        assert!(taken("ANISE", Some("CLOVE")));
        assert!(taken("CLOVE", Some("ANISE")), "a renamed session's address");
        assert!(!taken("GENERAL_WORK", Some("CLOVE")), "its own name");
        assert!(!taken("CLOVE", Some("CLOVE")), "its own address");
        assert!(!taken("GINGER", None));
        assert!(!taken("GONE", None), "a socket no jar answers at");
    }

    #[test]
    fn a_name_picks_its_session_and_an_unknown_one_lists_the_rest() {
        let running = [session("ANISE", None), session("CLOVE", Some(7))];
        assert_eq!(choose(&running, Some("CLOVE")), Ok(Some(&running[1])));
        let err = choose(&running, Some("SAGE")).unwrap_err();
        assert!(
            err.contains("SAGE") && err.contains("ANISE, CLOVE"),
            "{err}"
        );
        assert!(choose(&[], Some("SAGE")).unwrap_err().contains("SAGE"));
    }

    /// #1848: `spyc attach NAME` for a session saved elsewhere says the host
    /// it last ran on.
    #[test]
    fn a_session_saved_elsewhere_is_said_to_have_run_where_it_last_ran() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            crate::state::sessions::elsewhere::save(1, "ELSEWHERE_TEST", tmp.path());
            let err = choose(&[], Some("ELSEWHERE_TEST")).unwrap_err();
            assert!(
                err.contains(crate::state::sessions::elsewhere::HOST),
                "{err}"
            );
        });
    }

    /// #1848: what `spyc attach NAME` prints for a session saved elsewhere,
    /// all of it, shows the record's host name with its control and format
    /// characters escaped, and cut short.
    #[test]
    fn attach_shows_a_host_name_from_another_machines_record_escaped() {
        use crate::state::sessions::elsewhere;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let saved = elsewhere::save(1, "ELSEWHERE_TEST", tmp.path());
            elsewhere::set(&saved, "process_host", elsewhere::odd_host().into());
            let why = choose(&[], Some("ELSEWHERE_TEST")).unwrap_err();
            let said = or_restore(why, &[], Some("ELSEWHERE_TEST"), restorable);
            assert!(said.contains("another machine"), "premise: {said:?}");
            elsewhere::assert_shown_safely(&said, "spyc attach's error");
        });
    }

    /// #1848: `spyc attach NAME`'s error shows a host name with a tag
    /// character and U+FFF9 in it cleaned, all of it read as `run` writes it.
    #[test]
    fn attach_shows_a_host_name_from_another_machine_cleaned() {
        use crate::state::sessions::elsewhere;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let saved = elsewhere::save(1, "ELSEWHERE_TEST", tmp.path());
            elsewhere::set(&saved, "process_host", elsewhere::odd_text().into());
            let why = choose(&[], Some("ELSEWHERE_TEST")).unwrap_err();
            let said = or_restore(why, &[], Some("ELSEWHERE_TEST"), restorable);
            assert!(said.contains("another machine"), "premise: {said:?}");
            elsewhere::assert_shown_safely(&said, "spyc attach's error");
        });
    }

    #[test]
    fn no_name_takes_the_only_session_and_asks_among_several() {
        let one = [session("ANISE", None)];
        assert_eq!(choose(&one, None), Ok(Some(&one[0])));
        let two = [session("ANISE", None), session("CLOVE", None)];
        assert_eq!(choose(&two, None), Ok(None));
        assert!(choose(&[], None).is_err());
    }

    /// #1846: `spyc -r` is named only for a saved session it brings back,
    /// by its name when it has one.
    #[test]
    fn the_restore_hint_names_spyc_r_only_for_a_session_to_bring_back() {
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert_eq!(restore_hint(&[]), None);
        let one = restore_hint(&names(&["ANISE"])).unwrap();
        assert!(one.contains("ANISE") && one.contains("`spyc -r`"), "{one}");
        let unnamed = restore_hint(&names(&[""])).unwrap();
        assert!(unnamed.contains("`spyc -r`"), "{unnamed}");
        let two = restore_hint(&names(&["ANISE", "", "CLOVE"])).unwrap();
        assert!(
            two.contains("ANISE, CLOVE") && two.contains("`spyc -r` brings one back"),
            "{two}"
        );
    }

    /// The hint follows only when no session runs in a jar of its own: a
    /// name none of the running sessions answers to keeps its own message.
    /// With no session's programs still running, how to get one follows
    /// (#2286).
    #[test]
    fn the_restore_hint_follows_only_an_empty_list() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let saved = |_: &[Manifest]| vec!["CLOVE".to_string()];
            let running = [session("ANISE", None)];
            assert_eq!(or_restore("why".into(), &running, None, saved), "why");
            let none = or_restore("why".into(), &[], None, saved);
            assert!(
                none.starts_with("why; ") && none.contains("CLOVE"),
                "{none}"
            );
            let start = or_restore("why".into(), &[], None, |_| Vec::new());
            assert!(
                start.starts_with("why; `spyc` starts one") && !start.contains("spyc -r"),
                "{start}"
            );
        });
    }

    /// #2286: the session asked for by name is the one `spyc -r` is said to
    /// restore, not the newest.
    #[test]
    fn the_way_on_names_the_session_asked_for() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            for (id, name) in [(1, "CLOVE"), (2, "ANISE")] {
                let saved = Manifest::one_project(id, id, name, tmp.path(), Vec::new());
                crate::state::sessions::save_session(&saved).unwrap();
            }
            let said = |asked| or_restore("why".into(), &[], asked, |_| Vec::new());
            assert!(said(None).contains("the saved session ANISE"));
            let clove = said(Some("CLOVE"));
            assert!(clove.contains("the saved session CLOVE"), "{clove}");
        });
    }

    #[test]
    fn asking_takes_a_number_or_a_name() {
        let running = [session("ANISE", None), session("CLOVE", Some(7))];
        let mut shown = Vec::new();
        let picked = ask(&running, "Attach to which? ", &mut &b"2\n"[..], &mut shown).unwrap();
        assert_eq!(picked.name, "CLOVE");
        let shown = String::from_utf8(shown).unwrap();
        assert!(shown.contains("  1  ANISE\n"), "{shown}");
        assert!(
            shown.contains("  2  CLOVE  (attached elsewhere)\n"),
            "{shown}"
        );
        let picked = ask(
            &running,
            "Attach to which? ",
            &mut &b"ANISE\n"[..],
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(picked.name, "ANISE");
        assert!(
            ask(
                &running,
                "Attach to which? ",
                &mut &b"3\n"[..],
                &mut Vec::new()
            )
            .is_err()
        );
    }

    /// Files at `paths` under a folder of their own, each made with its
    /// folders: what a session's spyc and `spyc attach` might run from.
    fn files(paths: &[&str]) -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let made = paths
            .iter()
            .map(|p| {
                let path = dir.path().join(p);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, p.as_bytes()).unwrap();
                path
            })
            .collect();
        (dir, made)
    }

    /// Owner ruling 77 (a2) makes the handover's arguments moot: the answer
    /// is a path, never a command line, so this tests that the installed
    /// file is the installed file, and that a path with the arguments after
    /// it, a `-old` sibling and another folder's spyc aren't.
    #[test]
    fn a_session_runs_the_installed_spyc_with_or_without_a_handovers_arguments() {
        let (_dir, made) = files(&[".local/bin/spyc", ".local/bin/spyc-old", "opt/spyc"]);
        let here = &made[0];
        assert!(same_file(here, here));
        let with_args = PathBuf::from(format!("{} --handed-over-by 4242", here.display()));
        assert!(!same_file(&with_args, here), "a command line names no file");
        assert!(!same_file(&made[1], here));
        assert!(!same_file(&made[2], here));
    }

    /// Owner ruling 77 (a2): a path with a space is compared whole; its
    /// first word, and a `-old` sibling, are other files.
    #[test]
    fn a_session_runs_the_installed_spyc_from_a_path_with_a_space() {
        let (dir, made) = files(&["my tools/spyc", "my tools/spyc-old", "my"]);
        let here = &made[0];
        assert!(same_file(&dir.path().join("my tools/spyc"), here));
        assert!(!same_file(&made[1], here));
        assert!(!same_file(&made[2], here), "the path's first word");
    }

    #[test]
    fn a_session_whose_spyc_path_shares_the_installed_ones_start_runs_another() {
        let (_dir, made) = files(&["x/spyc", "x/spyc2/spyc", "x/spyc.d/spyc", "x/spyc 2/spyc"]);
        assert!(!same_file(&made[1], &made[0]));
        assert!(!same_file(&made[2], &made[0]));
        assert!(!same_file(&made[0], &made[3]), "the other way round");
    }

    /// The installed spyc's path followed by a space and more of a path, as
    /// `/x/spyc` and a copy at `/x/spyc 2/spyc` give.
    #[test]
    fn a_session_whose_spyc_path_continues_the_installed_one_after_a_space_runs_another() {
        let (_dir, made) = files(&["x/spyc", "x/spyc 2/spyc"]);
        assert!(!same_file(&made[1], &made[0]));
    }

    /// An installed spyc at `versions/1/spyc` and a link to it at
    /// `bin/spyc`, both real, in a folder of their own.
    fn installed_behind_a_link() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("versions/1/spyc");
        let link = dir.path().join("bin/spyc");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::write(&target, b"").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            std::fs::canonicalize(&link).unwrap(),
            std::fs::canonicalize(&target).unwrap()
        );
        (dir, link, target)
    }

    /// A session's spyc started through the link, and `spyc attach` run
    /// from the file it names: one install.
    #[test]
    fn a_session_started_through_a_link_runs_the_spyc_it_names() {
        let (_dir, link, target) = installed_behind_a_link();
        assert!(same_file(&link, &target));
    }

    /// A session's spyc started from the file, and `spyc attach` run
    /// through the link to it: one install.
    #[test]
    fn a_session_started_from_the_file_a_link_names_runs_the_spyc_behind_the_link() {
        let (_dir, link, target) = installed_behind_a_link();
        assert!(same_file(&target, &link));
    }

    /// Owner ruling 77: a link into a versioned folder, `bin/spyc` naming
    /// `versions/2.4.0/spyc`, moved to `versions/3.0.0/spyc` by the next
    /// install. A session's spyc started through the link runs from the
    /// link's path (`spyc_jar::started_by`): that path is the new
    /// file now, the one `spyc attach` runs, so the session is behind and is
    /// offered the upgrade. One started from the file itself, or whose path
    /// was read with the link followed, runs from `versions/2.4.0/spyc`,
    /// which the install left as it was: another file than `spyc attach`'s,
    /// and no newer one there, so it is offered nothing (its own stamp, in
    /// `app::detach`'s tests, finds nothing newer either).
    #[test]
    fn a_link_into_a_versioned_folder_moved_to_the_next_version() {
        let (dir, made) = files(&["versions/2.4.0/spyc", "versions/3.0.0/spyc"]);
        let (old, new) = (&made[0], &made[1]);
        let link = dir.path().join("bin/spyc");
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::os::unix::fs::symlink(old, &link).unwrap();
        let followed = std::fs::canonicalize(&link).unwrap();
        assert!(same_file(&link, old), "premise: the link names 2.4.0");

        let moved = dir.path().join("bin/spyc.new");
        std::os::unix::fs::symlink(new, &moved).unwrap();
        std::fs::rename(&moved, &link).unwrap();

        // `spyc attach` run through the link: its own path kept, or followed.
        for here in [&link, new] {
            assert!(
                same_file(&link, here),
                "started through the link: {}",
                here.display()
            );
            assert!(
                !same_file(&followed, here),
                "started from 2.4.0's file: {}",
                here.display()
            );
        }
    }

    /// Two paths that differ only in bytes that aren't UTF-8, each shown with
    /// U+FFFD in their place, are two files. Owner ruling 77: such a path
    /// isn't sent at all (`mcp::behind`), so a session's spyc that runs from
    /// one is offered nothing; and they are compared as files, never as shown.
    /// Made where the file system takes such names (Linux; macOS's APFS
    /// refuses them, so no spyc runs from one there).
    #[test]
    fn a_session_whose_spyc_path_differs_in_bytes_that_arent_utf8_runs_another() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join(std::ffi::OsStr::from_bytes(b"\xfe"));
        let started = dir.path().join(std::ffi::OsStr::from_bytes(b"\xff"));
        assert_eq!(
            here.display().to_string(),
            started.display().to_string(),
            "premise: the two show alike"
        );
        let made = std::fs::write(&here, b"").is_ok() && std::fs::write(&started, b"").is_ok();
        assert!(!same_file(&started, &here), "made: {made}");
        if made {
            assert!(same_file(&here, &here));
        }
    }

    /// The installed spyc as `spyc attach` finds it in a test: the test's
    /// own binary.
    fn installed_here() -> PathBuf {
        crate::paths::installed_spyc().expect("premise: the test binary's path")
    }

    /// What `behind` offers for a session whose jar runs the spyc `pid`,
    /// with `program` as its command line when there is one, and whose spyc
    /// answers `spyc/behind` with `answer`.
    fn offered(pid: u32, program: Option<&str>, answer: serde_json::Value) -> Option<offer::Offer> {
        let dir = super::super::test_dir::TestDir::new("bp");
        crate::state::with_state_root(dir.path(), || {
            spyc_replying(dir.path(), pid, "result", answer);
            let mut fields = runs(pid);
            if let Some(program) = program {
                fields.push(("program".to_string(), program.to_string()));
            }
            let jar = LaterSession::start(vec![fields; 16]);
            behind(&jar.running.socket).expect("an answer, with no wait")
        })
    }

    /// Owner ruling 77 (a2): a session's spyc that answers it is behind,
    /// running from the installed spyc's file by another path (a link to
    /// it), is offered the upgrade, whatever its jar's command line says.
    #[test]
    fn a_session_whose_spyc_answers_the_installed_file_by_a_link_is_offered_the_upgrade() {
        let here = installed_here();
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("my tools/spyc");
        std::fs::create_dir(dir.path().join("my tools")).unwrap();
        std::os::unix::fs::symlink(&here, &link).unwrap();
        let answer = serde_json::json!({ "behind": true, "path": link.to_str().unwrap() });
        for program in [None, Some("/elsewhere/spyc --handed-over-by 4242")] {
            assert_eq!(
                offered(999_020, program, answer.clone()),
                Some(offer::Offer::of(999_020, here.clone(), None)),
                "its jar's command line: {program:?}"
            );
        }
    }

    /// Owner ruling 77 (a2): a session's spyc whose answer names no path is
    /// offered nothing, though its jar's command line runs the installed
    /// spyc: a spyc that can't say where it runs from, as one whose path
    /// isn't UTF-8 can't, can't be told to run from here.
    #[test]
    fn a_session_whose_spyc_answers_no_path_is_offered_nothing() {
        let here = installed_here();
        let program = format!("{} --handed-over-by 4242", here.display());
        let offer = offered(
            999_021,
            Some(&program),
            serde_json::json!({ "behind": true }),
        );
        assert_eq!(offer, None);
    }

    /// Owner ruling 77 (a2): a session's spyc that answers it runs from
    /// another file is offered nothing, though its jar's command line runs
    /// the installed spyc.
    #[test]
    fn a_session_whose_spyc_answers_another_file_is_offered_nothing() {
        let here = installed_here();
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("spyc");
        std::fs::write(&other, b"").unwrap();
        let program = format!("{} --handed-over-by 4242", here.display());
        let answer = serde_json::json!({ "behind": true, "path": other.to_str().unwrap() });
        assert_eq!(offered(999_022, Some(&program), answer), None);
    }

    /// Owner ruling 77 (a2): a spyc that predates the question is offered
    /// nothing, though its jar's command line runs the installed spyc and
    /// its start came before that file was written: pid 1 started before
    /// the test binary was built.
    #[test]
    fn a_session_whose_spyc_predates_the_question_is_offered_nothing() {
        let here = installed_here();
        let program = format!("{} --handed-over-by 4242", here.display());
        let dir = super::super::test_dir::TestDir::new("bq");
        let offer = crate::state::with_state_root(dir.path(), || {
            spyc_answering(
                dir.path(),
                1,
                serde_json::json!({ "code": -32601, "message": "Method not found: spyc/behind" }),
            );
            let mut fields = runs(1);
            fields.push(("program".to_string(), program));
            let jar = LaterSession::start(vec![fields; 16]);
            behind(&jar.running.socket).expect("an answer, with no wait")
        });
        assert_eq!(offer, None);
    }

    /// A session's spyc that answers it isn't behind is offered nothing,
    /// running from the installed spyc's own file.
    #[test]
    fn a_session_whose_spyc_isnt_behind_is_offered_nothing() {
        let here = installed_here();
        let answer = serde_json::json!({ "behind": false, "path": here.to_str().unwrap() });
        let program = here.display().to_string();
        assert_eq!(offered(999_023, Some(&program), answer), None);
    }

    #[test]
    fn anything_but_no_agrees() {
        let says = |answer: &str| agrees("?", &mut answer.as_bytes(), &mut Vec::new()).unwrap();
        assert!(says("\n"));
        assert!(says("y\n"));
        assert!(says("Yes\n"));
        assert!(!says("n\n"));
        assert!(!says("No\n"));
    }

    #[test]
    fn only_a_socket_names_a_session() {
        assert_eq!(address_of(Path::new("/s/ANISE.sock")), Some("ANISE".into()));
        assert_eq!(address_of(Path::new("/s/ANISE.lock")), None);
        assert_eq!(address_of(Path::new("/s/ANISE.name")), None);
        assert_eq!(address_of(Path::new("/s/ANISE")), None);
    }
}
