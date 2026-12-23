//! `spyc shutdown [NAME]`: end a session that runs in its own jar, as `:q`
//! in it would, from outside it. The session is chosen as `spyc attach`
//! chooses one. It names the tabs that end with it, the pane jars whose owner
//! is the session's spyc, and the archives whose unwritten changes it would
//! drop, which that spyc is asked for (`spyc/unwritten`), and asks first
//! unless `-y`. The session's spyc is asked on its MCP socket
//! (`spyc/shutdown`), and one too old to know the
//! request says so rather than nothing. It drops the changes there were when it
//! was asked and keeps an archive changed since (`app::archive::kept`). It saves the
//! session and quits, ending its tabs. Its jar keeps the exit a while for an
//! owner, so the wait is for the exit, not for the jar.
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

use super::attach::{Running, ask, choose, ended, running_in};
use crate::mcp_cmd::UnwrittenArchive;

use super::place::{SocketState, socket_dirs, socket_state, this_users_sessions};

/// How long `spyc shutdown` waits for the session's spyc to end: its quit,
/// which ends every tab, each given its `SIGHUP` grace.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);

/// How often it looks at the session's jar while it waits.
const SHUTDOWN_POLL: Duration = Duration::from_millis(50);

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
    let tabs = tabs_of(pid);
    let token = super::session::token_of(&chosen.socket)
        .with_context(|| format!("no token kept for {}", chosen.name))?;
    let unwritten = Unwritten::from(crate::mcp::ask_unwritten(pid, &token));
    if yes {
        eprint!("{}", unwritten.unsaid());
    } else if !confirmed(
        &chosen,
        &tabs,
        &unwritten,
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    )? {
        eprintln!("spyc: {} runs on", chosen.name);
        return Ok(());
    }
    crate::mcp::ask_shutdown(pid, &token, unwritten.named())
        .with_context(|| format!("shut down {}", chosen.name))?;
    let until = Instant::now() + SHUTDOWN_WAIT;
    while socket_state(&chosen.socket) == SocketState::Live && !ended(&chosen.socket) {
        anyhow::ensure!(
            Instant::now() < until,
            "{}'s spyc (pid {pid}) hasn't ended",
            chosen.name
        );
        std::thread::sleep(SHUTDOWN_POLL);
    }
    super::session::forget_token(&chosen.socket);
    eprintln!("spyc: {} has shut down", chosen.name);
    if !unwritten.named().is_empty() {
        eprint!(
            "spyc: the unwritten changes listed for these archives were dropped:\n{}\
             An archive changed again after it was listed was kept whole instead: the next \
             spyc you start says so, and :events says where.\n",
            listed(unwritten.named())
        );
    }
    Ok(())
}

/// What the session's spyc said of its archives' unwritten changes.
#[derive(Debug)]
enum Unwritten {
    /// The archives that have some, which the shutdown drops.
    Named(Vec<UnwrittenArchive>),
    /// It predates the question, and drops any there are.
    CantSay,
    /// It didn't say, and why: told of none to drop, it keeps any there are.
    DidntSay(String),
}

impl From<anyhow::Result<Option<Vec<UnwrittenArchive>>>> for Unwritten {
    fn from(answer: anyhow::Result<Option<Vec<UnwrittenArchive>>>) -> Self {
        match answer {
            Ok(Some(archives)) => Self::Named(archives),
            Ok(None) => Self::CantSay,
            Err(e) => Self::DidntSay(format!("{e:#}")),
        }
    }
}

impl Unwritten {
    fn named(&self) -> &[UnwrittenArchive] {
        match self {
            Self::Named(archives) => archives,
            Self::CantSay | Self::DidntSay(_) => &[],
        }
    }

    /// What becomes of changes the session's spyc didn't name; empty when it
    /// named what there is.
    fn unsaid(&self) -> String {
        match self {
            Self::Named(_) => String::new(),
            Self::CantSay => "spyc: its spyc is too old to say whether an archive has unwritten \
                 changes; a shutdown drops any there are\n"
                .into(),
            Self::DidntSay(why) => format!(
                "spyc: its spyc didn't say whether an archive has unwritten changes ({}); \
                 any there are will be kept, and the next spyc you start says where\n",
                spyc_jar::clean::seen(why)
            ),
        }
    }
}

/// One line for each of `archives`, indented, as text a terminal can be sent.
fn listed(archives: &[UnwrittenArchive]) -> String {
    let lines: Vec<String> = archives
        .iter()
        .map(|archive| format!("  {}", spyc_jar::clean::seen(&archive.path)))
        .collect();
    lines.join("\n") + "\n"
}

/// Say what ends with `session` and ask: no unless the answer starts with `y`.
fn confirmed(
    session: &Running,
    tabs: &[String],
    unwritten: &Unwritten,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<bool> {
    write!(output, "{}", what_ends(session, tabs, unwritten))?;
    write!(output, "Shut it down? [y/N] ")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line.trim_start().to_ascii_lowercase().starts_with('y'))
}

/// The lines that name what a shutdown of `session` ends.
fn what_ends(session: &Running, tabs: &[String], unwritten: &Unwritten) -> String {
    let count = match tabs.len() {
        1 => "1 tab".to_string(),
        n => format!("{n} tabs"),
    };
    let mut out = format!(
        "spyc: shutting down {} ends its spyc and {count}",
        session.name
    );
    if session.client.is_some() {
        out.push_str(", and leaves the terminal attached to it");
    }
    out.push_str(if tabs.is_empty() { ".\n" } else { ":\n" });
    out.extend(tabs.iter().map(|tab| format!("  {tab}\n")));
    if !unwritten.named().is_empty() {
        out.push_str("It drops the unwritten changes to:\n");
        out.push_str(&listed(unwritten.named()));
        out.push_str("(`:archive write` in it writes them)\n");
    }
    out.push_str(&unwritten.unsaid());
    out
}

/// The pid of the spyc a session's jar runs.
pub fn program_pid(socket: &Path) -> Option<i32> {
    field(&super::place::describe(socket).ok()?, "program_pid")?
        .parse()
        .ok()
}

/// The tabs spyc `pid` owns: each pane jar whose owner it is, by what the jar
/// says it holds.
fn tabs_of(pid: i32) -> Vec<String> {
    let dir = socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    )
    .pop()
    .unwrap_or_default();
    let owner = pid.to_string();
    super::place::sockets_in(&dir)
        .unwrap_or_default()
        .iter()
        .filter(|socket| socket_state(socket) == SocketState::Live)
        .filter_map(|socket| super::place::describe(socket).ok())
        .filter(|fields| field(fields, "owner_pid") == Some(owner.as_str()))
        .map(|fields| tab_line(&fields))
        .collect()
}

/// A tab as its jar describes it: its label, else its program, and its
/// project.
fn tab_line(fields: &[(String, String)]) -> String {
    let what = field(fields, "label")
        .filter(|l| !l.is_empty())
        .or_else(|| field(fields, "program"))
        .unwrap_or("a tab");
    match field(fields, "project").filter(|p| !p.is_empty()) {
        Some(project) => format!("{what}  in {project}"),
        None => what.to_string(),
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

    fn answer(text: &str) -> bool {
        let mut out = Vec::new();
        confirmed(
            &session(None),
            &[],
            &Unwritten::Named(Vec::new()),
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
        let tabs = ["claude  in spyc".to_string(), "zsh".to_string()];
        let nothing = Unwritten::Named(Vec::new());
        let said = what_ends(&session(Some(42)), &tabs, &nothing);
        assert_eq!(
            said,
            "spyc: shutting down CORIANDER_CLOVE ends its spyc and 2 tabs, \
             and leaves the terminal attached to it:\n  claude  in spyc\n  zsh\n"
        );
        assert_eq!(
            what_ends(&session(None), &[], &nothing),
            "spyc: shutting down CORIANDER_CLOVE ends its spyc and 0 tabs.\n"
        );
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
        let named = Unwritten::from(Ok(Some(vec![
            archive("/w/pkg.zip"),
            archive("/w/\u{1b}[2Jlogs.tar"),
        ])));
        let said = what_ends(&session(None), &[], &named);
        assert!(
            said.contains("It drops the unwritten changes to:\n  /w/pkg.zip\n"),
            "{said}"
        );
        assert!(!said.contains('\u{1b}'), "a path reached the terminal raw");
        let old = Unwritten::from(Ok(None));
        assert!(what_ends(&session(None), &[], &old).contains("drops any there are"));
        let silent = Unwritten::from(Err(anyhow::anyhow!("no answer")));
        let said = what_ends(&session(None), &[], &silent);
        assert!(
            said.contains("no answer") && said.contains("will be kept"),
            "{said}"
        );
        assert!(old.named().is_empty() && silent.named().is_empty());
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
