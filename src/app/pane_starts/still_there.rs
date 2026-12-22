//! Whether what a saved tab ran may still run, asked before a restore decides
//! what to do with the tab (`session_restore::unsent`).

use super::unseen::restored_beside_survivors;
use super::{App, Record};
use crate::pane::jar;
use crate::state::sessions::{SavedProgramState, SavedTab};

impl App {
    /// Whether a jar may still hold `tab`'s program: the one its record names,
    /// or, for a save taken mid-start, that start's own, as
    /// `jar::Spec::restoring` looks for them.
    pub(in crate::app) fn in_its_jar(&self, tab: &SavedTab) -> bool {
        let starting = matches!(
            tab.program_state,
            SavedProgramState::Starting | SavedProgramState::StartingTold
        );
        let own = (starting && !tab.pane_id.is_empty()).then(|| {
            self.runtime.jar_place.as_ref().map_or_else(
                || jar::place::this_users_socket(&tab.pane_id),
                |place| place.socket(&tab.pane_id),
            )
        });
        jar::held(tab.jar_socket.as_deref(), tab.jar_process).is_some()
            || jar::held(own.as_deref(), None).is_some()
    }

    /// Whether `tab`'s jar has gone while what its program left still runs, so
    /// its restore leaves it `[detached]` (#1582).
    pub(in crate::app) fn ran_on_without_its_jar(&self, tab: &SavedTab) -> bool {
        !self.in_its_jar(tab)
            && restored_beside_survivors(Record::Restoring(tab), (24, 80)).is_some()
    }
}
