//! Input a program hasn't read as spyc leaves it in its jar (#2613). A jar
//! holds what its program's terminal has no room for, and drops it as its
//! owner goes (R21 in `docs/JAR_PROTOCOL.md`), so a paste into a program that
//! isn't reading would go unsaid. `^d` and `:upgrade` ask first, naming the tab
//! ([`App::unread_input`]); `spyc attach`'s upgrade, another spyc's `:attach`,
//! `:detach project` and `:detach tab` refuse. A program that is reading gets
//! to finish: the jars are let go once it has ([`App::wait_for_reads`]).

use std::time::{Duration, Instant};

use super::super::App;
use crate::pane::jar::WRITE_STALL;
use crate::pane::tabs::TabEntry;

/// How long a program may read nothing, all of its input sent, before spyc
/// goes without it.
const READ_WAIT: Duration = Duration::from_secs(2);
/// How often to look at what is still on its way.
const LOOK_EVERY: Duration = Duration::from_millis(5);
/// How many looks in a row must find nothing on its way: a jar fills a
/// terminal again just after its program has read it, and a look can fall
/// between. More once something was, when that can happen.
const LOOKS: u32 = 10;
const LOOKS_ONCE_SEEN: u32 = 60;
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

/// The first of `tabs` with input still on its way, as [`may_lose`] says it.
pub(in crate::app) fn unread_tab(tabs: &[TabEntry]) -> Option<String> {
    let tab = tabs.iter().find(|e| e.pane.host.input_on_its_way())?;
    may_lose(&[format!("the tab {}", tab.info.shown_label())])
}

impl App {
    /// The programs in jars that haven't read all their input, in words.
    pub(in crate::app) fn unread_input(&self) -> Option<String> {
        let unread: Vec<String> = (self.jar_hosts())
            .filter(|(_, host)| host.input_unread())
            .map(|(what, _)| what)
            .collect();
        may_lose(&unread)
    }

    /// Before the jars are let go: wait until every program has read what was
    /// sent it, saying so on the terminal. Each stall has its limit: a jar's
    /// in taking input a write's, and a program's in reading it
    /// [`READ_WAIT`]. What a program hadn't read by then is said on `say`.
    pub(in crate::app) fn wait_for_reads(&self, say: &mut dyn std::io::Write) {
        let start = Instant::now();
        let (sent_by, at_most) = (start + WRITE_STALL, start + WRITE_STALL * 2);
        let mut read_by = start + READ_WAIT;
        let (mut quiet, mut looks, mut said) = (0, LOOKS, false);
        let mut before = Vec::new();
        while quiet < looks {
            let waits: Vec<_> = (self.jar_hosts())
                .filter(|(_, host)| host.input_on_its_way())
                .collect();
            let now = Instant::now();
            let unread: Vec<u64> = waits.iter().map(|(_, h)| h.input_in_terminal()).collect();
            let sends = now < sent_by && waits.iter().any(|(_, h)| h.input_writing());
            if sends || unread != before {
                read_by = (now + READ_WAIT).min(at_most);
            }
            before = unread;
            if waits.is_empty() {
                quiet += 1;
            } else {
                (quiet, looks) = (0, LOOKS_ONCE_SEEN);
                if now >= read_by {
                    for (what, _) in waits {
                        let _ = writeln!(
                            say,
                            "spyc: {what} hadn't read all its input, and may have lost the rest"
                        );
                    }
                    return;
                }
                if !said && now >= start + SAID_AFTER {
                    said = true;
                    let _ = writeln!(say, "spyc: waiting for {} to read its input…", waits[0].0);
                }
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