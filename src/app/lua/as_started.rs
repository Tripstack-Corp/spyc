//! What a script asks for, done on what it read (#60).
//!
//! Its requests are taken in order. Until it moves the cursor, picks or filters
//! itself they are for the files selected as it started, and from then on for
//! what its own moves made. If the user or an agent has moved anything since,
//! the columns are as they were while the requests run
//! ([`crate::app::state::folder::ListsThen`]).

use crate::app::{App, Effect};
use crate::keymap::action::Action;
use crate::lua::LuaRequest;

/// Whether it acts on nothing in a column.
const fn only_says(request: &LuaRequest) -> bool {
    matches!(
        request,
        LuaRequest::Notify(_) | LuaRequest::Warn(_) | LuaRequest::ReportStatus(_)
    )
}

fn opens_a_folder(request: &LuaRequest) -> bool {
    match request {
        LuaRequest::Navigate(_) => true,
        LuaRequest::Action { name, .. } => matches!(
            super::action_named(name),
            Some(Action::EnterOrDisplay | Action::EnterOrEdit)
        ),
        _ => false,
    }
}

impl App {
    /// Do what a run asked for. What it leaves is what one queued behind it
    /// goes on from.
    pub(super) fn apply_as_started(&mut self, mut requests: Vec<LuaRequest>) -> Vec<Effect> {
        let said = requests.iter().take_while(|r| only_says(r)).count();
        let mut rest = requests.split_off(said);
        let mut effects = self.apply_lua_requests(requests);
        if rest.is_empty() {
            return effects;
        }
        let mut then = self.runtime.lua_events.asked_on.take();
        // What it opens goes to the column with the keyboard.
        let elsewhere = (then.as_ref()).is_some_and(|then| self.state.user_has_left(then));
        if elsewhere && opens_a_folder(&rest[0]) {
            let after = rest.split_off(1);
            let (asked, dir) = (self.state.folders.asked, self.folder_shown());
            effects.extend(self.answering(None, |app| app.apply_lua_requests(rest)));
            rest = after;
            if self.state.folders.asked != asked
                && let Some(opening) = self.state.cur_mut().opening.as_mut()
            {
                opening.requests.append(&mut rest);
            } else if self.folder_shown() != dir {
                then = None;
            }
        }
        if rest.is_empty() {
            self.runtime.lua_events.asked_on = then;
            return effects;
        }
        let Some(then) = then.filter(|then| !self.state.still_shows(then)) else {
            effects.extend(self.answering(None, |app| app.apply_lua_requests(rest)));
            self.runtime.lua_events.asked_on = Some(Box::new(self.state.lists_now()));
            return effects;
        };
        if !self.state.can_show(&then) {
            self.state
                .flash_info("lua: what the script asked for was dropped: its column has closed");
            self.runtime.lua_events.asked_on = Some(then);
            return effects;
        }
        let shown = self.state.show_again(*then);
        effects.extend(self.answering(None, |app| app.apply_in_order(rest)));
        let left = self.state.settle_lists(shown);
        self.runtime.lua_events.asked_on = Some(Box::new(left));
        self.view.project_mut().context_dirty = true;
        effects
    }

    fn folder_shown(&self) -> std::path::PathBuf {
        self.state.cur().listing.dir.clone()
    }

    /// [`Self::apply_lua_requests`], with the columns as they were for as long
    /// as it runs: a `:cd` in the effects starts from there.
    fn apply_in_order(&mut self, requests: Vec<LuaRequest>) -> Vec<Effect> {
        let effects = self.apply_lua_requests(requests);
        let from_there = |effect| self.anchor_change_dir(effect);
        effects.into_iter().map(from_there).collect()
    }
}
