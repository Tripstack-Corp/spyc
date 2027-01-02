//! `^a R` on a tab whose program another spyc runs: refused, and the tab stays the
//! one it was.

use crate::app::App;
use crate::pane::jar;
use crate::pane::jar::start_mark::{RunElsewhere, run_by_no_other};

use super::{ASK_OWNER, JarredLaunch, Taking};

impl JarredLaunch {
    /// Refuse a restart of a tab of which nothing ran here where another spyc runs
    /// it, or may. Where this spyc's own program was ended for the restart, no other
    /// ran.
    pub(super) fn run_by_no_other(
        &self,
        taking: &Taking,
        place: Option<&jar::Place>,
    ) -> anyhow::Result<()> {
        if self.looks_elsewhere(taking) {
            run_by_no_other(place, &self.forget, ASK_OWNER)?;
        }
        Ok(())
    }

    /// Whether this is such a restart.
    pub(super) fn looks_elsewhere(&self, taking: &Taking) -> bool {
        let beside_nothing = matches!(
            taking,
            Taking::Start {
                replacing: None,
                ..
            }
        );
        beside_nothing && self.forget.restarted().is_some()
    }
}

/// Whether a start that ended so was refused for a program another spyc runs.
pub(super) fn refused<T>(pane: &anyhow::Result<T>) -> bool {
    (pane.as_ref().err()).is_some_and(|e| e.downcast_ref::<RunElsewhere>().is_some())
}

impl App {
    /// The active project's tab `tab`, whose restart was refused for a program
    /// another spyc runs, has the id it had before `^a R` again. The id it has now.
    ///
    /// SPYC-TRAP(restart-looks-elsewhere): nothing links the new id to that program,
    /// so a session saved with it would start the tab beside it.
    pub(super) fn takes_its_id_back(&mut self, tab: String) -> String {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let was = tabs.and_then(|tabs| {
            let entry = tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab)?;
            let was = entry.pane.host.forget.restarted()?.to_owned();
            entry.info.id.clone_from(&was);
            Some(was)
        });
        let Some(was) = was else {
            return tab;
        };
        self.rename_poster(&tab, &was);
        // The save made as the start began names the other id.
        self.runtime.autosave.start_landed = true;
        was
    }
}
