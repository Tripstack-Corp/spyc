//! The `!` captures and background tasks whose programs run in jars, as a
//! session saves them and a restore takes them back. A capture's jar keeps its
//! output until a spyc reads it, so after a crash `spyc -r` reopens each as a
//! background task, its jar taken back on a worker (`app::capture_starts`) and
//! its output replayed from the oldest byte the jar holds. Its program is never
//! started again: a jar that's gone ends the task saying so. A restore of a
//! session another spyc still runs takes none: they're that spyc's.
//!
//! A task whose program may run on without this spyc
//! ([`TaskStatus::let_go`]), its jar having let spyc go (#1806) or out of
//! reach (#2045), stays in the list and in the saved session, with no field
//! of its own there: a restore takes it back as any other. So does a capture
//! that ends so, as a task. `C` takes one back here, and `:task-drop` leaves
//! its program to run on. A task a restore kept for a later one, its jar not
//! having answered, is only named in session info here, and saved all the same
//! (`orphan_jars::kept`, #2339).

use std::hash::Hash;

use crate::pane::jar::Lost;
use crate::pane::pty_host::{ProgramEnd, PtyHost};
use crate::state::sessions::SavedTask;

use super::tasks::{BackgroundTask, TaskStatus};
use super::{App, PendingCapture};

/// The most of a reason a title or a flash shows.
const WHY_AT_MOST: usize = 120;

impl TaskStatus {
    /// Whether the task's program may run on without this spyc: its jar let
    /// spyc go, or can't be reached. It stays in the list and the saved
    /// session until it is taken back or dropped.
    pub const fn let_go(&self) -> bool {
        matches!(
            self,
            Self::Exited(ProgramEnd::Lost(Lost::Held | Lost::Unreached))
        )
    }
}

/// Why the `saved` task isn't taken back, naming its program alone.
pub(in crate::app) fn not_restored(saved: &SavedTask, why: &anyhow::Error) -> String {
    let name = crate::pane::tabs::task_name(&saved.title);
    format!(
        "restore: task {}: {why:#}",
        crate::pane::tabs::shown_label(&name)
    )
}

impl App {
    /// The captures and tasks a save records: this spyc's own, and those a
    /// restore here kept for a later one.
    pub(super) fn saved_tasks(&self) -> Vec<SavedTask> {
        let mut tasks = self.own_jarred_tasks();
        for kept in self.tasks_kept_for_a_later_restore() {
            if tasks.iter().all(|t| t.jar_socket != kept.jar_socket) {
                tasks.push(kept.clone());
            }
        }
        tasks
    }

    /// This spyc's captures and tasks whose programs run in jars, or may.
    pub(super) fn own_jarred_tasks(&self) -> Vec<SavedTask> {
        let capture = self
            .runtime
            .pending_capture
            .iter()
            .filter(|c| !c.finished)
            .filter_map(|c| saved(&c.title, &c.cmd_display, &c.host));
        let tasks = self
            .runtime
            .background_tasks
            .tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Running) || t.status.let_go())
            .filter_map(|t| saved(&t.title, &t.cmd_display, &t.host));
        capture.chain(tasks).collect()
    }

    /// Whether [`Self::saved_tasks`] would be non-empty, without allocating a
    /// `Vec<SavedTask>` on every wakeup.
    pub(super) fn has_saved_tasks(&self) -> bool {
        let live_capture = self
            .runtime
            .pending_capture
            .iter()
            .filter(|c| !c.finished)
            .any(|c| c.host.jar_socket().is_some());
        if live_capture {
            return true;
        }
        let live_task = self
            .runtime
            .background_tasks
            .tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Running) || t.status.let_go())
            .any(|t| t.host.jar_socket().is_some());
        live_task || !self.tasks_kept_for_a_later_restore().is_empty()
    }

    /// [`Self::saved_tasks`]'s part of the session's fingerprint.
    pub(super) fn hash_saved_tasks(&self, h: &mut std::collections::hash_map::DefaultHasher) {
        if !self.has_saved_tasks() {
            const EMPTY: &[SavedTask] = &[];
            EMPTY.hash(h);
            return;
        }
        self.saved_tasks().hash(h);
    }

    /// Take back each saved task's jar, as a background task on a stand-in
    /// until its jar's host lands.
    pub(in crate::app) fn restore_tasks(&mut self, tasks: &[SavedTask]) {
        for saved in tasks {
            self.no_longer_kept(&[&saved.jar_socket]);
            let (host, jar_start) = match self.retake_task_host(&saved.jar_socket) {
                Ok(started) => started,
                Err(e) => {
                    self.state.flash_error(not_restored(saved, &e));
                    continue;
                }
            };
            let id = self.runtime.background_tasks.allocate_id();
            self.runtime.background_tasks.tasks.push(BackgroundTask {
                id,
                title: saved.title.clone(),
                cmd_display: saved.cmd_display.clone(),
                host,
                buffer: Vec::new(),
                status: TaskStatus::Running,
                started: std::time::Instant::now(),
                finished_at: None,
                has_unread_output: false,
                viewed_in_task_viewer: false,
                paused: false,
                jar_start: Some(jar_start),
                why: None,
            });
        }
    }

    /// Keep `capture`, which its jar let go as `end` says, its program running
    /// on or perhaps so, as a background task: the saved session names its
    /// jar, for a restore to take back (#1806). Its pager, still open, is that
    /// task's viewer.
    pub(super) fn keep_let_go_capture(
        &mut self,
        capture: PendingCapture,
        end: ProgramEnd,
        why: Option<String>,
    ) {
        let tasks = &mut self.runtime.background_tasks;
        let id = capture.original_id.unwrap_or_else(|| tasks.allocate_id());
        tasks.tasks.push(BackgroundTask {
            id,
            title: capture.title,
            cmd_display: capture.cmd_display,
            host: capture.host,
            buffer: capture.buffer,
            status: TaskStatus::Exited(end),
            started: capture.started,
            finished_at: Some(std::time::Instant::now()),
            has_unread_output: false,
            viewed_in_task_viewer: true,
            paused: false,
            jar_start: None,
            why,
        });
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            view.task_id = Some(id);
            view.no_history = true;
        }
        self.state.flash_info(format!(
            "kept as task #{id}: its program may run on without this spyc"
        ));
    }

    /// Take back the jar of task `id`, which was let go
    /// ([`TaskStatus::let_go`]): it runs again as a task here once its jar
    /// lands, or ends as it did, saying why. Nothing is started afresh.
    pub(super) fn take_back_let_go_task(&mut self, id: u32) {
        let mut tasks = std::mem::take(&mut self.runtime.background_tasks.tasks);
        if let Some(task) = tasks.iter_mut().find(|t| t.id == id)
            && let Some(socket) = task.host.jar_socket().map(std::path::Path::to_path_buf)
            && let Some(start) = self.retake_lapsed_host(&mut task.host, &socket, None)
        {
            task.jar_start = Some(start);
            task.status = TaskStatus::Running;
            // Its jar gives its output again from the oldest byte it holds.
            task.buffer.clear();
            task.finished_at = None;
            task.why = None;
            self.state.flash_info(format!("task #{id}: taking it back"));
        }
        self.runtime.background_tasks.tasks = tasks;
    }

    /// `:task-drop [N]`: take a task that no longer runs here out of the list,
    /// and so out of the saved session. One that was let go keeps its program
    /// running in its jar.
    pub(super) fn drop_task(&mut self, target: Option<u32>) {
        let tasks = &mut self.runtime.background_tasks;
        let Some(id) = target.or_else(|| tasks.most_recent()) else {
            self.state.flash_error("no background tasks");
            return;
        };
        let Some(task) = tasks.tasks.iter().find(|t| t.id == id) else {
            self.state.flash_error(format!("no task #{id}"));
            return;
        };
        if matches!(task.status, TaskStatus::Running) {
            self.state.flash_error(format!(
                "task #{id} still runs: :fg {id}, then ^\\, ends it"
            ));
            return;
        }
        if self
            .active_pager_ref()
            .is_some_and(|v| v.task_id == Some(id))
        {
            self.clear_pager();
        }
        let Some(task) = self.runtime.background_tasks.take(id) else {
            return;
        };
        self.view.needs_full_repaint = true;
        if task.status.let_go() {
            self.state.flash_info(format!(
                "task #{id} dropped: its program may run on in its jar (spyc --jars)"
            ));
            // Its connection first, so ending the host ends nothing in the jar.
            task.host.sever_jar();
            self.end_capture(task.host);
        } else {
            self.state.flash_info(format!("task #{id} dropped"));
        }
    }
}

/// Why the program of `host`, whose jar let this spyc go or can't be
/// reached, isn't this spyc's any more, short, for its titles; `None` when
/// `end`'s label says it all. `output`, what its pager shows, ends with the
/// same and what can be done about a task, in place of what a tab would say.
pub(super) fn say_let_go(output: &mut Vec<u8>, host: &PtyHost, end: &ProgramEnd) -> Option<String> {
    let why = if let Some(met) = host.jar_met() {
        if !output.is_empty() && !output.ends_with(b"\n") {
            output.extend_from_slice(b"\r\n");
        }
        format!(
            "its jar sent a message this spyc doesn't know (kind {}); a newer spyc may",
            met.kind
        )
    } else {
        // A stand-in's note is the last thing printed: a tab's, or a failed
        // take-back's (`capture_starts`).
        let last = |words: &[u8]| output.windows(words.len()).rposition(|w| w == words);
        let note = last(b"This tab's ").max(last(b"spyc: "))?;
        let said = String::from_utf8_lossy(&output[note..]).into_owned();
        output.truncate(note);
        let said = said.lines().next().unwrap_or_default();
        let said = said.split(". ").next().unwrap_or_default();
        let said = said.trim_start_matches("spyc: ").trim_end_matches('.');
        said.replace("This tab's ", "its ")
    };
    output.extend_from_slice(
        format!(
            "spyc: {why}\r\n:resume, or C in its viewer, takes it back once it can be; \
             :task-drop takes it out of the list and leaves its program running.\r\n"
        )
        .as_bytes(),
    );
    let held = *end == ProgramEnd::Lost(Lost::Held);
    held.then(|| spyc_jar::clean::shown(&why, WHY_AT_MOST))
}

/// How a capture or task ended, with `why` its program was let go.
pub(super) fn ended_words(end: &ProgramEnd, why: Option<&str>) -> String {
    why.map_or_else(|| end.to_string(), |why| format!("{end}: {why}"))
}

/// A capture or task as a save records it, when its program runs in a jar.
fn saved(title: &str, cmd_display: &str, host: &PtyHost) -> Option<SavedTask> {
    host.jar_socket().map(|socket| SavedTask {
        title: title.to_string(),
        cmd_display: cmd_display.to_string(),
        jar_socket: socket.to_path_buf(),
    })
}
