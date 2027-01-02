//! The tab a background task was. Its program has the tab's id in its
//! environment (`SPYC_PANE_ID`) and claims files as that tab's agent, so they
//! are kept with the task, however it is shown, for the tab it is again. So is
//! what its agent said, a question that waits among it: a task has no dot, but
//! the agent's hooks report on. Its screen is `kept_screen.rs`'s.
//!
//! A task that a restore took back was a tab of another spyc's: a saved task
//! doesn't say which, and its jar does.
//!
//! SPYC-TRAP(restarts-mark-outlives-its-save): the tab made of a task has the id
//! that tab had. With another, a session that names the tab by the old one and
//! this spyc's would each start it.

use crossterm::event::{KeyCode, KeyEvent};

use crate::app::effect::clear_blocked_for_input;
use crate::app::runtime::Runtime;
use crate::app::shell_agents::schedule_look;
use crate::app::{App, PaneInput};
use crate::pane::TabInfo;
use crate::state::scope_registry::ScopeClaim;

pub struct WasTab {
    info: Box<TabInfo>,
}

impl WasTab {
    /// Its conversation is `resumes::Kept`'s: one here is what its agent has
    /// reported since. `shown`: its screen is kept, to be looked at for a
    /// question.
    pub fn of(mut info: TabInfo, shown: bool) -> Self {
        info.live_session_id = None;
        info.codex_session_id = None;
        // With no screen, what was known of a question on it stands.
        info.scrape_dirty = shown;
        Self {
            info: Box::new(info),
        }
    }

    /// The task is given its output again, and that is looked at for a question.
    pub fn output_comes_again(&mut self) {
        self.info.scrape_dirty = true;
    }
}

impl Runtime {
    /// Whether a live tab, or a program that is a task by now, in front or not,
    /// has `pane_id`. No other tab may have it.
    pub(in crate::app) fn pane_id_taken(&self, pane_id: &str) -> bool {
        let tasks = &self.background_tasks;
        let in_front = self.pending_capture.as_ref().and_then(|c| c.original_id);
        let runs = |id: u32| in_front == Some(id) || tasks.tasks.iter().any(|t| t.id == id);
        let were = (tasks.was_tabs.iter()).map(|(id, was)| (id, &was.info.id));
        self.project_of_pane(pane_id).is_some()
            || (were.chain(&tasks.tab_ids)).any(|(id, tab)| tab == pane_id && runs(*id))
    }

    /// The task whose program was started in the tab `pane_id`, with what is
    /// kept of that; none while a tab has the id.
    pub(in crate::app) fn task_of_pane(&mut self, pane_id: &str) -> Option<(u32, &mut TabInfo)> {
        if self.project_of_pane(pane_id).is_some() {
            return None;
        }
        let mut were = self.background_tasks.was_tabs.iter_mut();
        let (id, was) = were.find(|(_, was)| was.info.id == pane_id)?;
        Some((*id, &mut *was.info))
    }
}

impl App {
    /// The claims a save keeps: none of an agent that is a task by now. A
    /// saved task doesn't say which tab it was, so after a restore no tab would
    /// have them and nothing would end them.
    pub(in crate::app) fn saved_claims(&self) -> Vec<ScopeClaim> {
        let was_tabs = &self.runtime.background_tasks.was_tabs;
        let of_a_task =
            |claim: &ScopeClaim| (was_tabs.values()).any(|w| w.info.claim_owner == claim.owner);
        let claims = self.state.scope_registry.iter();
        claims.filter(|claim| !of_a_task(claim)).cloned().collect()
    }

    /// Give `info`, the tab made of task `id`, what is kept of the tab that
    /// was, but for an id that is another tab's.
    pub(super) fn give_back_tab(&mut self, id: u32, info: &mut TabInfo) {
        let told = self.runtime.background_tasks.tab_ids.remove(&id);
        let Some(was) = self.runtime.background_tasks.was_tabs.remove(&id) else {
            // Restored, say: a question may wait on its screen.
            info.scrape_dirty = true;
            if let Some(tab) = told.filter(|tab| !self.runtime.pane_id_taken(tab)) {
                info.id = tab;
            }
            return;
        };
        let mut was = was.info;
        if self.runtime.project_of_pane(&was.id).is_none() {
            info.id = std::mem::take(&mut was.id);
        }
        let mut tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        if !tabs.any(|tab| tab.info.claim_owner == was.claim_owner) {
            info.claim_owner = std::mem::take(&mut was.claim_owner);
        }
        info.go_on_from(*was);
        // A shell's agent or job may have ended meanwhile: no one looks at a task's.
        if info.running.is_some() || info.fg_job {
            schedule_look(info, std::time::Instant::now());
        }
    }

    /// `bytes` reached the program of the capture in front. If that was a tab,
    /// they answer its agent as they would there.
    pub(in crate::app) fn typed_into_capture(&mut self, bytes: &[u8]) {
        let in_front = self.runtime.pending_capture.as_ref();
        let Some(id) = in_front.and_then(|c| c.original_id) else {
            return;
        };
        let Some(was) = self.runtime.background_tasks.was_tabs.get_mut(&id) else {
            return;
        };
        // A lone character is its key, which may answer a question by number.
        let input = match bytes {
            [byte @ b' '..=b'~'] => {
                PaneInput::Key(KeyEvent::from(KeyCode::Char(char::from(*byte))))
            }
            _ => PaneInput::Bytes(bytes.to_vec()),
        };
        let recovery = self.state.codex_recovery.get_mut(&was.info.id);
        clear_blocked_for_input(&mut was.info, &input, recovery);
    }

    /// The program of task `id` is gone, or no longer this spyc's: the claims
    /// of the tab it was go with it, as a closed tab's do.
    pub(in crate::app) fn forget_was_tab(&mut self, id: u32) {
        self.runtime.background_tasks.screens.remove(&id);
        self.runtime.background_tasks.tab_ids.remove(&id);
        if let Some(was) = self.runtime.background_tasks.was_tabs.remove(&id) {
            let owners = std::iter::once(was.info.claim_owner).collect();
            self.drop_claims_of(&owners, "the agent's program ended");
        }
    }
}
