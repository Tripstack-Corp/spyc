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

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use crate::app::mcp_routing::PaneInfoScope;
use crate::app::{App, Effect, Wake};
use crate::mcp_cmd::McpResponse;
use crate::state::sessions::AgentKind;
use crate::threads;
use crate::ui::pager::PagerView;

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
    pub probe: Probe,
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
}

/// Where the asked part stands.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        .map(|f| f.program_pid.clone())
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
    out.push(String::new());
    match &facts.jar {
        Some(socket) => {
            out.push(format!(
                "jar:        {}",
                spyc_jar::clean::seen(&socket.display().to_string())
            ));
            out.push(match (answer, found) {
                (_, Some(f)) => format!("  pid {}", or_unknown(&f.jar_pid)),
                (Answer::Pending, _) => "  pid (asking the jar)".to_string(),
                (Answer::Late(_), _) => "  pid not known yet".to_string(),
                _ => "  pid unknown".to_string(),
            });
        }
        None => out.push("jar:        none".to_string()),
    }
    out.push(String::new());
    out.extend(foreground_lines(answer));
    out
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
        Answer::Found(f) => vec![
            format!("foreground: pid {}", or_unknown(&f.fg_pid)),
            format!(
                "  command:  {}",
                or_unknown(&spyc_jar::clean::seen(&f.fg_command))
            ),
            format!(
                "  cwd:      {}",
                or_unknown(&spyc_jar::clean::seen(&f.fg_cwd))
            ),
        ],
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

/// What the worker reads for `probe`. Blocking: run off the loop.
fn read(probe: &Probe) -> Answer {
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

/// Each probe read on its own thread, until every one has answered or `wait`
/// has passed: one not heard from by then is [`Answer::Late`], never a guess.
/// `None` asks nothing and reads [`Answer::Unknown`].
fn read_within(probes: Vec<Option<Probe>>, wait: Duration) -> Vec<Answer> {
    let (tx, rx) = mpsc::channel();
    let mut answers = Vec::with_capacity(probes.len());
    for (index, probe) in probes.into_iter().enumerate() {
        answers.push(match probe {
            Some(probe) => {
                let tx = tx.clone();
                let thread = threads::refusable(std::thread::Builder::new());
                let asked = thread.spawn(move || {
                    let _ = tx.send((index, read(&probe)));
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
        let Some((facts, probe)) = self.active_tab_facts() else {
            self.state
                .flash_info("pane-info: no tab is open (^a c opens one)");
            return Vec::new();
        };
        let flight = &mut self.runtime.project_mut().pane_info;
        flight.request += 1;
        let request = flight.request;
        let answer = if probe.is_some() {
            Answer::Pending
        } else {
            Answer::Unknown
        };
        let mut view = PagerView::new_plain("pane-info", lines(&facts, &answer));
        view.saveable = true;
        view.pane_info = Some(request);
        self.runtime.project_mut().pane_info.facts = Some((request, facts));
        self.set_pager(view);
        probe
            .map(|probe| Effect::ReadPaneInfo(PaneInfoRead { request, probe }))
            .into_iter()
            .collect()
    }

    /// The active tab's facts, and what to ask about it.
    fn active_tab_facts(&self) -> Option<(Facts, Option<Probe>)> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        self.tab_facts(tabs.active_index())
    }

    /// The facts of the project's tab at `index`, and what to ask about it.
    fn tab_facts(&self, index: usize) -> Option<(Facts, Option<Probe>)> {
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
        };
        Some((facts, probe))
    }

    /// `Effect::ReadPaneInfo`'s executor half: the read, on a detached worker.
    pub(in crate::app) fn spawn_pane_info_read(&self, read_it: PaneInfoRead) {
        let PaneInfoRead { request, probe } = read_it;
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
                    answer: read(&probe),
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
        let asked: Vec<(Facts, Option<Probe>)> = indexes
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
            let (facts, probes): (Vec<Facts>, Vec<Option<Probe>>) = asked.into_iter().unzip();
            let answers = read_within(probes, crate::mcp_cmd::PANE_INFO_WAIT);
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
            }
        );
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

    /// A jar whose socket has gone is said to have gone, not to have failed
    /// to answer.
    #[test]
    fn a_jar_whose_socket_has_gone_reads_as_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let read = read(&Probe::Jar(tmp.path().join("gone.sock")));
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

    /// A probe is read, off the caller's thread, into its own slot.
    #[test]
    fn each_probe_is_read_into_its_slot() {
        let answers = read_within(
            vec![None, Some(Probe::Local(std::process::id()))],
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
