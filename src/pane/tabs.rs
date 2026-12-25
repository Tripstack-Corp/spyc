//! Multi-tab management for the lower pane.
//!
//! `PaneTabs` wraps a `Vec<TabEntry>` and an active-tab index, keeping
//! all tab lifecycle logic out of `App`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use super::{Closes, Pane};

mod agent;
mod given;
mod label;
mod program_status;
mod report;
mod resume;
mod running;
pub use given::AsGiven;
pub use label::TabLabel;
pub use program_status::ProgramRecords;
pub use report::{Away, ReportedStatus, RetiredReason};
pub use resume::{PendingResumeSend, resume_still_unsubmitted};
pub use running::RunningAgent;

/// Activity state of a tab's process, shown as a coloured dot per **agent** tab
/// in the divider (`App::settle_agent_activity`).
///
/// Two sources feed it (`docs/archive/AGENT_AWARENESS_PLAN.md`): the coarse
/// *output-timing* signal (`Working` while output flows, else `Idle`), and the
/// *semantic self-report* over the `report_status` MCP tool, which a
/// cooperative agent uses to assert `Working` (even through a silent thinking
/// pause), `Blocked` (waiting on the user — the founding "which agent needs me"
/// signal), `Done`, or `Waiting`. A live report wins over timing (see
/// [`ReportedStatus`]); when none is active, timing drives Working/Idle.
/// `Unknown` is a non-agent tab or one with no signal yet — no dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AgentActivity {
    /// Doing something — output flowing, or a `working` self-report.
    Working,
    /// Quiet (timing), or an `idle` self-report.
    Idle,
    /// Waiting on the user (a `blocked` self-report) — "needs me". Semantic only.
    Blocked,
    /// Finished a turn (a `done` self-report). Semantic only.
    Done,
    /// Failed: a program reported `error` (OSC 7501, #927). Kept, like
    /// `Blocked`, until the user answers the tab. Semantic only.
    Error,
    /// Neither the user's turn nor finished: the agent ended its turn while
    /// background work it started is still running, and resumes by itself when
    /// that work wakes it (a `waiting` report). Semantic only; precedence in
    /// `agent::waiting`.
    Waiting,
    /// Not an agent tab, or no signal yet. Renders no dot.
    #[default]
    Unknown,
}

impl AgentActivity {
    /// The state's name in `report_status`, the diagnostics and the Lua
    /// `agent_status` event.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Error => "error",
            Self::Waiting => "waiting",
            Self::Unknown => "unknown",
        }
    }

    /// The state a `report_status` name asks for; `unknown` is not reportable.
    pub fn reportable(name: &str) -> Option<Self> {
        [
            Self::Working,
            Self::Idle,
            Self::Blocked,
            Self::Done,
            Self::Waiting,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }
}

/// The environment a tab's program starts with beside spyc's own (#1848).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StartEnv {
    /// Its project's `:setenv` variables, run through the project's `$SHELL`.
    #[default]
    Project,
    /// What a copy of a session saved elsewhere started by itself, and its
    /// restarts: this machine's `$SHELL`, empty when unset, runs it and is its
    /// `SHELL`. The copy's project has none of the variables saved where it ran.
    Here(String),
    /// A tab a copy held, and what `^a R` starts from it: every variable its
    /// project saved where it ran, its `$SHELL` among them.
    Saved(Vec<(String, String)>),
}

/// Per-tab metadata displayed in the status line.
pub struct TabInfo {
    /// Stable per-tab id (uuid), assigned at construction and unique among
    /// live tabs. Injected as `SPYC_PANE_ID` into the agent pane's env so an
    /// agent's `report_status` hook can target THIS tab regardless of its
    /// (mutable) 1-based index. Survives reorder/insert/remove, and a restore:
    /// the session records it and the restored tab takes it back, because an
    /// agent can outlive spyc (Claude Code's background sessions do) and its
    /// MCP connection and hooks still carry the id it was launched with.
    pub id: String,
    /// Full command string passed to `Pane::spawn`.
    pub command: String,
    /// Short name: the command's first word, or what the user, an agent or
    /// a restore named it. Shown only through [`Self::shown_label`].
    pub label: TabLabel,
    /// Working directory at spawn time.
    pub cwd: PathBuf,
    /// True when a background tab received output since last viewed.
    pub has_activity: bool,
    /// Monotonic instant of this tab's most recent pane output, stamped in
    /// `App::drain_pane_output`. `None` until the first output. Drives
    /// [`AgentActivity`] via `App::settle_agent_activity`.
    pub last_output_at: Option<std::time::Instant>,
    /// Cached activity state, recomputed OFF the draw path in
    /// `App::settle_agent_activity` (render is pure and can't read `now`).
    pub activity: AgentActivity,
    /// The activity value the last notification decision was made against — the
    /// edge tracker for `Effect::Notify`. **Distinct from `activity`**: the MCP
    /// `report_status` handler pre-sets `activity` for an instant dot, which
    /// would otherwise erase the Idle→Blocked edge before `settle_agent_activity`
    /// sees it (→ no notification). `settle_agent_activity` owns this field, so
    /// the pre-set can't hide the transition. Starts `Unknown`.
    pub notified: AgentActivity,
    /// When a `Done` landed on this tab while it was out of view, kept until
    /// the user brings the tab into view (`App::in_view_tab`). It outlives the
    /// done report's decay to idle, so the tab's dot stays a teal `■`. Never
    /// saved: an unseen done is about this run.
    pub unseen_done: Option<std::time::Instant>,
    /// What the program running in the tab said about itself (OSC 7501),
    /// applied in `App::drain_pane_output`. Never saved: it describes a
    /// running program.
    pub program: ProgramRecords,
    /// Since the tab last left view, while it is out of it: the turns its
    /// agent finished meanwhile, which `App::start_away_recap` recaps once it
    /// is seen (#919).
    pub away: Option<Away>,
    /// When the tab's current `Blocked` began, `None` whenever it isn't
    /// blocked: the oldest blocked agent is the one waiting longest. Never
    /// saved.
    pub blocked_since: Option<std::time::Instant>,
    /// True while this pane is `^z`-suspended: spyc sent `SIGSTOP` to its
    /// process group (the child is stopped, not exited) and the divider shows
    /// 💤 instead of the activity dot. Set/cleared by the `^z` toggle
    /// (`App::toggle_pane_suspend`); a `SIGCONT` resumes it. App-controlled, so
    /// it stays accurate without probing process state. Every tab but a shell
    /// one reaches this (a shell's `^z` is forwarded for its own job control).
    ///
    /// **Not persisted.** `SavedTab` has no counterpart, so a suspended tab
    /// restores running — correctly: a `SIGSTOP` is a property of a process that
    /// no longer exists after a restart, and re-creating the flag would show 💤
    /// over a live child nothing had stopped. Pinned by
    /// `a_restored_tab_is_not_suspended`.
    pub suspended: bool,
    /// Latest semantic self-report from the agent (`report_status` MCP tool),
    /// or `None`. Overrides output timing per the [`ReportedStatus`] authority
    /// model; settle clears it once expired / superseded by fresh output.
    pub reported: Option<ReportedStatus>,
    /// Most recent received semantic report, retained for diagnostics after
    /// expiry or dismissal. It is not evidence of hook execution or trust.
    pub last_reported: Option<ReportedStatus>,
    /// Why the most recent received hook report was not applied, if any.
    pub last_report_ignored: Option<&'static str>,
    /// A status hook reported the agent's turn starting and not yet ending
    /// (`agent::waiting::turn_open_after`). Never set for an agent whose
    /// hooks report no turn start.
    pub turn_open: bool,
    /// The agent's own `waiting`, sent while its turn was open: it becomes the
    /// live report when the turn ends (`agent::waiting::held_for_turn_end`).
    pub held_waiting: Option<ReportedStatus>,
    /// Bounded reported lifecycle metadata, oldest first. No arguments or
    /// conversation content; reset on spawn, not persisted or proof of trust.
    pub recent_hook_events: std::collections::VecDeque<(
        crate::agent::status_hook::StatusHookEvent,
        AgentActivity,
        std::time::Instant,
    )>,
    /// Whether status-hook definitions were found before this process spawned.
    /// Presence does not establish that the agent loaded or trusted them.
    pub status_hooks_at_spawn: bool,
    /// A startup-only hook config changed after this process spawned.
    pub status_hooks_restart_needed: bool,
    /// Set on session restore when we want claude to resume a specific
    /// conversation: spawn a *fresh* `claude` (the `--resume` CLI flag
    /// trips a known regression that crashes at mount), then once
    /// claude has had time to finish its banner, type `/resume <sid>`
    /// followed by Enter — the slash-command path doesn't hit the bug.
    /// Three-phase: text and Enter go as separate writes (Claude's
    /// TUI mid-render would drop the trailing `\r` from a combined
    /// send), then a verify pass re-sends `\r` while the typed
    /// command is still visibly unsubmitted — async startup work can
    /// eat a lone Enter seconds after the banner looks settled.
    pub pending_resume_send: Option<PendingResumeSend>,
    /// The status its agent last reported in the spyc its project moved from
    /// (`SavedTab::live`), until the tab lands: taken if its program was taken
    /// back from its jar, dropped if it was started again.
    pub carried_live: Option<crate::state::sessions::SavedLive>,
    /// A tab a copy left unstarted (#1848): where its program may still run.
    pub copy_of: Option<String>,
    /// The host the tab's program runs on, when it is another one (#2182):
    /// kept whatever its pane shows, so no save, restart or fork can take it
    /// for a local tab (SPYC-TRAP `remote-never-local`). `cwd` is then a
    /// directory there.
    pub far: Option<crate::pane::jar::remote::FarTab>,
    /// A restore left this tab unstarted, so its command's prompt isn't sent
    /// again (#2478). Never saved: its record says as much.
    pub held_for_its_prompt: bool,
    /// Its program had ended when another spyc handed the tab over, and hasn't
    /// been started here. Never saved: its record says as much.
    pub came_back_ended: bool,
    /// spyc built this tab's command itself (#1848): `Action::ResumePane`'s,
    /// or what a restart, fork or restore carries from such a tab.
    pub built_by_spyc: bool,
    /// The environment the tab's program starts with beside spyc's own, kept
    /// for its restarts (#1848). Never saved.
    pub start_env: StartEnv,
    /// Phase seed for the "spicy pulse" animation: a per-tab `u64` added
    /// (wrapping) to the shared anim frame before the colour lookup, so every
    /// tab starts at a distinct point in the 6-phase cycle and the dots don't
    /// breathe in lockstep. Seeded from the tab's UUID at construction; only
    /// its value mod the cycle length matters.
    pub anim_phase_offset: u64,
    /// When the tab's subprocess was launched. Bounds the
    /// restore-fallback window so a real user-driven exit much later
    /// doesn't trigger an automatic respawn.
    pub spawn_at: std::time::Instant,
    /// Wall-clock spawn time, in epoch seconds. Used at session-save
    /// time to disambiguate which `~/.claude/sessions/*.json` record
    /// belongs to *this* pane when multiple Claude tabs share a cwd
    /// — the matching session record's `startedAt` is closest to
    /// this value. `Instant::now()` (above) is monotonic and can't
    /// be compared against wall-clock data, so we record both.
    pub spawn_epoch_secs: u64,
    /// Codex session uuid pinned to this tab (Option B — `app::codex_pin`).
    /// Set at launch for a `codex resume <uuid>` pane, else filled by the
    /// spawn-time scan once codex writes its rollout. `^a v` resolves to this
    /// exact rollout when present (the strongest signal). `None` for non-codex
    /// tabs and codex tabs not yet pinned.
    pub codex_session_id: Option<String>,
    /// Effective Codex home frozen at launch and retained across restore/fork.
    pub codex_home: Option<PathBuf>,
    /// The Claude Code home this tab's claude reported through its status hook,
    /// or the one its saved session recorded (`agent::claude_home`). `None`
    /// until either, when its launch record and then spyc's own apply.
    pub claude_home: Option<PathBuf>,
    /// The latest statusline report from this tab's Claude Code or Antigravity
    /// (`spyc --statusline`), with when it arrived.
    pub statusline: Option<(crate::agent::claude_statusline::Statusline, jiff::Timestamp)>,
    /// Which credential this tab's Claude Code sends its requests with, as its
    /// status hook last reported.
    pub claude_credential: Option<crate::agent::claude_credential::Credential>,
    /// The conversation uuid this tab is known to be running, from either of the
    /// two sources that KNOW rather than guess: the exact `/resume <sid>` session
    /// restore injects, or the id an agent's status hook reported
    /// (`session_id` for claude, `conversationId` for agy). The next session save
    /// persists it directly instead of re-deriving it from the fragile
    /// spawn-time-proximity heuristic — which crosses panes restored together
    /// (they all spawn within the same second).
    ///
    /// `None` for a fresh pane that hasn't reported or resumed yet, and for
    /// agents with neither channel. Codex pins to
    /// [`Self::codex_session_id`] instead (a spawn-ordered rollout claim, not a
    /// reported id); [`Self::pinned_session_id`] reads whichever is set.
    pub live_session_id: Option<String>,
    /// Scrape-inferred status (state + `:why-status` hint) from the last
    /// settled screen scan. Normally below a live report and above output
    /// timing. Codex's visible approval overrides a non-blocked report while
    /// retaining it for recovery; other live reports discard stale guesses.
    /// Also cleared by prompt-settling input.
    pub scrape_status: Option<(AgentActivity, Option<&'static str>)>,
    /// What the wait the same scan found is for (`detect_rules::waits_on`):
    /// `command`, `file edit`. Read only while [`Self::scrape_status`] says
    /// blocked, so clearing that clears this.
    pub scrape_waits_on: Option<&'static str>,
    /// Output from an agent with detection rules needs another viewport scan.
    pub scrape_dirty: bool,
    /// First pending Codex scan. Repaints cannot postpone its deadline; other
    /// agents retain the quiet-window debounce from their last output.
    pub scrape_pending_at: Option<std::time::Instant>,
    /// Scope-coordination owner key: a uuid assigned once, here, and — unlike
    /// [`Self::id`] (the ephemeral `SPYC_PANE_ID`, fresh every spawn) —
    /// **carried across `-r` restore** (`restore_session` copies the saved
    /// value onto the freshly-spawned tab). `register_scope` claims are keyed
    /// on this, so a claim correctly re-binds to its owning tab after a crash
    /// + restart instead of becoming orphaned.
    pub claim_owner: String,
    /// The agent a shell tab is running now (`shell_agents`). `None` in a tab
    /// launched as an agent, whose agent is its command, and in a shell that
    /// is running none.
    pub running: Option<RunningAgent>,
    /// The agent `[[pane.tab]] agent` names, for a command spyc can't see it
    /// in (#610): the tab is that agent's, but spyc never edits its command.
    pub agent_hint: Option<crate::state::sessions::AgentKind>,
    /// When `shell_agents` should next look at this shell tab's foreground.
    pub fg_check_due: Option<std::time::Instant>,
    /// When it last looked, which spaces checks out while output streams.
    pub fg_checked_at: Option<std::time::Instant>,
    /// How many looks in a row found a program whose argv read empty.
    pub fg_unread: u8,
    /// Whether that look found a job in front of the shell, or a program
    /// report landed with one in front: once the shell is back, what the job
    /// reported has ended, as at a new prompt.
    pub fg_job: bool,
    /// What the session's log says once this tab's start has started its
    /// program, each flashed too when its flag is set: a stand-in's start may
    /// start nothing (`app::pane_starts`).
    pub when_started: Vec<(String, bool)>,
}

impl TabInfo {
    /// Drops a report that expired or gave way to output timing, noting why for
    /// `:why-status`, keeps the approval quiet clock, and clears a scrape guess
    /// a live report outranks. Returns whether a visible approval prompt
    /// overrides the report.
    pub fn settle_report(
        &mut self,
        kind: crate::state::sessions::AgentKind,
        now: std::time::Instant,
    ) -> bool {
        let scrape = self.scrape_status.map(|(status, _)| status);
        let scrape_overrides =
            crate::agent::codex_approval::overrides_report(self.reported.as_ref(), scrape, kind);
        if let Some(r) = &mut self.reported {
            r.settle_approval_override(scrape_overrides, now);
        }
        if let Some(r) = &self.reported {
            let expired = r.status != AgentActivity::Blocked && now >= r.expiry;
            let yielded = r.yields_to_timing(self.last_output_at, kind, now);
            if expired || yielded {
                if !expired
                    && r.status == AgentActivity::Working
                    && let Some(window) = crate::agent::profile_for(kind).working_quiet_window()
                    && let Some(last) = &mut self.last_reported
                    && last.at == r.at
                {
                    last.retired_reason = Some(RetiredReason::PaneQuiet(window));
                }
                self.reported = None;
            }
        }
        if self.reported.is_some()
            && !crate::agent::codex_approval::overrides_report(None, scrape, kind)
        {
            self.scrape_status = None;
        }
        scrape_overrides
    }

    /// The activity its dot shows: a done the user hasn't seen keeps its teal
    /// `■` after the report decays to idle, until the tab is `seen` (in view,
    /// `App::in_view_tab`).
    pub fn shown_activity(&self, seen: bool) -> AgentActivity {
        if self.unseen_done.is_some() && !seen && self.activity == AgentActivity::Idle {
            AgentActivity::Done
        } else {
            self.activity
        }
    }

    /// What the tab's live `blocked` report waits on
    /// ([`ReportedStatus::blocked_on`]), else what a blocked screen shows it
    /// waiting on ([`Self::scrape_waits_on`]): a wait the agent draws with no
    /// hook of its own.
    pub fn blocked_on(&self) -> Option<&str> {
        self.reported
            .as_ref()
            .and_then(|r| r.blocked_on.as_deref())
            .or_else(|| {
                self.scrape_waits_on
                    .filter(|_| matches!(self.scrape_status, Some((AgentActivity::Blocked, _))))
            })
            .or_else(|| {
                self.program
                    .blocked_on()
                    .map(crate::pane::engine::BlockedOn::label)
            })
    }

    /// What a blocked tab waits for, as the ping, the HUD and `Space !` show
    /// it: [`Self::blocked_on`], then what the tool acts on when the report
    /// holds that (`Bash · Run the test suite`).
    pub fn waiting_for(&self) -> Option<std::borrow::Cow<'_, str>> {
        let label = self.blocked_on()?;
        let detail = self
            .reported
            .as_ref()
            .and_then(|r| r.blocked_detail.as_ref());
        Some(detail.map_or(std::borrow::Cow::Borrowed(label), |detail| {
            std::borrow::Cow::Owned(format!("{label} · {}", detail.as_str()))
        }))
    }

    /// Label the tab `label`, as given: the label is data other code
    /// compares, so it is cleaned only where it is shown ([`Self::shown_label`]).
    pub fn relabel(&mut self, label: &str) {
        self.label = TabLabel::new(label);
    }

    /// The tab's label as the tab bar, a question or a flash shows it
    /// ([`shown_label`]).
    pub fn shown_label(&self) -> String {
        self.label.shown()
    }

    /// When the tab's agent started, in epoch seconds: a shell tab's detected
    /// agent's start, else the tab's spawn. What session lookups that match
    /// on start time compare against, so a shell's second agent isn't matched
    /// with its first one's conversation.
    pub const fn agent_epoch_secs(&self) -> u64 {
        match self.running {
            Some(running) if !running.backgrounded => running.started_epoch_secs,
            _ => self.spawn_epoch_secs,
        }
    }

    pub fn new(command: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        let command = command.into();
        let label =
            TabLabel::new(crate::shell::assignments::program_word(&command).unwrap_or("???"));
        let cwd = cwd.into();
        let uid = uuid::Uuid::now_v7();
        // Phase seed = the UUID's low 64 bits. v7's high bits are a millisecond
        // timestamp (tabs spawned together would collide mod the cycle length),
        // so take the random tail — `.1` is exactly that, no byte-slicing.
        let anim_phase_offset = uid.as_u64_pair().1;
        Self {
            id: uid.to_string(),
            command,
            label,
            cwd,
            has_activity: false,
            last_output_at: None,
            activity: AgentActivity::Unknown,
            notified: AgentActivity::Unknown,
            unseen_done: None,
            program: ProgramRecords::default(),
            away: None,
            blocked_since: None,
            suspended: false,
            reported: None,
            last_reported: None,
            last_report_ignored: None,
            turn_open: false,
            held_waiting: None,
            recent_hook_events: std::collections::VecDeque::new(),
            status_hooks_at_spawn: false,
            status_hooks_restart_needed: false,
            pending_resume_send: None,
            carried_live: None,
            copy_of: None,
            far: None,
            held_for_its_prompt: false,
            came_back_ended: false,
            built_by_spyc: false,
            start_env: StartEnv::Project,
            anim_phase_offset,
            spawn_at: std::time::Instant::now(),
            spawn_epoch_secs: crate::sysinfo::epoch_secs(),
            codex_session_id: None,
            codex_home: None,
            claude_home: None,
            statusline: None,
            claude_credential: None,
            live_session_id: None,
            scrape_status: None,
            scrape_waits_on: None,
            scrape_dirty: false,
            scrape_pending_at: None,
            // A separate uuid from `id`: this one is restore-stable (see the
            // field doc), so it must not alias the ephemeral pane-wake id.
            claim_owner: uuid::Uuid::now_v7().to_string(),
            running: None,
            agent_hint: None,
            fg_check_due: None,
            fg_checked_at: None,
            fg_unread: 0,
            fg_job: false,
            when_started: Vec::new(),
        }
    }

    /// This tab's pinned agent session uuid — the codex rollout claim or a
    /// reported/resumed id (a tab runs one agent, so at most one is set). The
    /// exact per-tab identity that transcript resolution and the status suffix
    /// prefer over the fragile spawn-time-proximity guess.
    pub fn pinned_session_id(&self) -> Option<&str> {
        self.codex_session_id
            .as_deref()
            .or(self.live_session_id.as_deref())
    }
}

/// What [`PaneTabs::mark_exited`] marked.
#[derive(Debug, Default)]
pub struct Marked {
    /// Each tab newly marked: its pane id, and its label as shown
    /// ([`shown_label`]) with the mark.
    pub ended: Vec<(String, String)>,
    /// Whether a tab marked `[exited ?]` took the status known since. The
    /// mark goes up at the terminal's close, which can come before the
    /// program's end (#2311), and its end has been told already.
    pub late: bool,
}

/// Where a lookup found a tab's program.
struct Found {
    cwd: PathBuf,
    /// Whether that is another folder than the one the tab started in, however
    /// the two are spelled: the system gives `cwd` with every link resolved.
    moved: bool,
}

impl Found {
    /// Reads the disk, so it is for the lookup's own thread.
    fn new(cwd: PathBuf, start: &Path) -> Self {
        let moved = cwd != start && !crate::fs::ops::same_file(&cwd, start);
        Self { cwd, moved }
    }
}

/// A single tab: a `Pane` plus its metadata.
pub struct TabEntry {
    pub pane: Pane,
    pub info: TabInfo,
    /// Last-known live cwd of the child. A plain cache field: the pure
    /// `live_cwd` draw read clones it, and the `&mut refresh_live_cwd` kick
    /// (driven from `prepare_panes`, the pre-draw settle point) updates it
    /// from `live_cwd_lookup` when a background refresh lands. `None` until
    /// the first refresh succeeds.
    live_cwd_cache: Option<Found>,
    /// The background cwd lookup in flight, if one is: at most one at a time.
    /// `cwd_for_pid` is a `lsof` fork-exec on macOS (~5–17 ms); running it
    /// inline in the render path stalled the whole event loop once per
    /// `LIVE_CWD_TTL` (a visible per-second typing hitch), so it runs
    /// off-thread and the result is picked up on a later frame.
    live_cwd_lookup: Option<Receiver<Option<Found>>>,
    /// When we last kicked a refresh — the `LIVE_CWD_TTL` gate.
    live_cwd_kicked_at: Option<std::time::Instant>,
    /// Stashed `^a-v` scrollback pager. Holds the whole `PagerView`
    /// (scroll position, search state, visual selection, line buffer
    /// snapshot — everything) while the user is on another tab so a
    /// round-trip "scroll back, tab away, tab back" lands the pager
    /// exactly as the user left it. App-level `self.pager` carries
    /// at most one pager at a time; tab-switch swaps this slot in
    /// and out. `None` when the tab has no scrollback view stashed.
    pub stashed_scrollback_pager: Option<crate::ui::pager::PagerView>,
}

/// How long a resolved live-cwd is reused before kicking a background
/// re-poll. The lookup runs off-thread (see `live_cwd`), so this only
/// bounds how often a refresh thread is spawned, not any render cost.
const LIVE_CWD_TTL: std::time::Duration = std::time::Duration::from_secs(1);

/// A tab's label as the tab bar, a question or a flash shows it (#1868):
/// cleaned and cut there, never where it is set, since the label is data
/// other code compares. One naming a path is cut at its front, so the
/// program's name at its end still shows.
pub fn shown_label(label: &str) -> String {
    if label.contains('/') {
        spyc_jar::clean::shown_path(label, spyc_jar::clean::NAME_AT_MOST)
    } else {
        spyc_jar::clean::shown_name(label)
    }
}

/// Strip the ` [exited <N>]` suffix that [`PaneTabs::mark_exited`]
/// appends to dead-tab labels for display purposes. Returns the
/// label unchanged if no suffix is present.
///
/// Why this exists: the exit-status display is *runtime UI state*,
/// not persistent identity. Session save serializes
/// `TabEntry::info.label`, so without stripping, a tab that exited
/// at any point during the session ends up with a `[exited N]`
/// suffix glued onto its name in the JSON. On `spyc -r` the tab
/// respawns alive but the saved label is reapplied verbatim — the
/// user sees their freshly-running `htop` tagged "exited 0" until
/// they manually rename it (reported: "htop is actually still
/// running - the status is stale from resuming the session").
///
/// Callers apply this at both save and restore boundaries: save
/// strips so new sessions land clean; restore strips defensively
/// so older session files heal automatically the next time they
/// load.
pub fn strip_exit_suffix(label: &str) -> String {
    // mark_exited writes ` [exited N]`, where N is a decimal code,
    // `signal` and its number, a signal's name, or `?` (`exit_suffix`). The
    // marker substring " [exited " is reserved (any user-set label
    // containing it is recovering display behaviour they likely
    // didn't intend anyway), and the suffix is always at the *end*
    // of the label.
    if let Some((base, _)) = label.rsplit_once(" [exited ")
        && label.ends_with(']')
    {
        return base.to_string();
    }
    let words = super::jar::Lost::ALL.map(super::jar::Lost::label);
    for word in words.into_iter().chain([super::jar::EXIT_UNKNOWN]) {
        if let Some(base) = label.strip_suffix(&format!(" [{word}]")) {
            return base.to_string();
        }
    }
    label.to_string()
}

/// The number in an exit status's signal text: a jar's `signal N`, or
/// macOS's `strsignal` text, `Terminated: 15`. Linux's has none.
pub(super) fn signal_number(text: &str) -> Option<i32> {
    text.strip_prefix("signal ")
        .or_else(|| text.rsplit_once(": ").map(|(_, n)| n))?
        .trim()
        .parse()
        .ok()
}

/// What a closed tab's label adds: `exited N`; for a program a signal ended,
/// `exited signal N`, or its name where the number isn't known, `exited
/// Killed`; or for a jarred program
/// whose jar went or ended its lease, or couldn't learn how it ended, why
/// there's no exit to show.
fn exit_suffix(status: Option<&portable_pty::ExitStatus>) -> String {
    let signal = status.and_then(portable_pty::ExitStatus::signal);
    let lost = super::jar::Lost::ALL
        .into_iter()
        .find(|l| signal == Some(l.label()));
    match (lost, status) {
        (Some(l), _) => l.label().to_string(),
        (None, _) if signal == Some(super::jar::EXIT_UNKNOWN) => {
            super::jar::EXIT_UNKNOWN.to_string()
        }
        (None, Some(s)) => match (signal, signal.and_then(signal_number)) {
            (_, Some(n)) => format!("exited signal {n}"),
            (Some(name), None) => format!("exited {name}"),
            (None, None) => format!("exited {}", s.exit_code()),
        },
        (None, None) => "exited ?".to_string(),
    }
}

impl TabEntry {
    pub const fn new(pane: Pane, info: TabInfo) -> Self {
        Self {
            pane,
            info,
            live_cwd_cache: None,
            live_cwd_lookup: None,
            live_cwd_kicked_at: None,
            stashed_scrollback_pager: None,
        }
    }

    /// PURE `&self` read for the draw pass: the last resolved live cwd of the
    /// subprocess, or the spawn-time cwd until the first refresh lands. Never
    /// blocks, never spawns, never mutates — the landed-result pickup and the
    /// off-thread `cwd_for_pid` kick live in `refresh_live_cwd`, run from
    /// `prepare_panes` (the `&mut` pre-draw settle point). Keeping this pure is
    /// what lets `render_pane_status_line` honour the "render mutates nothing"
    /// contract (a TestBackend snapshot render no longer forks `lsof`).
    pub fn live_cwd(&self) -> std::path::PathBuf {
        self.live_cwd_cache
            .as_ref()
            .map_or_else(|| self.info.cwd.clone(), |found| found.cwd.clone())
    }

    /// [`Self::live_cwd`] as the divider shows it, and whether the program has
    /// left the folder the tab started in, which keeps the user's spelling.
    /// Only for show: a link's own parents aren't its folder's, so whoever
    /// looks for a repo from it needs the resolved path.
    pub fn shown_cwd(&self) -> (&Path, bool) {
        match &self.live_cwd_cache {
            Some(found) if found.moved => (&found.cwd, true),
            _ => (&self.info.cwd, false),
        }
    }

    /// Record that the child has moved to `cwd`, as a landed refresh would.
    #[cfg(test)]
    pub fn set_live_cwd(&mut self, cwd: PathBuf) {
        self.live_cwd_cache = Some(Found::new(cwd, &self.info.cwd));
    }

    /// `&mut` settle step (called from `prepare_panes`, NOT the draw): pick up
    /// any cwd a background refresh has landed, then kick a fresh lookup when
    /// the cached value is stale and none is in flight. The lookup runs on a
    /// detached thread and is picked up here on a later frame, so no frame
    /// waits on another process's state.
    pub fn refresh_live_cwd(&mut self) {
        // Pick up the lookup that finished, if one did. One whose thread died
        // without an answer ends too, so the next can start.
        if let Some(lookup) = &self.live_cwd_lookup {
            match lookup.try_recv() {
                Ok(found) => {
                    if found.is_some() {
                        self.live_cwd_cache = found;
                    }
                    self.live_cwd_lookup = None;
                }
                Err(TryRecvError::Disconnected) => self.live_cwd_lookup = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let now = std::time::Instant::now();
        let stale = self
            .live_cwd_kicked_at
            .is_none_or(|at| now.duration_since(at) >= LIVE_CWD_TTL);
        if stale
            && self.live_cwd_lookup.is_none()
            && let Some(pid) = self.pane.process_id()
        {
            self.live_cwd_kicked_at = Some(now);
            let (tx, rx) = mpsc::channel();
            self.live_cwd_lookup = Some(rx);
            let start = self.info.cwd.clone();
            std::thread::spawn(move || {
                let cwd = crate::proc_cwd::cwd_for_pid(pid);
                let _ = tx.send(cwd.map(|cwd| Found::new(cwd, &start)));
            });
        }
    }
}

/// Container for multiple pane tabs.
pub struct PaneTabs {
    tabs: Vec<TabEntry>,
    active: usize,
    /// Index of the tab that was active *before* the current one, for
    /// screen/tmux-style "last window" jumps (`^a ^a`). `None` until
    /// the user has switched at least once, or when a removal would
    /// leave it dangling. Updated on every genuine change of `active`.
    last_active: Option<usize>,
}

impl PaneTabs {
    /// Create a new tab container with one initial tab.
    pub fn new(entry: TabEntry) -> Self {
        Self {
            tabs: vec![entry],
            active: 0,
            last_active: None,
        }
    }

    /// Move `active` to `idx`, remembering the prior tab as
    /// `last_active` when it's a real switch. Caller guarantees the
    /// container is non-empty and `idx` is in range. Clears the
    /// activity flag on the newly active tab.
    fn activate(&mut self, idx: usize) {
        if idx != self.active {
            self.last_active = Some(self.active);
        }
        self.active = idx;
        self.tabs[self.active].info.has_activity = false;
    }

    pub fn active(&self) -> &Pane {
        &self.tabs[self.active].pane
    }

    pub fn active_mut(&mut self) -> &mut Pane {
        &mut self.tabs[self.active].pane
    }

    /// `&mut` access to the active tab (not just its pane) — used by the
    /// pre-draw `prepare_panes` settle step to kick the active tab's live-cwd
    /// refresh off the render thread.
    pub fn active_tab_mut(&mut self) -> &mut TabEntry {
        &mut self.tabs[self.active]
    }

    pub fn active_info(&self) -> &TabInfo {
        &self.tabs[self.active].info
    }

    pub fn active_info_mut(&mut self) -> &mut TabInfo {
        &mut self.tabs[self.active].info
    }

    /// Direct mutable access to the active `TabEntry` — for callers
    /// that need to touch per-tab state outside the `Pane` and
    /// `TabInfo` projections above (e.g. the scrollback-resume scroll
    /// memory used by `^a-v` ↔ tab-switch).
    pub fn active_entry_mut(&mut self) -> &mut TabEntry {
        &mut self.tabs[self.active]
    }

    pub const fn len(&self) -> usize {
        self.tabs.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub const fn active_index(&self) -> usize {
        self.active
    }

    /// Switch to tab at `idx` (0-indexed). Clamped to valid range.
    /// Clears the activity flag on the newly active tab.
    pub fn switch_to(&mut self, idx: usize) {
        if !self.tabs.is_empty() {
            self.activate(idx.min(self.tabs.len() - 1));
        }
    }

    /// Jump back to the previously-active tab (`^a ^a`). Returns `true`
    /// if a jump happened, `false` when there's no valid prior tab
    /// (only one tab, never switched, or the prior tab was closed).
    /// The jump is itself a switch, so it swaps `active`/`last_active`
    /// — pressing it again toggles back.
    pub fn switch_to_last(&mut self) -> bool {
        if let Some(prev) = self.last_active
            && prev < self.tabs.len()
            && prev != self.active
        {
            self.activate(prev);
            return true;
        }
        false
    }

    pub fn next(&mut self) {
        if !self.tabs.is_empty() {
            self.activate((self.active + 1) % self.tabs.len());
        }
    }

    pub fn prev(&mut self) {
        if !self.tabs.is_empty() {
            let target = if self.active == 0 {
                self.tabs.len() - 1
            } else {
                self.active - 1
            };
            self.activate(target);
        }
    }

    /// Add a new tab and switch to it. The tab we were on becomes
    /// `last_active`, so `^a ^a` right after opening a tab returns to
    /// where you were.
    pub fn push(&mut self, entry: TabEntry) {
        self.last_active = Some(self.active);
        self.tabs.push(entry);
        self.active = self.tabs.len() - 1;
    }

    /// Remove the active tab. Returns `true` if tabs remain, `false` if
    /// the last tab was removed (caller should tear down the pane area).
    pub fn close_active(&mut self, closes: &Closes) -> bool {
        self.remove_at(self.active, closes)
    }

    /// The frame's look at *every* tab (`Pane::catch_up`), which leaves the
    /// loop's drain its own. Sets `has_activity` on background tabs that
    /// received new output.
    pub fn drain_all(&mut self) {
        for (i, entry) in self.tabs.iter_mut().enumerate() {
            let had_bytes = entry.pane.catch_up();
            if had_bytes && i != self.active {
                entry.info.has_activity = true;
            }
        }
    }

    /// Fix up `last_active` after the tab at `removed` is dropped:
    /// invalidate it if it pointed at that tab, slide it left if it sat
    /// after it.
    const fn fixup_last_active_after_remove(&mut self, removed: usize) {
        self.last_active = match self.last_active {
            Some(x) if x == removed => None,
            Some(x) if x > removed => Some(x - 1),
            other => other,
        };
    }

    /// Mark each tab whose program has ended `[exited N]`.
    /// [`strip_exit_suffix`] drops the mark from a label that is saved.
    pub fn mark_exited(&mut self) -> Marked {
        let unknown = format!(" [{}]", exit_suffix(None));
        let mut marked = Marked::default();
        for entry in &mut self.tabs {
            let given = entry.info.label.as_given(AsGiven::ExitMarkCheck);
            let late = given.ends_with(&unknown) && entry.pane.exit_status().is_some();
            if entry.pane.is_closed() && (late || strip_exit_suffix(given) == given) {
                // Retry exit status harvest if drain_output missed it.
                entry.pane.try_harvest_exit_status();
                let suffix = exit_suffix(entry.pane.exit_status());
                let shown = format!("{} [{suffix}]", entry.info.shown_label());
                let marked_label = format!(
                    "{} [{suffix}]",
                    strip_exit_suffix(entry.info.label.as_given(AsGiven::ExitMarkStore))
                );
                entry.info.label = TabLabel::new(marked_label);
                if late {
                    marked.late = true;
                } else {
                    marked.ended.push((entry.info.id.clone(), shown));
                }
            }
        }
        marked
    }

    /// Replace the tab at `idx` in place. Active index and the order of
    /// remaining tabs are preserved. No-op if `idx` is out of range.
    ///
    /// Tears down the replaced tab's child tree the same way [`Self::remove_at`]
    /// does — dropping the `TabEntry` alone would orphan its grandchildren.
    pub fn replace_at(&mut self, idx: usize, mut entry: TabEntry, closes: &Closes) {
        if idx < self.tabs.len() {
            // A restart's stand-in keeps a kill gone to the program in the
            // jar it ends first (#1792); it names no program.
            let was = &self.tabs[idx].pane;
            if entry.pane.starting() && entry.pane.jar_socket() == was.jar_socket() {
                entry
                    .pane
                    .host
                    .set_told_to_end(was.host.jar_facts().told_to_end);
            }
            let old = std::mem::replace(&mut self.tabs[idx], entry);
            old.end_off_loop(closes);
        }
    }

    /// Remove the tab at `idx`. Returns `true` if tabs remain, `false` if
    /// the container is now empty (caller should tear down the pane area).
    /// Active index follows the removed tab when the active tab itself is
    /// removed; otherwise it shifts to keep pointing at the same tab.
    ///
    /// Tears down the removed tab's child tree before dropping it —
    /// SIGTERM the process group, 250ms grace, then SIGKILL. Without
    /// this an `^a x` on a tab running `npm run dev` (or anything
    /// with subprocesses) would orphan the whole tree because
    /// `portable_pty::Child`'s default Drop is a no-op.
    ///
    /// The shutdown runs on a **thread of `closes`** (`shutdown_detached`) so the
    /// input thread doesn't freeze 20-250 ms while a child winds down — the
    /// tab disappears from the UI immediately and the reap finishes in the
    /// background. `PtyHost::Drop`'s hard SIGKILL remains the backstop. A quit
    /// and a handover wait for what `closes` still ends.
    pub fn remove_at(&mut self, idx: usize, closes: &Closes) -> bool {
        if idx >= self.tabs.len() {
            return !self.tabs.is_empty();
        }
        self.tabs.remove(idx).end_off_loop(closes);
        self.fixup_last_active_after_remove(idx);
        if self.tabs.is_empty() {
            return false;
        }
        if idx < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    /// Take the active `TabEntry` out of the container *without*
    /// shutting down its pty. Used by demotion (`:pane-to-task`): the pty
    /// keeps running, the entry just stops being a tab and becomes a
    /// `BackgroundTask`. Returns `None` when there are no tabs.
    ///
    /// Because the removed index is always `self.active`, the only fixup
    /// needed is clamping when it was the last tab — `remove_at`'s
    /// `removed-idx < active` slide-left case can't occur here (idx == active),
    /// so it's omitted.
    pub fn take_active(&mut self) -> Option<TabEntry> {
        if self.tabs.is_empty() {
            return None;
        }
        let idx = self.active;
        let entry = self.tabs.remove(idx);
        self.fixup_last_active_after_remove(idx);
        if !self.tabs.is_empty() && self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        Some(entry)
    }

    /// Slice of all tab entries (for rendering the tab bar).
    pub fn tabs_mut(&mut self) -> &mut [TabEntry] {
        &mut self.tabs
    }

    pub fn tabs(&self) -> &[TabEntry] {
        &self.tabs
    }
}

#[cfg(test)]
mod tests {
    use super::{Found, PaneTabs, TabEntry, TabInfo, strip_exit_suffix};
    use crate::pane::{Closes, Pane};

    /// A shell tab's agent is the one detected in its foreground, timed from
    /// that agent's start: the codex pin matches rollouts against it, so a
    /// shell's second codex isn't matched with its first one's rollout. Out of
    /// the foreground, the tab is its shell again.
    #[test]
    fn a_shell_tabs_detected_agent_is_its_agent_and_sets_its_start() {
        use crate::state::sessions::AgentKind;
        let mut info = TabInfo::new("zsh", "/tmp");
        info.spawn_epoch_secs = 100;
        assert_eq!(info.agent().kind(), AgentKind::Other);
        assert_eq!(info.agent_epoch_secs(), 100);

        info.running = Some(super::RunningAgent {
            kind: AgentKind::Codex,
            pid: 7,
            started_epoch_secs: 500,
            backgrounded: false,
            on_shared_daemon: false,
        });
        assert_eq!(info.agent().kind(), AgentKind::Codex);
        assert_eq!(info.launched_agent().kind(), AgentKind::Other);
        assert_eq!(info.agent_epoch_secs(), 500);

        info.running.as_mut().unwrap().backgrounded = true;
        assert_eq!(info.agent().kind(), AgentKind::Other);
        assert_eq!(info.agent_epoch_secs(), 100);
    }

    /// A long-lived dummy tab: `cat` blocks reading stdin so the pty
    /// stays open for the lifetime of the test.
    fn dummy_tab() -> TabEntry {
        let tmp = std::env::temp_dir();
        let ctx = tmp.join("spyc-tabs-test-context.json");
        let pane = Pane::spawn("cat", 24, 80, &tmp, &ctx, std::sync::Arc::new(|| {}))
            .expect("spawn dummy pane");
        TabEntry::new(pane, TabInfo::new("cat", &tmp))
    }

    fn tabs_with(n: usize) -> PaneTabs {
        let mut tabs = PaneTabs::new(dummy_tab());
        for _ in 1..n {
            tabs.push(dummy_tab());
        }
        tabs
    }

    /// A `^z`-suspended tab comes back running, and nothing carries the flag.
    ///
    /// `SIGSTOP` is a property of a process that doesn't survive the restart, so
    /// re-creating `suspended` on restore would paint 💤 over a live child
    /// nothing had stopped. That is the right call and it was undocumented and
    /// unpinned — the same decision `a_restored_pane_starts_in_normal_cursor_mode`
    /// pins for DECCKM.
    #[test]
    fn a_restored_tab_is_not_suspended() {
        let info = TabInfo::new("claude", std::env::temp_dir());
        assert!(!info.suspended, "a freshly built tab is not suspended");

        // The save format is the other half: a field it doesn't carry cannot come
        // back, whatever the tab looked like at quit time.
        // Fields listed exhaustively on purpose: adding `suspended` to the save
        // format would break this line before it reached the assertion.
        let saved = serde_json::to_value(crate::state::sessions::SavedTab {
            command: "claude".to_string(),
            label: "claude".to_string(),
            cwd: std::env::temp_dir(),
            agent_kind: crate::state::sessions::AgentKind::Claude,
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
            remote: None,
        })
        .expect("SavedTab serializes");
        assert!(
            saved.get("suspended").is_none(),
            "SavedTab must not persist the suspend flag: {saved}"
        );
    }

    #[test]
    fn last_tab_toggles_between_two() {
        let mut tabs = tabs_with(3);
        // push() left us on tab 2 with last_active = 1.
        assert_eq!(tabs.active_index(), 2);
        tabs.switch_to(0); // now on 0, last = 2
        assert_eq!(tabs.active_index(), 0);

        assert!(tabs.switch_to_last()); // -> 2
        assert_eq!(tabs.active_index(), 2);
        assert!(tabs.switch_to_last()); // -> 0 (toggle back)
        assert_eq!(tabs.active_index(), 0);
        assert!(tabs.switch_to_last()); // -> 2
        assert_eq!(tabs.active_index(), 2);
    }

    #[test]
    fn last_tab_noops_without_prior() {
        let mut tabs = PaneTabs::new(dummy_tab());
        // Single tab, never switched: nothing to jump back to.
        assert!(!tabs.switch_to_last());
        assert_eq!(tabs.active_index(), 0);
    }

    #[test]
    fn switching_to_same_tab_does_not_arm_last() {
        let mut tabs = tabs_with(2); // on tab 1, last = 0
        tabs.switch_to(1); // no-op switch to current
        // last_active should still be 0 (the genuine prior), so a jump
        // lands on 0 — switch_to(current) must not overwrite it with 1.
        assert!(tabs.switch_to_last());
        assert_eq!(tabs.active_index(), 0);
    }

    #[test]
    fn removing_last_active_tab_invalidates_jump() {
        let mut tabs = tabs_with(3);
        tabs.switch_to(0); // on 0, last = 2
        tabs.switch_to(1); // on 1, last = 0
        // Remove tab 0 (the last-active). active 1 slides to 0; the
        // jump target is gone, so switch_to_last is a no-op.
        tabs.remove_at(0, &Closes::default());
        assert_eq!(tabs.active_index(), 0);
        assert!(!tabs.switch_to_last());
    }

    #[test]
    fn removing_lower_tab_reindexes_last_active() {
        let mut tabs = tabs_with(4); // on 3
        tabs.switch_to(2); // on 2, last = 3
        tabs.switch_to(0); // on 0, last = 2
        // Remove tab 1 (below both active=0? no, above active). It sits
        // below last_active(2), so last_active should slide to 1.
        tabs.remove_at(1, &Closes::default());
        assert!(tabs.switch_to_last());
        assert_eq!(tabs.active_index(), 1); // formerly tab 2
    }

    #[test]
    fn strips_numeric_exit_code() {
        assert_eq!(strip_exit_suffix("claude [exited 0]"), "claude");
        assert_eq!(strip_exit_suffix("htop [exited 130]"), "htop");
    }

    #[test]
    fn strips_question_mark_exit() {
        // mark_exited writes "?" when exit_status() is None.
        assert_eq!(strip_exit_suffix("zsh [exited ?]"), "zsh");
    }

    /// A jarred tab whose jar went, or ended its lease, says so in place of
    /// an exit code, and the label strips back as an exit's does.
    #[test]
    fn a_tab_whose_jar_is_lost_or_held_says_so() {
        use crate::pane::jar::Lost;
        use portable_pty::ExitStatus;
        let label = |s: Option<ExitStatus>| super::exit_suffix(s.as_ref());
        assert_eq!(
            label(Some(ExitStatus::with_signal(Lost::Gone.label()))),
            "jar lost"
        );
        assert_eq!(
            label(Some(ExitStatus::with_signal(Lost::Held.label()))),
            "detached"
        );
        assert_eq!(label(Some(ExitStatus::with_exit_code(3))), "exited 3");
        assert_eq!(label(None), "exited ?");
        assert_eq!(strip_exit_suffix("claude [jar lost]"), "claude");
        assert_eq!(strip_exit_suffix("claude [detached]"), "claude");
    }

    /// #1792: a jarred tab whose jar couldn't learn how its program ended
    /// says so in place of an exit code, and the label strips back as an
    /// exit's does.
    #[test]
    fn a_tab_whose_programs_exit_is_unknown_says_so() {
        let status = portable_pty::ExitStatus::with_signal("exit unknown");
        assert_eq!(super::exit_suffix(Some(&status)), "exit unknown");
        assert_eq!(strip_exit_suffix("sh [exit unknown]"), "sh");
    }

    /// #1792: a tab whose program a signal ended names the signal, never the
    /// code 1 an exit status reads as without one.
    #[test]
    fn a_tab_ended_by_a_signal_names_it() {
        let status = portable_pty::ExitStatus::with_signal("signal 15");
        assert_eq!(super::exit_suffix(Some(&status)), "exited signal 15");
        assert_eq!(strip_exit_suffix("cat [exited signal 15]"), "cat");
    }

    /// #1792: a jarless tab's signal reads as a jarred one's when its text
    /// has the number, as macOS's `strsignal` gives it. #2026: Linux's is its
    /// name alone, which the label shows; never `exited 1`, a code.
    #[test]
    fn a_jarless_tab_ended_by_a_signal_names_it_as_a_jarred_one_does() {
        let label =
            |text: &str| super::exit_suffix(Some(&portable_pty::ExitStatus::with_signal(text)));
        assert_eq!(label("Terminated: 15"), "exited signal 15");
        assert_eq!(label("Killed"), "exited Killed");
        assert_eq!(strip_exit_suffix("sh [exited Killed]"), "sh");
    }

    #[test]
    fn passes_through_label_without_suffix() {
        assert_eq!(strip_exit_suffix("claude"), "claude");
        assert_eq!(strip_exit_suffix(""), "");
        assert_eq!(strip_exit_suffix("npm run dev"), "npm run dev");
    }

    #[test]
    fn only_strips_the_trailing_suffix() {
        // A label that happens to contain "[exited" in the middle
        // (weird but plausible if user named it) is unaffected.
        assert_eq!(
            strip_exit_suffix("note about [exited stuff] here"),
            "note about [exited stuff] here"
        );
    }

    #[test]
    fn handles_nested_suffix_idempotently() {
        // Double-call should be a no-op after the first strip.
        let once = strip_exit_suffix("claude [exited 0]");
        let twice = strip_exit_suffix(&once);
        assert_eq!(once, "claude");
        assert_eq!(twice, "claude");
    }

    #[test]
    fn requires_terminating_bracket() {
        // No closing `]` means it wasn't our suffix; leave alone.
        assert_eq!(strip_exit_suffix("claude [exited 0"), "claude [exited 0");
    }

    #[test]
    fn live_cwd_reads_cache_purely_and_refresh_picks_up_landed() {
        use std::path::PathBuf;
        let mut entry = dummy_tab();
        let spawn_cwd = entry.info.cwd.clone();
        // The pure `&self` draw read returns the spawn-time cwd until the
        // first refresh lands — and never mutates / spawns.
        assert_eq!(entry.live_cwd(), spawn_cwd);

        // Seed a finished lookup and a fresh kick time, so the `&mut` settle
        // step only PICKS UP the landed value (no nondeterministic `lsof`
        // kick), then the pure read reflects it.
        let landed = PathBuf::from("/tmp/spyc-live-cwd-test");
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Some(Found::new(landed.clone(), &spawn_cwd)))
            .unwrap();
        entry.live_cwd_lookup = Some(rx);
        entry.live_cwd_kicked_at = Some(std::time::Instant::now());
        entry.refresh_live_cwd();
        assert_eq!(entry.live_cwd(), landed);
    }

    /// A lookup whose thread died without an answer ends, so the next one
    /// can start.
    #[test]
    fn a_dead_lookup_ends_its_flight() {
        let mut entry = dummy_tab();
        let (tx, rx) = std::sync::mpsc::channel::<Option<Found>>();
        drop(tx);
        entry.live_cwd_lookup = Some(rx);
        entry.live_cwd_kicked_at = Some(std::time::Instant::now());
        entry.refresh_live_cwd();
        assert!(entry.live_cwd_lookup.is_none());
    }
}
