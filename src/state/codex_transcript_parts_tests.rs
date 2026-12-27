//! A codex session read from its end: the newest messages reach the view before
//! the older ones are read, and what it holds in the end is what one read from
//! the start would show, each record once, whatever happens to the file.

use std::cell::Cell;
use std::os::unix::fs::FileExt as _;

use serde_json::json;

use super::*;
use crate::state::TranscriptDoc;

const PARENT: &str = "01a0f326-77c0-7821-9646-973bfc172364";
const FORK: &str = "01a0f367-35cc-7ad0-bef6-b4d87f0b127f";

/// A line of a rollout as codex writes one, numbered if `n` is even, at minute
/// `at` of a day, or with no time.
fn line(n: usize, at: Option<usize>, kind: &str, payload: &serde_json::Value) -> String {
    let at = at.map_or_else(
        || "never".to_owned(),
        |at| {
            format!(
                "2026-12-{:02}T{:02}:{:02}:00.151Z",
                10 + at / 1440,
                at / 60 % 24,
                at % 60
            )
        },
    );
    let ordinal = if n.is_multiple_of(2) {
        format!(r#""ordinal":{n},"#)
    } else {
        String::new()
    };
    format!(r#"{{"timestamp":"{at}",{ordinal}"type":"{kind}","payload":{payload}}}"#) + "\n"
}

fn prompt(at: usize, text: &str) -> String {
    let payload = json!({"type": "user_message", "message": text});
    line(1, Some(at), "event_msg", &payload)
}

/// `n` prompts, all of one length, so any can be written over in place.
fn prompts(n: usize) -> String {
    (0..n)
        .map(|i| prompt(i / 3, &format!("prompt {i:06}")))
        .collect()
}

fn meta(id: &str, base: Option<(&str, usize)>) -> String {
    let mut payload = json!({"id": id, "cwd": "/tmp"});
    if let Some((thread, end)) = base {
        payload["history_base"] = json!({"thread_id": thread, "end_byte_offset": end});
    }
    line(1, Some(0), "session_meta", &payload)
}

/// Write the rollout of session `id` where codex keeps it.
fn rollout(home: &Path, id: &str, body: &str) -> PathBuf {
    let day = home.join("sessions/2026/12/10");
    std::fs::create_dir_all(&day).unwrap();
    let path = day.join(format!("rollout-2026-12-10T00-00-00-{id}.jsonl"));
    std::fs::write(&path, body).unwrap();
    path
}

const fn look<'a>(
    theme: &'a Theme,
    tz: &'a jiff::tz::TimeZone,
    show_tool_calls: bool,
) -> TranscriptLook<'a> {
    TranscriptLook {
        theme,
        width: Some(80),
        show_tool_calls,
        tz,
    }
}

/// The parts the session at `path` comes in, `each` run as each one comes.
fn parts_of(path: &Path, sizes: Sizes, tools: bool, mut each: impl FnMut()) -> Vec<TranscriptPart> {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let mut parts = Vec::new();
    send_parts(
        path,
        &look(&theme, &tz, tools),
        sizes,
        &|| true,
        &mut |part| {
            parts.push(part);
            each();
        },
    );
    parts
}

/// The parts one above the other.
fn joined(parts: Vec<TranscriptPart>) -> TranscriptDoc {
    transcript_parts::joined(|send| parts.into_iter().for_each(send))
}

fn text_of(doc: &TranscriptDoc) -> Vec<String> {
    doc.lines.iter().map(ToString::to_string).collect()
}

/// What one read of `jsonl` from the start shows.
fn read_forward(jsonl: &str, tools: bool) -> TranscriptDoc {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let records = jsonl
        .lines()
        .rev()
        .map(|line| Record::Text(line.to_owned()));
    let records: Vec<Record> = records.collect();
    let mut pages = Pages {
        look: &look(&theme, &tz, tools),
        session: String::new(),
        shown: HashSet::new(),
    };
    pages.render(Above::Nothing, &records).doc
}

/// `n` turns with all that a cut could fall in: calls written twice, calls whose
/// results cross, replies written twice, prose in several scripts, diagrams,
/// messages with no time, days that change, and records that don't show. Each
/// message, call and result has a letter and a number of its own.
fn conversation(from: usize, n: usize) -> String {
    let mut jsonl = String::new();
    for i in from..from + n {
        let at = (i % 7 != 6).then_some(i / 3 + i / 11 * 700);
        let mut put = |kind: &str, payload: serde_json::Value| {
            jsonl.push_str(&line(i, at, kind, &payload));
        };
        let item = |item: serde_json::Value| json!({"type": "item_completed", "thread_id": "t", "turn_id": "u", "item": item});
        let call = |n: &str| {
            json!({"type": "function_call", "id": format!("fc-{n}"), "name": "exec_command",
                   "arguments": format!("{{\"cmd\":\"c{n}.\"}}"), "call_id": format!("call-{n}")})
        };
        let ran = |n: &str| {
            item(
                json!({"type": "CommandExecution", "id": format!("call-{n}"),
                        "command": format!("c{n}."), "aggregated_output": format!("o{n}.\nmore")}),
            )
        };
        let output = |n: &str| {
            json!({"type": "function_call_output", "call_id": format!("call-{n}"),
                   "output": format!("o{n}. as the wire has it")})
        };
        let said = |text: &str| {
            item(json!({"type": "AgentMessage", "id": format!("msg-{i}"),
                        "content": [{"type": "Text", "text": text}]}))
        };
        let (a, b) = (format!("{i}1"), format!("{i}2"));
        match i % 9 {
            0 => put(
                "event_msg",
                json!({"type": "user_message", "message": format!("m{i}. où est 漢字 🌶️?\nsecond")}),
            ),
            1 => put(
                "event_msg",
                item(json!({"type": "UserMessage", "id": format!("user-{i}"),
                            "content": [{"type": "text", "text": format!("m{i}. prompt")}]})),
            ),
            2 => {
                put(
                    "response_item",
                    json!({"type": "reasoning", "encrypted_content": "é".repeat(90)}),
                );
                put(
                    "event_msg",
                    said(&format!(
                        "m{i}. flow\n\n```mermaid\ngraph TD\n  A --> B\n```"
                    )),
                );
                put("event_msg", json!({"type": "token_count", "info": null}));
            }
            3 => {
                put("response_item", call(&a));
                put("event_msg", ran(&a));
                put("response_item", output(&a));
            }
            4 => {
                let text = format!("m{i}. *élan*\n\n| Name | Âge |\n|---|---|\n| Ann | 3 |");
                put("event_msg", said(&text));
                put("event_msg", said(&text));
            }
            5 => {
                put("response_item", call(&a));
                put("response_item", call(&b));
                put("event_msg", ran(&b));
                // Both ended before either result: a cut between them would
                // show the results the other way round.
                if i % 2 == 0 {
                    put("event_msg", ran(&a));
                }
                put("response_item", output(&a));
                put("response_item", output(&b));
            }
            6 => put(
                "compacted",
                json!({"message": "", "replacement_history": ["é".repeat(99)]}),
            ),
            7 => {
                put(
                    "event_msg",
                    json!({"type": "agent_message", "message": format!("m{i}. reply")}),
                );
                jsonl.push_str("not a record\n\n");
            }
            _ => put("event_msg", said("  \n\n")),
        }
    }
    jsonl
}

/// Everything a view gets of `doc`: its text and styles, times, what a copy
/// leaves out, and its diagrams.
fn all_of(doc: &TranscriptDoc) -> impl PartialEq + std::fmt::Debug + use<> {
    let marks = |i: usize| {
        let copied = doc.display_only.text(i, &doc.lines[i]);
        (doc.display_only.time(i).map(str::to_owned), copied)
    };
    let diagram = |b: &crate::ui::markdown::MermaidBlock| (b.line_range.clone(), b.source.clone());
    (
        doc.lines.clone(),
        (0..doc.lines.len()).map(marks).collect::<Vec<_>>(),
        doc.mermaid_blocks.iter().map(diagram).collect::<Vec<_>>(),
    )
}

/// The letters and numbers of what `doc` shows, in order.
fn names(doc: &TranscriptDoc) -> Vec<String> {
    let mut names = Vec::new();
    for line in text_of(doc) {
        for word in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
            let name = word.strip_suffix('.').unwrap_or_default();
            if let Some(number) = name.strip_prefix(['m', 'c', 'o'])
                && number.parse::<usize>().is_ok()
            {
                names.push(name.to_owned());
            }
        }
    }
    names
}

/// The newest part comes before the start of the file has been read: a prompt
/// written over near it as that part comes shows its new text.
#[test]
fn the_newest_part_comes_before_the_oldest_records_are_read() {
    let home = tempfile::tempdir().unwrap();
    let jsonl = prompts(20_000);
    let path = rollout(home.path(), PARENT, &jsonl);
    // Past the file's opening bytes, which tell whether it is still the same.
    let over = prompt(20, "PROMPT 000060");
    assert_eq!(over.len(), jsonl.len() / 20_000);
    let first = Cell::new(true);
    let parts = parts_of(&path, Sizes::VIEW, true, || {
        if first.replace(false) {
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            let at = 60 * over.len() as u64;
            file.write_all_at(over.as_bytes(), at).unwrap();
        }
    });
    assert!(parts[0].doc.lines.len() >= 500 && parts[0].above.is_none());
    assert!(parts[0].doc.display_only.has_times());
    let text = text_of(&joined(parts));
    assert!(text.iter().any(|l| l == "❯ prompt 019999"));
    assert!(text.iter().any(|l| l == "❯ PROMPT 000060"));
    let shown = text.iter().filter(|l| l.starts_with("❯ ")).count();
    assert_eq!(shown, 20_000);
}

/// Wherever the blocks and the parts are cut, the parts one above the other are
/// what one read from the start shows, also of a fork and what it inherited.
#[test]
fn the_parts_add_up_to_one_read_from_the_start() {
    let home = tempfile::tempdir().unwrap();
    let inherited = meta(PARENT, None) + &conversation(0, 60);
    let after = conversation(500, 9);
    rollout(home.path(), PARENT, &format!("{inherited}{after}"));
    // Its ids are the parent's again, which are its own all the same.
    let own = meta(FORK, Some((PARENT, inherited.len()))) + &conversation(0, 60);
    let fork = rollout(home.path(), FORK, &own);
    let cut_short = r#"{"timestamp":"2026-12-10T00:00:00Z","type":"event_msg","payl"#;
    std::fs::write(&fork, format!("{own}{cut_short}")).unwrap();
    for tools in [true, false] {
        let whole = read_forward(&format!("{inherited}{own}"), tools);
        assert_eq!(names(&whole).len(), if tools { 2 * 76 } else { 2 * 34 });
        for (block, batch, lines) in [
            (1, 1, 1),
            (7, 1, 20),
            (64, 900, 1),
            (1000, 1, 1),
            (1 << 20, 1, 3),
            (1 << 20, 3000, 5),
            (1 << 20, 1 << 20, 1),
        ] {
            let sizes = Sizes {
                block,
                batch,
                newest: lines,
                part: lines,
                ..Sizes::VIEW
            };
            let parts = parts_of(&fork, sizes, tools, || ());
            assert!(parts.len() > 2 || batch > 1 << 19, "{} parts", parts.len());
            assert!(parts[0].doc.display_only.has_times());
            let joined = joined(parts);
            assert!(
                all_of(&joined) == all_of(&whole),
                "blocks of {block}, batches of {batch}, tools {tools}: {:#?}",
                joined.shown_with_times()
            );
        }
    }
}

/// Parts sent for how much was read can cut a call from its other copy or its
/// result. Each call, result and message still shows once, the messages in
/// order.
#[test]
fn parts_sent_for_what_was_read_show_each_record_once() {
    let home = tempfile::tempdir().unwrap();
    let jsonl = meta(PARENT, None) + &conversation(0, 60);
    let path = rollout(home.path(), PARENT, &jsonl);
    let messages = |names: &[String]| -> Vec<String> {
        names
            .iter()
            .filter(|n| n.starts_with('m'))
            .cloned()
            .collect()
    };
    let mut whole = names(&read_forward(&jsonl, true));
    let whole_messages = messages(&whole);
    whole.sort();
    for block in [1, 50, 333] {
        for read_most in [1, 150, 700, 3000] {
            for batch in [1, 1 << 20] {
                let sizes = Sizes {
                    block,
                    batch,
                    read_most,
                    ..Sizes::VIEW
                };
                let parts = parts_of(&path, sizes, true, || ());
                let case = format!("{read_most} bytes, batches of {batch}: {}", parts.len());
                assert!(parts.len() > 1, "{case}");
                let mut shown = names(&joined(parts));
                assert_eq!(messages(&shown), whole_messages, "{case}");
                shown.sort();
                assert_eq!(shown, whole, "{case}");
            }
        }
    }
}

/// A command that ends long after the reply it was started in is written again
/// then. It shows once.
#[test]
fn a_command_that_ends_much_later_shows_once() {
    let home = tempfile::tempdir().unwrap();
    let call = json!({"type": "function_call", "name": "exec_command", "arguments": "c1.",
                      "call_id": "call-1"});
    let ended = json!({"type": "item_completed", "item": {"type": "CommandExecution",
                       "id": "call-1", "command": "c1.", "aggregated_output": "o1."}});
    let jsonl = [
        prompt(0, "m0."),
        line(1, Some(1), "response_item", &call),
        prompts(9000),
        line(1, Some(4000), "event_msg", &ended),
        prompt(4001, "m2."),
    ];
    let path = rollout(home.path(), PARENT, &jsonl.concat());
    let doc = joined(parts_of(&path, Sizes::VIEW, true, || ()));
    let mut shown = names(&doc);
    shown.sort();
    assert_eq!(shown, ["c1", "m0", "m2", "o1"]);
}

/// A result too long to read leaves a line that says so while calls show, and
/// none while they are hidden.
#[test]
fn a_result_too_long_to_read_is_only_mentioned_while_calls_show() {
    let home = tempfile::tempdir().unwrap();
    let result = json!({"type": "function_call_output", "call_id": "call-1",
                        "output": "x".repeat(17 << 20)});
    let jsonl = [
        prompt(0, "before"),
        line(2, Some(1), "response_item", &result),
        prompt(2, "after"),
    ];
    let path = rollout(home.path(), PARENT, &jsonl.concat());
    for tools in [true, false] {
        let doc = joined(parts_of(&path, Sizes::VIEW, tools, || ()));
        let said = text_of(&doc).iter().any(|l| l.contains("too long to show"));
        assert_eq!(said, tools);
    }
}

/// A rollout cut short or written over while it is read leaves what came, and
/// the view says so; the parent of a fork, the same.
#[test]
fn a_rollout_that_changes_while_it_is_read_says_so() {
    let inherited = meta(PARENT, None) + &prompts(20_000);
    let own = meta(FORK, Some((PARENT, inherited.len()))) + &prompt(9000, "the fork's own");
    for forked in [false, true] {
        for (written_over, says) in [(false, "cut short"), (true, "written over")] {
            let home = tempfile::tempdir().unwrap();
            let parent = rollout(home.path(), PARENT, &inherited);
            let fork = rollout(home.path(), FORK, &own);
            let first = Cell::new(true);
            let shown = if forked { &fork } else { &parent };
            let parts = parts_of(shown, Sizes::VIEW, true, || {
                if first.replace(false) {
                    if written_over {
                        std::fs::write(&parent, prompts(30_000)).unwrap();
                    } else {
                        std::fs::write(&parent, &inherited[..300_000]).unwrap();
                    }
                }
            });
            assert_eq!(parts.last().unwrap().above, Some(0));
            let text = text_of(&joined(parts));
            assert!(text[0].contains(says), "{forked}: {}", text[0]);
            assert!(text.iter().any(|l| l == "❯ prompt 019999"));
            assert_eq!(text.last().unwrap() == "❯ the fork's own", forked);
        }
    }
}

/// Once the view is gone nothing more is read for it, nor what the session
/// forked from.
#[test]
fn a_view_that_closes_ends_the_reading() {
    let home = tempfile::tempdir().unwrap();
    let path = rollout(home.path(), PARENT, &prompts(20_000));
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let (open, parts) = (Cell::new(true), Cell::new(0));
    render_parts(&path, &look(&theme, &tz, true), &|| open.get(), &mut |_| {
        open.set(false);
        parts.set(parts.get() + 1);
    });
    assert_eq!(parts.get(), 1, "parts came after the view closed");
}

/// What a line is can be told from its opening bytes, where codex writes it.
/// What the view might show is never passed over.
#[test]
fn only_records_that_never_show_are_passed_over() {
    for (kind, payload, always, without_tools) in [
        ("session_meta", json!({"id": "x"}), false, false),
        ("turn_context", json!({"cwd": "/"}), true, true),
        ("compacted", json!({"message": ""}), true, true),
        ("event_msg", json!({"type": "token_count"}), true, true),
        ("event_msg", json!({"type": "user_message"}), false, false),
        ("event_msg", json!({"type": "agent_message"}), false, false),
        ("event_msg", json!({"type": "item_completed"}), false, false),
        (
            "event_msg",
            json!({"message": "", "type": "user_message"}),
            false,
            false,
        ),
        ("response_item", json!({"type": "message"}), true, true),
        (
            "response_item",
            json!({"type": "function_call"}),
            false,
            true,
        ),
        (
            "response_item",
            json!({"type": "custom_tool_call_output"}),
            false,
            true,
        ),
    ] {
        for n in [1, 2] {
            let line = line(n, Some(1), kind, &payload);
            assert_eq!(unrendered_record(line.as_bytes()), always, "{line}");
            assert_eq!(
                unrendered_without_tools(line.as_bytes()),
                without_tools,
                "{line}"
            );
        }
    }
    for other in [
        r#"{"type":"turn_context","payload":{}}"#,
        r#"{"timestamp":"2026-12-10T00:00:00Z","ty"#,
        r#"{"timestamp":"#,
        "",
    ] {
        assert!(!unrendered_record(other.as_bytes()), "{other}");
    }
}
