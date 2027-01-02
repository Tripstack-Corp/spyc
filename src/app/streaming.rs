//! The streaming pull-source drains (foreground `!` capture + background tasks +
//! the task-viewer refresh), extracted from the `App::run` loop body. These are
//! `impl App` methods living in a child module, reading App's private state
//! directly via the descendant-module rule.
//!
//! Each returns whether it produced a redraw-worthy change this tick; the run
//! loop sets `needs_draw`/`draw_reason` from the return. The capture's and the
//! tasks' drains call `clear_wake_pending` before they read, the
//! clear-before-read half of the lost-wakeup protocol.

use super::jarred_tasks::{ended_words, say_let_go};
use super::tasks::kept_screen;
use super::{App, TaskStatus, eof_marker_line};
use crate::pane::TabEntry;
use crate::pane::pty_host::ExitOutcome;
use crate::ui::pager::{Output, PagerView};

/// A child-exit event, finalized by [`App::apply_exit_event`].
///
/// The child stays on the main thread and is reaped *synchronously* in the
/// pre-recv scan via the bounded [`crate::pane::pty_host::PtyHost::reap_exit`]
/// (EOF ⇒ the child has already exited, so the reap returns immediately — never
/// speculative). These are therefore loop-synthesized **synchronous** events,
/// NOT channel `Message`s: the producer is the loop's own reap, so a channel
/// round-trip would only add latency + reorder the exit behind a concurrent
/// keystroke. A pane's exit isn't one of them: it has no blocking reap, only a
/// non-blocking `try_wait` + a tab's mark in `tabs::mark_exited`.
enum ExitEvent {
    /// The foreground `!` capture's child exited — write the ✓/✗ pager
    /// title + `[EOF]` frame and clear `pending_capture`.
    CaptureExit { status: ExitOutcome },
    /// Background task `id`'s child exited — flash the toast + set its
    /// terminal `TaskStatus`.
    TaskExited { id: u32, status: ExitOutcome },
}

/// How much of a capture's output its finished pager has, from the first byte
/// on: far above any normal command (a full `git log` is ~1.5 MiB) — purely so
/// a runaway `!yes` can't fill the memory. It is the HEAD that is kept, so for
/// newest-first output like `git log` it's the newest commits that stay.
const CAPTURE_KEPT_MAX: usize = 64 * 1_048_576;

/// How many of its lines: one of a single letter takes some hundred bytes of
/// memory once it is read, so 64 MiB of `yes` would take gigabytes. Output
/// whose lines average 34 bytes or more meets the other limit first.
const CAPTURE_LINES_MAX: usize = 2_000_000;

/// What a capture's pager reads its output with.
pub(super) fn capture_output() -> Output {
    Output::kept_up_to(CAPTURE_KEPT_MAX, CAPTURE_LINES_MAX)
}

/// No more of its capture's output comes to `view`: put the start of it in
/// place, or show what is missing.
pub(super) fn finish_with_its_start(view: &mut PagerView) {
    let is_cut = view.finish_output();
    if is_cut {
        let limit = if view.lines.len() > CAPTURE_LINES_MAX {
            format!("{} million lines", CAPTURE_LINES_MAX / 1_000_000)
        } else {
            format!("{} MiB", CAPTURE_KEPT_MAX / 1_048_576)
        };
        view.lines.push_back(eof_marker_line(&format!(
            "the output went over {limit}; the end is left out"
        )));
        view.eof_in_content = true;
        view.scroll_to_bottom_auto();
    }
}

/// Turn the pager of a capture that has ended into one at rest, with
/// `exit_info` on its last line.
fn end_capture_view(view: &mut PagerView, title: String, exit_info: &str) {
    finish_with_its_start(view);
    view.title = title;
    // Anchor an EOF marker to the bottom of content so it's
    // visible even when output exceeds viewport_h.
    view.lines.push_back(eof_marker_line(exit_info));
    view.eof_in_content = true;
    view.saveable = true;
    view.streaming = false;
    // No key or wheel scrolls a running capture, so no reader has a place in
    // it to keep.
    view.scroll_to_bottom_auto();
}

impl App {
    /// Finalize the capture's exit: its pager at rest, or its task's if its
    /// program may run on.
    fn end_pending_capture(&mut self, status: ExitOutcome) {
        let Some(mut capture) = self.runtime.pending_capture.take() else {
            return;
        };
        // One whose program may run on stays, as a task.
        let let_go = match &status {
            ExitOutcome::Ended(end) if TaskStatus::Exited(end.clone()).let_go() => {
                // What it says goes in the buffer the task keeps, and its
                // pager shows that buffer.
                let host = &capture.host;
                let why = capture.buffer.change(|said| say_let_go(said, host, end));
                Some((end.clone(), why))
            }
            _ => None,
        };
        if let (None, Some(id)) = (&let_go, capture.original_id) {
            self.forget_was_tab(id);
        }
        // A menu open over the capture offers what only a running
        // capture has.
        if self
            .view
            .chord_hint
            .as_ref()
            .is_some_and(super::ChordHint::is_pager_menu)
        {
            self.clear_chord_hint();
        }
        // Status glyph mirrors the divider's task tags (✓ for exit 0,
        // ✗ for a failure, ? with no exit to judge by) so the pager
        // title tells the user at a glance how their command ended.
        let (exit_info, glyph) = match status {
            ExitOutcome::Ended(end) => {
                let why = let_go.as_ref().and_then(|(_, why)| why.as_deref());
                (ended_words(&end, why), end.glyph())
            }
            ExitOutcome::Errored(e) => (format!("error: {e}"), "\u{2717}"), // ✗
        };
        let title = format!(
            "{glyph} {}: {exit_info}",
            spyc_jar::clean::shown_name(&capture.title)
        );
        if let Some(view) = self.view.view_of_capture(capture.pager) {
            view.read_output(&capture.buffer);
            end_capture_view(view, title, &exit_info);
        }
        if let Some((end, why)) = let_go {
            self.keep_let_go_capture(capture, end, why);
        }
    }

    /// Finalize a child exit. The single handler the two streaming drains
    /// dispatch into once they've detected `newly_closed` and bounded-reaped
    /// the status.
    fn apply_exit_event(&mut self, ev: ExitEvent) {
        match ev {
            ExitEvent::CaptureExit { status } => self.end_pending_capture(status),
            ExitEvent::TaskExited { id, status } => {
                let Some(task) = self
                    .runtime
                    .background_tasks
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == id)
                else {
                    return;
                };
                let (status_text, status_val) = match status {
                    ExitOutcome::Ended(end) => {
                        let status = TaskStatus::Exited(end.clone());
                        if status.let_go() {
                            let host = &task.host;
                            task.why = (task.buffer).change(|said| say_let_go(said, host, &end));
                        }
                        (ended_words(&end, task.why.as_deref()), status)
                    }
                    ExitOutcome::Errored(msg) => {
                        (format!("error: {msg}"), TaskStatus::Crashed(msg))
                    }
                };
                let gone = !status_val.let_go();
                task.status = status_val;
                task.finished_at = Some(std::time::Instant::now());
                let secs = task.started.elapsed().as_secs();
                let shown = spyc_jar::clean::shown_name(
                    &crate::shell::assignments::without_values(&task.cmd_display),
                );
                self.state
                    .flash_info(format!("task #{id} ({shown}): {status_text} ({secs}s)"));
                if gone {
                    self.forget_was_tab(id);
                }
            }
        }
    }

    /// Drain the foreground `!` capture into its pager and finalize on EOF.
    /// Returns whether a redraw is needed. This is gated on actual change — new
    /// output, the exit frame, or the elapsed-timer's displayed seconds ticking
    /// over — so a quiet running capture redraws ~1 Hz (driven by
    /// `Deadline::CaptureTick`) rather than every iteration, and idle draws
    /// stay at 0.
    pub(crate) fn drain_pending_capture(&mut self) -> bool {
        let mut redraw = false;
        // The reaped exit, dispatched to `apply_exit_event` after the
        // `&mut self.runtime.pending_capture` borrow below ends.
        let mut exit = None;
        // A jar that ended this spyc's lease, with where the capture had read
        // it to: taken back, never reported as an exit.
        let mut lapsed = None;
        if let Some(capture) = &mut self.runtime.pending_capture {
            // Clear-before-read (paired with the reader CAS).
            capture.host.clear_wake_pending();
            let mut got_data = false;
            let mut new = 0;
            let mut chunks: Vec<Vec<u8>> = Vec::new();
            let screens = &mut self.runtime.background_tasks.screens;
            let most = kept_screen::in_a_pass(screens, capture.original_id);
            let drain = (capture.host).drain_part(most, |bytes| chunks.push(bytes.to_vec()));
            for chunk in chunks {
                capture.buffer.extend_from_slice(&chunk);
                new += chunk.len();
                got_data = true;
            }
            redraw |= got_data;
            if drain.newly_closed {
                match capture.host.lapsed_lease() {
                    Some(lapse) => lapsed = Some(lapse),
                    None => capture.finished = true,
                }
            }
            // Update elapsed timer in the title while running; redraw only
            // when the displayed seconds string actually changes.
            if !capture.finished {
                let elapsed = capture.started.elapsed().as_secs();
                let human_time = super::format_elapsed_hms(elapsed);
                let timer_title = format!(
                    "⏳ {}: running... ({human_time})",
                    spyc_jar::clean::shown_name(&capture.title)
                );
                if let Some(view) = self.view.view_of_capture(capture.pager) {
                    if view.title != timer_title {
                        redraw = true;
                    }
                    view.title = timer_title;
                }
            }
            if got_data || capture.finished {
                if let Some(view) = self.view.view_of_capture(capture.pager) {
                    let at_bottom = view.is_at_bottom();
                    view.read_output(&capture.buffer);
                    if at_bottom {
                        view.scroll_to_bottom_auto();
                    }
                }
                // Past its cap, the start of the buffer goes: the pager has
                // read it, and keeps its lines for the end.
                let kept = capture.original_id.and_then(|id| screens.get_mut(&id));
                kept_screen::printed(&mut capture.buffer, new, &capture.host, kept);
            }
            if capture.finished {
                // Bounded reap (the reader already saw EOF, so this returns
                // immediately — see `PtyHost::reap_exit`). Defer the ✓/✗ title +
                // [EOF] finalize to `apply_exit_event` once this
                // `&mut self.runtime.pending_capture` borrow ends.
                exit = Some(capture.host.reap_exit());
            }
        }
        if let Some((socket, reached)) = lapsed
            && let Some(mut capture) = self.runtime.pending_capture.take()
        {
            match self.retake_lapsed_host(&mut capture.host, &socket, Some(reached)) {
                Some(id) => capture.jar_start = Some(id),
                None => capture.finished = true,
            }
            self.runtime.pending_capture = Some(capture);
            redraw = true;
        }
        if let Some(status) = exit {
            self.apply_exit_event(ExitEvent::CaptureExit { status });
            redraw = true; // the exit frame (✓/✗ title + [EOF]) must draw
        }
        redraw
    }

    /// Drain every running background task into its buffer and harvest exit on
    /// EOF. Returns `true` when a redraw is needed: a task finished (the toast +
    /// divider), OR a backgrounded task's `[N+]` divider just appeared (its
    /// `has_unread_output` flipped false→true this tick). With no poll floor,
    /// the divider-appearance redraw must be driven here; further chunks don't
    /// change the glyph, so only the transition redraws (idle draws stay at 0
    /// for a chatty quiet-divider task).
    pub(crate) fn drain_background_tasks(&mut self) -> bool {
        // Reaped exits, dispatched to `apply_exit_event` after the
        // `&mut self.runtime.background_tasks.tasks` loop borrow ends.
        let mut exited: Vec<(u32, ExitOutcome)> = Vec::new();
        // Tasks whose jar ended this spyc's lease: taken back, never reported
        // as an exit.
        let mut lapsed = Vec::new();
        let mut divider_appeared = false;
        let background = &mut self.runtime.background_tasks;
        for task in &mut background.tasks {
            if !matches!(task.status, TaskStatus::Running) {
                continue;
            }
            // Clear-before-read (paired with the reader CAS).
            task.host.clear_wake_pending();
            let was_unread = task.has_unread_output;
            let mut new = 0;
            let mut chunks: Vec<Vec<u8>> = Vec::new();
            let most = kept_screen::in_a_pass(&background.screens, Some(task.id));
            let drain = (task.host).drain_part(most, |bytes| chunks.push(bytes.to_vec()));
            for chunk in chunks {
                task.buffer.extend_from_slice(&chunk);
                new += chunk.len();
                task.has_unread_output = true;
            }
            let kept = background.screens.get_mut(&task.id);
            kept_screen::printed(&mut task.buffer, new, &task.host, kept);
            // The `[N+]` glyph reflects has_unread_output yes/no, so only its
            // false→true transition needs a redraw — not every chunk.
            if !was_unread && task.has_unread_output {
                divider_appeared = true;
            }
            if drain.newly_closed {
                // Bounded reap now, while the host is borrowed (the reader saw
                // EOF → the child is gone, so this returns immediately). The
                // `TaskExited` finalize (flash + `TaskStatus`) runs after the
                // loop releases the tasks borrow. The task stays `Running`
                // until then — still within this same pre-recv scan, before the
                // drain returns — so the subsequent `refresh_task_viewer`
                // observes the finalized status.
                match task.host.lapsed_lease() {
                    Some(lapse) => lapsed.push((task.id, lapse)),
                    None => exited.push((task.id, task.host.reap_exit())),
                }
            }
        }
        for (id, (socket, reached)) in lapsed {
            let mut tasks = std::mem::take(&mut self.runtime.background_tasks.tasks);
            if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
                task.jar_start = self.retake_lapsed_host(&mut task.host, &socket, Some(reached));
                if task.jar_start.is_none() {
                    exited.push((id, task.host.reap_exit()));
                }
            }
            self.runtime.background_tasks.tasks = tasks;
            divider_appeared = true;
        }
        let finished_any = !exited.is_empty();
        for (id, status) in exited {
            self.apply_exit_event(ExitEvent::TaskExited { id, status });
        }
        divider_appeared || finished_any
    }

    /// If a task-viewer pager is open, refresh its content from the live task
    /// buffer (the bg drain above may have updated it this tick). Returns
    /// `true` when it rebuilt.
    pub(crate) fn refresh_task_viewer(&mut self) -> bool {
        if let Some(viewer_id) = self.view.project().pager.as_ref().and_then(|v| v.task_id)
            && let Some(task) = self
                .runtime
                .background_tasks
                .tasks
                .iter_mut()
                .find(|t| t.id == viewer_id)
        {
            // Rebuild on new bytes OR on status transition (e.g. Running →
            // Exited while the user is looking at it) so the title and the
            // [EOF] marker keep up with reality. Drop has_unread_output even
            // on status-only refreshes so the divider `+` clears.
            let task_running = matches!(task.status, TaskStatus::Running);
            let viewer_streaming = self
                .view
                .project()
                .pager
                .as_ref()
                .is_some_and(|v| v.streaming);
            let status_changed = task_running != viewer_streaming;
            if task.has_unread_output || status_changed {
                task.has_unread_output = false;
                task.viewed_in_task_viewer = true;
                if let Some(view) = self.view.project_mut().pager.as_mut() {
                    Self::show_task(view, viewer_id, task);
                    // The task buffer front-trims at TASK_BUFFER_CAP, so the
                    // line count can shrink — drop/clamp a stale
                    // visual selection or search before the next yank/render.
                    view.clamp_state_to_lines();
                }
                return true;
            }
        }
        false
    }

    /// Drain the overlays of the project in view, each column's: whether one
    /// printed, and whether one's program has ended with its frame yet to be
    /// drawn. The frame is what takes such an overlay down or asks for a key,
    /// and an end may come with no output. As for a tab, this is the sole
    /// place that clears their wake edge, before the drain.
    fn drain_overlays(&mut self) -> (bool, bool) {
        let project = self.runtime.project_mut();
        let (mut printed, mut ended) = (false, false);
        if let Some(overlay) = project.top_overlay.as_mut() {
            overlay.clear_wake();
            let was_closed = overlay.is_closed();
            printed |= overlay.drain_output();
            ended |= overlay.is_closed() && !was_closed;
        }
        if let Some(overlay) = project.top_overlay_right.as_mut() {
            overlay.clear_wake();
            let was_closed = overlay.is_closed();
            printed |= overlay.drain_output();
            ended |= overlay.is_closed() && !was_closed;
        }
        (printed, ended)
    }

    /// The pre-recv pane-output scan. Drains every project's tabs + the top
    /// overlays of the project in view (Acquire-load on each worker's
    /// `parser_gen`), flips the background-tab `has_activity` divider glyph,
    /// and marks exited tabs. A tab in a project the user isn't in is stamped,
    /// flagged and marked like any other, but asks for no redraw: nothing on
    /// screen shows it. Returns `(needs_draw, draw_reason)` — `draw_reason` is
    /// 1 for pane output and 3 for a newly-exited tab (last-writer-wins,
    /// matching the inline order); the caller folds them into the loop's
    /// `needs_draw`/`draw_reason`.
    ///
    /// CAS-CRITICAL: `clear_wake()` is the SOLE clear site and stays
    /// immediately before `drain_output()` (clear-before-read) — it must NOT
    /// move into `drain_output` or `catch_up`, which render's `drain_all` calls every
    /// frame and would re-clear the edge mid-stream, defeating the worker's
    /// 0→1 wake-coalescing CAS.
    pub(crate) fn drain_pane_output(&mut self) -> (bool, u8) {
        let mut needs_draw = false;
        let mut draw_reason = 0u8;
        let mut pane_had_output = false;
        let in_view = self.runtime.active;
        // Stamp the moment of output for the agent-activity signal. `&mut`
        // settle step, so reading the clock here is fine (render is the pure
        // half). The Working↔Idle derive is `settle_agent_activity`.
        let now = std::time::Instant::now();
        // What a jar refused of what its tab sent, by tab: said, never dropped.
        let mut refused = Vec::new();
        // What was typed for a program that ended before it had it.
        let mut never_read = Vec::new();
        let (mark, mut shown) = (self.runtime.attach.mark, false);
        for (project, tabs) in self.runtime.every_tab_set_mut() {
            let active_idx = tabs.active_index();
            for (i, entry) in tabs.tabs_mut().iter_mut().enumerate() {
                let relabelled = entry.pane.take_answering_change() | entry.take_away_change();
                if relabelled && project == in_view {
                    needs_draw = true;
                    draw_reason = 1;
                }
                // Clear the wake edge BEFORE the gen load (clear-before-read).
                // SOLE clear site — see the fn doc.
                entry.pane.clear_wake();
                let (drained, sent) = drain_held(entry, &mut never_read);
                refused.extend(said_of_input(entry));
                if sent && project == in_view {
                    needs_draw = true;
                    draw_reason = 1;
                }
                // What a tab taken back held for its jar's answer, sent by
                // the program in front when none came.
                if let Some(note) = entry.pane.take_kitty_note() {
                    self.state
                        .note_event(&format!("{}: {note}", entry.info.shown_label()));
                }
                let driven = i == active_idx && project == in_view;
                pane_had_output |= drained && driven;
                // What a tab says while its jar starts is spyc's, no output
                // of its program's.
                if drained && !entry.pane.starting() {
                    // Output stamp for EVERY tab (active + background) — the
                    // activity dot tracks live output, not just unseen output.
                    entry.info.last_output_at = Some(now);
                    // What the program said about itself in that output (#927).
                    let events = entry.pane.take_program_events();
                    shown |= mark.is_some_and(|mark| mark.printed_in(&events));
                    for event in &events {
                        entry.info.program_said(event);
                    }
                    if crate::shell::command_is_shell(&entry.info.command) {
                        if !events.is_empty() {
                            super::shell_agents::note_report(&mut entry.info, &entry.pane);
                        }
                        super::shell_agents::schedule_look(&mut entry.info, now);
                    }
                    // Scrape fallback: mark dirty so `settle_scrape_quiet`
                    // scans the screen after `SCRAPE_QUIET_WINDOW` of silence.
                    if !entry.info.agent().detection_rules().is_empty() {
                        entry.info.scrape_dirty = true;
                    }
                    // Every tab but the one the user drives gets its `+`: no
                    // one sees a project out of view, its active tab included.
                    if !driven {
                        // Its `+` is all a frame shows of the output itself.
                        let marked = std::mem::replace(&mut entry.info.has_activity, true);
                        if project == in_view && (!marked || !events.is_empty()) {
                            needs_draw = true;
                            draw_reason = 1;
                        }
                    }
                }
            }
        }
        let (printed, ended) = self.drain_overlays();
        pane_had_output |= printed;
        needs_draw |= ended;
        if pane_had_output {
            needs_draw = true;
            draw_reason = 1;
            // A held snapshot supplies a drag's displayed grid and copied bytes
            // while the parser continues consuming output. A released selection
            // returns to the live grid, so output retires its screen coordinates.
            if !matches!(
                self.view.mouse_selection,
                Some(super::mouse::MouseDragTarget::Pane)
            ) {
                self.clear_pane_selection();
            }
            // Echo-latency probe (A-monitor only): this active-pane output is
            // the agent's echo of the last forwarded keystroke. Measure
            // forward→echo so we can see the pane round-trip vs render cost.
            if self.view.show_activity
                && let Some(sent) = self.view.pane_send_at.take()
            {
                let us = u64::try_from(sent.elapsed().as_micros()).unwrap_or(u64::MAX);
                self.view.activity.peaks_live.echo_us =
                    self.view.activity.peaks_live.echo_us.max(us);
            }
        }
        self.runtime.attach.shown |= shown;
        if self.say_not_sent(never_read, refused) {
            needs_draw = true;
            draw_reason = 1;
        }
        // Mark exited tabs AFTER drain so the Closed event has been processed
        // and `is_closed()` returns true; how each ended shows immediately.
        let mut exited = Vec::new();
        for (project, tabs) in self.runtime.every_tab_set_mut() {
            let marked = tabs.mark_exited();
            if (marked.late || !marked.ended.is_empty()) && project == in_view {
                needs_draw = true;
                draw_reason = 3;
            }
            exited.extend(marked.ended);
        }
        for (pane_id, shown) in exited {
            let origin = Some(self.tab_origin(&pane_id));
            self.noting_from(origin, |app| {
                app.state.note_event(&format!("tab ended: {shown}"));
            });
        }
        (needs_draw, draw_reason)
    }
}

/// Take in what `entry`'s program printed, which may let what the tab holds go.
/// Whether it printed any, and whether the tab holds nothing any more; what a
/// program that has ended never had goes in `never_read`, by tab.
fn drain_held(entry: &mut TabEntry, never_read: &mut Vec<(String, usize)>) -> (bool, bool) {
    let held = entry.pane.holds_input();
    let drained = entry.pane.drain_output();
    if let Some(bytes) = entry.pane.take_never_read() {
        never_read.push((entry.info.id.clone(), bytes));
    }
    (drained, held && !entry.pane.holds_input())
}

/// What `entry` says of input its program did not get, by tab: each once,
/// however many times it was refused since the last look.
fn said_of_input(entry: &mut TabEntry) -> Vec<(String, String)> {
    let mut said = entry.pane.take_jar_notes();
    said.extend(entry.pane.take_input_notes());
    let mut seen = std::collections::HashSet::new();
    said.retain(|note| seen.insert(note.clone()));
    let tab = entry.info.id.clone();
    said.into_iter().map(|note| (tab.clone(), note)).collect()
}

#[cfg(test)]
mod output_tests;

/// The `!` capture and background-task drains, driven the way the loop drives
/// them: a real child under `/bin/sh` (unit tests never get the user's shell),
/// drained until the rule under test is observable. Each test names what the
/// user sees, so none of them reads the drain's locals.
#[cfg(test)]
mod drain_tests {
    use std::time::{Duration, Instant};

    use crate::app::{App, TaskStatus};
    use crate::pane::jar::test_dir::TestDir;
    use crate::pane::output_tail::TASK_BUFFER_CAP;
    use crate::pane::pty_host::PtyHost;
    use crate::patience::Patience;
    use crate::ui::pager::Output;

    fn with_app(test: impl FnOnce(&mut App)) {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("w");
            std::fs::create_dir(&dir).unwrap();
            test(&mut App::test_app_in_jars(dir, &tmp));
        });
    }

    fn pager_text(app: &App) -> Vec<String> {
        let view = app.view.project().pager.as_ref().expect("a pager is open");
        view.lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// The pager's text without blank lines, so a trailing newline's empty row
    /// doesn't decide a test about content.
    fn pager_rows(app: &App) -> Vec<String> {
        pager_text(app)
            .into_iter()
            .filter(|l| !l.is_empty())
            .collect()
    }

    /// Whether a host's child has exited, as `try_wait` says.
    fn child_state(host: &mut PtyHost) -> String {
        match host.child.try_wait() {
            Ok(Some(status)) => format!("exited {}", status.exit_code()),
            Ok(None) => "still running".to_string(),
            Err(e) => format!("unknown (try_wait: {e:#})"),
        }
    }

    /// What a wait saw when its hang guard ended it: the live capture's child
    /// and the bytes it delivered, each background task's, and the pager's
    /// last rows.
    fn seen(app: &mut App) -> String {
        let mut parts = Vec::new();
        match app.runtime.pending_capture.as_mut() {
            Some(capture) => parts.push(format!(
                "the capture's child {}; {} bytes in the live buffer; its reader finished: {}",
                child_state(&mut capture.host),
                capture.buffer.len(),
                capture.finished
            )),
            None => parts.push("no live capture".to_string()),
        }
        for task in &mut app.runtime.background_tasks.tasks {
            parts.push(format!(
                "task #{}'s child {}; {} bytes in its buffer",
                task.id,
                child_state(&mut task.host),
                task.buffer.len()
            ));
        }
        if app.view.project().pager.is_some() {
            let rows = pager_text(app);
            let last = &rows[rows.len().saturating_sub(6)..];
            parts.push(format!("the pager's last rows: {last:?}"));
        }
        parts.join("; ")
    }

    /// Run `drain` until `done` holds, returning each drain's redraw answer.
    fn drain_until(
        app: &mut App,
        what: &str,
        mut drain: impl FnMut(&mut App) -> bool,
        done: impl Fn(&App) -> bool,
    ) -> Vec<bool> {
        let mut patience = Patience::new(what);
        let mut answers = Vec::new();
        while !done(app) {
            patience.tick(|| seen(app));
            answers.push(drain(app));
            std::thread::sleep(Duration::from_millis(10));
        }
        answers
    }

    fn drain_capture_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) -> Vec<bool> {
        drain_until(app, what, App::drain_pending_capture, done)
    }

    fn drain_capture_to_exit(app: &mut App) -> Vec<bool> {
        drain_capture_until(app, "the capture to finish", |a| {
            a.runtime.pending_capture.is_none()
        })
    }

    fn drain_tasks_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) -> Vec<bool> {
        drain_until(app, what, App::drain_background_tasks, done)
    }

    /// `{prefix}{n}` on a line of its own for each `n` in `range`.
    fn numbered_lines(prefix: &str, range: std::ops::RangeInclusive<u32>) -> String {
        use std::fmt::Write;
        range.fold(String::new(), |mut text, n| {
            writeln!(text, "{prefix}{n}").expect("writing to a String cannot fail");
            text
        })
    }

    fn write_to_capture(app: &mut App, bytes: &[u8]) {
        let capture = app
            .runtime
            .pending_capture
            .as_mut()
            .expect("a live capture");
        capture.host.write_all(bytes).unwrap();
    }

    fn write_to_task(app: &mut App, bytes: &[u8]) {
        app.runtime.background_tasks.tasks[0]
            .host
            .write_all(bytes)
            .unwrap();
    }

    #[test]
    fn output_reaches_the_pager_while_the_command_is_still_running() {
        with_app(|app| {
            app.start_landed_capture("cat", "cat", "cat");
            write_to_capture(app, b"hello\n");
            let answers = drain_capture_until(app, "the output", |a| {
                pager_rows(a).iter().any(|l| l == "hello")
            });
            assert_eq!(answers.last(), Some(&true), "new output must draw");
            assert!(app.runtime.pending_capture.is_some(), "still running");
            let view = app.view.project().pager.as_ref().unwrap();
            assert!(view.streaming, "a running capture is still streaming");
            assert!(view.title.starts_with('\u{23f3}'), "{}", view.title);
        });
    }

    /// A capture with nothing new to show must not draw every loop iteration:
    /// it draws when the elapsed time in its title changes, and only then.
    #[test]
    fn a_quiet_capture_draws_only_when_its_clock_changes() {
        with_app(|app| {
            app.start_landed_capture("cat", "cat", "cat");
            app.runtime.pending_capture.as_mut().unwrap().started = Instant::now();
            assert!(!app.drain_pending_capture(), "nothing new to show");
            assert!(!app.drain_pending_capture(), "still nothing new to show");

            let five_seconds_ago = Instant::now()
                .checked_sub(Duration::from_secs(5))
                .expect("the clock is past five seconds");
            app.runtime.pending_capture.as_mut().unwrap().started = five_seconds_ago;
            assert!(app.drain_pending_capture(), "the clock moved on");
            let title = &app.view.project().pager.as_ref().unwrap().title;
            assert!(title.ends_with("(5s)"), "{title}");
            assert!(!app.drain_pending_capture(), "the same second again");
        });
    }

    #[test]
    fn a_clean_exit_closes_the_pager_with_a_tick_and_an_eof_line() {
        with_app(|app| {
            app.start_landed_capture("printf 'one\\ntwo\\n'", "printf", "printf");
            let answers = drain_capture_to_exit(app);
            assert_eq!(answers.last(), Some(&true), "the exit frame must draw");
            let view = app.view.project().pager.as_ref().unwrap();
            assert_eq!(view.title, "\u{2713} ! printf: exit 0");
            assert!(!view.streaming, "a finished capture stops streaming");
            assert!(view.saveable, "a finished capture can be saved");
            assert_eq!(pager_rows(app), ["one", "two", "[EOF: exit 0]"]);
        });
    }

    /// The exit draws even when it brings no output of its own: here the
    /// output has already been shown when the command exits.
    #[test]
    fn a_failing_exit_closes_the_pager_with_a_cross_and_its_code() {
        with_app(|app| {
            // It exits when told, once its output has been seen, and the
            // terminal doesn't print what tells it.
            app.start_landed_capture(
                "stty -echo; printf 'x\\n'; read -r go; exit 3",
                "fails",
                "fails",
            );
            drain_capture_until(app, "the output", |a| {
                pager_rows(a).iter().any(|l| l == "x")
            });
            write_to_capture(app, b"\n");
            let answers = drain_capture_to_exit(app);
            assert_eq!(answers.last(), Some(&true), "the exit frame must draw");
            let view = app.view.project().pager.as_ref().unwrap();
            assert_eq!(view.title, "\u{2717} ! fails: exit 3");
            assert_eq!(pager_rows(app), ["x", "[EOF: exit 3]"]);
        });
    }

    /// Output past the live buffer's cap loses its start from that buffer, but
    /// not from the finished pager: a `!git log` opens at its newest commit.
    #[test]
    fn a_capture_past_the_buffer_cap_still_opens_at_its_first_line() {
        with_app(|app| {
            // ~1.3 MB, past the 1 MiB cap. `cat` of a file writes in large
            // blocks; `seq` on a tty flushes per line, and 8-byte chunks take
            // hundreds of drains to cross a 512-chunk reader channel.
            let numbers = numbered_lines("", 1..=180_000);
            let expected = format!(
                "{} bytes expected ({} with a tty's \\r\\n)",
                numbers.len(),
                numbers.len() + 180_000
            );
            let dir = app.state.cur().listing.dir.clone();
            std::fs::write(dir.join("numbers"), numbers).unwrap();
            app.start_landed_capture("cat numbers", "cat numbers", "cat numbers");
            let mut patience = Patience::new("the capture to finish");
            while app.runtime.pending_capture.is_some() {
                patience.tick(|| format!("{}; {expected}", seen(app)));
                app.drain_pending_capture();
                if let Some(capture) = app.runtime.pending_capture.as_ref() {
                    assert!(
                        capture.buffer.len() <= TASK_BUFFER_CAP,
                        "the live buffer outgrew its cap: {}",
                        capture.buffer.len()
                    );
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let rows = pager_rows(app);
            assert_eq!(rows.first().map(String::as_str), Some("1"), "the head");
            assert_eq!(rows.len(), 180_001, "every line, plus the EOF line");
            assert_eq!(rows[179_999], "180000", "the tail");
        });
    }

    /// The lines kept stop at their limit, and the finished pager says the tail
    /// was cut rather than ending silently.
    #[test]
    fn a_capture_past_its_limit_keeps_its_start_and_says_so() {
        with_app(|app| {
            app.start_landed_capture("printf 'HEAD\nTAIL\n'", "big", "big");
            let view = app.view.project_mut().pager.as_mut().unwrap();
            // `HEAD` and a tty's line end.
            view.output = Some(Output::kept_up_to(6, usize::MAX));
            drain_capture_to_exit(app);
            assert_eq!(
                pager_rows(app),
                [
                    "HEAD",
                    "[EOF: the output went over 64 MiB; the end is left out]",
                    "[EOF: exit 0]",
                ]
            );
        });
    }

    /// A reader at the bottom follows new output; a reader who scrolled up to
    /// read is left where they are.
    #[test]
    fn the_pager_follows_output_only_for_a_reader_at_the_bottom() {
        with_app(|app| {
            // Printed by the program, not typed: the terminal's echo of a
            // typed line can land inside a line the program is printing.
            let lines = numbered_lines("line ", 1..=30);
            let dir = app.state.cur().listing.dir.clone();
            std::fs::write(dir.join("lines"), &lines).unwrap();
            app.start_landed_capture("cat lines; read -r go; echo more; cat", "cat", "cat");
            app.view
                .project()
                .pager
                .as_ref()
                .unwrap()
                .last_viewport_h
                .set(10);
            drain_capture_until(app, "thirty lines", |a| {
                pager_rows(a).iter().eq(lines.lines())
            });
            let view = app.view.project().pager.as_ref().unwrap();
            assert!(
                view.scroll + view.page_lines(10) >= view.line_count(),
                "the newest line is on screen: scroll {} of {} lines",
                view.scroll,
                view.line_count()
            );

            app.view.project_mut().pager.as_mut().unwrap().scroll = 0;
            write_to_capture(app, b"\n");
            drain_capture_until(app, "more output", |a| {
                pager_rows(a).iter().any(|l| l == "more")
            });
            assert_eq!(
                app.view.project().pager.as_ref().unwrap().scroll,
                0,
                "a reader who scrolled up stays put"
            );
        });
    }

    /// After `^Z` the capture's output belongs to its task: the pager drain
    /// leaves it alone, the task's `[N+]` divider appears once (not on every
    /// chunk), and its exit is reported with its code.
    #[test]
    fn a_backgrounded_capture_flags_new_output_once_and_reports_its_exit() {
        with_app(|app| {
            app.start_landed_capture("cat; exit 3", "cat", "cat");
            app.background_capture();
            assert!(!app.drain_pending_capture(), "no capture is live");

            let task_has = |a: &App, text: &str| {
                String::from_utf8_lossy(&a.runtime.background_tasks.tasks[0].buffer).contains(text)
            };
            write_to_task(app, b"first\n");
            let answers = drain_tasks_until(app, "the first output", |a| task_has(a, "first"));
            assert_eq!(answers.last(), Some(&true), "the [N+] divider appears");
            assert!(app.runtime.background_tasks.tasks[0].has_unread_output);

            write_to_task(app, b"second\n");
            let answers = drain_tasks_until(app, "the second output", |a| task_has(a, "second"));
            assert!(
                answers.iter().all(|drew| !drew),
                "more output doesn't change the divider: {answers:?}"
            );

            write_to_task(app, b"\x04"); // ^D ends `cat`; the shell exits 3
            let answers = drain_tasks_until(app, "the task to exit", |a| {
                !matches!(
                    a.runtime.background_tasks.tasks[0].status,
                    TaskStatus::Running
                )
            });
            assert_eq!(answers.last(), Some(&true), "the exit must draw");
            assert!(matches!(
                app.runtime.background_tasks.tasks[0].status,
                TaskStatus::Exited(crate::pane::pty_host::ProgramEnd::Code(3))
            ));
            let flash = app.flash_text().unwrap_or_default();
            assert!(flash.starts_with("task #1 (cat): exit 3 ("), "{flash}");
        });
    }

    #[test]
    fn a_background_task_that_succeeds_is_marked_exited_zero() {
        with_app(|app| {
            app.start_landed_capture("true", "true", "true");
            app.background_capture();
            drain_tasks_until(app, "the task to exit", |a| {
                !matches!(
                    a.runtime.background_tasks.tasks[0].status,
                    TaskStatus::Running
                )
            });
            assert!(matches!(
                app.runtime.background_tasks.tasks[0].status,
                TaskStatus::Exited(crate::pane::pty_host::ProgramEnd::Code(0))
            ));
            let flash = app.flash_text().unwrap_or_default();
            assert!(flash.starts_with("task #1 (true): exit 0 ("), "{flash}");
        });
    }

    #[test]
    fn streaming_capture_parses_each_byte_linearly_not_quadratically() {
        with_app(|app| {
            app.start_landed_capture("cat", "cat", "cat");
            let chunks = 12usize;
            let payload_line = "x".repeat(500);
            let mut total_bytes = 0usize;
            let parsed = crate::ui::ansi_lines::parsed_in_tests::during(|| {
                for i in 0..chunks {
                    let marker = format!("CHUNK_{i:02}_{payload_line}\n");
                    total_bytes += marker.len();
                    write_to_capture(app, marker.as_bytes());
                    let needle = format!("CHUNK_{i:02}_");
                    drain_capture_until(app, "chunk landed", |a| {
                        pager_rows(a).iter().any(|l| l.starts_with(&needle))
                    });
                }
            });
            // With 12 chunks of ~510 bytes, quadratic re-parsing parses ~12*13/2 = 78x
            // a single chunk (>6x total_bytes). Incremental parsing parses ~1x (plus
            // small SGR/sentinel overhead and any PTY echo of the input).
            assert!(
                parsed <= total_bytes * 3,
                "streaming capture re-parsed {parsed} bytes for {total_bytes} bytes of input"
            );
        });
    }
}
