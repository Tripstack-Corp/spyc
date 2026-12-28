//! The task viewer: a pager over a background task's buffer, which it only
//! reads (`gB`, `:task N`, `[t`/`]t`).

use super::{BackgroundTask, TaskStatus, status_glyph};
use crate::app::jarred_tasks::ended_words;
use crate::app::{App, eof_marker_line};
use crate::ui::pager::PagerView;

impl App {
    /// Build a "task viewer" pager view -- a peek into a backgrounded
    /// task's buffered output without taking ownership (the way `:fg`
    /// does). The view's `task_id` is set so the main loop can refresh
    /// it from the live buffer while the task is running.
    fn build_task_viewer(&self, id: u32) -> Option<PagerView> {
        let task = self
            .runtime
            .background_tasks
            .tasks
            .iter()
            .find(|t| t.id == id)?;
        Some(Self::build_task_viewer_for(id, task))
    }

    pub fn build_task_viewer_for(id: u32, task: &BackgroundTask) -> PagerView {
        let mut view = PagerView::new_plain("", Vec::new());
        Self::show_task(&mut view, id, task);
        view.task_id = Some(id);
        // Task viewer is a peek -- don't push it to buffer history on
        // close UNLESS the task has exited (handled separately on
        // close: a snapshot is built and pushed). Suppress the default
        // close-time push.
        view.no_history = true;
        view.saveable = true;
        view.eof_in_content = !view.streaming;
        view.scroll_to_bottom_auto();
        view
    }

    /// Have `view` show `task` as it now is, at the cost of what is new in it.
    pub(in crate::app) fn show_task(view: &mut PagerView, id: u32, task: &BackgroundTask) {
        let elapsed = task
            .finished_at
            .map_or_else(|| task.started.elapsed(), |f| f - task.started)
            .as_secs();
        let status_text = match &task.status {
            TaskStatus::Running => format!("running ({elapsed}s)"),
            TaskStatus::Exited(end) => {
                format!("{} ({elapsed}s)", ended_words(end, task.why.as_deref()))
            }
            TaskStatus::Crashed(msg) => format!("error: {msg} ({elapsed}s)"),
        };
        view.title = format!(
            "{} [task #{id}] {} — {status_text}",
            status_glyph(&task.status),
            spyc_jar::clean::shown_name(&task.cmd_display)
        );
        view.read_output(&task.buffer);
        // Suppress [EOF]/tilde markers while the underlying task is
        // still running -- the buffer is live, not finalized.
        view.streaming = matches!(task.status, TaskStatus::Running);
        // Once the task has exited, anchor an EOF marker to the bottom
        // of content so it's visible even when output exceeds the
        // viewport. The render-time [EOF] only appears in unused
        // viewport rows below content.
        if !view.streaming {
            view.finish_output();
            view.lines.push_back(eof_marker_line(&status_text));
        }
    }

    /// `gB` from the file list, or `:task N` colon command. Open the
    /// task viewer for `target` (or the most-recent task if `None`).
    /// Pushes the current pager (if any, and not no_history) to buffer
    /// history first so `[b` can walk back.
    pub fn open_task_viewer(&mut self, target: Option<u32>) {
        let Some(id) = target.or_else(|| self.runtime.background_tasks.most_recent()) else {
            self.state.flash_error("no background tasks");
            return;
        };
        let Some(view) = self.build_task_viewer(id) else {
            self.state.flash_error(format!("no task #{id}"));
            return;
        };
        // Mark viewed so promotion-to-history can fire on close.
        if let Some(task) = self
            .runtime
            .background_tasks
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
        {
            task.viewed_in_task_viewer = true;
            task.has_unread_output = false;
        }
        // Push the prior pager (if any, eligible) so `[b` can walk back.
        self.remember_pager_position();
        if let Some(prev) = self.view.project_mut().pager.take() {
            self.view.project_mut().pager_history.push(prev);
        }
        self.set_pager(view);
        self.view.needs_full_repaint = true;
    }

    /// `[t`/`]t` chord while a pager is open. Cycles the task viewer
    /// among bg tasks ordered by id. `direction = -1` for prev, `+1`
    /// for next.
    pub fn cycle_task_viewer(&mut self, direction: i32) {
        if self.runtime.background_tasks.tasks.is_empty() {
            self.state.flash_info("no background tasks");
            return;
        }
        let current = self
            .view
            .project()
            .pager
            .as_ref()
            .and_then(|v| v.task_id)
            .and_then(|id| {
                self.runtime
                    .background_tasks
                    .tasks
                    .iter()
                    .position(|t| t.id == id)
            });
        let next_pos = match current {
            Some(pos) => {
                let n = self.runtime.background_tasks.tasks.len() as i32;
                let raw = pos as i32 + direction;
                ((raw % n + n) % n) as usize
            }
            None => {
                if direction < 0 {
                    self.runtime.background_tasks.tasks.len() - 1
                } else {
                    0
                }
            }
        };
        let id = self.runtime.background_tasks.tasks[next_pos].id;
        self.open_task_viewer(Some(id));
    }
}
