//! Process-cwd reconcile: the process cwd follows the focused column, and
//! nothing else moves it.
//!
//! A navigation moves only its column; the Model never calls
//! `set_current_dir` (#980, guarded below), since the process cwd is the whole
//! process's and, in the test binary, every test's. The loop compares the
//! focused column's directory with the process cwd and returns the move as
//! `Effect::SetProcessCwd`, the `settle_mouse_mode` shape: a read here, the
//! `chdir` in the executor. The same compare covers a column focused or
//! installed without a navigation — an agent's `open_worktree` into `b`, a
//! restore, a focus switch — where a worktree removed from under a stale cwd
//! once broke every in-process git call after it (#495). A column inside a
//! mounted archive has no directory on disk, so the process goes to the one
//! holding the archive, where a child started from there runs.
//!
//! A `chdir` waits on a disk that has stopped answering, so it is made on a
//! thread. The loop gives it [`WAIT`], which a disk that answers never uses up,
//! and goes on without it: each folder holds one thread, and a move that ends
//! late wakes the loop, which owes the next one if the user has gone elsewhere.
//! `getcwd` waits too, on macOS, as libc looks at the folder it names. So a
//! thread of its own asks it, with the same [`WAIT`], and while it doesn't
//! answer the loop goes by where it last moved the process.
//!
//! The loop settles before a Lua event fires, since a handler reads the cwd on
//! its own thread, and again last before it waits. Between a navigation and the
//! settle, whatever needs a directory names the column's: a relative `cd`
//! starts from it, and a capture, a `;` command, a pane tab and a foreground
//! child are spawned in it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

use super::landing::spawn_worker;
use super::{App, Effect, Wake};
use crate::fs::WakingSender;

/// How long the loop waits for a move before it goes on without it.
const WAIT: Duration = Duration::from_millis(100);

/// Where the process is, the moves the loop has stopped waiting for among it.
pub(super) struct Moves {
    /// `getcwd`, or a test's.
    getcwd: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    /// The thread that asks it, from the first ask on.
    asker: Option<Asker>,
    /// Where the process was last found, or moved to since.
    stands: Option<PathBuf>,
    /// Those still to end, each with whether it got there.
    out: Vec<(PathBuf, Receiver<bool>)>,
    /// The folder a late move couldn't get to, asked for again once the user
    /// has been elsewhere: at once, it would cost the loop [`WAIT`] each time.
    refused: Option<PathBuf>,
}

/// Asks where the process is each time it is told to, until dropped.
struct Asker {
    ask: Sender<()>,
    answers: Receiver<Option<PathBuf>>,
    /// The loop has stopped waiting for an answer, which is still to come.
    late: bool,
}

impl Asker {
    fn on_a_thread(
        getcwd: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    ) -> std::io::Result<Self> {
        let (ask, asked) = channel();
        let (tx, answers) = channel();
        let work = move || {
            while asked.recv().is_ok() && tx.send(getcwd()).is_ok() {}
        };
        crate::threads::refusable(std::thread::Builder::new()).spawn(work)?;
        Ok(Self {
            ask,
            answers,
            late: false,
        })
    }

    /// An `Err` while the disk it is on doesn't answer.
    fn answer(&mut self) -> Result<Option<PathBuf>, RecvTimeoutError> {
        if self.late {
            // Of where the process was then: ask again.
            let was = self.answers.try_recv();
            was.map_err(|_| RecvTimeoutError::Timeout)?;
            self.late = false;
        }
        let asked = self.ask.send(());
        asked.map_err(|_| RecvTimeoutError::Disconnected)?;
        let answer = self.answers.recv_timeout(WAIT);
        self.late = answer.is_err();
        answer
    }
}

impl Default for Moves {
    fn default() -> Self {
        Self {
            getcwd: Arc::new(|| std::env::current_dir().ok()),
            asker: None,
            stands: None,
            out: Vec::new(),
            refused: None,
        }
    }
}

impl Moves {
    /// Where the process is, `None` when that can't be read. While the disk it
    /// is on doesn't answer, where it was last known to be.
    fn stands(&mut self) -> Option<PathBuf> {
        if self.asker.is_none() {
            match Asker::on_a_thread(Arc::clone(&self.getcwd)) {
                Ok(asker) => self.asker = Some(asker),
                Err(_) => return (self.getcwd)(),
            }
        }
        if let Some(Ok(answer)) = self.asker.as_mut().map(Asker::answer) {
            self.stands = answer;
        }
        self.stands.clone()
    }

    /// Whether a move to `desired` is out, or was refused late.
    fn hold(&mut self, desired: &Path) -> bool {
        let (refused, stands) = (&mut self.refused, &mut self.stands);
        self.out.retain(|(dir, ended)| match ended.try_recv() {
            Ok(moved) => {
                if moved {
                    *stands = Some(dir.clone());
                } else {
                    *refused = Some(dir.clone());
                }
                false
            }
            Err(e) => e == TryRecvError::Empty,
        });
        self.refused.take_if(|dir| dir != desired);
        self.refused.is_some() || self.out.iter().any(|(dir, _)| dir == desired)
    }
}

/// The `chdir` that brings `actual` to `desired`, if one is owed. `actual` is
/// `None` when the cwd can't be read, typically because it was deleted, which
/// always owes a move.
pub(super) fn owed_chdir(desired: &Path, actual: Option<&Path>) -> Option<PathBuf> {
    (actual != Some(desired)).then(|| desired.to_path_buf())
}

impl App {
    /// Where the process cwd belongs: the focused column's directory, or
    /// inside a mounted archive the one holding it.
    pub(super) fn desired_process_cwd(&self) -> &Path {
        self.state.cur_real_dir()
    }

    /// Reconcile the process cwd against the focused column. One `getcwd` asked on an
    /// iteration that was happening anyway, and nothing emitted when they
    /// agree, so idle stays at 0 dps.
    pub(super) fn settle_process_cwd(&mut self) -> Vec<Effect> {
        // A folder that may not answer would cost the loop its wait.
        if self.state.cur().unread || self.runtime.cwd_moves.hold(self.state.cur_real_dir()) {
            return Vec::new();
        }
        let actual = self.runtime.cwd_moves.stands();
        owed_chdir(self.desired_process_cwd(), actual.as_deref())
            .map_or_default(|dir| vec![Effect::SetProcessCwd { dir }])
    }

    /// Move the process to `dir`. A quick failure (the dir vanished) leaves the
    /// settle seeing divergence, so the next pass tries again.
    pub(super) fn move_process_cwd(&mut self, dir: PathBuf) {
        #[cfg(test)]
        tests::outlives_the_run(&dir);
        let to = dir.clone();
        self.move_process_cwd_by(dir, WAIT, move || {
            crate::pause::at_once_made("process.cwd");
            std::env::set_current_dir(&to)
                .inspect_err(|e| crate::spyc_debug!("process cwd → {}: {e}", to.display()))
                .is_ok()
        });
    }

    /// [`Self::move_process_cwd`], `chdir` making the move and saying whether
    /// it got there, and the loop waiting `wait` for it.
    fn move_process_cwd_by(
        &mut self,
        dir: PathBuf,
        wait: Duration,
        chdir: impl FnOnce() -> bool + Send + 'static,
    ) {
        let late = Arc::new(AtomicBool::new(false));
        let wake = self.loop_waker(Wake::ProcessCwd);
        let (tx, ended) = channel();
        let sender = WakingSender::new(tx, {
            let late = Arc::clone(&late);
            Arc::new(move || {
                if late.load(Ordering::SeqCst) {
                    wake();
                }
            })
        });
        // Detached: a quit doesn't wait for a move the disk holds.
        spawn_worker(sender, chdir, |_| false);
        if let Ok(moved) = ended.recv_timeout(wait) {
            if moved {
                self.runtime.cwd_moves.stands = Some(dir);
            }
            return;
        }
        // It may end just now: `late` is set first, so either it wakes the loop
        // or it is seen here.
        late.store(true, Ordering::SeqCst);
        if ended.try_recv().is_err() {
            self.runtime.cwd_moves.out.push((dir, ended));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::owed_chdir;
    use crate::app::message::{Message, Wake};
    use crate::app::{App, Effect};
    use std::path::Path;
    use std::sync::mpsc::{TryRecvError, channel};
    use std::time::Duration;

    /// Fails the test whose loop moves the process out of this crate. The cwd
    /// is every test's: once a temporary directory is deleted, tests that have
    /// nothing to do with it fail for want of one (#980).
    pub(super) fn outlives_the_run(dir: &Path) {
        let ours = Path::new(env!("CARGO_MANIFEST_DIR"));
        let ours = std::fs::canonicalize(ours).unwrap();
        assert!(
            dir.starts_with(&ours),
            "this test's loop would move the process, and every test beside it, to {}: \
             give its focused column a directory of this crate, or take the \
             `Effect::SetProcessCwd` out before running the effects",
            dir.display()
        );
    }

    /// The guard above, on a directory that goes and on one that stays.
    #[test]
    #[should_panic(expected = "would move the process")]
    fn a_move_out_of_the_crate_fails_its_own_test() {
        let tmp = tempfile::tempdir().unwrap();
        App::test_app(tmp.path().to_path_buf()).move_process_cwd(tmp.path().to_path_buf());
    }

    /// The one `chdir` `app`'s settle owes, if any.
    fn owed(app: &mut App) -> Option<std::path::PathBuf> {
        match app.settle_process_cwd().pop() {
            Some(Effect::SetProcessCwd { dir }) => Some(dir),
            other => {
                assert!(other.is_none(), "{other:?}");
                None
            }
        }
    }

    /// A move the disk holds is asked for once, and leaves the user free to go
    /// elsewhere. Its end wakes the loop, which owes the move back.
    #[test]
    fn a_move_the_disk_holds_is_asked_for_once_and_its_end_wakes_the_loop() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().join("far"));
            let (wakes, woken) = channel();
            app.runtime.pane_wake_tx = Some(wakes);
            let far = owed(&mut app).expect("the column is elsewhere");
            let (gate, held) = channel::<bool>();
            app.move_process_cwd_by(far.clone(), Duration::ZERO, move || held.recv().unwrap());
            assert_eq!(owed(&mut app), None, "a second thread for one folder");

            let near = tmp.path().join("near");
            app.state.cur_mut().listing.dir.clone_from(&near);
            assert_eq!(owed(&mut app), Some(near));
            assert!(matches!(woken.try_recv(), Err(TryRecvError::Empty)));

            gate.send(true).unwrap();
            assert!(matches!(woken.recv(), Ok(Message::Wake(Wake::ProcessCwd))));
            app.state.cur_mut().listing.dir.clone_from(&far);
            assert_eq!(owed(&mut app), Some(far), "the thread is over");
        });
    }

    /// A move refused late isn't asked for again on every pass, only once the
    /// user has been elsewhere.
    #[test]
    fn a_move_refused_late_is_left_until_the_user_has_been_elsewhere() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().join("far"));
            let (wakes, woken) = channel();
            app.runtime.pane_wake_tx = Some(wakes);
            let far = owed(&mut app).expect("the column is elsewhere");
            let (gate, held) = channel::<bool>();
            app.move_process_cwd_by(far.clone(), Duration::ZERO, move || held.recv().unwrap());
            gate.send(false).unwrap();
            woken.recv().unwrap();
            assert_eq!(owed(&mut app), None);
            assert_eq!(owed(&mut app), None, "asked for again at once");

            let near = tmp.path().join("near");
            app.state.cur_mut().listing.dir.clone_from(&near);
            assert_eq!(owed(&mut app), Some(near));
            app.state.cur_mut().listing.dir.clone_from(&far);
            assert_eq!(owed(&mut app), Some(far));
        });
    }

    /// macOS's `getcwd` looks at the folder it names, so it waits on a disk
    /// that has stopped answering: the loop goes by where it last moved the
    /// process, and still leaves for a folder elsewhere.
    #[test]
    fn a_process_in_a_folder_that_doesnt_answer_holds_no_loop() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().join("far"));
            let far = owed(&mut app).expect("the column is elsewhere");
            app.move_process_cwd_by(far.clone(), Duration::from_secs(600), || true);
            let (gate, held) = channel::<std::path::PathBuf>();
            let held = std::sync::Mutex::new(held);
            let the_loop = std::thread::current().id();
            app.runtime.cwd_moves.asker = None;
            app.runtime.cwd_moves.getcwd = std::sync::Arc::new(move || {
                assert_ne!(std::thread::current().id(), the_loop, "asked on the loop");
                held.lock().unwrap().recv().ok()
            });
            assert_eq!(owed(&mut app), None, "it was moved there");

            let near = tmp.path().join("near");
            app.state.cur_mut().listing.dir.clone_from(&near);
            assert_eq!(owed(&mut app), Some(near.clone()));
            app.move_process_cwd_by(near.clone(), Duration::from_secs(600), || true);
            assert_eq!(owed(&mut app), None);

            // The late answer is of a folder it has left.
            gate.send(far).unwrap();
            gate.send(near).unwrap();
            assert_eq!(owed(&mut app), None);
        });
    }

    /// A move that ends within the loop's wait wakes nothing: a folder that is
    /// gone would else have the loop try, wake and try again without end.
    #[test]
    fn a_move_that_ends_at_once_wakes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let gone = tmp.path().join("gone");
            let mut app = App::test_app(gone.clone());
            let (wakes, woken) = channel();
            app.runtime.pane_wake_tx = Some(wakes);
            app.move_process_cwd_by(gone.clone(), Duration::from_secs(600), || false);
            // Over once the move's thread lets its end of the channel go.
            app.runtime.pane_wake_tx = None;
            assert!(woken.recv().is_err(), "the loop was woken");
            assert_eq!(owed(&mut app), Some(gone), "the next pass tries again");
        });
    }

    #[test]
    fn a_chdir_is_owed_only_on_divergence() {
        let a = Path::new("/w/a");
        let b = Path::new("/w/b");
        assert_eq!(owed_chdir(a, Some(a)), None, "agreement");
        assert_eq!(owed_chdir(b, Some(a)).as_deref(), Some(b));
        // A cwd that can't be read (deleted under the process) always moves.
        assert_eq!(owed_chdir(a, None).as_deref(), Some(a));
    }

    /// The reconcile only works if the loop runs it: pin the call site, not just
    /// the helper.
    #[test]
    fn the_loop_settles_the_process_cwd() {
        let run = crate::guard_support::production_half(include_str!("pre_recv.rs"));
        assert!(
            run.contains("self.settle_process_cwd()"),
            "App::run no longer reconciles the process cwd (#495)"
        );
    }

    /// The process cwd follows the focused column before a Lua event fires, as a
    /// handler runs on the Lua thread and reads the cwd as it finds it, and
    /// again after the last step that can navigate (a `spyc -c` command, an MCP
    /// one), so it is settled whenever the loop waits.
    #[test]
    fn the_loop_settles_the_process_cwd_before_lua_and_after_the_last_navigation() {
        let src = crate::guard_support::production_half(include_str!("pre_recv.rs"));
        let start = src
            .find("fn settle_before_recv")
            .expect("pre_recv.rs lost `settle_before_recv`");
        let body = &src[start..];
        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("`settle_before_recv` lost `{needle}`"))
        };
        let settles: Vec<usize> = body
            .match_indices("self.settle_process_cwd()")
            .map(|(i, _)| i)
            .collect();
        let lua = at("self.settle_lua_events()");
        let last_navigation =
            at("self.settle_startup_commands()").max(at("self.drain_mcp_pending("));
        assert!(
            settles.iter().any(|&s| s < lua),
            "a Lua event fires before the process cwd follows the focused column"
        );
        assert!(
            settles.iter().any(|&s| s > last_navigation),
            "the loop can wait with an MCP or `spyc -c` navigation still owed"
        );
    }

    /// A child the executor hands the terminal to (`$`, `$EDITOR`, a `unix`
    /// binding) runs in the focused column's directory, which a navigation
    /// earlier in the same tick may have changed without moving the process.
    #[test]
    fn a_foreground_child_is_given_the_focused_columns_directory() {
        let src = crate::guard_support::production_half(include_str!("effect/executor.rs"));
        let call = src
            .find("fg.run(")
            .map(|at| &src[at..at + src[at..].find(");").expect("`fg.run(` is closed")])
            .expect("the executor no longer runs a foreground child");
        assert!(
            call.contains("self.desired_process_cwd()"),
            "`{call}` doesn't name the focused column's directory"
        );
    }

    /// #980: the process cwd moves only through `Effect::SetProcessCwd`. The
    /// Model and the pure layers never call `set_current_dir`, which moves it
    /// for every thread at once.
    #[test]
    fn the_pure_layers_never_move_the_process_cwd() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files: Vec<std::path::PathBuf> = ["app/route.rs", "app/modal.rs", "app/focus.rs"]
            .iter()
            .map(|f| src.join(f))
            .collect();
        let mut dirs: Vec<std::path::PathBuf> = ["app/state", "app/render", "ui"]
            .iter()
            .map(|d| src.join(d))
            .collect();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        let test_only = |path: &Path| {
            path.components().any(|c| c.as_os_str() == "tests")
                || path
                    .file_stem()
                    .is_some_and(|s| s == "tests" || s.to_string_lossy().ends_with("_tests"))
        };
        let mut scanned = Vec::new();
        for path in files.iter().filter(|p| !test_only(p)) {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let production = crate::guard_support::production_half(&text);
            for line in production.lines() {
                let code = line.split("//").next().unwrap_or_default();
                assert!(
                    !code.contains("set_current_dir"),
                    "{}: `{}` — the process cwd is the loop's: return the move as \
                     `Effect::SetProcessCwd` (see `settle_process_cwd`)",
                    path.display(),
                    line.trim()
                );
            }
            scanned.push((path.clone(), production));
        }
        // A scan that found nothing to read passes for the wrong reason.
        assert!(scanned.len() >= 20, "scanned only {} files", scanned.len());
        assert!(
            scanned
                .iter()
                .any(|(path, text)| path.ends_with("app/state/listing.rs")
                    && text.contains("fn chdir_side")),
            "the Model's navigation is no longer where this guard reads"
        );
    }

    /// #495: an agent's `open_worktree` makes `b` the focused column without
    /// navigating, so nothing moved the process. It must now want `b`'s dir,
    /// and after a second open, the second one's.
    #[test]
    fn opening_a_worktree_in_b_moves_where_the_process_belongs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, w1, w2) = (root.join("a"), root.join("w1"), root.join("w2"));
        for d in [&a, &w1, &w2] {
            std::fs::create_dir_all(d).unwrap();
        }
        crate::state::with_state_root(&root, || {
            let mut app = App::test_app(a.clone());
            app.state
                .active_project_mut()
                .left
                .listing
                .dir
                .clone_from(&a);
            assert_eq!(app.desired_process_cwd(), a.as_path());
            app.open_second_commander_at_background(&w1)
                .expect("b opens");
            assert_eq!(app.desired_process_cwd(), w1.as_path());
            app.open_second_commander_at_background(&w2)
                .expect("b opens");
            assert_eq!(app.desired_process_cwd(), w2.as_path());
            // And the settle owes the move from wherever the process was left.
            assert_eq!(
                owed_chdir(app.desired_process_cwd(), Some(&w1)).as_deref(),
                Some(w2.as_path())
            );
        });
    }
}
