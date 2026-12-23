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

use super::{App, Pane, PaneStart, ProjectId};

impl App {
    /// End the program of every tab whose start was in flight at the quit,
    /// once its start lands. How many were ended.
    pub(in crate::app) fn end_starts_in_flight(&mut self) -> usize {
        let mut ended: Vec<(String, Pane)> = Vec::new();
        let mut said = false;
        loop {
            for start in self.runtime.pane_starts.drain() {
                if let Some(pane) = self.end_landed_start(start) {
                    ended.push(pane);
                }
            }
            let left = self.runtime.pane_starts.awaited();
            if left == 0 {
                break;
            }
            if !said {
                said = true;
                eprintln!("spyc: waiting for {left} tab(s) still starting, to end them…");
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
        ended.len()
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
                } else if let Ok(pane) = start.pane {
                    let what = super::A_CLOSED_TAB.to_string();
                    pane.shutdown_detached(super::END_WAIT, what, self.closes());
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

    /// End the program `start` started, as the teardown ends a landed
    /// tab's: the pane, named for its tab, when it started one.
    fn end_landed_start(&mut self, start: PaneStart) -> Option<(String, Pane)> {
        let mut pane = start.pane.ok()?;
        let label = self.starting_label(start.project, &start.tab);
        super::super::run::end_at_quit(&label, &mut pane.host);
        let how = pane.exit_status().map_or_else(
            || "no exit came".to_string(),
            |s| crate::pane::pty_host::ProgramEnd::of(s).to_string(),
        );
        self.state
            .note_event(&format!("quit: {label}, still starting, ended — {how}"));
        Some((label, pane))
    }

    /// The label of `project`'s tab `tab`, as the teardown names it.
    fn starting_label(&self, project: ProjectId, tab: &str) -> String {
        self.runtime
            .every_tab_set()
            .filter(|(p, _)| *p == project)
            .find_map(|(_, tabs)| tabs.tabs().iter().find(|e| e.info.id == tab))
            .map_or_else(|| "a closed tab".to_string(), |e| e.info.shown_label())
    }
}
