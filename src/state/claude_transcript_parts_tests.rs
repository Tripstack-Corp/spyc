//! A Claude transcript read from its end: the newest messages reach the view
//! before the older ones are read, and what it holds in the end is what one
//! read from the start would show, whatever happens to the file meanwhile.

use std::cell::Cell;
use std::io::Write as _;
use std::os::unix::fs::FileExt as _;
use std::path::Path;

use serde_json::json;

use super::render_parts;
use crate::state::TranscriptDoc;
use crate::state::transcript_parts::{MAX_LINES, TranscriptLook, TranscriptPart};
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
    let look = TranscriptLook {
        theme: &Theme::default(),
        width: Some(80),
        show_tool_calls: true,
        tz: &jiff::tz::TimeZone::UTC,
    };
    let mut parts = Vec::new();
    render_parts(path, &look, open, &mut |part| {
        each(&part);
        parts.push(part);
    });
    parts
}

/// Every line of `parts`, the oldest first.
fn text_of(parts: &[TranscriptPart]) -> Vec<String> {
    let docs = parts.iter().rev().map(|part| &part.doc);
    docs.flat_map(|doc: &TranscriptDoc| doc.lines.iter().map(ToString::to_string))
        .collect()
}

/// The newest part comes before the start of the file has been read: a prompt
/// written over there as that part comes shows its new text.
#[test]
fn the_newest_part_comes_before_the_oldest_records_are_read() {
    let file = file_of(&prompts(20_000));
    let first = Cell::new(true);
    let parts = parts_of(file.path(), &|| true, |part| {
        if first.replace(false) {
            assert!(part.doc.lines.len() >= 500 && part.above != Some(0));
            let over = prompt(0, "PROMPT 000000");
            file.as_file().write_all_at(over.as_bytes(), 0).unwrap();
        }
    });
    let text = text_of(&parts);
    assert!(text.iter().any(|l| l == "❯ prompt 019999"));
    assert!(
        text.iter().any(|l| l == "❯ PROMPT 000000"),
        "the start was read before the newest part came: {:?}",
        &text[..5.min(text.len())]
    );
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

/// Once the view is gone nothing more is read for it.
#[test]
fn a_view_that_closes_ends_the_reading() {
    let file = file_of(&prompts(20_000));
    let open = Cell::new(true);
    let parts = parts_of(file.path(), &|| open.get(), |_| open.set(false));
    assert_eq!(parts.len(), 1, "parts came after the view closed");
}

/// A file cut short while it is read leaves what came, and the view says so.
#[test]
fn a_file_cut_short_while_it_is_read_says_so() {
    let file = file_of(&prompts(20_000));
    let first = Cell::new(true);
    let parts = parts_of(file.path(), &|| true, |_| {
        if first.replace(false) {
            file.as_file().set_len(100).unwrap();
        }
    });
    let text = text_of(&parts);
    assert!(text.iter().any(|l| l == "❯ prompt 019999"));
    assert!(text[0].contains("older messages not read"), "{}", text[0]);
    assert_eq!(parts.last().unwrap().above, Some(0));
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
