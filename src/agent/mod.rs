//! Agent profile registry.
//!
//! Each AI coding agent spyc can host in the pane (claude/codex/agy/zot)
//! is described by an [`AgentProfile`] impl. The registry plus
//! [`detect`] / [`profile_for`] replace what used to be ~10
//! `match AgentKind` dispatch sites scattered across `app`, `state`,
//! and `config`. Adding an agent is a new impl + one `REGISTRY` entry —
//! no match-arm edits.
//!
//! [`AgentKind`] (in `state::sessions`) stays the *persistence* tag
//! serialized into saved sessions; profiles carry *behaviour*. The two
//! meet at [`profile_for`] (kind → profile, for restored tabs) and
//! [`detect`] (command → profile, for live panes).

pub mod agy_approval;
pub mod agy_metrics;
pub mod agy_orchestrator;
pub mod agy_statusline;
pub mod chrome;
pub mod claude_credential;
pub mod claude_home;
pub mod claude_metrics;
mod claude_profile;
pub mod claude_statusline;
pub mod codex_approval;
pub mod codex_command;
pub mod codex_home;
pub mod codex_metrics;
pub mod codex_questions;
pub mod codex_records;
pub mod codex_recovery;
pub mod detect_rules;
pub mod metrics;
pub mod resume;
pub mod status_hook;
pub mod tail;
pub mod waiting;

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::pane::Pane;
use crate::state::sessions::{AgentKind, SessionCandidate};
use crate::ui::theme::Theme;
use detect_rules::DetectionRule;

pub use claude_profile::ClaudeProfile;

/// How a restored pane re-establishes its conversation.
pub enum ResumeAction {
    /// Resume is baked into the spawned command (codex/agy/zot)
    /// or there's nothing to resume (Other).
    None,
    /// Claude: spawn fresh, then type `/resume <sid>` into stdin once
    /// the banner settles (the `--resume` CLI flag has a mount-crash
    /// regression). The event loop arms `pending_resume_send`.
    ClaudeStdin { session_id: String },
    /// Refuse an ambiguous reconstruction without launching a different command.
    Refuse { reason: String },
}

/// Reconstructed restore command for a saved tab.
pub struct RestorePlan {
    pub command: String,
    pub resume: ResumeAction,
}

/// What `^a F` makes of a tab running this agent.
pub enum ForkMode {
    /// Branch the tab's conversation: `(tab command, session id)` → the command
    /// that opens a new conversation starting from that one's history.
    Branch(fn(&str, &str) -> anyhow::Result<String>),
    /// Nothing to branch, so a fork is the same command again.
    Duplicate,
    /// The agent can resume a conversation but not branch it. Opening it twice
    /// would be two clients of one session, which is not a fork.
    Unsupported,
}

/// How an agent contributes to the on-quit exit-summary line.
pub enum ExitSummaryMode {
    /// No summary line (Other).
    None,
    /// List human-readable session names (claude).
    Names,
    /// Count tabs that captured a session id (codex / agy).
    Count,
}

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

/// Describes an agent's on-disk transcript view for `^a v`.
pub struct TranscriptSpec {
    /// Locate the transcript file for the pane (see [`TranscriptQuery`]).
    pub resolve: fn(TranscriptQuery) -> Option<PathBuf>,
    /// Render that file into pager lines, with the diagrams among them.
    /// `width` is the pager body-width hint (cells) so agent prose reflows
    /// to the scrollback pane width when rendered as Markdown; `None` falls
    /// back to the default.
    /// `show_tool_calls` keeps the agent's tool-use / tool-result lines
    /// (`t` toggles them in the scrollback) — `false` renders prose only.
    /// `tz` is the zone the times beside each message are shown in.
    pub render:
        fn(&Path, &Theme, Option<usize>, bool, &jiff::tz::TimeZone) -> crate::state::TranscriptDoc,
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

/// An agent's activity-status lifecycle hooks (the ones that call
/// `spyc --report-status <state>` so the tab dot tracks the agent's turn).
/// Returned by [`AgentProfile::status_hooks`] for the agents spyc wires
/// (claude/codex/agy); `None` for the rest. spyc installs them in the agent's
/// user configuration (`crate::wiring`).
pub struct StatusHookSupport {
    /// True if the agent re-reads its hook config live (claude reloads its
    /// settings each turn). False = config is read once at startup (codex,
    /// agy), so hooks installed after it started load on its next launch.
    pub live_reload: bool,
}

/// Per-agent behaviour. Default methods express "this agent doesn't do
/// X" — an agent without a capability simply doesn't override.
pub trait AgentProfile: Sync {
    fn kind(&self) -> AgentKind;
    fn name(&self) -> &'static str;
    fn binary(&self) -> &'static str;

    /// True if `cmd`'s program is this agent's binary, bare or
    /// path-qualified (`agy`, `/usr/local/bin/agy`), past any leading
    /// assignments (`FOO=1 agy`).
    fn matches_command(&self, cmd: &str) -> bool {
        let program = crate::shell::assignments::program_word(cmd).unwrap_or("");
        program.rsplit('/').next() == Some(self.binary())
    }

    /// SAVE: resolve `(session_id, session_name)` to persist. Default:
    /// nothing to resume. `claude_home`, here and below, is the tab's Claude
    /// Code configuration directory, where claude keeps its sessions; the
    /// other agents find their own.
    fn resolve_resume_target(
        &self,
        _pane: &Pane,
        _cwd: &Path,
        _spawn_epoch_secs: u64,
        _claimed: &HashSet<String>,
        _claude_home: Option<&Path>,
    ) -> (Option<String>, Option<String>) {
        (None, None)
    }

    /// SAVE: confirm the session id pinned to this tab
    /// ([`crate::pane::tabs::TabInfo::pinned_session_id`] — a status-hook payload,
    /// an injected `/resume`, or a claimed codex rollout) still names a real
    /// conversation, so save can prefer it over the spawn-proximity resolver.
    /// `Some((id, name))` when it checks out; `None` when it's stale or the agent
    /// has no history to check it against.
    fn validate_live_session_id(
        &self,
        _cwd: &Path,
        _id: &str,
        _claude_home: Option<&Path>,
    ) -> Option<(String, Option<String>)> {
        None
    }

    /// SAVE: strip resume flag(s) so the saved baseline restores
    /// cleanly. Default: identity.
    fn command_without_resume(&self, cmd: &str) -> String {
        cmd.to_string()
    }

    /// RESTORE: reconstruct the spawn command and how to resume.
    /// Default: spawn the saved command verbatim, nothing to resume.
    fn reconstruct_restore(
        &self,
        cmd: &str,
        _sid: Option<&str>,
        _cwd: &Path,
        _claude_home: Option<&Path>,
    ) -> RestorePlan {
        RestorePlan {
            command: cmd.to_string(),
            resume: ResumeAction::None,
        }
    }

    /// RESTORE: whether `cmd`, as saved or started fresh, gives the agent a
    /// prompt or runs it once, or spyc can't tell it doesn't, so a copy of a
    /// session still running here holds its tab. Default: any word that
    /// isn't an option ([`codex_command::gives_a_prompt`]).
    fn gives_a_prompt(&self, cmd: &str) -> bool {
        codex_command::gives_a_prompt(cmd, |_| None)
    }

    /// FORK: how `^a F` branches this agent's conversation. Default: it can't.
    fn fork_mode(&self) -> ForkMode {
        ForkMode::Unsupported
    }

    /// Status-bar short id for the active pane. Default: none.
    fn resolve_short_id(
        &self,
        _cwd: &Path,
        _spawn_epoch_secs: u64,
        _claude_home: Option<&Path>,
    ) -> Option<String> {
        None
    }

    /// Session-picker label. Default: `name:short`.
    fn picker_label(&self, short_id: &str, _session_name: Option<&str>) -> String {
        format!("{}:{short_id}", self.name())
    }

    /// On-quit exit-summary contribution. Default: none.
    fn exit_summary_mode(&self) -> ExitSummaryMode {
        ExitSummaryMode::None
    }

    /// Transcript scrollback spec, if any. Default: none.
    fn transcript(&self) -> Option<TranscriptSpec> {
        None
    }

    /// Where to read this agent's received images from, for the `^a g` gallery.
    /// Default: none — `^a g` then says so rather than showing an empty list,
    /// which would read as "you pasted nothing".
    fn transcript_images(&self) -> Option<TranscriptImageSpec> {
        None
    }

    /// The keys this agent uses to paste an image from the system clipboard.
    ///
    /// The terminal never carries image bytes — bracketed paste is text — so an
    /// agent reads the system clipboard *itself* when this key arrives. spyc
    /// sees only the keystroke, which is enough: it can read the same clipboard
    /// at the same moment and keep its own copy of what the agent just took.
    ///
    /// Default empty, and spyc never guesses: a wrong key would fire a
    /// clipboard read on a keystroke that means something else entirely (`^v`
    /// is readline's quoted-insert in a shell).
    fn image_paste_keys(&self) -> &'static [crossterm::event::KeyEvent] {
        &[]
    }

    /// Activity-status lifecycle hooks, if spyc can auto-install them for this
    /// agent (claude/codex/agy). Default: none — the dot then rides P0 output
    /// timing only (no semantic working/blocked/done self-report via hooks).
    fn status_hooks(&self) -> Option<StatusHookSupport> {
        None
    }

    /// Quiet window after which a live `Working` report yields to output timing
    /// when `Stop` never arrives (`None` for agents whose `Working` report holds
    /// across silent tool waits until its TTL backstop).
    fn working_quiet_window(&self) -> Option<std::time::Duration> {
        None
    }

    /// P1-2 scrape fallback: priority-ordered pane-text detection rules for an
    /// state the agent cannot self-report. Codex's verified command approval
    /// temporarily overrides non-blocked reports; semantic blocks retain
    /// precedence (see `app::agent_status::effective_activity`). Default:
    /// empty — no fallback beyond P0 output timing, which is correct for any
    /// agent whose prompt text isn't verified here (guessing at UI text spyc
    /// hasn't observed would be worse than no fallback).
    fn detection_rules(&self) -> &'static [DetectionRule] {
        &[]
    }

    /// How many of `lines` (a pane's recent text, oldest first) are what the
    /// agent printed, the rest being its own chrome pinned below them: input
    /// box, status line. `gf` and `J` scan only the printed part, or claude's
    /// status line (`1 CLAUDE.md | 1 MCPs`) outranks every path above it.
    /// Default: all of them.
    fn output_len(&self, lines: &[String]) -> usize {
        lines.len()
    }

    /// Which keypresses scroll this agent's own view, for an agent that does
    /// **not** speak mouse.
    ///
    /// Consulted only when [`crate::pane::Pane::wants_mouse`] is false: an agent
    /// that requested mouse reporting gets the wheel forwarded verbatim (claude),
    /// which is always better than synthesizing keys. `None` means spyc has no
    /// verified scroll key for this agent and the wheel does nothing over its
    /// pane — deliberately, because the wrong key is worse than no key here. Up
    /// in a composer usually recalls prompt history, which is the exact bug DEC
    /// 1007's wheel-to-arrows translation caused and that `[mouse] capture` was
    /// turned on to fix.
    ///
    /// Only fill this in for a binding **observed** to scroll, not one that looks
    /// plausible from a keymap file — several of these agents bind the same key to
    /// history recall in their input box.
    fn wheel_scroll(&self) -> Option<WheelScroll> {
        None
    }

    /// spyc, not the agent, owns a plain left drag over its pane, so the text
    /// being selected holds still while the agent streams (#1098); a press
    /// released where it began still reaches the agent, as a click. `false`
    /// leaves every drag with a mouse-aware child (vim, htop).
    fn spyc_selects_drags(&self) -> bool {
        true
    }

    /// Screen-scrape marker confirming this agent's OWN scrollback view is
    /// currently open — checked against [`crate::pane::Pane::visible_lines`]
    /// before deciding to auto-open it or escalate to [`Self::fast_wheel_scroll`].
    /// `None` for an agent with no such view (agy's Shift+Arrow scrolls the live
    /// content directly; there's nothing to open).
    ///
    /// A plain substring, not the `Region`/`Matcher` machinery in
    /// `detect_rules` — that module's rules are specifically about
    /// self-report-fallback semantics (`AgentActivity`), a different question
    /// ("is this agent blocked?") from this one ("is this VIEW open?").
    fn transcript_open_marker(&self) -> Option<&'static str> {
        None
    }

    /// The key that OPENS this agent's own scrollback view — sent once, only
    /// while [`Self::transcript_open_marker`] confirms it's closed. `None` when
    /// there's nothing for spyc to toggle. Not necessarily the same key that
    /// CLOSES it, though today it is (codex's `^T` is a genuine toggle).
    fn transcript_toggle_key(
        &self,
    ) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
        None
    }

    /// The keys that PAGE (rather than line-scroll) this agent's own view —
    /// substituted for [`Self::wheel_scroll`]'s keys once a sustained same-
    /// direction wheel gesture has run long enough to justify a bigger jump.
    /// `None` when unverified: an agent's own line-scroll and page keys can
    /// differ in which contexts they're safe (see `CodexProfile`'s doc), so
    /// this is a distinct, separately-verified opt-in rather than assumed from
    /// `wheel_scroll` existing.
    fn fast_wheel_scroll(&self) -> Option<WheelScroll> {
        None
    }

    /// Whether this agent's own scrollback view, if open, is confirmed at (or
    /// past) its bottom — checked before closing it on a further "scroll down"
    /// tick that has nowhere left to go. `visible_lines` is the pane's CURRENT
    /// viewport (same source `transcript_open_marker` is checked against).
    ///
    /// Default `false` — never confirmed, so spyc never closes speculatively.
    /// Each agent's "nothing more to scroll" indicator (if it has one at all)
    /// is specific enough to need its own verified reading rather than a
    /// shared "look for 100%" heuristic that might not mean the same thing
    /// elsewhere.
    fn transcript_at_bottom(&self, visible_lines: &[String]) -> bool {
        let _ = visible_lines;
        false
    }

    /// The key that CLOSES this agent's own scrollback view — distinct from
    /// [`Self::transcript_toggle_key`] (which also OPENS it): closing via a
    /// dedicated key rather than the toggle means a stale "still open" read
    /// during the close settle window sends the *same* safe key again, rather
    /// than the toggle risking a reopen. `None` when there's nothing to close.
    fn transcript_close_key(
        &self,
    ) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
        None
    }
}

/// The keys that scroll a non-mouse agent's own view one line, sent by spyc in
/// place of a wheel event it cannot forward. See
/// [`AgentProfile::wheel_scroll`] / [`AgentProfile::fast_wheel_scroll`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WheelScroll {
    pub up: (crossterm::event::KeyCode, crossterm::event::KeyModifiers),
    pub down: (crossterm::event::KeyCode, crossterm::event::KeyModifiers),
}

/// Shared helper: pick the session whose start time is closest to the
/// pane's spawn time and return its short id. Mirrors the old
/// `resolve_active_session_short_id` body.
fn closest_short_id<T: SessionCandidate>(
    candidates: Vec<T>,
    spawn_epoch_secs: u64,
) -> Option<String> {
    candidates
        .into_iter()
        .min_by_key(|c| c.started_at_secs().abs_diff(spawn_epoch_secs))
        .map(|c| crate::state::sessions::short_id(c.session_id()))
}

// ── Profiles ──────────────────────────────────────────────────────────

/// `cmd` with `--no-daemon` after its program (past any leading
/// assignments), so codex runs this session
/// itself instead of on its shared background server. That server spawns every
/// session's hooks and MCP servers with the environment of whichever codex
/// started it, which never has this pane's `SPYC_MCP_SOCK` or `SPYC_PANE_ID`.
/// Unchanged when it already says so.
pub fn codex_without_daemon(cmd: &str) -> Cow<'_, str> {
    if cmd.split_whitespace().any(|t| t == "--no-daemon") {
        return Cow::Borrowed(cmd);
    }
    let start = crate::shell::assignments::program_start(cmd);
    let end = cmd[start..]
        .find(char::is_whitespace)
        .map_or(cmd.len(), |i| start + i);
    Cow::Owned(format!("{} --no-daemon{}", &cmd[..end], &cmd[end..]))
}

/// Whether `argv` is codex's shared background server (`codex app-server …
/// --managed-daemon`). It spawns every session's hooks and MCP servers with the
/// environment of whichever codex started it, so their `SPYC_PANE_ID` names
/// that codex's tab, not their own session's.
pub fn is_codex_shared_daemon(argv: &[String]) -> bool {
    argv.iter().any(|a| a == "app-server") && argv.iter().any(|a| a == "--managed-daemon")
}

/// Whether a codex started with `argv` may run on that shared server: it does
/// unless told `--no-daemon`.
pub fn codex_may_use_daemon(argv: &[String]) -> bool {
    !argv.iter().any(|a| a == "--no-daemon")
}

pub struct CodexProfile;
impl AgentProfile for CodexProfile {
    fn output_len(&self, lines: &[String]) -> usize {
        chrome::codex_output_len(lines)
    }
    fn detection_rules(&self) -> &'static [DetectionRule] {
        codex_approval::RULES
    }
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }
    fn name(&self) -> &'static str {
        "codex"
    }
    fn binary(&self) -> &'static str {
        "codex"
    }

    /// Plain `Up` / `Down`, which scroll codex's `^T` transcript overlay — the only
    /// scrollable view it has. Its main chat view doesn't scroll at all, so this
    /// is the only surface either side can move.
    ///
    /// Safe outside the overlay, which is why it's plain arrows and not PageUp:
    /// codex binds `plain(Up)` to `editor.move_up` — move the cursor within the
    /// draft — so on an empty or single-line composer it's a no-op. History recall
    /// is on `Ctrl+R` / `Alt+Up`, so this can't reproduce the wheel-recalls-history
    /// bug that DEC 1007 caused for claude. Worst case, with a multi-line draft in
    /// progress, the draft cursor moves; nothing is submitted or lost.
    fn wheel_scroll(&self) -> Option<WheelScroll> {
        use crossterm::event::{KeyCode, KeyModifiers as M};
        Some(WheelScroll {
            up: (KeyCode::Up, M::NONE),
            down: (KeyCode::Down, M::NONE),
        })
    }

    /// Confirmed by a live pty capture: codex's `^T` transcript renders a
    /// tiled banner reading `T R A N S C R I P T` across its top row (a
    /// letter-spaced watermark, not a plain title), which does not appear
    /// anywhere in the composer/chat view. Checked as a plain substring — the
    /// banner repeats across the full row width, so even a narrow terminal
    /// shows an occurrence.
    fn transcript_open_marker(&self) -> Option<&'static str> {
        Some("T R A N S C R I P T")
    }

    /// `^T`: bound to BOTH `global.open_transcript` and, inside the pager,
    /// `pager.close_transcript` — a genuine same-key toggle, confirmed in
    /// `codex-rs/tui/src/keymap.rs`.
    fn transcript_toggle_key(
        &self,
    ) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
        use crossterm::event::{KeyCode, KeyModifiers as M};
        Some((KeyCode::Char('t'), M::CONTROL))
    }

    /// codex's own footer, visible while the transcript is open, spells out
    /// `pgup/pgdn to page` — these are the agent's OWN documented fast-scroll
    /// keys for this exact view (`pager.page_up` / `pager.page_down` in
    /// `codex-rs/tui/src/keymap.rs`), not a guess at what might work faster.
    ///
    /// Confirmed harmless outside the transcript too: a live probe typed a
    /// two-line draft, sent PageUp/PageDown four times, and the draft was
    /// still sitting there untouched — codex's `list` keymap namespace also
    /// binds PageUp/PageDown (for slash-command / picker menus), but that
    /// namespace isn't active in the plain composer, and `transcript_open_marker`
    /// gates this to the transcript specifically regardless.
    fn fast_wheel_scroll(&self) -> Option<WheelScroll> {
        use crossterm::event::{KeyCode, KeyModifiers as M};
        Some(WheelScroll {
            up: (KeyCode::PageUp, M::NONE),
            down: (KeyCode::PageDown, M::NONE),
        })
    }

    /// Confirmed against `codex-rs/tui/src/pager_overlay.rs`: `percent` is
    /// computed directly from `scroll_offset` clamped to `max_scroll`
    /// (`total_len - viewport_height`), so 100% means the view is genuinely AT
    /// its bottom, not merely close to it — a further scroll-down tick has
    /// nowhere left to go. The percentage is rendered as ` NNN% ` (both
    /// spaces literal) right-aligned on the dash-filled separator row directly
    /// above the footer hints.
    ///
    /// Anchored to that row specifically — the LAST visible line containing
    /// `─` — rather than a blind whole-screen substring search: bare "100%"
    /// could appear as ordinary transcript prose (a coding assistant's reply
    /// mentioning test coverage, say), but " 100% " embedded in a row that's
    /// otherwise almost entirely dashes is not a coincidence.
    ///
    /// Also correctly reads "unknown" (via no line matching): codex hides this
    /// indicator entirely while more history remains unloaded
    /// (`scroll_percentage_visible = !state.has_unloaded_history()`), which is
    /// exactly the case where "100%" would be misleading — there's more below
    /// what's loaded. No matching row falls through to `false` (never close),
    /// which is the same safe default this method's whole design commits to.
    fn transcript_at_bottom(&self, visible_lines: &[String]) -> bool {
        visible_lines
            .iter()
            .rev()
            .find(|l| l.contains('─'))
            .is_some_and(|l| l.contains(" 100% "))
    }

    /// `q`: codex's OWN footer hint reads "q to quit" — the dedicated close
    /// action (`pager.close`), distinct from the `^T` toggle used to open. See
    /// `AgentProfile::transcript_close_key`'s doc for why closing via a
    /// dedicated key rather than re-sending the toggle matters here.
    fn transcript_close_key(
        &self,
    ) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
        use crossterm::event::{KeyCode, KeyModifiers as M};
        Some((KeyCode::Char('q'), M::NONE))
    }
    fn resolve_resume_target(
        &self,
        pane: &Pane,
        _cwd: &Path,
        _spawn_epoch_secs: u64,
        claimed: &HashSet<String>,
        _claude_home: Option<&Path>,
    ) -> (Option<String>, Option<String>) {
        let lines = pane.recent_lines(200);
        let id = crate::state::sessions::extract_codex_resume_token(&lines)
            .filter(|tok| !claimed.contains(tok));
        (id, None)
    }
    /// Codex's pinned id is taken as-is: `codex_pin` read it out of a rollout
    /// file's *name*, so there is no separate history to check it against — the
    /// claim already was the observation. If that file has since gone,
    /// `codex resume <uuid>` fails where the user can see it, which beats
    /// `--last` silently attaching to whichever rollout in the cwd was written
    /// last (the #230 shape). Claude's pin is taken as-is too, and its restore
    /// skips a conversation with no transcript.
    fn validate_live_session_id(
        &self,
        _cwd: &Path,
        id: &str,
        _claude_home: Option<&Path>,
    ) -> Option<(String, Option<String>)> {
        Some((id.to_string(), None))
    }
    fn command_without_resume(&self, cmd: &str) -> String {
        resume::command_without_codex_resume(cmd)
    }
    fn reconstruct_restore(
        &self,
        cmd: &str,
        sid: Option<&str>,
        _cwd: &Path,
        _claude_home: Option<&Path>,
    ) -> RestorePlan {
        match codex_command::restore(cmd, sid) {
            Ok(command) => RestorePlan {
                command,
                resume: ResumeAction::None,
            },
            Err(error) => RestorePlan {
                command: cmd.to_string(),
                resume: ResumeAction::Refuse {
                    reason: format!("{error:#}"),
                },
            },
        }
    }
    /// Codex's own test: a command its restore can't rebuild, a prompt or
    /// `codex exec` among them, which that restore keeps unopened anyway.
    fn gives_a_prompt(&self, cmd: &str) -> bool {
        codex_command::baseline(cmd).is_err()
    }
    fn fork_mode(&self) -> ForkMode {
        ForkMode::Branch(resume::codex_fork_command)
    }
    fn exit_summary_mode(&self) -> ExitSummaryMode {
        ExitSummaryMode::Count
    }
    fn transcript_images(&self) -> Option<TranscriptImageSpec> {
        Some(TranscriptImageSpec {
            resolve: crate::state::codex_transcript::resolve_active_rollout,
            format: crate::state::transcript_images::Format::Codex,
        })
    }

    /// Codex's fixed image paste binding reads the native clipboard on macOS
    /// and Linux; terminal text paste cannot carry those image bytes.
    fn image_paste_keys(&self) -> &'static [crossterm::event::KeyEvent] {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        const KEYS: &[KeyEvent] = &[
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
            KeyEvent::new(
                KeyCode::Char('v'),
                KeyModifiers::CONTROL.union(KeyModifiers::ALT),
            ),
        ];
        KEYS
    }

    fn transcript(&self) -> Option<TranscriptSpec> {
        Some(TranscriptSpec {
            resolve: crate::state::codex_transcript::resolve_active_rollout,
            render: crate::state::codex_transcript::render_transcript_doc,
            config_key: None,
            default_enabled: true,
            miss_message: Some(
                "codex: session not identified or rollout unavailable in this pane's home",
            ),
        })
    }
    fn status_hooks(&self) -> Option<StatusHookSupport> {
        Some(StatusHookSupport { live_reload: false })
    }
}

/// P1-2: agy DOES have `status_hooks()`, but its event vocabulary is
/// `PreToolUse` / `PostToolUse` / `PreInvocation` / `PostInvocation` / `Stop`
/// (agy's own `agy-customizations/docs/hooks.md`) — none of which fires when
/// agy asks the *user* to approve a tool call. `PreToolUse` covers the OTHER way
/// agy waits on you, its `ask_question` tool (see `mcp::hooks`), but it can't cover
/// this one: matching every tool would put spyc in charge of agy's permissions,
/// since a `PreToolUse` handler must answer with `allow`/`deny`/`ask`. So the
/// approval prompt is read off the screen instead.
///
/// [`detect_rules::Matcher::AgyApproval`] anchors the match to where `agy`
/// draws a live approval menu at the bottom of the viewport: the dialog header
/// (`Command`, `File`, `Pending edit`, etc.), the `─` rule under it (which the
/// 1.1.11 sample below lacks), `Requesting permission for:` (or the file-edit
/// diff preview, or for 1.4.7's `MCP` and `File access` headers the target
/// right under the rule), a recognized
/// approval question (`Run this command?`, `Allow access to this file?`,
/// `Accept this file edit?`, `Do you want to proceed?`, etc.), sequential
/// numbered options from `1. Yes` to `N. No`, the `↑/↓ Navigate` hint row, and
/// the cancel footer at the bottom. Agy formats that footer from `"%s to cancel"`,
/// so the matcher accepts `<token> to cancel` rather than a literal `esc to cancel`.
/// Mentioning those phrases in ordinary output, grep results, diffs, or an
/// answered prompt above a subsequent turn does not match. `ctrl+g` over a
/// command approval opens agy's expanded permission editor, which fills the
/// screen with its `Expanded Tool Permission Editor` header and its
/// `Requested Permission (Editable):` box while the approval still waits, so it
/// matches too.
///
/// Verify a needle against a real pane (`harness_tests/agy_live.rs` captures
/// one), not the binary's string table, where a runtime-formatted string such
/// as `%s to cancel`'s output can be absent.
static AGY_DETECTION_RULES: &[DetectionRule] = &[DetectionRule {
    region: detect_rules::Region::BottomNonEmptyLines(30),
    matcher: detect_rules::Matcher::AgyApproval,
    state: crate::pane::AgentActivity::Blocked,
    visible_blocker: Some("awaiting tool-execution approval"),
    waits_on: None,
}];

pub struct AgyProfile;
impl AgentProfile for AgyProfile {
    fn kind(&self) -> AgentKind {
        AgentKind::Agy
    }
    fn name(&self) -> &'static str {
        "agy"
    }
    fn binary(&self) -> &'static str {
        "agy"
    }
    /// Only agy's exit banner, which names this pane's own conversation. There
    /// is no proximity guess: `history.jsonl` never lists a new conversation,
    /// so a guess from it could only ever be another conversation (#589).
    fn resolve_resume_target(
        &self,
        pane: &Pane,
        _cwd: &Path,
        _spawn_epoch_secs: u64,
        claimed: &HashSet<String>,
        _claude_home: Option<&Path>,
    ) -> (Option<String>, Option<String>) {
        let lines = pane.recent_lines(200);
        let id = crate::state::sessions::extract_agy_resume_token(&lines)
            .filter(|tok| !claimed.contains(tok));
        (id, None)
    }
    /// Agy's pin is taken as-is: the status hook reports it, or the tab was
    /// spawned on it with `--conversation`. Restore checks the transcript, the
    /// way claude's does.
    fn validate_live_session_id(
        &self,
        _cwd: &Path,
        id: &str,
        _claude_home: Option<&Path>,
    ) -> Option<(String, Option<String>)> {
        Some((id.to_string(), None))
    }
    fn command_without_resume(&self, cmd: &str) -> String {
        resume::command_without_agy_resume(cmd)
    }
    /// A conversation agy never wrote, or none at all, starts a fresh agy.
    /// `--continue` would resume agy's newest conversation in the workspace,
    /// which another tab may own.
    fn reconstruct_restore(
        &self,
        cmd: &str,
        sid: Option<&str>,
        cwd: &Path,
        _claude_home: Option<&Path>,
    ) -> RestorePlan {
        let base = resume::command_without_agy_resume(cmd);
        let command = match sid {
            Some(s) if crate::state::sessions::agy_jsonl_exists(cwd, s) => {
                format!("{base} --conversation {s}")
            }
            _ => base,
        };
        RestorePlan {
            command,
            resume: ResumeAction::None,
        }
    }
    fn gives_a_prompt(&self, cmd: &str) -> bool {
        use codex_command::Takes;
        codex_command::gives_a_prompt(cmd, |option| match option {
            "-p" | "--print" => Some(Takes::OneShot),
            "-m" | "--mode" | "--model" | "--conversation" => Some(Takes::Value),
            _ => None,
        })
    }
    fn resolve_short_id(
        &self,
        cwd: &Path,
        spawn_epoch_secs: u64,
        _claude_home: Option<&Path>,
    ) -> Option<String> {
        closest_short_id(
            crate::state::sessions::find_agy_sessions(cwd),
            spawn_epoch_secs,
        )
    }
    fn exit_summary_mode(&self) -> ExitSummaryMode {
        ExitSummaryMode::Count
    }
    fn transcript(&self) -> Option<TranscriptSpec> {
        Some(TranscriptSpec {
            resolve: crate::state::agy_transcript::resolve_active_jsonl,
            render: crate::state::agy_transcript::render_transcript_doc,
            config_key: Some("agy_transcript_scrollback"),
            default_enabled: true,
            miss_message: None,
        })
    }
    fn transcript_images(&self) -> Option<TranscriptImageSpec> {
        Some(TranscriptImageSpec {
            resolve: crate::state::agy_transcript::resolve_active_jsonl,
            format: crate::state::transcript_images::Format::Agy,
        })
    }
    /// Agy pastes an image from the native clipboard on `Ctrl+V` or `Alt+V`.
    fn image_paste_keys(&self) -> &'static [crossterm::event::KeyEvent] {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        const KEYS: &[KeyEvent] = &[
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::ALT),
        ];
        KEYS
    }
    fn status_hooks(&self) -> Option<StatusHookSupport> {
        // A named hook-set in `.agents/hooks.json`, read at startup → written
        // pre-spawn. Covers `working`, `done`, and `blocked` for the `ask_question`
        // tool; the tool-permission prompt has no event and comes from
        // AGY_DETECTION_RULES instead.
        //
        // `done` needs agy >= 1.1.10: before it, `Stop` sat unreachable behind
        // agy's built-in termination checks, so the hook was installed and never
        // ran. Without `Stop`, `working_quiet_window` ends a `working` report.
        Some(StatusHookSupport { live_reload: false })
    }
    /// agy redraws its spinner about every 100 ms while a turn runs, so 15 s of
    /// silence means the turn ended without `Stop`. `docs/HARNESS.md` records
    /// the probe.
    fn working_quiet_window(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(15))
    }
    fn detection_rules(&self) -> &'static [DetectionRule] {
        AGY_DETECTION_RULES
    }
    fn output_len(&self, lines: &[String]) -> usize {
        chrome::agy_output_len(lines)
    }

    /// Shift+Up / Shift+Down, verified by hand in agy's default `native terminal
    /// (inline)` rendering mode. agy discards mouse reports, so the wheel has
    /// nothing to forward to and these are the only scroll affordance it offers.
    fn wheel_scroll(&self) -> Option<WheelScroll> {
        use crossterm::event::{KeyCode, KeyModifiers as M};
        Some(WheelScroll {
            up: (KeyCode::Up, M::SHIFT),
            down: (KeyCode::Down, M::SHIFT),
        })
    }
}

/// Strip zot's resume flags so a saved baseline restores cleanly:
/// `-c`/`--continue` and `-r`/`--resume` (no-arg) plus `--session
/// <path>` / `--session=<path>` (a specific session file). Restore
/// re-decorates with `--continue`.
fn command_without_zot_resume(cmd: &str) -> String {
    let parts: Vec<&str> = cmd.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::with_capacity(parts.len());
    let mut skip_next = false;
    for p in parts {
        if skip_next {
            skip_next = false;
            continue;
        }
        match p {
            "-c" | "--continue" | "-r" | "--resume" => {}
            "--session" => skip_next = true,
            _ if p.starts_with("--session=") => {}
            _ => out.push(p),
        }
    }
    let stripped = out.join(" ");
    if stripped.is_empty() {
        "zot".to_string()
    } else {
        stripped
    }
}

pub struct ZotProfile;
impl AgentProfile for ZotProfile {
    fn kind(&self) -> AgentKind {
        AgentKind::Zot
    }
    fn name(&self) -> &'static str {
        "zot"
    }
    fn binary(&self) -> &'static str {
        "zot"
    }
    fn command_without_resume(&self, cmd: &str) -> String {
        command_without_zot_resume(cmd)
    }
    fn reconstruct_restore(
        &self,
        cmd: &str,
        _sid: Option<&str>,
        _cwd: &Path,
        _claude_home: Option<&Path>,
    ) -> RestorePlan {
        // zot sessions are files under `$ZOT_HOME/sessions/<cwd-hash>/`;
        // `--continue` resumes the most recent one for this cwd (zot's
        // own resume-latest). We don't capture a specific session path
        // at save time yet, so restore always continues-most-recent —
        // same shape as codex `resume --last` / agy `--continue`.
        RestorePlan {
            command: format!("{} --continue", command_without_zot_resume(cmd)),
            resume: ResumeAction::None,
        }
    }
    fn gives_a_prompt(&self, cmd: &str) -> bool {
        use codex_command::Takes;
        codex_command::gives_a_prompt(cmd, |option| match option {
            "-p" | "--print" => Some(Takes::OneShot),
            "--model" | "--session" => Some(Takes::Value),
            _ => None,
        })
    }
    // No transcript / short-id / save-target yet: zot's session-file
    // layout (`<cwd-hash>` scheme) and JSONL schema need a real session
    // on disk to implement faithfully. Follow-up: add `zot_transcript`
    // + flip `transcript()` to `Some`, and capture the active session
    // path for `--session`-based specific resume.
    // detection_rules: default `&[]` (P1-2 scrape fallback) — no verified
    // prompt/UI text for zot to build a rule from; add one once observed.
}

/// The no-op profile for `bash`/`vim`/anything unrecognized. Not in
/// `REGISTRY`; it's the `detect` / `profile_for` fallback, reproducing
/// `AgentKind::Other` (no resume, identity strip, no transcript).
pub struct OtherProfile;
impl AgentProfile for OtherProfile {
    fn kind(&self) -> AgentKind {
        AgentKind::Other
    }
    fn name(&self) -> &'static str {
        ""
    }
    fn binary(&self) -> &'static str {
        ""
    }
    fn matches_command(&self, _cmd: &str) -> bool {
        false
    }
    fn fork_mode(&self) -> ForkMode {
        ForkMode::Duplicate
    }
    fn spyc_selects_drags(&self) -> bool {
        false
    }
}

// ── Registry ──────────────────────────────────────────────────────────

static CLAUDE: ClaudeProfile = ClaudeProfile;
static CODEX: CodexProfile = CodexProfile;
static AGY: AgyProfile = AgyProfile;
static ZOT: ZotProfile = ZotProfile;
static OTHER: OtherProfile = OtherProfile;

/// All real agents, in detection-precedence order. Binaries don't
/// overlap, so order is not load-bearing — but keep it stable.
pub static REGISTRY: &[&dyn AgentProfile] = &[&CLAUDE, &CODEX, &AGY, &ZOT];

/// Profile for a persisted [`AgentKind`] (restored tabs, exit summary,
/// picker). Returns the no-op [`OtherProfile`] for `Other`.
pub fn profile_for(kind: AgentKind) -> &'static dyn AgentProfile {
    REGISTRY
        .iter()
        .copied()
        .find(|p| p.kind() == kind)
        .unwrap_or(&OTHER)
}

/// Profile for a live command line (detection). Returns the no-op
/// [`OtherProfile`] when nothing matches.
pub fn detect(cmd: &str) -> &'static dyn AgentProfile {
    REGISTRY
        .iter()
        .copied()
        .find(|p| p.matches_command(cmd))
        .unwrap_or(&OTHER)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flag goes straight after the program, which codex parses before a
    /// subcommand as readily as after it, and the rest is kept verbatim.
    #[test]
    fn codex_without_daemon_inserts_after_the_program() {
        assert_eq!(codex_without_daemon("codex"), "codex --no-daemon");
        assert_eq!(
            codex_without_daemon("/opt/bin/codex resume  abc"),
            "/opt/bin/codex --no-daemon resume  abc"
        );
        assert_eq!(
            codex_without_daemon("  codex -m o3"),
            "  codex --no-daemon -m o3"
        );
        assert_eq!(
            codex_without_daemon("codex --no-daemon x"),
            "codex --no-daemon x"
        );
        assert_eq!(
            codex_without_daemon("A=1 B='x y' codex -m o3"),
            "A=1 B='x y' codex --no-daemon -m o3"
        );
    }

    /// A command may open with variable assignments, as at a shell prompt: the
    /// agent is the program after them.
    #[test]
    fn an_env_prefixed_command_is_detected_as_its_agent() {
        for (cmd, kind) in [
            (
                "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1 claude",
                AgentKind::Claude,
            ),
            ("A=1 B='x y' /opt/bin/codex -m o3", AgentKind::Codex),
            ("A=1 agy", AgentKind::Agy),
            ("env A=1 claude", AgentKind::Other),
            ("claude=1 zsh", AgentKind::Other),
        ] {
            assert_eq!(detect(cmd).kind(), kind, "{cmd}");
        }
    }

    /// agy's tool-permission prompt must scrape as `Blocked` — the one way agy
    /// waits on the user that fires no hook.
    ///
    /// `detect_rules` covered the `All` matcher; nothing covered the RULE, so a
    /// needle could go stale against agy's real output and nothing would fail. The
    /// sample is transcribed from a live agy 1.1.11 pane, footer included, so it
    /// stays a check on agy's actual dialog rather than on a guess about it.
    #[test]
    fn agy_approval_prompt_scrapes_as_blocked() {
        let scan = |ls: &[&str]| {
            let owned: Vec<String> = ls.iter().copied().map(String::from).collect();
            detect_rules::scan(&owned, detect("agy").detection_rules())
        };
        assert_eq!(
            scan(&[
                "\u{25cf} Bash(uname -a) (ctrl+o to expand)",
                "Command",
                "Requesting permission for:",
                "  uname -a",
                "Do you want to proceed?",
                "> 1. Yes",
                "  2. Yes, and always allow in this conversation for commands that start with 'uname'",
                "  3. Yes, and always allow for commands that start with 'uname' (Persist to settings.json)",
                "  4. No",
                "\u{2191}/\u{2193} Navigate \u{b7} tab Amend \u{b7} ctrl+g edit/expand command",
                "esc to cancel                          Gemini 3.1 Pro \u{b7} high",
            ]),
            Some((
                crate::pane::AgentActivity::Blocked,
                Some("awaiting tool-execution approval")
            )),
            "agy's approval prompt left the dot unlit"
        );
        // Either phrase ALONE is prose an agent writes readily — a false red
        // "needs me" square is worse than no fallback.
        assert_eq!(scan(&["asking: Do you want to proceed?"]), None);
        assert_eq!(scan(&["Requesting permission for: ls"]), None);

        // agy 1.4.5's 5-option command approval menu with a wrapped command and
        // wrapped option lines pushes "Requesting permission for:" past 15
        // non-empty lines from the viewport bottom.
        assert_eq!(
            scan(&[
                "\u{25cf} run_command (Git status check)",
                "Command",
                "Requesting permission for:",
                "  git -C /Users/example/src/spyc.worktrees/feat/agy-transcript-parity",
                "  status --short --branch",
                "  --untracked-files=all",
                "Purpose:",
                "  Git status check",
                "Do you want to proceed?",
                "\u{276f} 1. Yes",
                "  2. Yes, and use Auto mode until you exit (auto-approve edits and",
                "     safe commands)",
                "  3. Yes, and always allow in this conversation for commands that",
                "     start with 'git -C",
                "     /Users/example/src/spyc.worktrees/feat/agy-transcript-parity'",
                "  4. Yes, and always allow for commands that start with 'git -C",
                "     /Users/example/src/spyc.worktrees/feat/agy-transcript-parity'",
                "     (Persist to settings.json)",
                "  5. No",
                "\u{2191}/\u{2193} Navigate \u{b7} tab Amend \u{b7} ctrl+g edit/expand command",
                "esc to cancel                          Gemini 3.1 Pro (High)",
                "~/src/spyc (main)                      sandbox: off",
            ]),
            Some((
                crate::pane::AgentActivity::Blocked,
                Some("awaiting tool-execution approval")
            )),
            "wrapped 5-option agy 1.4.5 approval prompt must still scrape as Blocked"
        );
    }

    /// Which agents claim a wheel scroll key, and what it encodes to on the wire.
    ///
    /// Asserting the BYTES, not just the `KeyCode`: the whole failure mode here is
    /// silent — a binding that encodes to something the agent ignores looks
    /// identical to no binding at all from the outside, which is how this bug
    /// reached a user in the first place.
    #[test]
    fn wheel_scroll_is_claimed_only_where_it_was_verified() {
        // agy: ignores mouse reports, scrolls on Shift+Arrow in its default
        // inline rendering mode. `\e[1;2A` / `\e[1;2B` are xterm Shift+Up/Down.
        let agy = detect("agy")
            .wheel_scroll()
            .expect("agy scrolls on Shift+Arrow");
        // Normal cursor-key mode — the bytes these bindings were verified against.
        let enc = |(code, mods)| {
            crate::pane::input::encode_key(crossterm::event::KeyEvent::new(code, mods), false)
        };
        assert_eq!(enc(agy.up), b"\x1b[1;2A");
        assert_eq!(enc(agy.down), b"\x1b[1;2B");

        // claude requests mouse reporting (?1000h/?1002h/?1003h + SGR), so the
        // wheel is forwarded verbatim and a synthesized key would be strictly
        // worse — it cannot carry coordinates.
        assert!(detect("claude").wheel_scroll().is_none());

        // codex discards mouse events outright (`map_crossterm_event` maps only
        // Key/Resize/Paste/Focus), so forwarding can never work — but plain arrows
        // scroll its `^T` transcript overlay (`tui.keymap.pager.scroll_up`), and
        // outside that overlay `plain(Up)` is `editor.move_up` (draft cursor), NOT
        // history recall. `\e[A` / `\e[B` are bare xterm Up/Down.
        let codex = detect("codex")
            .wheel_scroll()
            .expect("codex scrolls on arrows");
        assert_eq!(enc(codex.up), b"\x1b[A");
        assert_eq!(enc(codex.down), b"\x1b[B");

        // A plain process is not an agent: its scrollback belongs to spyc.
        assert!(detect("bash -lc 'make'").wheel_scroll().is_none());
    }

    /// codex's toggleable `^T` view — the marker, the toggle, and the fast key —
    /// measured against a live pty capture, not assumed.
    #[test]
    fn codex_transcript_view_is_fully_specified() {
        let enc = |(code, mods)| {
            crate::pane::input::encode_key(crossterm::event::KeyEvent::new(code, mods), false)
        };
        let codex = detect("codex");

        // The tiled banner a live capture showed across row 0 of the open `^T`
        // view. Doesn't appear anywhere in the composer/chat view.
        assert_eq!(codex.transcript_open_marker(), Some("T R A N S C R I P T"));

        // ^T: bound to BOTH global.open_transcript and pager.close_transcript in
        // codex's own keymap.rs — a genuine same-key toggle.
        let (code, mods) = codex.transcript_toggle_key().expect("codex has a toggle");
        assert_eq!(enc((code, mods)), b"\x14"); // Ctrl+T

        // codex's own footer, visible only while `^T` is open, spells out
        // "pgup/pgdn to page" — its own documented fast-scroll keys for this view.
        let fast = codex.fast_wheel_scroll().expect("codex has a fast scroll");
        assert_eq!(enc(fast.up), b"\x1b[5~"); // PageUp
        assert_eq!(enc(fast.down), b"\x1b[6~"); // PageDown

        // agy has no dedicated toggleable view — its Shift+Arrow scrolls the live
        // content directly, with nothing to open or page through.
        let agy = detect("agy");
        assert!(agy.transcript_open_marker().is_none());
        assert!(agy.transcript_toggle_key().is_none());
        assert!(agy.fast_wheel_scroll().is_none());
        assert!(agy.transcript_close_key().is_none());
        assert!(!agy.transcript_at_bottom(&["100%".to_string()]));
    }

    /// `transcript_at_bottom`: anchored to the dash-filled separator row, not a
    /// blind whole-screen search — measured against `pager_overlay.rs`'s
    /// literal `format!(" {percent}% ")`.
    #[test]
    fn codex_at_bottom_is_anchored_to_the_separator_row() {
        let codex = detect("codex");

        let open_at_bottom = vec![
            "some reply text".to_string(),
            "─────────────────────────────────────────── 100% ─".to_string(),
            " ↑/↓ to scroll   pgup/pgdn to page   home/end to jump".to_string(),
            " q to quit   esc to edit prev".to_string(),
        ];
        assert!(codex.transcript_at_bottom(&open_at_bottom));

        let open_not_at_bottom = vec![
            "some reply text".to_string(),
            "─────────────────────────────────────────────── 42% ─".to_string(),
            " ↑/↓ to scroll   pgup/pgdn to page   home/end to jump".to_string(),
            " q to quit   esc to edit prev".to_string(),
        ];
        assert!(!codex.transcript_at_bottom(&open_not_at_bottom));

        // codex hides the indicator entirely while more history is unloaded —
        // no matching row must read as "unknown", never as "at bottom".
        let indicator_hidden = vec![
            "some reply text".to_string(),
            "───────────────────────────────────────────────────".to_string(),
            " ↑/↓ to scroll   pgup/pgdn to page   home/end to jump".to_string(),
        ];
        assert!(!codex.transcript_at_bottom(&indicator_hidden));

        // Ordinary transcript prose that happens to mention a percentage must
        // NOT be mistaken for the indicator — it isn't on a dash-filled row.
        let prose_mentions_percent = vec![
            "test coverage is now 100% across the module".to_string(),
            "─────────────────────────────────────────────── 42% ─".to_string(),
        ];
        assert!(!codex.transcript_at_bottom(&prose_mentions_percent));

        assert_eq!(
            codex.transcript_close_key().unwrap().0,
            crossterm::event::KeyCode::Char('q')
        );
    }

    #[test]
    fn detects_known_agents_and_other() {
        assert_eq!(detect("claude").kind(), AgentKind::Claude);
        assert_eq!(
            detect("/usr/local/bin/codex resume").kind(),
            AgentKind::Codex
        );
        assert_eq!(detect("agy --continue").kind(), AgentKind::Agy);
        assert_eq!(detect("zot").kind(), AgentKind::Zot);
        assert_eq!(detect("/opt/bin/zot -c").kind(), AgentKind::Zot);
        assert_eq!(detect("bash -lc 'make'").kind(), AgentKind::Other);
        assert_eq!(detect("").kind(), AgentKind::Other);
    }

    /// claude / codex / agy have status hooks; only claude live-reloads
    /// (codex/agy read config at startup).
    #[test]
    fn status_hook_support_per_agent() {
        let claude = ClaudeProfile
            .status_hooks()
            .expect("claude has status hooks");
        assert!(claude.live_reload, "claude reloads settings.json live");

        let codex = CodexProfile.status_hooks().expect("codex has status hooks");
        assert!(!codex.live_reload, "codex reads config once at startup");

        let agy = AgyProfile.status_hooks().expect("agy has status hooks");
        assert!(!agy.live_reload, "agy reads config at startup");

        assert!(ZotProfile.status_hooks().is_none());
        assert!(OtherProfile.status_hooks().is_none());
    }

    #[test]
    fn zot_strips_resume_flags() {
        assert_eq!(command_without_zot_resume("zot -c"), "zot");
        assert_eq!(command_without_zot_resume("zot --continue"), "zot");
        assert_eq!(command_without_zot_resume("zot -r"), "zot");
        assert_eq!(command_without_zot_resume("zot --resume"), "zot");
        assert_eq!(
            command_without_zot_resume("zot --session /tmp/a/s.jsonl"),
            "zot"
        );
        assert_eq!(
            command_without_zot_resume("zot --session=/tmp/s.jsonl"),
            "zot"
        );
        assert_eq!(command_without_zot_resume(""), "zot");
    }

    /// #2009: zot's line is read as the shell reads it.
    #[test]
    fn zot_strips_what_the_shell_reads_as_a_resume() {
        let wrong: Vec<String> = [
            ("zot \"what does -r  do\"", "zot \"what does -r  do\""),
            ("zot --session 'a b.jsonl' --model x", "zot --model x"),
            ("zot '--session=a b.jsonl'", "zot"),
            ("zot --resume=true --continue=true", "zot"),
            ("zot --model -c", "zot --model -c"),
            ("zot --model x \\\n  -c", "zot --model x"),
        ]
        .iter()
        .filter(|(cmd, want)| command_without_zot_resume(cmd) != *want)
        .map(|(cmd, _)| format!("{cmd} => {}", command_without_zot_resume(cmd)))
        .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn zot_strip_preserves_unrelated_flags() {
        assert_eq!(
            command_without_zot_resume("zot --model gpt-5 --continue"),
            "zot --model gpt-5"
        );
    }

    #[test]
    fn zot_restore_continues_most_recent() {
        let plan = ZotProfile.reconstruct_restore(
            "zot --session /tmp/x.jsonl",
            None,
            Path::new("/tmp"),
            None,
        );
        assert_eq!(plan.command, "zot --continue");
        assert!(matches!(plan.resume, ResumeAction::None));
    }

    // ── reconstruct_restore per agent (session restore) ───────────────

    /// Claude spawns fresh (strips any baked `--resume`) and arms the
    /// `/resume <sid>` stdin dance when a session id is present.
    #[test]
    fn claude_restore_strips_resume_and_arms_stdin() {
        let cwd = Path::new("/tmp");
        let with_sid = ClaudeProfile.reconstruct_restore(
            "claude --resume old-sid",
            Some("new-sid"),
            cwd,
            None,
        );
        assert_eq!(with_sid.command, "claude");
        assert!(matches!(
            with_sid.resume,
            ResumeAction::ClaudeStdin { session_id } if session_id == "new-sid"
        ));

        let fresh = ClaudeProfile.reconstruct_restore("claude", None, cwd, None);
        assert_eq!(fresh.command, "claude");
        assert!(matches!(fresh.resume, ResumeAction::None));
    }

    /// A saved claude conversation id names a transcript claude may never have
    /// written: the tab was saved before its first message. Typing `/resume`
    /// for it gets "No conversation found"; there is nothing to resume, so
    /// claude starts fresh.
    #[test]
    fn restoring_a_claude_conversation_that_was_never_written_starts_fresh() {
        const SID: &str = "11111111-1111-4111-8111-111111111111";
        let tmp = tempfile::tempdir().unwrap();
        let plan = ClaudeProfile.reconstruct_restore(
            "claude",
            Some(SID),
            Path::new("/tmp/p"),
            Some(tmp.path()),
        );
        assert_eq!(plan.command, "claude");
        assert!(matches!(plan.resume, ResumeAction::None));
    }

    /// The other side: a written conversation is resumed.
    #[test]
    fn restoring_a_written_claude_conversation_resumes_it() {
        const SID: &str = "11111111-1111-4111-8111-111111111111";
        let tmp = tempfile::tempdir().unwrap();
        let cwd = Path::new("/tmp/p");
        let project = tmp
            .path()
            .join("projects")
            .join(crate::state::sessions::project_slug(cwd));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{SID}.jsonl")), "{}\n").unwrap();
        let plan = ClaudeProfile.reconstruct_restore("claude", Some(SID), cwd, Some(tmp.path()));
        assert!(matches!(
            plan.resume,
            ResumeAction::ClaudeStdin { session_id } if session_id == SID
        ));
    }

    /// Codex bakes resume into the command: `resume <UUID>` with an id,
    /// `resume --last` without one.
    #[test]
    fn codex_restore_bakes_resume_into_command() {
        let cwd = Path::new("/tmp");
        let with_sid = CodexProfile.reconstruct_restore("codex", Some("UUID-123"), cwd, None);
        assert_eq!(with_sid.command, "codex resume UUID-123");
        assert!(matches!(with_sid.resume, ResumeAction::None));

        // A stale baked `resume <old>` is stripped before re-baking.
        let none = CodexProfile.reconstruct_restore("codex resume old-uuid", None, cwd, None);
        assert_eq!(none.command, "codex resume --last");
    }

    #[test]
    fn codex_restore_preserves_options_after_the_old_selector() {
        let command = r#"codex -m old resume OLD --profile team --sandbox read-only -a never -c 'model="new model"' --add-dir "$HOME/shared dir""#;
        let saved = CodexProfile.command_without_resume(command);
        let expected = r#"codex -m old --profile team --sandbox read-only -a never -c 'model="new model"' --add-dir "$HOME/shared dir""#;
        assert_eq!(saved, expected);
        let restored =
            CodexProfile.reconstruct_restore(&saved, Some("CURRENT"), Path::new("/tmp"), None);
        assert_eq!(restored.command, format!("{expected} resume CURRENT"));
    }

    /// The shared server as it runs (`app-server … --managed-daemon`) is the
    /// daemon; an app-server another app hosts, and a plain codex, are not.
    #[test]
    fn codex_shared_daemon_is_known_by_its_argv() {
        let argv = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert!(is_codex_shared_daemon(&argv(
            "/x/releases/0.162.1/bin/codex app-server --listen unix:// --analytics-default-enabled --managed-daemon"
        )));
        assert!(!is_codex_shared_daemon(&argv(
            "/Applications/ChatGPT.app/codex app-server --analytics-default-enabled"
        )));
        assert!(!is_codex_shared_daemon(&argv("codex --no-daemon")));
        assert!(codex_may_use_daemon(&argv("codex -m o3")));
        assert!(!codex_may_use_daemon(&argv("codex --no-daemon -m o3")));
    }

    fn saved(
        command: &str,
        kind: &str,
        hint: Option<&str>,
        sid: Option<&str>,
    ) -> crate::state::sessions::SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": command, "label": "t", "cwd": "/tmp/p",
            "agent_kind": kind, "agent_session_id": sid, "agent_hint": hint,
            "codex_home": "/tmp/codex-home",
        }))
        .unwrap()
    }

    /// A fresh start drops any resume an older save kept in the command, and
    /// relaunches a wrapper (#610) as written.
    #[test]
    fn a_fresh_command_drops_a_saved_resume_but_not_a_wrappers() {
        let fresh = |command, kind, hint| resume::fresh_command(&saved(command, kind, hint, None));
        assert_eq!(fresh("codex resume --last", "codex", None), "codex");
        assert_eq!(fresh("claude --continue", "claude", None), "claude");
        assert_eq!(
            fresh("my-codex --continue", "codex", Some("codex")),
            "my-codex --continue"
        );
    }

    /// A wrapper (#610) restores exactly as written: nothing appended. Claude
    /// still resumes its conversation, which it does by typing, not by a flag.
    #[test]
    fn a_wrapper_restores_verbatim_and_only_claude_resumes() {
        const SID: &str = "11111111-1111-4111-8111-111111111111";
        let tmp = tempfile::tempdir().unwrap();
        let cwd = Path::new("/tmp/p");
        let project = tmp
            .path()
            .join("projects")
            .join(crate::state::sessions::project_slug(cwd));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{SID}.jsonl")), "{}\n").unwrap();
        let plan = resume::reconstruct_saved_tab(
            &saved("./claude-dev.sh -c", "claude", Some("claude"), Some(SID)),
            cwd,
            Some(tmp.path()),
        );
        assert_eq!(plan.command, "./claude-dev.sh -c");
        assert!(
            matches!(plan.resume, ResumeAction::ClaudeStdin { ref session_id } if session_id == SID)
        );

        let plan = resume::reconstruct_saved_tab(
            &saved("npx @openai/codex", "codex", Some("codex"), Some(SID)),
            cwd,
            Some(tmp.path()),
        );
        assert_eq!(plan.command, "npx @openai/codex");
        assert!(matches!(plan.resume, ResumeAction::None));
    }

    /// A hint that names the command's own agent changes nothing: the command
    /// is spyc's to rebuild, as it is without the hint.
    #[test]
    fn a_hint_matching_the_command_restores_as_before() {
        const SID: &str = "11111111-1111-4111-8111-111111111111";
        let plan = resume::reconstruct_saved_tab(
            &saved("codex -m o3", "codex", Some("codex"), Some(SID)),
            Path::new("/tmp/p"),
            None,
        );
        assert_eq!(plan.command, format!("codex -m o3 resume {SID}"));
    }

    /// Agy: `--conversation <sid>` for a conversation agy wrote. One it never
    /// wrote, or no id at all, starts fresh: `--continue` would resume the
    /// workspace's newest conversation, which another tab may own (#589).
    #[test]
    fn agy_restore_resumes_only_a_written_conversation() {
        const SID: &str = "11111111-1111-4111-8111-111111111111";
        let home = tempfile::tempdir().unwrap();
        let cwd = Path::new("/tmp");
        crate::state::sessions::with_agy_home(home.path(), || {
            let restore = |sid| {
                AgyProfile
                    .reconstruct_restore("agy -m x", sid, cwd, None)
                    .command
            };
            assert_eq!(restore(Some(SID)), "agy -m x", "never written");
            assert_eq!(restore(None), "agy -m x", "no id");

            let transcript = crate::state::sessions::agy_transcript_path(home.path(), SID);
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(&transcript, "{}\n").unwrap();
            assert_eq!(restore(Some(SID)), format!("agy -m x --conversation {SID}"));
        });
    }

    /// Other (bash/vim/make): the saved command runs verbatim and any
    /// stray session id is ignored — no resume, no panic.
    #[test]
    fn other_restore_runs_verbatim_ignoring_sid() {
        let cwd = Path::new("/tmp");
        let plan = OtherProfile.reconstruct_restore("bash -lc 'make'", Some("ignored"), cwd, None);
        assert_eq!(plan.command, "bash -lc 'make'");
        assert!(matches!(plan.resume, ResumeAction::None));
    }

    // ── fork_mode per agent (`^a F`) ───────────────────────────────────

    fn branch(profile: &dyn AgentProfile, cmd: &str, sid: &str) -> Option<String> {
        match profile.fork_mode() {
            ForkMode::Branch(fork) => fork(cmd, sid).ok(),
            ForkMode::Duplicate | ForkMode::Unsupported => None,
        }
    }

    /// Claude and codex each branch into a NEW session id that starts from the
    /// old one's history, so a fork never leaves two tabs on one conversation.
    #[test]
    fn claude_and_codex_fork_into_a_new_conversation() {
        assert_eq!(
            branch(&ClaudeProfile, "claude --model opus", "SID").as_deref(),
            Some("claude --model opus --resume SID --fork-session")
        );
        // A tab that was itself resumed or forked branches from the id it is
        // running now, not the one on its command line.
        assert_eq!(
            branch(&ClaudeProfile, "claude --resume OLD --fork-session", "SID").as_deref(),
            Some("claude --resume SID --fork-session")
        );
        assert_eq!(
            branch(&CodexProfile, "codex --model o3", "SID").as_deref(),
            Some("codex --model o3 fork SID")
        );
        assert_eq!(
            branch(&CodexProfile, "codex resume OLD", "SID").as_deref(),
            Some("codex fork SID")
        );
        assert_eq!(
            branch(&CodexProfile, "codex fork OLD", "SID").as_deref(),
            Some("codex fork SID")
        );
    }

    /// agy and zot can resume a conversation but not branch one, and opening it
    /// twice would be two clients of one session, not a fork. A non-agent tab
    /// has no conversation, so its fork is a copy.
    #[test]
    fn agents_without_a_branch_refuse_and_other_tabs_duplicate() {
        assert!(matches!(AgyProfile.fork_mode(), ForkMode::Unsupported));
        assert!(matches!(ZotProfile.fork_mode(), ForkMode::Unsupported));
        assert!(matches!(OtherProfile.fork_mode(), ForkMode::Duplicate));
    }

    /// A forked tab saves as its own conversation: the fork flags are stripped,
    /// so restore resumes the fork's id instead of branching from the parent
    /// again.
    #[test]
    fn a_forked_tab_restores_its_own_conversation() {
        let cwd = Path::new("/tmp");
        assert_eq!(
            ClaudeProfile
                .command_without_resume("claude --model opus --resume PARENT --fork-session"),
            "claude --model opus"
        );
        let saved = CodexProfile.command_without_resume("codex --model o3 fork PARENT");
        assert_eq!(saved, "codex --model o3");
        assert_eq!(
            CodexProfile
                .reconstruct_restore(&saved, Some("FORK"), cwd, None)
                .command,
            "codex --model o3 resume FORK"
        );
    }

    /// A codex fork's command names its PARENT's uuid. Launch pinning must not
    /// take it for the tab's own session, or `^a v` and the next save would both
    /// point the fork at the conversation it branched from.
    #[test]
    fn a_codex_fork_is_not_pinned_to_its_parent() {
        let parent = "019e8b21-9e7c-7553-a118-d1cdada725fd";
        let cmd = branch(&CodexProfile, "codex", parent).expect("codex branches");
        assert_eq!(
            crate::state::codex_transcript::resume_uuid_from_command(&cmd),
            None
        );
        assert!(!crate::state::codex_transcript::is_resume_without_id(&cmd));
    }

    // ── kind → profile dispatch (restore-time) ────────────────────────
    // `detect` (command → profile) is covered above; these pin the OTHER
    // direction, `profile_for` (persisted AgentKind → behaviour), which the
    // restore loop uses to choose each tab's resume strategy.

    /// Every registered agent's kind round-trips through `profile_for`:
    /// the persisted tag resolves back to the profile that owns it.
    /// Catches a REGISTRY entry whose `kind()` is wrong, or a missing one.
    #[test]
    fn profile_for_round_trips_every_registered_kind() {
        for &p in REGISTRY {
            let back = profile_for(p.kind());
            assert_eq!(back.kind(), p.kind());
            assert_eq!(
                back.binary(),
                p.binary(),
                "kind {:?} routed to the wrong profile",
                p.kind()
            );
        }
    }

    /// All five real kinds resolve to a matching profile, and the
    /// un-registered `Other` falls back to the no-op profile (identity
    /// restore, no panic).
    #[test]
    fn profile_for_resolves_all_kinds_including_other() {
        for k in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Agy,
            AgentKind::Zot,
        ] {
            assert_eq!(profile_for(k).kind(), k);
        }
        assert_eq!(profile_for(AgentKind::Other).kind(), AgentKind::Other);
        let plan = profile_for(AgentKind::Other).reconstruct_restore(
            "vim",
            Some("x"),
            Path::new("/tmp"),
            None,
        );
        assert_eq!(plan.command, "vim");
        assert!(matches!(plan.resume, ResumeAction::None));
    }

    /// Back-compat end-to-end (no PTY): a pre-1.41.6 Claude tab — saved
    /// with `claude_session_id` and no `agent_kind` (so `agent_kind ==
    /// Other`) — must still route to the Claude resume path. This is the
    /// `effective_kind → profile_for → reconstruct_restore` chain the
    /// restore loop runs for each tab.
    #[test]
    fn legacy_claude_tab_resumes_via_effective_kind() {
        let tab = crate::state::sessions::SavedTab {
            command: "claude".into(),
            label: "claude".into(),
            cwd: "/tmp".into(),
            agent_kind: AgentKind::Other, // legacy save: field absent → Other
            agent_session_id: Some("sid-legacy".into()),
            agent_session_name: Some("OLD".into()),
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: String::new(),
            agent_hint: None,
            unopened: false,
            jar_socket: None,
            live: None,
            jar_process: None,
            jar_program: None,
            program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
            copy_of: None,
            built_by_spyc: false,
        };
        // `effective_kind` upgrades the legacy Other → Claude.
        assert_eq!(tab.effective_kind(), AgentKind::Claude);
        let plan = profile_for(tab.effective_kind()).reconstruct_restore(
            &tab.command,
            tab.agent_session_id.as_deref(),
            Path::new("/tmp"),
            None,
        );
        assert_eq!(plan.command, "claude");
        assert!(matches!(
            plan.resume,
            ResumeAction::ClaudeStdin { session_id } if session_id == "sid-legacy"
        ));
    }

    /// A legacy tab with no session id stays a fresh, verbatim spawn
    /// (`effective_kind == Other` → no resume) — never a panic.
    #[test]
    fn legacy_tab_without_sid_is_a_fresh_spawn() {
        let tab = crate::state::sessions::SavedTab {
            command: "claude".into(),
            label: "claude".into(),
            cwd: "/tmp".into(),
            agent_kind: AgentKind::Other,
            agent_session_id: None,
            agent_session_name: None,
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: String::new(),
            agent_hint: None,
            unopened: false,
            jar_socket: None,
            live: None,
            jar_process: None,
            jar_program: None,
            program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
            copy_of: None,
            built_by_spyc: false,
        };
        assert_eq!(tab.effective_kind(), AgentKind::Other);
        let plan = profile_for(tab.effective_kind()).reconstruct_restore(
            &tab.command,
            None,
            Path::new("/tmp"),
            None,
        );
        assert_eq!(plan.command, "claude");
        assert!(matches!(plan.resume, ResumeAction::None));
    }
}
