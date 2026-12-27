//! A backgrounded task's pager view: its output so far and how it stands.

use super::{BackgroundTask, TaskStatus, status_glyph};
use crate::app::jarred_tasks::ended_words;
use crate::app::{App, buffer_to_lines, eof_marker_line};
use crate::ui::pager::PagerView;

impl App {
    /// The view for `task`, whose id is `id`.
    pub fn build_task_viewer_for(id: u32, task: &BackgroundTask) -> PagerView {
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
        let title = format!(
            "{} [task #{id}] {} — {status_text}",
            status_glyph(&task.status),
            spyc_jar::clean::shown_name(&task.cmd_display)
        );
        let mut view = PagerView::new_plain(title, Vec::new());
        view.lines = buffer_to_lines(&task.buffer).into();
        view.task_id = Some(id);
        // Task viewer is a peek -- don't push it to buffer history on
        // close UNLESS the task has exited (handled separately on
        // close: a snapshot is built and pushed). Suppress the default
        // close-time push.
        view.no_history = true;
        view.saveable = true;
        let running = matches!(task.status, TaskStatus::Running);
        // Suppress [EOF]/tilde markers while the underlying task is
        // still running -- the buffer is live, not finalized.
        view.streaming = running;
        // Once the task has exited, anchor an EOF marker to the bottom
        // of content so it's visible even when output exceeds the
        // viewport. The render-time [EOF] only appears in unused
        // viewport rows below content.
        if !running {
            view.lines.push_back(eof_marker_line(&status_text));
            view.eof_in_content = true;
        }
        view.scroll_to_bottom_auto();
        view
    }
}
