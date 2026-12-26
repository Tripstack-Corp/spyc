//! What spyc does, before its process goes, about the programs it closed that
//! are still ending (`pane::closes`): a quit, `:upgrade` and `^d` each wait
//! for them, and name one whose end wasn't seen, as when its jar doesn't
//! answer (#2468, #2492). A handover does so once it has let every open tab's
//! jar go, so none of those waits on it.

use super::App;
use crate::pane::closes::{Closes, Unseen};

impl App {
    /// The closed programs still ending.
    pub(super) const fn closes(&self) -> &Closes {
        &self.runtime.handover_state.closes
    }

    /// Wait for the programs still ending, and say which weren't seen to end;
    /// `leaving` is what waits, as the event log names it.
    pub(super) fn see_closes_out(&mut self, leaving: &str) {
        self.finish_skill_work(leaving);
        let going = self.closes().going();
        if !going.is_empty() {
            let going = going.join(", ");
            self.say_it_waits(leaving, &format!("what was closed to end: {going}"));
        }
        for unseen in self.closes().wait() {
            let said = not_seen_to_end(&unseen);
            crate::stderr_capture::say(format_args!("spyc: {said}"));
            self.state.note_event(&format!("{leaving}: {said}"));
        }
    }

    /// At a quit, end every start in flight, once it lands, and each task's
    /// and capture's program. One that waits for a slow `spyc-jar` lands at
    /// once (#1926), and what it was to take back ends in its own jar.
    pub(super) fn end_starts_and_tasks_at_quit(&mut self) {
        self.refuse_held_requests();
        self.closes().leaving();
        crate::pane::jar::store::give_up();
        self.end_starts_in_flight();
        self.end_tasks_at_quit();
    }

    /// At a handover, end what a tab or capture closed while it started has
    /// started, once each such start lands: its worker ends with this process.
    /// A quit ends every start itself (`end_starts_in_flight`). One that waits
    /// for a slow `spyc-jar` lands at once here too (#1926), and what a closed
    /// tab was to take back ends in its own jar.
    pub(super) fn end_closed_starts(&mut self, leaving: &str) {
        self.closes().leaving();
        crate::pane::jar::store::give_up();
        self.end_closed_tabs_starts(leaving);
        self.end_closed_captures_starts(leaving);
    }

    /// Say, on the terminal and in the event log, what `leaving` waits for.
    pub(super) fn say_it_waits(&mut self, leaving: &str, what: &str) {
        crate::stderr_capture::say(format_args!("spyc: waiting for {what}…"));
        self.state
            .note_event(&format!("{leaving}: waiting for {what}"));
        self.flush_events();
    }
}

/// Says on the terminal that a quit waits for `host`'s program, `what`.
pub(super) fn says_it_waits(
    what: &str,
    host: &crate::pane::pty_host::PtyHost,
) -> impl FnOnce() + use<> {
    let what = host
        .process_id()
        .map_or_else(|| what.to_string(), |pid| format!("{what} (pid {pid})"));
    move || {
        crate::stderr_capture::say(format_args!("spyc: waiting for {what} to exit…"));
    }
}

/// The line that says `unseen` may run on.
fn not_seen_to_end(unseen: &Unseen) -> String {
    let Unseen { what, unsent } = unseen;
    let unsent = if unsent.is_empty() {
        String::new()
    } else {
        format!(" (its jar never took {unsent})")
    };
    format!("{what}, closed, wasn't seen to end: its program may run on{unsent}")
}
