//! Whether what a saved tab ran may still run, asked before a restore decides
//! what to do with the tab (`session_restore::unsent`).

use std::path::PathBuf;

use super::App;
use super::unseen::left_beside;
use crate::pane::jar;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// The jar of the start a save was taken in, which the save doesn't name:
/// `tab`'s own, in `place` (this user's when `None`), as
/// `jar::Spec::restoring` looks for it.
pub(super) fn mid_start_jar(
    saved: &SavedTab,
    tab: &str,
    place: Option<&jar::Place>,
) -> Option<PathBuf> {
    let starting = matches!(
        saved.program_state,
        SavedProgramState::Starting | SavedProgramState::StartingTold
    );
    (starting && !tab.is_empty()).then(|| {
        place.map_or_else(
            || jar::place::this_users_socket(tab),
            |place| place.socket(tab),
        )
    })
}

impl App {
    /// Whether a jar may still hold `tab`'s program: the one its record names,
    /// or, for a save taken mid-start, that start's own.
    pub(in crate::app) fn in_its_jar(&self, tab: &SavedTab) -> bool {
        let own = mid_start_jar(tab, &tab.pane_id, self.runtime.jar_place.as_ref());
        jar::held(tab.jar_socket.as_deref(), tab.jar_process).is_some()
            || jar::held(own.as_deref(), None).is_some()
    }

    /// Whether `tab`'s jar has gone while what its program left still runs, so
    /// its restore leaves it `[detached]` (#1582).
    pub(in crate::app) fn ran_on_without_its_jar(&self, tab: &SavedTab) -> bool {
        !self.in_its_jar(tab) && left_beside(tab)
    }
}
