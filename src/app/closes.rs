//! What spyc does, before its process goes, about the programs it closed that
//! are still ending (`pane::closes`): a quit, `:upgrade` and `^d` each wait
//! for them, and name one whose end wasn't seen, as when its jar doesn't
//! answer (#2468, #2492). A handover does so once it has let every open tab's
//! jar go, so none of those waits on it.

use std::time::{Duration, Instant};

use super::App;
use super::run::{end_at_quit, send_its_queue};
use crate::pane::Pane;
use crate::pane::closes::{Closes, FarBound, Unseen};
use crate::pane::pty_host::{Asked, PtyHost, end_asked};

/// Said where spyc, leaving, waits for another host.
const LEAVES_FAR: &str = "^c leaves what runs on another host running";

/// How often spyc, leaving, looks whether another host's jars have their queues
/// or a `^c` leaves what it waits for.
pub(super) const FAR_POLL: Duration = Duration::from_millis(20);

/// How long spyc, ending, waits for other hosts, all its waits for them alone taken
/// together. A host that answers ends a tab's program within a second or two.
const FAR_WAIT: Duration = Duration::from_secs(10);

impl App {
    /// The closed programs still ending.
    pub(super) const fn closes(&self) -> &Closes {
        &self.runtime.handover_state.closes
    }

    /// Wait for the programs still ending, and say which weren't seen to end;
    /// `leaving` is what waits, as the event log names it.
    pub(super) fn see_closes_out(&mut self, leaving: &str) {
        self.see_closes_out_within(leaving, false);
    }

    /// spyc ends: [`Self::see_closes_out`], but what runs on another host is
    /// waited for no longer than [`FAR_WAIT`]. Its link may stand still until
    /// ssh gives up on it, a minute and more (#2805).
    pub(super) fn see_closes_out_at_the_end(&mut self, leaving: &str) {
        self.see_closes_out_within(leaving, true);
    }

    /// How long spyc, ending, still waits for other hosts, all its waits for them
    /// taken together.
    pub(super) const fn far_time_left(&self) -> Duration {
        let waited = self.runtime.handover_state.far_waited.get();
        self.far_bound().saturating_sub(waited)
    }

    /// The end has waited `time` for other hosts alone. A wait for something here as
    /// well is no part of it: a host that answers has its time after that.
    pub(super) fn waited_far(&self, time: Duration) {
        let waited = &self.runtime.handover_state.far_waited;
        waited.set(waited.get() + time);
    }

    /// Do `wait`, for other hosts alone, which is over by the instant it is given.
    pub(super) fn wait_far<T>(&self, wait: impl FnOnce(Instant) -> T) -> T {
        let start = Instant::now();
        let came_to = wait(start + self.far_time_left());
        self.waited_far(start.elapsed());
        came_to
    }

    /// Whether the end waits for no other host any more: the user left them, or their
    /// time is over.
    pub(super) fn far_is_over(&self) -> bool {
        self.far_left() || self.far_time_left().is_zero()
    }

    /// [`FAR_WAIT`], or a test's own.
    #[cfg_attr(not(test), allow(clippy::unused_self, reason = "a test's is on it"))]
    const fn far_bound(&self) -> Duration {
        #[cfg(test)]
        if let Some(bound) = self.runtime.handover_state.far_wait {
            return bound;
        }
        FAR_WAIT
    }

    /// At a quit, close `host`'s jar connection once what spyc queued for it is
    /// written, or at `until`; one on another host no later than the end's time for
    /// those, or at once if the user left it.
    pub(super) fn send_at_quit(
        &self,
        what: &str,
        host: &PtyHost,
        until: Instant,
        say: &mut dyn std::io::Write,
    ) {
        if !host.runs_far() {
            send_its_queue(what, host, until, say);
        } else if self.far_left() {
            send_its_queue(what, host, Instant::now(), say);
        } else {
            self.wait_far(|far| send_its_queue(what, host, until.min(far), say));
        }
    }

    fn see_closes_out_within(&mut self, leaving: &str, bounded: bool) {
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
        let bound = bounded.then(|| FarBound {
            whole: self.far_bound(),
            rest: self.far_time_left(),
        });
        let unseen = self.closes().wait_out(|| self.far_left(), bound);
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
    pub(super) fn wait_for_far_queues(&self, until: Instant) {
        let queued = || {
            (self.jar_hosts()).any(|(_, host)| {
                host.runs_far() && !host.saw_program_end() && host.jar_queued() > 0
            })
        };
        while queued() && Instant::now() < until && !self.far_left() {
            std::thread::sleep(FAR_POLL);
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

    /// At a handover, once every open tab is let go: see out what was closed, but
    /// for what a `^c` leaves on another host, one pressed since the first jar was let
    /// go included (#2654).
    pub(super) fn see_closed_out(&mut self, leaving: &str) {
        if self.runtime.handover_state.leaves_at.is_none() {
            self.ctrl_c_leaves_far();
        }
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

/// A tab whose program a quit ends.
pub(super) struct AtQuit<'a> {
    /// Its id.
    pub(super) tab: String,
    pub(super) label: String,
    pub(super) pane: &'a mut Pane,
}

/// What [`end_each_at_quit`] did.
#[derive(Default)]
pub(super) struct EndedAtQuit {
    /// The tabs whose program was told to end: not a shell's whose host the user left
    /// before it was.
    pub(super) told: Vec<String>,
    /// How long the wait for other hosts alone was.
    pub(super) waited: Duration,
}

/// End the program of each of `ending`, as a quit does. Those on other hosts are asked
/// first and seen out last, side by side: one host that stands still takes the time of
/// one tab, whatever it has, and holds up none here nor on another host. That takes
/// `far_time` at most, or until `far_left`.
pub(super) fn end_each_at_quit(
    ending: Vec<AtQuit<'_>>,
    far_left: &dyn Fn() -> bool,
    far_time: Duration,
) -> EndedAtQuit {
    let mut ended = EndedAtQuit::default();
    let (mut far, mut far_tabs, mut here) = (Vec::new(), Vec::new(), Vec::new());
    for AtQuit { tab, label, pane } in ending {
        if !pane.host.runs_far() {
            here.push(AtQuit { tab, label, pane });
            continue;
        }
        let has_one = pane.has_one_to_end();
        if let Some(asking) = pane.host.ask_to_end() {
            far_tabs.push(has_one.then_some(tab));
            far.push(Asked {
                name: label,
                host: &mut pane.host,
                asking,
            });
        } else {
            ended.told.extend(has_one.then_some(tab));
            end_at_quit(&label, &mut pane.host);
        }
    }
    for AtQuit { tab, label, pane } in here {
        if pane.has_one_to_end() {
            ended.told.push(tab);
        }
        end_at_quit(&label, &mut pane.host);
    }
    let start = Instant::now();
    end_asked(&mut far, far_time, far_left, |tabs| {
        let tabs = tabs.join(", ");
        crate::stderr_capture::say(format_args!(
            "spyc: waiting for {tabs} to exit… ({LEAVES_FAR})"
        ));
    });
    ended.waited = start.elapsed();
    let far = far_tabs.into_iter().zip(&far);
    let told = far.filter(|(_, asked)| asked.was_told());
    ended.told.extend(told.filter_map(|(tab, _)| tab));
    ended
}

/// Says on the terminal that a quit waits for `host`'s program, `what`.
pub(super) fn says_it_waits(what: &str, host: &PtyHost) -> impl FnOnce() + use<> {
    let what = host
        .process_id()
        .map_or_else(|| what.to_string(), |pid| format!("{what} (pid {pid})"));
    move || {
        crate::stderr_capture::say(format_args!("spyc: waiting for {what} to exit…"));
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
