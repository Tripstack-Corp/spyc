//! What a tab's last program left running, named once `^a R` has started the
//! tab again (#1937). It asks nothing and holds nothing up: the program ended,
//! so the tab starts as it always has, and the look is made off the loop after.

use super::unseen::say_survivors;
use super::{App, Wake, spawn_worker};
use crate::pane::earlier::LastProgram;

impl App {
    /// The program the active project's tab at `idx` had, once its end was
    /// seen; `None` while it may run, or where nothing names it.
    pub(in crate::app) fn last_program_of(&self, idx: usize) -> Option<LastProgram> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let entry = tabs.tabs().get(idx)?;
        entry.pane.last_program(&entry.info.id)
    }

    /// Say the `notes` of the tab `tab`, whose program has started, and look
    /// for what its `last` program left running.
    pub(super) fn say_started(
        &mut self,
        tab: &str,
        notes: Vec<(String, bool)>,
        last: Option<&LastProgram>,
    ) {
        for (note, flash) in notes {
            if flash {
                if let Some(last) = last {
                    self.look_for_what_it_left(last.clone(), tab, &note);
                }
                self.state.flash_info(note);
            } else {
                self.state.note_event(&note);
            }
        }
    }

    /// The tab `tab` has started again, as `note` says: look for what its
    /// `last` program left running, to say it after that.
    pub(in crate::app) fn look_for_what_it_left(&self, last: LastProgram, tab: &str, note: &str) {
        let (tab, note) = (tab.to_owned(), note.to_owned());
        spawn_worker(
            (self.runtime.left_running).sender_awaited(self.loop_waker(Wake::PaneStart)),
            move || {
                let left = last.left_running();
                (!left.is_empty()).then(|| {
                    let left = say_survivors(left).named;
                    (tab, format!("{note}; left running: {left}"))
                })
            },
            |_| None,
        );
    }

    /// Say what the looks that landed found. Whether any found something.
    pub(super) fn say_what_was_left(&mut self, landed: Vec<Option<(String, String)>>) -> bool {
        let mut said = false;
        for (tab, text) in landed.into_iter().flatten() {
            let origin = Some(self.tab_origin(&tab));
            self.noting_from(origin, |app| app.state.flash_info(text));
            said = true;
        }
        said
    }
}
