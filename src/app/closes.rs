//! What spyc does, before its process goes, about the programs it closed that
//! are still ending (`pane::closes`): a quit, `:upgrade` and `^d` each wait
//! for them, and name one whose end wasn't seen, as when its jar doesn't
//! answer (#2468, #2492). A handover does so once it has let every open tab's
//! jar go, so none of those waits on it.

use super::App;
use crate::pane::closes::{Closes, Unseen};

/// Said where spyc, leaving, waits for another host.
const LEAVES_FAR: &str = "^c leaves what runs on another host running";

/// How often spyc, leaving, looks whether another host's jars have their queues
/// or a `^c` leaves what it waits for.
pub(super) const FAR_POLL: std::time::Duration = std::time::Duration::from_millis(20);

/// How long spyc, ending, waits for what runs on another host once nothing
/// else is left. A host that answers ends a closed tab's program within a
/// second or two.
const FAR_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl App {
    /// The closed programs still ending.
    pub(super) const fn closes(&self) -> &Closes {
        &self.runtime.handover_state.closes
    }

    /// Wait for the programs still ending, and say which weren't seen to end;
    /// `leaving` is what waits, as the event log names it.
    pub(super) fn see_closes_out(&mut self, leaving: &str) {
        self.see_closes_out_within(leaving, None);
    }

    /// spyc ends: [`Self::see_closes_out`], but what runs on another host is
    /// waited for no longer than [`FAR_WAIT`]. Its link may stand still until
    /// ssh gives up on it, a minute and more (#2805).
    pub(super) fn see_closes_out_at_the_end(&mut self, leaving: &str) {
        #[cfg(test)]
        let bound = self.runtime.handover_state.far_wait.unwrap_or(FAR_WAIT);
        #[cfg(not(test))]
        let bound = FAR_WAIT;
        self.see_closes_out_within(leaving, Some(bound));
    }

    fn see_closes_out_within(&mut self, leaving: &str, bound: Option<std::time::Duration>) {
        self.finish_skill_work(leaving);
        self.finish_codex_homes(leaving);
        let going = self.closes().going();
        if !going.is_empty() {
            let going = going.join(", ");
            let hosts = if self.runtime.handover_state.leaves_at.is_some() {
                self.closes().hosts()
            } else {
                Vec::new()
            };
            let leave = leaves_far(&hosts);
            self.say_it_waits(leaving, &format!("what was closed to end: {going}{leave}"));
        }
        let unseen = self.closes().wait_within(|| self.far_left(), bound);
        for said in not_seen_to_end(&unseen) {
            crate::stderr_capture::say(format_args!("spyc: {said}"));
            self.state.note_event(&format!("{leaving}: {said}"));
        }
    }

    /// spyc leaves: a `^c` from here on leaves the programs on other hosts
    /// that it waits for, each named, and at a quit kept in the save.
    pub(super) fn ctrl_c_leaves_far(&mut self) {
        self.runtime.handover_state.leaves_at = Some(self.interrupts()());
    }

    /// Whether the user pressed `^c` since [`Self::ctrl_c_leaves_far`].
    pub(super) fn far_left(&self) -> bool {
        self.far_leaver()()
    }

    /// [`Self::far_left`], to ask while the tabs are borrowed.
    pub(super) fn far_leaver(&self) -> impl Fn() -> bool + use<> {
        let began = self.runtime.handover_state.leaves_at;
        let interrupts = self.interrupts();
        move || began.is_some_and(|at| interrupts() != at)
    }

    /// How many `^c` have come, as it counts them.
    fn interrupts(&self) -> impl Fn() -> u32 + use<> {
        #[cfg(test)]
        let a_tests = std::sync::Arc::clone(&self.runtime.handover_state.interrupts);
        move || {
            #[cfg(test)]
            let more = a_tests.load(std::sync::atomic::Ordering::SeqCst);
            #[cfg(not(test))]
            let more = 0;
            crate::terminal::interrupts() + more
        }
    }

    /// At a quit, wait until spyc's connections have what it queued for the jars
    /// on other hosts, or `until`, or the user leaves them.
    pub(super) fn wait_for_far_queues(&self, until: std::time::Instant) {
        let queued =
            || (self.jar_hosts()).any(|(_, host)| host.runs_far() && host.jar_queued() > 0);
        while queued() && std::time::Instant::now() < until && !self.far_left() {
            std::thread::sleep(FAR_POLL);
        }
    }

    /// How long a quit or a handover waits for `host`'s jar to have its queue:
    /// `until`, unless the user left it.
    pub(super) fn queue_deadline(
        &self,
        host: &crate::pane::pty_host::PtyHost,
        until: std::time::Instant,
    ) -> std::time::Instant {
        if host.runs_far() && self.far_left() {
            return std::time::Instant::now();
        }
        until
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

    /// At a handover, once every open tab is let go: see out what was closed, but
    /// for what a `^c` leaves on another host.
    pub(super) fn see_closed_out(&mut self, leaving: &str) {
        self.ctrl_c_leaves_far();
        self.end_closed_starts(leaving);
        self.see_closes_out(leaving);
    }

    /// Say, on the terminal and in the event log, what `leaving` waits for.
    pub(super) fn say_it_waits(&mut self, leaving: &str, what: &str) {
        crate::stderr_capture::say(format_args!("spyc: waiting for {what}…"));
        self.state
            .note_event(&format!("{leaving}: waiting for {what}"));
        self.flush_events();
    }
}

/// Said where spyc, leaving, waits for `hosts`: which, and that a `^c` leaves
/// them. Nothing with none.
pub(super) fn leaves_far<T: AsRef<str>>(hosts: &[T]) -> String {
    let hosts: std::collections::BTreeSet<&str> = hosts.iter().map(AsRef::as_ref).collect();
    if hosts.is_empty() {
        return String::new();
    }
    let hosts: Vec<&str> = hosts.into_iter().collect();
    format!(" (on {}; {LEAVES_FAR})", hosts.join(", "))
}

/// Says on the terminal that a quit waits for `host`'s program, `what`, and
/// that `^c` leaves it when that is another host's: the wait may be long.
pub(super) fn says_it_waits(
    what: &str,
    host: &crate::pane::pty_host::PtyHost,
) -> impl FnOnce() + use<> {
    let what = host
        .process_id()
        .map_or_else(|| what.to_string(), |pid| format!("{what} (pid {pid})"));
    let leave = if host.runs_far() {
        format!(" ({LEAVES_FAR})")
    } else {
        String::new()
    };
    move || {
        crate::stderr_capture::say(format_args!("spyc: waiting for {what} to exit…{leave}"));
    }
}

/// The lines that say what of `unseen` may run on: one for each program here,
/// and one for each host that couldn't be asked.
fn not_seen_to_end(unseen: &[Unseen]) -> Vec<String> {
    let mut said = Vec::new();
    let mut hosts = std::collections::BTreeMap::<&str, Vec<&str>>::new();
    for unseen in unseen {
        let Unseen { what, unsent, .. } = unseen;
        if let Some(host) = &unseen.unavailable {
            hosts.entry(host).or_default().push(what);
            continue;
        }
        let unsent = if unsent.is_empty() {
            String::new()
        } else {
            format!(" (its jar never took {unsent})")
        };
        said.push(format!(
            "{what}, closed, wasn't seen to end: its program may run on{unsent}"
        ));
    }
    said.extend(hosts.into_iter().map(|(host, tabs)| {
        let tabs = tabs.join(", ");
        format!("remote host {host} was unavailable and likely still has running jars: {tabs}")
    }));
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_that_was_unavailable_is_named_once_with_its_tabs() {
        let of = |what: &str, host: Option<&str>| Unseen {
            what: what.into(),
            unsent: String::new(),
            unavailable: host.map(String::from),
        };
        assert_eq!(
            not_seen_to_end(&[
                of("tab a", Some("basil")),
                of("tab b", None),
                of("tab c", Some("basil")),
            ]),
            [
                "tab b, closed, wasn't seen to end: its program may run on",
                "remote host basil was unavailable and likely still has running jars: tab a, tab c",
            ]
        );
    }
}
