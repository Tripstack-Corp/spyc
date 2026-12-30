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

/// Whether it opens the row under the cursor.
fn opens_a_row(request: &LuaRequest) -> bool {
    is_action(request, |action| {
        matches!(action, Action::EnterOrDisplay | Action::EnterOrEdit)
    })
}

/// Whether what follows it is for another column.
fn goes_to_a_column(request: &LuaRequest) -> bool {
    is_action(request, |action| {
        matches!(
            action,
            Action::VsplitFocusLeft
                | Action::VsplitFocusRight
                | Action::VsplitToggle
                | Action::VsplitReopen
                | Action::OpenSecondCommander
                | Action::CloseSecondCommander
        )
    })
}

fn is_action(request: &LuaRequest, which: impl Fn(&Action) -> bool) -> bool {
    matches!(request, LuaRequest::Action { name, .. } if super::action_named(name).is_some_and(|action| which(&action)))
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
        if elsewhere && (opens_a_row(&rest[0]) || matches!(rest[0], LuaRequest::Navigate(_))) {
            let mut after = rest.split_off(1);
            // The row is that column's, which the script never saw, so nothing
            // that follows it can be for what is there.
            let dropped = opens_a_row(&rest[0]) && after.iter().any(|request| !only_says(request));
            if dropped {
                after.clear();
            }
            let (asked, dir) = (self.state.folders.asked, self.folder_shown());
            effects.extend(self.answering(None, |app| app.apply_lua_requests(rest)));
            if dropped {
                self.state.flash_info(
                    "lua: what the script asked for after it opened a folder was dropped: \
                     you are in the other column",
                );
            }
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
        let moves = rest.iter().any(goes_to_a_column);
        if !self.state.can_show(&then) || (moves && !self.state.has_the_columns_of(&then)) {
            self.state.flash_info(
                "lua: what the script asked for was dropped: a column has opened or closed since",
            );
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

    /// Add what one request `asked_for` to `effects`. A program it hands the terminal to
    /// runs in the folder the column is in for the script, which the user may have left,
    /// unless one of `effects` has yet to take the column to another.
    pub(super) fn extend_from_here(&self, effects: &mut Vec<Effect>, asked_for: Vec<Effect>) {
        for mut effect in asked_for {
            if let Effect::ForegroundExec { cwd, .. } = &mut effect
                && !(effects.iter()).any(|earlier| matches!(earlier, Effect::ChangeDir { .. }))
            {
                *cwd = Some(self.desired_process_cwd().to_path_buf());
            }
            effects.push(effect);
        }
    }
}
