//! `^C` and `^\` on a capture or task whose jar is still starting (#2579):
//! there is no program to signal yet. A start is cancelled as a closed tab's
//! is: its stand-in goes, and the start gives up (`jar::Watch::wanted`), or
//! is ended once it lands if its program has begun. A program being taken back
//! runs already, and a take-back that gave up would leave it running in its
//! jar: the signal is kept for it, and sent as it lands.

use spyc_jar::proto::JarSignal;

use super::App;
use crate::app::TaskStatus;
use crate::pane::jar::Lost;
use crate::pane::pty_host::{ProgramEnd, PtyHost};

/// What the user is told of a signal kept for a program being taken back.
const KEPT: &str = "its program is being taken back from its jar, and is signalled once it is";

/// The take-back `host` stands in for, if its `start` is one: a fresh start's
/// stand-in names no jar.
fn take_back(start: Option<u64>, host: &PtyHost) -> Option<u64> {
    start.filter(|_| host.jar_socket().is_some())
}

impl App {
    /// Keep `signal` for the program the start `id` takes back. An interrupt
    /// never replaces a kill.
    fn keep_signal(&mut self, id: u64, signal: JarSignal) {
        let signals = &mut self.runtime.capture_start_ids.signals;
        let kept = signals.entry(id).or_insert(signal);
        if *kept != JarSignal::Kill {
            *kept = signal;
        }
    }

    /// Keep `signal` for the capture's program while it is being taken back.
    /// Whether it is.
    pub(in crate::app) fn keep_capture_signal(&mut self, signal: JarSignal) -> bool {
        let capture = self.runtime.pending_capture.as_ref();
        let Some(id) = capture.and_then(|c| take_back(c.jar_start, &c.host)) else {
            return false;
        };
        self.keep_signal(id, signal);
        self.set_active_pager_flash(KEPT.to_string());
        true
    }

    /// `^C` on the task `id` while its jar is starting: what was done, or
    /// `None` when no start is under way.
    pub(in crate::app) fn cancel_task_start(&mut self, id: u32) -> Option<String> {
        let tasks = &mut self.runtime.background_tasks.tasks;
        let task = tasks.iter_mut().find(|t| t.id == id)?;
        if let Some(start) = take_back(task.jar_start, &task.host) {
            self.keep_signal(start, JarSignal::Interrupt);
            return Some(format!("task #{id}: {KEPT}"));
        }
        task.jar_start.take()?;
        // The start sees its stand-in go now, as it does a closed tab's.
        let _ = task.host.child.kill();
        task.host.closed = true;
        task.status = TaskStatus::Exited(ProgramEnd::Lost(Lost::Unstarted));
        task.finished_at = Some(std::time::Instant::now());
        Some(format!("task #{id}: cancelled before it started"))
    }
}
