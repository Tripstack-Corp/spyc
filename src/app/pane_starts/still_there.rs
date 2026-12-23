//! Whether what a saved tab ran may still run, asked before a restore decides
//! what to do with the tab (`session_restore::unsent`).

use super::App;
use super::unseen::left_beside;
use crate::pane::jar;
use crate::state::sessions::SavedTab;

/// Whether a jar may still hold `saved`'s program: the one its record names,
/// or, for a save taken as that jar started (#2586), the own one of `tab`, its
/// id, in `place` (this user's when `None`).
pub(super) fn jar_there(saved: &SavedTab, tab: &str, place: Option<&jar::Place>) -> bool {
    let own = || {
        place.map_or_else(
            || jar::place::this_users_socket(tab),
            |place| place.socket(tab),
        )
    };
    jar::held(saved.jar_socket.as_deref(), saved.jar_process).is_some()
        || (!tab.is_empty() && jar::caught_starting(saved, &own()))
}

impl App {
    /// Whether a jar may still hold the saved `tab`'s program ([`jar_there`]).
    pub(in crate::app) fn in_its_jar(&self, tab: &SavedTab) -> bool {
        jar_there(tab, &tab.pane_id, self.runtime.jar_place.as_ref())
    }

    /// Whether `tab`'s jar has gone while what its program left still runs, so
    /// its restore leaves it `[detached]` (#1582).
    pub(in crate::app) fn ran_on_without_its_jar(&self, tab: &SavedTab) -> bool {
        !self.in_its_jar(tab) && left_beside(tab)
    }
}
