//! What a restore says of the codex and zot tabs it starts fresh because their
//! conversations were never learned (`ResumeAction::Unlearned`, #2680): one
//! line for all of them, and a line each in the session's log.

use crate::agent::unlearned;
use crate::app::App;
use crate::pane::earlier::Earlier;
use crate::state::sessions::{AgentKind, SavedTab};

/// A project's agents started fresh so.
#[derive(Default)]
pub(in crate::app) struct FreshStarts {
    /// Those no line has counted yet.
    uncounted: Vec<AgentKind>,
    /// Those the last restore's line counted, and any that landed since.
    counted: Vec<AgentKind>,
}

impl App {
    /// Log the fresh start of the tab just opened from `tab`, once its program
    /// has started, and count it for the restore's line. One whose program may
    /// still run is counted if it lands started again.
    pub(super) fn starts_unlearned(&mut self, tab: &SavedTab) {
        let ended = !self.in_its_jar(tab) && Earlier::of_saved(tab).shown_ended().is_ok();
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let Some(entry) = tabs.and_then(|tabs| tabs.tabs_mut().last_mut()) else {
            return;
        };
        entry.info.started_fresh = true;
        let kind = entry.info.launched_agent().kind();
        let label = entry.info.shown_label();
        let note = format!("{label}: started fresh: {}", unlearned::why(kind));
        if entry.pane.starting() {
            entry.info.when_started.push((note, false));
            entry.info.counts_if_started = !ended;
        } else if entry.pane.process_id().is_some() {
            self.state.note_event(&note);
        }
        if ended {
            self.landed_fresh(kind);
        }
    }

    /// `line`, a restore's own, with what there is to say of its fresh starts.
    pub(in crate::app) fn with_fresh_starts(&mut self, line: String) -> String {
        match self.fresh_starts() {
            Some(fresh) => format!("{line}; {fresh}"),
            None => line,
        }
    }

    /// The line for the fresh starts of the restore that ends now, in every
    /// project of it.
    pub(in crate::app) fn fresh_starts(&mut self) -> Option<String> {
        for (_, project) in self.runtime.every_project_mut() {
            project.fresh_starts.counted.clear();
        }
        self.count_fresh()
    }

    /// The line for every fresh start counted, and those not yet.
    fn count_fresh(&mut self) -> Option<String> {
        let mut kinds = Vec::new();
        for (_, project) in self.runtime.every_project_mut() {
            let starts = &mut project.fresh_starts;
            starts.counted.append(&mut starts.uncounted);
            kinds.extend_from_slice(&starts.counted);
        }
        unlearned::several(&kinds)
    }

    /// An agent of `kind` in the active project started fresh.
    pub(in crate::app) fn landed_fresh(&mut self, kind: AgentKind) {
        let project = self.runtime.project_mut();
        project.fresh_starts.uncounted.push(kind);
    }

    /// Say the fresh starts that have landed since the restore's line, with
    /// those it counted, so a later landing's line hides none.
    pub(in crate::app) fn say_landed_fresh(&mut self) {
        let mut projects = self.runtime.every_project_mut();
        let landed = projects.any(|(_, project)| !project.fresh_starts.uncounted.is_empty());
        drop(projects);
        if landed && let Some(line) = self.count_fresh() {
            self.state.flash_info(line);
        }
    }
}
