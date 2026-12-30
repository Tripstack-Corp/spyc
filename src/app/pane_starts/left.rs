//! A crash's end of the tabs still starting, or being taken back (#2556): a
//! loop that ended on a closed terminal or on the input reader's panic
//! leaves each as it leaves a landed tab, whose jar runs on. A quit ends them
//! instead (`in_flight`).

use super::{App, END_WAIT};

impl App {
    /// Leave every tab still starting, or being taken back, as a crash of
    /// spyc does: one that landed undrained has its jar's connection severed,
    /// and one on its worker stops there. One whose tab closed meanwhile is
    /// ended, as it is on the loop. How many had yet to land.
    pub(in crate::app) fn leave_starts_in_flight(&mut self) -> usize {
        // Before the drain, so no start gives up between the two.
        let mut left = (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| e.pane.starting() && e.pane.host.leave_start())
            .count();
        for landed in self.runtime.pane_starts.drain() {
            let awaited = (self.runtime.every_tab_set())
                .filter(|(p, _)| *p == landed.project)
                .flat_map(|(_, tabs)| tabs.tabs())
                .any(|e| e.info.id == landed.tab && e.pane.stands_in_for(&landed.start));
            left -= usize::from(awaited);
            match landed.pane {
                Ok(pane) if awaited => pane.host.sever_jar(),
                Ok(mut pane) => pane.host.shutdown(END_WAIT),
                Err(_) => {}
            }
        }
        self.runtime.pane_starts.leave();
        left
    }
}

#[cfg(test)]
impl super::PaneStart {
    /// What it began runs on with no owner, as a killed spyc leaves it.
    pub(in crate::app) fn sever(&self) {
        if let Ok(pane) = &self.pane {
            pane.host.sever_jar();
        }
    }
}
