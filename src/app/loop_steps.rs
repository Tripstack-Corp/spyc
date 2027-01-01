//! Small, self-contained steps of the `App::run` event loop, in the
//! descendant-module `impl App` pattern (like `streaming.rs` / `sources.rs` /
//! `agent_status.rs`). The order the loop calls them in is one of its
//! invariants. Methods that drive a redraw return a `bool`/tuple the caller
//! folds into `needs_draw` / `draw_reason` (kept loop-side so the draw-reason
//! precedence stays visible at the call sites).

use std::time::{Duration, Instant};

use super::{App, ChordHint, Deadline, RunCtx, arm_resume_deadlines, state};

impl App {
    /// One-shot full-repaint bookkeeping at the top of each iteration.
    /// Returns `(needs_draw, pending_clear)`. Force a redraw when the pager
    /// opens over a live pane (the pane stops rendering and its stale cells
    /// need clearing — but via a forced draw, not `terminal.clear()`, which
    /// would flash). A pending `needs_full_repaint` additionally requests a
    /// screen clear (`pending_clear`) consumed by the render block.
    pub(crate) fn step_pager_repaint(&mut self) -> (bool, bool) {
        // Force a draw when the pager opens over a live pane (the pane stops
        // rendering, so its stale cells need clearing — via a forced draw, not
        // `terminal.clear()`, which would flash).
        let pager_just_opened = self.view.project().pager.is_some()
            && self.runtime.project().pane_tabs.is_some()
            && !self.view.pager_was_open;
        self.view.pager_was_open = self.view.project().pager.is_some();
        // A pending full repaint also requests a screen clear.
        let pending_clear = self.view.needs_full_repaint;
        self.view.needs_full_repaint = false;
        (pager_just_opened || pending_clear, pending_clear)
    }

    /// Snapshot the active pane's routing flags into the Model, AFTER the drain +
    /// `mark_exited` finalized `is_closed` and BEFORE `recv`. `route_snapshot`
    /// reads this instead of the live host, decoupling key routing from the
    /// Runtime. The only mutators of these flags (scroll-mode key handlers /
    /// child-exit drain) run either before this point or strictly after
    /// `route_snapshot`, so the value is what a live read there would give.
    pub(crate) fn snapshot_pane_routing(&mut self) {
        self.state.active_project_mut().pane.pane_snapshot =
            self.runtime.project().pane_tabs.as_ref().map_or_else(
                state::PaneSnapshot::default,
                |t| state::PaneSnapshot {
                    is_scrolling: t.active().is_scrolling(),
                    is_closed: t.active().is_closed(),
                },
            );
        // Re-derive `state.focus` from the live surfaces here, at the same
        // loop-top seam and for the same reason: so the value `route_snapshot`
        // reads next is always current. Most pager opens never set focus and
        // closes leave it stale; this makes `state.focus` authoritative without
        // bookkeeping at every open/close site. The non-`Pane` discriminant is
        // what decides a key between the editor and a modal pager over it.
        self.recompute_focus();
    }

    /// 1 Hz safety-net git poll — converges within a second when FSEvents
    /// misses an atomic-rename `.git/index` replace. It asks for a look
    /// (`app::git_look`), which wakes the loop again only when something
    /// changed, so idle dps stays 0. Also arms/disarms the advisory `GitPoll`
    /// deadline. Returns whether a redraw is needed.
    pub(crate) fn poll_git_cadence(&mut self, now_pre: Instant, ctx: &mut RunCtx) -> bool {
        let mut needs_draw = false;
        let git_poll_interval = Duration::from_secs(1);
        if self.state.any_git_repo()
            && now_pre.duration_since(ctx.last_git_poll) >= git_poll_interval
        {
            ctx.last_git_poll = now_pre;
            if self.state.poll_git_state() {
                needs_draw = true;
            }
        }
        // Arm/disarm GitPoll to reflect git_info presence (advisory — the
        // predicate above fires it against now_pre).
        if self.state.any_git_repo() {
            ctx.scheduler
                .arm(Deadline::GitPoll, ctx.last_git_poll + git_poll_interval);
        } else {
            ctx.scheduler.disarm(Deadline::GitPoll);
        }
        needs_draw
    }

    /// Execute writable MCP commands the recv arm buffered into `mcp_pending`,
    /// each in the project it acts on (`route_mcp_request`, #99), replying on
    /// each one-shot Sender. Kept at its early loop position so a
    /// queued request never sits behind a TUI-tearing ForegroundExec and
    /// breaches the client's 5 s timeout. `execute_mcp_command` writes the
    /// context file synchronously, then `reply.send` — preserving
    /// single-connection read-after-write. Returns whether a redraw is needed:
    /// an agent's reads and its tool tally change only the activity overlay.
    pub(crate) fn drain_mcp_pending(&mut self, ctx: &mut RunCtx) -> bool {
        let mut needs_draw = false;
        for req in std::mem::take(&mut ctx.mcp_pending) {
            // `mcp_reqs` is bumped per-tool in the `ToolCalled` arm (one is sent
            // for every tools/call), so it's not counted here — that would
            // double-count writable commands, which arrive as their own command
            // *in addition to* a `ToolCalled`.
            needs_draw |= self.view.show_activity || !req.command.only_reads();
            self.route_mcp_request(req);
        }
        needs_draw
    }

    /// Drain the git-worker results the recv arm buffered into `git_pending`.
    /// Stale results (the user navigated past them) are discarded via the
    /// generation counter inside `ingest_git_result`; matching results refill
    /// the raw-status cache and recompute git_files / git_info against the
    /// *current* listing dir. SOLE apply/count/take site. Sets `context_dirty`
    /// when a result lands (git_branch / dirty flag may have changed). Returns
    /// whether a redraw is needed (the caller uses `draw_reason = 2`).
    pub(crate) fn drain_git_pending(&mut self, ctx: &mut RunCtx) -> bool {
        let mut needs_draw = false;
        for result in std::mem::take(&mut ctx.git_pending) {
            if self.ingest_git_result(result) {
                needs_draw = true;
                self.view.project_mut().context_dirty = true;
            }
        }
        needs_draw
    }

    /// Activity monitor: roll over the 1-second window — snapshot the per-second
    /// counters, reset accumulators, refresh proc stats. Returns
    /// `activity_only_draw`: true when a counter or the uptime shown changed and
    /// the frame wasn't already dirty, so the overlay refresh draws without being counted in the
    /// stats (which would oscillate). The caller folds it into `needs_draw`.
    pub(crate) fn roll_activity_window(&mut self, now_post: Instant, needs_draw: bool) -> bool {
        if !self.view.show_activity
            || now_post.duration_since(self.view.activity.last_tick) < Duration::from_secs(1)
        {
            return false;
        }
        // Snapshot the live counters/peaks and reset the accumulators. `roll`
        // reports whether any *counter* changed; if so and the frame wasn't
        // already dirty, draw once to refresh the overlay — but don't count
        // that draw in the stats (it would oscillate).
        let last = self.view.activity.last_tick;
        let changed = self.view.activity.roll(now_post);
        // `up:` reads otherwise each second for an hour, then each minute.
        let started = self.view.started_at;
        let up = |at: Instant| super::util::format_uptime(at.duration_since(started).as_secs());
        let activity_only_draw = (changed || up(last) != up(now_post)) && !needs_draw;
        // Refresh process stats (RSS / thread count) on the same 1 s cadence.
        // Hidden inside the A-monitor tick so callers without it open pay zero
        // cost.
        self.refresh_process_stats();
        activity_only_draw
    }

    /// Have the tab in view show the folder its program is in, as last looked up,
    /// and look again when a frame owes that (`pane::tabs`). Whether the folder
    /// shown changed.
    pub(super) fn settle_tab_folder(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        let found = self.loop_waker(super::Wake::TabFolder);
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            ctx.scheduler.disarm(Deadline::TabFolder);
            return false;
        };
        let tab = tabs.active_tab_mut();
        let moved = tab.land_live_cwd();
        if tab.live_cwd_due().is_some_and(|at| at <= now) {
            tab.look_for_cwd(now, found);
        }
        match tab.live_cwd_due() {
            Some(at) => ctx.scheduler.arm(Deadline::TabFolder, at),
            None => ctx.scheduler.disarm(Deadline::TabFolder),
        }
        moved
    }

    /// Re-arm the post-recv advisory deadlines. ActivityRollover (when the
    /// A-monitor is shown — it's a status-corner overlay, so with no pane the
    /// floor is None and this deadline is the only thing waking the rollover)
    /// and CaptureTick (the ~1 Hz elapsed-timer tick for a streaming capture /
    /// `:task` viewer).
    pub(crate) fn arm_post_recv_deadlines(&self, now_post: Instant, ctx: &mut RunCtx) {
        if self.view.show_activity {
            ctx.scheduler.arm(
                Deadline::ActivityRollover,
                self.view.activity.last_tick + Duration::from_secs(1),
            );
        } else {
            ctx.scheduler.disarm(Deadline::ActivityRollover);
        }
        if self.capture_tick_should_arm() {
            ctx.scheduler
                .arm(Deadline::CaptureTick, now_post + Duration::from_secs(1));
        } else {
            ctx.scheduler.disarm(Deadline::CaptureTick);
        }
    }

    /// Settle the which-key chord-hint popup. When the hint delay has elapsed
    /// (`chord_hint_due` reached) and a chord is *still* pending, build the
    /// popup from the resolver's rows and dirty the frame; then
    /// arm/disarm the `ChordHint` wake from `chord_hint_due` so the loop sleeps
    /// exactly until the popup is due (and not at all once it has shown or the
    /// chord resolved). POST-recv, alongside the other advisory deadlines.
    pub(crate) fn settle_chord_hint(&mut self, now_post: Instant, ctx: &mut RunCtx) {
        if let Some(due) = self.view.chord_hint_due
            && now_post >= due
        {
            self.view.chord_hint_due = None;
            if self.state.resolver.is_pending() {
                let title = self
                    .state
                    .resolver
                    .pending_display()
                    .map_or_default(|s| s.trim_end_matches('-').to_string());
                let prefix = self.state.resolver.prefix_keys().unwrap_or("");
                let hint = ChordHint::of_chord(title, prefix, self.chord_groups());
                if hint.is_some() {
                    self.view.chord_hint = hint;
                    ctx.draw.mark(3);
                }
            }
        }
        match self.view.chord_hint_due {
            Some(due) => ctx.scheduler.arm(Deadline::ChordHint, due),
            None => ctx.scheduler.disarm(Deadline::ChordHint),
        }
    }

    /// Pre-recv session-restore handling. Send any deferred `/resume <sid>` for
    /// restored tabs whose banner has settled, and arm the
    /// RestoreSettle/ResumeEnter deadlines.
    pub(crate) fn handle_restore_resumes(&mut self, now_pre: Instant, ctx: &mut RunCtx) {
        self.send_pending_resumes(now_pre);
        // Arm RestoreSettle/ResumeEnter at the earliest pending resume across
        // every project's tabs so the wait can wake for it.
        arm_resume_deadlines(
            &mut ctx.scheduler,
            self.runtime.every_tab_set().map(|(_, tabs)| tabs),
        );
        let tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        match tabs.filter_map(|e| e.pane.held_until()).min() {
            Some(until) => ctx.scheduler.arm(Deadline::HeldInput, until),
            None => ctx.scheduler.disarm(Deadline::HeldInput),
        }
    }

    /// Post-recv MCP context-file write. Event-driven via `context_dirty`,
    /// throttled by a 150 ms min-interval and SUPPRESSED during the 300 ms
    /// typing-burst window (so claude's input echo isn't yanked by an mtime
    /// change mid-keystroke). Also arms/disarms the advisory `ContextWrite`
    /// deadline at the predicate edge. No redraw (the write is invisible).
    pub(crate) fn maybe_write_context(&mut self, now_post: Instant, ctx: &mut RunCtx) {
        let picks = self.state.cur().picks.fingerprint();
        let view = self.view.project_mut();
        if std::mem::replace(&mut view.picks_seen, picks) != picks {
            view.context_dirty = true;
        }
        let typing_burst = ctx
            .last_input_at
            .is_some_and(|t| now_post.duration_since(t) < Duration::from_millis(300));
        if self.view.project().context_dirty
            && !typing_burst
            && now_post.duration_since(ctx.last_context_write) >= Duration::from_millis(150)
        {
            self.write_context();
            ctx.last_context_write = now_post;
            self.view.project_mut().context_dirty = false;
            ctx.scheduler.disarm(Deadline::ContextWrite);
        }
        // Arm ContextWrite at the predicate edge (the later of the 150 ms
        // min-interval and the 300 ms typing-burst suppressor) while dirty;
        // disarm once written.
        if self.view.project().context_dirty {
            let edge = (ctx.last_context_write + Duration::from_millis(150)).max(
                ctx.last_input_at
                    .map_or(ctx.last_context_write, |t| t + Duration::from_millis(300)),
            );
            ctx.scheduler.arm(Deadline::ContextWrite, edge);
        } else {
            ctx.scheduler.disarm(Deadline::ContextWrite);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monitor off → the rollover is a no-op (no overlay-only draw, counters
    /// untouched) even when the window has elapsed.
    #[test]
    fn roll_activity_window_off_is_noop() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.view.show_activity = false;
            app.view.activity.live.draws = 7;
            app.view.activity.last_tick =
                Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
            let only = app.roll_activity_window(Instant::now(), false);
            assert!(!only);
            assert_eq!(
                app.view.activity.live.draws, 7,
                "monitor off → counters untouched"
            );
        });
    }

    /// Monitor on, window elapsed, a counter changed, frame not already dirty
    /// → signals an overlay-only draw and resets the accumulators.
    #[test]
    fn roll_activity_window_signals_and_resets_on_change() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.view.show_activity = true;
            app.view.activity.live.draws = 5; // differs from snap (0) → changed
            app.view.activity.last_tick =
                Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
            let only = app.roll_activity_window(Instant::now(), false);
            assert!(
                only,
                "changed counter + not already dirty → overlay-only draw"
            );
            assert_eq!(app.view.activity.live.draws, 0, "accumulators reset");
            assert_eq!(
                app.view.activity.snap.draws, 5,
                "snapshot captured the window value"
            );
        });
    }

    /// Frame already dirty → no extra overlay-only draw (avoids oscillation),
    /// but the rollover still snapshots + resets.
    #[test]
    fn roll_activity_window_no_signal_when_already_dirty() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.view.show_activity = true;
            app.view.activity.live.draws = 5;
            app.view.activity.last_tick =
                Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
            let only = app.roll_activity_window(Instant::now(), true);
            assert!(!only);
            assert_eq!(
                app.view.activity.live.draws, 0,
                "rollover resets even when already dirty"
            );
        });
    }

    /// The time spyc has run is on the list too: it is drawn as it comes to read
    /// otherwise, whatever the counters say, and left alone when it doesn't
    /// (#2795).
    #[test]
    fn the_time_spyc_has_run_is_drawn_as_it_changes() {
        let now = RunCtx::for_test().last_refresh;
        let ago = |secs| now.checked_sub(Duration::from_secs(secs));
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.view.show_activity = true;
            // `1m 30s`, then `2h 00m`.
            for (ran, drawn) in [(90, true), (2 * 3600 + 30, false)] {
                app.view.started_at = ago(ran).unwrap();
                app.view.activity.last_tick = ago(2).unwrap();
                assert_eq!(app.roll_activity_window(now, false), drawn);
            }
        });
    }

    /// No git repo → no poll (no redraw) and the GitPoll deadline is disarmed
    /// (nothing else armed, so the scheduler has no next deadline).
    #[test]
    fn poll_git_cadence_disarms_without_git() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            assert!(
                app.state.active_project().left.git.info.is_none(),
                "tmpdir is not a git repo"
            );
            let mut ctx = RunCtx::for_test();
            let needs = app.poll_git_cadence(Instant::now(), &mut ctx);
            assert!(!needs, "no git → no redraw");
            assert!(ctx.scheduler.next().is_none(), "no git → GitPoll disarmed");
        });
    }
}
