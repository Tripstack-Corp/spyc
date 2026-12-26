//! Read a Claude Code conversation transcript from its on-disk JSONL
//! and render it as pager lines — the Claude analogue of
//! [`crate::state::codex_transcript`].
//!
//! Unlike codex (whose history can't be captured from the terminal
//! at all), Claude renders inline and its output *does* scroll into
//! the main buffer, so `^a v` works via terminal capture today. This
//! transcript view is therefore **opt-in** (`[pane]
//! claude_transcript_scrollback = true`): it trades the verbatim
//! terminal capture for a cleaner, structured conversation with no
//! grid/repaint artifacts.
//!
//! ## Claude JSONL shape (Claude Code 2.1)
//!
//! `<claude home>/projects/<slug>/<session-id>.jsonl`, one JSON object
//! per line. The lines we render:
//! - `type: "user"` with `message.content` a *string* → the user's
//!   typed prompt.
//! - `type: "user"` with `content` an array: `{type:"tool_result",
//!   content}` → a dim one-line output preview with a `(+N lines)`
//!   count (the full output is on disk but would swamp a reading
//!   view); `{type:"text"}` → a user prompt that arrived as a block
//!   (e.g. alongside a pasted image).
//! - `type: "assistant"` with `message.content` an array of blocks:
//!   `{type:"text", text}` → assistant prose; `{type:"tool_use",
//!   name, input}` → a tool call labelled with its most salient
//!   argument (the model-authored `description` for Bash, the
//!   file/pattern/command otherwise); `{type:"thinking"}` is
//!   signature-only on disk (no readable text) and skipped.
//!
//! Everything else (system, file-history-snapshot, ai-title,
//! permission-mode, attachment, …) is skipped.

use std::path::{Path, PathBuf};

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::state::transcript_parts::{
    LEFT_OUT, NOT_READ, Record, RecordsFromEnd, Sizes, TranscriptLook, TranscriptPart,
    say_at_the_top, too_long,
};
use crate::ui::theme::Theme;

/// Resolve the conversation JSONL for the Claude session running in the pane.
///
/// Prefers the pane's pinned live session id (`q.session_id`, lifted from the
/// status hook) when it names an on-disk conversation — the exact per-tab match.
/// Only with no pin (or its file gone) does it fall back to the session whose
/// start time is closest to the pane's spawn. The proximity guess alone
/// collapses two Claude tabs sharing a cwd onto one transcript (both `^a v`
/// views showed the same conversation); the pin is the reliable discriminator.
/// Both look only in the pane's Claude home (`q.claude_home`); without one
/// there is nothing to read. The `command` field of the query is unused.
pub fn resolve_active_jsonl(q: crate::agent::TranscriptQuery) -> Option<PathBuf> {
    let home = q.claude_home?;
    let sessions: Vec<(u64, String)> = crate::state::sessions::find_claude_sessions(home, q.cwd)
        .into_iter()
        .map(|s| (s.started_at_secs, s.session_id))
        .collect();
    let chosen = choose_session(
        q.session_id,
        |sid| crate::state::sessions::claude_jsonl_path(home, q.cwd, sid).is_some(),
        &sessions,
        q.spawn_epoch_secs,
    )?;
    crate::state::sessions::claude_jsonl_path(home, q.cwd, &chosen)
}

/// Choose the Claude session id for a pane: the pinned live id when it names an
/// existing on-disk conversation (`exists`), else the candidate whose start time
/// is closest to the pane's spawn. Pure so the pin-wins-over-proximity rule is
/// unit-testable without touching `$HOME` / the filesystem.
fn choose_session(
    pinned: Option<&str>,
    exists: impl Fn(&str) -> bool,
    sessions: &[(u64, String)],
    spawn_epoch_secs: u64,
) -> Option<String> {
    if let Some(sid) = pinned
        && exists(sid)
    {
        return Some(sid.to_string());
    }
    sessions
        .iter()
        .min_by_key(|(started, _)| started.abs_diff(spawn_epoch_secs))
        .map(|(_, id)| id.clone())
}

/// A record the view never renders, told from its opening bytes so it's passed
/// over unparsed. Claude Code writes these (`api-request`, `mode`, …) with
/// `type` first, and they can be most of a session's bytes; the records the
/// view renders lead with other keys, so they reach the parser.
fn unrendered_record(line: &[u8]) -> bool {
    let Some(rest) = line.trim_ascii_start().strip_prefix(br#"{"type":""#) else {
        return false;
    };
    !(rest.starts_with(br#"user""#) || rest.starts_with(br#"assistant""#))
}

/// Render a Claude conversation's JSONL into styled pager lines and hand them
/// to `send` in parts, the newest messages first and each part in
/// chronological order, reading the file from its end. The parts one above the
/// other are what one read from the start would show, the newest
/// [`MAX_LINES`](crate::state::transcript_parts::MAX_LINES) lines of it, but
/// that where little of what is read shows, a message can have a time and a
/// date line though it shares them with the one above. The first part is empty
/// when nothing shows in the end of the file that was read for it. Sends
/// nothing when the file can't be read or has nothing to show, and ends once
/// `open` says the view has closed. Assistant prose is rendered through the
/// Markdown viewer; user prompts and tool calls stay plain, agent-styled.
pub fn render_parts(
    path: &Path,
    look: &TranscriptLook<'_>,
    open: &dyn Fn() -> bool,
    send: &mut dyn FnMut(TranscriptPart),
) {
    send_parts(path, look, Sizes::VIEW, open, send);
}

/// [`render_parts`], by `sizes`.
fn send_parts(
    path: &Path,
    look: &TranscriptLook<'_>,
    sizes: Sizes,
    open: &dyn Fn() -> bool,
    send: &mut dyn FnMut(TranscriptPart),
) {
    let max_record = crate::state::MAX_TRANSCRIPT_RECORD_BYTES;
    let Some(records) = RecordsFromEnd::open(path, sizes.block, max_record, unrendered_record)
    else {
        return;
    };
    let mut batches = Batches {
        records,
        look,
        sizes,
        held: Vec::new(),
        held_bytes: 0,
        owes_blank: false,
        ended: false,
    };
    let mut room = sizes.most;
    // Nothing to show has been sent yet, and that has been said.
    let (mut first, mut said) = (true, false);
    loop {
        // One part: batches until it has its lines, the newest first.
        let mut docs = Vec::new();
        let (mut lines, mut timed) = (0, false);
        let want = if first { sizes.newest } else { sizes.part };
        batches.records.pause_after(sizes.read_most);
        loop {
            let batch = batches.next(open);
            let paused = batch.is_none();
            // The first part has the time gutter if the view is to have one,
            // which would move the text if it came later.
            let doc = match batch {
                None if first && (lines == 0 || !timed) => batches.render_held(false),
                batch => batch.unwrap_or_default(),
            };
            lines += doc.lines.len();
            timed |= doc.display_only.has_times();
            docs.push(doc);
            if batches.ended || paused || (lines >= want.min(room) && (!first || timed)) {
                break;
            }
        }
        if !open() {
            return;
        }
        let more = !batches.ended;
        if lines == 0 && (first || more) {
            if !more {
                return;
            }
            if first && !std::mem::replace(&mut said, true) {
                let doc = crate::state::TranscriptDoc::default();
                send(TranscriptPart { doc, above: None });
            }
            continue;
        }
        let mut doc = crate::state::TranscriptDoc::default();
        for newer in docs.into_iter().rev() {
            doc.append_doc(newer);
        }
        let full = lines > room;
        doc.drop_oldest(lines.saturating_sub(room));
        room -= doc.lines.len();
        if full {
            say_at_the_top(&mut doc, LEFT_OUT, look.theme);
        } else if batches.records.cut_short() {
            say_at_the_top(&mut doc, NOT_READ, look.theme);
        }
        let above = (full || !more).then_some(0);
        send(TranscriptPart { doc, above });
        if above.is_some() {
            return;
        }
        first = false;
    }
}

/// A conversation's records rendered some at a time, from its end.
struct Batches<'a> {
    records: RecordsFromEnd,
    look: &'a TranscriptLook<'a>,
    sizes: Sizes,
    /// The records read and not rendered yet, the newest first, and their size.
    held: Vec<Record>,
    held_bytes: usize,
    /// The lines handed on last have a blank line above them once there is
    /// something above it.
    owes_blank: bool,
    /// Everything has been handed on.
    ended: bool,
}

impl Batches<'_> {
    /// The next records up, rendered as they show below those above them.
    /// `None` at a pause in the reading, where what was read is held.
    ///
    /// Whether a message has a blank line, a time and a date line above it
    /// depends on the messages before it. So a batch is cut below a record
    /// that shows a time, which settles all of that, and is rendered after it;
    /// that record's own lines are then dropped, since it opens the next batch.
    fn next(&mut self, open: &dyn Fn() -> bool) -> Option<crate::state::TranscriptDoc> {
        while let Some(record) = self.records.next(open) {
            if self.held_bytes >= self.sizes.batch {
                let mut before = Page::new(self.look);
                before.push(&record);
                if before.times.any_shown() || self.held_bytes >= self.sizes.batch_most {
                    let doc = self.render_after(before);
                    self.held_bytes = record.held_bytes();
                    self.held.push(record);
                    return Some(doc);
                }
            }
            self.held_bytes += record.held_bytes();
            self.held.push(record);
        }
        if self.records.paused() {
            return None;
        }
        self.ended = true;
        Some(self.render_held(true))
    }

    /// The records that are held, rendered as the conversation's first if
    /// `at_start`. Otherwise the messages above aren't known yet, and the
    /// first one here shows its time and its date, though it may share them
    /// with the one before it.
    fn render_held(&mut self, at_start: bool) -> crate::state::TranscriptDoc {
        let mut page = Page::new(self.look);
        page.last_was_blank = at_start;
        let mut doc = self.render_after(page);
        let blank = |line: &Line<'_>| line.spans.iter().all(|s| s.content.is_empty());
        if !at_start && doc.lines.first().is_some_and(blank) {
            doc.drop_oldest(1);
            self.owes_blank = true;
        }
        doc
    }

    /// The records that are held, rendered after what `page` has.
    fn render_after(&mut self, mut page: Page<'_>) -> crate::state::TranscriptDoc {
        let before = page.out.lines.len();
        for record in self.held.drain(..).rev() {
            page.push(&record);
        }
        self.held_bytes = 0;
        page.out.drop_oldest(before);
        if self.owes_blank && !page.out.is_empty() {
            self.owes_blank = false;
            if !page.last_was_blank {
                page.out.lines.push(Line::from(""));
            }
        }
        page.out
    }
}

/// The whole of the conversation at `path`, as its parts add up to it.
#[cfg(test)]
pub fn render_transcript_doc(
    path: &Path,
    theme: &Theme,
    width: Option<usize>,
    show_tool_calls: bool,
    tz: &jiff::tz::TimeZone,
) -> crate::state::TranscriptDoc {
    let look = TranscriptLook {
        theme,
        width,
        show_tool_calls,
        tz,
    };
    let mut whole = crate::state::TranscriptDoc::default();
    render_parts(path, &look, &|| true, &mut |part| {
        let newer = std::mem::replace(&mut whole, part.doc);
        whole.append_doc(newer);
    });
    whole
}

/// The pager lines being built, and the state carried between records.
struct Page<'a> {
    theme: &'a Theme,
    width: Option<usize>,
    show_tool_calls: bool,
    user_style: Style,
    tool_style: Style,
    dim_style: Style,
    out: crate::state::TranscriptDoc,
    last_was_blank: bool,
    times: crate::state::transcript_times::TranscriptTimes,
}

impl<'a> Page<'a> {
    fn new(look: &TranscriptLook<'a>) -> Self {
        let theme = look.theme;
        Self {
            theme,
            width: look.width,
            show_tool_calls: look.show_tool_calls,
            user_style: Style::default()
                .fg(theme.prompt_prefix)
                .add_modifier(Modifier::BOLD),
            tool_style: Style::default().fg(theme.take),
            // Muted via status_suffix's grey, NOT Modifier::DIM — DIM on top of
            // it renders near-invisible on dark backgrounds.
            dim_style: Style::default().fg(theme.status_suffix),
            out: crate::state::TranscriptDoc::default(),
            last_was_blank: true,
            times: crate::state::transcript_times::TranscriptTimes::new(look.tz, theme),
        }
    }

    /// One record, or a line in its place that says it is too long, which
    /// copies leave out.
    fn push(&mut self, record: &Record) {
        match record {
            Record::Text(text) => self.push_record(text),
            Record::TooLong(bytes) => {
                self.out.display_only.add_line(self.out.lines.len());
                let said = Span::styled(too_long(*bytes), self.dim_style);
                self.out.lines.push(Line::from(said));
                self.last_was_blank = false;
            }
        }
    }

    /// One line of the file. A line that isn't a record adds nothing, nor does
    /// one cut short as it is written.
    fn push_record(&mut self, record: &str) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(record.trim()) else {
            return;
        };
        let at = val["timestamp"].as_str();
        match val["type"].as_str() {
            Some("user") => self.push_user(&val["message"]["content"], at),
            Some("assistant") => self.push_assistant(&val["message"]["content"], at),
            _ => {}
        }
    }

    /// A `user` record's `content`, written at `at`: a typed prompt, or tool
    /// results (one-line dim previews, which show no time) interleaved with
    /// any block-form user text (a prompt that arrived alongside a pasted
    /// image).
    fn push_user(&mut self, content: &serde_json::Value, at: Option<&str>) {
        if let Some(text) = content.as_str() {
            self.push_prompt(text, at);
            return;
        }
        let Some(blocks) = content.as_array() else {
            return;
        };
        for block in blocks {
            match block["type"].as_str() {
                Some("tool_result") => {
                    if self.show_tool_calls
                        && let Some(preview) = tool_result_preview(block)
                    {
                        self.out.lines.push(Line::from(Span::styled(
                            format!("  \u{2514} {preview}"),
                            self.dim_style,
                        )));
                        self.last_was_blank = false;
                    }
                }
                Some("text") => self.push_prompt(block["text"].as_str().unwrap_or(""), at),
                _ => {}
            }
        }
    }

    fn push_prompt(&mut self, text: &str, at: Option<&str>) {
        let first = self.out.lines.len();
        crate::state::push_transcript_prompt(
            &mut self.out.lines,
            &mut self.last_was_blank,
            text,
            self.user_style,
        );
        self.times.mark(&mut self.out, first, at);
    }

    /// An `assistant` record's `content` blocks, written at `at`: prose, and
    /// tool calls while they're shown.
    fn push_assistant(&mut self, content: &serde_json::Value, at: Option<&str>) {
        let Some(blocks) = content.as_array() else {
            return;
        };
        for block in blocks {
            let first = self.out.lines.len();
            match block["type"].as_str() {
                Some("text") => {
                    let body = block["text"].as_str().unwrap_or("");
                    crate::state::push_agent_markdown(
                        &mut self.out,
                        &mut self.last_was_blank,
                        body,
                        self.theme,
                        self.width,
                    );
                }
                Some("tool_use") if self.show_tool_calls => {
                    let name = block["name"].as_str().unwrap_or("?");
                    let label = match tool_use_detail(&block["input"]) {
                        Some(detail) => format!("\u{2699} {name}({detail})"),
                        None => format!("\u{2699} {name}"),
                    };
                    self.out
                        .lines
                        .push(Line::from(Span::styled(label, self.tool_style)));
                    self.last_was_blank = false;
                }
                // thinking blocks are signature-only on disk.
                _ => {}
            }
            self.times.mark(&mut self.out, first, at);
        }
    }
}

/// Pick the most human-salient detail from a `tool_use` input for the
/// one-line transcript label. The model-authored `description` wins
/// (Bash carries a readable one-liner like "Find Ctrl handling in
/// app/mod.rs"); otherwise fall back through the primary target
/// argument of the common tools. `None` when the input has nothing
/// presentable — the label stays the bare tool name.
fn tool_use_detail(input: &serde_json::Value) -> Option<String> {
    const KEYS: [&str; 8] = [
        "description",
        "file_path",
        "path",
        "pattern",
        "command",
        "url",
        "query",
        "prompt",
    ];
    for key in KEYS {
        if let Some(s) = input[key].as_str() {
            let first = s.lines().next().unwrap_or("").trim();
            if !first.is_empty() {
                return Some(crate::state::truncate_chars(first, 80));
            }
        }
    }
    None
}

/// One-line dim preview of a `tool_result` block: the first non-empty
/// line of the output, truncated, with a `(+N lines)` tail when more
/// follow. The block's `content` is either a plain string or an array
/// of `{type:"text", text}` parts (concatenated). `None` for empty
/// output — no line beats a blank `└`.
fn tool_result_preview(block: &serde_json::Value) -> Option<String> {
    let content = &block["content"];
    let text: String = if let Some(s) = content.as_str() {
        s.to_string()
    } else {
        let parts = content.as_array()?;
        parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next()?.trim();
    let rest = lines.count();
    let preview = crate::state::truncate_chars(first, 100);
    if rest > 0 {
        Some(format!("{preview} (+{rest} lines)"))
    } else {
        Some(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rendered transcript's lines.
    fn render_transcript(
        path: &Path,
        theme: &Theme,
        width: Option<usize>,
        show_tool_calls: bool,
    ) -> Vec<Line<'static>> {
        render_transcript_doc(
            path,
            theme,
            width,
            show_tool_calls,
            &jiff::tz::TimeZone::UTC,
        )
        .lines
    }

    #[test]
    fn missing_file_is_empty() {
        let lines = render_transcript(
            Path::new("/nonexistent/x.jsonl"),
            &Theme::default(),
            None,
            true,
        );
        assert_eq!(lines, [] as [ratatui::prelude::Line<'_>; 0]);
    }

    fn render_to_flat(content: &str) -> Vec<String> {
        render_to_flat_opts(content, true)
    }

    fn render_to_flat_opts(content: &str, show_tool_calls: bool) -> Vec<String> {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "spyc-claude-test-{}-{:p}-{show_tool_calls}.jsonl",
            std::process::id(),
            content
        ));
        std::fs::write(&path, content).unwrap();
        let lines = render_transcript(&path, &Theme::default(), None, show_tool_calls);
        let _ = std::fs::remove_file(&path);
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// A user prompt line, as Claude Code writes one.
    fn prompt(text: &str) -> String {
        format!(
            "{}\n",
            serde_json::json!({"parentUuid": null, "type": "user", "message": {"role": "user", "content": text}})
        )
    }

    /// Claude Code also logs records the view never renders (`api-request`,
    /// `api-request-blob`, …), and they can be most of a session's bytes: two
    /// thirds of one real 19.5 MB session.
    fn logged_request(bytes: usize) -> String {
        format!(
            "{}\n",
            serde_json::json!({"type": "api-request", "sessionId": "s", "body": "x".repeat(bytes)})
        )
    }

    #[test]
    fn the_first_prompt_shows_however_much_the_session_logged_beside_it() {
        let mut jsonl = prompt("the first prompt");
        for _ in 0..600 {
            jsonl.push_str(&logged_request(10_000));
        }
        jsonl.push_str(&prompt("the last prompt"));
        assert!(
            jsonl.len() > 5 * 1024 * 1024,
            "the logged records outweigh the cap"
        );
        let flat = render_to_flat(&jsonl);
        assert!(flat.iter().any(|l| l.contains("the last prompt")));
        assert!(
            flat.iter().any(|l| l.contains("the first prompt")),
            "the session's first prompt is missing: the view kept only the file's tail"
        );
    }

    #[test]
    fn a_record_the_view_renders_is_never_passed_over_unparsed() {
        assert!(unrendered_record(br#"{"type":"api-request","body":"x"}"#));
        assert!(unrendered_record(br#"  {"type":"mode","mode":"default"}"#));
        assert!(!unrendered_record(br#"{"type":"user","message":{}}"#));
        assert!(!unrendered_record(br#"{"type":"assistant","message":{}}"#));
        assert!(!unrendered_record(br#"{"parentUuid":null,"type":"user"}"#));
        assert!(!unrendered_record(b"not json at all"));
    }

    /// Each prompt, reply and tool call shows the local time it was written,
    /// only where the minute changes, under a date line where the day does;
    /// a record with no time shows none, and a tool result none either.
    #[test]
    fn each_message_shows_when_it_was_written_in_local_time() {
        let at = |ts: &str, record: serde_json::Value| {
            let mut record = record;
            record["timestamp"] = ts.into();
            format!("{record}\n")
        };
        let user = |text: &str| serde_json::json!({"type": "user", "message": {"role": "user", "content": text}});
        let assistant = |block: serde_json::Value| serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [block]}});
        let jsonl = [
            at("2026-12-18T22:58:10.120Z", user("first prompt")),
            at(
                "2026-12-18T22:58:40.000Z",
                assistant(serde_json::json!({"type": "text", "text": "A reply."})),
            ),
            at(
                "2026-12-18T23:01:05.000Z",
                assistant(
                    serde_json::json!({"type": "tool_use", "name": "Edit", "input": {"file_path": "src/lib.rs"}}),
                ),
            ),
            at(
                "2026-12-18T23:02:00.000Z",
                serde_json::json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "content": "ok"}]}}),
            ),
            at("2026-12-19T14:30:00.000Z", user("next morning")),
            format!("{}\n", user("no time on this one")),
        ]
        .concat();
        let path = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(path.path(), jsonl).unwrap();
        let toronto = jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_hours(-5).unwrap());
        let theme = Theme::default();
        let doc = render_transcript_doc(path.path(), &theme, None, true, &toronto);
        assert_eq!(
            doc.shown_with_times(),
            [
                "      ── Fri 2026-12-18 ──",
                "",
                "17:58 ❯ first prompt",
                "",
                "      A reply.",
                "18:01 ⚙ Edit(src/lib.rs)",
                "        └ ok",
                "",
                "      ── Sat 2026-12-19 ──",
                "",
                "09:30 ❯ next morning",
                "",
                "      ❯ no time on this one",
            ]
        );
    }

    /// A transcript file of `records`, each written at its time.
    fn timed_transcript(records: &[(&str, serde_json::Value)]) -> tempfile::NamedTempFile {
        let mut jsonl = String::new();
        for (at, record) in records {
            let mut record = record.clone();
            record["timestamp"] = (*at).into();
            jsonl.push_str(&record.to_string());
            jsonl.push('\n');
        }
        let file = tempfile::NamedTempFile::new().expect("transcript file");
        std::fs::write(file.path(), jsonl).expect("write the transcript");
        file
    }

    fn reply(block: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [block]}})
    }

    /// A reply that opens with a code block, a table or a diagram shows its
    /// time on its first line of text, not on the block's rule, border or
    /// banner; and the diagram's range still starts at its banner.
    #[test]
    fn a_time_goes_on_a_replys_first_line_of_text() {
        let text = |text: &str| reply(serde_json::json!({"type": "text", "text": text}));
        let file = timed_transcript(&[
            ("2026-12-18T09:00:00Z", text("```\nlet x = 1;\n```")),
            (
                "2026-12-18T09:01:00Z",
                text("| Name | Age |\n|---|---|\n| Ann | 3 |"),
            ),
            ("2026-12-18T09:02:00Z", text("```mermaid\ngraph TD\n```")),
        ]);
        let doc = render_transcript_doc(
            file.path(),
            &Theme::default(),
            None,
            true,
            &jiff::tz::TimeZone::UTC,
        );
        let flat = doc.shown_with_times();
        for row in ["09:00 let x = 1;", "09:01 │ Name", "09:02 graph TD"] {
            assert!(
                flat.iter().any(|l| l.starts_with(row)),
                "no line starts {row}: {flat:#?}"
            );
        }
        let diagram = doc.mermaid_blocks.first().expect("the diagram");
        assert!(
            flat[diagram.line_range.start].starts_with("      ▣ mermaid diagram"),
            "{:?}: {flat:#?}",
            diagram.line_range
        );
    }

    #[test]
    fn renders_user_string_and_assistant_blocks() {
        let flat = render_to_flat(concat!(
            r#"{"type":"user","message":{"role":"user","content":"fix the bug"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":""},{"type":"text","text":"On it."},{"type":"tool_use","name":"Edit","input":{"file_path":"src/lib.rs"}}]}}"#,
            "\n",
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#,
            "\n",
            r#"{"type":"file-history-snapshot","foo":1}"#,
            "\n",
        ));
        assert!(flat.iter().any(|l| l.contains("fix the bug")));
        assert!(flat.iter().any(|l| l.contains("On it.")));
        // tool_use is labelled with its salient input.
        assert!(flat.iter().any(|l| l.contains("\u{2699} Edit(src/lib.rs)")));
        // tool_result renders as a dim one-line preview.
        assert!(flat.iter().any(|l| l.contains("\u{2514} ok")));
    }

    #[test]
    fn hiding_tool_calls_keeps_prose_and_drops_tool_lines() {
        let content = concat!(
            r#"{"type":"user","message":{"role":"user","content":"fix the bug"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"On it."},{"type":"tool_use","name":"Edit","input":{"file_path":"src/lib.rs"}}]}}"#,
            "\n",
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#,
            "\n",
        );
        let flat = render_to_flat_opts(content, false);
        // Prompt + assistant prose stay.
        assert!(flat.iter().any(|l| l.contains("fix the bug")));
        assert!(flat.iter().any(|l| l.contains("On it.")));
        // tool_use and tool_result lines are gone.
        assert!(
            !flat.iter().any(|l| l.contains("\u{2699}")),
            "no tool-use line"
        );
        assert!(
            !flat.iter().any(|l| l.contains("\u{2514}")),
            "no tool-result line"
        );
    }

    #[test]
    fn bash_tool_use_prefers_description_over_command() {
        let flat = render_to_flat(concat!(
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{"command":"grep -rn foo src/ | head","description":"Find foo call sites"}}]}}"#,
            "\n",
        ));
        assert!(
            flat.iter()
                .any(|l| l.contains("\u{2699} Bash(Find foo call sites)"))
        );
        assert!(!flat.iter().any(|l| l.contains("grep -rn")));
    }

    #[test]
    fn tool_use_without_presentable_input_stays_bare() {
        let flat = render_to_flat(concat!(
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"ExitPlanMode","input":{}}]}}"#,
            "\n",
        ));
        assert!(flat.iter().any(|l| l.contains("\u{2699} ExitPlanMode")));
        assert!(!flat.iter().any(|l| l.contains("ExitPlanMode(")));
    }

    #[test]
    fn tool_result_preview_counts_extra_lines_and_reads_block_arrays() {
        // Array-of-text-parts content with a multi-line body: preview
        // is the first non-empty line plus a (+N lines) tail.
        let flat = render_to_flat(concat!(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":[{"type":"text","text":"line one\nline two\nline three"}]}]}}"#,
            "\n",
        ));
        assert!(
            flat.iter()
                .any(|l| l.contains("\u{2514} line one (+2 lines)")),
            "got: {flat:?}"
        );
    }

    #[test]
    fn empty_tool_result_renders_nothing() {
        let flat = render_to_flat(concat!(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":""}]}}"#,
            "\n",
        ));
        assert!(!flat.iter().any(|l| l.contains('\u{2514}')));
    }

    #[test]
    fn block_form_user_text_renders_as_prompt() {
        // A prompt that arrived as array content (e.g. alongside a
        // pasted image) used to be invisible.
        let flat = render_to_flat(concat!(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"look at this screenshot"}]}}"#,
            "\n",
        ));
        assert!(
            flat.iter()
                .any(|l| l.contains("\u{276f} look at this screenshot"))
        );
    }

    // Two sessions in one cwd, started ~3 min apart — mirrors the real repro
    // (dfbcf56f @231, 1d1bc388 @412): two Claude tabs whose `^a v` both resolved
    // to the same transcript.
    fn two_sessions() -> Vec<(u64, String)> {
        vec![(231, "pr-review".to_string()), (412, "docs".to_string())]
    }

    #[test]
    fn pinned_session_wins_over_spawn_proximity() {
        // The PR-review pane, but spawned closest to the *docs* session's start —
        // proximity alone picks "docs" (the bug). The pin must win so the tab
        // shows its own transcript.
        let chosen = choose_session(Some("pr-review"), |_| true, &two_sessions(), 412);
        assert_eq!(chosen.as_deref(), Some("pr-review"));
    }

    #[test]
    fn falls_back_to_proximity_when_unpinned() {
        // No pin yet (hook hasn't fired) → closest start to spawn.
        let chosen = choose_session(None, |_| true, &two_sessions(), 410);
        assert_eq!(chosen.as_deref(), Some("docs"));
    }

    #[test]
    fn falls_back_when_pinned_file_missing() {
        // Pinned id whose JSONL is gone (rotated/deleted) → proximity, not a dead
        // pin that resolves to nothing.
        let chosen = choose_session(Some("ghost"), |sid| sid != "ghost", &two_sessions(), 230);
        assert_eq!(chosen.as_deref(), Some("pr-review"));
    }

    #[test]
    fn none_when_no_candidates_and_no_pin() {
        assert_eq!(choose_session(None, |_| true, &[], 100), None);
    }
}

#[cfg(test)]
#[path = "claude_transcript_parts_tests.rs"]
mod parts_tests;

#[cfg(test)]
#[path = "check_view_2_tests.rs"]
mod check_view_2;
