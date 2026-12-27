//! Background shell-capture tasks (`^Z` to background, `:fg` to resume).
//! A backgrounded `!` capture keeps its reader thread draining into a
//! per-task buffer with no pager attached; the task viewer / divider
//! glyphs / `:fg` / pause-resume all read this state.
//!
//! The conversion logic (backgrounding, `:fg`, task viewer, divider render,
//! pause/resume) stays in `app` and reads these fields directly, so the
//! struct/enum and their fields are `pub`.

use anyhow::Result;

use crate::pane::pty_host::{ProgramEnd, PtyHost, Verdict};
use crate::pane::tabs::AsGiven;
use crate::pane::{Pane, PaneTabs, TabEntry, TabInfo};
use crate::ui::pager::PagerView;

use super::jarred_tasks::ended_words;
use super::{App, Effect, PendingCapture, SigOk, buffer_to_lines, eof_marker_line, state};
use spyc_jar::proto::JarSignal;

mod done_counts;
pub use done_counts::DoneCounts;

/// Lifecycle state of a backgrounded shell capture.
#[derive(Debug)]
pub enum TaskStatus {
    /// Reader thread is still running; child has not exited.
    Running,
    /// The child was reaped: how it ended.
    Exited(ProgramEnd),
    /// `child.wait()` returned an error -- inner is the message.
    Crashed(String),
}

/// The status glyph for a background task's pager title: ✓ on a clean exit,
/// ✗ on a non-zero exit, a signal or a crash, ? on an end with no exit to
/// judge by, ⏳ while still running. Shared by the `:fg`/static exited pager
/// and the `:task N` viewer so the mapping stays in one place (only the
/// surrounding status *text* differs between them).
const fn status_glyph(status: &TaskStatus) -> &'static str {
    match status {
        TaskStatus::Running => "\u{23f3}", // ⏳
        TaskStatus::Exited(end) => end.glyph(),
        TaskStatus::Crashed(_) => "\u{2717}", // ✗
    }
}

/// A capture that has been moved off the foreground pager into the
/// background. Same plumbing as `PendingCapture` (child, writer, rx,
/// buffer); the reader thread spawned by `spawn_capture` keeps draining
/// into `buffer` even though no pager is attached.
pub struct BackgroundTask {
    pub id: u32,
    pub title: String,
    pub cmd_display: String,
    /// Shared pty kernel, the same shape as `PendingCapture`'s and `Pane`'s, so
    /// a task can become a pane and a pane a task (the host moves between
    /// containers; the pty stays running).
    pub host: PtyHost,
    pub buffer: Vec<u8>,
    pub status: TaskStatus,
    pub started: std::time::Instant,
    pub finished_at: Option<std::time::Instant>,
    /// True whenever bytes arrived while the task was sitting in the
    /// background. Reset on `:fg`. Drives the `[N+]` vs `[N●]` glyph
    /// in the divider so the user can see at a glance which task has
    /// fresh output to look at.
    pub has_unread_output: bool,
    /// Set true once the user opens the task in the task viewer
    /// (`[t`/`]t`, `gB`, or `:task N`). Combined with `Exited`/`Crashed`
    /// status, this is what triggers the on-close promotion to buffer
    /// history -- viewing acts as the user's "I've seen this" ack.
    pub viewed_in_task_viewer: bool,
    /// True while the task is paused (SIGSTOP delivered, no further
    /// SIGCONT yet). Toggled by `:pause`/`:resume` (and `S`/`C` in
    /// the task viewer). The reader thread keeps blocking on read
    /// until the child resumes; status stays Running because the
    /// child hasn't exited.
    pub paused: bool,
    /// A capture's jar start still under way: its host is a stand-in until
    /// that start lands (`app::capture_starts`).
    pub jar_start: Option<u64>,
    /// Why its program was let go ([`TaskStatus::let_go`]), when more than
    /// its status says.
    pub why: Option<String>,
}

/// Soft cap on per-task buffered output. When exceeded, drop bytes from
/// the head (keep the tail) -- the tail of a long build is what the user
/// usually wants. 1 MB ≈ ~10K lines of plain text.
pub const TASK_BUFFER_CAP: usize = 1_048_576;

pub struct BackgroundTasks {
    pub tasks: Vec<BackgroundTask>,
    next_id: u32,
}

impl BackgroundTasks {
    pub const fn new() -> Self {
        Self {
            tasks: Vec::new(),
            next_id: 1,
        }
    }

    pub const fn allocate_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Most-recently-added task id (LIFO order), regardless of status.
    /// `:fg` with no arg uses this.
    pub fn most_recent(&self) -> Option<u32> {
        self.tasks.last().map(|t| t.id)
    }

    pub fn take(&mut self, id: u32) -> Option<BackgroundTask> {
        let pos = self.tasks.iter().position(|t| t.id == id)?;
        Some(self.tasks.remove(pos))
    }

    pub fn running_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Running))
            .count()
    }

    /// The finished tasks, counted by how they ended.
    pub fn done_counts(&self) -> DoneCounts {
        let mut counts = DoneCounts::default();
        for task in &self.tasks {
            let verdict = match &task.status {
                TaskStatus::Running => continue,
                TaskStatus::Exited(end) => end.verdict(),
                TaskStatus::Crashed(_) => Verdict::Failed,
            };
            match verdict {
                Verdict::Succeeded => counts.succeeded += 1,
                Verdict::Failed => counts.failed += 1,
                Verdict::Unknown => counts.unknown += 1,
            }
        }
        counts
    }
}

impl App {
    /// Spawn a captured shell command and install the streaming pager
    /// view + `pending_capture` so the loop can drain output. Used by
    /// the `!` prompt, `:!`, `:!!`, and the `!?` history re-execute —
    /// `cmd_display` lets `:!!` show `!` while titling with the actual
    /// resolved command.
    pub fn start_capture(&mut self, expanded: &str, title_cmd: &str, cmd_display: &str) {
        // A path inside a mount is no directory, and the pty would start the
        // child in `$HOME` instead: refused as the `!` key is, however the
        // command got here (`:!`, `:!!`).
        if let Some(why) = self
            .state
            .mount_refusal(&crate::keymap::Action::ShellCapturedPrompt)
        {
            self.state.flash_error(why);
            return;
        }
        // Run in the FOCUSED column's dir (like `;`/`$` shell spawns + every
        // other prompt op since per-column), so `!touch foo` lands where the
        // user is looking — column `b`'s worktree, not `a`/PROJECT_HOME.
        let dir = self.state.asked_dir().to_path_buf();
        self.start_capture_in(expanded, title_cmd, cmd_display, &dir);
    }

    /// [`Self::start_capture`], run in `dir`: a make target runs from its
    /// Makefile's directory.
    pub fn start_capture_in(
        &mut self,
        expanded: &str,
        title_cmd: &str,
        cmd_display: &str,
        dir: &std::path::Path,
    ) {
        let title = format!("! {title_cmd}");
        match self.capture_host(
            expanded,
            dir,
            super::jar_info::capture_info(cmd_display, &title),
        ) {
            Ok((host, jar_start)) => {
                // Install the capture's channel wake (a generic `Wake::Sink`
                // edge — the loop re-scans on it). Survives the ^Z/:fg
                // round-trip with the host, so no re-install there. Self-wake
                // sweeps any bytes that landed during the install window.
                let wake = self.make_sink_wake();
                host.set_wake(wake);
                host.fire_wake_now();
                let mut view =
                    PagerView::new_plain(format!("\u{23f3} {title} — running... (0s)"), Vec::new());
                view.streaming = true;
                self.set_pager(view);
                // Spill the full output to disk so the finished pager isn't
                // limited to the front-trimmed live `buffer` (see `full_log`).
                let full_log = self.new_capture_spill();
                self.runtime.pending_capture = Some(PendingCapture {
                    host,
                    buffer: Vec::new(),
                    title,
                    cmd_display: cmd_display.to_string(),
                    started: std::time::Instant::now(),
                    finished: false,
                    original_id: None,
                    full_log,
                    jar_start,
                });
            }
            Err(e) => self.state.flash_error(format!("exec: {e:#}")),
        }
    }

    /// Create a fresh on-disk spill file for a new `!` capture inside the
    /// session-scoped spill dir (lazily creating the dir, `0700` with a random
    /// name, through `state::private::temp_dir`). Returns the open
    /// append handle + path, or `None` if the dir / file couldn't be created —
    /// the capture then degrades to the front-trimmed in-memory `buffer`.
    fn new_capture_spill(&mut self) -> Option<super::capture::CaptureSpill> {
        capture_spill_in(&mut self.runtime.capture_spill_dir)
    }

    /// `^Z` from inside a streaming `!` capture pager. Move the running
    /// capture into `background_tasks` and close the pager. The reader
    /// thread (spawned by `spawn_capture`) keeps running, so output
    /// keeps accumulating into the task buffer for later `:fg`.
    pub fn background_capture(&mut self) {
        let Some(capture) = self.runtime.pending_capture.take() else {
            return;
        };
        let id = capture
            .original_id
            .unwrap_or_else(|| self.runtime.background_tasks.allocate_id());
        let task = BackgroundTask {
            id,
            title: capture.title,
            cmd_display: capture.cmd_display.clone(),
            host: capture.host,
            buffer: capture.buffer,
            status: TaskStatus::Running,
            started: capture.started,
            finished_at: None,
            has_unread_output: false,
            viewed_in_task_viewer: false,
            paused: false,
            jar_start: capture.jar_start,
            why: None,
        };
        self.runtime.background_tasks.tasks.push(task);
        self.clear_pager();
        self.view.needs_full_repaint = true;
        self.state
            .flash_info(format!("task #{id} backgrounded — :fg to resume"));
    }

    /// Pause a backgrounded task by sending SIGSTOP to its process
    /// group. A task's program leads a session and process group of its
    /// own, so `kill(-pid, SIGSTOP)` halts the whole subprocess
    /// tree (e.g. `make → cc → ld` all stop together) rather than
    /// just the direct child.
    ///
    /// `target` of None pauses the most-recent task; numeric arg
    /// targets a specific id. No-op (with flash) if the target is
    /// not Running, doesn't exist, or is already paused.
    pub fn pause_task(&mut self, target: Option<u32>) -> Vec<Effect> {
        let Some(id) = target.or_else(|| self.runtime.background_tasks.most_recent()) else {
            self.state.flash_error("no background tasks");
            return Vec::new();
        };
        let Some(task) = self
            .runtime
            .background_tasks
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
        else {
            self.state.flash_error(format!("no task with id {id}"));
            return Vec::new();
        };
        if !matches!(task.status, TaskStatus::Running) {
            self.state.flash_error(format!("task #{id} is not running"));
            return Vec::new();
        }
        if task.paused {
            self.state.flash_info(format!("task #{id} already paused"));
            return Vec::new();
        }
        if task.host.process_id().is_none() {
            self.state.flash_error(format!("task #{id}: no process id"));
            return Vec::new();
        }
        // SIGSTOP to the process group (uncatchable, so the child can't
        // refuse; the reader thread keeps blocking on read until SIGCONT),
        // through its jar when it runs in one. The signal, the `paused`
        // toggle, and the flash all run in `run_effects` (the sole
        // side-effect executor).
        vec![Effect::SignalGroup {
            sig: JarSignal::Stop,
            on_ok: SigOk::Pause(id),
            on_err: format!("task #{id}: SIGSTOP failed"),
        }]
    }

    /// Send SIGINT to a running task's process group. Mirrors what
    /// pressing ^C in a normal terminal does: child's tty driver
    /// delivers SIGINT and the child decides whether to exit
    /// (default) or trap. Returns the human-readable result for the
    /// caller to flash in the right place (pager footer, status
    /// bar, etc.). `None` target = most-recent task.
    /// One whose jar is still starting is cancelled
    /// (`capture_starts::cancel`).
    pub fn interrupt_task(&mut self, target: Option<u32>) -> Result<String, String> {
        let id = target
            .or_else(|| self.runtime.background_tasks.most_recent())
            .ok_or_else(|| "no background tasks".to_string())?;
        if let Some(said) = self.cancel_task_start(id) {
            return Ok(said);
        }
        let task = self
            .runtime
            .background_tasks
            .tasks
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| format!("no task with id {id}"))?;
        if !matches!(task.status, TaskStatus::Running) {
            return Err("process already stopped".to_string());
        }
        if task.host.process_id().is_none() {
            return Err(format!("task #{id}: no process id"));
        }
        // The process group, through its jar when it runs in one, as
        // pause_task / resume_task. SIGINT lets the child clean up
        // (matches a real ^C); use ^\ in the live capture path for a
        // hard kill.
        task.host
            .signal(JarSignal::Interrupt)
            .map(|()| format!("task #{id}: sent SIGINT"))
            .map_err(|_| format!("task #{id}: SIGINT failed"))
    }

    /// Resume a paused task with SIGCONT, or take back one that was let go.
    pub fn resume_task(&mut self, target: Option<u32>) -> Vec<Effect> {
        let Some(id) = target.or_else(|| self.runtime.background_tasks.most_recent()) else {
            self.state.flash_error("no background tasks");
            return Vec::new();
        };
        let Some(task) = self
            .runtime
            .background_tasks
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
        else {
            self.state.flash_error(format!("no task with id {id}"));
            return Vec::new();
        };
        if task.status.let_go() {
            self.take_back_let_go_task(id);
            return Vec::new();
        }
        if !task.paused {
            self.state.flash_info(format!("task #{id} is not paused"));
            return Vec::new();
        }
        if task.host.process_id().is_none() {
            self.state.flash_error(format!("task #{id}: no process id"));
            return Vec::new();
        }
        // SIGCONT to the process group; the signal, the `paused` toggle,
        // and the flash all run in `run_effects`.
        vec![Effect::SignalGroup {
            sig: JarSignal::Continue,
            on_ok: SigOk::Resume(id),
            on_err: format!("task #{id}: SIGCONT failed"),
        }]
    }

    /// `:task-to-pane [N]` — promote a backgrounded `!` task to a new pane tab.
    /// The pty keeps running through the transition; we resize it to the
    /// bottom-pane geometry (capture spawned at terminal-rows × terminal-cols,
    /// the new tab slot is usually smaller), replay the captured buffer through
    /// a fresh terminal engine, wake the child if it was paused, and register
    /// the resulting `Pane` in `pane_tabs`. `BackgroundTask` lifecycle metadata
    /// (status, finished_at, has_unread_output, viewed_in_task_viewer) is
    /// dropped — the task is now a pane.
    ///
    /// Already-exited tasks are not promoted: `:fg` is the right
    /// route for static output (one-shot view of the captured
    /// buffer), and a dead pty would just immediately tear down
    /// the new tab. Flash-and-skip; the task stays in the bg
    /// list.
    pub fn promote_task_to_pane(&mut self, target: Option<u32>) {
        let Some(id) = target.or_else(|| self.runtime.background_tasks.most_recent()) else {
            self.state.flash_error("no background tasks");
            return;
        };
        // Its start lands on the task, so it moves once that has (#2595).
        let tasks = &self.runtime.background_tasks.tasks;
        if (tasks.iter()).any(|t| t.id == id && t.jar_start.is_some()) {
            self.state.flash_error(format!(
                "task #{id} is still starting; :task-to-pane once it runs"
            ));
            return;
        }
        // Had before the task is taken: with none it stays a task.
        let thread = match crate::pane::in_hand::ParserThread::start() {
            Ok(thread) => thread,
            Err(e) => {
                self.state.flash_error(format!("task #{id}: {e:#}"));
                return;
            }
        };
        let Some(mut task) = self.runtime.background_tasks.take(id) else {
            self.state.flash_error(format!("no task #{id}"));
            return;
        };
        if !matches!(task.status, TaskStatus::Running) {
            // Re-add so :fg still works. flash_error so the user
            // sees this as a non-action rather than silent.
            self.runtime.background_tasks.tasks.push(task);
            self.state.flash_error(format!(
                "task #{id} already exited; :fg to view its output instead"
            ));
            return;
        }

        // Capture-side TERM was `dumb`; promoting doesn't change
        // that — the child's TERM is set at spawn time. Plain shells
        // and SGR-colour output render fine; alt-screen TUIs (vim,
        // htop, lazygit) won't suddenly start working. Document via
        // the flash hint below.

        let (rows, cols) =
            self.tab_start_size(crate::agent::detect(&task.cmd_display).kind(), false);
        // Resize before building the parser so the engine's grid sizes
        // match the child's view. ioctl is best-effort — if it
        // fails, the geometry is just slightly off until the next
        // resize event.
        let _ = task.host.resize(rows, cols);

        // Replay the captured output through a fresh parser so
        // the visible grid reflects what the user saw in the
        // task viewer. Same scrollback budget Pane::spawn_with_env
        // uses (10K rows).
        let mut parser =
            <crate::pane::PaneEngine as crate::pane::engine::Engine>::new(rows, cols, 10_000);
        crate::pane::engine::Engine::process(&mut parser, &task.buffer);

        // Wake a paused task — it's user-facing now, no point
        // leaving SIGSTOP'd.
        if task.paused {
            #[cfg(unix)]
            let _ = task.host.signal(JarSignal::Continue);
        }

        // If the task viewer was open on this task, close it —
        // the task no longer exists in `background_tasks`, so the
        // viewer's task_id is stale.
        if self
            .view
            .project()
            .pager
            .as_ref()
            .is_some_and(|v| v.task_id == Some(id))
        {
            self.clear_pager();
        }

        let cmd = task.cmd_display.clone();
        // A `BackgroundTask` keeps no cwd, so the tab records the focused
        // column's, a best effort for `^a R` and `-r`; inside an archive, the
        // directory holding it, as a path in there names none. The child
        // already runs in its own cwd regardless.
        let cwd = self.state.cur_real_dir().to_path_buf();
        let label = task.title.clone();
        let wake = self.make_pane_wake();
        // Clear the task's reader-thread sink wake BEFORE `adopt_on` installs the
        // parser-worker PaneWake — the reader is shared, so a leftover sink
        // wake would fire a spurious `Wake::Sink` for what is now a pane
        // (double-wake alongside `Wake::Pane`).
        task.host.clear_wake_slot();
        let pane = Pane::adopt_on(thread, task.host, parser, wake);
        let mut info = TabInfo::new(&cmd, &cwd);
        info.relabel(&label);
        let entry = TabEntry::new(pane, info);

        self.state.active_project_mut().focus = state::Focus::Pane;
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            // It comes to the front, so the user lands looking at it.
            tabs.push(entry);
        } else {
            self.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry));
        }
        self.view.needs_full_repaint = true;
        let shown = crate::pane::tabs::shown_label(&label);
        self.state.flash_info(format!("task #{id} → tab '{shown}'"));
    }

    /// `:pane-to-task` — demote the active pane tab to a background task.
    /// Inverse of `:task-to-pane`: same `PtyHost` moves between containers, the
    /// pty keeps running through the transition.
    ///
    /// Buffer recovery is the open design call — vim's `^z` to
    /// background loses visual context, and we follow the same
    /// rule: the new task buffer starts empty, fresh output
    /// accumulates from the demote point. We don't seed from
    /// `screen.contents()` because the task buffer is ANSI bytes
    /// (so rebuild via `ansi-to-tui` works) and `screen.contents()`
    /// is plain text — seeding would erase colour. Acceptable;
    /// can revisit if users hit it.
    /// `:exec`: run the executable under the cursor as a `!` capture, as
    /// `!./name` would, so its output streams into the live pager.
    pub(super) fn execute_entry(&mut self) {
        let Some(row) = self.state.asked_row() else {
            self.state.flash_error("exec: nothing under the cursor");
            return;
        };
        let name = row
            .path
            .file_name()
            .map_or_else(|| row.display.clone(), |n| n.to_string_lossy().into_owned());
        if row.kind != crate::fs::EntryKind::Executable {
            self.state
                .flash_error(format!("exec: {name} is not executable"));
            return;
        }
        let run = format!("./{name}");
        self.start_capture(&crate::shell::shell_quote(&run), &run, &run);
    }

    pub fn demote_pane_to_task(&mut self) {
        // A tab whose terminal has closed closes below, ending its program.
        if self.asked_to_end_unseen() {
            return;
        }
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            self.state.flash_error("no pane to demote");
            return;
        };
        // Its start lands on the tab, so it moves once that has (#2595).
        if tabs.active().starting() {
            self.state
                .flash_error("this tab is still starting; :pane-to-task once it runs");
            return;
        }
        // A task is this machine's, in the tab and in a save.
        if let Some(far) = &tabs.active_info().far {
            let said = format!("this tab runs on {}, and a task runs here", far.host);
            self.state.flash_error(said);
            return;
        }
        let Some(entry) = tabs.take_active() else {
            self.state.flash_error("no pane to demote");
            return;
        };
        let TabEntry { pane, info, .. } = entry;
        // The demoted tab's `stashed_scrollback_pager` was just dropped (`..`);
        // reclaim its parked stream (if any) so it doesn't leak in the map.
        self.prune_orphaned_pager_streams();
        // Refuse to demote an already-exited pane. Its reader thread has
        // already returned, so the resulting task would never wake or finalize
        // — and with no poll floor, nothing would ever flip it out of `Running`
        // (a stuck, invisible task). The tab's already been taken, so dropping
        // `pane` here closes it.
        if pane.is_closed() {
            self.state.flash_info("pane already exited — closed it");
            if self
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .is_some_and(PaneTabs::is_empty)
            {
                self.runtime.project_mut().pane_tabs = None;
                self.state.active_project_mut().focus = state::Focus::FileList;
            }
            return;
        }
        // The buffer starts empty but for this: a program asks for marked
        // pastes once, and a tab made of the task starts from its buffer.
        let buffer = if pane.bracketed_paste_enabled() {
            crate::pane::paste::mode(true).to_vec()
        } else {
            Vec::new()
        };
        // Stop the parser worker and reclaim the byte receiver so
        // the background task's drain still sees raw bytes.
        let host = pane.take_host();
        // A pane host carries no sink wake (the pane woke via its now-stopped
        // parser worker), so install one for the task — its reader thread is
        // still alive and will fire `Wake::Sink` on bytes/EOF. Self-wake sweeps
        // any bytes delivered during the install window.
        let wake = self.make_sink_wake();
        host.set_wake(wake);
        host.fire_wake_now();
        // If we just took the last tab, drop the container so
        // layout / status / focus revert to "no pane open" state.
        if self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .is_some_and(PaneTabs::is_empty)
        {
            self.runtime.project_mut().pane_tabs = None;
            self.state.active_project_mut().focus = state::Focus::FileList;
        }

        let id = self.runtime.background_tasks.allocate_id();
        let label = info.label.as_given(AsGiven::TaskTitle).to_owned();
        let task = BackgroundTask {
            id,
            title: label.clone(),
            cmd_display: info.command,
            host,
            buffer,
            status: TaskStatus::Running,
            started: info.spawn_at,
            finished_at: None,
            has_unread_output: false,
            viewed_in_task_viewer: false,
            // A `^z`-suspended tab is still stopped: it stays so, as a paused
            // task that `C` / `:resume` continues.
            paused: info.suspended,
            jar_start: None,
            why: None,
        };
        self.runtime.background_tasks.tasks.push(task);
        self.view.needs_full_repaint = true;
        let shown = crate::pane::tabs::shown_label(&label);
        self.state.flash_info(format!(
            "tab '{shown}' → task #{id} (:fg or :task-to-pane to bring back)"
        ));
    }

    /// `:fg` (no arg) or `:fg N`. Bring a backgrounded task to the
    /// foreground. Still-running tasks resume as a streaming pager
    /// seeded with the buffer; already-exited tasks open as a static
    /// pager and are removed from the background list (one-shot view). One
    /// that was let go opens in its viewer, and stays.
    pub fn foreground_task(&mut self, target: Option<u32>) {
        if self.runtime.pending_capture.is_some() {
            self.state
                .flash_error("already in a foreground task — ^Z to send to background first");
            return;
        }
        let Some(id) = target.or_else(|| self.runtime.background_tasks.most_recent()) else {
            self.state.flash_error("no background tasks");
            return;
        };
        let tasks = &mut self.runtime.background_tasks;
        if (tasks.tasks.iter()).any(|t| t.id == id && t.status.let_go()) {
            self.open_task_viewer(Some(id));
            return;
        }
        let Some(task) = tasks.take(id) else {
            self.state.flash_error(format!("no task #{id}"));
            return;
        };

        // If the task was paused, auto-resume on foreground — the
        // user explicitly asked for it to be active again. Without
        // this, `:fg` on a paused task would re-attach the streaming
        // capture but the child would stay frozen.
        if task.paused {
            let _ = task.host.signal(JarSignal::Continue);
        }

        match task.status {
            TaskStatus::Running => {
                // Re-attach as a streaming capture. Seed the pager with
                // the buffered output BEFORE handing the buffer over to
                // `pending_capture`, otherwise the user sees an empty
                // pager (or, once new chunks arrive, content scrolled
                // to row 0 with the live tail off-screen) until the
                // streaming-tick rebuilds. Mirrors what
                // `build_task_viewer_for` does for `:task N`.
                let secs = task.started.elapsed().as_secs();
                let mut view = PagerView::new_plain(
                    format!(
                        "\u{23f3} {} — running... ({secs}s)",
                        spyc_jar::clean::shown_name(&task.title)
                    ),
                    Vec::new(),
                );
                view.lines = buffer_to_lines(&task.buffer).into();
                view.streaming = true;
                view.scroll_to_bottom_auto();
                self.set_pager(view);
                self.runtime.pending_capture = Some(PendingCapture {
                    host: task.host,
                    buffer: task.buffer,
                    title: task.title,
                    cmd_display: task.cmd_display,
                    started: task.started,
                    finished: false,
                    original_id: Some(task.id),
                    // A backgrounded task already front-trimmed its buffer, so
                    // there's no full history to spill — use the capped buffer.
                    full_log: None,
                    jar_start: task.jar_start,
                });
                self.state
                    .flash_info(format!("task #{id} resumed — ^Z to background again"));
            }
            status => {
                // Exited / Crashed -- open a static pager with
                // the buffered output and a final-state title.
                let elapsed_secs = task
                    .finished_at
                    .map_or_else(|| task.started.elapsed(), |f| f - task.started)
                    .as_secs();
                let status_text = match &status {
                    TaskStatus::Exited(end) => end.to_string(),
                    TaskStatus::Crashed(msg) => format!("error: {msg}"),
                    TaskStatus::Running => unreachable!(),
                };
                let title = format!(
                    "{} {} — {status_text} ({elapsed_secs}s)",
                    status_glyph(&status),
                    spyc_jar::clean::shown_name(&task.title)
                );
                let mut view = PagerView::new_plain(title, Vec::new());
                view.lines = buffer_to_lines(&task.buffer).into();
                view.saveable = true;
                view.scroll_to_bottom_auto();
                self.set_pager(view);
            }
        }
        self.view.needs_full_repaint = true;
    }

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

/// A new spill file for a `!` capture in `dir`, the session's spill
/// directory, made first when there is none.
/// The directory is `0700` and the file `0600` whatever the umask: a
/// capture's output is often something only this user should read.
fn capture_spill_in(dir: &mut Option<tempfile::TempDir>) -> Option<super::capture::CaptureSpill> {
    if dir.is_none() {
        *dir = crate::state::private::temp_dir("spyc-capture-").ok();
    }
    let dir = dir.as_ref()?;
    let path = dir
        .path()
        .join(format!("{}.log", uuid::Uuid::now_v7().simple()));
    let file = crate::state::private::open_file(&path, rustix::fs::OFlags::EXCL).ok()?;
    Some(super::capture::CaptureSpill {
        file,
        path,
        bytes: 0,
    })
}

#[cfg(test)]
mod spill_tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use crate::fork_lock::Fork;

    fn mode(path: &Path) -> u32 {
        path.symlink_metadata()
            .expect("its mode")
            .permissions()
            .mode()
            & 0o777
    }

    /// What `nobody` reads of `path`, a second user's read, through
    /// `setpriv`: only root can act as another user.
    fn read_as_nobody(path: &Path) -> std::process::Output {
        std::process::Command::new("setpriv")
            .args(["--reuid=65534", "--regid=65534", "--clear-groups", "cat"])
            .arg(path)
            .fork_output()
            .expect("setpriv runs")
    }

    /// A capture's spill directory is `0700` and its file `0600`, at whatever
    /// umask this process has (`state::private_tests` runs it at each).
    #[test]
    fn the_capture_spill_is_private() {
        let mut dir = None;
        let spill = super::capture_spill_in(&mut dir).expect("a spill file");
        let folder = spill.path.parent().expect("the spill directory");
        assert_eq!(mode(folder), 0o700, "the spill directory is open to others");
        assert_eq!(mode(&spill.path), 0o600, "the spill file is open to others");
    }

    /// A running `!` capture's output can't be read by a second user, at the
    /// usual umask 022. Root stands in for the user, since only root can read
    /// as another, so it runs only in the Linux container.
    #[test]
    #[ignore = "needs root, to read as a second user: the Linux container's R9 run"]
    fn a_second_user_cannot_read_a_running_capture() {
        use std::io::Write as _;
        assert_eq!(
            rustix::process::getuid().as_raw(),
            0,
            "run as root, which reads as a second user"
        );
        // Premise: at this umask, what is made without care a second user reads.
        let plain =
            std::env::temp_dir().join(format!("spyc-plain-{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir(&plain).unwrap();
        let _gone = std::mem::DropGuard::new((), |()| {
            let _ = std::fs::remove_dir_all(&plain);
        });
        assert_eq!(mode(&plain), 0o755, "premise: the umask is 022");
        let open = plain.join("open.log");
        crate::fork_lock::write_file(&open, "open\n").unwrap();
        assert!(
            read_as_nobody(&open).status.success(),
            "premise: a second user reads a plain file"
        );
        let mut dir = None;
        let mut spill = super::capture_spill_in(&mut dir).expect("a spill file");
        spill.file.write_all(b"the capture's output\n").unwrap();
        let read = read_as_nobody(&spill.path);
        assert!(
            !read.status.success(),
            "a second user read the capture's output: {}",
            String::from_utf8_lossy(&read.stdout)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{BackgroundTasks, DoneCounts, TaskStatus, status_glyph};
    use crate::pane::jar::Lost;
    use crate::pane::jar::test_dir::TestDir;
    use crate::pane::pty_host::ProgramEnd;

    #[test]
    fn status_glyph_maps_each_state() {
        assert_eq!(status_glyph(&TaskStatus::Running), "\u{23f3}"); // ⏳
        assert_eq!(
            status_glyph(&TaskStatus::Exited(ProgramEnd::Code(0))),
            "\u{2713}"
        ); // ✓
        assert_eq!(
            status_glyph(&TaskStatus::Exited(ProgramEnd::Code(1))),
            "\u{2717}"
        ); // ✗
        assert_eq!(
            status_glyph(&TaskStatus::Exited(ProgramEnd::Signal(9))),
            "\u{2717}"
        ); // ✗
        assert_eq!(status_glyph(&TaskStatus::Exited(ProgramEnd::Unknown)), "?");
        assert_eq!(
            status_glyph(&TaskStatus::Crashed("boom".into())),
            "\u{2717}" // ✗
        );
    }

    #[test]
    fn allocate_id_starts_at_one_and_monotonic() {
        let mut bg = BackgroundTasks::new();
        assert_eq!(bg.allocate_id(), 1);
        assert_eq!(bg.allocate_id(), 2);
        assert_eq!(bg.allocate_id(), 3);
    }

    /// `count` `cat` captures, each sent to the background with `^Z`: tasks
    /// #1 to #`count`, oldest first.
    fn with_background_cats(count: usize, test: impl FnOnce(&mut crate::app::App)) {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("w");
            std::fs::create_dir(&dir).unwrap();
            let mut app = crate::app::App::test_app_in_jars(dir, &tmp);
            for _ in 0..count {
                app.start_landed_capture("cat", "cat", "cat");
                app.background_capture();
            }
            test(&mut app);
        });
    }

    fn resumed(app: &crate::app::App) -> Option<u32> {
        app.runtime.pending_capture.as_ref()?.original_id
    }

    /// `:fg` with no number resumes the newest background task, and `:fg N`
    /// task N; a number that names no task says so.
    #[test]
    fn fg_resumes_the_newest_task_unless_told_which() {
        with_background_cats(3, |app| {
            app.foreground_task(None);
            assert_eq!(resumed(app), Some(3), "the newest");
            app.background_capture();
            app.foreground_task(Some(1));
            assert_eq!(resumed(app), Some(1));
            app.background_capture();
            app.foreground_task(Some(9));
            assert_eq!(app.flash_text(), Some("no task #9"));
            assert_eq!(resumed(app), None);
        });
    }

    /// `:task-to-pane` with a tab already open: the task's tab comes to the
    /// front, the keyboard in it.
    #[test]
    fn a_task_moved_to_a_tab_is_the_tab_in_front() {
        with_background_cats(1, |app| {
            assert!(app.open_landed_tab("tail -f /dev/null"));
            app.set_pane_focus(false);
            app.dispatch_command("task-to-pane");
            let tabs = app.runtime.project().pane_tabs.as_ref().expect("the tabs");
            assert_eq!(tabs.len(), 2, "premise: {:?}", app.flash_text());
            assert_eq!(tabs.active_info().command, "cat", "the tab in front");
            assert!(app.state.pane_focused(), "the keyboard is in it");
        });
    }

    /// The status line counts the tasks still running apart from the ones
    /// that have finished, and those by how they finished: a signal or a
    /// wait that failed is a failure, an end with no exit neither a success
    /// nor a failure.
    #[test]
    fn running_and_finished_tasks_are_counted_apart() {
        with_background_cats(6, |app| {
            let tasks = &mut app.runtime.background_tasks;
            tasks.tasks[0].status = TaskStatus::Exited(ProgramEnd::Code(0));
            tasks.tasks[1].status = TaskStatus::Exited(ProgramEnd::Signal(9));
            tasks.tasks[2].status = TaskStatus::Crashed("signal".into());
            tasks.tasks[3].status = TaskStatus::Exited(ProgramEnd::Unknown);
            tasks.tasks[4].status = TaskStatus::Exited(ProgramEnd::Lost(Lost::Gone));
            assert_eq!(
                (tasks.running_count(), tasks.done_counts()),
                (
                    1,
                    DoneCounts {
                        succeeded: 1,
                        failed: 2,
                        unknown: 2
                    }
                )
            );
        });
    }

    /// The finished tasks' tag: each count under its own glyph, `?` apart
    /// from `✓` and `✗`, and a count of 0 left out.
    #[test]
    fn the_done_tag_counts_each_end_under_its_own_glyph() {
        let tag = |succeeded, failed, unknown| {
            DoneCounts {
                succeeded,
                failed,
                unknown,
            }
            .tag()
        };
        assert_eq!(tag(0, 0, 0), "");
        assert_eq!(tag(2, 0, 0), "2\u{2713}");
        assert_eq!(tag(0, 0, 1), "1?");
        assert_eq!(tag(0, 3, 0), "3\u{2717}");
        assert_eq!(tag(1, 3, 2), "1\u{2713}3\u{2717}2?");
    }
}

/// The actions a context menu fires from the task machinery, each through its
/// real entry point: the `:exec` command, and a `.spycrc.toml` binding by
/// action name.
#[cfg(test)]
pub(super) mod menu_action_tests {
    use crate::app::App;
    use crate::pane::jar::test_dir::TestDir;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::os::unix::fs::PermissionsExt;

    /// Bind `line` (a `.spycrc.toml` keymap line) in the active project.
    pub fn bind(app: &mut App, line: &str) {
        let binding = crate::config::dsl::parse(line)
            .unwrap_or_else(|e| panic!("`{line}` should parse: {e}"))
            .expect("a binding");
        app.state.active_project_mut().user_keymap =
            crate::keymap::user::UserKeymap::from_bindings(vec![binding]);
    }

    pub fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// An App over `work/`, holding `name` with `mode`, the cursor on it.
    fn app_on_file(tmp: &std::path::Path, name: &str, mode: u32) -> App {
        let dir = tmp.join("work");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join(name);
        crate::fork_lock::write_file(&file, "#!/bin/sh\necho hello\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        let mut app = App::test_app(dir);
        app.state.refresh_listing();
        let at = app
            .state
            .cur()
            .rows
            .iter()
            .position(|r| r.path == file)
            .expect("the file is listed");
        app.state.cur_mut().cursor.index = at;
        app
    }

    /// `:exec` runs the executable under the cursor as a `!` capture in the
    /// live pager, as `!./name` would.
    #[test]
    fn exec_runs_the_executable_under_the_cursor_as_a_capture() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = app_on_file(tmp.path(), "hello.sh", 0o755);
            app.take_stand_in_jars(&tmp);

            app.dispatch_command("exec");

            let capture = app
                .runtime
                .pending_capture
                .as_ref()
                .expect("`:exec` started a capture");
            assert_eq!(capture.title, "! ./hello.sh");
            app.land_unlanded_capture();
        });
    }

    /// A file without the executable bit is refused by name, and nothing runs.
    #[test]
    fn exec_refuses_a_file_that_is_not_executable() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = app_on_file(tmp.path(), "notes.txt", 0o644);

            app.dispatch_command("exec");

            assert!(app.runtime.pending_capture.is_none(), "nothing ran");
            let flash = app.state.flash.as_ref().map_or_default(|f| f.text.clone());
            assert!(
                flash.contains("notes.txt") && flash.contains("not executable"),
                "the refusal names the file: {flash:?}"
            );
        });
    }

    /// `pane_to_task` binds by name and moves the active pane tab to the
    /// background tasks, as `:pane-to-task` does.
    #[test]
    fn a_key_bound_to_pane_to_task_moves_the_active_tab_to_the_tasks() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("work");
            std::fs::create_dir(&dir).unwrap();
            let mut app = App::test_app_in_jars(dir, &tmp);
            app.open_landed_tab("tail -f /dev/null");
            app.set_pane_focus(false);
            bind(&mut app, "map X pane_to_task");

            app.handle_key(key('X')).unwrap();

            assert_eq!(
                app.runtime.background_tasks.tasks.len(),
                1,
                "the tab became a background task"
            );
            assert!(
                app.runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .is_none_or(|t| t.tabs().is_empty()),
                "and left the tab bar"
            );
        });
    }
}
