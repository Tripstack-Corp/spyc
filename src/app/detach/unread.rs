//! Input a program hasn't read as spyc leaves it in its jar (#2613). A jar
//! holds what its program's terminal has no room for, and drops it as its
//! owner goes (`JAR_PROTOCOL.md` R21), so a paste into a program that isn't
//! reading would go unsaid. `^d` and `:upgrade` ask first, naming the tab
//! ([`App::unread_input`]); `spyc attach`'s upgrade, another spyc's `:attach`,
//! `:detach project` and `:detach tab` refuse. A program seen to read gets time
//! to finish before the jars are let go ([`App::wait_for_reads`]); one that
//! reads slowly may not be seen to, and is left as one that reads nothing is,
//! and named.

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
/// still on its way, as [`may_lose`] says it.
pub(in crate::app) fn unread_tab(tabs: &[TabEntry]) -> Option<String> {
    if let Some(held) = tabs.iter().find_map(super::super::held_lines::held_by) {
        return Some(held);
    }
    let on_its_way = |e: &&TabEntry| e.pane.host.input_on_its_way() || e.pane.holds_a_paste();
    let tab = tabs.iter().find(on_its_way)?;
    may_lose(&[format!("the tab {}", tab.info.shown_label())])
}

impl App {
    /// The lines tabs hold for their programs, then the programs in jars that
    /// haven't read all their input, and the tabs that hold a paste for theirs
    /// while they are taken back, in words.
    pub(in crate::app) fn unread_input(&self) -> Option<String> {
        let tabs = self.runtime.every_tab_set();
        let holding = (tabs.flat_map(|(_, tabs)| tabs.tabs()))
            .filter(|e| e.pane.holds_a_paste() && e.pane.lines_held().is_none())
            .map(|e| e.info.shown_label());
        let mut waiting: Vec<String> = holding.collect();
        for program in unread(self.jar_hosts()) {
            if !waiting.contains(&program) {
                waiting.push(program);
            }
        }
        let all: Vec<String> = [self.held_everywhere(), may_lose(&waiting)]
            .into_iter()
            .flatten()
            .collect();
        (!all.is_empty()).then(|| all.join("; "))
    }

    /// Before the jars are let go: wait until every program has read what was
    /// sent it, saying so on the terminal. Each stall has its limit: a jar's
    /// in taking input a write's, and a program's in reading it
    /// [`READ_WAIT`]. What a program hadn't read by then is said on `say`.
    pub(in crate::app) fn wait_for_reads(&self, say: &mut dyn std::io::Write) {
        let start = Instant::now();
        let (sent_by, at_most) = (start + WRITE_STALL, start + WRITE_STALL * 2);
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
