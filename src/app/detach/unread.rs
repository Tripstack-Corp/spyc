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
use crate::pane::jar::WRITE_STALL;
use crate::pane::pty_host::PtyHost;
use crate::pane::tabs::TabEntry;
use crate::pane::unread::{LOOK_EVERY, Looks, unread};

/// How long a program may read nothing, all of its input sent, before spyc
/// goes without it. Its terminal's count, or its jar's thread that fills it
/// having run, says that it read; one that reads slowly may show neither for
/// so long (on Linux the thread runs once in about 13 KB).
pub(in crate::app) const READ_WAIT: Duration = Duration::from_secs(2);
/// How long the wait goes unsaid.
const SAID_AFTER: Duration = Duration::from_millis(500);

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
    format!("{bytes} typed into {tab} may not have reached its program; again goes on without")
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
    /// sent it, saying so on the terminal. Each stall has its limit: a jar's
    /// in taking input a write's, and a program's in reading it
    /// [`READ_WAIT`]. What a program hadn't read by then is said on `say`.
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
        let (sent_by, at_most) = (start + WRITE_STALL, start + limit);
        let mut read_by = start + READ_WAIT;
        let mut waits: Vec<(String, &PtyHost, Looks)> = (self.jar_hosts())
            .map(|(what, host)| (what, host, Looks::default()))
            .collect();
        let (mut before, mut said) = (Vec::new(), false);
        loop {
            let (mut unread, mut sends) = (Vec::new(), false);
            waits.retain_mut(|(_, host, looks)| {
                if host.input_writing() {
                    (*looks, sends) = (Looks::default(), true);
                    return true;
                }
                if !host.input_outran_terminal() {
                    return false;
                }
                let look = host.input_look();
                unread.push(look);
                !looks.settled(look)
            });
            let Some((first, ..)) = waits.first() else {
                return;
            };
            let now = Instant::now();
            if (sends && now < sent_by) || unread != before {
                read_by = (now + READ_WAIT).min(at_most);
            }
            before = unread;
            if now >= read_by {
                for (what, ..) in waits {
                    let _ = writeln!(
                        say,
                        "spyc: {what} hadn't read all its input, and may have lost the rest"
                    );
                }
                return;
            }
            if !said && now >= start + SAID_AFTER {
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
