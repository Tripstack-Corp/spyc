//! `spyc attach -d` from another terminal, in a spyc in no session jar
//! (`mcp::let_go`): the handover `^d` makes, asked for from there. No one here
//! may be reading, so what `^d` would ask about refuses it, as it does
//! `spyc/upgrade`, and the terminal is left without waiting for it to read
//! (`terminal::taken`).

use std::sync::atomic::Ordering;

use super::super::{App, Mode};
use crate::mcp::{By, DetachAsk};
use crate::mcp_cmd::McpResponse;

/// Who took a session, and whether its old terminal typed what wasn't kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    by: By,
    typed: bool,
}

impl App {
    /// `spyc/detach`: answered as the handover is asked for, or why it won't be.
    pub(super) fn accept_detach(&mut self, ask: DetachAsk) -> McpResponse {
        if !ask.take_up() {
            return McpResponse::Error {
                message: "its asker has been told no".into(),
            };
        }
        if let Some(why) = self.keeps_its_terminal(&ask) {
            let said = format!("refused {}: {why}", ask.by);
            self.state.note_event(&said);
            self.state.flash_error(said);
            return McpResponse::Error { message: why };
        }
        self.asks_anew(false);
        self.state
            .note_event(&format!("{} takes this session", ask.by));
        let state = &mut self.runtime.handover_state;
        state.typed = matches!(&self.state.mode, Mode::Prompting(p) if !p.buffer.is_empty());
        state.taker = Some(ask.into_taker());
        state.asked = true;
        McpResponse::Ok {
            message: "{}".into(),
        }
    }

    /// Why this spyc doesn't hand its session over now.
    fn keeps_its_terminal(&mut self, ask: &DetachAsk) -> Option<String> {
        let state = &self.runtime.handover_state;
        if self.runtime.own_jar.is_some() {
            return Some("it runs in a session jar already".into());
        }
        if self.state.should_quit {
            return Some("it is quitting".into());
        }
        if state.asked || state.held() {
            return Some("it is detaching already".into());
        }
        if let Some(why) = self.leaves_already() {
            return Some(why);
        }
        if self.state.session_id != Some(ask.session) {
            return Some("it has another session now".into());
        }
        (self.cant_be_taken_now())
            .or_else(|| self.unwritten_by_name())
            .or_else(|| self.work_cut_short())
            .or_else(|| self.unread_or_unsaid())
    }

    /// Why the handover can't start now, in `^d`'s words. Where a `^d` waits
    /// for a start, one asked for from another terminal is refused.
    pub(super) fn cant_be_taken_now(&mut self) -> Option<String> {
        (self.cant_go_now())
            .map(|why| format!("can't detach: {why}"))
            .or_else(|| self.handover_refusal())
    }

    /// The session's jar runs at `name`: tell who takes it, for the way out to
    /// say.
    pub(super) fn taken_to(&mut self, name: &str) -> Option<Taken> {
        let taker = self.runtime.handover_state.taker.take()?;
        taker.tell(Ok(name.to_owned()));
        Some(Taken {
            by: taker.by,
            typed: self.runtime.handover_state.typed,
        })
    }

    /// The handover stays, for `why`: tell who asked for it.
    pub(super) fn not_taken(&mut self, why: &str) {
        if let Some(taker) = self.runtime.handover_state.taker.take() {
            taker.tell(Err(why.to_owned()));
        }
    }

    /// What this terminal is left saying when the loop ended for a session
    /// taken from another, and whether what was typed here wasn't kept.
    pub fn taken_from_here(&self) -> Option<(String, bool)> {
        let handover = self.runtime.handover_state.handover.as_ref()?;
        let taken = handover.taken.as_ref()?;
        let name = spyc_jar::clean::shown_name(&handover.name);
        let said = format!(
            "spyc: {name} was taken to another terminal by {}; `spyc attach -d {name}` takes it back",
            taken.by
        );
        // Read as the loop ended, and never come to.
        let read = self.runtime.inputs_read.load(Ordering::Acquire);
        Some((said, taken.typed || read > self.runtime.inputs_handled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spyc whose session isn't the one asked for, or that is on its way
    /// out, hands nothing over, and says which it is.
    #[test]
    fn a_spyc_that_has_another_session_or_is_leaving_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_id = Some(7);
            app.state.session_name = Some("ANISE".into());
            let refused = |app: &mut App, session| {
                let (ask, _outcome) = DetachAsk::of(session, 1);
                let McpResponse::Error { message } = app.accept_detach(ask) else {
                    panic!("it agreed to hand session {session} over");
                };
                assert!(!app.runtime.handover_state.asked, "refused and begun");
                message
            };
            assert!(refused(&mut app, 8).contains("another session"));
            app.runtime.handover_state.starting = true;
            assert!(refused(&mut app, 7).contains("detaching already"));
            app.runtime.handover_state.starting = false;
            app.state.should_quit = true;
            assert!(refused(&mut app, 7).contains("quitting"));
        });
    }

    /// A handover that stays tells who asked for it why, and one that went
    /// tells them the name, each once.
    #[test]
    fn who_asked_is_told_how_the_handover_went() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.state.session_id = Some(7);
            app.state.session_name = Some("ANISE".into());
            for goes in [false, true] {
                app.runtime.handover_state.asked = false;
                let (ask, outcome) = DetachAsk::of(7, 1);
                let answer = app.accept_detach(ask);
                assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
                assert!(app.runtime.handover_state.asked, "agreed and not begun");
                assert!(outcome.try_recv().is_err(), "told before it went");
                if goes {
                    assert!(app.taken_to("ANISE").is_some());
                    assert_eq!(outcome.try_recv(), Ok(Ok("ANISE".into())));
                } else {
                    // Begun by the user in the same turn of the loop.
                    app.runtime.handover_state.starting = true;
                    app.prepare_handover();
                    app.runtime.handover_state.starting = false;
                    let why = "it is detaching already".to_string();
                    assert_eq!(outcome.try_recv(), Ok(Err(why)));
                }
                assert!(outcome.try_recv().is_err(), "told twice");
            }
        });
    }
}
