//! A quit's end of the tabs still starting (owner ruling 93): `:q`, and
//! `spyc shutdown`, end every tab's program, a tab whose start is still on
//! its worker included, as they end a landed tab's.
//!
//! By then the teardown has ended each tab's stand-in, which tells its start
//! the tab wants nothing (`jar::Watch::wanted`): a start not yet past its
//! jar's welcome gives up and ends that jar itself. The teardown then waits
//! for every start to land, with no clock of its own: each wait a start makes
//! ends once its tab is gone or at that wait's own bound, and
//! `landing::spawn_worker` lands what every start returns, a panic's
//! included. A pane that lands is ended as a landed tab's is, and its jar is
//! sent what spyc queued for it.
//!
//! A start that lands no pane may leave a program running: one it was to take
//! back from its old jar, or a restart's to end first, as while it waits for
//! a slow `spyc-jar` (#1926). That program is ended through its own jar
//! (`jar::LeftJar`), for a quit and for a tab closed meanwhile alike, unless
//! an open tab has that jar since. A quit and a handover wait for it, and name
//! one whose jar doesn't answer (`App::see_closes_out`).
//!
//! The quit saved the session before all this, each of those tabs as one still
//! starting, which a restore can't start again. What each start landed with is
//! then saved in its place (`sessions::tab_ends`, #2605).

use crate::pane::earlier::{Earlier, Forget};
use crate::state::sessions::{SavedProgramState, TabEnd};

use super::{App, Pane, PaneStart, ProjectId, Taking, jar};

impl App {
    /// End the program of every tab whose start was in flight at the quit,
    /// once its start lands. How many were ended.
    pub(in crate::app) fn end_starts_in_flight(&mut self) -> usize {
        let mut ended: Vec<(String, Pane)> = Vec::new();
        let mut ends = Vec::new();
        let mut said = false;
        loop {
            for start in self.runtime.pane_starts.drain() {
                if let Some(pane) = self.end_landed_start(start, &mut ends) {
                    ended.push(pane);
                }
            }
            let left = self.runtime.pane_starts.awaited();
            if left == 0 {
                break;
            }
            if !said {
                said = true;
                crate::stderr_capture::say(format_args!(
                    "spyc: waiting for {left} tab(s) still starting, to end them…"
                ));
                self.state.note_event(&format!(
                    "quit: waiting for {left} tab(s) still starting, to end them"
                ));
                self.flush_events();
            }
            self.runtime.pane_starts.wait_for_one();
        }
        let until = std::time::Instant::now() + crate::pane::jar::WRITE_STALL;
        for (label, pane) in &ended {
            super::super::run::send_its_queue(label, &pane.host, until, &mut std::io::stderr());
        }
        self.save_how_tabs_ended(&ends);
        ended.len()
    }

    /// Say in the saved session what each start in flight at the quit landed
    /// with.
    fn save_how_tabs_ended(&self, ends: &[TabEnd]) {
        let Some(id) = self.state.session_id else {
            return;
        };
        if ends.is_empty() || self.session_out_of_hand() {
            return;
        }
        if let Err(e) = crate::state::sessions::say_how_tabs_ended(id, ends) {
            crate::stderr_capture::say(format_args!(
                "spyc: the saved session still has tabs this quit ended as starting, which \
                 `spyc -r` won't start again: {e:#}"
            ));
        }
    }

    /// End, off the loop, what every tab closed while it started has started:
    /// a handover's, which leaves an open tab's start as it is. The wait is
    /// the start's own, as [`Self::end_starts_in_flight`]'s is.
    pub(in crate::app) fn end_closed_tabs_starts(&mut self, leaving: &str) {
        let mut open = Vec::new();
        let mut said = false;
        loop {
            for start in self.runtime.pane_starts.drain() {
                let stands = |e: &crate::pane::TabEntry| e.pane.stands_in_for(&start.start);
                if (self.runtime.every_tab_set()).any(|(_, tabs)| tabs.tabs().iter().any(stands)) {
                    open.push(start);
                } else {
                    self.end_unwanted_start(start.pane, start.left);
                }
            }
            let starting = (self.runtime.every_tab_set())
                .flat_map(|(_, tabs)| tabs.tabs())
                .filter(|e| e.pane.starting())
                .count();
            if self.runtime.pane_starts.awaited() <= starting.saturating_sub(open.len()) {
                break;
            }
            if !std::mem::replace(&mut said, true) {
                self.say_it_waits(leaving, "a closed tab still starting, to end it");
            }
            self.runtime.pane_starts.wait_for_one();
        }
        self.runtime.pane_starts.put_back(open);
    }

    /// The socket of the jar the tab `tab` starts.
    pub(super) fn own_socket(&self, tab: &str) -> std::path::PathBuf {
        let place = self.runtime.jar_place.as_ref();
        place.map_or_else(|| jar::place::this_users_socket(tab), |p| p.socket(tab))
    }

    /// The jar the start `taking` of the tab `tab`, running `command`, takes
    /// back or ends first, and what names the tab; `known`, that jar as a
    /// process and its program.
    pub(super) fn left_by(
        &self,
        taking: &Taking,
        tab: &str,
        command: &str,
        known: (Option<jar::JarProcess>, Option<jar::JarProcess>),
    ) -> Option<(String, jar::LeftJar)> {
        let (socket, process) = match taking {
            Taking::Start {
                restoring: Some(saved),
                replacing: None,
                ..
            } => jar::jar_of(saved, self.own_socket(tab)),
            _ => (taking.socket()?.to_path_buf(), known.0),
        };
        // The program is that jar's only where the record names both.
        let program = known.1.filter(|_| process.is_some());
        let left = self.left_jar(socket, process, program)?;
        let command = crate::shell::assignments::without_values(command);
        Some((
            format!("tab {}", spyc_jar::clean::shown_name(&command)),
            left,
        ))
    }

    /// The jar at `socket`, to end what `program` it holds.
    pub(in crate::app) fn left_jar(
        &self,
        socket: std::path::PathBuf,
        process: Option<jar::JarProcess>,
        program: Option<jar::JarProcess>,
    ) -> Option<jar::LeftJar> {
        let tokens = match &self.runtime.jar_place {
            Some(place) => place.tokens.clone(),
            None => jar::place::tokens_dir().ok()?,
        };
        Some(jar::LeftJar {
            socket,
            process,
            program,
            tokens,
        })
    }

    /// End what a start no tab waits for has: the pane it launched, and the
    /// program in the jar it was to take back when it has none, unless an
    /// open tab has that jar, as a restart in the start's place does.
    pub(in crate::app) fn end_unwanted_start(
        &self,
        pane: anyhow::Result<Pane>,
        left: Option<(String, jar::LeftJar)>,
    ) {
        let left = left.filter(|_| pane.as_ref().map_or(true, Pane::detached));
        if let Ok(pane) = pane {
            pane.shutdown_detached(super::END_WAIT, super::A_CLOSED_TAB.into(), self.closes());
        }
        if let Some((what, left)) = left {
            self.end_left_jar(what, left);
        }
    }

    /// End the program in the jar `left` names, off the loop, unless an open
    /// tab has that jar.
    pub(in crate::app) fn end_left_jar(&self, what: String, left: jar::LeftJar) {
        let has = |e: &crate::pane::TabEntry| e.pane.jar_socket() == Some(left.socket.as_path());
        if !(self.runtime.every_tab_set()).any(|(_, tabs)| tabs.tabs().iter().any(has)) {
            self.closes().end_in_its_jar(what, left);
        }
    }

    /// End the program `start` started, as the teardown ends a landed
    /// tab's: the pane, named for its tab, when it started one. One it was to
    /// take back, and didn't, is ended in its own jar meanwhile. An open tab's
    /// end goes in `ends`.
    fn end_landed_start(
        &mut self,
        start: PaneStart,
        ends: &mut Vec<TabEnd>,
    ) -> Option<(String, Pane)> {
        let label = self.starting_label(start.project, &start.tab);
        if start.pane.as_ref().map_or(true, Pane::detached) {
            ends.extend(self.nothing_landed(&start));
        }
        let named = label.as_ref().map(|label| format!("tab {label}"));
        let label = label.unwrap_or_else(|| "a closed tab".to_string());
        if start.pane.as_ref().map_or(true, Pane::detached)
            && let Some((what, left)) = start.left
        {
            self.state.note_event(&format!(
                "quit: {label}, not yet taken back, to end in its jar at {}",
                left.socket.display()
            ));
            self.closes().end_in_its_jar(named.unwrap_or(what), left);
        }
        let mut pane = start.pane.ok()?;
        super::super::run::end_at_quit(&label, &mut pane.host);
        if !pane.detached() {
            let facts = pane.host.jar_facts();
            ends.push(TabEnd {
                tab: start.tab,
                state: pane.program_state(),
                ran_in: (pane.jar_socket())
                    .map(|socket| (socket.to_path_buf(), facts.process, facts.looks_for())),
            });
        }
        let how = pane.exit_status().map_or_else(
            || "no exit came".to_string(),
            |s| crate::pane::pty_host::ProgramEnd::of(s).to_string(),
        );
        self.state
            .note_event(&format!("quit: {label}, still starting, ended — {how}"));
        Some((label, pane))
    }

    /// What a save says of an open tab whose `start` landed no program of its
    /// own; `None` where the start may have run one that nothing names.
    fn nothing_landed(&self, start: &PaneStart) -> Option<TabEnd> {
        let (_, tabs) = (self.runtime.every_tab_set()).find(|(p, _)| *p == start.project)?;
        let tab = tabs.tabs().iter().find(|e| e.info.id == start.tab)?;
        let left = start.left.as_ref().map(|(_, left)| left);
        let (state, program) = still_had(&tab.pane.host.forget, start.kept, left)?;
        Some(TabEnd {
            tab: start.tab.clone(),
            state,
            ran_in: program
                .and(left)
                .map(|left| (left.socket.clone(), left.process, program)),
        })
    }

    /// The label of `project`'s tab `tab`, as the teardown names it; `None`
    /// for one closed.
    fn starting_label(&self, project: ProjectId, tab: &str) -> Option<String> {
        self.runtime
            .every_tab_set()
            .filter(|(p, _)| *p == project)
            .find_map(|(_, tabs)| tabs.tabs().iter().find(|e| e.info.id == tab))
            .map(|e| e.info.shown_label())
    }
}

/// The program a tab has once a start in its place, which `forget` followed,
/// ran none: the one in the jar `left`, for a restore to look for before it
/// starts the tab again, or none. `None` where that can't be told of the
/// `kept` one.
fn still_had(
    forget: &Forget,
    kept: Earlier,
    left: Option<&jar::LeftJar>,
) -> Option<(SavedProgramState, Option<jar::JarProcess>)> {
    if forget.forgot() {
        return None;
    }
    if !forget.untouched() {
        return Some((SavedProgramState::Ended, None));
    }
    match (left.map(|left| left.program), kept) {
        (Some(program), _) if kept.told() => Some((SavedProgramState::ToldToEnd, Some(program?))),
        (Some(program), _) => Some((SavedProgramState::Running, Some(program?))),
        (None, Earlier::None | Earlier::Ended) => Some((SavedProgramState::Ended, None)),
        (None, Earlier::Ran { .. } | Earlier::Unknown { .. } | Earlier::Starting { .. }) => None,
    }
}
