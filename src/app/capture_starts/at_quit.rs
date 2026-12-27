//! A quit's end of the background tasks and the `!` capture: `:q`, and
//! `spyc shutdown`, end each one's program as they end a tab's
//! (`run::end_at_quit`), but wait only so long for one the kill doesn't end
//! (`PtyHost::shutdown_or_leave`). One whose jar is still starting, or being
//! taken back, is on a stand-in, whose end tells the start it isn't wanted
//! (`jar::Watch::wanted`): a start not yet past its jar's welcome gives up and
//! ends that jar itself. The teardown waits for each start to land, with no
//! clock of its own, as it does for a tab's (`pane_starts::in_flight`), and
//! ends what it started; what one was to take back, and didn't, it ends in its
//! own jar (`jar::LeftJar`), whatever the start waited for.
//!
//! What a quit ended then leaves the saved session, which was written before
//! the teardown and lists it as running: a crash part-way through the
//! teardown still finds it there, and so does a restore of one whose
//! program may run on. A session of this spyc's own that never had more to
//! restore than what the quit ended is removed.

use std::path::{Path, PathBuf};

use crate::pane::pty_host::{ProgramEnd, PtyHost};

use super::{App, END_WAIT, not_taken};

impl App {
    /// End every background task's program and the capture's, one still
    /// starting once its start lands, and take what ended out of the saved
    /// session.
    pub(in crate::app) fn end_tasks_at_quit(&mut self) {
        let mut ends = Vec::new();
        let runtime = &mut self.runtime;
        let tasks = (runtime.background_tasks.tasks.iter_mut()).map(|t| {
            (
                task_name(t.id, &shown(&t.cmd_display)),
                t.jar_start,
                &mut t.host,
            )
        });
        let capture = (runtime.pending_capture.iter_mut()).map(|c| {
            (
                capture_name(&shown(&c.cmd_display)),
                c.jar_start,
                &mut c.host,
            )
        });
        for (what, start, host) in tasks.chain(capture) {
            if start.is_some() {
                host.shutdown(END_WAIT);
            } else {
                ends.push(EndedAtQuit::by(what, host));
            }
        }
        ends.extend(self.end_task_starts_in_flight());
        for e in ends.iter().filter(|e| e.ran) {
            self.state
                .note_event(&format!("quit: {} ended — {}", e.what, e.how));
        }
        let gone: Vec<PathBuf> = ends.into_iter().filter_map(|e| e.gone).collect();
        self.forget_ended_tasks(&gone);
    }

    /// End the program of every capture and task whose start was in flight at
    /// the quit, once it lands, and send its jar what spyc queued for it.
    fn end_task_starts_in_flight(&mut self) -> Vec<EndedAtQuit> {
        let mut ends = Vec::new();
        let mut landed = Vec::new();
        let mut in_their_jars = Vec::new();
        let mut said = false;
        loop {
            for start in self.runtime.capture_starts.drain() {
                let what = self.starting_name(start.id);
                if let Some(left) = start.left.filter(|_| not_taken(&start.host)) {
                    let socket = left.socket.clone();
                    let ended = self.closes().end_in_its_jar(what.clone(), left);
                    in_their_jars.push((what.clone(), socket, ended));
                }
                // One that failed started nothing.
                if let Ok(mut host) = start.host {
                    ends.push(EndedAtQuit::by(what.clone(), &mut host));
                    landed.push((what, host));
                }
            }
            let left = self.runtime.capture_starts.awaited();
            if left == 0 {
                break;
            }
            if !said {
                said = true;
                crate::stderr_capture::say(format_args!(
                    "spyc: waiting for {left} task(s) still starting, to end them…"
                ));
                self.state.note_event(&format!(
                    "quit: waiting for {left} task(s) still starting, to end them"
                ));
                self.flush_events();
            }
            self.runtime.capture_starts.wait_for_one();
        }
        let until = std::time::Instant::now() + crate::pane::jar::WRITE_STALL;
        for (what, host) in &landed {
            super::super::run::send_its_queue(what, host, until, &mut std::io::stderr());
        }
        if !in_their_jars.is_empty() {
            let names: Vec<&str> = in_their_jars.iter().map(|(w, ..)| w.as_str()).collect();
            self.say_it_waits("quit", &format!("{} to end in its jar", names.join(", ")));
        }
        for (what, socket, ended) in in_their_jars {
            // One not seen to end stays saved: `see_closes_out` names it.
            if ended.recv().is_ok() {
                ends.push(EndedAtQuit {
                    what,
                    how: "in its jar, not yet taken back".to_string(),
                    ran: true,
                    gone: Some(socket),
                });
            }
        }
        ends
    }

    /// [`Self::a_closed_tab_starts`], for a capture or task.
    pub(in crate::app) fn a_closed_capture_starts(&self) -> bool {
        self.runtime.capture_starts.awaited() > self.starts_waited_on().len()
    }

    /// [`Self::end_closed_tabs_starts`], for the captures closed while their
    /// jars started.
    pub(in crate::app) fn end_closed_captures_starts(&mut self, leaving: &str) {
        let mut open = Vec::new();
        let mut said = false;
        loop {
            let waited_on = self.starts_waited_on();
            for start in self.runtime.capture_starts.drain() {
                if waited_on.contains(&start.id) {
                    open.push(start);
                } else {
                    self.end_unwanted_capture(start);
                }
            }
            if self.runtime.capture_starts.awaited() <= waited_on.len().saturating_sub(open.len()) {
                break;
            }
            if !std::mem::replace(&mut said, true) {
                self.say_it_waits(leaving, "a closed capture still starting, to end it");
            }
            self.runtime.capture_starts.wait_for_one();
        }
        self.runtime.capture_starts.put_back(open);
    }

    /// The capture or task that waits on the start `id`, as a line names it.
    fn starting_name(&self, id: u64) -> String {
        let runtime = &self.runtime;
        let capture = (runtime.pending_capture.iter())
            .find(|c| c.jar_start == Some(id))
            .map(|c| capture_name(&shown(&c.cmd_display)));
        let task = || {
            (runtime.background_tasks.tasks.iter())
                .find(|t| t.jar_start == Some(id))
                .map(|t| task_name(t.id, &shown(&t.cmd_display)))
        };
        capture
            .or_else(task)
            .unwrap_or_else(|| super::A_CLOSED_CAPTURE.to_string())
    }

    /// Take the tasks whose jars are `gone` out of this session's file, or
    /// the file away where they are all it ever had to restore
    /// (`AppState::keeps_session`): the quit's last line then offers no
    /// `spyc -r` (#2501).
    fn forget_ended_tasks(&mut self, gone: &[PathBuf]) {
        let Some(id) = self.state.session_id else {
            return;
        };
        if gone.is_empty() || self.session_out_of_hand() {
            return;
        }
        match crate::state::sessions::forget_tasks(id, gone, self.state.keeps_session) {
            Ok(false) => {}
            Ok(true) => {
                const NONE: &str = crate::app::session::NOTHING_LEFT;
                let said = self.exit_summary.take().unwrap_or_default();
                let cwd = said.find(super::super::cwd_file::NOT_WRITTEN);
                let cwd = cwd.map(|at| format!(" · {}", &said[at..]));
                self.exit_summary = Some(format!("{NONE}{}", cwd.unwrap_or_default()));
            }
            Err(e) => {
                crate::stderr_capture::say(format_args!(
                    "spyc: the saved session still lists the tasks this quit ended: {e:#}"
                ));
            }
        }
    }
}

/// A program a quit ended.
struct EndedAtQuit {
    what: String,
    how: String,
    /// Whether it ran until the quit.
    ran: bool,
    /// Its jar, unless its program may run on there: the jar let spyc go,
    /// or can't be reached, or no exit came.
    gone: Option<PathBuf>,
}

impl EndedAtQuit {
    /// End `host`'s program, `what` on the terminal, as a quit ends a tab's,
    /// but one the kill doesn't end is left rather than waited for: before a
    /// quit ended tasks, none could hold it.
    fn by(what: String, host: &mut PtyHost) -> Self {
        let ran = !host.closed;
        let waits = super::super::closes::says_it_waits(&what, host);
        host.shutdown_or_leave(END_WAIT, waits);
        let may_run = host.may_run_on();
        let end = host.exit_status.as_ref().map(ProgramEnd::of);
        Self {
            what,
            how: end.map_or_else(|| "no exit came".to_string(), |e| e.to_string()),
            ran,
            gone: host
                .jar_socket()
                .filter(|_| !may_run)
                .map(Path::to_path_buf),
        }
    }
}

/// A command as the event log and the terminal name it, no assignment's
/// value shown.
pub(in crate::app) fn shown(cmd: &str) -> String {
    spyc_jar::clean::shown_name(&crate::shell::assignments::without_values(cmd))
}

fn task_name(id: u32, shown: &str) -> String {
    format!("task #{id} ({shown})")
}

pub(in crate::app) fn capture_name(shown: &str) -> String {
    format!("the capture ({shown})")
}
