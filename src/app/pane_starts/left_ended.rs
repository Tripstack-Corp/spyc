//! A restored tab left `detached` beside what its program left running
//! (`unseen`), once the kernel says that all of it has ended (#2815): the tab
//! reads `not started` and says that `^a R` starts it. It never starts by
//! itself, as nobody may be there to see what its command does. What the tab
//! knows of that program stays: a save names it as before, and `^a R` looks for
//! it once more.

use super::{App, END_WAIT, Pane, ProjectId, jar};

const FREE: &str = "What this tab's program left running has ended. Nothing was started: ^a R \
     starts this tab; ^a x closes the tab.";

/// A tab's stand-in replaced by one that says it can start.
const A_FREE_TAB: &str = "a tab that can start again";

impl App {
    /// Have each tab whose [`crate::pane::pty_host::PtyHost::watch_what_left`]
    /// has said so read as one to start. Whether any.
    pub(super) fn free_tabs_to_start(&mut self) -> bool {
        let free: Vec<(ProjectId, String)> = (self.runtime.every_tab_set())
            .flat_map(|(project, tabs)| tabs.tabs().iter().map(move |e| (project, e)))
            .filter(|(_, e)| e.pane.host.what_was_left_ended())
            .map(|(project, e)| (project, e.info.id.clone()))
            .collect();
        for (project, tab) in &free {
            self.free_to_start(*project, tab);
        }
        !free.is_empty()
    }

    fn free_to_start(&mut self, project: ProjectId, tab: &str) {
        let wake = self.make_pane_wake();
        let Some(entry) = self.tab_of(project, tab) else {
            return;
        };
        let was = &mut entry.pane;
        let Some(program) = was.host.take_what_was_left() else {
            return;
        };
        let (size, facts) = (was.host.last_size, was.host.jar_facts());
        let (process, told) = (facts.process, facts.told_to_end);
        let left = jar::ended_at(FREE, jar::Lost::Unstarted, was.jar_socket(), size);
        // Without the threads a stand-in needs the tab stays as it is, and
        // `^a R` starts it all the same.
        let Ok(mut pane) = Pane::standing_in(left.or_process(process), false, size, wake) else {
            return;
        };
        pane.host.set_told_to_end(told);
        pane.host.keep_looking_for(program);
        // The mark was the stand-in's before it.
        entry.info.ended = None;
        let was = std::mem::replace(&mut entry.pane, pane);
        was.shutdown_detached(END_WAIT, A_FREE_TAB.into(), self.closes());
    }
}
