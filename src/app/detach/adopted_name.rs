//! The name a session goes by, as no other does (#1742). A restored one's is
//! its saved name, unless a running session's jar is bound there, when it takes
//! another and the restore's flash says so (#1743). `:name`'s is refused when
//! another session goes by it. And this spyc's hold on the name it goes by
//! (`state::name_hold`), kept as the name changes.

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

    /// Whether another session's jar is bound at `name`, or may be, in the
    /// sessions directory: a session goes by a name once its jar is bound
    /// there (#1742).
    pub(in crate::app) fn name_bound_elsewhere(&self, name: &str) -> bool {
        let own = self
            .runtime
            .own_jar
            .as_ref()
            .map(|j| j.address().to_string());
        self.runtime
            .sessions_dir
            .as_deref()
            .is_some_and(|s| crate::pane::jar::attach::named_elsewhere(s, name, own.as_deref()))
    }

    /// Have the session go by a name no other session's jar is bound at, in
    /// place of `taken`, which one is, and say so: two sessions never go by
    /// one name (#1742, #1743). The name it takes.
    pub(in crate::app) fn take_unbound_name(&mut self, taken: &str) -> String {
        let saved = crate::state::sessions::names_saved(self.state.session_id);
        // A `^d`'s try writes the session's history to the name's log, which
        // must be no other session's. One another session binds in a race
        // still gets it: only a starter that skips the start lock can.
        let logs = crate::state::state_root().map(|root| root.join("events"));
        let logged = |n: &str| {
            logs.as_deref()
                .and_then(|dir| crate::state::event_log::file_for(dir, n))
                .is_some_and(|log| log.symlink_metadata().is_ok())
        };
        let hold = crate::app::bootstrap::draw_name(|n| {
            n != taken && !saved.contains(n) && !logged(n) && !self.name_bound_elsewhere(n)
        });
        let name = hold.name().to_string();
        self.runtime.handover_state.name_hold = Some(hold);
        // A `^d` trying names tells the log itself.
        if self.runtime.handover_state.first_name.is_none() {
            self.leave_event_log(taken);
        }
        let said = format!("{taken} is another session's; this one goes by {name}");
        self.state.flash_info(said);
        self.state.session_name = Some(name.clone());
        name
    }

    /// Whether a saved session no spyc runs goes by `name`, this one's own
    /// save aside: `spyc -r` restores it under that name (#1743).
    fn name_saved_elsewhere(&self, name: &str) -> bool {
        let sessions = self
            .runtime
            .sessions_dir
            .clone()
            .unwrap_or_else(crate::pane::jar::place::this_users_sessions);
        let own = self
            .runtime
            .own_jar
            .as_ref()
            .map(|j| j.socket().to_path_buf());
        crate::state::sessions::load_manifests().iter().any(|m| {
            m.name == name
                && Some(m.id) != self.state.session_id
                && !m.running_in(&sessions, own.as_deref())
        })
    }

    /// Have the session go by `name`, already normalized. A name its jar's
    /// socket couldn't be bound at is refused here, as it's given: a session
    /// renamed in its own jar keeps its address, but its name is the address
    /// of the next jar it starts, after `spyc -r`.
    pub(in crate::app) fn name_session(&mut self, name: String) {
        if self.state.session_name.as_ref() == Some(&name) {
            self.state.flash_info(format!("session name: {name}"));
            return;
        }
        let own = self
            .runtime
            .own_jar
            .as_ref()
            .map(|j| j.address().to_string());
        if let Some(sessions) = &self.runtime.sessions_dir
            && let Err(e) = crate::pane::jar::session::socket_in(sessions, &name)
        {
            self.state.flash_error(format!("name: {e:#}"));
            return;
        }
        if let Some(sessions) = &self.runtime.sessions_dir
            && crate::pane::jar::attach::named_elsewhere(sessions, &name, own.as_deref())
        {
            self.state.flash_error(format!(
                "name: another session goes by {name}; `spyc attach {name}` reaches it"
            ));
            return;
        }
        if self.name_saved_elsewhere(&name) {
            self.state.flash_error(format!(
                "name: a saved session goes by {name}; `spyc -r` restores it under that name"
            ));
            return;
        }
        if let Some(jar) = self.runtime.own_jar.as_mut()
            && let Err(e) = jar.rename(&name)
        {
            self.state.flash_error(format!("name: {e:#}"));
            return;
        }
        self.state.flash_info(format!("session name: {name}"));
        self.join_event_log();
        self.state.session_name = Some(name);
        self.state.keeps_session = true;
    }
}
