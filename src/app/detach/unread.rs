//! Input a program hasn't read as spyc leaves it in its jar (#2613). A jar
//! holds what its program's terminal has no room for, and drops it as its
//! owner goes (`JAR_PROTOCOL.md` R21), so a paste into a program that isn't
//! reading would go unsaid. `^d` and `:upgrade` ask first, naming the tab
//! ([`App::unread_input`]); `spyc attach`'s upgrade, another spyc's `:attach`,
//! `:detach project` and `:detach tab` refuse. A program seen to read gets time
//! to finish before the jars are let go ([`App::wait_for_reads`]); one that
//! reads slowly may not be seen to, and is left as one that reads nothing is,
//! and named. What was typed into a tab on another host whose link failed never
//! went, and is asked about the same (#2182), and so is what spyc holds for a tab
//! it is taking back (#2535, #1448), or held as the tab's jar went for good.

use std::time::{Duration, Instant};

use super::super::App;
use crate::pane::jar::{JarProcess, WRITE_STALL};
use crate::pane::pty_host::PtyHost;
use crate::pane::tabs::TabEntry;
use crate::pane::unread::{LOOK_EVERY, Look, Looks, unread};

/// How long a program may read nothing, all of its input sent, before spyc
/// goes without it. Its terminal's count, or its jar's thread that fills it
/// having run, says that it read; one that reads slowly may show neither for
/// so long (on Linux the thread runs once in about 13 KB).
pub(in crate::app) const READ_WAIT: Duration = Duration::from_secs(2);
/// How long the wait goes unsaid.
pub(super) const SAID_AFTER: Duration = Duration::from_millis(500);

/// That each of `unread` may lose input it hasn't read, for a question or a
/// refusal to say.
fn may_lose(unread: &[String]) -> Option<String> {
    match unread {
        [] => None,
        [one] => Some(format!("{one} hasn't read all its input and may lose it")),
        [first, rest @ ..] => Some(format!(
            "{first} and {} more haven't read all their input and may lose it",
            rest.len()
        )),
    }
}

/// The first of `tabs` that holds lines for its program, or else with input
/// still on its way, as [`may_lose`] says it, or with some that never went,
/// said once: that is lost whether the tab moves or
/// not, so asking again goes ahead.
pub(in crate::app) fn unread_tab(tabs: &[TabEntry]) -> Option<String> {
    if let Some(held) = tabs.iter().find_map(super::super::held_lines::held_by) {
        return Some(held);
    }
    let of = |tab: &TabEntry| format!("the tab {}", tab.info.shown_label());
    if let Some(tab) = tabs.iter().find(|e| e.input_waits()) {
        return may_lose(&[of(tab)]);
    }
    let (tab, bytes) = (tabs.iter()).find_map(|e| Some((e, e.undelivered_unsaid()?)))?;
    Some(never_went(&of(tab), bytes))
}

/// That `bytes` typed into `tab` never went for sure, and how to go on.
pub(in crate::app) fn never_went(tab: &str, bytes: usize) -> String {
    let bytes = crate::pane::jar::bytes_of(bytes);
    format!(
        "{bytes} typed into {tab} may not have reached its program; ask again to go on without that input"
    )
}

/// A wait for every program to have read what was sent it, a look at a time.
/// Each stall has its limit: a jar's in taking input a write's, and a
/// program's in reading it [`READ_WAIT`].
#[derive(Clone)]
pub(in crate::app) struct Reads {
    sent_by: Instant,
    at_most: Instant,
    /// When it is given up unless something is seen to be read or sent.
    read_by: Instant,
    /// What the last look found of each program with some unread.
    before: Vec<Look>,
    /// The looks at each jar's, whichever still has a tab.
    looks: Vec<(Option<JarProcess>, Looks)>,
    /// What each jar's program had been sent by the last look.
    given: Vec<(Option<JarProcess>, usize)>,
}

/// What one look of [`Reads`] finds.
pub(super) enum Reading {
    /// Every program has read its input.
    All,
    /// Some haven't, the `first` of them by name. `holds` when some input is
    /// known to wait, in spyc or in a program's terminal.
    Some { first: String, holds: bool },
    /// The wait is over, with these not having read all of theirs.
    GivenUp(Vec<String>),
}

impl Reads {
    pub(super) fn new(start: Instant) -> Self {
        Self {
            sent_by: start + WRITE_STALL,
            at_most: start + WRITE_STALL * 2,
            read_by: start + READ_WAIT,
            before: Vec::new(),
            looks: Vec::new(),
            given: Vec::new(),
        }
    }

    /// Have it over by `limit`, whatever is still read or sent.
    fn end_by(&mut self, limit: Instant) {
        self.at_most = self.at_most.min(limit);
        self.read_by = self.read_by.min(self.at_most);
    }

    /// When it is given up, unless a look finds something read or sent first.
    pub(super) const fn given_up_at(&self) -> Instant {
        self.read_by
    }

    /// Look once at `hosts`, [`LOOK_EVERY`] or more after the last look.
    pub(super) fn look<'a>(
        &mut self,
        hosts: impl Iterator<Item = (String, &'a PtyHost)>,
        now: Instant,
    ) -> Reading {
        let mut earlier = std::mem::take(&mut self.looks);
        let (mut left, mut unread, mut sends) = (Vec::new(), Vec::new(), false);
        self.given.clear();
        for (what, host) in hosts {
            let writing = host.input_writing();
            if !writing && !host.input_outran_terminal() {
                continue;
            }
            let jar = host.jar_facts().process;
            let at = earlier.iter().position(|(of, _)| *of == jar);
            let mut looks = at.map_or_else(Looks::default, |at| earlier.swap_remove(at).1);
            if writing {
                (looks, sends) = (Looks::default(), true);
                left.push(what);
            } else {
                let look = host.input_look();
                if !looks.settled(look) {
                    unread.push(look);
                    left.push(what);
                }
            }
            self.looks.push((jar, looks));
            self.given
                .push((jar, host.input_queued() + host.input_given()));
        }
        if left.is_empty() {
            return Reading::All;
        }
        if (sends && now < self.sent_by) || unread != self.before {
            self.read_by = (now + READ_WAIT).min(self.at_most);
        }
        let holds = sends || unread.iter().any(|look| look.may_hold());
        self.before = unread;
        if now >= self.read_by {
            return Reading::GivenUp(left);
        }
        Reading::Some {
            first: left.swap_remove(0),
            holds,
        }
    }

    /// Whether anything was sent to one of `hosts` since the last look.
    fn sent_more<'a>(&self, hosts: impl Iterator<Item = (String, &'a PtyHost)>) -> bool {
        let had = |jar| {
            let of = self.given.iter().find(|(of, _)| *of == jar);
            of.map_or(0, |(_, given)| *given)
        };
        hosts
            .filter(|(_, host)| host.input_writing() || host.input_outran_terminal())
            .any(|(_, host)| {
                let before = had(host.jar_facts().process);
                host.input_given().max(host.input_queued()) > before
            })
    }
}

impl App {
    /// The programs in jars that haven't read all their input, in words: a tab
    /// on another host included whose link has kept some from it, and one spyc
    /// holds some for while it takes the tab back.
    pub(in crate::app) fn unread_input(&self) -> Option<String> {
        let tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        let mut names: Vec<String> = tabs
            .filter(|e| e.undelivered_input() > 0 || e.pane.holds_input())
            .filter(|e| e.pane.lines_held().is_none())
            .map(|e| e.info.shown_label())
            .collect();
        for name in unread(self.jar_hosts()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let all: Vec<String> = [self.held_everywhere(), may_lose(&names)]
            .into_iter()
            .flatten()
            .collect();
        (!all.is_empty()).then(|| all.join("; "))
    }

    /// [`Self::unread_input`] as a refusal: what never went is said once, or a
    /// tab whose jar has gone for good would refuse until it is closed.
    pub(super) fn unread_or_unsaid(&self) -> Option<String> {
        let mut tabs = self.runtime.every_tab_set();
        tabs.find_map(|(_, t)| unread_tab(t.tabs()))
            .or_else(|| self.unread_in_jars())
    }

    /// [`Self::unread_input`] for a session let go where nobody need be there to
    /// answer: what never went is `unread_tab`'s to say, once.
    pub(in crate::app) fn unread_in_jars(&self) -> Option<String> {
        may_lose(&unread(self.jar_hosts()))
    }

    /// Before the jars are let go: wait until every program has read what was
    /// sent it, saying so on the terminal, for as long as [`Reads`] gives them.
    /// What a program hadn't read by then is said on `say`. A wait `^d` gave up
    /// on in the loop (`read_wait`) goes on where it stood: a program that has
    /// read nothing since gets no more time, unless more was sent.
    pub(in crate::app) fn wait_for_reads(&self, say: &mut dyn std::io::Write) {
        self.wait_for_reads_within(say, WRITE_STALL * 2);
    }

    /// [`Self::wait_for_reads`], all of it over by `limit`, though a program
    /// still reads.
    pub(in crate::app) fn wait_for_reads_within(
        &self,
        say: &mut dyn std::io::Write,
        limit: Duration,
    ) {
        let start = Instant::now();
        let given_up = self.runtime.handover_state.read_wait.given_up.as_ref();
        let mut reads = given_up
            .filter(|reads| !reads.sent_more(self.jar_hosts()))
            .cloned()
            .unwrap_or_else(|| Reads::new(start));
        reads.end_by(start + limit);
        let mut said = false;
        loop {
            let first = match reads.look(self.jar_hosts(), Instant::now()) {
                Reading::All => return,
                Reading::GivenUp(left) => {
                    for what in left {
                        let _ = writeln!(
                            say,
                            "spyc: {what} hadn't read all its input, and may have lost the rest"
                        );
                    }
                    return;
                }
                Reading::Some { first, .. } => first,
            };
            if !said && start.elapsed() >= SAID_AFTER {
                said = true;
                let _ = writeln!(say, "spyc: waiting for {first} to read its input…");
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::may_lose;

    #[test]
    fn the_first_program_that_may_lose_input_is_named() {
        let said = |unread: &[&str]| {
            let unread: Vec<String> = unread.iter().map(ToString::to_string).collect();
            may_lose(&unread).unwrap_or_default()
        };
        assert_eq!(said(&[]), "");
        assert_eq!(
            said(&["sh"]),
            "sh hasn't read all its input and may lose it"
        );
        assert_eq!(
            said(&["sh", "claude", "task cat"]),
            "sh and 2 more haven't read all their input and may lose it"
        );
    }
}
