//! What each agent's reader makes of a session file of its agent's.

use std::path::Path;

use serde_json::{Value, json};

use super::{Found, LastAnswer, NoAnswer, Since};
use crate::state::sessions::AgentKind;

/// What `kind`'s reader finds in a session file of these lines.
fn read(kind: AgentKind, lines: &[String]) -> Found {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let spec = crate::agent::profile_for(kind).transcript().unwrap();
    (spec.last_answer)(&path)
}

/// Each case's records, and what the reader is to find in them.
fn check(kind: AgentKind, cases: Vec<(&str, Vec<Value>, Found)>) {
    let mut wrong = Vec::new();
    for (case, records, want) in cases {
        let lines: Vec<String> = records.iter().map(Value::to_string).collect();
        let found = read(kind, &lines);
        if found != want {
            wrong.push(format!("{case}: {found:?}, not {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn answer(text: &str, since: Since) -> LastAnswer {
    let text = text.to_owned();
    LastAnswer { text, since }
}

mod claude {
    use super::*;

    fn said(id: &str, stop: Option<&str>, block: &Value) -> Value {
        json!({"parentUuid": null, "isSidechain": false, "type": "assistant",
               "message": {"id": id, "model": "claude-x", "stop_reason": stop, "content": [block]}})
    }
    fn text(id: &str, stop: Option<&str>, text: &str) -> Value {
        said(id, stop, &json!({"type": "text", "text": text}))
    }
    fn call(id: &str) -> Value {
        let call = json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {}});
        said(id, Some("tool_use"), &call)
    }
    fn result() -> Value {
        json!({"parentUuid": null, "type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "the tool's words"}]}})
    }
    fn prompt() -> Value {
        json!({"parentUuid": null, "type": "user", "turnPromptId": "p",
               "message": {"content": "a prompt"}})
    }
    fn turn_over() -> Value {
        json!({"parentUuid": null, "type": "system", "subtype": "turn_duration"})
    }
    fn flagged(mut record: Value, flag: &str) -> Value {
        record[flag] = true.into();
        record
    }
    fn synthetic(mut record: Value) -> Value {
        record["message"]["model"] = "<synthetic>".into();
        record
    }

    const END: Option<&str> = Some("end_turn");

    #[test]
    fn the_last_message_with_text_is_the_answer() {
        let new = "\n# New\n\n- **one**\n- two\n";
        let thinking = json!({"type": "thinking", "thinking": "a thought"});
        check(
            AgentKind::Claude,
            vec![
                (
                    "the newest of two, as written",
                    vec![
                        prompt(),
                        text("a", END, "old"),
                        prompt(),
                        text("b", END, new),
                        turn_over(),
                    ],
                    Ok(answer("# New\n\n- **one**\n- two", Since::Nothing)),
                ),
                (
                    "the text blocks of one message go together",
                    vec![
                        text("a", END, "old"),
                        said("b", END, &thinking),
                        text("b", END, "first"),
                        text("b", END, "second"),
                    ],
                    Ok(answer("first\n\nsecond", Since::Nothing)),
                ),
                (
                    "a result between the records of one message",
                    vec![
                        prompt(),
                        text("a", Some("tool_use"), "I look."),
                        result(),
                        call("a"),
                        result(),
                    ],
                    Ok(answer("I look.", Since::Works)),
                ),
                (
                    "a message of calls alone is passed over",
                    vec![text("a", END, "old"), prompt(), call("b"), result()],
                    Ok(answer("old", Since::Works)),
                ),
                (
                    "a subagent's",
                    vec![
                        text("a", END, "mine"),
                        flagged(text("b", END, "its"), "isSidechain"),
                    ],
                    Ok(answer("mine", Since::Nothing)),
                ),
                ("none yet", vec![], Err(NoAnswer::NoneYet(Since::Nothing))),
            ],
        );
    }

    #[test]
    fn only_a_whole_message_is_the_answer() {
        let interrupted = json!({"type": "user", "message": {"content": [
            {"type": "text", "text": "[Request interrupted by user]"}]}});
        check(
            AgentKind::Claude,
            vec![
                (
                    "one still being written",
                    vec![text("a", END, "whole"), prompt(), text("b", None, "half")],
                    Ok(answer("whole", Since::Works)),
                ),
                (
                    "one with no reason to stop, once the turn is over",
                    vec![text("a", None, "whole"), turn_over()],
                    Ok(answer("whole", Since::Nothing)),
                ),
                (
                    "one that was stopped midway",
                    vec![
                        text("a", END, "whole"),
                        prompt(),
                        flagged(text("b", None, "half"), "isAbortedMidStream"),
                        interrupted,
                    ],
                    Ok(answer("whole", Since::CutShort)),
                ),
                (
                    "an API error in the agent's place",
                    vec![
                        text("a", END, "mine"),
                        prompt(),
                        synthetic(text("b", Some("stop_sequence"), "API Error: 500")),
                    ],
                    Ok(answer("mine", Since::Nothing)),
                ),
                (
                    "none yet, at work",
                    vec![prompt(), call("a"), result()],
                    Err(NoAnswer::NoneYet(Since::Works)),
                ),
            ],
        );
    }

    /// `record`, whose `uuid` is `id`, as the one after `parent`.
    fn after(parent: Option<&str>, id: &str, mut record: Value) -> Value {
        record["parentUuid"] = parent.into();
        record["uuid"] = id.into();
        record
    }

    /// A rewind leaves the turns it takes back in the file, and the next prompt
    /// follows the record that was gone back to.
    #[test]
    fn an_answer_a_rewind_took_back_is_not_the_last() {
        let first = || {
            vec![
                after(None, "1", prompt()),
                after(Some("1"), "2", text("a", END, "kept")),
                after(Some("2"), "3", turn_over()),
                after(Some("3"), "4", prompt()),
                after(Some("4"), "5", text("b", END, "taken back")),
                after(Some("5"), "6", turn_over()),
            ]
        };
        let then = |more: Vec<Value>| [first(), more].concat();
        let boundary = json!({"type": "system", "subtype": "compact_boundary",
                              "logicalParentUuid": "6"});
        let command = json!({"type": "system", "subtype": "local_command"});
        check(
            AgentKind::Claude,
            vec![
                (
                    "at work on the prompt after the rewind",
                    then(vec![after(Some("3"), "7", prompt())]),
                    Ok(answer("kept", Since::Works)),
                ),
                (
                    "back to the first prompt",
                    then(vec![after(None, "7", prompt())]),
                    Err(NoAnswer::NoneYet(Since::Works)),
                ),
                (
                    "a compaction is no rewind",
                    then(vec![after(None, "7", boundary)]),
                    Ok(answer("taken back", Since::Nothing)),
                ),
                (
                    "nor is a command of Claude Code's own",
                    then(vec![after(None, "7", command)]),
                    Ok(answer("taken back", Since::Nothing)),
                ),
            ],
        );
    }

    #[test]
    fn a_recorded_session_gives_its_last_answer() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude@2.1.352");
        let spec = crate::agent::profile_for(AgentKind::Claude)
            .transcript()
            .unwrap();
        for (session, want) in [
            ("approval", Some("Done.")),
            ("background", Some("Done.")),
            ("compaction", Some("Yellow.")),
            ("fork", Some("Green.")),
            ("interrupt", None),
            ("plain", Some("Hello, garden.")),
            ("queued", Some("Blue.")),
            ("resume", Some("Blue.")),
            ("subagent", Some("Done.")),
            ("turns", Some("Yellow.")),
        ] {
            let found = (spec.last_answer)(&dir.join(session).join("session.jsonl"));
            let want = want.map_or(Err(NoAnswer::NoneYet(Since::CutShort)), |text| {
                Ok(answer(text, Since::Nothing))
            });
            assert_eq!(found, want, "{session}");
        }
    }

    /// Claude Code writes as spyc reads.
    #[test]
    fn a_line_half_written_is_passed_over() {
        let whole = text("a", END, "whole").to_string();
        let half = text("b", END, "half").to_string();
        let half = half[..half.len() - 9].to_owned();
        let found = read(AgentKind::Claude, &[whole, half]);
        assert_eq!(found, Ok(answer("whole", Since::Nothing)));
    }

    #[test]
    fn a_long_answer_is_whole() {
        let long = "a line of it\n".repeat(400_000);
        let line = text("a", END, &long).to_string();
        let found = read(AgentKind::Claude, &[line]);
        assert_eq!(found.map(|a| a.text.len()), Ok(long.len() - 1));
    }
}

mod codex {
    use super::*;

    /// A line of a rollout, its keys in the order codex writes them.
    fn line(kind: &str, payload: &str) -> String {
        format!(r#"{{"timestamp":"2026-12-18T00:00:00.151Z","type":"{kind}","payload":{payload}}}"#)
    }
    fn event(kind: &str) -> String {
        line("event_msg", &format!(r#"{{"type":"{kind}"}}"#))
    }
    fn message(text: &str) -> String {
        let payload = format!(r#"{{"type":"agent_message","message":"{text}"}}"#);
        line("event_msg", &payload)
    }
    fn item(text: &str) -> String {
        let content = format!(r#"[{{"type":"Text","text":"{text}"}}]"#);
        let item = format!(r#"{{"type":"AgentMessage","id":"m","content":{content}}}"#);
        let payload = format!(r#"{{"type":"item_completed","item":{item}}}"#);
        line("event_msg", &payload)
    }
    fn prompt() -> String {
        line(
            "event_msg",
            r#"{"type":"user_message","message":"a prompt"}"#,
        )
    }
    fn output() -> String {
        let payload = r#"{"type":"function_call_output","call_id":"c","output":"out"}"#;
        line("response_item", payload)
    }

    /// Each rollout starts with its `session_meta`.
    fn check(cases: Vec<(&str, Vec<String>, Found)>) {
        let meta = line(
            "session_meta",
            r#"{"id":"019e8b21-9e7c-7553-a118-d1cdada7d1a6"}"#,
        );
        for (case, mut lines, want) in cases {
            lines.insert(0, meta.clone());
            assert_eq!(read(AgentKind::Codex, &lines), want, "{case}");
        }
    }

    #[test]
    fn the_last_message_with_text_is_the_answer() {
        check(vec![
            (
                "the newest of two, as written",
                vec![
                    message("old"),
                    prompt(),
                    message(r"# New\n\n- one\n"),
                    event("task_complete"),
                ],
                Ok(answer("# New\n\n- one", Since::Nothing)),
            ),
            (
                "an item",
                vec![event("turn_started"), item("mine"), event("turn_complete")],
                Ok(answer("mine", Since::Nothing)),
            ),
            (
                "a blank message",
                vec![message("mine"), message(r" \n")],
                Ok(answer("mine", Since::Nothing)),
            ),
            ("none yet", vec![], Err(NoAnswer::NoneYet(Since::Nothing))),
        ]);
    }

    /// Codex leaves the turns that Esc Esc takes back in the rollout, and writes
    /// how many they are.
    #[test]
    fn an_answer_codex_took_back_is_not_the_last() {
        let turn = |text: &str| {
            vec![
                event("task_started"),
                prompt(),
                message(text),
                event("task_complete"),
            ]
        };
        let back = |turns: u32| {
            let payload = format!(r#"{{"type":"thread_rolled_back","num_turns":{turns}}}"#);
            vec![line("event_msg", &payload)]
        };
        let steered = vec![
            event("task_started"),
            prompt(),
            message("half way"),
            prompt(),
            message("steered"),
            event("task_complete"),
        ];
        check(vec![
            (
                "the last turn",
                [turn("kept"), turn("gone"), back(1)].concat(),
                Ok(answer("kept", Since::Nothing)),
            ),
            (
                "a turn with two prompts",
                [turn("kept"), steered, back(1)].concat(),
                Ok(answer("kept", Since::Nothing)),
            ),
            (
                "twice, with a turn between",
                [
                    turn("kept"),
                    turn("b"),
                    turn("c"),
                    back(1),
                    turn("d"),
                    back(2),
                ]
                .concat(),
                Ok(answer("kept", Since::Nothing)),
            ),
            (
                "a new answer since",
                [turn("gone"), back(1), turn("new")].concat(),
                Ok(answer("new", Since::Nothing)),
            ),
            (
                "at work since",
                [
                    turn("kept"),
                    turn("gone"),
                    back(1),
                    vec![event("task_started"), prompt()],
                ]
                .concat(),
                Ok(answer("kept", Since::Works)),
            ),
            (
                "all of them",
                [turn("gone"), back(1)].concat(),
                Err(NoAnswer::NoneYet(Since::Nothing)),
            ),
        ]);
    }

    #[test]
    fn the_newest_turn_event_says_whether_codex_works() {
        check(vec![
            (
                "at work",
                vec![
                    message("mine"),
                    event("task_complete"),
                    event("task_started"),
                    prompt(),
                    output(),
                    event("token_count"),
                ],
                Ok(answer("mine", Since::Works)),
            ),
            (
                "stopped",
                vec![
                    event("task_started"),
                    message("mine"),
                    output(),
                    event("turn_aborted"),
                ],
                Ok(answer("mine", Since::Nothing)),
            ),
            (
                "no word of turns",
                vec![prompt(), message("mine")],
                Ok(answer("mine", Since::Nothing)),
            ),
            (
                "none yet, at work",
                vec![event("task_started"), prompt(), output()],
                Err(NoAnswer::NoneYet(Since::Works)),
            ),
        ]);
    }
}

mod agy {
    use super::*;

    fn said(step: u64, text: &str) -> Value {
        json!({"step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE",
               "status": "DONE", "content": text})
    }
    fn calls(step: u64, text: &str) -> Value {
        let mut record = said(step, text);
        record["tool_calls"] = json!([{"name": "run_command", "args": {}}]);
        record
    }
    fn prompt(step: u64) -> Value {
        json!({"step_index": step, "source": "USER_EXPLICIT", "type": "USER_INPUT",
               "status": "DONE", "content": "a prompt"})
    }
    fn result(step: u64) -> Value {
        json!({"step_index": step, "source": "MODEL", "type": "RUN_COMMAND",
               "status": "DONE", "content": "the tool's words"})
    }

    #[test]
    fn the_last_response_with_text_is_the_answer() {
        let mut half = said(3, "half");
        half["status"] = "RUNNING".into();
        check(
            AgentKind::Agy,
            vec![
                (
                    "the newest of two, as written",
                    vec![
                        prompt(0),
                        said(1, "old"),
                        prompt(2),
                        said(3, "# New\n\n- one\n"),
                    ],
                    Ok(answer("# New\n\n- one", Since::Nothing)),
                ),
                (
                    "at work",
                    vec![
                        prompt(0),
                        said(1, "mine"),
                        prompt(2),
                        calls(3, ""),
                        result(4),
                    ],
                    Ok(answer("mine", Since::Works)),
                ),
                (
                    "one with calls",
                    vec![prompt(0), calls(1, "I look."), result(2)],
                    Ok(answer("I look.", Since::Works)),
                ),
                (
                    "one still being written",
                    vec![said(1, "whole"), prompt(2), half],
                    Ok(answer("whole", Since::Works)),
                ),
                (
                    "a step written after a higher one, and one written again",
                    vec![said(4, "half of it"), said(4, "all of it"), said(2, "old")],
                    Ok(answer("all of it", Since::Nothing)),
                ),
                (
                    "none yet, at work",
                    vec![prompt(0)],
                    Err(NoAnswer::NoneYet(Since::Works)),
                ),
                ("none yet", vec![], Err(NoAnswer::NoneYet(Since::Nothing))),
            ],
        );
    }

    /// Agy cuts a long response in `transcript.jsonl`; `transcript_full.jsonl`
    /// beside it has the whole.
    #[test]
    fn a_response_cut_in_the_file_is_taken_from_the_full_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let mut cut = said(1, "the st");
        cut["truncated_fields"] = json!(["content"]);
        std::fs::write(&path, format!("{cut}\n")).unwrap();
        let spec = crate::agent::profile_for(AgentKind::Agy)
            .transcript()
            .unwrap();
        assert_eq!((spec.last_answer)(&path), Err(NoAnswer::CutInFile));

        let full = said(1, "the start and the end");
        std::fs::write(
            dir.path().join("transcript_full.jsonl"),
            format!("{full}\n"),
        )
        .unwrap();
        let want = Ok(answer("the start and the end", Since::Nothing));
        assert_eq!((spec.last_answer)(&path), want);
    }
}

/// Agy's history names a conversation that began in this folder as the tab did.
#[test]
fn a_conversation_agy_did_not_name_is_not_the_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let history = dir.path().join(".gemini/antigravity-cli/history.jsonl");
    std::fs::create_dir_all(history.parent().unwrap()).unwrap();
    let line = json!({"workspace": dir.path(), "conversationId": "another", "timestamp": 7000});
    std::fs::write(&history, format!("{line}\n")).unwrap();
    let query = crate::agent::TranscriptQuery {
        cwd: dir.path(),
        spawn_epoch_secs: 7,
        command: "agy",
        session_id: None,
        codex_home: None,
        claude_home: None,
    };
    let spec = crate::agent::profile_for(AgentKind::Agy)
        .transcript()
        .unwrap();
    crate::state::sessions::with_agy_home(dir.path(), || {
        assert!((spec.resolve)(query).is_some(), "it is what `^a v` guesses");
        assert_eq!((spec.known)(query), None);
    });
}

#[test]
fn a_file_that_is_gone_is_said_to_be() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Agy] {
        let spec = crate::agent::profile_for(kind).transcript().unwrap();
        let found = (spec.last_answer)(&dir.path().join("gone.jsonl"));
        assert_eq!(found, Err(NoAnswer::NoFile), "{kind:?}");
    }
}
