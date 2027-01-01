//! The two phases `App::run` goes through on every iteration before it
//! blocks on `recv`, in order: land what the workers finished, then run the
//! timer-driven settles and reconciles. Each body is the loop slice it
//! replaced, so the ordering the comments describe still holds, and each step
//! still marks its own redraw reason where it runs.

use crate::Tui;

use super::{App, ForegroundExec, RunCtx};

impl App {
    /// A landing that hands back effects: the frame marked when it changed
    /// it, and its effects run.
    fn take_landing(
        &mut self,
        (draw, effects): (bool, Vec<super::Effect>),
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) {
        if draw {
            ctx.draw.mark(3);
        }
        if !effects.is_empty() {
            self.run_effects(effects, terminal, foreground_exec);
        }
    }

    /// What pager streams and files being read have brought, then what that
    /// settles: the `y` that waited for the last of a file, and the views closed
    /// since the last pass, with those a file still lands in, held to what
    /// closed views may hold together.
    fn land_pager_streams(
        &mut self,
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) {
        if self.drain_pager_stream() {
            ctx.draw.mark(3);
        }
        let copies = self.land_due_copies();
        self.take_landing(copies, ctx, terminal, foreground_exec);
        self.settle_closed_views();
    }

    /// What a session's jars and disks answered, and the folder spyc started in.
    fn land_sessions(
        &mut self,
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) {
        // A `-r` picker session's jars answered (woke via
        // `Wake::SessionsJudged`): its row, and a pick that waited on it.
        let landed = self.apply_sessions_judged();
        self.take_landing(landed, ctx, terminal, foreground_exec);
        // So did a folder of the session a restore waits for.
        let landed = self.apply_places_looked();
        self.take_landing(landed, ctx, terminal, foreground_exec);
        // And the folder spyc started in (woke via `Wake::Launch`).
        if self.apply_launch_read() {
            ctx.draw.mark(3);
        }
    }

    /// Land every off-thread result that arrived since the last iteration:
    /// streaming sources, worker outcomes, pager streams, pane output. Each
    /// landing is drained regardless of which wake survived coalescing.
    pub(super) fn drain_landed_work(
        &mut self,
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) {
        ctx.question_up = self.question_up();
        // Drain the streaming pull sources (streaming.rs), which wake the
        // channel themselves (`Wake::Sink`). Each returns whether it needs a
        // redraw.
        // A worker that panicked, said once.
        if self.show_worker_panics() {
            ctx.draw.mark(3);
        }
        // What spyc's stderr received (woke via `Wake::Stderr`): the status
        // bar's `⚠N`, and an open `:stderr` pager.
        if self.apply_stderr() {
            ctx.draw.mark(3);
        }
        if self.drain_pending_capture() {
            ctx.draw.mark(3);
        }
        if self.drain_background_tasks() {
            ctx.draw.mark(3);
        }
        if self.refresh_task_viewer() {
            ctx.draw.mark(3);
        }

        // Drain any off-thread agent-status resolve that landed (it woke us via
        // `Message::Wake(Wake::AgentStatus)`). Done HERE, in the always-run
        // scan — not in `active_agent_status` — because the status bar (and
        // thus `active_agent_status`) is skipped on the overlay / top-pager
        // render paths; draining only there would leave the landing full and
        // this nudge would busy-spin. Applying the result updates the cache so
        // the next render shows the short-id.
        if self.apply_landed_agent_status() {
            ctx.draw.mark(3);
        }
        // Kick the off-thread refresh HERE (the &mut settle point), not from
        // the &self draw pass — the resolver spawns a worker that walks
        // `~/.claude/sessions`, which render must never do (render-purity
        // contract). No-ops fast when the cache is fresh or a walk is
        // already in flight.
        self.kick_agent_status_refresh();

        // Option B: drain a landed codex-session scan and pin uuids to
        // unpinned codex tabs, then re-arm a scan if any tab still needs one
        // (within its pin window) — same off-thread shape as agent-status
        // above. The status line names the conversation pinned.
        let pinned = self.apply_codex_session_pins();
        self.kick_codex_session_scan();

        // Drain any off-thread graveyard op (archive / restore / purge-all)
        // that landed (it woke us via `Message::Wake(Wake::Graveyard)`). Always
        // drained here — the landing holds the outcome regardless of which wake
        // survived coalescing; the apply does the flash + refresh.
        if pinned | self.apply_graveyard_outcomes() {
            ctx.draw.mark(3);
        }
        if self.apply_wiring_outcomes() | self.apply_skill_outcomes() {
            ctx.draw.mark(3);
        }

        // Archive mount / materialize / cleanup outcomes — same
        // unconditional pre-recv drain as the graveyard above. Mounting can
        // return effects (a materialize kicked by a mount, a pager open), so
        // the drain hands them back to be run.
        let landed = self.apply_archive_outcomes();
        self.take_landing(landed, ctx, terminal, foreground_exec);
        let landed = self.apply_file_outcomes();
        self.take_landing(landed, ctx, terminal, foreground_exec);

        // A middle-click clipboard read that landed (woke us via
        // `Message::Wake(Wake::ClipboardPaste)`). Routing runs here, against the
        // focus of *now* — see `apply_clipboard_pastes`.
        // A clipboard write that landed (woke us via
        // `Message::Wake(Wake::ClipboardCopy)`). It says how it went.
        // And what a copy or a move would replace, asked once the list has the keys.
        if self.apply_clipboard_writes() | self.offer_to_replace() {
            ctx.draw.mark(3);
        }

        let landed = self.apply_clipboard_pastes();
        self.take_landing(landed, ctx, terminal, foreground_exec);
        self.land_sessions(ctx, terminal, foreground_exec);

        // A jarred tab's pane, or a capture's host, landed (woke via
        // `Wake::PaneStart`).
        if self.apply_pane_starts()
            | self.apply_capture_starts()
            | self.apply_orphan_jars()
            | self.apply_orphan_discards()
            | self.apply_jar_upgrades()
            | self.apply_upgrade_looks()
            | self.apply_moved_starts()
            | self.apply_handover_starts()
            | self.apply_attach_releases()
            | self.apply_earlier_events()
        {
            ctx.draw.mark(3);
        }
        // An autosave landed (woke via `Wake::Autosave`): nothing to draw.
        self.apply_autosaves();
        // `J`'s default path landed (woke via `Message::Wake(Wake::JumpDefault)`),
        // or a picker's rows: the switcher's closed ones (`Wake::ClosedRows`) or
        // `W l`'s worktrees (`Wake::WorktreeRows`).
        if self.apply_jump_defaults() | self.apply_closed_rows() | self.apply_worktree_rows() {
            ctx.draw.mark(3);
        }
        // A make menu's Makefile was read (woke via `Wake::Makefile`).
        if self.apply_makefile_reads(terminal, foreground_exec) {
            ctx.draw.mark(3);
        }
        // A `:pane-info` read (`Wake::PaneInfo`) or a remote host's connect
        // (`Wake::Remote`) landed.
        if self.apply_pane_info_reads() | self.apply_remote_outcomes() | self.apply_remote_ends() {
            ctx.draw.mark(3);
        }
        // So did a step of an image pasted at an agent there.
        let landed = self.apply_far_images();
        self.take_landing(landed, ctx, terminal, foreground_exec);

        // Drain finished Lua runs (woke via `Message::Wake(Wake::Lua)`): apply the
        // requests the script produced, running any effects they translate to.
        let landed = self.handle_lua_done();
        self.take_landing(landed, ctx, terminal, foreground_exec);

        // Drain any off-thread inventory ops (yank/remove/clear/put) that landed.
        // A `p` that waited for them follows.
        if self.apply_inventory_outcomes() {
            ctx.draw.mark(3);
        }
        let put = self.take_due_put();
        self.take_landing((false, put), ctx, terminal, foreground_exec);

        // Mermaid render+open results (woke us via `Message::Wake(Wake::Image)`) —
        // surface success/failure in the pager status line — and away recaps
        // (`Wake::AwayRecap`), flashed if their tab is still in view, and the
        // listing too large to watch whole (`Wake::WatchedFlat`). All run.
        if self.apply_image_outcomes() | self.apply_away_recaps() | self.apply_watch_notes() {
            ctx.draw.mark(3);
        }

        // Vsplit preview reloads (woke us via `Message::Wake(Wake::PreviewReload)`) —
        // install the rebuilt right-column view, preserving scroll. Always
        // drained here; the apply re-kicks if a save landed mid-render. And a
        // look at a repository's files that found something new
        // (`Wake::GitLook`), before the flush that sends the walk it asks for. Last,
        // a markdown page laid out for another width (`Wake::PagerStream`).
        if self.apply_preview_reloads() | self.apply_git_looks() | self.settle_outlines() {
            ctx.draw.mark(3);
        }

        // Off-thread MCP worktree ops (woke via `Message::Wake(Wake::WorktreeJob)`) —
        // re-apply refresh+context on the loop, then reply to the client.
        if self.apply_worktree_outcomes() {
            ctx.draw.mark(3);
        }

        // F-finder: drain any candidate batches the walker worker has pushed
        // since the last tick, updating lines only when the top results change.
        if self.drain_find_picker() {
            ctx.draw.mark(3);
        }

        // Resolve an in-flight git-view (deferred mount): mount the overlay
        // on first content, or flash "no changes" on an empty result. Runs
        // before the unified drain so a just-mounted stream is a no-op there
        // this tick.
        if self.drain_pending_git_view() {
            ctx.draw.mark(3);
        }

        // The unified pager-stream drain (the `pager_stream` abstraction
        // grep / git-view / transcript collapse onto). A no-op while no
        // stream is active; id-gated against the live pager's `stream_id`.
        self.land_pager_streams(ctx, terminal, foreground_exec);

        // Pre-recv pane-output scan: drain every tab + overlay, flip the
        // background-tab divider glyph, mark exited tabs (see
        // `drain_pane_output` — clear_wake/drain_output CAS lives there).
        let (pane_draw, pane_reason) = self.drain_pane_output();
        if pane_draw {
            ctx.draw.mark(pane_reason);
        }
        // A tab that shows this session's own screen (`own_screen`), and one
        // whose jar ended its lease, taken back (`pane_starts`).
        if self.let_own_screen_go(terminal) | self.retake_lapsed_tabs() {
            ctx.draw.mark(3);
        }

        // Snapshot the active pane's routing flags into the Model, AFTER the
        // drain + `mark_exited` finalized `is_closed` and BEFORE `recv` (see
        // `snapshot_pane_routing`).
        self.snapshot_pane_routing();
        // Whatever changed the tab, its screen, the image or the size came before.
        self.kick_paste_preview();
        // The long searches in tables come after the rows they may go on in.
        if self.apply_agent_hud_updates() | self.apply_claim_looks() | self.settle_table_searches()
        {
            ctx.draw.mark(3);
        }
    }

    /// What each agent is doing, and the views that show it, each step after
    /// the ones it reads.
    fn settle_agents(
        &mut self,
        now_pre: std::time::Instant,
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) {
        // #544: a shell tab's agent, from its foreground, before the scrape and
        // activity settles below ask which agent each tab runs.
        if self.settle_shell_agents(now_pre, ctx) {
            ctx.draw.mark(3);
        }

        // Viewport scan: bounded Codex delay; other agents wait for quiet. Runs
        // BEFORE settle_agent_activity so scrape_status is fresh. Armed only
        // while a dirty tab exists ⇒ idle stays 0 dps.
        if self.settle_scrape_quiet(now_pre, ctx) {
            ctx.draw.mark(3);
        }

        // Derive each agent tab's Working/Idle from the `last_output_at`
        // stamped in `drain_pane_output`, advance the spicy pulse frame, and
        // arm AgentIdle (flip Working→Idle) + AgentAnim (pulse while working).
        // Idle when all tabs quiet ⇒ both disarmed ⇒ 0 dps preserved (see
        // `settle_agent_activity`).
        let (agent_draw, agent_fx) = self.settle_agent_activity(now_pre, ctx);
        if agent_draw {
            ctx.draw.mark(3);
        }
        if !agent_fx.is_empty() {
            self.run_effects(agent_fx, terminal, foreground_exec);
        }
        // The agent board in view shows what that walk settled, the remote hosts
        // how each stands, the tab in view the folder it is in.
        if self.settle_agent_board(now_pre, ctx)
            | self.settle_remote_hosts(now_pre, ctx)
            | self.settle_tab_folder(now_pre, ctx)
        {
            ctx.draw.mark(3);
        }

        let hud_fx = self.settle_agent_hud(now_pre, ctx);
        self.run_effects(hud_fx, terminal, foreground_exec);
    }

    /// The pre-`recv` timers, debounces and reconciles, against one clock read.
    /// Runs after [`Self::drain_landed_work`], which several of them depend on.
    pub(super) fn settle_before_recv(
        &mut self,
        ctx: &mut RunCtx,
        terminal: &mut Tui,
        foreground_exec: &ForegroundExec,
    ) {
        // One clock read for all PRE-recv timers (send_pending_resumes /
        // watcher-stamp / refresh / git poll). POST-recv timers (activity
        // rollover, context-write) use `now_post` captured after recv returns.
        let now_pre = std::time::Instant::now();

        // Session-restore: deferred `/resume` sends (see
        // `handle_restore_resumes`).
        self.handle_restore_resumes(now_pre, ctx);
        self.settle_question_waits(now_pre, ctx);

        // Each tab's jar told what it holds, where that changed.
        self.settle_jar_info();
        if self.settle_stopped_programs() {
            ctx.draw.mark(3);
        }

        // An agent to wire and the questions a worker's look came to, each
        // held while another prompt was open.
        if self.offer_older_upgrade() | self.offer_waiting_wiring() | self.offer_take_session() {
            ctx.draw.mark(3);
        }
        // Jars no spyc owns: looked for once startup settles, and offered once
        // nothing else is asked (`app::orphan_jars`).
        if self.settle_orphan_jars() | self.offer_orphan_jars() {
            ctx.draw.mark(3);
        }

        // A `^d`, `:upgrade` or another spyc's request that waited for a tab to
        // start goes on, after the questions above, which are answered first
        // (`app/detach/start_wait.rs`), and so does a `^d` that waited for a
        // program to read its input (`app/detach/read_wait.rs`).
        // Then the message a first `^d` asks with lapses.
        if self.settle_waiting_detach(now_pre, ctx) {
            ctx.draw.mark(3);
        }

        // Drain buffered FsEvents + run the trailing-debounce listing
        // refresh (see `ingest_fs_and_maybe_refresh`).
        if self.ingest_fs_and_maybe_refresh(now_pre, ctx) {
            ctx.draw.mark(3);
        }
        // 1 Hz safety-net git poll + GitPoll deadline arming (see
        // `poll_git_cadence`).
        if self.poll_git_cadence(now_pre, ctx) {
            ctx.draw.mark(3);
        }

        self.settle_agents(now_pre, ctx, terminal, foreground_exec);

        // One jar at a time to this build, once its tab is between turns (after
        // the activity settle above).
        self.settle_jar_upgrades(now_pre, ctx);
        if self.settle_store_wait(now_pre, ctx) {
            ctx.draw.mark(3);
        }
        self.settle_upgrade_answer(ctx);

        // The running tabs' SSH-agent links, made again twice a day. Nothing
        // to draw.
        self.settle_ssh_links(now_pre, std::time::SystemTime::now(), ctx);

        // Visual bell: advance/decay the spice-heat border-pulse flash (armed
        // only after a Blocked/Done transition when `[notify].visual` is set; a
        // no-op otherwise, so idle stays 0 dps).
        if self.settle_visual_bell(now_pre, ctx) {
            ctx.draw.mark(3);
        }
        if self.settle_held_drag(now_pre, ctx) | self.settle_pane_sizes(now_pre, ctx) {
            ctx.draw.mark(3);
        }
        // The status bar's pepper simmers while a worker cooks, and the tab in
        // view shows how its start goes; each armed only then, so idle stays 0
        // dps.
        if self.settle_cooking(now_pre, ctx) | self.settle_start_steps(now_pre, ctx) {
            ctx.draw.mark(3);
        }
        // A git view still building past the grace shows its loader, on the
        // cooking clock just advanced.
        if self.settle_git_view_loader(now_pre) {
            ctx.draw.mark(3);
        }

        // Lua runaway watchdog: while a Lua job is in-flight + un-prompted,
        // arm `LuaRunaway` at its soft threshold and raise the interactive
        // "keep waiting? [y/N]" modal once it elapses. Idle stays 0 dps
        // (armed only while a job runs).
        if self.settle_lua_runaway(now_pre, ctx) {
            ctx.draw.mark(3);
        }

        // A deferred terminal scrollback snapshot: take it once the settle
        // window has elapsed. Armed only between `^a v` (or a
        // `spyc_history` wheel gesture) and the shot, so idle stays 0 dps —
        // and the wait happens on the loop instead of in a sleep, which is
        // what keeps a wheel tick from stalling it.
        // So does the hint that names `Shift-PgUp`, once in a run: given when a
        // pane first has the keyboard, taken back two seconds on. Both run.
        if self.settle_pane_scroll(now_pre, ctx) | self.settle_pane_history_hint(now_pre, ctx) {
            ctx.draw.mark(3);
        }

        // Crash-sufficient autosave: debounce a session save after any
        // session-relevant change (tab/cwd/vsplit/project-home/geometry),
        // firing ~AUTOSAVE_DEBOUNCE after the last change so a SIGKILL loses at
        // most that window. Armed only while dirty ⇒ idle stays 0 dps. It marks
        // a redraw itself when it flashes a failed save.
        self.settle_autosave(now_pre, ctx);
        // A folder entered since the last pass (or a write of the list that
        // landed, `Wake::Visits`): nothing to draw.
        self.settle_visits();

        // An `$EDITOR` (or an agent) writing a member spyc extracted leaves no
        // trace but the file's own stats, so notice it here and record it —
        // the status badge reads the Model, and the draw pass can't stat
        // anything. Only looks at members handed to an editor, so an idle loop
        // (which never gets here) costs nothing either way.
        if self.settle_archive_edits() {
            ctx.draw.mark(3);
        }
        if self.settle_unwritten_notes() {
            ctx.draw.mark(3);
        }

        // Bring the process cwd to the focused column (#495, #980) before a
        // Lua event fires: a handler runs on the Lua thread, where a relative
        // path or a child it starts reads the process cwd. One `getcwd`;
        // nothing emitted when they agree.
        let cwd_fx = self.settle_process_cwd();
        if !cwd_fx.is_empty() {
            self.run_effects(cwd_fx, terminal, foreground_exec);
        }

        // Fire the low-frequency `spyc.on` state-change events (dir_changed
        // / project_changed) by diffing against the last-fired baselines —
        // AFTER `handle_lua_done` + its `run_effects(lua_fx)` above, so a
        // Lua-caused change is re-baselined (not re-fired) via the
        // re-entrancy guard, and `settle_agent_activity` (agent_status) has
        // already run this iteration. Only enqueues on a real change → no
        // redraw here (a handler's effects land on a later drain), 0 dps
        // idle.
        self.settle_lua_events();

        // `spyc -c` commands, once startup has settled. Each one's effects run
        // before the next is dispatched, and the rest follow in this pass
        // unless one holds them with a prompt or a Lua run, whose end wakes
        // the loop.
        while let Some(startup_fx) = self.settle_startup_commands() {
            ctx.draw.mark(3);
            self.run_effects(startup_fx, terminal, foreground_exec);
        }

        self.settle_worktrees(now_pre, ctx);
        // The keys typed for a folder that has opened or a `W l` just drawn,
        // after the `spyc -c` commands, which came first.
        self.settle_typed_ahead(ctx, terminal, foreground_exec);
        self.settle_folder_notice(now_pre, ctx);
        // After the notice, which says that a folder is slow.
        self.settle_spyc_on_its_way(now_pre, ctx);

        // A project re-homed (`Space P`, `:project`, `gS`, a `spyc -c` one
        // just above, `-r`) reads the files that name its new place, before
        // the mouse mode reads `[mouse]` below.
        if self.settle_project_configs() {
            ctx.draw.mark(3);
        }

        // Reconcile the terminal's mouse mode against `[mouse] capture`. One
        // bool compare — emits nothing when they agree, so idle stays 0 dps
        // and this covers startup / `:mouse` / config reload /
        // return-from-foreground through a single path.
        let mouse_fx = self.settle_mouse_mode();
        if !mouse_fx.is_empty() {
            self.run_effects(mouse_fx, terminal, foreground_exec);
        }
        // The same reconcile for key repeats and releases, which the terminal
        // reports only while the pane in front holds a program that asked.
        let keys_fx = self.settle_key_event_types();
        if !keys_fx.is_empty() {
            self.run_effects(keys_fx, terminal, foreground_exec);
        }

        // Execute writable MCP commands buffered into `ctx.mcp_pending` (see
        // `drain_mcp_pending` — kept at this early loop position for the
        // 5s read-after-write timeout contract), then who claimed which file,
        // which such a call may have changed.
        if self.drain_mcp_pending(ctx) | self.settle_claimed_files() {
            ctx.draw.mark(3);
        }

        // `wait_for_scope_clear`: resolve parked scope-waiters (a
        // `release_scope` may have landed in the drain just above) + honour
        // their deadlines. Armed only while a waiter is parked ⇒ 0 dps idle.
        self.settle_scope_waiters(now_pre, ctx);
        self.settle_folders();

        // Drain the git-worker results buffered into `ctx.git_pending` — the
        // SOLE apply/count/take site (see `drain_git_pending`).
        if self.drain_git_pending(ctx) {
            ctx.draw.mark(2);
        }

        // Flush the Model's git-request outbox onto the worker channel
        // before the loop blocks on `recv`. The pure-domain refresh paths
        // (refresh_listing / refresh_git_state / chdir) only *record*
        // requests in `state.git_cache.pending_git_requests` — the Model owns no
        // channel — so this is where they're actually dispatched. Placed
        // after every pre-recv refresh (and after the prior iteration's
        // message dispatch) so a cache-miss reaches the worker without
        // waiting for the next event.
        self.flush_git_requests();

        // Again, last: a `spyc -c` command or an MCP one above may have
        // navigated, and the process cwd is settled whenever the loop waits.
        let cwd_fx = self.settle_process_cwd();
        if !cwd_fx.is_empty() {
            self.run_effects(cwd_fx, terminal, foreground_exec);
        }

        // A `:setenv` reaches spyc's own reads (`$EDITOR`, `$SHELL`, …).
        self.settle_env();

        // After every step that can end what a question about leaving names.
        if self.settle_leave_question() {
            ctx.draw.mark(3);
        }

        // After every step that can ask.
        self.hold_raised_question(ctx.question_up.take().as_ref());

        // Last of all: what every step above flashed or noted, stamped and
        // written to the session's event log (`app::events`).
        if self.settle_events() {
            ctx.draw.mark(3);
        }
    }
}

#[cfg(test)]
mod tests {
    /// A guard that pins a call into one of these phases holds only while the
    /// loop runs the phase, and in this order: the settles read what the
    /// drains landed, and both finish before the loop blocks.
    #[test]
    fn the_loop_runs_both_phases_before_it_waits() {
        let run = crate::guard_support::production_half(include_str!("run.rs"));
        let at = |needle: &str| {
            run.find(needle)
                .unwrap_or_else(|| panic!("run.rs lost `{needle}`"))
        };
        let drain = at("self.drain_landed_work(&mut ctx, terminal, &foreground_exec);");
        let settle = at("self.settle_before_recv(&mut ctx, terminal, &foreground_exec);");
        let wait = at("let wait_now = std::time::Instant::now();");
        assert!(
            drain < settle && settle < wait,
            "drain, then settle, then wait"
        );
    }

    /// `src`'s method `signature`, up to the next method of its `impl`.
    fn body<'a>(src: &'a str, signature: &str) -> &'a str {
        let start = src
            .find(signature)
            .unwrap_or_else(|| panic!("no `{signature}`"));
        let rest = &src[start + 1..];
        let end = [
            "\n    fn ",
            "\n    pub fn ",
            "\n    pub(super) fn ",
            "\n    pub(crate) fn ",
        ]
        .iter()
        .filter_map(|next| rest.find(next))
        .min()
        .map_or(src.len(), |at| start + 1 + at);
        &src[start..end]
    }

    /// A test-only file under `src/app/`, whose wiring is the harness's, not
    /// the loop's: `harness_tests/`, a `tests` module file, `test_harness.rs`.
    fn test_only(path: &std::path::Path) -> bool {
        path.components()
            .any(|c| c.as_os_str() == "harness_tests" || c.as_os_str() == "tests")
            || path.file_stem().is_some_and(|stem| {
                let stem = stem.to_string_lossy();
                stem == "tests" || stem.ends_with("_tests") || stem == "test_harness"
            })
    }

    /// The fields `runtime` declares as a `Landing`, by name. A declaration
    /// rustfmt wraps puts the type on the line after `name:`, so each
    /// `Landing<` is read back to the single colon before it; one that isn't
    /// a field's type fails the guard rather than going unchecked.
    fn landing_fields(runtime: &str) -> Vec<String> {
        runtime
            .match_indices("Landing<")
            .map(|(at, _)| {
                let decl = &runtime[..at];
                let colon = decl
                    .rmatch_indices(':')
                    .map(|(i, _)| i)
                    .find(|&i| {
                        decl[i + 1..].starts_with(char::is_whitespace) && !decl[..i].ends_with(':')
                    })
                    .unwrap_or_else(|| {
                        panic!("a `Landing<` in runtime.rs with no field before it")
                    });
                let name: String = decl[..colon]
                    .trim_end()
                    .chars()
                    .rev()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                assert!(
                    !name.is_empty() && decl[colon + 1..].trim().is_empty(),
                    "a `Landing<` in runtime.rs that isn't a field's type: …{}",
                    &runtime[colon.saturating_sub(40)..at + 8]
                );
                name
            })
            .collect()
    }

    /// Every `Landing` on `Runtime` is drained by a function the loop's drain
    /// phase calls, and every production sender wakes the loop. A landing
    /// nothing drains grows for the session; a sender without the loop's wake
    /// lands its value while the loop sleeps on, so the UI looks frozen until
    /// the next key, and the test harness, which has no wake, can't tell.
    #[test]
    fn every_landing_is_drained_by_the_loop_and_every_sender_wakes_it() {
        use crate::guard_support::production_half;
        let mut sources = Vec::new();
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !test_only(&path) {
                    let src = production_half(&std::fs::read_to_string(&path).unwrap());
                    sources.push((path, src));
                }
            }
        }
        sources.sort();

        let landings = landing_fields(&production_half(include_str!("runtime.rs")));
        assert!(landings.len() >= 10, "found only {landings:?} on `Runtime`");
        let pre_recv = production_half(include_str!("pre_recv.rs"));
        let drain_phase = body(&pre_recv, "fn drain_landed_work");
        for field in &landings {
            // Every function that drains it; the loop's drain phase calls one.
            // A quit's teardown may drain one too (`end_starts_in_flight`).
            let drainers: Vec<String> = sources
                .iter()
                .filter_map(|(_, src)| {
                    let at = [".drain()", ".latest()"]
                        .iter()
                        .find_map(|call| src.find(&format!(".{field}{call}")))?;
                    let before = &src[..at];
                    let name: String = before[before.rfind("fn ")? + 3..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    Some(name)
                })
                .collect();
            assert!(!drainers.is_empty(), "nothing drains `Runtime::{field}`");
            assert!(
                drainers
                    .iter()
                    .any(|d| drain_phase.contains(&format!("self.{d}("))),
                "`Runtime::{field}` is drained by {drainers:?}, none of which `drain_landed_work` calls"
            );
        }

        // A sender built without the loop's own wake: its file, the binding
        // it passes, and where that binding comes from. `wiring.rs` withholds
        // the wake under test, to run its work in place.
        const NO_LOOP_WAKE: [(&str, &str, &str); 1] = [(
            "wiring.rs",
            "wake",
            "let wake = self.runtime.pane_wake_tx.clone()",
        )];
        let mut senders = 0;
        for (path, src) in &sources {
            let file = path.file_name().unwrap().to_str().unwrap();
            for (at, _) in src.match_indices(".sender(") {
                senders += 1;
                let arg = src[at + ".sender(".len()..]
                    .split(',')
                    .next()
                    .unwrap()
                    .trim();
                assert!(
                    arg == "self.runtime.pane_wake_tx.clone()"
                        || NO_LOOP_WAKE.iter().any(|(f, a, _)| *f == file && *a == arg),
                    "{file}: `.sender({arg}, …)` doesn't pass the loop's wake"
                );
            }
            // A worker that may start before `run()` wakes the loop once it runs.
            for call in [".sender_waking(", ".sender_awaited("] {
                for (at, _) in src.match_indices(call) {
                    senders += 1;
                    assert!(
                        src[at + call.len()..]
                            .trim_start()
                            .starts_with("self.loop_waker("),
                        "{file}: `{call}…)` doesn't wake the loop"
                    );
                }
            }
        }
        assert!(
            senders >= landings.len(),
            "found only {senders} senders for {} landings",
            landings.len()
        );
        for (file, arg, from) in NO_LOOP_WAKE {
            assert!(
                sources.iter().any(|(path, src)| path.ends_with(file)
                    && src.contains(&format!(".sender({arg},"))
                    && src.contains(from)),
                "the allowance for {file}'s `{arg}` names no sender, or `{arg}` isn't `{from}`"
            );
        }
    }

    /// A `Landing` field rustfmt wraps onto two lines is still read.
    #[test]
    fn a_wrapped_landing_field_is_read() {
        let runtime =
            "    pub(super) one: Landing<u8>,\n    pub(super) two:\n        Landing<(A, B)>,\n";
        assert_eq!(landing_fields(runtime), vec!["one", "two"]);
    }
}
