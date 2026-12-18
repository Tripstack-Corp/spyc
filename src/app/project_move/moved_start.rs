//! A detached project's or tab's session jar, started on a worker, and the
//! wait for it (#1742, the owner's ruling): a jar that hasn't answered after
//! a few seconds is said so, with how to stop; `:detach` again stops each
//! such wait, and its worker ends its own jar by that jar's pid and says so.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::App;
use super::super::landing::{Progress, spawn_worker};
use super::super::message::Wake;
use crate::handover_fault::{self, Point};

/// A detached project's session jar, started or not.
pub(in crate::app) struct MovedStart {
    /// What moved, as its flashes name it.
    shown: String,
    name: String,
    started: Result<(), String>,
}

/// A detached session's jar start still waited for: its name, the stop its
/// worker reads, and whether its worker said the jar hasn't answered.
pub(in crate::app) struct MovedWait {
    name: String,
    stop: Arc<AtomicBool>,
    slow: Arc<AtomicBool>,
}

/// What a detached session's jar start tells the loop while it waits, and
/// the stop the loop sets.
struct MoveNotes {
    waits: crate::fs::WakingSender<Progress<MovedStart>>,
    stop: Arc<AtomicBool>,
    slow: Arc<AtomicBool>,
}

impl crate::pane::jar::session::StartNotes for MoveNotes {
    fn waiting(&mut self) {
        let _ = self.waits.send(Progress::Waiting);
    }
    fn slow(&mut self, secs: u64) {
        self.slow.store(true, Ordering::SeqCst);
        let _ = self.waits.send(Progress::Slow(secs));
    }
    fn stopped(&mut self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

impl App {
    /// Start session `name`'s own jar, its spyc running at once in `cwd`, on a
    /// worker: it waits for the jar's socket. `shown` is what moved, as its
    /// flashes name it.
    pub(super) fn start_moved_session(&mut self, shown: String, name: String, cwd: PathBuf) {
        let _step = crate::handover_fault::step();
        let exe = match crate::paths::installed_spyc() {
            Ok(exe) => exe,
            Err(e) => {
                self.state.flash_error(format!(
                    "{shown}'s session {name} didn't start ({e:#}); \
                     its tabs run on in their jars, and `spyc -r` takes them back"
                ));
                return;
            }
        };
        let size = crossterm::terminal::size().map_or((24, 80), |(cols, rows)| (rows, cols));
        let results = self
            .runtime
            .moved_starts
            .sender_waking(self.loop_waker(Wake::PaneStart));
        let waits = self
            .runtime
            .moved_starts
            .sender_waking(self.loop_waker(Wake::PaneStart));
        let (for_work, named) = (shown.clone(), name.clone());
        let place = self.runtime.jar_place.clone();
        let (stop, slow) = (Arc::default(), Arc::default());
        self.runtime.moved_waits.push(MovedWait {
            name: name.clone(),
            stop: Arc::clone(&stop),
            slow: Arc::clone(&slow),
        });
        let notes = MoveNotes { waits, stop, slow };
        spawn_worker(
            results,
            move || {
                let _step = crate::handover_fault::step();
                let argv = super::super::detach::handover_argv(&exe, None);
                let started =
                    crate::pane::jar::session::start_noting(place, &named, argv, &cwd, size, notes)
                        .map(drop)
                        .map_err(|e| format!("{e:#}"));
                if started.is_ok() {
                    handover_fault::reached(Point::MoveJarStarted);
                }
                if handover_fault::probe("worker-write") {
                    // The run-time check's probe on a worker (#1423): a write
                    // with no point after it, which must end this step.
                    if let Some(saved) = crate::state::sessions::load_manifests().first() {
                        let _ = crate::state::sessions::save_session_durably(saved);
                    }
                }
                Progress::Done(MovedStart {
                    shown: for_work,
                    name: named,
                    started,
                })
            },
            move |why| {
                Progress::Done(MovedStart {
                    shown,
                    name,
                    started: Err(why),
                })
            },
        );
    }

    /// What the detached projects' session jars did. Whether there is
    /// anything to draw.
    pub(crate) fn apply_moved_starts(&mut self) -> bool {
        let landed = self.runtime.moved_starts.drain();
        let drawn = !landed.is_empty();
        for landed in landed {
            let MovedStart {
                shown,
                name,
                started,
            } = match landed {
                Progress::Done(start) => start,
                Progress::Waiting => {
                    self.state
                        .flash_progress("detach: waiting for another session's jar to start");
                    continue;
                }
                Progress::Slow(secs) => {
                    self.note_moves_slow(secs);
                    continue;
                }
            };
            self.runtime.moved_waits.retain(|wait| wait.name != name);
            match started {
                Ok(()) => self.state.flash_info(format!(
                    "{shown} runs on as session {name}: `spyc attach {name}` reaches it"
                )),
                Err(why) => self.state.flash_error(format!(
                    "{shown}'s session {name} didn't start ({why}); \
                     its tabs run on in their jars, and `spyc -r` takes them back"
                )),
            }
        }
        drawn
    }

    /// Say which detached sessions' jars haven't answered after `secs` s, and
    /// that `:detach` again stops waiting.
    fn note_moves_slow(&mut self, secs: u64) {
        let names: Vec<&str> = self
            .runtime
            .moved_waits
            .iter()
            .filter(|wait| wait.slow.load(Ordering::SeqCst))
            .map(|wait| wait.name.as_str())
            .collect();
        if !names.is_empty() {
            self.state.flash_progress(format!(
                "detach: session {}'s jar hasn't answered after {secs} s; :detach again stops waiting",
                names.join(", ")
            ));
        }
    }

    /// `:detach` while a detached session's jar hasn't answered: stop each
    /// such wait, whose worker ends its own jar. Whether there was one.
    pub(super) fn stop_slow_moves(&mut self) -> bool {
        let stopped: Vec<String> = self
            .runtime
            .moved_waits
            .iter()
            .filter(|wait| wait.slow.load(Ordering::SeqCst))
            .map(|wait| {
                wait.stop.store(true, Ordering::SeqCst);
                wait.name.clone()
            })
            .collect();
        if stopped.is_empty() {
            return false;
        }
        self.state.flash_progress(format!(
            "detach: stopping; session {}'s jar is ended",
            stopped.join(", ")
        ));
        true
    }
}
