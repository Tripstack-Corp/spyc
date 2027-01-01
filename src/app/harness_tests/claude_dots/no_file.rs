//! What the dot shows where no session file is read: with the strip off, by the
//! hooks, the keys and Claude Code's word about itself (OSC 7501), and with no
//! hooks, by that word alone. And what that word does beside a file.

use super::*;
use crate::pane::engine::{BlockedOn, ProgramEvent, ProgramState, ProgramStatus};

impl Desk {
    /// Claude Code says `state` about itself.
    fn says(&mut self, state: ProgramState) -> AgentActivity {
        let tabs = self.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let blocked_on = (state == ProgramState::Blocked).then_some(BlockedOn::Permission);
        tabs.active_info_mut()
            .program_said(&ProgramEvent::Status(ProgramStatus {
                id: String::new(),
                state,
                blocked_on,
                app: "claude-code".into(),
            }));
        self.dot(0)
    }

    /// The dot at the time the live report is to run out.
    fn dot_later(&mut self) -> AgentActivity {
        let live = self.info(0).reported.as_ref();
        let later = live.expect("a live report").expiry;
        self.app
            .settle_agent_activity(later, &mut RunCtx::for_test());
        self.info(0).activity
    }
}

/// A question allowed or refused by its number is red until the next hook,
/// however long, and whatever Claude says of itself: the number may have been
/// typed into a text, and the question still wait.
#[test]
fn a_question_answered_by_its_number_is_red_until_the_next_hook() {
    for number in ['1', '3'] {
        on("approval", |desk| {
            desk.app.cmd_agent_hud("off");
            desk.hook(0, 0);
            desk.says(ProgramState::Working);
            assert_eq!(desk.hook(0, 1), Blocked);
            assert_eq!(desk.press(digit(number)), Blocked, "{number}");
            for state in [ProgramState::Working, ProgramState::Idle] {
                assert_eq!(desk.says(state), Blocked, "{number} {state:?}");
            }
            assert_eq!(desk.dot_later(), Blocked, "{number}");
            assert_eq!(desk.hook(0, 2), Done, "{number}");
        });
    }
}

/// A queued prompt's own turn runs no hook as it starts, so the tab reads as
/// done until that report runs out. From there Claude's own word counts.
#[test]
fn a_queued_turn_is_done_until_that_report_runs_out() {
    for (says, later) in [(ProgramState::Working, Working), (ProgramState::Done, Done)] {
        on("queued", |desk| {
            desk.app.cmd_agent_hud("off");
            first_turn_done(desk);
            assert_eq!(desk.file_to(0, PROMPT), Done);
            assert_eq!(desk.says(says), Done);
            assert_eq!(desk.dot_later(), later);
            assert_eq!(desk.hook(0, 3), Done);
        });
    }
}

/// With no hook at all Claude's own word is all there is: red while it says
/// that it waits, whatever number is typed.
#[test]
fn with_no_hooks_claudes_own_word_is_the_dot() {
    on("approval", |desk| {
        assert_eq!(desk.says(ProgramState::Working), Working);
        assert_eq!(desk.says(ProgramState::Blocked), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked);
        assert_eq!(desk.says(ProgramState::Working), Working);
        assert_eq!(desk.says(ProgramState::Done), Done);
    });
}

/// With a file read too, Claude's own `idle` takes nothing from the file's
/// rules: a prompt queued in the interrupted turn still works.
#[test]
fn a_queued_turn_works_after_claude_said_idle() {
    on("queued", |desk| {
        desk.hook(0, 0);
        desk.file_to(0, PROMPT);
        desk.hook(0, 1);
        desk.says(ProgramState::Working);
        assert_ne!(desk.says(ProgramState::Idle), Blocked);
        let interruption = r#"{"type":"user","sessionId":"00000000-0000-4000-8000-000000000001","isSidechain":false,"timestamp":"2026-01-01T12:00:08.000Z","promptId":"00000000-0000-4000-8000-000000000004","rowSource":"harness","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
        assert_eq!(desk.write(0, &[interruption.to_owned()]), Idle);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.hook(0, 3), Done);
    });
}

/// Claude said that it is idle, and then that it waits: a report from before
/// both hides neither.
#[test]
fn a_wait_told_after_an_idle_is_red() {
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.says(ProgramState::Working);
        assert_eq!(desk.says(ProgramState::Idle), Idle);
        let why = super::super::agent_readiness::why_status(&mut desk.app);
        assert!(why.contains("set aside: claude itself has said"), "{why}");
        assert_eq!(desk.says(ProgramState::Blocked), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked);
        assert_eq!(desk.says(ProgramState::Working), Working);
    });
}

/// The turn is interrupted while a subagent's question waits: red until that is
/// answered, and idle from there.
#[test]
fn an_idle_told_behind_a_subagents_question_shows_once_it_is_answered() {
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.says(ProgramState::Working);
        let ask = desk.tapes[0].hooks[1].replacen('{', r#"{"agent_id":"a1","#, 1);
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        assert_eq!(desk.says(ProgramState::Idle), Blocked);
        assert_eq!(desk.press(KeyCode::Enter), Idle);
    });
}
