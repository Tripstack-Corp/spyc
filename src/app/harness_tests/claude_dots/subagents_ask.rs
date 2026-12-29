//! Questions that their hooks say are a subagent's (`agent_id`, #2784): each
//! waits, and is over, by itself.
//!
//! No recording has one. `agent_id` in a hook that runs in a subagent is from
//! Claude Code's documentation, the rest from the recordings: the hook is an
//! approval's, and a subagent's files are as `subagent`'s are.

use super::*;

const INPUT: &str = r#"{"command":"touch pear.txt","description":"Make the pear file"}"#;
const CALL: &str = "\"tool_use\"";

fn ask(desk: &Desk, agent: &str, input: &str) -> String {
    let line = &desk.tapes[0].hooks[1];
    assert!(line.contains(INPUT), "{line}");
    let line = line.replace(INPUT, input);
    line.replacen('{', &format!("{{\"agent_id\":\"{agent}\","), 1)
}

fn asks(desk: &mut Desk, agent: &str, input: &str) -> AgentActivity {
    let line = ask(desk, agent, input);
    desk.hook_line(0, &line)
}

/// The main agent's `Stop`, which lists `agents` as running.
fn stops(desk: &mut Desk, agents: &[&str]) -> AgentActivity {
    let tasks: Vec<_> = (agents.iter())
        .map(|id| serde_json::json!({"id": id, "type": "subagent", "status": "running"}))
        .collect();
    let mut stop: serde_json::Value = serde_json::from_str(&desk.tapes[0].hooks[2]).unwrap();
    assert_eq!(stop["hook_event_name"], "Stop");
    stop["background_tasks"] = tasks.into();
    desk.hook_line(0, &stop.to_string())
}

impl Desk {
    fn write_beside(&mut self, name: &str, text: &str) -> AgentActivity {
        use std::io::Write as _;
        let dir = self.tapes[0].path.with_extension("").join("subagents");
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(name))
            .unwrap();
        writeln!(file, "{text}").unwrap();
        self.follow();
        self.dot(0)
    }

    fn starts_subagent(&mut self, agent: &str) {
        let meta = r#"{"agentType":"general-purpose","toolUseId":"toolu_000018"}"#;
        self.write_beside(&format!("agent-{agent}.meta.json"), meta);
    }

    fn subagent_ends(&mut self, agent: &str) -> AgentActivity {
        let dir = self.tapes[0].path.with_extension("").join("subagents");
        let name = format!("agent-{agent}.meta.json");
        std::fs::remove_file(dir.join(&name)).unwrap();
        self.write_beside(&name, r#"{"agentType":"general-purpose","finished":true}"#)
    }

    /// Subagent `agent` makes call `id`.
    fn makes(&mut self, agent: &str, id: &str, input: &str) -> AgentActivity {
        let input: serde_json::Value = serde_json::from_str(input).unwrap();
        let line = serde_json::json!({
            "type": "assistant", "isSidechain": true, "timestamp": "2026-01-01T12:00:08.000Z",
            "message": {"id": format!("msg_{id}"), "content": [
                {"type": "tool_use", "id": id, "name": "Bash", "input": input}
            ]}
        });
        self.write_beside(&format!("agent-{agent}.jsonl"), &line.to_string())
    }

    /// The result of subagent `agent`'s call `id`, a refusal's too.
    fn has_result(&mut self, agent: &str, id: &str) -> AgentActivity {
        let line = serde_json::json!({
            "type": "user", "isSidechain": true, "timestamp": "2026-01-01T12:00:09.000Z",
            "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": ""}]}
        });
        self.write_beside(&format!("agent-{agent}.jsonl"), &line.to_string())
    }
}

/// The main agent makes the very call the subagent asks about.
#[test]
fn the_main_agents_very_call_hides_no_subagents_question() {
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.starts_subagent("a1");
        desk.makes("a1", "toolu_a1", INPUT);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        desk.file_to(0, CALL);
        assert_eq!(desk.file_to(0, STARTED), Blocked);
        assert_eq!(desk.file_to(0, RESULT), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked, "the key alone");
        assert_eq!(desk.has_result("a1", "toolu_a1"), Working, "its own call");
    });
}

/// Nor does a call of one subagent answer another's question about the same,
/// and the last answer takes the red off.
#[test]
fn two_subagents_that_ask_the_same_need_two_answers() {
    on("approval", |desk| {
        desk.hook(0, 0);
        for agent in ["a1", "a2"] {
            desk.starts_subagent(agent);
            desk.makes(agent, &format!("toolu_{agent}"), INPUT);
            assert_eq!(asks(desk, agent, INPUT), Blocked);
        }
        assert_eq!(desk.has_result("a2", "toolu_a2"), Blocked);
        assert_eq!(desk.has_result("a1", "toolu_a1"), Working);
    });
}

/// Enter answers the question in front, the first asked, and no other.
#[test]
fn enter_at_the_first_of_two_questions_leaves_the_second() {
    on("approval", |desk| {
        desk.hook(0, 0);
        assert_eq!(desk.hook(0, 1), Blocked, "the main agent's");
        assert_eq!(asks(desk, "a1", r#"{"command":"make"}"#), Blocked);
        assert_eq!(desk.press(KeyCode::Enter), Blocked);
        desk.file_to(0, CALL);
        assert_eq!(desk.file_to(0, STARTED), Blocked, "that was the first");
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
    });
    // The main agent's own two. A dismissal ends its turn, and so both.
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.hook(0, 1);
        let other = desk.tapes[0].hooks[1].replace(INPUT, r#"{"command":"make"}"#);
        assert_eq!(desk.hook_line(0, &other), Blocked);
        assert_eq!(desk.press(KeyCode::Enter), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
        desk.hook(0, 3);
        desk.hook(0, 1);
        assert_eq!(desk.hook_line(0, &other), Blocked);
        assert_eq!(asks(desk, "a1", r#"{"command":"make"}"#), Blocked);
        assert_eq!(desk.press(KeyCode::Esc), Blocked, "the subagent's");
        assert_ne!(desk.press(KeyCode::Esc), Blocked);
    });
}

/// The main agent stops, is nudged and is prompted while a subagent's question
/// waits. Once that is answered, the dot is what the main agent last said.
#[test]
fn the_main_agent_goes_on_while_a_subagents_question_waits() {
    let nudge = |desk: &Desk| {
        let mut line: serde_json::Value = serde_json::from_str(&desk.tapes[0].hooks[2]).unwrap();
        line["hook_event_name"] = "Notification".into();
        line["notification_type"] = "idle_prompt".into();
        for list in ["background_tasks", "session_crons"] {
            line.as_object_mut().unwrap().remove(list);
        }
        line.to_string()
    };
    for (then, last) in [(0, Waiting), (1, Waiting), (2, Working), (3, Done)] {
        on("approval", |desk| {
            desk.hook(0, 0);
            desk.starts_subagent("a1");
            desk.makes("a1", "toolu_a1", INPUT);
            assert_eq!(asks(desk, "a1", INPUT), Blocked);
            assert_eq!(stops(desk, &["a1"]), Blocked, "it stops");
            if then > 0 {
                let line = nudge(desk);
                assert_eq!(desk.hook_line(0, &line), Blocked, "it is nudged");
            }
            if then > 1 {
                assert_eq!(desk.hook(0, 3), Blocked, "it is prompted");
            }
            if then > 2 {
                assert_eq!(stops(desk, &["a1"]), Blocked, "it stops again");
                assert_eq!(desk.has_result("a1", "toolu_a1"), Waiting);
                assert_eq!(stops(desk, &[]), Done);
            } else {
                assert_eq!(desk.has_result("a1", "toolu_a1"), last);
            }
            assert_eq!(desk.info(0).activity, last, "{then}");
        });
    }
}

/// A question asked once the turn is over: the dot goes back to the wait.
#[test]
fn a_question_answered_after_the_turn_goes_back_to_the_wait() {
    for by_enter in [true, false] {
        on("approval", |desk| {
            desk.hook(0, 0);
            desk.starts_subagent("a1");
            desk.makes("a1", "toolu_a1", INPUT);
            assert_eq!(stops(desk, &["a1"]), Waiting);
            assert_eq!(asks(desk, "a1", INPUT), Blocked);
            let dot = if by_enter {
                desk.press(KeyCode::Enter)
            } else {
                desk.has_result("a1", "toolu_a1")
            };
            assert_eq!(dot, Waiting, "Enter: {by_enter}");
        });
    }
}

/// A subagent that is gone waits for nobody, though its question never had an
/// answer: its files say it finished, or the main agent's `Stop` doesn't list
/// it.
#[test]
fn a_question_ends_with_its_subagent() {
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.starts_subagent("a1");
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        assert_eq!(desk.subagent_ends("a1"), Working);
    });
    on("approval", |desk| {
        desk.hook(0, 0);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        assert_eq!(asks(desk, "a2", INPUT), Blocked);
        assert_eq!(stops(desk, &["a2"]), Blocked);
        assert_eq!(stops(desk, &[]), Done);
    });
    // A `Stop` with no list, an older Claude Code's.
    on("approval", |desk| {
        desk.hook(0, 0);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        let stop = desk.tapes[0].hooks[2].replace("\"background_tasks\"", "\"tasks\"");
        assert_ne!(stop, desk.tapes[0].hooks[2]);
        assert_eq!(desk.hook_line(0, &stop), Done);
    });
    // One that had finished and was sent more may ask again.
    on("approval", |desk| {
        desk.hook(0, 0);
        desk.starts_subagent("a1");
        desk.subagent_ends("a1");
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        desk.follow();
        assert_eq!(desk.dot(0), Blocked);
    });
}

/// With the strip off no file says that a number answered a question. While no
/// key was typed since it was asked it waits; after one, the main agent's next
/// hook ends it, as it does any question's, and Enter ends each that a number
/// may have answered.
#[test]
fn with_the_strip_off_a_key_and_the_next_hook_end_a_question() {
    on("approval", |desk| {
        desk.app.cmd_agent_hud("off");
        desk.hook(0, 0);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        assert_eq!(stops(desk, &["a1"]), Blocked);
        assert_eq!(desk.hook(0, 3), Blocked);
        assert_eq!(desk.press(digit('1')), Blocked, "the key alone");
        assert_eq!(stops(desk, &["a1"]), Waiting);

        desk.hook(0, 3);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        desk.press(digit('1'));
        assert_eq!(asks(desk, "a2", INPUT), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
    });
}

/// A failed request asks nothing, whoever's it is: the next prompt ends it.
#[test]
fn a_subagents_failed_turn_is_no_question_of_its_own() {
    on("approval", |desk| {
        desk.hook(0, 0);
        let line = r#"{"agent_id":"a1","hook_event_name":"StopFailure","error":"server_error"}"#;
        desk.hook_line(0, line);
        assert_eq!(desk.hook(0, 3), Working);
    });
}

/// Without the strip, one number answers one question, the first asked.
#[test]
fn with_the_strip_off_a_number_answers_the_first_question_alone() {
    on("approval", |desk| {
        desk.app.cmd_agent_hud("off");
        desk.hook(0, 0);
        desk.hook(0, 1);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        desk.press(digit('1'));
        assert_eq!(stops(desk, &["a1"]), Blocked, "the subagent's waits");
        desk.press(digit('1'));
        assert_eq!(stops(desk, &["a1"]), Waiting);
    });
}

/// Without the strip, only a key that may have answered a question lets the main
/// agent's next hook end it: one that moves in the list or on the screen, the
/// mouse or a focus report doesn't.
#[test]
fn with_the_strip_off_a_key_that_answers_nothing_leaves_the_question() {
    let key = |code| PaneInput::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let quiet = [
        key(KeyCode::Down),
        key(KeyCode::Up),
        key(KeyCode::Left),
        key(KeyCode::PageDown),
        key(KeyCode::PageUp),
        key(KeyCode::Home),
        key(KeyCode::Tab),
        PaneInput::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL)),
        PaneInput::Bytes(b"\x1b[B".to_vec()),
        PaneInput::Bytes(b"\x1b[<0;10;5M".to_vec()),
        PaneInput::Bytes(b"\x1b[I".to_vec()),
        PaneInput::Bytes(b"\x1b[O".to_vec()),
    ];
    on("approval", |desk| {
        desk.app.cmd_agent_hud("off");
        desk.hook(0, 0);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        let mut ended = Vec::new();
        for input in &quiet {
            let tabs = desk.app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            crate::app::effect::clear_blocked_for_input(tabs.active_info_mut(), input, None);
            if stops(desk, &["a1"]) != Blocked {
                ended.push(format!("{input:?}"));
                asks(desk, "a1", INPUT);
            }
        }
        assert!(ended.is_empty(), "{ended:#?}");
    });
    for code in [digit('2'), digit('y'), KeyCode::BackTab] {
        on("approval", |desk| {
            desk.app.cmd_agent_hud("off");
            desk.hook(0, 0);
            assert_eq!(asks(desk, "a1", INPUT), Blocked);
            assert_eq!(desk.press(code), Blocked, "{code:?} alone");
            assert_eq!(stops(desk, &["a1"]), Waiting, "{code:?}");
        });
    }
}

/// A question whose hook has no hash is ended by a key alone, and not another
/// agent's with it.
#[test]
fn enter_at_a_question_with_no_hash_leaves_a_subagents() {
    on("approval", |desk| {
        desk.hook(0, 0);
        let bare = desk.tapes[0].hooks[1].replace("\"tool_input\"", "\"toolInput\"");
        assert_eq!(desk.hook_line(0, &bare), Blocked);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        assert_eq!(desk.press(KeyCode::Enter), Blocked);
        assert_ne!(desk.press(KeyCode::Enter), Blocked);
    });
}

/// A dismissed question of the main agent's ends its turn: it isn't shown at
/// work once the subagent's is over too.
#[test]
fn a_dismissal_leaves_no_turn_at_work() {
    on("approval", |desk| {
        desk.hook(0, 0);
        assert_eq!(asks(desk, "a1", INPUT), Blocked);
        assert_eq!(desk.hook(0, 1), Blocked);
        assert_eq!(desk.press(KeyCode::Enter), Blocked);
        let dot = desk.press(KeyCode::Esc);
        assert!(!matches!(dot, Blocked | Working), "{dot:?}");
    });
}
