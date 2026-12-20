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

/// Parse a Claude conversation JSONL into styled pager lines, in
/// chronological order, keeping the newest [`crate::state::MAX_TRANSCRIPT_LINES`]
/// of them. Returns empty on read failure. Assistant prose
/// is rendered through the Markdown viewer (`width` hints prose/table
/// reflow); user prompts and tool calls stay plain, agent-styled.
pub fn render_transcript_doc(
    path: &Path,
    theme: &Theme,
    width: Option<usize>,
    show_tool_calls: bool,
    tz: &jiff::tz::TimeZone,
) -> crate::state::TranscriptDoc {
    let Some(records) = crate::state::jsonl_records(
        path,
        crate::state::MAX_TRANSCRIPT_RECORD_BYTES,
        unrendered_record,
    ) else {
        return crate::state::TranscriptDoc::default();
    };
    let keep = crate::state::MAX_TRANSCRIPT_LINES;
    let mut page = Page {
        theme,
        width,
        show_tool_calls,
        user_style: Style::default()
            .fg(theme.prompt_prefix)
            .add_modifier(Modifier::BOLD),
        tool_style: Style::default().fg(theme.take),
        // Muted via status_suffix's grey, NOT Modifier::DIM — DIM on top of it
        // renders near-invisible on dark backgrounds.
        dim_style: Style::default().fg(theme.status_suffix),
        out: crate::state::TranscriptDoc::default(),
        last_was_blank: true,
        times: crate::state::transcript_times::TranscriptTimes::new(tz, theme, width),
    };

    for record in records {
        // The newest lines win; trimming in batches keeps it linear.
        if page.out.lines.len() >= 2 * keep {
            page.out.drop_oldest(page.out.lines.len() - keep);
        }
        let line = record.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let at = val["timestamp"].as_str();
        match val["type"].as_str() {
            Some("user") => page.push_user(&val["message"]["content"], at),
            Some("assistant") => page.push_assistant(&val["message"]["content"], at),
            _ => {}
        }
    }
    let mut out = page.out;
    if out.lines.len() > keep {
        out.drop_oldest(out.lines.len() - keep);
    }
    out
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

impl Page<'_> {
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
                        self.times.reserve(at),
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
    fn a_long_conversation_keeps_its_newest_lines_within_a_scrollback() {
        let jsonl: String = (0..15_000)
            .map(|i| prompt(&format!("prompt {i}")))
            .collect();
        let flat = render_to_flat(&jsonl);
        assert!(
            flat.len() <= 10_000,
            "{} lines: more than a terminal scrollback holds",
            flat.len()
        );
        assert!(
            flat.iter().any(|l| l.contains("prompt 14999")),
            "the newest prompt is kept"
        );
        assert!(
            !flat.iter().any(|l| l.contains("prompt 0")),
            "the oldest prompts go first"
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
        let lines = render_transcript_doc(path.path(), &theme, None, true, &toronto).lines;
        let flat: Vec<String> = lines.iter().map(ToString::to_string).collect();
        let time = lines
            .iter()
            .find_map(|l| l.spans.iter().find(|s| s.content.contains("17:58")))
            .expect("the first prompt's time");
        assert_eq!(time.style.fg, Some(theme.status_suffix), "the time is dim");
        assert_eq!(
            flat,
            [
                "── Fri 2026-12-18 ──",
                "",
                "❯ first prompt  17:58",
                "",
                "A reply.",
                "⚙ Edit(src/lib.rs)  18:01",
                "  └ ok",
                "",
                "── Sat 2026-12-19 ──",
                "",
                "❯ next morning  09:30",
                "",
                "❯ no time on this one",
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

    /// The view wraps at its width, so a time that takes a line past it lands
    /// on a row of its own. Here a prompt, a reply's first line and a tool
    /// call's label each come within 7 columns of the width: every line still
    /// fits, and each time ends a line of its own message.
    #[test]
    fn a_time_keeps_its_line_within_the_width_the_view_wraps_at() {
        let width = 40;
        let words = "word ".repeat(16);
        let file = timed_transcript(&[
            (
                "2026-12-18T09:00:00Z",
                serde_json::json!({"type": "user", "message": {"role": "user", "content": "ask about the wrap of a long line"}}),
            ),
            (
                "2026-12-18T09:01:00Z",
                reply(serde_json::json!({"type": "text", "text": words.trim_end()})),
            ),
            (
                "2026-12-18T09:02:00Z",
                reply(
                    serde_json::json!({"type": "tool_use", "name": "Bash", "input": {"description": "Find where the pager wraps it"}}),
                ),
            ),
        ]);
        let lines = render_transcript_doc(
            file.path(),
            &Theme::default(),
            Some(width),
            true,
            &jiff::tz::TimeZone::UTC,
        )
        .lines;
        let flat: Vec<String> = lines.iter().map(ToString::to_string).collect();
        for line in &lines {
            assert!(
                line.width() <= width,
                "{line} is {} columns, past {width}: {flat:#?}",
                line.width()
            );
        }
        for (time, message) in [
            ("09:00", "❯ ask"),
            ("09:01", "word"),
            ("09:02", "⚙ Bash(Find"),
        ] {
            assert!(
                flat.iter()
                    .any(|l| l.starts_with(message) && l.ends_with(time)),
                "{time} doesn't end a line of the message starting {message}: {flat:#?}"
            );
        }
        assert_eq!(
            flat.join(" ").matches("word").count(),
            16,
            "the reply lost words: {flat:#?}"
        );
        let reply: Vec<&str> = flat
            .iter()
            .filter(|l| l.starts_with("word"))
            .map(String::as_str)
            .collect();
        assert_eq!(
            reply,
            [
                "word word word word word word  09:01",
                "word word word word word word word word",
                "word word",
            ],
            "the reply flows on from its shorter first row, with no row cut short"
        );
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
        let flat: Vec<String> = doc.lines.iter().map(ToString::to_string).collect();
        for (time, line) in [
            ("09:00", "let x = 1;"),
            ("09:01", "│ Name"),
            ("09:02", "graph TD"),
        ] {
            assert!(
                flat.iter()
                    .any(|l| l.starts_with(line) && l.ends_with(time)),
                "{time} isn't on the line starting {line}: {flat:#?}"
            );
        }
        let diagram = doc.mermaid_blocks.first().expect("the diagram");
        assert!(
            flat[diagram.line_range.start].starts_with("▣ mermaid diagram"),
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
