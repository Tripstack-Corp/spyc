//! A session that sees its own screen in one of its tabs (#2193): attached
//! to from inside itself, past the check `spyc attach` makes of its
//! environment, as through `ssh localhost`. The tab draws the session, and
//! each frame of the session draws the tab, without end.
//!
//! So each terminal that attaches is sent a mark of its own: a program status
//! report (OSC 7501) that clears a record nobody has, which does nothing in a
//! terminal that knows the report or one that doesn't. A tab whose program
//! prints that mark back shows this session's own terminal, which is let go
//! as `^d` lets one go, and told why. A mark is made afresh at each attach, so
//! an earlier one a jar replays says nothing.

use std::io::Write as _;

use super::App;
use crate::pane::engine::{ProgramEvent, ProgramState, ProgramStatus};
use crate::terminal::Tui;

/// What the record a mark clears is called, before the mark's number.
const RECORD: &str = "spyc-screen-";

/// The mark the terminal attached now was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Mark(u64);

/// The attach the loop has set the terminal up for.
#[derive(Debug, Default)]
pub(super) struct Attach {
    /// Its number among the own jar's.
    pub(super) seen: u64,
    /// What its terminal was sent.
    pub(super) mark: Option<Mark>,
    /// Whether a tab's program has printed that back.
    pub(super) shown: bool,
    /// The line shown last, and the client it was from ([`Self::line`]).
    told: Option<(i32, String)>,
    /// The attach a question up was last held for (`hold_question_for_new_terminal`).
    pub(super) held_for: u64,
    /// Whether the terminal has been looked at.
    pub(super) look: crate::terminal::Look,
    /// How many times more it may be looked at, unanswered.
    pub(super) looks_left: u8,
}

impl Attach {
    /// The line `left` by a terminal's client to show on it, once: a client the
    /// jar dropped for silence attaches again by itself, and its line is old by
    /// then, unless it left another as it did.
    pub(super) fn line(&mut self, left: Option<(i32, String)>) -> Option<String> {
        if left.is_none() || left == self.told {
            return None;
        }
        self.told = left;
        self.told.as_ref().map(|(_, line)| line.clone())
    }
}

impl Mark {
    fn fresh() -> Self {
        use std::hash::{BuildHasher as _, RandomState};
        Self(RandomState::new().hash_one(std::process::id()))
    }

    fn sequence(self) -> String {
        format!(
            "\x1b]7501;state=clear:id={RECORD}{:016x}:app=spyc\x1b\\",
            self.0
        )
    }

    /// Whether a tab's program printed this mark.
    pub(super) fn printed_in(self, events: &[ProgramEvent]) -> bool {
        events.iter().any(|event| {
            matches!(event, ProgramEvent::Status(ProgramStatus { id, state: ProgramState::Clear, .. })
                if id.strip_prefix(RECORD) == Some(format!("{:016x}", self.0).as_str()))
        })
    }
}

impl App {
    /// Send the terminal that just attached a mark of its own.
    pub(super) fn mark_own_screen(&mut self, terminal: &mut Tui) {
        let mark = Mark::fresh();
        let out = terminal.backend_mut();
        let sent = out
            .write_all(mark.sequence().as_bytes())
            .and_then(|()| out.flush());
        self.runtime.attach.mark = sent.is_ok().then_some(mark);
    }

    /// A tab showed the attached terminal's mark: let that terminal go, saying
    /// why on it, which is in the tab, and here. Whether there is anything to
    /// draw.
    pub(super) fn let_own_screen_go(&mut self, terminal: &mut Tui) -> bool {
        if !std::mem::take(&mut self.runtime.attach.shown) {
            return false;
        }
        self.runtime.attach.mark = None;
        let Some(jar) = &self.runtime.own_jar else {
            return false;
        };
        // Another terminal has taken over since: that one has no mark yet.
        if !jar.attached() || jar.attaches() != self.runtime.attach.seen {
            return false;
        }
        let told = crate::terminal::detach_reset(terminal).and_then(|()| {
            let out = terminal.backend_mut();
            // The cursor saved after the line, where the client's own reset
            // puts it back: what the client says next follows it.
            out.write_all(
                b"\r\nspyc: this terminal is a tab of the session it showed; it has been detached\r\n\x1b7",
            )?;
            out.flush()?;
            crate::term_out::drained_within(std::time::Duration::from_secs(1));
            Ok(())
        });
        if let Err(e) = told {
            crate::spyc_debug!("own screen: the terminal wasn't told why: {e:#}");
        }
        if jar.detach_client() {
            self.state.flash_error(
                "a tab of this session attached to it: that terminal has been detached",
            );
        } else {
            self.state.flash_error(
                "a tab of this session is attached to it, and spyc's jar didn't answer",
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mark as a tab's engine reads it back.
    fn read_back(bytes: &[u8]) -> Vec<ProgramEvent> {
        use crate::pane::engine::Engine as _;
        let mut engine = crate::pane::engine_ghostty::GhosttyEngine::new(24, 80, 0);
        engine.process(bytes);
        engine.take_program_events()
    }

    /// Only the mark of the terminal attached now is this session's screen:
    /// not one of an earlier attach, which a jar replays, nor another
    /// session's, nor a program's own report.
    #[test]
    fn only_the_attached_terminals_mark_is_its_own_screen() {
        let (now, earlier) = (Mark(0x1f), Mark(0x2f));
        assert!(now.printed_in(&read_back(now.sequence().as_bytes())));
        assert!(!now.printed_in(&read_back(earlier.sequence().as_bytes())));
        assert!(!now.printed_in(&read_back(b"\x1b]7501;state=clear\x1b\\")));
        assert!(!now.printed_in(&read_back(
            b"\x1b]7501;state=idle:id=spyc-screen-000000000000001f\x1b\\"
        )));
    }

    /// A client's line is shown once however often it attaches, and a new one
    /// it left meanwhile is shown too (#2602).
    #[test]
    fn a_clients_line_is_shown_once_and_its_next_one_too() {
        let mut attach = Attach::default();
        let left = |client, line: &str| Some((client, line.to_string()));
        for (left, shown) in [
            (left(7, "SAGE is open"), Some("SAGE is open")),
            (left(7, "SAGE is open"), None),
            (left(7, "attached again"), Some("attached again")),
            (None, None),
            (left(7, "attached again"), None),
            (left(8, "attached again"), Some("attached again")),
        ] {
            assert_eq!(attach.line(left).as_deref(), shown);
        }
    }

    /// Each terminal gets a mark of its own: a tab that shows an earlier
    /// one's screen, in a recording or a replay, lets no later one go.
    #[test]
    fn no_two_terminals_are_sent_one_mark() {
        let (earlier, now) = (Mark::fresh(), Mark::fresh());
        assert!(!now.printed_in(&read_back(earlier.sequence().as_bytes())));
    }

    /// A tab shows the screen of the first terminal, and a second takes the
    /// session over before spyc acts on it: the second isn't let go.
    #[test]
    fn a_terminal_that_took_over_from_the_one_shown_stays() {
        use ratatui::backend::CrosstermBackend;
        use ratatui::{Terminal, TerminalOptions, Viewport, layout::Rect};
        let mut terminal = Terminal::with_options(
            CrosstermBackend::new(crate::term_out::TermOut::default()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
            },
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::test_app(dir.path().to_path_buf());
        let jar = crate::pane::jar::session::OwnJar::named("SAGE", dir.path().join("SAGE.sock"));
        app.runtime.own_jar = Some(jar.with_terminal(2));
        app.runtime.attach = Attach {
            seen: 1,
            mark: Some(Mark(0x1f)),
            shown: true,
            ..Attach::default()
        };
        let let_go = app.let_own_screen_go(&mut terminal);
        let attached = app.runtime.own_jar.as_ref().unwrap().attached();
        assert_eq!((let_go, attached), (false, true), "(let go, attached)");
    }
}
