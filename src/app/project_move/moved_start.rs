//! A detached project's or tab's session jar, started on a worker, and the wait
//! for it (#1742): a jar that hasn't answered after a few seconds is said so,
//! with how to stop; `^d` then stops each such wait, and its worker ends its
//! own jar by that jar's pid and says so. What moves stays this spyc's until
//! that jar runs, and stays here when it doesn't start; keys are held
//! meanwhile, `^d` among them until the wait is said to be slow (#2037).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::App;
use super::super::landing::{Progress, spawn_worker};
use super::super::message::Wake;
use crate::handover_fault::{self, Point};

/// What a detach moves, this spyc's until the moved session's jar runs.
#[derive(Clone)]
pub(in crate::app) enum Moving {
    /// A project.
    Project(crate::app::state::ProjectId),
    /// Tab `pane_id` of project `project`, its claims `owner`'s.
    Tab {
        project: crate::app::state::ProjectId,
        pane_id: String,
        owner: String,
    },
}

/// A detached project's or tab's session jar, started or not.
pub(in crate::app) struct MovedStart {
    /// What moved, as its flashes name it.
    shown: String,
    name: String,
    moving: Moving,
    /// The panes marked moved as the move started (`mcp::panes_moved`).
    panes: Vec<String>,
    /// The moved session's saved id: its file goes when the jar didn't start.
    id: u64,
    started: Result<(), String>,
}

/// A detached session's jar start still waited for: its name, the stop its
/// worker reads, whether its worker said the jar hasn't answered, and
/// whether the status line has said so, from when `^d` stops it.
pub(in crate::app) struct MovedWait {
    name: String,
    stop: Arc<AtomicBool>,
    slow: Arc<AtomicBool>,
    said: bool,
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
    /// Start session `name`'s own jar, its spyc running at once in `cwd` and
    /// told this spyc's pid, on a worker: it waits for the jar's socket.
    /// `moving` stays this spyc's until the jar runs
    /// ([`Self::apply_moved_starts`] lets it go), and meanwhile keys are
    /// dropped and nothing saves this session, as while `^d`'s jar starts,
    /// and its panes' MCP calls are answered "not run", for their proxies to
    /// follow the jars to the spyc that takes them.
    /// `shown` is what moved, as its flashes name it; `id`, the moved
    /// session's saved id, which its spyc is told to restore: another save may
    /// go by the same name (#2159).
    pub(super) fn start_moved_session(
        &mut self,
        moving: Moving,
        shown: String,
        name: String,
        id: u64,
        cwd: PathBuf,
    ) {
        let _step = crate::handover_fault::step();
        let exe = match crate::paths::installed_spyc() {
            Ok(exe) => exe,
            Err(e) => return self.keep_moved(&shown, &name, id, &format!("{e:#}")),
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
        let panes = self.panes_of(&moving);
        crate::mcp::panes_moved(panes.iter().cloned());
        let (marked, unmarked) = (panes.clone(), panes);
        let (moved, kept) = (moving.clone(), moving);
        let (place, depth) = (self.runtime.jar_place.clone(), self.view.color_depth);
        let (stop, slow) = (Arc::default(), Arc::default());
        self.runtime.moved_waits.push(MovedWait {
            name: name.clone(),
            stop: Arc::clone(&stop),
            slow: Arc::clone(&slow),
            said: false,
        });
        let notes = MoveNotes { waits, stop, slow };
        self.runtime.handover_state.moving = true;
        spawn_worker(
            results,
            move || {
                let _step = crate::handover_fault::step();
                let argv = super::super::detach::handover_argv(&exe, id);
                let env = crate::ui::color_depth::handed_on_env(depth);
                let program = crate::pane::jar::session::Program(argv, env);
                crate::pause::at("move.jar-starting");
                let started = crate::pane::jar::session::start_noting(
                    place, &named, program, &cwd, size, notes,
                )
                .map(drop)
                .map_err(|e| format!("{e:#}"));
                if started.is_ok() {
                    handover_fault::reached(Point::MoveJarStarted);
                    crate::pause::at("move.jar-started");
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
                    moving: moved,
                    panes: marked,
                    id,
                    started,
                })
            },
            move |why| {
                Progress::Done(MovedStart {
                    shown,
                    name,
                    moving: kept,
                    panes: unmarked,
                    id,
                    started: Err(why),
                })
            },
        );
    }

    /// The panes `moving` takes: each tab's of a project, or the one tab's.
    fn panes_of(&mut self, moving: &Moving) -> Vec<String> {
        match moving {
            Moving::Project(id) => self.in_project(*id, |app| {
                let tabs = app.runtime.project().pane_tabs.as_ref();
                tabs.map_or(&[][..], |t| t.tabs())
                    .iter()
                    .map(|e| e.info.id.clone())
                    .collect()
            }),
            Moving::Tab { pane_id, .. } => vec![pane_id.clone()],
        }
    }

    /// Hold the handover lock of the moved session saved under `id` until
    /// its jars are let go: this spyc's own file names them meanwhile, so
    /// the lock is what tells `spyc -r` the session is on its way (#2037).
    /// One that can't be taken leaves the jars this spyc owns to say so.
    pub(super) fn hold_handover(&mut self, id: u64) {
        match crate::state::handover_lock::hold(id) {
            Ok(lock) => self.runtime.handover_lock = Some((id, lock)),
            Err(e) => crate::spyc_debug!("detach: no handover lock for {id}: {e:#}"),
        }
    }

    /// Let go of the moved session's handover lock, if held.
    pub(super) fn let_go_handover(&mut self) {
        if let Some((id, lock)) = self.runtime.handover_lock.take() {
            crate::state::handover_lock::let_go(id, lock);
        }
    }

    /// What the detached projects' and tabs' session jars did: once one runs,
    /// let what moves go to its spyc; when it didn't start, keep it. Whether
    /// there is anything to draw.
    pub(crate) fn apply_moved_starts(&mut self) -> bool {
        let landed = self.runtime.moved_starts.drain();
        let drawn = !landed.is_empty();
        for landed in landed {
            let MovedStart {
                shown,
                name,
                moving,
                panes,
                id,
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
            let said = |wait: &MovedWait| wait.name == name && wait.said;
            self.runtime.handover_state.spent_ctrl_d |= self.runtime.moved_waits.iter().any(said);
            self.runtime.moved_waits.retain(|wait| wait.name != name);
            // Before the let-go, whose save of this session it would hold.
            self.runtime.handover_state.moving = false;
            self.state.clear_progress_flash();
            if let Err(why) = started {
                // Every jar still this spyc's: it answers their agents again.
                crate::mcp::panes_returned(&panes);
                self.keep_moved(&shown, &name, id, &why);
                continue;
            }
            match moving {
                Moving::Project(project) if self.state.has_project(project) => {
                    self.let_project_go(project, &name);
                }
                Moving::Tab {
                    project,
                    pane_id,
                    owner,
                } if self.state.has_project(project) => {
                    self.in_project(project, |app| app.let_tab_go(&pane_id, owner, &name));
                }
                Moving::Project(_) | Moving::Tab { .. } => {}
            }
            self.let_go_handover();
            let told =
                format!("{shown} runs on as session {name}: `spyc attach {name}` reaches it");
            match self.say_unsaved() {
                None => self.state.flash_info(told),
                Some(why) => self.state.flash_error(format!("{told}; {why}")),
            }
        }
        drawn
    }

    /// A detach whose session's jar didn't start, `why`: what was to move
    /// stays here, no jar of it ever let go, and the moved session's file
    /// (`id`) goes, so `spyc -r` offers no copy of it beside this spyc.
    fn keep_moved(&mut self, shown: &str, name: &str, id: u64, why: &str) {
        let _step = crate::handover_fault::step();
        self.let_go_handover();
        if let Err(e) = crate::state::sessions::remove_session(id) {
            crate::spyc_debug!("detach: {name}'s file stays: {e:#}");
        }
        handover_fault::reached(Point::MoveKept);
        self.state.flash_error(format!(
            "can't detach {shown}: its session {name} didn't start ({why}); \
             it stays here, its tabs with it"
        ));
    }

    /// Say which detached sessions' jars haven't answered after `secs` s, and
    /// that `^d` stops waiting, which it does for each from now on.
    fn note_moves_slow(&mut self, secs: u64) {
        let mut names = Vec::new();
        for wait in &mut self.runtime.moved_waits {
            if wait.slow.load(Ordering::SeqCst) {
                wait.said = true;
                names.push(wait.name.clone());
            }
        }
        if !names.is_empty() {
            self.state.flash_progress(format!(
                "detach: session {}'s jar hasn't answered after {secs} s; ^d stops waiting",
                names.join(", ")
            ));
        }
    }

    /// A key while a `:detach`'s session jar starts, which is dropped: `^d`
    /// stops each wait the status line has said is slow, never a `^d` of the
    /// whole spyc; before that, and for any other key, it says keys are
    /// dropped, unless a stop is under way.
    pub(in crate::app) fn drop_key_while_moving(&mut self, ctrl_d: bool) {
        if ctrl_d && self.ctrl_d_stops_slow_moves() {
            return;
        }
        let stopping = self
            .runtime
            .moved_waits
            .iter()
            .any(|wait| wait.stop.load(Ordering::SeqCst));
        if !stopping {
            self.state
                .flash_progress("detach: starting the session's own jar; keys are dropped");
        }
    }

    /// `^d` while a detached session's jar is said not to have answered: stop
    /// each such wait, whose worker ends its own jar. Whether there was one.
    fn ctrl_d_stops_slow_moves(&mut self) -> bool {
        let stopped: Vec<String> = self
            .runtime
            .moved_waits
            .iter()
            .filter(|wait| wait.said)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// #2100: a project whose session's jar runs is let go, and this session
    /// saved without it. When that save fails, this session's file still
    /// names the project's jars, so the detach says so, with the cause, and
    /// the loop saves again once it can.
    #[test]
    fn a_detach_whose_own_session_cant_be_saved_says_so_and_saves_it_later() {
        let tmp = tempfile::tempdir().unwrap();
        let homes = ["xproj", "yproj"].map(|d| tmp.path().join(d));
        for home in &homes {
            std::fs::create_dir(home).unwrap();
        }
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(homes[0].clone());
            app.state.session_id = Some(77);
            let x = app.state.active;
            app.ready_test_project(x, &homes[0]);
            app.add_test_project(&homes[1]);
            app.make_active(x);
            app.autosave_now();
            // Its clock starts before any time spyc reads below.
            let mut ctx = crate::app::RunCtx::for_test();
            let file = crate::state::sessions::sessions_dir()
                .unwrap()
                .join("77.json");
            std::fs::remove_file(&file).expect("premise: the session is saved");
            std::fs::create_dir(&file).unwrap();
            app.runtime.moved_starts.land(Progress::Done(MovedStart {
                shown: "xproj".into(),
                name: "MOVED_NAME".into(),
                moving: Moving::Project(x),
                panes: Vec::new(),
                id: 78,
                started: Ok(()),
            }));
            app.apply_moved_starts();
            assert!(!app.state.has_project(x), "premise: the project went");
            let flash = app.flash_text().unwrap_or_default().to_string();
            assert!(
                flash.contains("spyc attach MOVED_NAME")
                    && flash.contains("Is a directory")
                    && flash.contains("tries again"),
                "the unsaved session isn't said: {flash:?}"
            );
            std::fs::remove_dir(&file).unwrap();
            app.settle_autosave(ctx.last_refresh, &mut ctx);
            let at = ctx.scheduler.next().expect("nothing wakes the loop again");
            app.settle_autosave(at, &mut ctx);
            app.finish_autosave();
            let saved = crate::state::sessions::load_manifests();
            assert_eq!(saved.len(), 1, "{saved:?}");
            assert_eq!(saved[0].projects.len(), 1, "the project that went is saved");
        });
    }

    /// Land a `:detach` whose jar's start was stopped, its wait `said` on the
    /// status line to be slow or not.
    fn landed_after(said: bool) -> App {
        let mut app = App::test_app(std::env::temp_dir());
        app.runtime.moved_waits.push(MovedWait {
            name: "MOVED".into(),
            stop: Arc::default(),
            slow: Arc::new(AtomicBool::new(said)),
            said,
        });
        app.runtime.handover_state.moving = true;
        app.runtime.moved_starts.land(Progress::Done(MovedStart {
            shown: "a tab".into(),
            name: "MOVED".into(),
            moving: Moving::Tab {
                project: app.state.active,
                pane_id: "MOVED_PANE".into(),
                owner: String::new(),
            },
            panes: Vec::new(),
            id: 0,
            started: Err("stopped waiting for MOVED's jar".into()),
        }));
        app.apply_moved_starts();
        app
    }

    fn ctrl_d() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)
    }

    /// #2176: the `^d` after a slow `:detach` has landed, a second press of
    /// the one that stopped it or one that came just too late, detaches
    /// nothing; the one after it does.
    #[test]
    fn a_ctrl_d_after_a_slow_detach_landed_detaches_nothing_once() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = landed_after(true);
            app.state.note_flash_drawn();
            assert!(
                app.input_held_for_handover(Some(&ctrl_d())),
                "a ^d pressed for the slow :detach detaches the whole spyc"
            );
            let shown = app.flash_text().unwrap_or_default().to_string();
            assert!(shown.contains("^d again detaches spyc"), "{shown:?}");
            assert!(!app.input_held_for_handover(Some(&ctrl_d())));
        });
    }

    /// Any other key says the user has moved on: the next `^d` is spyc's. So is
    /// one after a `:detach` that was never said to be slow, whose status line
    /// asked for none.
    #[test]
    fn a_ctrl_d_after_another_key_or_a_quick_detach_is_spycs() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = landed_after(true);
            let j = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE);
            assert!(!app.input_held_for_handover(Some(&j)), "a j was dropped");
            assert!(!app.input_held_for_handover(Some(&ctrl_d())));
            let mut app = landed_after(false);
            assert!(!app.input_held_for_handover(Some(&ctrl_d())));
        });
    }

    /// So does a click or a paste, which come here as no key: a `^d` after a
    /// click into the pane is its program's.
    #[test]
    fn a_ctrl_d_after_a_click_or_a_paste_is_no_longer_for_the_detach() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = landed_after(true);
            assert!(!app.input_held_for_handover(None), "a click was dropped");
            assert!(
                !app.input_held_for_handover(Some(&ctrl_d())),
                "a ^d pressed after a click is dropped"
            );
        });
    }

    /// The release of the `^d` that stopped the wait is nothing new: the next
    /// `^d` is still for the detach.
    #[test]
    fn a_ctrl_d_after_a_keys_release_is_still_for_the_detach() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = landed_after(true);
            let mut release = ctrl_d();
            release.kind = crossterm::event::KeyEventKind::Release;
            assert!(!app.input_held_for_handover(Some(&release)));
            assert!(app.input_held_for_handover(Some(&ctrl_d())));
        });
    }
}
