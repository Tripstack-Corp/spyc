//! A crash's end of the captures and tasks still starting, or being taken
//! back, as `pane_starts::left` is of the tabs. A quit ends them instead
//! (`at_quit`).

use super::{App, CaptureStart, END_WAIT};

impl App {
    /// [`App::leave_starts_in_flight`], of the captures and tasks.
    pub(in crate::app) fn leave_task_starts_in_flight(&mut self) -> usize {
        let runtime = &self.runtime;
        let mut waiting: Vec<u64> = (runtime.background_tasks.tasks.iter())
            .map(|t| (t.jar_start, &t.host))
            .chain((runtime.pending_capture.iter()).map(|c| (c.jar_start, &c.host)))
            .filter_map(|(start, host)| start.filter(|_| host.leave_start()))
            .collect();
        for CaptureStart { id, host, .. } in self.runtime.capture_starts.drain() {
            let awaited = waiting.contains(&id);
            waiting.retain(|w| *w != id);
            match host {
                Ok(host) if awaited => host.sever_jar(),
                Ok(mut host) => host.shutdown(END_WAIT),
                Err(_) => {}
            }
        }
        self.runtime.capture_starts.leave();
        waiting.len()
    }
}
