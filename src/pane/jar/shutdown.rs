//! `spyc shutdown [NAME]`: end a session that runs in its own jar, as `:q`
//! in it would, from outside it. The session is chosen as `spyc attach`
//! chooses one. It names the tabs and tasks that end with it, the jars whose
//! owner is the session's spyc, and what that spyc says of itself (`spyc/unwritten`):
//! the archives whose unwritten changes it would drop, and what isn't finished,
//! such as a copy or an open editor, in `:q`'s words (#2785). It asks first
//! unless `-y`, and again for what began while it asked (`agreed`). The
//! session's spyc is asked on its MCP socket
//! (`spyc/shutdown`), and one too old to know the
//! request says so rather than nothing. It drops the changes there were when it
//! was asked and keeps an archive changed since (`app::archive::kept`). It saves the
//! session and quits, ending its tabs. Its jar holds the session's name for
//! as long as it keeps the exit for an owner, so once the spyc has ended the
//! exit is collected here, and the jar ends with it (#2195). A terminal still
//! attached owns the jar and collects the exit itself. The wait is for that
//! spyc, known by its pid and start, and that jar, by its pid: a session that
//! takes the name meanwhile is left alone, its token too (#2491).
//!
//! Like `spyc attach`, it refuses to run inside spyc (a pane, or anything a
//! spyc or a pane's program started), by the same check
//! (`attach::inside_spyc_here`): from a tab, an agent would end its own
//! session in one line. A program can clear its environment and run it
//! anyway, so this is a speed bump, not a boundary.

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::proto::Msg;

use super::attach::{Running, ask, choose, ended, running_in};
use crate::mcp_cmd::{UnwrittenArchive, WouldEnd};

use super::place::{SocketState, socket_dirs, socket_state, this_users_sessions};

/// How long `spyc shutdown` waits for the session's spyc to end: its quit,
/// which ends every tab, each given its `SIGHUP` grace.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);

/// How often it looks at the session's jar while it waits.
const SHUTDOWN_POLL: Duration = Duration::from_millis(50);

/// How long it gives the ended session's jar to hand its exit over, and then
/// to end, and a tab's jar to say whether its program runs ([`left_of`]).
const COLLECT_WAIT: Duration = Duration::from_secs(5);

/// How long [`free_ended`] waits for a jar to say whether it holds only its
/// spyc's exit, and for an attached terminal to take that exit: a jar that
/// doesn't answer, or whose exit isn't taken in time, keeps the name.
const ENDED_LOOK: Duration = Duration::from_millis(500);

/// `spyc shutdown [NAME] [-y]`.
pub fn run(name: Option<&str>, yes: bool) -> anyhow::Result<()> {
    // As `spyc attach` does: from a tab, an agent ends its own session in one
    // line. A speed bump, not a boundary (SECURITY.md).
    if let Some(why) = super::attach::inside_spyc_here() {
        anyhow::bail!(
            "{why}: shutting down from here would end the spyc this runs in. \
             Run `spyc shutdown` from a terminal outside spyc"
        );
    }
    let running = running_in(&this_users_sessions())?;
    let chosen = match choose(&running, name).map_err(anyhow::Error::msg)? {
        Some(one) => one.clone(),
        None => ask(
            &running,
            "Shut down which? ",
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )?
        .clone(),
    };
    let pid = program_pid(&chosen.socket)
        .with_context(|| format!("{}'s jar names no spyc", chosen.name))?;
    let asked = Asked::at(&chosen.socket, pid);
    let owned = owned_by(pid);
    let token = super::session::token_of(&chosen.socket)
        .ok_or_else(|| anyhow::Error::msg(super::attach::no_token("shutdown", &chosen)))?;
    let unwritten = match crate::mcp::ask_unwritten(pid, &token) {
        Err(e) if may_be_restarting(&e, &chosen, pid) => return Err(restarting(&chosen)),
        answer => Unwritten::from(answer),
    };
    if yes {
        crate::stderr_capture::say_text(format_args!(
            "{}{}",
            unwritten.unfinished(),
            unwritten.unsaid()
        ));
    } else if !agreed(
        &chosen,
        &owned,
        &unwritten,
        || Unwritten::from(crate::mcp::ask_unwritten(pid, &token)),
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    )? {
        crate::stderr_capture::say(format_args!("spyc: {} runs on", chosen.name));
        return Ok(());
    }
    crate::mcp::ask_shutdown(pid, &token, unwritten.named()).map_err(|e| {
        if may_be_restarting(&e, &chosen, pid) {
            return restarting(&chosen);
        }
        e.context(format!("shut down {}", chosen.name))
    })?;
    crate::pause::at("shutdown.asked");
    let until = Instant::now() + SHUTDOWN_WAIT;
    while !asked.spyc_gone() || asked.jar_awaits_the_exit(&chosen.socket) {
        if Instant::now() >= until {
            anyhow::ensure!(
                asked.spyc_gone(),
                "{}'s spyc (pid {pid}) hasn't ended",
                chosen.name
            );
            break;
        }
        std::thread::sleep(SHUTDOWN_POLL);
    }
    super::session::forget_this_token(&chosen.socket, &token);
    let free = asked.lets_name_go(&chosen.socket, &token, COLLECT_WAIT);
    let left = left_of(&chosen.name);
    let ended = ended_as(&chosen.name, free, left.as_deref());
    if left.is_none() {
        crate::stderr_capture::say(format_args!("spyc: {ended}"));
    }
    if !unwritten.named().is_empty() {
        crate::stderr_capture::say_text(format_args!(
            "spyc: the unwritten changes listed for these archives were dropped:\n{}\
             An archive changed again after it was listed was kept whole instead: the next \
             spyc you start says so, and :events says where.\n",
            listed(unwritten.named())
        ));
    }
    anyhow::ensure!(left.is_none(), ended);
    Ok(())
}

/// What may still run of the session `name`, its spyc gone, and what to do;
/// `None` once nothing says that anything does. Its spyc may have been killed
/// as it ended its programs (#2605), and right after a `^d` the spyc that
/// detached may still hold them (#2583). A jar that is ending may not answer:
/// one that doesn't is asked again, and at last said not to have.
fn left_of(name: &str) -> Option<String> {
    let until = Instant::now() + COLLECT_WAIT;
    loop {
        if let Some(hint) = super::attach::ended_hint(name) {
            return Some(format!(
                "{hint} (right after a `^d`, one may still be ending)"
            ));
        }
        if !super::attach::cant_tell(name) {
            return None;
        }
        if Instant::now() >= until {
            return Some(
                "a program of it may still run, as its jar doesn't answer: `spyc --jars` lists it"
                    .into(),
            );
        }
        std::thread::sleep(SHUTDOWN_POLL);
    }
}

/// How the session `name` ended, its jar having let the name go or not
/// (`free`): it hasn't shut down while a program of it may run (`left` says
/// so, and what brings it back).
fn ended_as(name: &str, free: bool, left: Option<&str>) -> String {
    let held = if free {
        ""
    } else {
        "; its jar hasn't ended yet, and still holds the name"
    };
    match left {
        None => format!("{name} has shut down{held}"),
        Some(left) => format!("{name}'s spyc has ended, but {left}{held}"),
    }
}

/// Whether `session`'s spyc `pid`, a request to it having failed with `e`,
/// can't be reached while its jar runs it: it may be between its images, and
/// has been asked nothing (#2496).
fn may_be_restarting(e: &anyhow::Error, session: &Running, pid: i32) -> bool {
    u32::try_from(pid).is_ok_and(|pid| super::attach::between_images(e, &session.socket, pid))
}

/// What a shutdown that found `session`'s spyc restarting says.
fn restarting(session: &Running) -> anyhow::Error {
    let name = &session.name;
    anyhow::anyhow!(
        "{name} runs on: its spyc can't be reached, and may be restarting; `spyc shutdown {name}` \
         in a moment tries again"
    )
}

/// What the session's spyc said of its archives' unwritten changes, and of
/// what isn't finished in it.
#[derive(Debug)]
enum Unwritten {
    /// The archives that have some, which the shutdown drops, and the rest.
    Named(WouldEnd),
    /// It predates the question, and drops any there are.
    CantSay,
    /// It didn't say, and why: told of none to drop, it keeps any there are.
    DidntSay(String),
}

impl From<anyhow::Result<Option<WouldEnd>>> for Unwritten {
    fn from(answer: anyhow::Result<Option<WouldEnd>>) -> Self {
        match answer {
            Ok(Some(ends)) => Self::Named(ends),
            Ok(None) => Self::CantSay,
            Err(e) => Self::DidntSay(format!("{e:#}")),
        }
    }
}

impl Unwritten {
    fn named(&self) -> &[UnwrittenArchive] {
        match self {
            Self::Named(ends) => &ends.archives,
            Self::CantSay | Self::DidntSay(_) => &[],
        }
    }

    /// What was named as unfinished.
    fn not_finished(&self) -> &[String] {
        match self {
            Self::Named(ends) => ends.unfinished.as_deref().unwrap_or_default(),
            Self::CantSay | Self::DidntSay(_) => &[],
        }
    }

    /// The lines that name what isn't finished; empty when nothing was named.
    fn unfinished(&self) -> String {
        let what = self.not_finished();
        if what.is_empty() {
            return String::new();
        }
        let what = lines(what.iter().map(String::as_str));
        format!("It ends what isn't finished:\n{what}")
    }

    /// What becomes of what the session's spyc didn't name; empty when it
    /// named what there is.
    fn unsaid(&self) -> String {
        let archives = match self {
            Self::Named(ends) if ends.unfinished.is_some() => return String::new(),
            Self::Named(_) => String::new(),
            Self::CantSay => "spyc: its spyc is too old to say whether an archive has unwritten \
                 changes; a shutdown drops any there are\n"
                .into(),
            Self::DidntSay(why) => format!(
                "spyc: its spyc didn't say whether an archive has unwritten changes ({}); \
                 any there are will be kept, and the next spyc you start says where\n",
                spyc_jar::clean::seen(why)
            ),
        };
        archives
            + "spyc: its spyc didn't say whether a copy, a move, other work on files or a Lua \
               script is still running, or an editor open; a shutdown cuts short any there is\n"
    }
}

/// One line for each of `archives`, indented, as text a terminal can be sent.
fn listed(archives: &[UnwrittenArchive]) -> String {
    lines(archives.iter().map(|archive| archive.path.as_str()))
}

/// Each of `texts` on a line of its own, indented, as a terminal can be sent it.
fn lines<'a>(texts: impl Iterator<Item = &'a str>) -> String {
    texts.fold(String::new(), |out, text| {
        out + "  " + &spyc_jar::clean::seen(text) + "\n"
    })
}

/// The session a shutdown asked to end: its spyc, and the pid of the jar that
/// runs it, as they were before it was asked.
struct Asked {
    spyc: u32,
    was: crate::proc_group::Read,
    jar: Option<u32>,
}

impl Asked {
    fn at(socket: &Path, spyc: i32) -> Self {
        let spyc = u32::try_from(spyc).unwrap_or_default();
        Self {
            spyc,
            was: crate::proc_group::read_of(spyc),
            jar: held_by(socket),
        }
    }

    /// Whether its spyc has ended: no process at its pid, or a later one.
    fn spyc_gone(&self) -> bool {
        use crate::proc_group::{Saved, Start};
        let started = match self.was.start {
            Start::Gone => return true,
            Start::At(secs) => Some(secs),
            Start::Unreadable => None,
        };
        matches!(
            crate::proc_group::saved_spyc(self.spyc, started, self.was.exact),
            Saved::Gone | Saved::NotOurs
        )
    }

    /// Whether its jar still holds the name and hasn't its spyc's exit yet.
    fn jar_awaits_the_exit(&self, socket: &Path) -> bool {
        self.jar.is_some() && self.jar_holds_name(socket) && !ended(socket)
    }

    /// Whether its jar still holds the name: a session that has taken the name
    /// since has a jar of its own. Judged by the socket where the lock named
    /// no pid.
    fn jar_holds_name(&self, socket: &Path) -> bool {
        match self.jar {
            Some(_) => held_by(socket) == self.jar,
            None => socket_state(socket) == SocketState::Live,
        }
    }

    /// End its jar, which holds only its spyc's exit, so the session's name is
    /// free (#2195): whether the jar has let it go, `wait` its time to end.
    fn lets_name_go(&self, socket: &Path, token: &[u8], wait: Duration) -> bool {
        if !self.jar_holds_name(socket) {
            return true;
        }
        // Refused by a jar whose attached terminal owns it, which collects the
        // exit itself, and by a later session's: the wait below is for any.
        if let Err(e) = collect_exit(socket, token) {
            crate::spyc_debug!(
                "shutdown: the exit at {} not collected: {e:#}",
                socket.display()
            );
        }
        let until = Instant::now() + wait;
        while self.jar_holds_name(socket) {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(SHUTDOWN_POLL);
        }
        true
    }
}

/// Have a jar in `sessions` that goes by `name` let it go when it holds only
/// its spyc's exit, as it does for a minute once that spyc crashed, or quit,
/// with no terminal attached (#2542). Waits a moment, on such a jar alone.
pub fn free_ended(sessions: &Path, name: &str) {
    for socket in super::place::sockets_in(sessions).unwrap_or_default() {
        let address = socket.file_stem().and_then(|s| s.to_str());
        let goes_by =
            address == Some(name) || super::session::shown_name(&socket).as_deref() == Some(name);
        if !goes_by || socket_state(&socket) != SocketState::Live {
            continue;
        }
        if let Ok(fields) = super::place::describe_within(&socket, ENDED_LOOK)
            && let Some(wait) = ends_within(&fields)
            && let Some(token) = super::session::token_of(&socket)
            && Asked::at(&socket, 0).lets_name_go(&socket, &token, wait)
        {
            super::session::forget_this_token(&socket, &token);
        }
    }
}

/// How long [`free_ended`] gives the jar that says `fields` to end; `None`
/// for one that runs its program. With a terminal attached the exit is that
/// terminal's to take, which it does at once, or, stopped, not at all, and a
/// restore waits on spyc's first thread, its screen still.
fn ends_within(fields: &[(String, String)]) -> Option<Duration> {
    field(fields, "exit")?;
    let attached = field(fields, "owner") == Some("connected");
    Some(if attached { ENDED_LOOK } else { COLLECT_WAIT })
}

/// Take the exit the jar at `socket` keeps, as its owner: a jar ends once its
/// exit is acknowledged.
fn collect_exit(socket: &Path, token: &[u8]) -> anyhow::Result<()> {
    let tokens = super::place::tokens_dir()?;
    let mut jar = super::orphans::own_for_its_exit(&tokens, socket, token, COLLECT_WAIT)?;
    let until = Instant::now() + COLLECT_WAIT;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        anyhow::ensure!(!left.is_zero(), "its jar never sent the exit");
        if let Some(Msg::Exited { .. }) = jar.recv(left)? {
            return jar.send(&Msg::AckExit).context("acknowledge the exit");
        }
    }
}

/// The pid of the jar that holds the lock at `socket`.
fn held_by(socket: &Path) -> Option<u32> {
    match spyc_jar::lock::holder(socket) {
        spyc_jar::lock::Holder::Held(pid) => Some(pid),
        _ => None,
    }
}

/// [`confirmed`], and then again for what another `look` finds unfinished that
/// no question named, such as a copy begun while one waited: a yes ends only
/// what it was told of.
fn agreed(
    session: &Running,
    owned: &Owned,
    unwritten: &Unwritten,
    mut look: impl FnMut() -> Unwritten,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<bool> {
    if !confirmed(session, owned, unwritten, input, output)? {
        return Ok(false);
    }
    let mut named = unwritten.not_finished().to_vec();
    loop {
        let now = look();
        let new = now.not_finished().iter().filter(|w| !named.contains(w));
        let new: Vec<String> = new.cloned().collect();
        if new.is_empty() {
            return Ok(true);
        }
        let what = lines(new.iter().map(String::as_str));
        write!(output, "What isn't finished has changed since:\n{what}")?;
        if !says_yes(input, output)? {
            return Ok(false);
        }
        named.extend(new);
    }
}

/// Say what ends with `session` and ask: no unless the answer starts with `y`.
fn confirmed(
    session: &Running,
    owned: &Owned,
    unwritten: &Unwritten,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<bool> {
    write!(output, "{}", what_ends(session, owned, unwritten))?;
    says_yes(input, output)
}

/// Ask whether to shut it down, and read the answer.
fn says_yes(input: &mut impl BufRead, output: &mut impl Write) -> anyhow::Result<bool> {
    write!(output, "Shut it down? [y/N] ")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line.trim_start().to_ascii_lowercase().starts_with('y'))
}

/// The lines that name what a shutdown of `session` ends.
fn what_ends(session: &Running, owned: &Owned, unwritten: &Unwritten) -> String {
    let Owned { tabs, tasks } = owned;
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let ends = match (tabs.len(), tasks.len()) {
        (n, 0) => format!(" and {}", count(n, "tab")),
        (0, n) => format!(" and {}", count(n, "task")),
        (n, m) => format!(", {} and {}", count(n, "tab"), count(m, "task")),
    };
    let mut out = format!("spyc: shutting down {} ends its spyc{ends}", session.name);
    if session.client.is_some() {
        out.push_str(", and leaves the terminal attached to it");
    }
    let none = tabs.is_empty() && tasks.is_empty();
    out.push_str(if none { ".\n" } else { ":\n" });
    out.extend(tabs.iter().map(|tab| format!("  {tab}\n")));
    out.extend(tasks.iter().map(|task| format!("  {task} (task)\n")));
    if !unwritten.named().is_empty() {
        out.push_str("It drops the unwritten changes to:\n");
        out.push_str(&listed(unwritten.named()));
        out.push_str("(`:archive write` in it writes them)\n");
    }
    out.push_str(&unwritten.unfinished());
    out.push_str(&unwritten.unsaid());
    out
}

/// The pid of the spyc a session's jar runs.
pub fn program_pid(socket: &Path) -> Option<i32> {
    field(&super::place::describe(socket).ok()?, "program_pid")?
        .parse()
        .ok()
}

/// What a spyc owns, each by what its jar says it holds: its tabs, and its
/// tasks, a `!` command's capture among them.
#[derive(Debug, Default)]
pub struct Owned {
    pub tabs: Vec<String>,
    pub tasks: Vec<String>,
}

/// What spyc `pid` owns: each jar whose owner it is.
fn owned_by(pid: i32) -> Owned {
    let dir = socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    )
    .pop()
    .unwrap_or_default();
    owned_in(&dir, pid)
}

/// [`owned_by`], the jars' sockets in `dir`.
pub fn owned_in(dir: &Path, pid: i32) -> Owned {
    let owner = pid.to_string();
    let mut owned = Owned::default();
    let sockets = super::place::sockets_in(dir).unwrap_or_default();
    for fields in (sockets.iter())
        .filter(|socket| socket_state(socket) == SocketState::Live)
        .filter_map(|socket| super::place::describe(socket).ok())
        .filter(|fields| field(fields, "owner_pid") == Some(owner.as_str()))
    {
        let kind = match field(&fields, "is") {
            Some("task" | "capture") => &mut owned.tasks,
            _ => &mut owned.tabs,
        };
        kind.push(tab_line(&fields));
    }
    owned
}

/// A tab or a task as its jar describes it, on one line that a terminal can be
/// sent: its label as `spyc --jars` shows it, else its command, else the
/// program its jar runs, and its project.
fn tab_line(fields: &[(String, String)]) -> String {
    use crate::pane::tabs::{restored_label, shown_label};
    let get = |key| field(fields, key).unwrap_or_default();
    let run = ["command", "program"].into_iter().map(get);
    let run =
        run.map(|run| spyc_jar::clean::shown_name(&crate::shell::assignments::without_values(run)));
    let what = std::iter::once(shown_label(&restored_label(get("label"), get("command"))))
        .chain(run)
        .find(|what| !what.is_empty())
        .unwrap_or_else(|| "a tab".to_owned());
    match spyc_jar::clean::shown_name(get("project")) {
        project if !project.is_empty() => format!("{what}  in {project}"),
        _ => what,
    }
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(client: Option<i32>) -> Running {
        Running {
            name: "CORIANDER_CLOVE".into(),
            address: "CORIANDER_CLOVE".into(),
            socket: "/run/spyc/sessions/CORIANDER_CLOVE.sock".into(),
            client,
        }
    }

    /// #2491: the jar at the name is awaited only while it is the one that
    /// was there when the session was asked.
    #[test]
    fn only_the_jar_that_was_asked_is_awaited() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("CORIANDER_CLOVE.sock");
        let _jar = super::super::client_rule_tests::HeldLock::of(&socket);
        let asked = Asked::at(&socket, 1);
        assert!(
            asked.jar_awaits_the_exit(&socket),
            "the session's own jar, with no exit to say, wasn't awaited"
        );
        let before = Asked {
            jar: Some(std::process::id()),
            ..asked
        };
        assert!(
            !before.jar_awaits_the_exit(&socket),
            "a later session's jar was awaited"
        );
        let token = b"the old session's";
        assert!(
            before.lets_name_go(&socket, token, COLLECT_WAIT),
            "the name was said to be held by the jar that is gone (#2195)"
        );
    }

    /// #2195: a jar that ends a moment later isn't said to hold the name, also
    /// one that wouldn't hand its exit over, as a jar whose attached terminal
    /// collects it doesn't.
    #[test]
    fn a_jar_about_to_end_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("CORIANDER_CLOVE.sock");
        let jar = super::super::client_rule_tests::HeldLock::of(&socket);
        let asked = Asked::at(&socket, 1);
        assert!(asked.jar_holds_name(&socket), "premise: it holds the name");
        assert!(
            collect_exit(&socket, b"a token").is_err(),
            "premise: it hands no exit over"
        );
        let ends = std::thread::spawn(move || {
            // A hold, not a verdict: the look that finds the name held comes
            // first.
            std::thread::sleep(Duration::from_millis(500));
            drop(jar);
        });
        let free = asked.lets_name_go(&socket, b"a token", COLLECT_WAIT);
        ends.join().unwrap();
        assert!(free, "the jar was said to hold a name it was letting go");
    }

    /// #2542: a restore waits a moment for a jar whose exit an attached terminal
    /// is to take, which may be stopped, and never for one that runs its spyc.
    #[test]
    fn a_restore_barely_waits_for_an_attached_terminal_to_take_an_exit() {
        let says = |pairs: &[(&str, &str)]| {
            let own = |(k, v): &(&str, &str)| ((*k).to_string(), (*v).to_string());
            ends_within(&pairs.iter().map(own).collect::<Vec<_>>())
        };
        assert_eq!(says(&[("owner", "connected")]), None, "its spyc runs");
        assert_eq!(
            says(&[("owner", "connected"), ("exit", "0")]),
            Some(ENDED_LOOK)
        );
        assert_eq!(
            says(&[("owner", "none"), ("exit", "0")]),
            Some(COLLECT_WAIT)
        );
    }

    /// A pid that is another user's process by now is no spyc of this user's:
    /// the shutdown doesn't wait for that process to end, nor fail for it.
    #[test]
    fn a_pid_another_user_has_since_is_a_spyc_that_has_ended() {
        use crate::running::{Signalable, signalable};
        // The first process, root's, unless this runs as root or in a
        // container whose first process is this user's.
        if signalable(1) != Signalable::NotPermitted {
            return;
        }
        let asked = Asked {
            spyc: 1,
            was: crate::proc_group::Read {
                start: crate::proc_group::Start::At(1),
                exact: crate::proc_group::Exact::NONE,
            },
            jar: None,
        };
        assert!(asked.spyc_gone(), "another user's process was awaited");
    }

    /// A spyc that runs hasn't shut down, though nothing is left of its jar's
    /// files; a pid with a later process has.
    #[test]
    fn a_shutdown_judges_the_spyc_by_its_pid_and_start() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("CORIANDER_CLOVE.sock");
        let own = i32::try_from(std::process::id()).unwrap();
        let mut asked = Asked::at(&socket, own);
        assert!(!asked.spyc_gone(), "a running spyc was said to have ended");
        asked.was = crate::proc_group::Read {
            start: crate::proc_group::Start::At(1),
            exact: crate::proc_group::Exact::NONE,
        };
        assert!(asked.spyc_gone(), "a later process at its pid was awaited");
    }

    /// A spyc's word that nothing is unwritten or unfinished.
    fn nothing() -> Unwritten {
        Unwritten::Named(WouldEnd {
            archives: Vec::new(),
            unfinished: Some(Vec::new()),
        })
    }

    fn answer(text: &str) -> bool {
        let mut out = Vec::new();
        confirmed(
            &session(None),
            &Owned::default(),
            &nothing(),
            &mut std::io::Cursor::new(text),
            &mut out,
        )
        .unwrap()
    }

    #[test]
    fn only_a_yes_shuts_down() {
        assert!(answer("y\n"));
        assert!(answer(" Yes\n"));
        for no in ["\n", "", "n\n", "no\n", "sure\n"] {
            assert!(!answer(no), "{no:?} shut it down");
        }
    }

    #[test]
    fn it_names_each_tab_and_a_terminal_still_attached() {
        let owned = Owned {
            tabs: vec!["claude  in spyc".to_string(), "zsh".to_string()],
            tasks: Vec::new(),
        };
        let nothing = nothing();
        let said = what_ends(&session(Some(42)), &owned, &nothing);
        assert_eq!(
            said,
            "spyc: shutting down CORIANDER_CLOVE ends its spyc and 2 tabs, \
             and leaves the terminal attached to it:\n  claude  in spyc\n  zsh\n"
        );
        assert_eq!(
            what_ends(&session(None), &Owned::default(), &nothing),
            "spyc: shutting down CORIANDER_CLOVE ends its spyc and 0 tabs.\n"
        );
    }

    /// #2559: what runs in the background ends as a task, not as a tab.
    #[test]
    fn it_counts_a_task_as_a_task() {
        use super::super::fake::MetJar;
        let dir = super::super::test_dir::TestDir::new("sdt");
        let place = super::super::tests::place_in(dir.path(), dir.path().join("spyc-jar"));
        place.prepare().unwrap();
        let jars = [("aaaa", "task"), ("bbbb", "pane"), ("cccc", "capture")];
        let _jars = jars.map(|(id, is)| MetJar::owned_by(&place.socket(id), is, "4242"));
        let ends = owned_in(place.sockets(), 4242);
        assert_eq!(
            what_ends(&session(None), &ends, &nothing()),
            "spyc: shutting down CORIANDER_CLOVE ends its spyc, 1 tab and 2 tasks:\n  \
             later  in p\n  later  in p (task)\n  later  in p (task)\n"
        );
    }

    /// Each count in its own words, `tab` and `task` alone where there is one.
    #[test]
    fn it_counts_none_one_and_many_of_each() {
        let many = |n: usize| vec!["x".to_string(); n];
        for (tabs, tasks, want) in [
            (0, 0, " and 0 tabs."),
            (1, 0, " and 1 tab:"),
            (12, 0, " and 12 tabs:"),
            (0, 1, " and 1 task:"),
            (0, 12, " and 12 tasks:"),
            (1, 1, ", 1 tab and 1 task:"),
            (12, 1, ", 12 tabs and 1 task:"),
            (1, 12, ", 1 tab and 12 tasks:"),
        ] {
            let owned = Owned {
                tabs: many(tabs),
                tasks: many(tasks),
            };
            let said = what_ends(&session(None), &owned, &nothing());
            let first = said.lines().next().unwrap();
            assert!(
                first.ends_with(&format!("ends its spyc{want}")),
                "{tabs}, {tasks}: {first}"
            );
            assert_eq!(said.lines().count(), 1 + tabs + tasks, "{said}");
        }
    }

    /// A tab and a task are named as `spyc --jars` names them: on one line
    /// each, nothing in it acting on the terminal, and no value of a setting.
    #[test]
    fn a_tab_or_task_is_named_as_the_list_of_jars_names_it() {
        let wrapper = "/bin/sh -c command KEY=hunter2 make > /tmp/spyc-launch-0123";
        for (told, want) in [
            (vec![("label", "zsh"), ("project", "web")], "zsh  in web"),
            (vec![("label", "! KEY=hunter2 make")], "! KEY=… make"),
            (vec![("command", "KEY=hunter2 make")], "KEY=… make"),
            (
                vec![("label", "KEY=hunter2;"), ("command", "KEY=hunter2; cat")],
                "KEY=…",
            ),
            // A jar told nothing yet.
            (
                vec![],
                "/bin/sh -c command KEY=… make > /tmp/spyc-launch-0123",
            ),
        ] {
            let fields: Vec<(String, String)> = std::iter::once(&("program", wrapper))
                .chain(&told)
                .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            assert_eq!(tab_line(&fields), want, "{told:?}");
        }
        let hostile = "a\n  b\u{1b}[2J\u{202e}".to_string();
        let said = tab_line(&[
            ("label".into(), hostile.clone()),
            ("project".into(), hostile),
        ]);
        let raw = |c: char| c.is_control() || c == '\u{202e}';
        assert!(!said.contains(raw), "{said:?}");
    }

    /// #2464: the question names each archive whose unwritten changes go; and
    /// when the session's spyc didn't name them, it says which way they go: an
    /// older spyc drops them, and one that didn't answer keeps them.
    #[test]
    fn it_says_what_becomes_of_unwritten_archive_changes() {
        let archive = |path: &str| UnwrittenArchive {
            path: path.to_string(),
            state: String::new(),
        };
        let named = Unwritten::from(Ok(Some(WouldEnd {
            archives: vec![archive("/w/pkg.zip"), archive("/w/\u{1b}[2Jlogs.tar")],
            unfinished: Some(Vec::new()),
        })));
        let said = what_ends(&session(None), &Owned::default(), &named);
        assert!(
            said.contains("It drops the unwritten changes to:\n  /w/pkg.zip\n"),
            "{said}"
        );
        assert!(!said.contains('\u{1b}'), "a path reached the terminal raw");
        let old = Unwritten::from(Ok(None));
        assert!(what_ends(&session(None), &Owned::default(), &old).contains("drops any there are"));
        let silent = Unwritten::from(Err(anyhow::anyhow!("no answer")));
        let said = what_ends(&session(None), &Owned::default(), &silent);
        assert!(
            said.contains("no answer") && said.contains("will be kept"),
            "{said}"
        );
        assert!(old.named().is_empty() && silent.named().is_empty());
    }

    /// #2785: the question names what isn't finished; and when the session's spyc
    /// doesn't say, being older or not answering, it says that a shutdown ends it.
    #[test]
    fn it_names_unfinished_work_or_says_that_it_cant() {
        let ends = |unfinished: Option<&[&str]>| {
            let own = |said: &[&str]| said.iter().map(|s| (*s).to_string()).collect();
            Unwritten::from(Ok(Some(WouldEnd {
                archives: Vec::new(),
                unfinished: unfinished.map(own),
            })))
        };
        let said = |unwritten: &Unwritten| what_ends(&session(None), &Owned::default(), unwritten);
        let named = said(&ends(Some(&[
            "a.txt is still open",
            "the copy to \u{1b}[2Jb",
        ])));
        assert!(
            named.contains("It ends what isn't finished:\n  a.txt is still open\n  the copy to "),
            "{named}"
        );
        assert!(!named.contains('\u{1b}'), "a name reached the terminal raw");
        assert!(!named.contains("didn't say"), "{named}");
        let silent = Unwritten::from(Err(anyhow::anyhow!("no answer")));
        for unsaid in [ends(None), Unwritten::from(Ok(None)), silent] {
            let said = said(&unsaid);
            assert!(
                said.contains("a copy, a move") && said.contains("cuts short"),
                "{unsaid:?}: {said}"
            );
        }
        let nothing = said(&ends(Some(&[])));
        assert!(!nothing.contains("finished") && !nothing.contains("copy"));
    }

    /// #2785: what began while the question waited is asked about once more, and
    /// what ended, or a spyc that no longer says, asks nothing more.
    #[test]
    fn a_yes_is_asked_for_again_when_more_has_begun() {
        let ends = |unfinished: &[&str]| {
            Unwritten::from(Ok(Some(WouldEnd {
                archives: Vec::new(),
                unfinished: Some(unfinished.iter().map(|s| (*s).to_string()).collect()),
            })))
        };
        let silent = || Unwritten::from(Err(anyhow::anyhow!("no answer")));
        let asks = |first: &Unwritten, then: &dyn Fn() -> Unwritten, answers: &str| {
            let (mut said, mut typed) = (Vec::new(), std::io::Cursor::new(answers));
            let yes = agreed(
                &session(None),
                &Owned::default(),
                first,
                then,
                &mut typed,
                &mut said,
            )
            .unwrap();
            (yes, String::from_utf8(said).unwrap())
        };
        let count = |said: &str| said.matches("[y/N]").count();
        let copy = || ends(&["the copy to \u{1b}[2Jb"]);

        let (yes, said) = asks(&ends(&[]), &copy, "y\n");
        assert!(!yes && count(&said) == 2, "{said}");
        let second = said.split("[y/N]").nth(1).unwrap();
        assert!(second.contains("the copy to "), "{said}");
        assert!(!said.contains('\u{1b}'), "a name reached the terminal raw");
        let (yes, said) = asks(&ends(&[]), &copy, "y\ny\n");
        assert!(yes && count(&said) == 2, "{said}");
        for then in [&copy as &dyn Fn() -> Unwritten, &|| ends(&[]), &silent] {
            let (yes, said) = asks(&copy(), then, "y\n");
            assert!(yes && count(&said) == 1, "{said}");
        }
    }

    #[test]
    fn a_tab_is_its_label_else_its_program() {
        let f = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        assert_eq!(
            tab_line(&f(&[
                ("label", "claude"),
                ("program", "/bin/claude"),
                ("project", "spyc")
            ])),
            "claude  in spyc"
        );
        assert_eq!(
            tab_line(&f(&[("label", ""), ("program", "/bin/zsh")])),
            "/bin/zsh"
        );
        assert_eq!(tab_line(&f(&[])), "a tab");
    }
}
