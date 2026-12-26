//! A checker's probes of a Claude transcript read from its end: random
//! conversations cut in random places, and the shapes a file can have. Each
//! message carries a number, and the numbers the view should show are listed as
//! the file is made, so the expectation owes nothing to the reader.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use serde_json::json;

use super::{Page, render_parts, send_parts};
use crate::state::TranscriptDoc;
use crate::state::transcript_parts::{Sizes, TranscriptLook};
use crate::ui::theme::Theme;

/// A small generator, the same on every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
}

const PROSE: [&str; 8] = [
    "plain words",
    "a list\n\n- one\n- two\n\n1. three",
    "```rust\nlet x = 1;\n\nlet y = 2;\n```",
    "| a | b |\n|---|---|\n| 1 | 2 |",
    "```mermaid\ngraph TD\n  A --> B\n```",
    "# Heading\n\n漢字 🌶️ é — wide and **bold**, which goes on and on past the end of any row of eighty",
    "\n\nblank lines first\n\n\n",
    "carriage\r\nreturn\ttab",
];

/// `n` records at random, and the numbers of the messages among them that
/// show, with tool calls on or off.
fn conversation(dice: &mut Dice, n: usize, tools: bool) -> (Vec<u8>, Vec<usize>) {
    let (mut file, mut shown) = (Vec::new(), Vec::new());
    let mut minute = 0;
    for id in 0..n {
        minute += [0, 0, 0, 1, 1, 7, 700][dice.roll(7)];
        let at = (dice.roll(6) > 0).then(|| {
            let (day, hour) = (1 + minute / 1440 % 28, minute / 60 % 24);
            format!(
                "2026-11-{day:02}T{hour:02}:{:02}:{:02}Z",
                minute % 60,
                dice.roll(60)
            )
        });
        let words = PROSE[dice.roll(PROSE.len())];
        let (role, content, shows) = match dice.roll(10) {
            0 | 1 => ("user", json!(format!("id{id}. {words}")), true),
            2 => (
                "user",
                json!([{"type": "image", "source": "x"}, {"type": "text", "text": format!("id{id}. {words}")}]),
                true,
            ),
            3 | 4 => (
                "assistant",
                json!([{"type": "text", "text": format!("id{id}. \n\n{words}")}]),
                true,
            ),
            5 => (
                "assistant",
                json!([{"type": "tool_use", "name": "Bash", "input": {"description": format!("id{id}.")}}]),
                tools,
            ),
            6 => (
                "user",
                json!([{"type": "tool_result", "content": format!("id{id}.\nmore")}]),
                tools,
            ),
            7 => {
                let kind = ["system", "api-request", "summary"][dice.roll(3)];
                let noise = json!({"type": kind, "body": "é".repeat(dice.roll(900))});
                writeln!(file, "{noise}").unwrap();
                continue;
            }
            8 => {
                let broken: [&[u8]; 5] = [
                    b"\n",
                    b"  \r\n",
                    b"{\"type\":\"user\",\"mess\n",
                    b"\xff\xfe\n",
                    b"[]\n",
                ];
                file.extend_from_slice(broken[dice.roll(5)]);
                continue;
            }
            _ => (
                "assistant",
                json!([{"type": "text", "text": "  \n"}]),
                false,
            ),
        };
        let mut record =
            json!({"parentUuid": "p", "type": role, "message": {"role": role, "content": content}});
        if let Some(at) = at {
            record["timestamp"] = at.into();
        }
        write!(
            file,
            "{record}{}",
            ["\n", "\r\n"][usize::from(dice.roll(9) == 0)]
        )
        .unwrap();
        if shows {
            shown.push(id);
        }
    }
    (file, shown)
}

/// The numbers of the messages in `doc`, as its lines have them.
fn ids(doc: &TranscriptDoc) -> Vec<usize> {
    let mut found = Vec::new();
    for line in &doc.lines {
        let line = line.to_string();
        for at in line.match_indices("id").map(|(at, _)| at + 2) {
            let digits: String = line[at..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            if !digits.is_empty() && line[at + digits.len()..].starts_with('.') {
                found.push(digits.parse().unwrap());
            }
        }
    }
    found
}

fn look<'a>(theme: &'a Theme, tz: &'a jiff::tz::TimeZone, tools: bool) -> TranscriptLook<'a> {
    TranscriptLook {
        theme,
        width: Some(80),
        show_tool_calls: tools,
        tz,
    }
}

fn joined(path: &Path, look: &TranscriptLook<'_>, sizes: Sizes) -> (TranscriptDoc, usize) {
    let (mut whole, mut parts) = (TranscriptDoc::default(), 0);
    send_parts(path, look, sizes, &|| true, &mut |part| {
        parts += 1;
        let newer = std::mem::replace(&mut whole, part.doc);
        whole.append_doc(newer);
    });
    (whole, parts)
}

/// Lines with their times and what a copy takes of each.
fn seen(
    doc: &TranscriptDoc,
) -> Vec<(ratatui::text::Line<'static>, Option<String>, Option<String>)> {
    let line = |i: usize| {
        let time = doc.display_only.time(i).map(str::to_owned);
        (
            doc.lines[i].clone(),
            time,
            doc.display_only.text(i, &doc.lines[i]),
        )
    };
    (0..doc.lines.len()).map(line).collect()
}

fn diagrams(doc: &TranscriptDoc) -> Vec<std::ops::Range<usize>> {
    doc.mermaid_blocks
        .iter()
        .map(|b| b.line_range.clone())
        .collect()
}

/// Random conversations, cut at random: no message is missing, twice or out of
/// order, and without a bound on what is read all is as one read forward has it.
#[test]
fn random_conversations_come_whole_and_in_order() {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let mut dice = Dice(0x5bd1_e995_31c4);
    let (mut cut, mut messages, mut no_blank) = (0, 0, 0);
    for round in 0..600 {
        let tools = dice.roll(2) == 0;
        let n = dice.roll(120);
        let (mut file, want) = conversation(&mut dice, n, tools);
        if dice.roll(3) == 0 {
            // The last line half written.
            file.extend_from_slice(br#"{"type":"user","message":{"content":"id99999. ha"#);
        }
        let disk = tempfile::NamedTempFile::new().unwrap();
        disk.as_file().write_all(&file).unwrap();
        let look = look(&theme, &tz, tools);
        let bounded = round % 2 == 1;
        let sizes = Sizes {
            block: 1 + dice.roll([2, 40, 5000][round % 3]),
            batch: 1 + dice.roll(3000),
            read_most: if bounded {
                1 + dice.roll(4000) as u64
            } else {
                u64::MAX
            },
            newest: 1 + dice.roll(60),
            part: 1 + dice.roll(60),
            ..Sizes::VIEW
        };
        let (got, parts) = joined(disk.path(), &look, sizes);
        let case = format!("round {round}: {n} records, bounded {bounded}");
        assert_eq!(ids(&got), want, "{case}");
        cut += usize::from(parts > 2);
        messages += want.len();
        let mut whole = Page::new(&look);
        for line in file.split(|&b| b == b'\n') {
            whole.push_record(&String::from_utf8_lossy(line));
        }
        let whole = whole.out;
        if bounded {
            let copied = |doc: &TranscriptDoc| -> Vec<String> {
                seen(doc)
                    .into_iter()
                    .filter_map(|(_, _, copy)| copy)
                    .collect()
            };
            // A first message of blanks alone leaves a blank line at the top of
            // the whole, which the parts don't have.
            let (got, mut whole) = (copied(&got), copied(&whole));
            if got.first() != whole.first() && whole.first().is_some_and(String::is_empty) {
                whole.remove(0);
                no_blank += 1;
            }
            assert_eq!(got, whole, "{case}");
        } else {
            assert!(
                seen(&got) == seen(&whole),
                "{case}: {:#?}\n{:#?}",
                got.shown_with_times(),
                whole.shown_with_times()
            );
            assert_eq!(diagrams(&got), diagrams(&whole), "{case}");
        }
    }
    println!(
        "PROBE random: {messages} messages, {cut} of 600 files in 3 parts or more, {no_blank} without the first blank line"
    );
    assert!(cut > 200 && messages > 5000);
}

/// By the sizes `^a v` uses.
fn as_the_view(file: &[u8], tools: bool) -> (Vec<usize>, usize) {
    let disk = tempfile::NamedTempFile::new().unwrap();
    disk.as_file().write_all(file).unwrap();
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let (doc, parts) = joined(disk.path(), &look(&theme, &tz, tools), Sizes::VIEW);
    (ids(&doc), parts)
}

fn prompt(id: usize, text: &str) -> String {
    let at = format!("2026-11-02T{:02}:{:02}:00Z", id / 60 % 24, id % 60);
    let record = json!({"parentUuid": "p", "type": "user", "timestamp": at, "message": {"role": "user", "content": format!("id{id}. {text}")}});
    format!("{record}\n")
}

/// The shapes of the brief, with the view's own sizes.
#[test]
fn every_shape_of_file_shows_all_its_messages() {
    assert_eq!(as_the_view(b"", true), (vec![], 0));
    assert_eq!(as_the_view(b"\n\n", true), (vec![], 0));
    assert_eq!(
        as_the_view(prompt(7, "only").trim_end().as_bytes(), true),
        (vec![7], 1)
    );

    // Five megabytes, and the same with a broken line in the middle and the
    // last one half written.
    let mut dice = Dice(77);
    let (mut five, mut want) = conversation(&mut dice, 22_800, true);
    println!("PROBE five: {} bytes", five.len());
    let (got, parts) = as_the_view(&five, true);
    assert!(
        parts > 2 && got == want,
        "{parts} parts, {} of {}",
        got.len(),
        want.len()
    );
    let end = five.len();
    five.extend_from_slice(b"{\"type\":\"user\",\"message\":{\"content\":\"id1. bro\n\xc3(\n");
    let (more, after) = conversation(&mut dice, 2_000, true);
    five.extend_from_slice(&more);
    five.extend_from_slice(b"{\"type\":\"assistant\",\"mess");
    want.extend(after);
    assert!(end < five.len());
    assert_eq!(as_the_view(&five, true).0, want);

    // A line of 20 MB between others: past what a record may be, it alone is
    // left out. One of 15 MB is there.
    for (mb, there) in [(20, false), (15, true)] {
        let mut file = String::new();
        (0..2000).for_each(|id| file.push_str(&prompt(id, "before")));
        let long = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "content": "x".repeat(mb << 20)}, {"type": "text", "text": "id2000. beside it"}]}});
        writeln!(file, "{long}").unwrap();
        (2001..4000).for_each(|id| file.push_str(&prompt(id, "after")));
        let got = as_the_view(file.as_bytes(), true).0;
        let want: Vec<usize> = (0..4000).filter(|id| there || *id != 2000).collect();
        assert_eq!(got, want, "{mb} MB");
    }

    // A compacted conversation: the boundary, the summary as a user record,
    // and the messages kept from before it.
    let mut file: String = (0..3000).map(|id| prompt(id, "before")).collect();
    file.push_str("{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"content\":\"Conversation compacted\"}\n");
    let summary = json!({"type": "user", "isCompactSummary": true, "message": {"role": "user", "content": "id3000. This session is being continued\n\nid3001. from another"}});
    writeln!(file, "{summary}").unwrap();
    (3002..5000).for_each(|id| file.push_str(&prompt(id, "after")));
    assert_eq!(
        as_the_view(file.as_bytes(), false).0,
        (0..5000).collect::<Vec<_>>()
    );
}

/// The file changes just as each part comes: it grows, is put aside for a
/// shorter one, or is removed. What was opened is read, once and in order.
#[test]
fn a_file_that_changes_as_it_is_read_shows_what_was_opened() {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let file: String = (0..30_000).map(|id| prompt(id, "as it was")).collect();
    for change in ["grows", "put aside", "removed"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.jsonl");
        std::fs::write(&path, &file).unwrap();
        let (mut whole, mut parts) = (TranscriptDoc::default(), 0);
        render_parts(&path, &look(&theme, &tz, true), &|| true, &mut |part| {
            parts += 1;
            match change {
                "grows" => {
                    let mut end = std::fs::File::options().append(true).open(&path).unwrap();
                    end.write_all(prompt(90_000 + parts, "late").as_bytes())
                        .unwrap();
                }
                "put aside" => {
                    std::fs::write(dir.path().join("n"), prompt(80_000, "shorter")).unwrap();
                    std::fs::rename(dir.path().join("n"), &path).unwrap();
                }
                _ => drop(std::fs::remove_file(&path)),
            }
            let newer = std::mem::replace(&mut whole, part.doc);
            whole.append_doc(newer);
        });
        assert!(parts > 5, "{parts}");
        assert!(ids(&whole) == (0..30_000).collect::<Vec<_>>(), "{change}");
    }
}

/// The file is written over in place with a shorter one, as `>` does, and then
/// grows past its old length, or with a longer one: nothing of the new one is
/// put with the old, and the view says why older messages are missing.
#[test]
fn a_file_written_over_is_not_mixed_with_the_new_one() {
    let (theme, tz) = (Theme::default(), jiff::tz::TimeZone::UTC);
    let file: String = (0..30_000).map(|id| prompt(id, "the old one")).collect();
    let new: String = (50_000..90_000)
        .map(|id| prompt(id, "another conversation"))
        .collect();
    for (kind, text) in [("shorter", &new[..new.len() / 10]), ("longer", &new[..])] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.jsonl");
        std::fs::write(&path, &file).unwrap();
        let (mut whole, mut parts) = (TranscriptDoc::default(), 0);
        render_parts(&path, &look(&theme, &tz, true), &|| true, &mut |part| {
            parts += 1;
            if parts == 1 {
                std::fs::write(&path, text).unwrap();
            }
            let newer = std::mem::replace(&mut whole, part.doc);
            whole.append_doc(newer);
        });
        let got = ids(&whole);
        let other = got.iter().filter(|&&id| id >= 50_000).count();
        assert_eq!(other, 0, "{kind}");
        assert!(got.len() < 30_000 && got.last() == Some(&29_999), "{kind}");
        let said = if kind == "shorter" {
            "cut short"
        } else {
            "written over"
        };
        let top = whole.lines[0].to_string();
        assert!(top.contains(said), "{kind}: {top}");
    }
}
