//! A tab saved while its start had begun nothing (#2563): no mark written, no
//! jar asked for, as while it waits for a slow `spyc-jar`. Only the spyc whose
//! start it is knows, so only it says so (`Pane::has_begun_nothing`), in
//! [`SavedTab::not_begun`]. A `-r` may then start the tab, where a tab saved
//! `starting` with nothing named is refused.
//!
//! The word was true as the save was made. A mark comes before anything a start
//! begins, so a session is read with the marks (`started_since`), and the word
//! stands only while none may be about the tab. A restore takes it off the
//! record before it starts the tab ([`Manifest::without_not_begun`]).
//!
//! `program_state` stays `starting` beside it, which is all an older spyc
//! reads: it refuses the tab, follows a mark and leaves that mark be.

use super::{Manifest, SavedProgramState, SavedTab};

impl SavedTab {
    /// Whether the save says that nothing had been begun in the tab's place.
    pub fn says_not_begun(&self) -> bool {
        self.not_begun
            && self.program_state == SavedProgramState::Starting
            && self.jar_program.is_none()
            && !self.unopened
            && !self.pane_id.is_empty()
    }
}

impl Manifest {
    /// Whether an open project's tab says so.
    pub fn says_not_begun(&self) -> bool {
        (self.projects.iter().flat_map(|p| &p.tabs)).any(SavedTab::says_not_begun)
    }

    /// This session with no tab saying so: each is not known, as an older spyc
    /// saved it.
    #[must_use]
    pub fn without_not_begun(mut self) -> Self {
        for tab in self.every_tab() {
            tab.not_begun = false;
        }
        self
    }

    /// This session as a restore brings it back once its record says so no
    /// more: a tab whose start had begun nothing has nothing that runs.
    #[must_use]
    pub fn with_not_begun_ended(mut self) -> Self {
        for tab in self.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            if tab.says_not_begun() {
                tab.program_state = SavedProgramState::Ended;
            }
        }
        self.without_not_begun()
    }

    fn every_tab(&mut self) -> impl Iterator<Item = &mut SavedTab> {
        let closed = self.closed_projects.iter_mut().map(|c| &mut c.project);
        (self.projects.iter_mut().chain(closed)).flat_map(|p| &mut p.tabs)
    }
}
