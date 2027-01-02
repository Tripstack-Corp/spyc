//! The timer/deadline scheduler for `App::run`.
//!
//! Extracted from `app/mod.rs` to keep the event-loop file under the
//! anti-monolith ceiling (`app::guard_tests::mod_rs_stays_decomposed`).
//! The scheduler is **advisory** — it only computes the `recv_timeout`
//! wait from the set of armed deadlines; it never fires a timer (the
//! loop's existing predicates do that, against the threaded `now`).

use std::time::Instant;

use crate::pane::PaneTabs;

/// Timer/deadline kinds, one per loop-cadence timer in `App::run`. An armed
/// deadline is *advisory*: its only contract is "the loop woke at or before the
/// armed instant". The loop always re-evaluates each timer's own fire predicate
/// against the freshly captured `now`, so an armed deadline never blindly fires
/// work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    /// 1 Hz git safety-net poll (1 s). Armed only while
    /// `git_info.is_some()`. PRE-recv timer.
    GitPoll,
    /// When the agent strip next changes on its own: a sample goes stale, a plan
    /// cell or the minutes the agent has run read otherwise. Armed only while
    /// one can, so at most once a minute at rest. PRE-recv.
    AgentHudExpiry,
    /// 1 s activity-monitor rollover. Armed only while `show_activity`.
    /// POST-recv timer.
    ActivityRollover,
    /// Watcher-driven listing-refresh trailing-debounce (`should_fire_refresh`).
    /// PRE-recv timer.
    RefreshQuiet,
    /// A config file heard of is looked at again, to be read once it stays as
    /// it is (`config/settle.rs`). Armed only while one waits. PRE-recv.
    ConfigWhole,
    /// ~150 ms MCP context-write debounce. Armed while `context_dirty`.
    /// POST-recv timer.
    ContextWrite,
    /// Restore banner-settle (2 s) before sending `/resume <sid>`. The
    /// absolute instant lives per-tab in `pending_resume_send`. PRE-recv.
    RestoreSettle,
    /// Resume enter-delay (300 ms) before submitting `/resume`. Per-tab in
    /// `pending_resume_send`. PRE-recv.
    ResumeEnter,
    /// What a tab holds from before its program ran waits no longer for it to
    /// say how it wants its input (`pane::early`). Armed only while a landed
    /// tab holds some. PRE-recv.
    HeldInput,
    /// Resume verify tick (1 s): re-check that the `/resume` actually
    /// submitted and retry the `\r` if not. Per-tab in
    /// `pending_resume_send`. PRE-recv.
    ResumeVerify,
    /// ~1 Hz tick for a streaming capture / running-`:task` viewer's
    /// elapsed-timer title. Armed only while such a view is live
    /// (`capture_tick_should_arm`), disarmed the instant it finishes. Nothing
    /// else wakes the loop to advance the displayed seconds on a quiet child.
    /// POST-recv (like `ActivityRollover`).
    CaptureTick,
    /// Wake to flip a Working tab to Idle once its `last_output_at` is older
    /// than `AGENT_ACTIVE_WINDOW`. Armed at the earliest such flip across agent
    /// tabs, disarmed when none is Working. PRE-recv (`settle_agent_activity`).
    AgentIdle,
    /// ~4 Hz tick that advances the "spicy pulse" animation frame while ≥1
    /// agent tab is Working. Disarmed when all tabs are quiet, so idle stays 0
    /// dps. PRE-recv (`settle_agent_activity`).
    AgentAnim,
    /// which-key chord-hint popup: wake once, `chord_hint_delay_ms` after a
    /// chord is armed, to show the continuations popup if it's still pending.
    /// Armed from `view.chord_hint_due`, disarmed when the chord resolves.
    /// POST-recv (`settle_chord_hint`).
    ChordHint,
    /// Lua runaway soft-threshold: wake `LUA_RUNAWAY_SOFT` after an in-flight
    /// Lua job started to raise the "keep waiting? [y/N]" modal. Armed only
    /// while a job is in-flight and un-prompted, so idle stays 0 dps. PRE-recv
    /// (`settle_lua_runaway`).
    LuaRunaway,
    /// Visual bell: a short tick that advances the spice-heat border pulse
    /// while a flash is active, then clears it. Armed only while
    /// `view.visual_bell.is_some()`, disarmed the instant it decays — so idle
    /// stays 0 dps. PRE-recv (`settle_visual_bell`).
    VisualBell,
    /// Crash-sufficient autosave: debounced session save. Armed
    /// `AUTOSAVE_DEBOUNCE` after a session-relevant change
    /// (tab/cwd/vsplit/project-home/geometry); fires once when the quiet window
    /// elapses, then disarms. Never armed while the session is clean, so idle
    /// stays 0 dps. PRE-recv (`settle_autosave`).
    Autosave,
    /// Scrape fallback: wake to run a one-shot screen scan after an agent tab
    /// with detection rules has been quiet for `SCRAPE_QUIET_WINDOW`. Re-armed
    /// on output; disarmed when scan fires or no dirty tab remains. PRE-recv
    /// (`settle_scrape_quiet`).
    ScrapeQuiet,
    /// Deferred terminal scrollback snapshot: wake `SCROLL_SETTLE` after `^a v`
    /// (or a `spyc_history` wheel gesture) so in-flight pty bytes land before
    /// the snapshot. Replaces three inline 10 ms sleeps that stalled the loop
    /// from an input event. Armed only while a snapshot is pending. PRE-recv
    /// (`settle_pane_scroll`).
    PaneScrollSettle,
    /// `wait_for_scope_clear`: wake at the earliest parked scope-waiter's
    /// deadline so a timeout fires with no other activity. Armed only while a
    /// waiter is parked, disarmed when none remain — idle stays 0 dps. PRE-recv
    /// (`settle_scope_waiters`).
    ScopeWait,
    /// #544: wake to look at a shell tab's foreground for an agent starting,
    /// stopping or exiting, a moment after its output. Armed only while a look
    /// is pending, so idle stays 0 dps. PRE-recv (`settle_shell_agents`).
    ShellAgentLook,
    /// #1098: wake `HELD_DRAG_LIMIT` after a live pane drag's last mouse event
    /// to drop it. Armed only while one is live. PRE-recv (`settle_held_drag`).
    HeldDrag,
    /// #2871: wake when a held label is to be drawn as held, then
    /// `HELD_DRAG_LIMIT` after its drag's last mouse event to drop it. Armed only
    /// while a label is held. PRE-recv (`settle_held_label`).
    HeldLabel,
    /// #2644: when a pane has kept a smaller size long enough for its program to be told
    /// (`Pane::fit`). Armed only while one is held. PRE-recv (`settle_pane_sizes`).
    PaneSize,
    /// The status bar's simmering pepper: wake when cooking outlasts its
    /// grace, then each frame. Armed only while a worker cooks, so idle stays
    /// 0 dps. PRE-recv (`settle_cooking`).
    Cooking,
    /// The steps of the start that the tab in view waits for: wake once it has
    /// lasted long enough to be shown, then for each frame that moves, or once a
    /// second where only its seconds do. Armed only while that tab is in view
    /// and starting, so idle stays 0 dps. PRE-recv (`settle_start_steps`).
    StartSteps,
    /// The prompt row says anew how much of `spyc` has come to a host that a folder,
    /// `F` or `L` waits for: 4 Hz. Armed only while one does, or while a folder on a
    /// host is slow to open, so idle stays 0 dps. PRE-recv (`settle_spyc_on_its_way`).
    SpycOnItsWay,
    /// When the soonest busy jar may be asked again for its upgrade
    /// (`app::jar_upgrades`). Armed only while a busy jar waits. PRE-recv.
    JarUpgradeRetry,
    /// When to say that starts wait for a slow `spyc-jar`
    /// (`app::pane_starts`). Armed only while one does. PRE-recv.
    StoreNotice,
    /// When an accepted `spyc/upgrade` waits no longer for its answer to be
    /// written (`app/detach/upgrade_answer.rs`). Armed only while one is due.
    /// PRE-recv.
    UpgradeAnswer,
    /// When a `^d`, `:upgrade` or another spyc's request stops waiting for a
    /// tab that is starting (`app/detach/start_wait.rs`). Armed only while one
    /// waits. PRE-recv.
    StartWait,
    /// When a first `^d`'s message lapses (`app/detach/asks_first.rs`). Armed
    /// only while it shows. PRE-recv.
    DetachAsk,
    /// When a `^d` that waits for a program to read its input looks again
    /// (`app/detach/read_wait.rs`). Armed only while one waits. PRE-recv.
    ReadWait,
    /// When to say in the prompt row that a folder is still opening
    /// (`app/navigate/opening.rs`). Armed only while one is and it isn't said.
    /// PRE-recv.
    FolderNotice,
    /// When a `W l`'s list waits no longer for its times
    /// (`app/worktree_picker.rs`). Armed only while one does. PRE-recv.
    WorktreeList,
    /// When the question before a copy replaces files may take a yes, as no key came for a
    /// while (`App::settle_question_waits`). Armed only while it is up and leaves keys out.
    /// PRE-recv, and as a frame is drawn.
    QuestionWait,
    /// #1865: wake every 12 hours to make the running tabs' SSH-agent links
    /// again, before a cleaner of the temporary directory takes them. Armed
    /// only while there is an agent and a running tab; it draws nothing.
    /// PRE-recv (`settle_ssh_links`).
    SshLinks,
    /// A frame that only shows output, held for its pace (`run/pace.rs`).
    /// Armed only while one is owed, so idle stays 0 dps. PRE-recv.
    PaneFrame,
    /// The agent board: wake when an age on it next reads differently, at most
    /// once a minute. Armed only while the board is in view, so a closed one
    /// costs nothing. PRE-recv (`settle_agent_board`).
    AgentBoard,
    /// The remote hosts picker: wake to look at its hosts again, at most once a
    /// second. Armed only while it is in view and a host on it is connected, or on
    /// its way to be. PRE-recv (`settle_remote_hosts`).
    RemoteHosts,
    /// When the hint that names `Shift-PgUp` goes (`app/pane_history_key.rs`).
    /// Armed only while it shows, once in a run. PRE-recv.
    PaneHistoryHint,
    /// When the tab in view may be asked again which folder it is in, its program
    /// having printed something since the last time. Armed only while a frame
    /// owes that look. PRE-recv (`settle_tab_folder`).
    TabFolder,
}

/// Run()-local deadline scheduler. **Advisory** — it only computes the
/// `recv_timeout` wait from the set of armed deadlines; it never fires a timer
/// (the loop's existing predicates do, against the threaded `now`). No thread,
/// no channel. Each consumer disarms its deadline when inactive.
pub struct Scheduler {
    armed: Vec<(Instant, Deadline)>,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self { armed: Vec::new() }
    }

    /// Arm or re-arm `which` at `when` (replaces any existing entry — an
    /// idempotent re-arm).
    pub fn arm(&mut self, which: Deadline, when: Instant) {
        self.armed.retain(|(_, d)| *d != which);
        self.armed.push((when, which));
    }

    /// Disarm a deadline (its timer is no longer relevant).
    pub fn disarm(&mut self, which: Deadline) {
        self.armed.retain(|(_, d)| *d != which);
    }

    /// When `which` is armed for.
    #[cfg(test)]
    pub fn at(&self, which: Deadline) -> Option<Instant> {
        let armed = self.armed.iter().find(|(_, d)| *d == which);
        armed.map(|(t, _)| *t)
    }

    /// Earliest armed instant, or `None` when nothing is armed.
    pub fn next(&self) -> Option<Instant> {
        self.armed.iter().map(|(t, _)| *t).min()
    }
}

/// Arm `RestoreSettle`/`ResumeEnter`/`ResumeVerify` at the earliest
/// pending resume across every tab in `tab_sets`, or disarm when none is pending. The
/// absolute fire instants already live per-tab in `pending_resume_send`;
/// the scheduler only needs the min so the wait can wake for it (the
/// floor dominates when a pane is present, so this is byte-identical on
/// the real restore path — it only tightens the no-pane edge).
/// Re-scanned every iteration since `Text → Enter → Verify` transitions
/// change which is pending.
pub fn arm_resume_deadlines<'a>(
    scheduler: &mut Scheduler,
    tab_sets: impl IntoIterator<Item = &'a PaneTabs>,
) {
    use crate::pane::tabs::PendingResumeSend;
    let mut settle: Option<Instant> = None;
    let mut enter: Option<Instant> = None;
    let mut verify: Option<Instant> = None;
    for tabs in tab_sets {
        // A starting tab's goes once its pane has landed, which wakes the loop.
        for entry in tabs.tabs().iter().filter(|e| !e.pane.starting()) {
            match &entry.info.pending_resume_send {
                Some(PendingResumeSend::Text { after, .. }) => {
                    settle = Some(settle.map_or(*after, |m: Instant| m.min(*after)));
                }
                Some(PendingResumeSend::Enter { after, .. }) => {
                    enter = Some(enter.map_or(*after, |m: Instant| m.min(*after)));
                }
                Some(PendingResumeSend::Verify { after, .. }) => {
                    verify = Some(verify.map_or(*after, |m: Instant| m.min(*after)));
                }
                None => {}
            }
        }
    }
    match settle {
        Some(t) => scheduler.arm(Deadline::RestoreSettle, t),
        None => scheduler.disarm(Deadline::RestoreSettle),
    }
    match enter {
        Some(t) => scheduler.arm(Deadline::ResumeEnter, t),
        None => scheduler.disarm(Deadline::ResumeEnter),
    }
    match verify {
        Some(t) => scheduler.arm(Deadline::ResumeVerify, t),
        None => scheduler.disarm(Deadline::ResumeVerify),
    }
}
