//! A Claude transcript read from its end: the newest messages reach the view
//! before the older ones are read, and what it holds in the end is what one
//! read from the start would show, whatever happens to the file meanwhile.

use std::cell::Cell;
use std::io::Write as _;
use std::os::unix::fs::FileExt as _;
use std::path::Path;

use serde_json::json;

use super::{Page, render_parts, send_parts};
use crate::state::TranscriptDoc;
use crate::state::transcript_parts::{
    MAX_LINES, Record, RecordsFromEnd, Sizes, TranscriptLook, TranscriptPart,
};
use crate::ui::theme::Theme;

/// A prompt written at minute `at` of a day.
fn prompt(at: usize, text: &str) -> String {
    let at = format!("2026-12-18T{:02}:{:02}:00Z", at / 60 % 24, at % 60);
    let message = json!({"role": "user", "content": text});
    format!(
        "{}\n",
        json!({"parentUuid": null, "type": "user", "timestamp": at, "message": message})
    )
}

/// `n` prompts, all of one length, so any can be written over in place.
fn prompts(n: usize) -> String {
    (0..n)
        .map(|i| prompt(i / 3, &format!("prompt {i:06}")))
        .collect()
}

fn file_of(jsonl: &str) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(jsonl.as_bytes()).unwrap();
    file
}

/// The parts the file at `path` comes in. `open` says whether the view is
/// still there, and `each` runs as each part comes.
fn parts_of(
    path: &Path,
    open: &dyn Fn() -> bool,
    mut each: impl FnMut(&TranscriptPart),
) -> Vec<TranscriptPart> {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let look = look(&theme, &tz, true);
    let mut parts = Vec::new();
    render_parts(path, &look, open, &mut |part| {
        each(&part);
        parts.push(part);
    });
    parts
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

/// Every line of `parts`, the oldest first.
fn text_of(parts: &[TranscriptPart]) -> Vec<String> {
    let docs = parts.iter().rev().map(|part| &part.doc);
    docs.flat_map(|doc: &TranscriptDoc| doc.lines.iter().map(ToString::to_string))
        .collect()
}

/// The newest part comes before the start of the file has been read: a prompt
/// written over near it as that part comes shows its new text.
#[test]
fn the_newest_part_comes_before_the_oldest_records_are_read() {
    let jsonl = prompts(20_000);
    let file = file_of(&jsonl);
    // Past the file's opening bytes, which tell whether it is still the same.
    let over = prompt(20, "PROMPT 000060");
    let at = 60 * over.len() as u64;
    assert_eq!(at, 60 * (jsonl.len() / 20_000) as u64);
    let first = Cell::new(true);
    let parts = parts_of(file.path(), &|| true, |part| {
        if first.replace(false) {
            assert!(part.doc.lines.len() >= 500 && part.above != Some(0));
            file.as_file().write_all_at(over.as_bytes(), at).unwrap();
        }
    });
    let text = text_of(&parts);
    assert!(text.iter().any(|l| l == "❯ prompt 019999"));
    assert!(
        text.iter().any(|l| l == "❯ PROMPT 000060"),
        "the start was read before the newest part came: {:?}",
        &text[..5.min(text.len())]
    );
}

/// The first part has a time to show, and so the view its time gutter from the
/// start, though its newest messages were all written in the minute of the
/// ones before them.
#[test]
fn the_first_part_has_the_time_gutter() {
    let mut jsonl = prompt(5, "first of its minute");
    (0..5_000).for_each(|i| jsonl.push_str(&prompt(5, &format!("prompt {i}"))));
    let file = file_of(&jsonl);
    let parts = parts_of(file.path(), &|| true, |_| ());
    assert!(parts[0].doc.display_only.has_times());
}

/// A long conversation is there to its first message.
#[test]
fn a_long_conversation_reaches_its_first_prompt() {
    let file = file_of(&prompts(15_000));
    let parts = parts_of(file.path(), &|| true, |_| ());
    let text = text_of(&parts);
    let shown = text.iter().filter(|l| l.starts_with("❯ prompt ")).count();
    assert_eq!(shown, 15_000);
    assert_eq!(text[0], "── Fri 2026-12-18 ──");
}

/// One with more lines than a view holds keeps the newest, and says at the
/// top, in a line that no copy takes, that older ones are left out.
#[test]
fn a_view_with_all_the_lines_it_holds_says_older_ones_are_left_out() {
    let long = vec!["line"; MAX_LINES].join("\n");
    let file = file_of(&[prompt(0, "the first"), prompt(1, &long), prompt(2, "last")].concat());
    let parts = parts_of(file.path(), &|| true, |_| ());
    let text = text_of(&parts);
    assert_eq!(text.last().unwrap(), "❯ last");
    assert!(!text.iter().any(|l| l == "❯ the first"));
    assert!(text[0].contains("older messages left out"), "{}", text[0]);
    let oldest = &parts.last().unwrap().doc;
    for i in 0..2 {
        assert_eq!(oldest.display_only.text(i, &oldest.lines[i]), None);
    }
    assert_eq!(text.len(), MAX_LINES + 2);
}

/// A record too long to read leaves a line in its place that says so and that no
/// copy takes, unless it is one that the view wouldn't render.
#[test]
fn a_record_too_long_to_read_says_so_in_its_place() {
    let long = "x".repeat(17 << 20);
    let log = json!({"type": "api-request", "body": long});
    let jsonl = [
        prompt(0, "before"),
        prompt(1, &long),
        prompt(2, "between"),
        format!("{log}\n"),
        prompt(3, "after"),
    ];
    let file = file_of(&jsonl.concat());
    let parts = parts_of(file.path(), &|| true, |_| ());
    let mut whole = TranscriptDoc::default();
    for part in parts {
        let newer = std::mem::replace(&mut whole, part.doc);
        whole.append_doc(newer);
    }
    let text: Vec<String> = whole.lines.iter().map(ToString::to_string).collect();
    let shown: Vec<&str> = text
        .iter()
        .map(String::as_str)
        .filter(|l| l.starts_with(['❯', '[']))
        .collect();
    let said = "[… a message of 17M left out: it is too long to show …]";
    assert_eq!(shown, ["❯ before", said, "❯ between", "❯ after"]);
    let at = text.iter().position(|l| l == said).unwrap();
    assert_eq!(whole.display_only.text(at, &whole.lines[at]), None);
}

/// Once the view is gone nothing more is read for it.
#[test]
fn a_view_that_closes_ends_the_reading() {
    let file = file_of(&prompts(20_000));
    let open = Cell::new(true);
    let parts = parts_of(file.path(), &|| open.get(), |_| open.set(false));
    assert_eq!(parts.len(), 1, "parts came after the view closed");
}

/// A file cut short while it is read leaves what came, and the view says so,
/// though what is above could still be read: it may be anything now.
#[test]
fn a_file_cut_short_while_it_is_read_says_so() {
    let jsonl = prompts(20_000);
    for left in [100, jsonl.len() as u64 - 10] {
        let file = file_of(&jsonl);
        let first = Cell::new(true);
        let parts = parts_of(file.path(), &|| true, |_| {
            if first.replace(false) {
                file.as_file().set_len(left).unwrap();
            }
        });
        let text = text_of(&parts);
        assert!(text.iter().any(|l| l == "❯ prompt 019999"));
        assert!(text[0].contains("older messages not read"), "{}", text[0]);
        assert_eq!(parts.last().unwrap().above, Some(0));
    }
}

/// What is written after the view opens waits for a reload, a record cut
/// short as it was being written is passed over, and a file replaced by a
/// shorter one, as a rewrite would, is read on as it was.
#[test]
fn a_file_that_grows_or_is_replaced_is_read_as_it_was() {
    let whole = prompts(20_000);
    let cut = &prompt(0, "half written")[..60];
    let mut file = file_of(&format!("{whole}{cut}"));
    let path = file.path().to_owned();
    let first = Cell::new(true);
    let parts = parts_of(&path, &|| true, |_| {
        if first.replace(false) {
            file.write_all(prompt(0, "too late").as_bytes()).unwrap();
            let new = path.with_extension("new");
            std::fs::write(&new, prompt(0, "another")).unwrap();
            std::fs::rename(&new, &path).unwrap();
        }
    });
    let text = text_of(&parts);
    let shown = text.iter().filter(|l| l.starts_with("❯ prompt ")).count();
    assert_eq!(shown, 20_000);
    assert!(
        !text
            .iter()
            .any(|l| l.contains("late") || l.contains("half") || l.contains("another"))
    );
}

/// `blocks` as an assistant's record, or a user's, written at `at`.
fn blocks(role: &str, at: Option<&str>, blocks: serde_json::Value) -> String {
    let mut record =
        json!({"parentUuid": "x", "type": role, "message": {"role": role, "content": blocks}});
    if let Some(at) = at {
        record["timestamp"] = at.into();
    }
    format!("{record}\n")
}

/// Conversations with all that a cut could fall in: calls whose results come
/// records later, prose in several scripts, diagrams, tables and code, blank
/// text, messages with no time, several in a minute, days that change, and
/// records the view doesn't render.
fn conversation() -> String {
    let mut jsonl = String::new();
    for i in 0..40 {
        let at = format!(
            "2026-12-{:02}T{:02}:{:02}:00Z",
            10 + i / 7,
            20 + i % 4,
            i / 3
        );
        let at = (i % 7 != 6).then_some(at.as_str());
        let text = |text: &str| json!([{"type": "text", "text": text}]);
        let records = match i % 10 {
            0 => blocks(
                "user",
                at,
                json!(format!("prompt {i}: où est 漢字 🌶️?\nsecond line")),
            ),
            1 => blocks(
                "assistant",
                at,
                json!([
                    {"type": "text", "text": format!("Reply {i} — *élan* 漢")},
                    {"type": "tool_use", "name": "Bash", "input": {"description": format!("call {i}")}},
                    {"type": "tool_use", "name": "Read", "input": {"file_path": "src/lib.rs"}},
                ]),
            ),
            2 => format!(
                "{}\n",
                json!({"type": "api-request", "body": "é".repeat(300)})
            ),
            3 => blocks(
                "user",
                at,
                json!([{"type": "tool_result", "content": format!("result {i}\nmore")}]),
            ),
            4 => blocks(
                "assistant",
                at,
                text("```mermaid\ngraph TD\n  A --> B\n```"),
            ),
            5 => blocks("assistant", at, text("  \n\n")),
            6 => blocks(
                "assistant",
                at,
                text("| Name | Âge |\n|---|---|\n| Ann | 3 |\n\n```\nlet x = 1;\n```"),
            ),
            7 => blocks("user", at, json!([{"type": "tool_result", "content": ""}])),
            8 => "not a record\n\n".to_owned(),
            _ => blocks(
                "assistant",
                at,
                json!([{"type": "thinking", "thinking": ""}]),
            ),
        };
        jsonl.push_str(&records);
    }
    jsonl + r#"{"type":"user","message":{"content":"cut sho"#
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

/// Wherever the blocks and the parts are cut, the parts one above the other
/// are what one read from the start shows, and the first has the time gutter.
#[test]
fn the_parts_add_up_to_one_read_from_the_start() {
    let jsonl = conversation();
    let file = file_of(&jsonl);
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    for show_tool_calls in [true, false] {
        let look = look(&theme, &tz, show_tool_calls);
        let mut whole = Page::new(&look);
        jsonl.lines().for_each(|line| whole.push_record(line));
        let whole = all_of(&whole.out);
        for (block, batch, lines) in [
            (1, 1, 1),
            (3, 400, 5),
            (7, 1, 20),
            (64, 900, 1),
            (1000, 1, 1),
            (1 << 20, 1, 3),
            (1 << 20, 1 << 20, 1),
        ] {
            let sizes = Sizes {
                block,
                batch,
                newest: lines,
                part: lines,
                ..Sizes::VIEW
            };
            let (mut joined, mut parts) = (TranscriptDoc::default(), 0);
            send_parts(file.path(), &look, sizes, &|| true, &mut |part| {
                assert!(parts > 0 || part.doc.display_only.has_times());
                parts += 1;
                let newer = std::mem::replace(&mut joined, part.doc);
                joined.append_doc(newer);
            });
            assert!(
                parts > 2 || batch > 1000,
                "only {parts} parts: nothing was cut"
            );
            assert!(
                all_of(&joined) == whole,
                "blocks of {block}, batches of {batch}: {:#?}",
                joined.shown_with_times()
            );
        }
    }
}

/// Parts sent for how much was read, each in the middle of anything, still add
/// up to the text of one read from the start, and have all of its times.
#[test]
fn parts_sent_for_what_was_read_add_up_to_the_same_text() {
    let jsonl = conversation();
    let file = file_of(&jsonl);
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let copied = |doc: &TranscriptDoc| -> Vec<(String, Option<String>)> {
        let line = |i: usize| {
            let text = doc.display_only.text(i, &doc.lines[i])?;
            Some((text, doc.display_only.time(i).map(str::to_owned)))
        };
        (0..doc.lines.len()).filter_map(line).collect()
    };
    for show_tool_calls in [true, false] {
        let look = look(&theme, &tz, show_tool_calls);
        let mut whole = Page::new(&look);
        jsonl.lines().for_each(|line| whole.push_record(line));
        let whole = copied(&whole.out);
        for read_most in [1, 150, 700, 3000] {
            for batch in [1, 1 << 20] {
                let sizes = Sizes {
                    block: 50,
                    batch,
                    read_most,
                    ..Sizes::VIEW
                };
                let (mut joined, mut parts) = (TranscriptDoc::default(), 0);
                send_parts(file.path(), &look, sizes, &|| true, &mut |part| {
                    parts += 1;
                    let newer = std::mem::replace(&mut joined, part.doc);
                    joined.append_doc(newer);
                });
                let case = format!("{read_most} bytes, batches of {batch}: {parts} parts");
                assert!(parts > 1, "{case}");
                let joined = copied(&joined);
                let text = |lines: &[(String, _)]| -> Vec<String> {
                    lines.iter().map(|(text, _)| text.clone()).collect()
                };
                assert_eq!(text(&joined), text(&whole), "{case}");
                for ((line, time), (_, shown)) in whole.iter().zip(&joined) {
                    assert!(time.is_none() || time == shown, "{case}: {line}");
                }
            }
        }
    }
}

/// However many lines a view holds, they are the newest of the whole, and it
/// says that older ones are left out just when some are.
#[test]
fn a_full_view_holds_the_newest_lines() {
    let jsonl = conversation();
    let file = file_of(&jsonl);
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let look = look(&theme, &tz, true);
    let mut whole = Page::new(&look);
    jsonl.lines().for_each(|line| whole.push_record(line));
    let whole: Vec<String> = whole.out.lines.iter().map(ToString::to_string).collect();
    for most in 1..=whole.len() + 1 {
        let sizes = Sizes {
            batch: 1,
            newest: 7,
            part: 3,
            most,
            ..Sizes::VIEW
        };
        let mut parts = Vec::new();
        send_parts(file.path(), &look, sizes, &|| true, &mut |part| {
            parts.push(part);
        });
        let text = text_of(&parts);
        let left_out = whole.len().saturating_sub(most);
        let said = if left_out > 0 { 2 } else { 0 };
        assert_eq!(text[0].contains("left out"), left_out > 0, "{most}");
        assert_eq!(text[said..], whole[left_out..], "{most}");
        assert_eq!(parts.last().unwrap().above, Some(0));
    }
}

/// Every line comes whole, the last first, however the blocks cut it and the
/// characters in it; a blank one and one to skip are passed over, and of one too
/// long there is the length.
#[test]
fn records_come_whole_from_the_end() {
    let long = "x".repeat(65);
    let text = format!(
        "un é\n\nskip this\nskip {long}\n漢字 🌶️ deux\n{long}\r\n\n{}\ntrois",
        &long[..64]
    );
    let text_of = |text: &str| Record::Text(text.to_owned());
    let want = [
        text_of("trois"),
        text_of(&long[..64]),
        Record::TooLong(66),
        text_of("漢字 🌶️ deux"),
        text_of("un é"),
    ];
    let file = file_of(&text);
    for block in 1..=text.len() + 1 {
        let skip: fn(&[u8]) -> bool = |line| line.starts_with(b"skip");
        let mut records = RecordsFromEnd::open(file.path(), block, 64, skip).unwrap();
        let mut got = Vec::new();
        while let Some(record) = records.next(&|| true) {
            got.push(record);
        }
        assert_eq!(got, want, "blocks of {block}");
        assert_eq!(records.stopped(), None);
    }
    assert!(RecordsFromEnd::open(Path::new("/nonexistent/x.jsonl"), 1, 1, |_| false).is_none());
}

/// What an agent does for a long time without a word, `mb` of it: results
/// written in minute 5 of the day, which a view with tool calls off (`t`)
/// doesn't show.
fn wordless(mb: usize) -> String {
    let result = json!([{"type": "tool_result", "content": "x".repeat(4000)}]);
    blocks("user", Some("2026-12-18T00:05:00Z"), result).repeat(mb * 256)
}

/// However much there is that the view doesn't show, the first part comes
/// before the start of the file has been read: with the newest messages, or
/// empty when none was among what has been read.
#[test]
fn a_part_comes_after_so_much_is_read_though_it_shows_little() {
    let log = format!(
        "{}\n",
        json!({"type": "api-request", "body": "x".repeat(4000)})
    );
    let one_line = format!("{}\n", "x".repeat(24 << 20));
    let fillers = [
        ("results", wordless(24)),
        ("records of no message", log.repeat(24 * 256)),
        ("one long line", one_line),
    ];
    for (name, filler) in &fillers {
        for last in ["", "last words"] {
            let end = if last.is_empty() {
                String::new()
            } else {
                prompt(9, last) + &wordless(1)
            };
            let start = [&log, &*prompt(0, "at the start")].concat();
            let file = file_of(&[start, filler.clone(), end].concat());
            let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
            let mut parts = Vec::new();
            render_parts(
                file.path(),
                &look(&theme, &tz, false),
                &|| true,
                &mut |part| {
                    if parts.is_empty() {
                        assert_eq!(part.above, None, "{name}, {last:?}");
                        assert_eq!(part.doc.is_empty(), last.is_empty(), "{name}");
                        assert_eq!(part.doc.display_only.has_times(), !last.is_empty());
                        let over = prompt(0, "AT THE START");
                        let at = log.len() as u64;
                        file.as_file().write_all_at(over.as_bytes(), at).unwrap();
                    }
                    parts.push(part);
                },
            );
            assert!(parts.len() < 10, "{name}: {} parts", parts.len());
            let mut text = text_of(&parts);
            text.retain(|line| line.starts_with('❯'));
            let mut want = vec!["❯ AT THE START".to_owned()];
            if !last.is_empty() {
                want.push(format!("❯ {last}"));
            }
            assert_eq!(text, want, "{name}");
        }
    }
}
