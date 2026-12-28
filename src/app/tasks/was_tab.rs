//! The ids of the tab a background task was. Its program has the tab's id in
//! its environment (`SPYC_PANE_ID`) and claims files as that tab's agent, so
//! they are kept with the task, however it is shown, for the tab it is again.

use crate::app::App;
use crate::app::runtime::Runtime;
use crate::pane::TabInfo;
use crate::state::scope_registry::ScopeClaim;

pub struct WasTab {
    pane_id: String,
    claim_owner: String,
}

impl WasTab {
    pub fn of(info: &TabInfo) -> Self {
        Self {
            pane_id: info.id.clone(),
            claim_owner: info.claim_owner.clone(),
        }
    }
}

impl Runtime {
    /// Whether a live tab, or a program that is a task by now, in front or not,
    /// has `pane_id`. No other tab may have it.
    pub(in crate::app) fn pane_id_taken(&self, pane_id: &str) -> bool {
        let tasks = &self.background_tasks;
        let in_front = self.pending_capture.as_ref().and_then(|c| c.original_id);
        let runs = |id: u32| in_front == Some(id) || tasks.tasks.iter().any(|t| t.id == id);
        let mut were = tasks.was_tabs.iter();
        self.project_of_pane(pane_id).is_some()
            || were.any(|(id, was)| was.pane_id == pane_id && runs(*id))
    }
}

impl App {
    /// The claims a save keeps: none of an agent that is a task by now. A
    /// saved task doesn't say which tab it was, so after a restore no tab would
    /// have them and nothing would end them.
    pub(in crate::app) fn saved_claims(&self) -> Vec<ScopeClaim> {
        let was_tabs = &self.runtime.background_tasks.was_tabs;
        let of_a_task =
            |claim: &ScopeClaim| (was_tabs.values()).any(|was| was.claim_owner == claim.owner);
        let claims = self.state.scope_registry.iter();
        claims.filter(|claim| !of_a_task(claim)).cloned().collect()
    }

    /// Give `info`, the tab made of task `id`, the ids of the tab that was,
    /// but for one that is another tab's.
    pub(super) fn give_back_ids(&mut self, id: u32, info: &mut TabInfo) {
        let Some(was) = self.runtime.background_tasks.was_tabs.remove(&id) else {
            return;
        };
        if self.runtime.project_of_pane(&was.pane_id).is_none() {
            info.id = was.pane_id;
        }
        let mut tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        if !tabs.any(|tab| tab.info.claim_owner == was.claim_owner) {
            info.claim_owner = was.claim_owner;
        }
    }

    /// The program of task `id` is gone, or no longer this spyc's: the claims
    /// of the tab it was go with it, as a closed tab's do.
    pub(in crate::app) fn forget_was_tab(&mut self, id: u32) {
        if let Some(was) = self.runtime.background_tasks.was_tabs.remove(&id) {
            let owners = std::iter::once(was.claim_owner).collect();
            self.drop_claims_of(&owners, "the agent's program ended");
        }
    }
}
