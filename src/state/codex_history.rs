//! The history a forked codex thread inherited.
//!
//! `codex fork` doesn't copy the parent's turns into the new rollout. The
//! fork's `session_meta` carries `history_base`: the parent thread's id and the
//! byte offset in the parent's rollout where the fork branched (codex 0.158).
//! A transcript read from the fork's own file alone starts at the fork, which
//! is the history the user forked to keep.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::state::transcript_parts::{Record, Records, RecordsFromEnd};

/// How many forks back [`HistoryFromEnd`] follows. Deeper than this is a
/// cycle codex didn't write; the turns found by then still show.
const MAX_FORK_DEPTH: usize = 32;

/// The records of a rollout from its end, then each ancestor's from where its
/// child forked.
pub struct HistoryFromEnd {
    rollout: RecordsFromEnd,
    path: PathBuf,
    block_bytes: usize,
    skip: fn(&[u8]) -> bool,
    /// The rollouts read so far, which the chain doesn't come back to.
    seen: HashSet<PathBuf>,
    /// How much more is to be read before a pause once this rollout has ended.
    left: u64,
}

impl HistoryFromEnd {
    /// `None` when the rollout at `path` can't be opened. `block_bytes` and
    /// `skip` are [`RecordsFromEnd::open`]'s.
    pub fn open(path: &Path, block_bytes: usize, skip: fn(&[u8]) -> bool) -> Option<Self> {
        Some(Self {
            rollout: open_to(path, u64::MAX, block_bytes, skip)?,
            path: path.to_path_buf(),
            block_bytes,
            skip,
            seen: HashSet::from([path.to_path_buf()]),
            left: u64::MAX,
        })
    }

    /// Go on to the rollout this one forked from. False when there is none to
    /// read.
    fn go_to_parent(&mut self) -> bool {
        if self.seen.len() > MAX_FORK_DEPTH {
            return false;
        }
        let Some((parent, end)) = fork_base(&self.path) else {
            return false;
        };
        if !self.seen.insert(parent.clone()) {
            return false;
        }
        let Some(rollout) = open_to(&parent, end, self.block_bytes, self.skip) else {
            return false;
        };
        self.rollout = rollout;
        self.path = parent;
        self.pause_after(self.left);
        true
    }
}

impl Records for HistoryFromEnd {
    fn next(&mut self, open: &dyn Fn() -> bool) -> Option<Record> {
        loop {
            let record = self.rollout.next(open);
            if record.is_some() || !self.rollout.ended() || !open() || !self.go_to_parent() {
                return record;
            }
        }
    }

    fn pause_after(&mut self, bytes: u64) {
        self.left = bytes.saturating_sub(self.rollout.position());
        self.rollout.pause_after(bytes);
    }

    fn paused(&self) -> bool {
        self.rollout.paused()
    }

    fn stopped(&self) -> Option<&'static str> {
        self.rollout.stopped()
    }
}

/// The records in the first `end` bytes of the rollout at `path`.
fn open_to(
    path: &Path,
    end: u64,
    block_bytes: usize,
    skip: fn(&[u8]) -> bool,
) -> Option<RecordsFromEnd> {
    let file = std::fs::File::open(path).ok()?;
    let max_record = crate::state::MAX_TRANSCRIPT_RECORD_BYTES;
    RecordsFromEnd::of(file, end, block_bytes, max_record, skip)
}

/// The rollout `path` forked from, and the byte offset in it where the fork
/// branched, from `path`'s `session_meta.history_base`.
pub(super) fn fork_base(path: &Path) -> Option<(PathBuf, u64)> {
    let mut first = Vec::new();
    if super::read_line_capped(
        &mut std::io::BufReader::new(std::fs::File::open(path).ok()?),
        &mut first,
        super::MAX_TRANSCRIPT_LINE_BYTES,
    )
    .ok()?
        != Some(true)
    {
        return None;
    }
    let meta: serde_json::Value = serde_json::from_slice(&first).ok()?;
    if meta["type"] != "session_meta" {
        return None;
    }
    let base = &meta["payload"]["history_base"];
    let thread = base["thread_id"].as_str()?;
    let end = base["end_byte_offset"].as_u64()?;
    // Rollouts live at `<sessions>/YYYY/MM/DD/rollout-*.jsonl`.
    let sessions = crate::agent::codex_home::sessions_for_rollout(path)?;
    let parent = super::codex_transcript::find_rollout_by_uuid(sessions, thread)?;
    Some((parent, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARENT: &str = "01a0f326-77c0-7821-9646-973bfc172364";
    const FORK: &str = "01a0f367-35cc-7ad0-bef6-b4d87f0b127f";
    const GRANDCHILD: &str = "01a0f400-0000-7000-8000-000000000001";

    fn meta(id: &str, base: Option<(&str, usize)>) -> String {
        let base = base.map_or(String::new(), |(thread, end)| {
            format!(r#","history_base":{{"thread_id":"{thread}","end_byte_offset":{end}}}"#)
        });
        format!(
            r#"{{"type":"session_meta","payload":{{"id":"{id}","timestamp":"2026-09-30T17:40:22.641Z","cwd":"/tmp"{base}}}}}"#
        ) + "\n"
    }

    fn user(text: &str) -> String {
        format!(r#"{{"type":"event_msg","payload":{{"type":"user_message","message":"{text}"}}}}"#)
            + "\n"
    }

    /// Write a rollout where codex keeps it: `<sessions>/YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl`.
    fn rollout(sessions: &Path, uuid: &str, body: &str) -> PathBuf {
        let day = sessions.join("2026/09/30");
        std::fs::create_dir_all(&day).expect("create day dir");
        let path = day.join(format!("rollout-2026-09-30T13-40-22-{uuid}.jsonl"));
        std::fs::write(&path, body).expect("write rollout");
        path
    }

    /// The records of `path` and of what it forked from, the first one first.
    fn history(path: &Path) -> String {
        let mut records = HistoryFromEnd::open(path, 50, |_| false).expect("open");
        let mut lines = read_on(&mut records);
        lines.reverse();
        lines.concat()
    }

    /// The records up to the next pause, the newest first.
    fn read_on(records: &mut HistoryFromEnd) -> Vec<String> {
        std::iter::from_fn(|| match records.next(&|| true)? {
            Record::Text(text) => Some(text + "\n"),
            Record::TooLong(bytes) => panic!("{bytes} bytes"),
        })
        .collect()
    }

    /// The user prompts in `text`, in order.
    fn prompts(text: &str) -> Vec<String> {
        text.lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| v["payload"]["type"] == "user_message")
            .filter_map(|v| v["payload"]["message"].as_str().map(str::to_string))
            .collect()
    }

    #[test]
    fn a_fork_reads_its_parent_up_to_the_branch_point_first() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let before = meta(PARENT, None) + &user("inherited one") + &user("inherited two");
        rollout(
            tmp.path(),
            PARENT,
            &(before.clone() + &user("after the fork, parent only")),
        );
        let fork = rollout(
            tmp.path(),
            FORK,
            &(meta(FORK, Some((PARENT, before.len()))) + &user("the fork's own")),
        );
        let text = history(&fork);
        assert_eq!(
            prompts(&text),
            ["inherited one", "inherited two", "the fork's own"]
        );
    }

    #[test]
    fn a_fork_of_a_fork_reads_the_whole_chain() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = meta(PARENT, None) + &user("root");
        rollout(tmp.path(), PARENT, &root);
        let mid = meta(FORK, Some((PARENT, root.len()))) + &user("middle");
        rollout(tmp.path(), FORK, &mid);
        let leaf = rollout(
            tmp.path(),
            GRANDCHILD,
            &(meta(GRANDCHILD, Some((FORK, mid.len()))) + &user("leaf")),
        );
        let text = history(&leaf);
        assert_eq!(prompts(&text), ["root", "middle", "leaf"]);
    }

    #[test]
    fn a_forked_tab_s_transcript_shows_what_it_inherited() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let before = meta(PARENT, None) + &user("inherited");
        rollout(tmp.path(), PARENT, &before);
        let fork = rollout(
            tmp.path(),
            FORK,
            &(meta(FORK, Some((PARENT, before.len()))) + &user("the fork's own")),
        );
        let lines = super::super::codex_transcript::render_transcript_doc(
            &fork,
            &crate::ui::theme::Theme::default(),
            None,
            true,
            &jiff::tz::TimeZone::UTC,
        )
        .lines;
        let text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
            .collect();
        assert!(text.contains("inherited"), "{text}");
        assert!(text.contains("the fork's own"), "{text}");
    }

    #[test]
    fn an_unforked_rollout_reads_as_itself() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = rollout(tmp.path(), PARENT, &(meta(PARENT, None) + &user("only")));
        let text = history(&path);
        assert_eq!(prompts(&text), ["only"]);
    }

    #[test]
    fn current_messages_inherit_only_the_history_before_the_fork() {
        let current_user = |text: &str| {
            serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":text}]}}}).to_string() + "\n"
        };
        let directory = tempfile::tempdir().expect("temporary sessions directory");
        let before = meta(PARENT, None) + &current_user("current inherited prompt");
        rollout(
            directory.path(),
            PARENT,
            &(before.clone() + &current_user("parent after fork")),
        );
        let fork = rollout(
            directory.path(),
            FORK,
            &(meta(FORK, Some((PARENT, before.len()))) + &current_user("current child prompt")),
        );
        let lines = super::super::codex_transcript::render_transcript_doc(
            &fork,
            &crate::ui::theme::Theme::default(),
            None,
            false,
            &jiff::tz::TimeZone::UTC,
        )
        .lines;
        let text: String = lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect();
        assert!(text.contains("current inherited prompt"), "{text}");
        assert!(text.contains("current child prompt"), "{text}");
        assert!(!text.contains("parent after fork"), "{text}");
    }

    #[test]
    fn a_missing_parent_leaves_the_fork_readable() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let fork = rollout(
            tmp.path(),
            FORK,
            &(meta(FORK, Some((PARENT, 500))) + &user("the fork's own")),
        );
        let text = history(&fork);
        assert_eq!(prompts(&text), ["the fork's own"]);
    }

    #[test]
    fn a_fork_naming_itself_terminates() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let body = meta(FORK, Some((FORK, 10_000))) + &user("the fork's own");
        let fork = rollout(tmp.path(), FORK, &body);
        let text = history(&fork);
        assert_eq!(prompts(&text), ["the fork's own"]);
    }

    /// What is read before a pause is counted across the fork, and reading goes
    /// on from there.
    #[test]
    fn a_pause_falls_in_the_parent_when_the_fork_is_short() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let before = meta(PARENT, None) + &user("oldest") + &user("newest inherited");
        rollout(tmp.path(), PARENT, &before);
        let own = meta(FORK, Some((PARENT, before.len()))) + &user("the fork's own");
        let fork = rollout(tmp.path(), FORK, &own);
        let mut records = HistoryFromEnd::open(&fork, 8, |_| false).expect("open");
        // The fork's file, the parent's last line and the end of the one above.
        records.pause_after((own.len() + user("newest inherited").len() + 1) as u64);
        let mut lines = read_on(&mut records);
        lines.reverse();
        assert!(records.paused());
        assert_eq!(
            prompts(&lines.concat()),
            ["newest inherited", "the fork's own"]
        );
        records.pause_after(u64::MAX);
        let mut lines = read_on(&mut records);
        lines.reverse();
        assert!(!records.paused());
        assert_eq!(prompts(&lines.concat()), ["oldest"]);
    }

    /// A fork's own turns can be many megabytes and still have the parent's
    /// above them.
    #[test]
    fn a_long_fork_still_shows_what_it_inherited() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let noise = |n| {
            format!(
                "{{\"type\":\"turn_context\",\"n\":\"{}\"}}\n",
                "x".repeat(1000)
            )
            .repeat(n)
        };
        let before = meta(PARENT, None) + &user("inherited") + &noise(10);
        rollout(tmp.path(), PARENT, &before);
        let own = meta(FORK, Some((PARENT, before.len()))) + &noise(5000) + &user("the fork's own");
        let fork = rollout(tmp.path(), FORK, &own);
        let lines = super::super::codex_transcript::render_transcript_doc(
            &fork,
            &crate::ui::theme::Theme::default(),
            None,
            true,
            &jiff::tz::TimeZone::UTC,
        )
        .lines;
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert_eq!(text, ["❯ inherited", "", "❯ the fork's own"]);
    }
}
