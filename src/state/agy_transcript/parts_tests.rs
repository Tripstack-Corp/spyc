//! An agy conversation read from its end: the newest messages reach the view
//! before the older ones are read, and what it holds in the end is what one
//! read from the start would show.

use std::path::Path;

use super::render_transcript_doc;
use crate::state::TranscriptDoc;
use crate::ui::theme::Theme;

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
