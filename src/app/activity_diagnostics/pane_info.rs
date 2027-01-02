//! `:pane-info` and the tab menu's info row (#2244): what the active tab
//! runs, in the pager. What spyc holds (the tab's label, id, project and
//! agent, the command it started and when) shows at once; what has to be
//! asked (a jarred tab's jar, the process in the terminal's foreground) is
//! read on a worker, the jar through its describe, and fills the pager in
//! when it lands. A jarless tab's foreground group is the pty's, read on the
//! loop as `^z` reads it; its command line and directory are read on the
//! worker, since reading another process's can wait on it.
//!
//! The `get_pane_info` MCP tool answers with the same view, built by the same
//! [`lines`]: the tab's facts are gathered on the loop, and a worker asks the
//! jars, waits for them within a bound and answers the agent, a jar that
//! hasn't answered by then reading "not known yet".
//!
//! Each process's version is read on the same worker ([`versions`]).

pub mod versions;

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use crate::app::mcp_routing::PaneInfoScope;
use crate::app::{App, Effect, Wake};
use crate::mcp_cmd::McpResponse;
use crate::pane::tabs::TabEntry;
use crate::state::sessions::AgentKind;
use crate::threads;
use crate::ui::pager::PagerView;
use versions::Version;

/// What spyc knows of a tab without asking anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub number: usize,
    pub label: String,
    /// How its program ended, in words, once it has.
    pub ended: Option<String>,
    pub id: String,
    pub project: String,
    /// The agent's name, `None` for a tab that runs none.
    pub agent: Option<&'static str>,
    pub command: String,
    pub pid: Option<u32>,
    /// Seconds since spyc started the tab's program.
    pub age_secs: u64,
    pub jar: Option<PathBuf>,
    /// The time the view was asked for, as the pager's heading shows it.
    pub asked_at: String,
    /// Seconds since the epoch when the view was asked for: a jar's age is
    /// its `created` from then.
    pub asked_epoch: u64,
    /// spyc started an agent that hasn't ended: its version has a line from the
    /// start, whatever is known of it.
    pub agent_runs: bool,
}

/// What a worker is asked to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// The jar at this socket: its describe.
    Jar(PathBuf),
    /// A jarless tab's foreground group, led by this pid: its command line
    /// and directory.
    Local(u32),
}

/// `Effect::ReadPaneInfo`'s payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneInfoRead {
    pub request: u64,
    pub look: Inquiry,
}

/// A probe, and what tells the versions of the processes it finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inquiry {
    pub probe: Probe,
    pub asks: versions::Asks,
}

/// What a worker read. Each field is empty when it couldn't be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub jar_pid: String,
    pub program_pid: String,
    /// The jar's start, in seconds since the epoch.
    pub created: String,
    pub fg_pid: String,
    pub fg_command: String,
    pub fg_cwd: String,
    /// The program has ended: its pid may be another process's by now.
    pub ended: bool,
    /// The jar's version and build, as spyc's are said.
    pub jar_version: String,
    /// The name of the store's entry the jar runs; empty for one outside it.
    pub jar_build: String,
    /// The jar is of another build than this spyc.
    pub jar_other: bool,
    /// The version of the program spyc started, and of the one in front.
    pub program_version: Version,
    pub fg_version: Version,
}

/// Where the asked part stands.
#[derive(Debug, Clone, PartialEq, Eq)]
// One for each tab asked about, and soon dropped: no gap worth a box.
#[allow(clippy::large_enum_variant)]
pub enum Answer {
    Pending,
    Found(Found),
    /// Nothing to ask: no foreground group could be read on the loop.
    Unknown,
    Failed(String),
    /// Asked, and not answered within this long: an MCP answer doesn't wait
    /// longer ([`crate::mcp_cmd::PANE_INFO_WAIT`]).
    Late(Duration),
}

/// What a worker lands.
pub struct PaneInfoLanded {
    request: u64,
    answer: Answer,
}

/// A project's `:pane-info` reads: where they land, the newest asked, and
/// what spyc knew of its tab then, which a landed read rebuilds the pager from.
#[derive(Default)]
pub struct Flight {
    pub(in crate::app) results: crate::app::landing::Landing<PaneInfoLanded>,
    request: u64,
    facts: Option<(u64, Facts)>,
}

/// A jar's describe, read for what the view shows.
pub fn found_in_describe(fields: &[(String, String)]) -> Found {
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map_or_else(String::new, |(_, v)| v.clone())
    };
    Found {
        jar_pid: field("pid"),
        program_pid: field("program_pid"),
        created: field("created"),
        fg_pid: field("foreground_pid"),
        fg_command: field("foreground_command"),
        fg_cwd: field("foreground_cwd"),
        ended: fields.iter().any(|(k, _)| k == "exit"),
        jar_version: versions::of_jar(&field("jar"), &field("commit")),
        jar_build: field("build"),
        ..Found::default()
    }
}

/// `value`, or `unknown` when it is empty.
const fn or_unknown(value: &str) -> &str {
    if value.is_empty() { "unknown" } else { value }
}

/// The view's lines, from what spyc knows and where the asked part stands.
pub fn lines(facts: &Facts, answer: &Answer) -> Vec<String> {
    let found = match answer {
        Answer::Found(found) => Some(found),
        _ => None,
    };
    let mut out = vec![
        format!("pane-info @ {}", facts.asked_at),
        String::new(),
        format!("spyc:       {}", versions::ours()),
        format!(
            "tab:        [{}] \"{}\"{}",
            facts.number,
            spyc_jar::clean::seen(&facts.label),
            (facts.ended.as_ref()).map_or_default(|end| format!(", {end}"))
        ),
        format!("id:         {}", facts.id),
        format!("project:    {}", spyc_jar::clean::seen(&facts.project)),
        format!("agent:      {}", facts.agent.unwrap_or("none")),
        String::new(),
        format!(
            "started:    {}",
            spyc_jar::clean::seen(&crate::shell::assignments::without_values(&facts.command))
        ),
    ];
    // A jar knows its program's pid and its own start; a taken-back tab's
    // spawn is only when this spyc took it.
    let pid = found
        .map(|f| spyc_jar::clean::seen(&f.program_pid))
        .filter(|p| !p.is_empty())
        .or_else(|| facts.pid.map(|p| p.to_string()));
    let age = found
        .and_then(|f| f.created.parse::<u64>().ok())
        .map_or(facts.age_secs, |created| {
            facts.asked_epoch.saturating_sub(created)
        });
    out.push(format!(
        "  pid {}, started {}",
        pid.as_deref().unwrap_or("unknown"),
        ago(age)
    ));
    let version = match (answer, found) {
        (_, Some(f)) => f.program_version.words(),
        _ if !facts.agent_runs => None,
        (Answer::Pending, _) => Some("(reading)".to_string()),
        (Answer::Late(_), _) => Some("not known yet".to_string()),
        _ => Some("unknown".to_string()),
    };
    out.extend(version.map(|version| format!("  version {version}")));
    out.push(String::new());
    match &facts.jar {
        Some(socket) => {
            out.push(format!(
                "jar:        {}",
                spyc_jar::clean::seen(&socket.display().to_string())
            ));
            out.extend(jar_lines(answer));
        }
        None => out.push("jar:        none".to_string()),
    }
    out.push(String::new());
    out.extend(foreground_lines(answer));
    out
}

/// What the jar says of itself: its pid, its version and build.
fn jar_lines(answer: &Answer) -> [String; 2] {
    let (pid, version) = match answer {
        Answer::Found(f) => {
            let other = if f.jar_other {
                ", not spyc's build"
            } else {
                ""
            };
            let version = or_unknown(&f.jar_version);
            return [
                format!("  pid {}", or_unknown(&spyc_jar::clean::seen(&f.jar_pid))),
                format!("  version {version}{other}"),
            ];
        }
        Answer::Pending => ("(asking the jar)", "(asking the jar)"),
        Answer::Late(_) => ("not known yet", "not known yet"),
        Answer::Unknown | Answer::Failed(_) => ("unknown", "unknown"),
    };
    [format!("  pid {pid}"), format!("  version {version}")]
}

/// The foreground process's lines.
fn foreground_lines(answer: &Answer) -> Vec<String> {
    match answer {
        Answer::Pending => vec!["foreground: (reading)".to_string()],
        Answer::Unknown => vec!["foreground: unknown".to_string()],
        Answer::Late(waited) => vec![format!(
            "foreground: not known yet (no answer within {}s)",
            waited.as_secs()
        )],
        Answer::Failed(why) => vec![format!(
            "foreground: unknown ({})",
            spyc_jar::clean::seen(why)
        )],
        Answer::Found(f) => {
            let mut out = vec![
                format!(
                    "foreground: pid {}",
                    or_unknown(&spyc_jar::clean::seen(&f.fg_pid))
                ),
                format!(
                    "  command:  {}",
                    or_unknown(&spyc_jar::clean::seen(&f.fg_command))
                ),
                format!(
                    "  cwd:      {}",
                    or_unknown(&spyc_jar::clean::seen(&f.fg_cwd))
                ),
            ];
            let version = f.fg_version.words();
            out.extend(version.map(|version| format!("  version:  {version}")));
            out
        }
    }
}

/// `secs` as a reader takes an age in.
fn ago(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s ago"),
        60..3600 => format!("{}m {}s ago", secs / 60, secs % 60),
        _ => format!("{}h {}m ago", secs / 3600, secs % 3600 / 60),
    }
}

/// What the worker reads for `look`. Blocking: run off the loop.
fn read(look: &Inquiry) -> Answer {
    match read_probe(&look.probe) {
        Answer::Found(found) => Answer::Found(with_versions(
            found,
            look.asks.clone(),
            VERSIONS_WAIT,
            versions::fill,
        )),
        answer => answer,
    }
}

/// How long the processes are kept back for their versions: less than
/// [`crate::mcp_cmd::PANE_INFO_WAIT`], so an agent is told of them too.
const VERSIONS_WAIT: Duration = Duration::from_secs(if cfg!(test) { 600 } else { 2 });

/// `found` with the versions that `fill` reads from the agents' files, on a
/// thread of its own: a disk that doesn't answer within `wait` keeps back only
/// them, and they are then said not to be known yet.
fn with_versions(
    found: Found,
    asks: versions::Asks,
    wait: Duration,
    fill: impl FnOnce(&versions::Asks, &mut Found) + Send + 'static,
) -> Found {
    let (tx, rx) = mpsc::channel();
    let mut filled = found.clone();
    let started = threads::refusable(std::thread::Builder::new()).spawn(move || {
        fill(&asks, &mut filled);
        let _ = tx.send(filled);
    });
    let unread = match started.map(|_| rx.recv_timeout(wait)) {
        Ok(Ok(filled)) => return filled,
        Ok(Err(mpsc::RecvTimeoutError::Timeout)) => Version::NotYet,
        Ok(Err(mpsc::RecvTimeoutError::Disconnected)) | Err(_) => Version::Unknown(None),
    };
    Found {
        program_version: if found.ended {
            Version::Unsaid
        } else {
            unread.clone()
        },
        fg_version: unread,
        ..found
    }
}

fn read_probe(probe: &Probe) -> Answer {
    match probe {
        Probe::Jar(socket) => match crate::pane::jar::place::describe(socket) {
            Ok(fields) => Answer::Found(found_in_describe(&fields)),
            Err(e) => {
                use crate::pane::jar::place::{SocketState, socket_state};
                match socket_state(socket) {
                    SocketState::Missing | SocketState::Stale => {
                        Answer::Failed("the jar has gone".into())
                    }
                    SocketState::Live | SocketState::Unknown => {
                        Answer::Failed(format!("the jar didn't answer: {e:#}"))
                    }
                }
            }
        },
        Probe::Local(pid) => Answer::Found(Found {
            fg_pid: pid.to_string(),
            fg_command: spyc_jar::process::command_of(*pid),
            fg_cwd: spyc_jar::process::cwd_of(*pid),
            ..Found::default()
        }),
    }
}

/// `get_pane_info`'s answer: a JSON list with one entry per tab, each the
/// lines `:pane-info` shows for it, blank lines left out.
fn mcp_answer(facts: &[Facts], answers: &[Answer]) -> String {
    let tabs: Vec<Vec<String>> = facts
        .iter()
        .zip(answers)
        .map(|(facts, answer)| {
            let mut view = lines(facts, answer);
            view.retain(|line| !line.is_empty());
            view
        })
        .collect();
    serde_json::to_string(&tabs).unwrap_or_else(|_| "[]".to_string())
}

/// Each look read on its own thread, until every one has answered or `wait`
/// has passed: one not heard from by then is [`Answer::Late`], never a guess.
/// `None` asks nothing and reads [`Answer::Unknown`].
fn read_within(looks: Vec<Option<Inquiry>>, wait: Duration) -> Vec<Answer> {
    let (tx, rx) = mpsc::channel();
    let mut answers = Vec::with_capacity(looks.len());
    for (index, look) in looks.into_iter().enumerate() {
        answers.push(match look {
            Some(look) => {
                let tx = tx.clone();
                let thread = threads::refusable(std::thread::Builder::new());
                let asked = thread.spawn(move || {
                    let _ = tx.send((index, read(&look)));
                });
                match asked {
                    Ok(_) => Answer::Late(wait),
                    Err(e) => Answer::Failed(threads::refused(&e)),
                }
            }
            None => Answer::Unknown,
        });
    }
    drop(tx);
    let deadline = Instant::now() + wait;
    heard_by(&rx, &mut answers, || {
        deadline.saturating_duration_since(Instant::now())
    });
    answers
}

/// Fill `answers` in from `rx` until its senders are all done or `left`, the
/// clock's word on the time remaining, says none is.
fn heard_by(
    rx: &mpsc::Receiver<(usize, Answer)>,
    answers: &mut [Answer],
    mut left: impl FnMut() -> Duration,
) {
    loop {
        match rx.recv_timeout(left()) {
            Ok((index, answer)) => {
                if let Some(slot) = answers.get_mut(index) {
                    *slot = answer;
                }
            }
            Err(_) => return,
        }
    }
}

/// `:pane-info`.
pub(in crate::app) fn cmd_pane_info(app: &mut App, _args: &str) -> Vec<Effect> {
    app.open_pane_info()
}

impl App {
    /// The active tab's view in the pager, and the read that fills it in.
    pub(in crate::app) fn open_pane_info(&mut self) -> Vec<Effect> {
        let Some((facts, look)) = self.active_tab_facts() else {
            self.state
                .flash_info("pane-info: no tab is open (^a c opens one)");
            return Vec::new();
        };
        let flight = &mut self.runtime.project_mut().pane_info;
        flight.request += 1;
        let request = flight.request;
        let answer = if look.is_some() {
            Answer::Pending
        } else {
            Answer::Unknown
        };
        let mut view = PagerView::new_plain("pane-info", lines(&facts, &answer));
        view.saveable = true;
        view.pane_info = Some(request);
        self.runtime.project_mut().pane_info.facts = Some((request, facts));
        self.set_pager(view);
        look.map(|look| Effect::ReadPaneInfo(PaneInfoRead { request, look }))
            .into_iter()
            .collect()
    }

    /// The active tab's facts, and what to ask about it.
    fn active_tab_facts(&self) -> Option<(Facts, Option<Inquiry>)> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        self.tab_facts(tabs.active_index())
    }

    /// The facts of the project's tab at `index`, and what to ask about it.
    fn tab_facts(&self, index: usize) -> Option<(Facts, Option<Inquiry>)> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let entry = tabs.tabs().get(index)?;
        let info = &entry.info;
        let kind = info.agent().kind();
        let jar = entry.pane.jar_socket().map(std::path::Path::to_path_buf);
        let probe = match &jar {
            Some(socket) => Some(Probe::Jar(socket.clone())),
            None => entry.pane.foreground_pgrp().map(Probe::Local),
        };
        let facts = Facts {
            number: index + 1,
            label: info.shown_label(),
            ended: info.end_words(),
            id: info.id.clone(),
            project: self.state.active_project().label(),
            agent: (kind != AgentKind::Other).then(|| crate::agent::profile_for(kind).name()),
            command: info.command.clone(),
            pid: entry.pane.process_id(),
            age_secs: info.spawn_at.elapsed().as_secs(),
            jar,
            asked_at: crate::sysinfo::format_now(),
            asked_epoch: crate::sysinfo::epoch_secs(),
            agent_runs: info.end_words().is_none() && info.named_agent().kind() != AgentKind::Other,
        };
        let look = probe.map(|probe| Inquiry {
            probe,
            asks: self.version_asks(entry),
        });
        Some((facts, look))
    }

    /// What tells the versions of `entry`'s processes, gathered without a read.
    fn version_asks(&self, entry: &TabEntry) -> versions::Asks {
        use crate::pane::jar::store;
        let info = &entry.info;
        let statusline = info.statusline.as_ref().and_then(|(line, at)| {
            let version = line.agy.as_ref()?.version.clone()?;
            Some((version, u64::try_from(at.as_second()).ok()?))
        });
        versions::Asks {
            far: info.far.is_some(),
            program: entry
                .pane
                .process_id()
                .filter(|_| info.end_words().is_none()),
            launched: info.named_agent().kind(),
            claude_home: self.claude_home_lookup(entry),
            codex: info.codex_home.clone().zip(info.codex_session_id.clone()),
            statusline,
            jar: entry.pane.jar_socket().map(std::path::Path::to_path_buf),
            entry: match store::ready() {
                Some(store::Binary::Entry(at)) => Some(at),
                _ => None,
            },
        }
    }

    /// `Effect::ReadPaneInfo`'s executor half: the read, on a detached worker.
    pub(in crate::app) fn spawn_pane_info_read(&self, read_it: PaneInfoRead) {
        let PaneInfoRead { request, look } = read_it;
        let sender = self
            .runtime
            .project()
            .pane_info
            .results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::PaneInfo);
        let cooking = self.start_cooking();
        crate::app::landing::spawn_worker(
            sender,
            move || {
                let _cooking = cooking;
                PaneInfoLanded {
                    request,
                    answer: read(&look),
                }
            },
            move |message| PaneInfoLanded {
                request,
                answer: Answer::Failed(format!("the read stopped: {message}")),
            },
        );
    }

    /// `get_pane_info` (#2244), in the project the call reads: the facts of
    /// the tabs `scope` names, gathered here, and a worker that asks their
    /// jars and processes, waits for them at most
    /// [`crate::mcp_cmd::PANE_INFO_WAIT`] and answers `reply` with the
    /// `:pane-info` view of each.
    pub(in crate::app) fn answer_pane_info(
        &self,
        scope: PaneInfoScope,
        reply: Sender<McpResponse>,
    ) {
        let ids: Vec<&str> = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or_else(Vec::new, |tabs| {
                tabs.tabs().iter().map(|t| t.info.id.as_str()).collect()
            });
        let indexes: Vec<usize> = match &scope {
            PaneInfoScope::All => (0..ids.len()).collect(),
            PaneInfoScope::Tab(id) => ids.iter().position(|t| t == id).into_iter().collect(),
        };
        let asked: Vec<(Facts, Option<Inquiry>)> = indexes
            .into_iter()
            .filter_map(|index| self.tab_facts(index))
            .collect();
        if asked.is_empty() {
            let message = match scope {
                PaneInfoScope::All => "no pane tab is open in this project".to_string(),
                PaneInfoScope::Tab(id) => format!("no pane with id {id} (closed?)"),
            };
            let _ = reply.send(McpResponse::Error { message });
            return;
        }
        let cooking = self.start_cooking();
        let refusal = reply.clone();
        let thread = threads::refusable(std::thread::Builder::new());
        let started = thread.spawn(move || {
            let _cooking = cooking;
            let (facts, looks): (Vec<Facts>, Vec<Option<Inquiry>>) = asked.into_iter().unzip();
            let answers = read_within(looks, crate::mcp_cmd::PANE_INFO_WAIT);
            let _ = reply.send(McpResponse::Ok {
                message: mcp_answer(&facts, &answers),
            });
        });
        if let Err(e) = started {
            let message = threads::refused(&e);
            let _ = refusal.send(McpResponse::Error { message });
        }
    }

    /// Pre-recv drain: fill in the `:pane-info` pager a landed read was for,
    /// while it is in view. Whether the frame changed.
    pub(in crate::app) fn apply_pane_info_reads(&mut self) -> bool {
        let mut changed = false;
        let flight = &mut self.runtime.project_mut().pane_info;
        for landed in flight.results.drain() {
            let Some((_, facts)) = flight
                .facts
                .as_ref()
                .filter(|(asked, _)| *asked == landed.request)
            else {
                continue;
            };
            let Some(view) = self.view.project_mut().pager.as_mut() else {
                continue;
            };
            if view.pane_info != Some(landed.request) {
                continue;
            }
            view.lines = PagerView::new_plain("pane-info", lines(facts, &landed.answer)).lines;
            view.clamp_state_to_lines();
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(jar: Option<&str>) -> Facts {
        Facts {
            number: 2,
            label: "build".into(),
            ended: None,
            id: "p-7".into(),
            project: "demo".into(),
            agent: None,
            command: "zsh".into(),
            pid: Some(4100),
            age_secs: 75,
            jar: jar.map(PathBuf::from),
            asked_at: "2026-01-02 03:04:05 UTC".into(),
            asked_epoch: 10_000,
            agent_runs: false,
        }
    }

    /// An agent's tab, its command that agent's.
    fn agent_facts(jar: Option<&str>) -> Facts {
        Facts {
            agent: Some("claude"),
            command: "claude".into(),
            agent_runs: true,
            ..facts(jar)
        }
    }

    fn look(probe: Probe) -> Inquiry {
        Inquiry {
            probe,
            asks: versions::Asks::default(),
        }
    }

    fn found() -> Found {
        Found {
            fg_pid: "4200".into(),
            fg_command: "make test".into(),
            fg_cwd: "/work/demo".into(),
            ..Found::default()
        }
    }

    fn text(facts: &Facts, answer: &Answer) -> String {
        lines(facts, answer).join("\n")
    }

    /// An agent reads this view of every tab of its project.
    #[test]
    fn the_command_is_shown_without_its_settings() {
        let mut facts = facts(None);
        facts.command = "KEY=hunter2 zsh".into();
        let shown = text(&facts, &Answer::Unknown);
        assert!(shown.contains("started:    KEY=… zsh"), "{shown}");
    }

    #[test]
    fn a_describe_gives_the_jar_its_program_and_the_foreground() {
        let fields: Vec<(String, String)> = [
            ("id", "j1"),
            ("pid", "900"),
            ("program_pid", "901"),
            ("created", "9000"),
            ("foreground_pid", "950"),
            ("foreground_command", "vim notes.md"),
            ("foreground_cwd", "/work"),
            ("jar", "3.0.1 /store/a b/spyc-jar"),
            ("build", "3.0.1-0123456789ab"),
            ("commit", "0123abc"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(
            found_in_describe(&fields),
            Found {
                jar_pid: "900".into(),
                program_pid: "901".into(),
                created: "9000".into(),
                fg_pid: "950".into(),
                fg_command: "vim notes.md".into(),
                fg_cwd: "/work".into(),
                jar_version: "3.0.1 (0123abc)".into(),
                jar_build: "3.0.1-0123456789ab".into(),
                ..Found::default()
            }
        );
        let ended = found_in_describe(&[("exit".into(), "0".into())]);
        assert!(ended.ended, "its program's pid may be anyone's");
        assert_eq!(found_in_describe(&[]), Found::default(), "an old jar's");
    }

    /// What spyc holds shows before anything is answered, and the asked part
    /// says it's coming.
    #[test]
    fn a_pending_view_shows_what_spyc_knows_and_waits_for_the_rest() {
        let shown = text(&facts(None), &Answer::Pending);
        for want in [
            "tab:        [2] \"build\"",
            "id:         p-7",
            "project:    demo",
            "agent:      none",
            "started:    zsh",
            "pid 4100, started 1m 15s ago",
            "jar:        none",
            "foreground: (reading)",
        ] {
            assert!(shown.contains(want), "{want:?} missing from:\n{shown}");
        }
    }

    #[test]
    fn a_landed_answer_fills_in_the_foreground() {
        let shown = text(&facts(None), &Answer::Found(found()));
        for want in [
            "foreground: pid 4200",
            "command:  make test",
            "cwd:      /work/demo",
        ] {
            assert!(shown.contains(want), "{want:?} missing from:\n{shown}");
        }
        assert!(!shown.contains("(reading)"), "{shown}");
    }

    /// A jarred tab's program pid and age are the jar's: a tab taken back
    /// from its jar was spawned, as this spyc sees it, only when taken.
    #[test]
    fn a_jarred_tab_shows_its_jar_and_the_jars_word_on_its_program() {
        let socket = "/run/jars/j1.sock";
        let pending = text(&facts(Some(socket)), &Answer::Pending);
        assert!(
            pending.contains("jar:        /run/jars/j1.sock"),
            "{pending}"
        );
        assert!(pending.contains("pid (asking the jar)"), "{pending}");
        let answered = Found {
            jar_pid: "900".into(),
            program_pid: "901".into(),
            created: "6400".into(),
            ..found()
        };
        let shown = text(&facts(Some(socket)), &Answer::Found(answered));
        assert!(shown.contains("  pid 900"), "the jar's pid:\n{shown}");
        assert!(
            shown.contains("pid 901, started 1h 0m ago"),
            "the program's, by the jar:\n{shown}"
        );
    }

    #[test]
    fn a_failed_read_says_why_and_unread_fields_say_unknown() {
        let failed = text(&facts(Some("/j.sock")), &Answer::Failed("no answer".into()));
        assert!(
            failed.contains("foreground: unknown (no answer)"),
            "{failed}"
        );
        assert!(failed.contains("  pid unknown"), "{failed}");
        let blank = text(&facts(None), &Answer::Found(Found::default()));
        assert!(blank.contains("command:  unknown"), "{blank}");
        let none = text(&facts(None), &Answer::Unknown);
        assert!(none.contains("foreground: unknown"), "{none}");
    }

    /// The line after the one that starts with `start`, and the `more` after it.
    fn below<'a>(shown: &'a str, start: &str, more: usize) -> Vec<&'a str> {
        let mut lines = shown.lines().skip_while(|l| !l.starts_with(start));
        assert!(lines.next().is_some(), "no {start:?} line in:\n{shown}");
        lines.take(1 + more).collect()
    }

    /// Each version is on a line of its own under the process it is of, and
    /// spyc's at the top.
    #[test]
    fn each_process_is_shown_with_its_version() {
        let answered = Answer::Found(Found {
            jar_pid: "900".into(),
            jar_version: "3.0.1 (0123abc)".into(),
            program_version: Version::Known("2.1.354".into()),
            fg_version: Version::Known("node 22.1.0".into()),
            ..found()
        });
        let shown = text(&agent_facts(Some("/j.sock")), &answered);
        let spyc = format!("spyc:       {}", crate::VERSION);
        assert!(shown.lines().any(|l| l == spyc), "{shown}");
        assert_eq!(
            below(&shown, "started:", 1)[1],
            "  version 2.1.354",
            "{shown}"
        );
        assert_eq!(
            below(&shown, "jar:", 1),
            ["  pid 900", "  version 3.0.1 (0123abc)"],
            "{shown}"
        );
        assert_eq!(
            below(&shown, "foreground:", 2)[2],
            "  version:  node 22.1.0",
            "{shown}"
        );
    }

    #[test]
    fn a_jar_of_another_build_is_said_to_be() {
        let other = Answer::Found(Found {
            jar_version: "3.0.1 (0123abc)".into(),
            jar_other: true,
            ..found()
        });
        let shown = text(&facts(Some("/j.sock")), &other);
        let want = "  version 3.0.1 (0123abc), not spyc's build";
        assert!(shown.lines().any(|l| l == want), "{shown}");
    }

    /// An agent's version that nothing tells is said to be unknown; an ordinary
    /// program has no line.
    #[test]
    fn an_unknown_version_is_said_only_of_an_agent() {
        let unknown = Answer::Found(Found {
            program_version: Version::Unknown(Some("codex")),
            fg_version: Version::Unknown(None),
            ..found()
        });
        let shown = text(&agent_facts(None), &unknown);
        assert!(shown.contains("\n  version unknown (codex)\n"), "{shown}");
        assert!(shown.ends_with("\n  version:  unknown"), "{shown}");
        let ordinary = text(&facts(None), &Answer::Found(found()));
        assert!(!ordinary.contains("version"), "{ordinary}");
    }

    /// Before the answer, and without one, an agent's version and the jar's are
    /// said not to be known, in the words of the lines beside them.
    #[test]
    fn a_version_not_read_says_so() {
        for (answer, program, jar) in [
            (Answer::Pending, "(reading)", "(asking the jar)"),
            (
                Answer::Late(Duration::from_secs(3)),
                "not known yet",
                "not known yet",
            ),
            (Answer::Failed("no answer".into()), "unknown", "unknown"),
        ] {
            let shown = text(&agent_facts(Some("/j.sock")), &answer);
            let started = below(&shown, "started:", 1)[1];
            assert_eq!(started, format!("  version {program}"), "{shown}");
            let jar_says = below(&shown, "jar:", 1)[1];
            assert_eq!(jar_says, format!("  version {jar}"), "{shown}");
            let shell = text(&facts(None), &answer);
            assert!(!shell.contains("version"), "{shell}");
        }
    }

    /// A jar whose socket has gone is said to have gone, not to have failed
    /// to answer.
    #[test]
    fn a_jar_whose_socket_has_gone_reads_as_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let read = read(&look(Probe::Jar(tmp.path().join("gone.sock"))));
        assert_eq!(read, Answer::Failed("the jar has gone".into()));
    }

    /// An MCP answer that stopped waiting says the foreground isn't known
    /// yet, never shows it as read or as `(reading)`.
    #[test]
    fn a_late_answer_says_the_foreground_is_not_known_yet() {
        let late = Answer::Late(Duration::from_secs(3));
        let shown = text(&facts(Some("/j.sock")), &late);
        assert!(
            shown.contains("foreground: not known yet (no answer within 3s)"),
            "{shown}"
        );
        assert!(shown.contains("  pid not known yet"), "{shown}");
        assert!(
            shown.contains("pid 4100, started"),
            "spyc's own pid:\n{shown}"
        );
        assert!(!shown.contains("(reading)"), "{shown}");
    }

    /// Once the clock says no time is left, the wait ends with what has been
    /// heard: a probe that answered is filled in, one still silent (its
    /// sender open) stays late.
    #[test]
    fn the_wait_ends_when_its_time_runs_out_keeping_what_was_heard() {
        let (tx, rx) = mpsc::channel();
        let wait = Duration::from_secs(3);
        let mut answers = vec![Answer::Late(wait), Answer::Late(wait), Answer::Unknown];
        tx.send((0, Answer::Found(found()))).unwrap();
        heard_by(&rx, &mut answers, || Duration::ZERO);
        assert_eq!(
            answers,
            vec![Answer::Found(found()), Answer::Late(wait), Answer::Unknown]
        );
        drop(tx);
    }

    /// A disk that doesn't answer keeps back the versions that are read from it,
    /// and nothing else: the processes are shown, as they were without them.
    #[test]
    fn versions_slow_to_read_dont_keep_the_processes_back() {
        let (answer, held) = mpsc::channel::<()>();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let asks = versions::Asks::default();
            let shown = with_versions(found(), asks, Duration::ZERO, move |_, _| {
                let _ = held.recv();
            });
            let _ = tx.send(shown);
        });
        let mut patience = crate::patience::Patience::new("the processes, without versions");
        let shown = loop {
            if let Ok(shown) = rx.try_recv() {
                break text(&agent_facts(None), &Answer::Found(shown));
            }
            patience.tick(|| "the versions keep them back".to_owned());
            std::thread::sleep(Duration::from_millis(10));
        };
        drop(answer);
        assert!(shown.contains("foreground: pid 4200\n"), "{shown}");
        assert!(shown.contains("\n  version not known yet\n"), "{shown}");
        assert!(shown.ends_with("\n  version:  not known yet"), "{shown}");
    }

    /// What a jar says is another program's text, its pids too.
    #[test]
    fn no_pid_a_jar_says_breaks_a_line() {
        let hostile = Answer::Found(Found {
            jar_pid: "1\n\u{1b}[2Ja".into(),
            program_pid: "2\n\u{1b}[2Jb".into(),
            fg_pid: "3\n\u{1b}[2Jc".into(),
            ..found()
        });
        for line in lines(&facts(Some("/j.sock")), &hostile) {
            assert!(!line.contains(char::is_control), "{line:?}");
        }
    }

    /// A probe is read, off the caller's thread, into its own slot.
    #[test]
    fn each_probe_is_read_into_its_slot() {
        let answers = read_within(
            vec![None, Some(look(Probe::Local(std::process::id())))],
            Duration::from_secs(600),
        );
        assert_eq!(answers[0], Answer::Unknown);
        assert!(
            matches!(&answers[1], Answer::Found(f) if f.fg_pid == std::process::id().to_string()),
            "{answers:?}"
        );
    }

    #[test]
    fn an_age_reads_in_the_largest_units_that_fit() {
        assert_eq!(ago(0), "0s ago");
        assert_eq!(ago(59), "59s ago");
        assert_eq!(ago(60), "1m 0s ago");
        assert_eq!(ago(3599), "59m 59s ago");
        assert_eq!(ago(3600 * 26 + 120), "26h 2m ago");
    }

    #[test]
    fn with_no_tab_open_it_says_so_and_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        assert!(app.dispatch_command("pane-info").is_empty());
        assert_eq!(
            app.flash_text(),
            Some("pane-info: no tab is open (^a c opens one)")
        );
        assert!(app.view.project().pager.is_none());
    }

    /// The tab's menu offers the view.
    #[test]
    fn the_tab_menu_has_an_info_row() {
        use crate::keymap::menu::{TabFacts, Target, menu_for};
        use crate::keymap::resolver::ChordEntry;
        let rows = menu_for(Target::PaneTab(TabFacts {
            is_shell: true,
            can_fork: false,
            fork_source: false,
            exited: true,
            held: false,
        }));
        assert!(
            rows.iter()
                .any(|row| row.keys() == ":pane-info" && row.label().starts_with("info")),
            "{:?}",
            rows.iter().map(ChordEntry::keys).collect::<Vec<_>>()
        );
    }
}
