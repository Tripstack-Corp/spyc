//! A `!` capture's program in a jar, started off the loop as a tab's is
//! (`app::pane_starts`): the capture opens at once on a stand-in host that
//! prints nothing, a worker starts its jar, and the jar's host takes the
//! stand-in's place when it lands ([`App::apply_capture_starts`]), in the
//! capture or in the task it was sent to meanwhile. A capture closed meanwhile
//! takes nothing: the host that lands for it is ended at once, and a program it
//! was to take back is ended in its own jar (`jar::LeftJar`). A quit ends every
//! capture's and task's program, one still starting once it lands (`at_quit`).
//!
//! A capture's jar keeps its output and exit until spyc collects them
//! (`spyc_jar::cli::UNTIL_READ`): with spyc there, the jar ends as its
//! program's exit is read; after a crash, it waits for a spyc to read it.
//! One that can't start says why as the capture's output, and what to do for
//! want of a usable jar.

use std::path::Path;

use crate::pane::jar;
use crate::pane::pty_host::PtyHost;

use super::landing::spawn_worker;
use super::pane_starts::place_while;
use super::{App, Wake};

pub(super) mod at_quit;
mod cancel;
mod left;

/// A capture's host, started in a jar on a worker, or why it wasn't.
pub(super) struct CaptureStart {
    /// The start's id, which its capture or task keeps until it lands.
    id: u64,
    host: anyhow::Result<PtyHost>,
    /// Whether the program had asked for pastes to be marked by its jar's
    /// snapshot, where the replay starts ([`PtyHost::snapshot_marks_pastes`]).
    marked: bool,
    /// The jar a restored task takes back.
    socket: Option<std::path::PathBuf>,
    /// The same, whose program ends with a task or capture that wants the
    /// start no more.
    left: Option<jar::LeftJar>,
}

/// The starts' ids.
#[derive(Default)]
pub(super) struct StartIds {
    /// The last one given.
    last: u64,
    /// The starts that take back a program a `^C` is kept for ([`cancel`]).
    interrupts: std::collections::HashSet<u64>,
}

/// How long a stand-in, or a host nothing will read, has to end.
const END_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// A capture closed while it started, as a wait for its end names it.
const A_CLOSED_CAPTURE: &str = "a closed capture";

impl App {
    /// The host a capture of `cmd` in `dir` starts on, its jar `told` what it
    /// holds ([`super::jar_info::capture_info`]), and the id of its
    /// jar's start when one is under way: with jars on, a stand-in while a
    /// worker starts its jar; otherwise its program on a PTY of spyc's.
    pub(super) fn capture_host(
        &mut self,
        cmd: &str,
        dir: &Path,
        told: [(&str, &str); 3],
    ) -> anyhow::Result<(PtyHost, Option<u64>)> {
        let jars = self.state.active_project().config.pane.jars;
        let env = self.state.active_project().env.pairs();
        if !jars {
            #[cfg(test)]
            super::harness_tests::jarless_guard::check();
            return Ok((spawn_capture(cmd, dir, None, &env, false)?, None));
        }
        let (cmd, dir) = (cmd.to_string(), dir.to_path_buf());
        let told = told.map(|(k, v)| (k.to_string(), v.to_string())).to_vec();
        let place = self.runtime.jar_place.clone();
        let (host, id) = self.start_on_worker(None, move |watch| {
            start_in_jar(&cmd, &dir, place, (&env, told), watch)
        })?;
        Ok((host, Some(id)))
    }

    /// A restored task's host, and the id of its jar's start: a stand-in
    /// while a worker takes back the jar at `socket`, which starts nothing
    /// afresh.
    pub(super) fn retake_task_host(&mut self, socket: &Path) -> anyhow::Result<(PtyHost, u64)> {
        self.retake_host_from(socket, None)
    }

    /// [`Self::retake_task_host`], the replay starting at `from` when given.
    fn retake_host_from(
        &mut self,
        socket: &Path,
        from: Option<u64>,
    ) -> anyhow::Result<(PtyHost, u64)> {
        let socket = socket.to_path_buf();
        let place = self.runtime.jar_place.clone();
        let record = Some(socket.clone());
        self.start_on_worker(record, move |watch| retake_jar(socket, place, from, watch))
    }

    /// Take back the jar `host` drove, which ended this spyc's lease with its
    /// program running, or let it go: `host`'s connection is closed first, a
    /// stand-in takes its place while a worker takes the jar back from `from`,
    /// the offset `host` had read it to, or from the oldest byte it holds, and
    /// the start's id is returned for the capture or task to wait on. `None`
    /// when no worker could start, and `host` is left as it was.
    pub(super) fn retake_lapsed_host(
        &mut self,
        host: &mut PtyHost,
        socket: &Path,
        from: Option<u64>,
    ) -> Option<u64> {
        host.sever_jar();
        match self.retake_host_from(socket, from) {
            Ok((stand_in, id)) => {
                self.end_capture(std::mem::replace(host, stand_in));
                Some(id)
            }
            Err(e) => {
                self.state
                    .flash_error(format!("take back {}: {e:#}", socket.display()));
                None
            }
        }
    }

    /// A stand-in host, and the id of the start `start` makes on a worker,
    /// which gives up once the stand-in has gone.
    fn start_on_worker(
        &mut self,
        socket: Option<std::path::PathBuf>,
        start: impl FnOnce(jar::Watch) -> anyhow::Result<PtyHost> + Send + 'static,
    ) -> anyhow::Result<(PtyHost, u64)> {
        let size = capture_size();
        let (stand_in, watch) = jar::starting_watched("", socket.as_deref(), size);
        let stand_in = PtyHost::around_jar(stand_in, size)?;
        self.runtime.capture_start_ids.last += 1;
        let id = self.runtime.capture_start_ids.last;
        let results = self
            .runtime
            .capture_starts
            .sender_awaited(self.loop_waker(Wake::PaneStart));
        let again = socket.clone();
        let left = (socket.clone()).and_then(|socket| self.left_jar(socket, None, None));
        let left_again = left.clone();
        spawn_worker(
            results,
            move || {
                // What the start waits for is no part of the output.
                let host = start(watch.unsaid());
                CaptureStart {
                    id,
                    marked: host.as_ref().is_ok_and(PtyHost::snapshot_marks_pastes),
                    host,
                    socket,
                    left,
                }
            },
            move |panic| CaptureStart {
                id,
                marked: false,
                host: Err(anyhow::anyhow!("the start stopped: {panic}")),
                socket: again,
                left: left_again,
            },
        );
        Ok((stand_in, id))
    }

    /// Put each landed host in its capture's or task's place. Whether any
    /// landed.
    pub(crate) fn apply_capture_starts(&mut self) -> bool {
        let landed = self.runtime.capture_starts.drain();
        let any = !landed.is_empty();
        for start in landed {
            self.land_capture_start(start);
        }
        for note in jar::take_token_notes() {
            self.state.flash_info(note);
        }
        self.runtime.autosave.start_landed |= any;
        any
    }

    fn land_capture_start(&mut self, start: CaptureStart) {
        if !self.starts_waited_on().contains(&start.id) {
            (self.runtime.capture_start_ids.interrupts).remove(&start.id);
            self.end_unwanted_capture(start);
            return;
        }
        let CaptureStart {
            id,
            host,
            marked,
            socket,
            ..
        } = start;
        let size = capture_size();
        let host = match host {
            Ok(host) => {
                if host.adopted() {
                    self.runtime.autosave.jar_takes += 1;
                }
                host
            }
            Err(e) => {
                let whose = self.whose_jar(id);
                let why = e.downcast_ref::<jar::NoJarToTake>().map_or_else(
                    || format!("{e:#}").replace("this tab's", whose),
                    |none| none.said_of(whose),
                );
                let why = format!("spyc: {why}\n");
                // A jar that may still hold the program keeps its record. A
                // task's record names no jar process: it is only ever taken
                // back, never started again (`retake_jar`).
                let held = jar::held(socket.as_deref(), None);
                let lost = if held.is_some() {
                    jar::Lost::Held
                } else if let Some(socket) = socket.as_deref() {
                    // A start with a socket took back a jar whose program ran
                    // before (a restored task, or a host whose lease lapsed).
                    // Its jar is lost only where a fact shows the jar ended;
                    // otherwise it can't be found or reached, and its program
                    // may run on.
                    if jar::take_back_found_ended(&e, socket) {
                        jar::Lost::Gone
                    } else {
                        jar::Lost::Unreached
                    }
                } else if e.downcast_ref::<jar::Unwelcomed>().is_some() {
                    // Ended unwelcomed, perhaps with its program.
                    jar::Lost::Gone
                } else {
                    jar::Lost::Unstarted
                };
                // One that can't be reached keeps its record too: its program
                // may run there, and a later restore looks again (#2045).
                let record =
                    held.or_else(|| (socket.as_deref()).filter(|_| lost == jar::Lost::Unreached));
                match PtyHost::around_jar(jar::ended_at(&why, lost, record, size), size) {
                    Ok(host) => host,
                    Err(e) => {
                        self.state.flash_error(format!("capture: {e:#}"));
                        return;
                    }
                }
            }
        };
        let wake = self.make_sink_wake();
        let runtime = &mut self.runtime;
        let slot = match runtime.pending_capture.as_mut() {
            Some(c) if c.jar_start == Some(id) => {
                c.jar_start = None;
                Some((&mut c.host, &mut c.buffer))
            }
            _ => runtime
                .background_tasks
                .tasks
                .iter_mut()
                .find(|t| t.jar_start == Some(id))
                .map(|t| {
                    t.jar_start = None;
                    (&mut t.host, &mut t.buffer)
                }),
        };
        let Some((slot, buffer)) = slot else {
            self.end_capture(host);
            return;
        };
        // A program asks once, and a tab made of the task starts from its
        // buffer, which the replay fills from the snapshot on.
        if marked {
            buffer.extend_from_slice(crate::pane::paste::mode(true));
        }
        if runtime.capture_start_ids.interrupts.remove(&id) {
            let _ = host.signal_foreground(spyc_jar::proto::JarSignal::Interrupt);
        }
        host.wake_on_its_jars_word(std::sync::Arc::clone(&wake.fire));
        host.set_wake(wake);
        host.fire_wake_now();
        let stand_in = std::mem::replace(slot, host);
        self.end_capture(stand_in);
    }
}

impl App {
    /// The starts a capture or task waits on.
    fn starts_waited_on(&self) -> Vec<u64> {
        let runtime = &self.runtime;
        (runtime.background_tasks.tasks.iter())
            .filter_map(|t| t.jar_start)
            .chain((runtime.pending_capture.as_ref()).and_then(|c| c.jar_start))
            .collect()
    }

    /// End what `start`, which nothing waits on, has: the host it launched,
    /// or the program in the jar it was to take back.
    fn end_unwanted_capture(&self, start: CaptureStart) {
        if let Some(left) = start.left.filter(|_| not_taken(&start.host)) {
            self.end_left_jar(A_CLOSED_CAPTURE.to_string(), left);
        }
        if let Ok(host) = start.host {
            self.end_capture(host);
        }
    }

    /// End `host`, which no capture or task keeps, off the loop.
    pub(super) fn end_capture(&self, host: PtyHost) {
        self.closes()
            .end_off_loop(END_WAIT, A_CLOSED_CAPTURE.into(), host.into());
    }

    /// Whose jar the start `id` took back, as its output names it: the
    /// capture's or a task's.
    fn whose_jar(&self, id: u64) -> &'static str {
        let capture = self
            .runtime
            .pending_capture
            .as_ref()
            .is_some_and(|c| c.jar_start == Some(id));
        if capture {
            "this capture's"
        } else {
            "this task's"
        }
    }
}

/// Whether a start that was to take a jar back hasn't got it.
fn not_taken(host: &anyhow::Result<PtyHost>) -> bool {
    host.as_ref().map_or(true, PtyHost::detached)
}

/// A capture's PTY size: the terminal's.
fn capture_size() -> (u16, u16) {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    (rows, cols)
}

/// Start `cmd`'s jar in `place` (this user's when `None`), keeping its
/// output until spyc reads it.
fn start_in_jar(
    cmd: &str,
    dir: &Path,
    place: Option<jar::Place>,
    (env, told): (&[(String, String)], spyc_jar::cli::Info),
    watch: jar::Watch,
) -> anyhow::Result<PtyHost> {
    // SPYC-TRAP(jar-off-the-loop): a capture's jar is asked for only on this
    // worker.
    let name = uuid::Uuid::now_v7().to_string();
    let place = place_while(place.as_ref(), &watch)?;
    let mut spec = jar::spec_for(Some(place), &name, None)?.watched(Some(watch));
    spec.exit_linger = Some(spyc_jar::cli::UNTIL_READ);
    spec.info = told;
    // #2137: as a tab's (`Pane::launch`), a start that fails or panics before
    // it returns drops this guard, which ends and forgets the jar it started.
    let mut host = spawn_capture(cmd, dir, Some(spec), env, true)?;
    let unfinished = host.take_unfinished();
    spyc_jar::panic_at::reached(spyc_jar::panic_at::Point::TuiCaptureStart);
    // A test holds the start here, its jar owned and its program running,
    // the host not yet landed on the loop.
    crate::pause::at("capture.jar-started");
    host.finish_start(unfinished);
    Ok(host)
}

/// Take back the jar at `socket` in `place` (this user's when `None`):
/// never a program started afresh.
fn retake_jar(
    socket: std::path::PathBuf,
    place: Option<jar::Place>,
    from: Option<u64>,
    watch: jar::Watch,
) -> anyhow::Result<PtyHost> {
    // SPYC-TRAP(jar-off-the-loop): only on this worker.
    let name = uuid::Uuid::now_v7().to_string();
    // Taken back whatever `[pane] jars` says of new ones.
    let place = place_while(place.as_ref(), &watch)?;
    let spec = jar::spec_for(Some(place), &name, None)?
        .watched(Some(watch))
        .retaking(socket, None)
        .replaying_from(from);
    spawn_capture("", Path::new("/"), Some(spec), &[], false)
}

/// Spawn a capture's PTY, in `jar` when one is given. TERM=dumb and
/// cat-pagers so sub-tools don't launch a nested TUI or pager against it.
/// `keep_unfinished` as [`PtySpec`](crate::pane::pty_host::PtySpec)'s.
fn spawn_capture(
    cmd: &str,
    cwd: &Path,
    jar: Option<jar::Spec>,
    project_env: &[(String, String)],
    keep_unfinished: bool,
) -> anyhow::Result<PtyHost> {
    let (rows, cols) = capture_size();
    // TERM=dumb so TUI programs refuse to run as a TUI inside our
    // capture (the pager only renders SGR colours and CRLF, not
    // cursor positioning / alt-screen). FORCE_COLOR / CLICOLOR_FORCE
    // / COLORTERM ride alongside so tools that respect those (cargo,
    // eza, bat, ripgrep) keep their colour output anyway. PAGER=cat /
    // GIT_PAGER=cat / MANPAGER=cat stops tools that auto-invoke a
    // sub-pager (git log, man) from launching `less` against our
    // pty and freezing the capture.
    let env: &[(&str, &str)] = &[
        ("CLICOLOR_FORCE", "1"),
        ("FORCE_COLOR", "1"),
        ("COLORTERM", "truecolor"),
        ("PAGER", "cat"),
        ("GIT_PAGER", "cat"),
        ("MANPAGER", "cat"),
    ];
    PtyHost::spawn(crate::pane::pty_host::PtySpec {
        command: cmd,
        rows,
        cols,
        cwd,
        env,
        project_env,
        shell: None,
        term: "dumb",
        // No SIGWINCH nudge for captures — they aren't interactive
        // shells with rc-file prompts to redraw.
        nudge_winch: false,
        // Captures don't enable the per-byte debug dump (Pane does).
        debug_dump: false,
        // No `exec`: a capture may be a compound command (`a && b`); exec would
        // drop the tail. Captures are one-shot, not suspendable panes anyway.
        exec_replace: false,
        capture_launch_env: false,
        // A capture started afresh has no record; a restored task's jar is
        // taken back, never started.
        record: None,
        record_process: None,
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        jar,
        keep_unfinished,
    })
}

/// `cmd`'s host on a PTY of this process's own, as a spyc before 3.1 ran a
/// capture with `[pane] jars = false`.
#[cfg(test)]
pub(super) fn outside_a_jar(cmd: &str) -> PtyHost {
    let (rows, cols) = capture_size();
    PtyHost::spawn(crate::pane::pty_host::PtySpec {
        command: cmd,
        rows,
        cols,
        cwd: Path::new("/"),
        env: &[],
        project_env: &[],
        shell: None,
        term: "dumb",
        nudge_winch: false,
        debug_dump: false,
        exec_replace: false,
        capture_launch_env: false,
        record: None,
        record_process: None,
        jar: None,
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        keep_unfinished: false,
    })
    .expect("start the program")
}
