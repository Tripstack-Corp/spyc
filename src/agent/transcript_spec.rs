//! What spyc is told of an agent's transcripts: how to find a tab's file, to lay
//! it out and to read the last answer and the images in it.

use std::path::{Path, PathBuf};

use crate::state::transcript_parts::{TranscriptLook, TranscriptPart};

/// Everything a resolver needs to find the transcript file belonging to a
/// *specific* live pane. Passed to [`TranscriptSpec::resolve`]. `command` lets
/// a resolver use an explicit session id baked into the spawn command (codex's
/// `resume <uuid>`) for an exact match; resolvers that don't need it ignore it.
#[derive(Clone, Copy)]
pub struct TranscriptQuery<'a> {
    /// The pane's working directory.
    pub cwd: &'a Path,
    /// When the pane's subprocess was spawned (epoch seconds).
    pub spawn_epoch_secs: u64,
    /// The command the pane was spawned with (e.g. `codex resume <uuid>`).
    pub command: &'a str,
    /// The session id pinned to this pane at spawn (codex — Option B), if
    /// resolved. The strongest signal: an exact match on the session's rollout.
    /// `None` until pinned (or for agents that don't pin).
    pub session_id: Option<&'a str>,
    /// Codex home captured from this pane's launch environment, never the
    /// current spyc environment. Other agents ignore this field.
    pub codex_home: Option<&'a Path>,
    /// The tab's Claude Code configuration directory, where claude files its
    /// transcripts. Other agents ignore this field.
    pub claude_home: Option<&'a Path>,
}

/// How a transcript file becomes the view's lines, on a worker: the file, how it
/// is to look, whether the view is still there, and where each part goes, from
/// the newest messages back. It ends early once the view is gone.
pub type RenderParts =
    fn(&Path, &TranscriptLook<'_>, &dyn Fn() -> bool, &mut dyn FnMut(TranscriptPart));

/// The conversation an agent's process has now, by the record of it in the
/// agent's home: that home, the process's number and the epoch second it began
/// at or after.
pub type RunningSession = fn(&Path, u32, u64) -> Option<String>;

/// Describes an agent's on-disk transcript, for `^a v` and `:copy-answer`.
#[derive(Debug)]
pub struct TranscriptSpec {
    /// Locate the transcript file for the pane (see [`TranscriptQuery`]).
    pub resolve: fn(TranscriptQuery) -> Option<PathBuf>,
    /// The file of the pane's own conversation, never a guess: `None` where the
    /// agent hasn't named it, or it has no file yet. For what leaves the tab,
    /// where another conversation's words would pass for this one's.
    pub known: fn(TranscriptQuery) -> Option<PathBuf>,
    /// `None` for an agent that keeps no record of its process.
    pub running_session: Option<RunningSession>,
    /// Render that file into pager lines, with the diagrams among them.
    pub render: RenderParts,
    /// The last answer in that file, for `:copy-answer`.
    pub last_answer: fn(&Path) -> crate::state::last_answer::Found,
    /// Config key gating the view; `None` = always-on (codex).
    pub config_key: Option<&'static str>,
    /// Default when the config key is unset.
    pub default_enabled: bool,
    /// Flash text when no transcript is found. Either way `^a v` flashes and
    /// closes back to the pane (`pane_scroll`'s `TranscriptStream`): `Some(msg)`
    /// uses `msg`, `None` uses a generic "`<agent>`: no transcript found for this
    /// session". There is no fall-through to terminal capture — that only
    /// runs when the agent has no transcript spec at all, or the view is disabled.
    pub miss_message: Option<&'static str>,
}

impl TranscriptSpec {
    /// What is said when no transcript of `agent`'s is found for the tab.
    pub fn none_found(&self, agent: &str) -> String {
        self.miss_message.map_or_else(
            || format!("{agent}: no transcript found for this session"),
            str::to_string,
        )
    }
}

/// How to find the images an agent received, for the `^a g` gallery.
///
/// Deliberately separate from [`TranscriptSpec`] rather than a field on it: the
/// `^a v` scrollback view is opt-in per agent (`config_key`), and the gallery
/// must not inherit that gate — reading the images is useful whether or not the
/// user wants the structured conversation replacing terminal capture.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptImageSpec {
    /// Locate the transcript file for the pane (same contract as
    /// [`TranscriptSpec::resolve`], and in practice the same function).
    pub resolve: fn(TranscriptQuery) -> Option<PathBuf>,
    pub format: crate::state::transcript_images::Format,
}
