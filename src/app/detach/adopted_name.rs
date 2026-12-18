//! The name a restored session goes by (#1743): its saved one, unless a
//! running session's jar is bound there, when it takes another and the
//! restore's flash says so. `session_restore.rs` calls both.

use crate::app::App;

impl App {
    /// Go by `saved`, the name of the session a restore adopts, unless a
    /// running session goes by it: then take another, rather than share it
    /// (#1743).
    pub(in crate::app) fn adopt_name(&mut self, saved: &str) {
        self.state.session_name = Some(saved.to_string());
        if self.name_bound_elsewhere(saved) {
            self.take_unbound_name(saved);
        }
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
