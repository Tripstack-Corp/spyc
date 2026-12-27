//! An agy conversation read from its end: the newest messages reach the view
//! before the older ones are read, and what it holds in the end is what one
//! read from the start would show.

use std::cell::Cell;
use std::os::unix::fs::FileExt as _;

use super::*;
use crate::state::TranscriptDoc;

/// A record of step `step`, written at that second of a day, with `rest` after
/// what each one starts with.
fn step(step: usize, source: &str, kind: &str, rest: &str) -> String {
    let at = format!(
        "2026-12-18T{:02}:{:02}:{:02}Z",
        step / 3600,
        step / 60 % 60,
        step % 60
    );
    format!(
        r#"{{"step_index":{step},"source":"{source}","type":"{kind}","status":"DONE","created_at":"{at}",{rest}}}{}"#,
        "\n"
    )
}

fn prompt(n: usize, text: &str) -> String {
    let content = format!(r#""content":"<USER_REQUEST>{text}</USER_REQUEST>""#);
    step(n, "USER_EXPLICIT", "USER_INPUT", &content)
}

/// A reply, which `transcript.jsonl` has cut short if `cut`.
fn reply(n: usize, text: &str, cut: bool) -> String {
    let cut = if cut {
        r#","truncated_fields":["content"]"#
    } else {
        ""
    };
    let rest = format!(r#""content":"{text}"{cut}"#);
    step(n, "MODEL", "PLANNER_RESPONSE", &rest)
}

/// What a tool gave back, which the view doesn't show.
fn result(n: usize, bytes: usize) -> String {
    let rest = format!(r#""content":"{}""#, "x".repeat(bytes));
    step(n, "MODEL", "RUN_COMMAND", &rest)
}

/// The view of a conversation whose two files hold `compact` and `full`.
fn view_of(compact: &str, full: &str) -> TranscriptDoc {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    std::fs::write(&path, compact).unwrap();
    std::fs::write(dir.path().join("transcript_full.jsonl"), full).unwrap();
    whole(&path)
}

fn whole(path: &Path) -> TranscriptDoc {
    let utc = jiff::tz::TimeZone::UTC;
    render_transcript_doc(path, &Theme::default(), Some(80), true, &utc)
}

/// The view's prompts and what it says of messages it leaves out.
fn prompts_shown(doc: &TranscriptDoc) -> Vec<String> {
    let lines = doc.lines.iter().map(ToString::to_string);
    lines.filter(|l| l.starts_with(['❯', '['])).collect()
}

/// Output of many megabytes doesn't keep what came before it out of the view.
#[test]
fn a_long_conversation_is_there_to_its_first_prompt() {
    let jsonl = [
        prompt(1, "the first"),
        result(2, 5 << 20),
        prompt(3, "the last"),
    ];
    let doc = view_of(&jsonl.concat(), "");
    assert_eq!(prompts_shown(&doc), ["❯ the first", "❯ the last"]);
}

/// A record too long to read leaves a line in its place that says so, unless it
/// is one that the view wouldn't render.
#[test]
fn a_record_too_long_to_read_says_so_in_its_place() {
    let jsonl = [
        prompt(1, "before"),
        prompt(2, &"x".repeat(17 << 20)),
        prompt(3, "between"),
        result(4, 17 << 20),
        prompt(5, "after"),
    ];
    let said = "[… a message of 17M left out: it is too long to show …]";
    let doc = view_of(&jsonl.concat(), "");
    assert_eq!(
        prompts_shown(&doc),
        ["❯ before", said, "❯ between", "❯ after"]
    );
}

/// A message that `transcript.jsonl` cuts short comes whole from the full
/// file, however many megabytes of others came whole after it.
#[test]
fn a_cut_message_comes_whole_however_far_back_it_is() {
    let (mut compact, mut full) = (String::new(), String::new());
    for n in 1..=600 {
        compact.push_str(&reply(n, &format!("cut {n} {}", "y".repeat(1000)), true));
        full.push_str(&reply(
            n,
            &format!("whole {n}. {}", "z".repeat(12_000)),
            false,
        ));
    }
    let doc = view_of(&compact, &full);
    let lines: Vec<String> = doc.lines.iter().map(ToString::to_string).collect();
    let first_of = |n: usize| lines.iter().any(|l| l.contains(&format!("whole {n}.")));
    let missing: Vec<usize> = (1..=600).filter(|&n| !first_of(n)).collect();
    assert_eq!(missing, [0; 0]);
    assert!(!lines.iter().any(|l| l == "[truncated]"));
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

/// The parts the conversation at `path` comes in, `each` run as each one comes.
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

/// What one read of the file at `path` from the start shows.
fn read_forward(path: &Path, tools: bool) -> TranscriptDoc {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let jsonl = std::fs::read_to_string(path).unwrap();
    let records = jsonl
        .lines()
        .rev()
        .map(|line| Record::Text(line.to_owned()));
    let records: Vec<Record> = records.collect();
    let mut pages = Pages {
        look: &look(&theme, &tz, tools),
        open: &|| true,
        path,
        full: std::cell::OnceCell::new(),
        newest: 0,
        above: None,
    };
    pages.render(Above::Nothing, &records).doc
}

/// Write a conversation with all that a cut could fall in, and its full file:
/// calls after replies and after calls, text and calls cut short, steps written
/// after a higher one, messages with no time, days that change, and records
/// that don't show.
fn conversation(dir: &Path) -> PathBuf {
    let (mut compact, mut full) = (Vec::new(), Vec::new());
    for n in 0..90 {
        let at = if n % 7 == 6 {
            String::new()
        } else {
            let (day, hour) = (10 + n / 40, 20 + n / 20 % 4);
            format!(
                r#""created_at":"2026-12-{day}T{hour}:{:02}:00Z","#,
                n / 3 % 60
            )
        };
        let row = |source: &str, kind: &str, rest: &str| {
            format!(r#"{{"step_index":{n},"source":"{source}","type":"{kind}",{at}{rest}}}"#)
        };
        let model = |rest: &str| row("MODEL", "PLANNER_RESPONSE", rest);
        let call = |name: &str| format!(r#""tool_calls":[{{"name":"{name}_{n}"}}]"#);
        let (short, whole) = match n % 9 {
            0 => {
                let ask = r#""content":"<USER_REQUEST>où est 漢字 🌶️?\nsecond</USER_REQUEST>""#;
                (row("USER_EXPLICIT", "USER_INPUT", ask), None)
            }
            1 => (
                model(&format!(
                    r#""content":"Cut {n}","truncated_fields":["content"]"#
                )),
                Some(model(&format!(r#""content":"Whole {n}\n\n- one\n- two""#))),
            ),
            2 => (model(&call("list")), None),
            3 => (row("MODEL", "RUN_COMMAND", r#""content":"output""#), None),
            4 => (
                model(&format!(
                    r#"{},"truncated_fields":["tool_calls"]"#,
                    call("cut")
                )),
                Some(model(&call("whole"))),
            ),
            5 => (
                model(r#""content":"flow\n\n```mermaid\ngraph TD\n  A --> B\n```""#),
                None,
            ),
            6 => (
                model(&format!(r#""content":"*élan* {n}",{}"#, call("both"))),
                None,
            ),
            7 => (model(r#""content":"  \n""#), None),
            _ => (
                model(r#""content":"nowhere whole","truncated_fields":["content"]"#),
                None,
            ),
        };
        full.push(whole.unwrap_or_else(|| short.clone()));
        compact.push(short);
        if n % 9 == 8 {
            // It isn't in the full file, and two steps are out of order in both.
            full.pop();
            full.swap(n - n / 9 - 7, n - n / 9 - 5);
            compact.swap(n - 7, n - 5);
        }
    }
    let path = dir.join("transcript.jsonl");
    std::fs::write(&path, compact.join("\n") + "\n{\"step_index\":90,\"sou").unwrap();
    std::fs::write(dir.join("transcript_full.jsonl"), full.join("\n") + "\n").unwrap();
    path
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

/// The newest part comes before the start of the file has been read: a prompt
/// written over near it as that part comes shows its new text.
#[test]
fn the_newest_part_comes_before_the_oldest_records_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let ask = |n: usize, word: &str| prompt(10_000 + n, &format!("{word} {n:06}"));
    let jsonl: String = (0..20_000).map(|n| ask(n, "prompt")).collect();
    std::fs::write(&path, &jsonl).unwrap();
    // Past the file's opening bytes, which tell whether it is still the same.
    let over = ask(60, "PROMPT");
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
/// what one read from the start shows, with what is cut short made whole.
#[test]
fn the_parts_add_up_to_one_read_from_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = conversation(dir.path());
    for tools in [true, false] {
        let whole = read_forward(&path, tools);
        let text = text_of(&whole);
        let count = |word: &str| text.iter().filter(|l| l.contains(word)).count();
        assert_eq!(count("Whole "), 10);
        assert_eq!(count("whole_"), if tools { 10 } else { 0 });
        assert_eq!((count("Cut "), count("cut_")), (0, 0));
        assert_eq!(count("[truncated]"), 10);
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
            let parts = parts_of(&path, sizes, tools, || ());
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

/// Parts sent for how much was read, each in the middle of anything, still add
/// up to the text of one read from the start, the blank line between a reply and
/// the call below it included.
#[test]
fn parts_sent_for_what_was_read_add_up_to_the_same_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = conversation(dir.path());
    let copied = |doc: &TranscriptDoc| -> Vec<String> {
        let line = |i: usize| doc.display_only.text(i, &doc.lines[i]);
        (0..doc.lines.len()).filter_map(line).collect()
    };
    for tools in [true, false] {
        let whole = copied(&read_forward(&path, tools));
        for block in [1, 50, 333] {
            for read_most in [1, 150, 700, 3000] {
                let sizes = Sizes {
                    block,
                    batch: 1,
                    read_most,
                    ..Sizes::VIEW
                };
                let parts = parts_of(&path, sizes, tools, || ());
                assert!(parts.len() > 1);
                assert_eq!(
                    copied(&joined(parts)),
                    whole,
                    "{read_most} bytes, blocks of {block}, tools {tools}"
                );
            }
        }
    }
}

/// A newest call that comes before what is above it was read has a blank line
/// over it if that is a reply and none if it is a prompt.
#[test]
fn a_call_sent_on_its_own_is_set_apart_from_a_reply_only() {
    let reply = r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-10T20:00:00Z","content":"a reply"}"#;
    let call = r#"{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-10T20:00:00Z","tool_calls":[{"name":"list"}]}"#;
    let sizes = Sizes {
        block: 1,
        batch: 1,
        read_most: 1,
        ..Sizes::VIEW
    };
    for above in [format!("{reply}\n"), prompt(2, "a prompt")] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        std::fs::write(&path, prompt(1, "first") + &above + call + "\n").unwrap();
        // A date line and its blank line are no text of the conversation.
        let copied = |doc: &TranscriptDoc| -> Vec<String> {
            let line = |i: usize| doc.display_only.text(i, &doc.lines[i]);
            (0..doc.lines.len()).filter_map(line).collect()
        };
        let whole = copied(&read_forward(&path, true));
        let parts = parts_of(&path, sizes, true, || ());
        // An empty part comes first: a byte read had nothing to show.
        let mut texts = parts.iter().map(|part| copied(&part.doc));
        let newest = texts.find(|text| !text.is_empty());
        assert_eq!(newest.map(|text| text.len()), Some(1), "{above}");
        assert_eq!(copied(&joined(parts)), whole, "{above}");
        let apart = whole[whole.len() - 2].is_empty();
        assert_eq!(apart, above.contains("MODEL"), "{whole:?}");
    }
}

/// A file cut short or written over while it is read leaves what came, and the
/// view says so.
#[test]
fn a_conversation_that_changes_while_it_is_read_says_so() {
    let jsonl: String = (0..20_000).map(|n| prompt(n, "a prompt")).collect();
    for (new, says) in [
        (&jsonl[..300_000], "cut short"),
        (&*(prompt(1, "another") + &jsonl), "written over"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        std::fs::write(&path, &jsonl).unwrap();
        let first = Cell::new(true);
        let parts = parts_of(&path, Sizes::VIEW, true, || {
            if first.replace(false) {
                std::fs::write(&path, new).unwrap();
            }
        });
        assert_eq!(parts.last().unwrap().above, Some(0));
        let text = text_of(&joined(parts));
        assert!(text[0].contains(says), "{}", text[0]);
        assert_eq!(text.last().unwrap(), "❯ a prompt");
    }
}

/// A full file that goes on for a terabyte with no record in it doesn't keep
/// the newest messages back, and the looking ends with the view.
#[test]
fn an_endless_full_file_holds_nothing_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let jsonl: String = (0..5_000).map(|n| reply(n, "cut", true)).collect();
    std::fs::write(&path, jsonl).unwrap();
    let full = std::fs::File::create(dir.path().join("transcript_full.jsonl")).unwrap();
    full.set_len(1 << 40).unwrap();
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let (open, parts) = (Cell::new(true), Cell::new(0));
    render_parts(
        &path,
        &look(&theme, &tz, true),
        &|| open.get(),
        &mut |part| {
            assert!(
                part.doc
                    .lines
                    .iter()
                    .any(|l| l.to_string() == "[truncated]")
            );
            open.set(false);
            parts.set(parts.get() + 1);
        },
    );
    assert_eq!(parts.get(), 1, "parts came after the view closed");
}

/// Going back through a conversation, the full file is read on from where the
/// messages below left it, not from its end again.
#[test]
fn each_look_in_the_full_file_goes_on_from_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let full: String = (0..1000)
        .map(|n| reply(n, &format!("whole {n}. {}", "x".repeat(8000)), false))
        .collect();
    std::fs::write(dir.path().join("transcript_full.jsonl"), full).unwrap();
    let mut full = FullRecords::beside(&path).unwrap();
    for lowest in [900, 800, 700] {
        let needed = HashSet::from([lowest, lowest + 50]);
        let found = full.load(&needed, lowest, true, u64::MAX, &|| true);
        assert_eq!(found.len(), 2, "from {lowest}");
        let (lines, _, _) = FULL_LOAD_COUNTS.with(Cell::get);
        assert!(lines <= 120, "{lines} lines looked at from {lowest}");
    }
}

/// What a line is can be told from its opening bytes, where agy writes it. What
/// the view might show is never passed over.
#[test]
fn only_records_that_never_show_are_passed_over() {
    assert!(unrendered_record(result(12, 9).as_bytes()));
    let thought = step(3, "SYSTEM", "PLANNER_RESPONSE", r#""content":"x""#);
    assert!(unrendered_record(thought.as_bytes()));
    for shown in [
        prompt(1, "x").as_str(),
        reply(1234, "x", true).as_str(),
        r#"{"source":"MODEL","type":"RUN_COMMAND"}"#,
        r#"{"step_index":7,"type":"RUN_COMMAND","source":"MODEL"}"#,
        r#"{"step_index":7,"source":"MODEL","ty"#,
        r#"{"step_index":7"#,
        "",
    ] {
        assert!(!unrendered_record(shown.as_bytes()), "{shown}");
    }
}
