//! Read a codex conversation transcript from its on-disk rollout
//! file and render it as pager lines.
//!
//! Codex (OpenAI's terminal agent) confines its conversation
//! history to a DECSTBM scroll region above its viewport — in both
//! alt-screen and `--no-alt-screen` modes — so completed turns
//! never scroll into the terminal's main buffer, where vt100, spyc's
//! engine before 2.2, could capture them; screen-scraping never got
//! codex history.
//!
//! But codex writes the full transcript, live and flushed per turn,
//! under the pane's captured Codex home at
//! `sessions/YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl`. This
//! module reads that file directly — the source of truth — and
//! renders a clean, structured conversation for the pager. Better
//! than terminal capture: real text, no grid artifacts, searchable.
//!
//! ## Rollout JSONL shape
//!
//! Each line: `{ "timestamp": ..., "type": <T>, "payload": {...} }`.
//! Current `event_msg/item_completed` records carry structured user/agent
//! messages and command/MCP items. The shared `agent::codex_records` normalizer
//! also accepts the legacy subset that maps to a readable conversation:
//! - `event_msg` / `user_message` → the user's typed text
//!   (`payload.message`). Preferred over the `response_item` user
//!   message, which is prefixed with the giant AGENTS.md system
//!   injection.
//! - `event_msg` / `agent_message` → the agent's reply text
//!   (`payload.message`).
//! - `response_item` / `function_call` → a tool call
//!   (`payload.name` + `payload.arguments`).
//! - `response_item` / `function_call_output` → tool result
//!   (`payload.output`), truncated.
//! - `response_item` / `custom_tool_call` and `custom_tool_call_output` → custom
//!   tool input and result.
//!
//! Everything else (reasoning [encrypted], token_count, turn_context,
//! session_meta, …) is skipped.

use std::collections::HashSet;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::agent::codex_records::{self, RecordKind};
use crate::state::codex_history::HistoryFromEnd;
use crate::state::transcript_parts::{
    self, Above, Record, Rendered, Renderer, Sizes, TranscriptLook, TranscriptPart, say_too_long,
};
use crate::ui::theme::Theme;

mod answer;
pub use answer::last_answer;

/// Resolve only this pane's pinned session or explicit resume selector.
/// Discovery runs through the spawn-ordered claim worker; a reader must never
/// substitute another pane's history when its exact rollout is unavailable.
pub fn resolve_active_rollout(q: crate::agent::TranscriptQuery) -> Option<PathBuf> {
    let sessions = crate::agent::codex_home::sessions(q.codex_home?);
    let uuid = q
        .session_id
        .map(str::to_owned)
        .or_else(|| resume_uuid_from_command(q.command))?;
    find_rollout_by_uuid(&sessions, &uuid)
}

/// File mtime as epoch seconds, or `None` if unreadable. Used as the
/// "written during this pane's lifetime" signal for the claim worker.
fn file_mtime_secs(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// When a file was made, in epoch seconds. std can't tell in a musl build.
#[cfg(target_os = "linux")]
fn file_made_secs(path: &Path) -> Option<u64> {
    use rustix::fs::{AtFlags, CWD, StatxFlags, statx};
    let stat = statx(CWD, path, AtFlags::empty(), StatxFlags::BTIME).ok()?;
    let told = StatxFlags::from_bits_retain(stat.stx_mask).contains(StatxFlags::BTIME);
    u64::try_from(stat.stx_btime.tv_sec).ok().filter(|_| told)
}

#[cfg(not(target_os = "linux"))]
fn file_made_secs(path: &Path) -> Option<u64> {
    let made = std::fs::metadata(path).and_then(|m| m.created()).ok()?;
    let since = made.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

/// Extract the session uuid from a `codex resume <uuid>` command. Returns
/// `None` for a fresh `codex`, `codex resume --last`, or any non-uuid token.
/// `pub` so the pane-launch path can pin a resumed session immediately
/// ([`crate::app`]'s `codex_pin`).
pub fn resume_uuid_from_command(command: &str) -> Option<String> {
    crate::agent::codex_command::resume_selector(command)?
        .selector
        .filter(|id| crate::state::sessions::is_uuid(id))
}

/// Find the rollout whose filename embeds `uuid` (codex names files
/// `rollout-<ts>-<uuid>.jsonl`, and the uuid is unique).
pub(super) fn find_rollout_by_uuid(sessions_dir: &Path, uuid: &str) -> Option<PathBuf> {
    if !crate::state::sessions::is_uuid(uuid) {
        return None;
    }
    rollout_files(sessions_dir)
        .into_iter()
        .find(|path| uuid_from_rollout_path(path).as_deref() == Some(uuid))
}

/// The files in `home` of the conversations `wanted` holds for, each with its
/// id. It lists the whole of codex's sessions: call it off the loop.
pub fn rollouts_of(home: &Path, wanted: impl Fn(&str) -> bool) -> Vec<(String, PathBuf)> {
    let files = rollout_files(&crate::agent::codex_home::sessions(home)).into_iter();
    files
        .filter_map(|path| Some((uuid_from_rollout_path(&path)?, path)))
        .filter(|(uuid, _)| wanted(uuid))
        .collect()
}

/// A rollout's identity for session pinning (Option B): the uuid (from the
/// filename), the `session_meta` cwd, and start time. See [`scan_rollout_metas`].
#[derive(Clone, Debug)]
pub struct RolloutMeta {
    pub uuid: String,
    pub cwd: String,
    pub started_secs: u64,
    /// Last-write time. A *resumed* session appends to its original rollout
    /// with a frozen `session_meta`, so `started_secs` can predate the pane by
    /// weeks — this is the only field that shows the file is live.
    pub mtime_secs: u64,
    /// When the file was made, where its file system says: at the first prompt,
    /// which can be long after the start.
    pub made_secs: Option<u64>,
}

/// The trailing uuid of a `rollout-<ts>-<uuid>.jsonl` filename (the codex
/// timestamp itself contains hyphens, so take the last 36 chars and validate).
fn uuid_from_rollout_path(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?; // drops the `.jsonl`
    let uuid = stem.get(stem.len().checked_sub(36)?..)?;
    crate::state::sessions::is_uuid(uuid).then(|| uuid.to_string())
}

/// Snapshot every rollout's `(uuid, cwd, start)` for session pinning, but a
/// sub-agent's, which is no tab's. Heavy IO (reads each file's first line) —
/// call OFF the loop (`codex_pin`'s worker).
pub fn scan_rollout_metas(home: &Path) -> Vec<RolloutMeta> {
    let sessions_dir = crate::agent::codex_home::sessions(home);
    let mut out = Vec::new();
    for path in rollout_files(&sessions_dir) {
        let Some(uuid) = uuid_from_rollout_path(&path) else {
            continue;
        };
        let meta = read_session_meta(&path).filter(|meta| !meta.sub_agent);
        if let Some(SessionMeta {
            cwd, started_secs, ..
        }) = meta
        {
            let mtime_secs = file_mtime_secs(&path).unwrap_or(0);
            out.push(RolloutMeta {
                uuid,
                cwd,
                started_secs,
                mtime_secs,
                made_secs: file_made_secs(&path),
            });
        }
    }
    out
}

/// Enumerate `rollout-*.jsonl` files under the date-nested sessions
/// directory (`YYYY/MM/DD/`). Bounded, shallow walk — three levels.
fn rollout_files(sessions_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(years) = std::fs::read_dir(sessions_dir) else {
        return out;
    };
    for year in years.filter_map(Result::ok) {
        let Ok(months) = std::fs::read_dir(year.path()) else {
            continue;
        };
        for month in months.filter_map(Result::ok) {
            let Ok(days) = std::fs::read_dir(month.path()) else {
                continue;
            };
            for day in days.filter_map(Result::ok) {
                let Ok(files) = std::fs::read_dir(day.path()) else {
                    continue;
                };
                for file in files.filter_map(Result::ok) {
                    let path = file.path();
                    let name_ok = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("rollout-"));
                    let ext_ok = path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
                    if name_ok && ext_ok {
                        out.push(path);
                    }
                }
            }
        }
    }
    out
}

/// A rollout's first line.
struct SessionMeta {
    cwd: String,
    started_secs: u64,
    /// Whether another conversation began it (`/review`, an agent it spawned),
    /// or codex itself. A `source` spyc doesn't know is an ordinary conversation's.
    sub_agent: bool,
    /// The conversation's id, as the line gives it.
    id: Option<String>,
    /// The version of the codex that began it.
    version: Option<String>,
}

/// The version of the codex that began conversation `id` of `home`, unchecked
/// text, when that is the process that started at `started` (epoch seconds):
/// one that began as the process did, within a minute. A conversation resumed
/// since keeps the first record it had, and no later record gives a version;
/// one begun later (`/new`) may have been begun by another codex and resumed in
/// this one. Reads the disk: call it off the loop.
pub fn version_begun_with(home: &Path, id: &str, started: u64) -> Option<String> {
    /// The two clocks are read in whole seconds.
    const SKEW_SECS: u64 = 2;
    const WITHIN_SECS: u64 = 60;
    let path = find_rollout_by_uuid(&crate::agent::codex_home::sessions(home), id)?;
    let meta = read_session_meta(&path).filter(|meta| meta.id.as_deref() == Some(id))?;
    let began_with_it =
        (started..=started + SKEW_SECS + WITHIN_SECS).contains(&(meta.started_secs + SKEW_SECS));
    began_with_it.then_some(meta.version)?
}

/// Read the first line of a rollout file (the `session_meta`). `None` if the
/// file is empty, unreadable, or the first line isn't a session_meta.
fn read_session_meta(path: &Path) -> Option<SessionMeta> {
    use std::io::{BufRead, Read};
    /// Far more than the line holds, codex's instructions included.
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    let file = super::agy_transcript::open_regular_file(path)?;
    let mut first = String::new();
    std::io::BufReader::new(file.take(MAX_BYTES))
        .read_line(&mut first)
        .ok()?;
    if !first.ends_with('\n') && first.len() as u64 == MAX_BYTES {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(first.trim()).ok()?;
    if val["type"].as_str() != Some("session_meta") {
        return None;
    }
    let payload = &val["payload"];
    let cwd = payload["cwd"].as_str()?.to_string();
    let started_secs = payload["timestamp"]
        .as_str()
        .and_then(crate::state::sessions::parse_iso8601_to_epoch_secs)
        .unwrap_or(0);
    Some(SessionMeta {
        cwd,
        started_secs,
        sub_agent: ["subagent", "internal"]
            .iter()
            .any(|kind| payload["source"].get(kind).is_some()),
        id: payload["id"].as_str().map(str::to_owned),
        version: payload["cli_version"].as_str().map(str::to_owned),
    })
}

/// A line's `type` and its payload's, told from its opening bytes, which codex
/// writes in this order. `None` where it isn't written so.
fn opening_types(line: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let string = |bytes: &[u8]| bytes.iter().position(|&b| b == b'"');
    let rest = line.trim_ascii_start().strip_prefix(br#"{"timestamp":""#)?;
    let mut rest = &rest[string(rest)? + 1..];
    if let Some(numbered) = rest.strip_prefix(br#","ordinal":"#) {
        rest = &numbered[numbered.iter().position(|b| !b.is_ascii_digit())?..];
    }
    let rest = rest.strip_prefix(br#","type":""#)?;
    let (kind, rest) = rest.split_at(string(rest)?);
    let payload = rest
        .strip_prefix(br#"","payload":{"type":""#)
        .and_then(|payload| Some(&payload[..string(payload)?]));
    Some((kind, payload))
}

/// A record the view never renders, told from its opening bytes so it's passed
/// over unparsed: the wire's own copy of each message, encrypted reasoning,
/// token counts, a compaction's copy of the history. They can be most of a
/// session's bytes. One whose types aren't where codex writes them reaches the
/// parser.
fn unrendered_record(line: &[u8]) -> bool {
    match opening_types(line) {
        None | Some((b"session_meta", _) | (b"event_msg" | b"response_item", None)) => false,
        Some((b"event_msg", Some(payload))) => !matches!(
            payload,
            b"user_message" | b"agent_message" | b"item_completed"
        ),
        Some((b"response_item", Some(payload))) => !matches!(
            payload,
            b"function_call"
                | b"function_call_output"
                | b"custom_tool_call"
                | b"custom_tool_call_output"
        ),
        Some(_) => true,
    }
}

/// [`unrendered_record`] while tool calls are hidden (`t`).
fn unrendered_without_tools(line: &[u8]) -> bool {
    unrendered_record(line) || matches!(opening_types(line), Some((b"response_item", Some(_))))
}

/// Render a codex rollout into styled pager lines and hand them to `send` in
/// parts, as [`send_parts`](crate::state::transcript_parts::send_parts) does,
/// reading it and what it forked from their ends. Sends nothing when the file
/// can't be read. Agent prose is rendered through the Markdown viewer; user
/// prompts and tool lines stay plain.
///
/// A record that codex wrote twice shows once, where it was written first. One
/// written again so long after that the first copy hadn't been read when the
/// second was sent shows where it was written last.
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
    let skip = if look.show_tool_calls {
        unrendered_record
    } else {
        unrendered_without_tools
    };
    let Some(records) = HistoryFromEnd::open(path, sizes.block, skip) else {
        return;
    };
    let pages = Pages {
        look,
        session: uuid_from_rollout_path(path).unwrap_or_default(),
        shown: HashSet::new(),
    };
    transcript_parts::send_parts(records, pages, look.theme, sizes, open, send);
}

/// Codex's records as lines.
struct Pages<'a> {
    look: &'a TranscriptLook<'a>,
    /// The session of the records above those rendered so far, as well as it is
    /// known: a rollout says whose it is in its first line.
    session: String,
    /// The [`identity`] of each record rendered so far.
    shown: HashSet<u64>,
}

impl Pages<'_> {
    /// The session of what is above `records`, the newest first.
    fn session_above(&self, records: &[Record]) -> String {
        let first = records.iter().rev().find_map(|record| {
            let Record::Text(text) = record else {
                return None;
            };
            if !text.contains(r#""session_meta""#) {
                return None;
            }
            let val = serde_json::from_str::<serde_json::Value>(text).ok()?;
            (val["type"] == "session_meta").then_some(val)
        });
        first.map_or_else(
            || self.session.clone(),
            |meta| {
                let base = meta["payload"]["history_base"]["thread_id"].as_str();
                base.unwrap_or_else(|| session_id(&meta)).to_owned()
            },
        )
    }
}

impl Renderer for Pages<'_> {
    /// Only a message does: a call, its result and the other copy of each are
    /// written with none between them, so a cut there leaves both copies on one
    /// side of it.
    fn settles(&mut self, record: &Record) -> bool {
        let Record::Text(text) = record else {
            return false;
        };
        if opening_types(text.as_bytes()).is_some_and(|(kind, _)| kind != b"event_msg") {
            return false;
        }
        let mut page = Page::new(self.look, self.session.clone(), &self.shown);
        page.push(record);
        page.has_message && page.times.any_shown()
    }

    fn render(&mut self, above: Above<'_>, records: &[Record]) -> Rendered {
        let session = self.session_above(records);
        let mut page = Page::new(self.look, session.clone(), &self.shown);
        match above {
            Above::Nothing => {}
            Above::Unread => page.last_was_blank = false,
            Above::Record(record) => page.push(record),
        }
        let before = page.out.lines.len();
        page.above = std::mem::take(&mut page.seen);
        for record in records.iter().rev() {
            page.push(record);
        }
        page.out.drop_oldest(before);
        let rendered = Rendered {
            doc: page.out,
            ends_blank: page.last_was_blank,
            ..Rendered::default()
        };
        let seen = page.seen;
        self.shown.extend(seen);
        self.session = session;
        rendered
    }
}

/// The id of the session a `session_meta` record begins.
fn session_id(meta: &serde_json::Value) -> &str {
    let payload = &meta["payload"];
    let id = payload["id"].as_str();
    id.or_else(|| payload["session_id"].as_str())
        .unwrap_or_default()
}

/// What tells whether two records of a session are copies of one: their kind
/// and their id. As a hash, since a long session has hundreds of thousands.
fn identity(session: &str, kind: &RecordKind, id: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    (session, std::mem::discriminant(kind), id).hash(&mut hasher);
    hasher.finish()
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
    /// The session the next record is in.
    session: String,
    /// A prompt or a reply was among the records.
    has_message: bool,
    /// The identities of the records that were pushed, of the one above them
    /// and of those below, which show already.
    seen: HashSet<u64>,
    above: HashSet<u64>,
    below: &'a HashSet<u64>,
}

impl<'a> Page<'a> {
    fn new(look: &TranscriptLook<'a>, session: String, below: &'a HashSet<u64>) -> Self {
        let theme = look.theme;
        Self {
            theme,
            width: look.width,
            show_tool_calls: look.show_tool_calls,
            user_style: Style::default()
                .fg(theme.prompt_prefix)
                .add_modifier(Modifier::BOLD),
            tool_style: Style::default().fg(theme.take),
            // Muted but NOT Modifier::DIM: status_suffix is already a
            // comment-grey, and DIM stacked on top of it rendered the result
            // previews near-invisible on dark backgrounds (dogfood report).
            dim_style: Style::default().fg(theme.status_suffix),
            out: crate::state::TranscriptDoc::default(),
            last_was_blank: true, // suppress leading blank
            times: crate::state::transcript_times::TranscriptTimes::new(look.tz, theme),
            session,
            has_message: false,
            seen: HashSet::new(),
            above: HashSet::new(),
            below,
        }
    }

    /// One line of the file. A line that isn't a record adds nothing, nor does
    /// one cut short as it is written.
    fn push(&mut self, record: &Record) {
        let text = match record {
            Record::Text(text) => text,
            Record::TooLong(bytes) => {
                say_too_long(&mut self.out, *bytes, self.dim_style);
                self.last_was_blank = false;
                return;
            }
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
            return;
        };
        if val["type"] == "session_meta" {
            session_id(&val).clone_into(&mut self.session);
        }
        for record in codex_records::decode(&val) {
            if let Some(id) = &record.id {
                let id = identity(&self.session, &record.kind, id);
                if self.above.contains(&id) || self.below.contains(&id) || !self.seen.insert(id) {
                    continue;
                }
            }
            self.push_kind(record.kind, val["timestamp"].as_str());
        }
    }

    /// A prompt, a reply, a tool call or its result, written at `at`. A result
    /// doesn't show when.
    fn push_kind(&mut self, kind: RecordKind, at: Option<&str>) {
        let first = self.out.lines.len();
        match kind {
            RecordKind::User(msg) => {
                self.has_message = true;
                crate::state::push_transcript_prompt(
                    &mut self.out.lines,
                    &mut self.last_was_blank,
                    &msg,
                    self.user_style,
                );
            }
            RecordKind::Agent(msg) => {
                self.has_message = true;
                crate::state::push_agent_markdown(
                    &mut self.out,
                    &mut self.last_was_blank,
                    &msg,
                    self.theme,
                    self.width,
                );
            }
            RecordKind::ToolCall { name, arguments } if self.show_tool_calls => {
                let args_summary = summarize_args(&arguments);
                self.out.lines.push(Line::from(Span::styled(
                    format!("\u{2699} {name}({args_summary})"),
                    self.tool_style,
                )));
                self.last_was_blank = false;
            }
            RecordKind::ToolOutput(output) => {
                if self.show_tool_calls {
                    let first = output.lines().next().unwrap_or("");
                    let summary = crate::state::truncate_chars(first, 100);
                    self.out.lines.push(Line::from(Span::styled(
                        format!("  \u{2514} {summary}"),
                        self.dim_style,
                    )));
                    self.last_was_blank = false;
                }
                return;
            }
            RecordKind::ToolCall { .. } => {}
        }
        self.times.mark(&mut self.out, first, at);
    }
}

/// The whole of the session at `path`, as its parts add up to it.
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
    transcript_parts::joined(|send| render_parts(path, &look, &|| true, send))
}

/// Collapse a tool-call argument JSON blob to a short one-liner for
/// the transcript. Long/multiline args are truncated.
fn summarize_args(args: &str) -> String {
    let flat = args.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::state::truncate_chars(&flat, 80)
}

#[cfg(test)]
#[path = "codex_transcript_tests.rs"]
mod record_tests;

#[cfg(test)]
#[path = "codex_transcript_parts_tests.rs"]
mod parts_tests;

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
    fn summarize_args_flattens_and_truncates() {
        assert_eq!(summarize_args("{ \"a\": 1 }"), "{ \"a\": 1 }");
        let long = "x".repeat(200);
        let s = summarize_args(&long);
        assert!(s.ends_with('\u{2026}'));
        assert_eq!(s.chars().count(), 81); // 80 + ellipsis
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(crate::state::truncate_chars("hello", 10), "hello");
        assert_eq!(crate::state::truncate_chars("hello", 3), "hel\u{2026}");
    }

    #[test]
    fn render_transcript_missing_file_is_empty() {
        let lines = render_transcript(
            Path::new("/nonexistent/rollout.jsonl"),
            &Theme::default(),
            None,
            true,
        );
        assert_eq!(lines, [] as [ratatui::prelude::Line<'_>; 0]);
    }

    #[test]
    fn render_transcript_parses_user_and_agent() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("spyc-codex-test-{}.jsonl", std::process::id()));
        let content = concat!(
            r#"{"timestamp":"2026-05-27T01:20:40.151Z","type":"session_meta","payload":{"id":"x","timestamp":"2026-05-27T01:20:40.965Z","cwd":"/tmp"}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"hello codex"}}"#,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"agent_message","message":"hi there"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"cmd\":\"ls\"}"}}"#,
            "\n",
        );
        std::fs::write(&path, content).unwrap();
        let lines = render_transcript(&path, &Theme::default(), None, true);
        let flat: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(flat.iter().any(|l| l.contains("hello codex")));
        assert!(flat.iter().any(|l| l.contains("hi there")));
        assert!(flat.iter().any(|l| l.contains("shell(")));

        // show_tool_calls=false keeps the prose but drops the tool call.
        let hidden = render_transcript(&path, &Theme::default(), None, false);
        let _ = std::fs::remove_file(&path);
        let flat_hidden: Vec<String> = hidden
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(flat_hidden.iter().any(|l| l.contains("hi there")));
        assert!(
            !flat_hidden.iter().any(|l| l.contains("shell(")),
            "tool call hidden when show_tool_calls=false"
        );
    }

    const UUID: &str = "019e8b21-9e7c-7553-a118-d1cdada725fd";

    #[test]
    fn resume_uuid_parsed_only_for_a_real_uuid() {
        assert_eq!(
            resume_uuid_from_command(&format!("codex resume {UUID}")).as_deref(),
            Some(UUID)
        );
        assert_eq!(
            resume_uuid_from_command(&format!("/usr/local/bin/codex resume {UUID} --foo"))
                .as_deref(),
            Some(UUID)
        );
        assert_eq!(resume_uuid_from_command("codex resume --last"), None);
        assert_eq!(resume_uuid_from_command("codex"), None);
        assert_eq!(resume_uuid_from_command("codex resume not-a-uuid"), None);
    }

    #[test]
    fn uuid_from_rollout_path_takes_the_trailing_uuid() {
        let p = PathBuf::from(format!(
            "/x/.codex/sessions/2026/06/02/rollout-2026-06-02T21-38-16-{UUID}.jsonl"
        ));
        assert_eq!(uuid_from_rollout_path(&p).as_deref(), Some(UUID));
        // No uuid / wrong shape → None.
        assert_eq!(
            uuid_from_rollout_path(Path::new("/x/rollout-shortname.jsonl")),
            None
        );
        assert_eq!(uuid_from_rollout_path(Path::new("/x/notes.txt")), None);
    }
}
