//! The name a restored session goes by (#1743): its saved one, unless a
//! running session's jar is bound there, when it takes another and the
//! restore's flash says so. `session_restore.rs` calls both. And this spyc's
//! hold on the name it goes by (`state::name_hold`), kept as the name changes.

use crate::app::App;
use crate::state::name_hold::NameHold;

impl App {
    /// Go by `saved`, the name of the session a restore adopts, unless a
    /// running session goes by it: then take another, rather than share it
    /// (#1743). A jar left at that name with its spyc's exit alone, as a crash
    /// leaves it, runs no session, and lets the name go first (#2542).
    pub(in crate::app) fn adopt_name(&mut self, saved: &str) {
        self.state.session_name = Some(saved.to_string());
        if self.name_bound_elsewhere(saved)
            && let Some(sessions) = &self.runtime.sessions_dir
        {
            crate::pane::jar::shutdown::free_ended(sessions, saved);
        }
        if self.name_bound_elsewhere(saved) {
            self.take_unbound_name(saved);
        }
    }

    /// Hold the name the session goes by now, however it came by it, in place
    /// of the one before (#2158). Not once a handover let it go
    /// ([`Self::hand_name_over`]), unless spyc stays.
    pub(in crate::app) fn settle_name_hold(&mut self) {
        if self.runtime.handover_state.starting || self.runtime.released {
            return;
        }
        let Some(name) = self.state.session_name.as_deref() else {
            return;
        };
        if self
            .runtime
            .handover_state
            .name_hold
            .as_ref()
            .is_none_or(|hold| hold.name() != name)
            && let Some(hold) = NameHold::given(name)
        {
            self.runtime.handover_state.name_hold = Some(hold);
        }
    }

    /// Whether no other running spyc is known to go by the session's name:
    /// none did as this one took it. False too while this one holds no lock on
    /// the name, as when another has it to itself for a moment: one may then.
    pub(in crate::app) fn alone_in_name(&self) -> bool {
        self.runtime
            .handover_state
            .name_hold
            .as_ref()
            .is_some_and(|hold| {
                !hold.shared() && Some(hold.name()) == self.state.session_name.as_deref()
            })
    }

    /// A `^d`, its session saved: write `name`'s log for the spyc in the
    /// session's jar, then let the name go before that jar starts. Its spyc
    /// would take this one, still on its way out, for another session of the
    /// name (#2158). The save and then the jar's socket keep a launch from
    /// drawing it.
    pub(in crate::app) fn hand_name_over(&mut self, name: &str) {
        self.try_event_log(name);
        self.flush_events();
        self.runtime.handover_state.name_hold = None;
    }

    /// A restore's flash, from its `headline`, and when the session it
    /// adopted was renamed as it was, its name `saved` another running
    /// session's, the name it goes by now.
    pub(in crate::app) fn restored_parts(&self, headline: String, saved: &str) -> Vec<String> {
        let mut parts = vec![headline];
        if let Some(now) = self.state.session_name.as_deref()
            && !saved.is_empty()
            && now != saved
        {
            let name = spyc_jar::clean::shown_name(saved);
            parts.push(format!(
                "{name} is another session's; this one goes by {now}"
            ));
        }
        parts
    }
}
