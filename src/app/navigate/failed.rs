//! What is typed for a folder that has failed to open, before the user could
//! see that. It goes with the keys held for that folder: a `dd` typed in one
//! burst with the `Enter` would else leave its second `d` as half a chord
//! (#2676).

use crossterm::event::{Event, KeyCode};

use crate::app::App;
use crate::app::state::{ProjectId, Side};
use crate::app::unseen_ends::AnsweredBy;

/// A folder the user asked for has failed to open.
pub(in crate::app) struct FailedOpen {
    /// The column that has the keyboard since: `a`, after a `b` that closed.
    at: (ProjectId, Side),
    /// Which input is for the rows that stay: what is typed once a frame has
    /// shown the failure.
    drawn: AnsweredBy,
}

impl App {
    /// The folder that the user asked for, and types for, has failed to open.
    pub(super) fn note_failed_open(&mut self) {
        self.view.failed_open = Some(FailedOpen {
            at: (self.state.active, self.state.focused_side()),
            drawn: AnsweredBy::NoneYet,
        });
    }

    /// A frame was written, after which the reader had sent `inputs_seen`: a
    /// folder's failure to open is on the screen.
    pub(in crate::app) fn note_failure_drawn(&mut self, inputs_seen: u64) {
        if let Some(failed) = &mut self.view.failed_open {
            failed.drawn.note_drawn(inputs_seen);
        }
    }

    /// Whether `event`, for the list, was typed for a folder that has failed to
    /// open. `Esc` and a chord with `^a` go on.
    pub(super) fn typed_for_a_failed_folder(&mut self, event: &Event) -> bool {
        let Some(failed) = &self.view.failed_open else {
            return false;
        };
        if failed.at != (self.state.active, self.state.focused_side()) {
            return false;
        }
        if failed.drawn.takes_input(self.runtime.inputs_handled) {
            self.view.failed_open = None;
            return false;
        }
        if let Event::Key(key) = event {
            let chord = self.state.resolver.is_pending();
            let esc = key.code == KeyCode::Esc && key.modifiers.is_empty();
            if esc || crate::app::util::is_spyc_meta_when_pane_focused(*key, chord, true) {
                return false;
            }
        }
        crate::key_trace::log("  dropped: typed for a folder that failed to open");
        true
    }
}
