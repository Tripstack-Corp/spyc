//! A Claude Code tab's dot through its hooks, its keys and its session file,
//! each recording (`claude_fixtures`) played in the order it was made.
//!
//! The file's lines are put where the recording has them beside the hooks:
//! a turn's own once its `Stop` hook has run, a call's as it starts and ends.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::agent_readiness::agent_app;
use super::claude_fixtures::{Recorded, configured_state, each, session_of};
use super::jar_start::short_dir;
use super::*;
use crate::agent::claude_metrics::{stream, subagents};
use crate::agent::status_hook::{StatusHookEvent, read_payload};
use crate::app::state::agent_hud::{Binding, Update};
use crate::app::{PaneInput, PaneTarget};
use crate::mcp_cmd::{McpCommand, McpResponse};
use crate::pane::AgentActivity;
use AgentActivity::{Blocked, Done, Idle, Waiting, Working};

mod check;
mod no_file;
mod own_call;
mod refute;
mod still_waits;
mod subagents_ask;

/// What names a line of the file: a turn's prompt, a call's start and result,
/// a refusal, an interruption and a turn's end.
const PROMPT: &str = "\"turnPromptId\"";
const STARTED: &str = "\"call-started\"";
const RESULT: &str = "\"tool_result\"";
const REFUSED: &str = "\"toolDenialKind\"";
const INTERRUPTED: &str = "[Request interrupted by user";
const TURN_ENDED: &str = "\"turn_duration\"";

/// One tab's recording and how far it has been played.
struct Tape {
    pane: String,
    home: PathBuf,
    path: PathBuf,
    lines: std::collections::VecDeque<String>,
    hooks: Vec<String>,
    reader: Option<(Binding, stream::Reader)>,
}

/// spyc with a claude tab for each recording, the first in view, and the strip
/// shown, so that the tab in view has its session file followed.
struct Desk {
    app: App,
    settings: serde_json::Value,
    tapes: Vec<Tape>,
    _homes: Vec<tempfile::TempDir>,
}

impl Desk {
    fn new(jars: &crate::pane::jar::test_dir::TestDir, recorded: &[&Recorded]) -> Self {
        let mut app = agent_app(jars, jars.path(), "claude");
        for _ in 1..recorded.len() {
            assert!(app.open_landed_tab_in("cat", jars.path()));
        }
        app.view.term_size = (100, 32);
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.cmd_agent_hud("full");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let mut homes = Vec::new();
        let mut tapes = Vec::new();
        for (tab, recorded) in tabs.tabs_mut().iter_mut().zip(recorded) {
            tab.info.command = "claude".into();
            let home = tempfile::tempdir().unwrap();
            let path = home.path().join(&recorded.files[0].0);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            tapes.push(Tape {
                pane: tab.info.id.clone(),
                home: home.path().to_path_buf(),
                path,
                lines: recorded.files[0].1.lines().map(str::to_owned).collect(),
                hooks: recorded.hooks.lines().map(str::to_owned).collect(),
                reader: None,
            });
            homes.push(home);
        }
        let settings = crate::mcp::merged_status_hooks_json(None, "spyc").unwrap();
        let mut desk = Self {
            app,
            settings: serde_json::from_str(&settings).unwrap(),
            tapes,
            _homes: homes,
        };
        desk.look_at(0);
        desk
    }

    fn look_at(&mut self, tab: usize) {
        let tabs = self.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.switch_to(tab);
        self.follow();
    }

    fn info(&self, tab: usize) -> &crate::pane::TabInfo {
        let tabs = self.app.runtime.project().pane_tabs.as_ref().unwrap();
        let pane = &self.tapes[tab].pane;
        &tabs
            .tabs()
            .iter()
            .find(|t| t.info.id == *pane)
            .unwrap()
            .info
    }

    fn dot(&mut self, tab: usize) -> AgentActivity {
        let mut ctx = RunCtx::for_test();
        let now = self.app.view.started_at;
        self.app.settle_agent_activity(now, &mut ctx);
        self.info(tab).activity
    }

    /// The tab's hook `n` runs, as spyc's own reporter sends it.
    fn hook(&mut self, tab: usize, n: usize) -> AgentActivity {
        let line = self.tapes[tab].hooks[n].clone();
        self.hook_line(tab, &line)
    }

    fn hook_line(&mut self, tab: usize, line: &str) -> AgentActivity {
        let response = self.report(tab, line);
        assert!(matches!(response, McpResponse::Ok { .. }), "{response:?}");
        self.follow();
        self.dot(tab)
    }

    /// What spyc answers a hook's report for the tab.
    fn report(&mut self, tab: usize, line: &str) -> McpResponse {
        let payload = read_payload(line.as_bytes()).expect("a payload");
        let configured = configured_state(&self.settings, line);
        self.app.execute_mcp_command(McpCommand::ReportStatus {
            pane_id: Some(self.tapes[tab].pane.clone()),
            pane: None,
            status: crate::mcp::effective_report_state(&configured, &payload).into(),
            ttl_ms: None,
            note: None,
            session_id: crate::mcp::session_id_from_hook_payload(&payload),
            claude_home: Some(self.tapes[tab].home.clone()),
            claude_credential: None,
            hook_event: StatusHookEvent::from_payload(&payload),
        })
    }

    /// Claude Code writes the tab's file as far as its next line with `mark`.
    fn file_to(&mut self, tab: usize, mark: &str) -> AgentActivity {
        let lines = &mut self.tapes[tab].lines;
        let at = lines.iter().position(|line| line.contains(mark));
        let at = at.unwrap_or_else(|| panic!("no {mark} left in the file"));
        let part: Vec<String> = lines.drain(..=at).collect();
        self.write(tab, &part)
    }

    fn rest_of_file(&mut self, tab: usize) -> AgentActivity {
        let rest: Vec<String> = self.tapes[tab].lines.drain(..).collect();
        self.write(tab, &rest)
    }

    fn write(&mut self, tab: usize, lines: &[String]) -> AgentActivity {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.tapes[tab].path)
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
        self.follow();
        self.dot(tab)
    }

    /// What the strip's collector does: the files of the tab in view are read
    /// and land, and no other tab's is.
    fn follow(&mut self) {
        let mut ctx = RunCtx::for_test();
        let now = self.app.view.started_at;
        self.app.settle_agent_hud(now, &mut ctx);
        let hud = &self.app.state.active_project().pane.agent_hud;
        let Some(Binding::Claude(bound)) = hud.binding.clone() else {
            return;
        };
        let tape = self
            .tapes
            .iter_mut()
            .find(|tape| tape.pane == bound.pane_id)
            .unwrap();
        let binding = Binding::Claude(bound.clone());
        if tape.reader.as_ref().is_none_or(|(b, _)| *b != binding) {
            tape.reader = Some((binding, stream::Reader::new(bound, tape.path.clone())));
        }
        let mut update = tape.reader.as_mut().unwrap().1.refresh();
        update.snapshot.subagents = subagents::Reader::new(&tape.home, &tape.path).refresh();
        self.app.land_agent_hud_update(
            Update::Claude(Box::new(update)),
            (0, 0),
            jiff::Timestamp::now(),
        );
    }

    /// The user presses `code` in the pane of the tab in view.
    fn press(&mut self, code: KeyCode) -> AgentActivity {
        self.press_with(KeyModifiers::NONE, code)
    }

    fn press_with(&mut self, modifiers: KeyModifiers, code: KeyCode) -> AgentActivity {
        self.app.execute_pane_input(
            PaneTarget::Active,
            PaneInput::Key(KeyEvent::new(code, modifiers)),
            None,
            None,
        );
        let tabs = self.app.runtime.project().pane_tabs.as_ref().unwrap();
        let pane = tabs.active_info().id.clone();
        let tab = self.tapes.iter().position(|t| t.pane == pane).unwrap();
        self.dot(tab)
    }
}

/// `play` with a tab on `situation` of each recorded version.
fn on(situation: &str, mut play: impl FnMut(&mut Desk)) {
    each(situation, |recorded| on_these(&[recorded], &mut play));
}

fn on_these(recorded: &[&Recorded], play: &mut impl FnMut(&mut Desk)) {
    let jars = short_dir();
    crate::state::with_state_root(jars.path(), || play(&mut Desk::new(&jars, recorded)));
}

const fn digit(n: char) -> KeyCode {
    KeyCode::Char(n)
}

/// The first approval, up to its question on the screen.
fn asked(desk: &mut Desk) {
    assert_eq!(desk.hook(0, 0), Working);
    assert_eq!(desk.hook(0, 1), Blocked);
    assert_eq!(desk.file_to(0, "\"tools-used\""), Blocked);
}

/// The second approval, up to its question on the screen.
fn asked_again(desk: &mut Desk) {
    desk.hook(0, 2);
    desk.file_to(0, TURN_ENDED);
    assert_eq!(desk.hook(0, 3), Working);
    desk.file_to(0, PROMPT);
    assert_eq!(desk.hook(0, 4), Blocked);
    assert_eq!(desk.file_to(0, "\"tools-used\""), Blocked);
}

/// `1` alone takes nothing off the dot: it may be typed into a text. The
/// call's own start, in the file, does.
#[test]
fn a_tool_allowed_by_its_number_works_once_the_file_says_it_started() {
    on("approval", |desk| {
        asked(desk);
        assert_eq!(desk.press(digit('1')), Blocked, "the key alone");
        assert_eq!(desk.file_to(0, STARTED), Working);
        assert_eq!(desk.file_to(0, RESULT), Working);
        assert_eq!(desk.hook(0, 2), Done);
        assert_eq!(desk.file_to(0, TURN_ENDED), Done);
    });
}

/// A tool whose start the file doesn't say is known to be allowed by its end.
#[test]
fn a_tool_allowed_by_its_number_works_once_the_file_has_its_result() {
    on("approval", |desk| {
        desk.tapes[0].lines.retain(|line| !line.contains(STARTED));
        asked(desk);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, RESULT), Working);
    });
}

#[test]
fn a_tool_refused_by_its_number_leaves_the_agent_idle() {
    on("approval", |desk| {
        asked(desk);
        desk.press(digit('1'));
        desk.file_to(0, RESULT);
        asked_again(desk);
        assert_eq!(desk.press(digit('3')), Blocked, "the key alone");
        desk.file_to(0, REFUSED);
        assert_eq!(desk.file_to(0, INTERRUPTED), Idle);
        assert_eq!(desk.rest_of_file(0), Idle);
    });
}

/// Refused with what to do instead, the turn goes on: the file has the refusal
/// and no interruption.
#[test]
fn a_refusal_that_says_what_to_do_instead_leaves_the_agent_working() {
    on("approval", |desk| {
        asked(desk);
        desk.press(digit('1'));
        desk.file_to(0, RESULT);
        asked_again(desk);
        desk.press(digit('3'));
        assert_eq!(desk.file_to(0, REFUSED), Working);
    });
}

/// Enter and Esc settle the question at once, and the file changes nothing of
/// that. Neither the pane's silence nor these is a turn at work.
#[test]
fn enter_and_esc_settle_an_approval_at_once() {
    on("approval", |desk| {
        asked(desk);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
        assert_ne!(desk.file_to(0, STARTED), Blocked);
        assert_ne!(desk.file_to(0, RESULT), Blocked);
        asked_again(desk);
        assert_eq!(desk.press(KeyCode::Esc), Idle);
        assert_eq!(desk.rest_of_file(0), Idle);
    });
}

/// The mouse or another client answers: spyc sees no key, but the call asked
/// about starts.
#[test]
fn a_call_allowed_with_no_key_seen_works_once_it_started() {
    on("approval", |desk| {
        asked(desk);
        assert_eq!(desk.file_to(0, STARTED), Working);
        assert_eq!(desk.file_to(0, RESULT), Working);
    });
}

#[test]
fn a_call_of_another_tool_does_not_answer_a_question() {
    on("approval", |desk| {
        for line in &mut desk.tapes[0].lines {
            *line = line.replace("\"name\":\"Bash\"", "\"name\":\"Read\"");
        }
        asked(desk);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
    });
}

/// A key pressed for one question isn't an answer to the next.
#[test]
fn a_number_answers_only_the_question_it_was_pressed_for() {
    on("approval", |desk| {
        asked(desk);
        desk.press(digit('1'));
        assert_eq!(desk.hook(0, 1), Blocked, "a second call asks");
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
    });
}

/// Two calls ask at once, one question on the screen after the other: the
/// first's answer isn't the second's, though both do the same.
#[test]
fn two_questions_need_two_answers() {
    on("approval", |desk| {
        let line = |mark: &str| {
            let line = desk.tapes[0].lines.iter().find(|l| l.contains(mark));
            line.unwrap().replace("toolu_000017", "toolu_000018")
        };
        let (call, started) = (line("\"tool_use\""), line(STARTED));
        asked(desk);
        desk.write(0, &[call]);
        assert_eq!(desk.hook(0, 1), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked, "the first call again");
        desk.press(digit('1'));
        assert_eq!(desk.write(0, &[started]), Working);
    });
}

/// A refusal that interrupts takes the question of the turn's other call with
/// it, though the interruption is read after it.
#[test]
fn an_interruption_takes_every_question() {
    on("approval", |desk| {
        asked(desk);
        desk.press(digit('1'));
        desk.file_to(0, RESULT);
        let call = desk.tapes[0]
            .lines
            .iter()
            .find(|l| l.contains("\"tool_use\""));
        let other = call.unwrap().replace("toolu_000033", "toolu_000034");
        asked_again(desk);
        desk.write(0, &[other]);
        assert_eq!(desk.hook(0, 4), Blocked);
        desk.press(digit('3'));
        assert_eq!(desk.file_to(0, REFUSED), Blocked);
        assert_eq!(desk.file_to(0, INTERRUPTED), Idle);
    });
}

/// The turn is stopped with no key seen: the question of a call in this file
/// has gone with it.
#[test]
fn an_interruption_alone_takes_the_turns_own_question() {
    on("approval", |desk| {
        asked(desk);
        desk.press(digit('1'));
        desk.file_to(0, RESULT);
        asked_again(desk);
        desk.tapes[0].lines.retain(|line| !line.contains(REFUSED));
        assert_eq!(desk.file_to(0, INTERRUPTED), Idle);
        assert_eq!(desk.rest_of_file(0), Idle);
    });
}

/// Claude's reminder that it waits is about the question asked, not one more.
#[test]
fn a_reminder_is_no_second_question() {
    on("approval", |desk| {
        asked(desk);
        let reminder = r#"{"session_id":"00000000-0000-4000-8000-000000000001","prompt_id":"00000000-0000-4000-8000-000000000004","hook_event_name":"Notification","notification_type":"permission_prompt"}"#;
        assert_eq!(desk.hook_line(0, reminder), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Working);
    });
}

/// A question that takes a text shows red until its own answer: its start
/// isn't one, though a digit was typed.
#[test]
fn a_digit_typed_into_a_question_leaves_it_waiting() {
    on("approval", |desk| {
        for line in &mut desk.tapes[0].lines {
            *line = line.replace("\"name\":\"Bash\"", "\"name\":\"AskUserQuestion\"");
        }
        let ask = desk.tapes[0].hooks[1].replace("\"Bash\"", "\"AskUserQuestion\"");
        desk.hook(0, 0);
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        desk.file_to(0, "\"tools-used\"");
        assert_eq!(desk.press(digit('1')), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Working);
    });
}

#[test]
fn an_interrupt_spyc_sees_no_key_for_leaves_the_agent_idle() {
    on("interrupt", |desk| {
        assert_eq!(desk.hook(0, 0), Working);
        assert_eq!(desk.file_to(0, INTERRUPTED), Idle);
        assert_eq!(desk.rest_of_file(0), Idle);
    });
}

/// The interruption's line may be read after the next prompt's hook.
#[test]
fn an_interruption_read_late_does_not_stop_the_next_turn() {
    on("interrupt", |desk| {
        desk.hook(0, 0);
        let next = desk.tapes[0].hooks[0].replace(
            "\"prompt_id\":\"00000000-0000-4000-8000-000000000004\"",
            "\"prompt_id\":\"00000000-0000-4000-8000-000000000099\"",
        );
        assert_ne!(next, desk.tapes[0].hooks[0]);
        assert_eq!(desk.hook_line(0, &next), Working);
        assert_eq!(desk.rest_of_file(0), Working);
    });
}

/// The recording up to the end of the first turn's `Stop`.
fn first_turn_done(desk: &mut Desk) {
    assert_eq!(desk.hook(0, 0), Working);
    desk.file_to(0, PROMPT);
    assert_eq!(desk.hook(0, 1), Working, "queued");
    desk.file_to(0, "\"enqueue\"");
    assert_eq!(desk.hook(0, 2), Done);
    assert_eq!(desk.file_to(0, TURN_ENDED), Done);
}

#[test]
fn a_queued_prompts_own_turn_works_and_is_done() {
    on("queued", |desk| {
        first_turn_done(desk);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.file_to(0, "\"end_turn\""), Working);
        assert_eq!(desk.hook(0, 3), Done);
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

/// Its lines read only once its `Stop` hook has run say nothing new.
#[test]
fn a_queued_turn_read_after_its_end_stays_done() {
    on("queued", |desk| {
        first_turn_done(desk);
        assert_eq!(desk.hook(0, 3), Done);
        assert_eq!(desk.file_to(0, PROMPT), Done);
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

/// A queued prompt taken into the running turn starts none of its own, and no
/// second `Stop` comes.
#[test]
fn a_queued_prompt_taken_into_the_running_turn_leaves_it_done() {
    on("queued", |desk| {
        let own = desk.tapes[0]
            .lines
            .iter()
            .rposition(|line| line.contains(PROMPT))
            .unwrap();
        desk.tapes[0].lines.truncate(own);
        first_turn_done(desk);
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

#[test]
fn two_queued_prompts_each_work_and_are_done() {
    on("queued", |desk| {
        // The second turn once more, under a third id.
        let again = |text: &str| text.replace("-000000000023\"", "-000000000098\"");
        let tape = &mut desk.tapes[0];
        let own = tape.lines.iter().rposition(|l| l.contains(PROMPT)).unwrap();
        let third: Vec<String> = tape.lines.iter().skip(own).map(|l| again(l)).collect();
        tape.lines.extend(third);
        tape.hooks.push(again(&tape.hooks[3]));
        assert_ne!(tape.hooks[3], tape.hooks[4]);
        first_turn_done(desk);
        for stop in [3, 4] {
            assert_eq!(desk.file_to(0, PROMPT), Working);
            assert_eq!(desk.hook(0, stop), Done);
            assert_eq!(desk.file_to(0, TURN_ENDED), Done);
        }
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

/// A queued turn that is interrupted runs no hook at all.
#[test]
fn a_queued_turn_that_is_interrupted_leaves_the_agent_idle() {
    on("queued", |desk| {
        first_turn_done(desk);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        let interruption = r#"{"type":"user","sessionId":"00000000-0000-4000-8000-000000000001","isSidechain":false,"timestamp":"2026-01-01T12:00:13.000Z","promptId":"00000000-0000-4000-8000-000000000023","rowSource":"harness","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
        assert_eq!(desk.write(0, &[interruption.to_owned()]), Idle);
    });
}

/// A queued turn whose `Stop` hook didn't run ends where the file says.
#[test]
fn a_queued_turn_with_no_stop_hook_is_done_by_the_file() {
    on("queued", |desk| {
        first_turn_done(desk);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.file_to(0, TURN_ENDED), Done);
    });
}

/// The agent's own `done` names no prompt, but it is about the turn at work.
#[test]
fn a_queued_turn_works_after_the_agents_own_done() {
    on("queued", |desk| {
        first_turn_done(desk);
        let response = desk.app.execute_mcp_command(McpCommand::ReportStatus {
            pane_id: Some(desk.tapes[0].pane.clone()),
            pane: None,
            status: "done".into(),
            ttl_ms: None,
            note: None,
            session_id: None,
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        });
        assert!(matches!(response, McpResponse::Ok { .. }), "{response:?}");
        assert_eq!(desk.file_to(0, PROMPT), Working);
    });
}

/// A background job and a subagent: the wait stays, and the turn its end
/// starts has a hook of its own.
#[test]
fn background_work_waits_through_the_files_lines() {
    for situation in ["background", "subagent"] {
        on(situation, |desk| {
            assert_eq!(desk.hook(0, 0), Working);
            desk.file_to(0, "\"end_turn\"");
            assert_eq!(desk.hook(0, 1), Waiting, "{situation}");
            assert_eq!(desk.file_to(0, TURN_ENDED), Waiting, "{situation}");
            assert_eq!(desk.hook(0, 2), Working, "{situation}");
            assert_eq!(desk.file_to(0, PROMPT), Working, "{situation}");
            assert_eq!(desk.hook(0, 3), Done, "{situation}");
            assert_eq!(desk.rest_of_file(0), Done, "{situation}");
        });
    }
}

/// A queued prompt whose turn starts while background work is pending.
#[test]
fn a_queued_turn_works_beside_background_work() {
    for situation in ["background", "subagent"] {
        on(situation, |desk| {
            desk.hook(0, 0);
            desk.file_to(0, "\"end_turn\"");
            assert_eq!(desk.hook(0, 1), Waiting);
            // Its turn has no hook of its own, so none names it.
            assert_eq!(desk.file_to(0, PROMPT), Working, "{situation}");
            assert_eq!(desk.hook(0, 3), Done, "{situation}");
        });
    }
}

/// A question beside a background job of the same tool: the job's start and
/// its call's result came before the key.
#[test]
fn a_background_job_does_not_answer_a_question() {
    on("background", |desk| {
        desk.hook(0, 0);
        desk.file_to(0, "\"tools-used\"");
        let ask = r#"{"session_id":"00000000-0000-4000-8000-000000000001","prompt_id":"00000000-0000-4000-8000-000000000005","hook_event_name":"PermissionRequest","tool_name":"Bash"}"#;
        assert_eq!(desk.hook_line(0, ask), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
        assert_eq!(desk.file_to(0, TURN_ENDED), Blocked);
    });
}

/// Two tabs at once: each follows its own recording. One out of view keeps its
/// hooks' dot until it is in view, when its file is read.
#[test]
fn two_tabs_at_once_keep_their_own_dots() {
    each("queued", |queued| {
        each("approval", |approval| {
            on_these(&[approval, queued], &mut |desk| {
                asked(desk);
                desk.hook(1, 0);
                desk.hook(1, 1);
                assert_eq!(desk.hook(1, 2), Done);
                desk.file_to(1, TURN_ENDED);
                assert_eq!(desk.file_to(1, PROMPT), Done, "its file isn't followed");
                assert_eq!(desk.dot(0), Blocked);
                desk.press(digit('1'));
                assert_eq!(desk.dot(1), Done);
                assert_eq!(desk.file_to(0, STARTED), Working);
                assert_eq!(desk.dot(1), Done);
                desk.look_at(1);
                assert_eq!(desk.dot(1), Working, "read once in view");
                assert_eq!(desk.dot(0), Working);
                assert_eq!(desk.hook(1, 3), Done);
            });
        });
    });
}

/// The user answers and looks elsewhere before the file says so: the answer is
/// found when the tab is in view again.
#[test]
fn an_answer_is_found_when_its_tab_is_in_view_again() {
    each("approval", |r| {
        on_these(&[r, r], &mut |desk| {
            asked(desk);
            desk.press(digit('1'));
            desk.look_at(1);
            assert_eq!(desk.file_to(0, STARTED), Blocked);
            desk.look_at(0);
            assert_eq!(desk.dot(0), Working);
        });
    });
}

/// With the strip off no file is followed: the hooks and the keys decide.
#[test]
fn with_no_file_followed_the_hooks_and_the_keys_decide() {
    on("queued", |desk| {
        desk.app.cmd_agent_hud("off");
        first_turn_done(desk);
        assert_eq!(desk.file_to(0, PROMPT), Done);
    });
    on("approval", |desk| {
        desk.app.cmd_agent_hud("off");
        asked(desk);
        assert_eq!(desk.press(digit('1')), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
    });
}

/// A file first read after the question was asked: a call that had started by
/// then may be an older one that did the same.
#[test]
fn a_file_first_read_after_the_question_answers_nothing_old() {
    on("approval", |desk| {
        desk.app.cmd_agent_hud("off");
        asked(desk);
        desk.file_to(0, STARTED);
        desk.press(digit('1'));
        desk.app.cmd_agent_hud("full");
        desk.follow();
        assert_eq!(desk.dot(0), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
    });
}

/// More calls between two reads than are kept: the one asked about is no
/// longer known.
#[test]
fn a_call_that_is_no_longer_kept_answers_nothing() {
    on("approval", |desk| {
        asked(desk);
        assert_eq!(desk.file_to(0, "\"tool_use\""), Blocked);
        let started = desk.tapes[0].lines.iter().find(|l| l.contains(STARTED));
        assert!(started.unwrap().contains("toolu_000017"));
        let call = std::fs::read_to_string(&desk.tapes[0].path).unwrap();
        let call = call.lines().find(|l| l.contains("toolu_000017")).unwrap();
        let other = |n: usize| {
            call.replace("\"name\":\"Bash\"", "\"name\":\"Read\"")
                .replace("toolu_000017", &format!("toolu_0001{n:02}"))
        };
        let many: Vec<_> = (1..40).map(other).collect();
        assert_eq!(desk.write(0, &many), Blocked);
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
    });
}

/// A subagent asks once the turn is over: with its answer, no turn is left
/// for a hook to end, so the output decides, as after Enter.
#[test]
fn a_subagents_question_answered_after_the_turn_opens_none() {
    on("approval", |desk| {
        asked(desk);
        let ask = desk.tapes[0].hooks[1].clone();
        assert_eq!(desk.hook(0, 2), Done);
        assert_eq!(desk.hook_line(0, &ask), Blocked);
        desk.press(digit('1'));
        assert_eq!(desk.file_to(0, STARTED), Idle);
        assert!(desk.info(0).reported.is_none());
        assert!(!desk.info(0).turn_open);
    });
}

/// Hooks that name no prompt, as an older Claude Code's or an older reporter's,
/// can't be matched with the file's turns.
#[test]
fn with_no_prompt_named_by_the_hooks_the_file_changes_no_turn() {
    each("queued", |queued| {
        let queued = queued.renamed("prompt_id", "promptID");
        on_these(&[&queued], &mut |desk| {
            first_turn_done(desk);
            assert_eq!(desk.file_to(0, PROMPT), Done);
        });
    });
}

/// A session resumed after its last turn was cut off, with no end in the file:
/// that turn isn't one at work now.
#[test]
fn a_turn_cut_off_before_a_resume_is_not_at_work() {
    on("resume", |desk| {
        desk.tapes[0]
            .lines
            .retain(|line| !line.contains(TURN_ENDED));
        desk.file_to(0, "\"end_turn\"");
        assert_eq!(desk.dot(0), Idle);
        assert_eq!(desk.hook(0, 2), Working);
        assert_eq!(desk.file_to(0, PROMPT), Working);
        assert_eq!(desk.hook(0, 3), Done);
        assert_eq!(desk.rest_of_file(0), Done);
    });
}

/// The hook's `session_id` pins the tab's conversation, which `-r` resumes and
/// whose file is followed.
#[test]
fn a_hooks_session_id_pins_the_tabs_conversation() {
    each("plain", |recorded| {
        let pinned = |recorded: &Recorded| {
            let mut pinned = None;
            on_these(&[recorded], &mut |desk| {
                desk.hook(0, 0);
                pinned = desk.info(0).pinned_session_id().map(str::to_owned);
            });
            pinned
        };
        assert_eq!(pinned(recorded), Some(session_of(&recorded.files[0].1)));
        assert_eq!(pinned(&recorded.renamed("session_id", "sessionID")), None);
    });
}
