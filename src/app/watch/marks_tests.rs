//! Git markers in a listing watched at its top alone (#888). A change far down
//! goes unheard there, so spyc looks again where the user goes, and at `^L`.

use crate::app::App;
use crate::git::test_support::run_git;
use std::path::{Path, PathBuf};

/// A repository in `tmp` with one committed file, `src/a/b/deep.txt`.
fn repository(tmp: &Path) -> PathBuf {
    let root = std::fs::canonicalize(tmp).unwrap().join("repo");
    std::fs::create_dir_all(root.join("src/a/b")).unwrap();
    std::fs::write(root.join("src/a/b/deep.txt"), "one\n").unwrap();
    std::fs::write(root.join(".gitignore"), "many/\n").unwrap();
    run_git(&root, &["init", "-q", "--initial-branch=main"]);
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "c1"]);
    root
}

/// Whether the focused column marks its row `name` as changed.
fn marked(app: &App, name: &str) -> bool {
    let files = &app.state.cur().git.files;
    files.keys().any(|k| k.trim_end_matches('/') == name)
}

/// On a real inotify, whose bound a tree of ignored folders passes.
#[cfg(target_os = "linux")]
mod real {
    use super::{marked, repository};
    use crate::app::{App, Message, RunCtx};
    use crate::keymap::Action;
    use crate::patience;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{Receiver, Sender};
    use std::time::Duration;

    /// spyc's loop as far as the watcher and the git markers go.
    struct Browsing {
        app: App,
        ctx: RunCtx,
        heard: Receiver<Message>,
        _to_loop: Sender<Message>,
    }

    impl Browsing {
        /// The listing at `dir`, once the user is told it is watched at its
        /// top alone.
        fn at(dir: &Path) -> Self {
            let mut app = App::test_app(dir.to_path_buf());
            app.state.chdir(dir).unwrap();
            let (to_loop, heard) = std::sync::mpsc::channel();
            let mut ctx = RunCtx::for_test();
            ctx.watch_tx = app.start_watching(&to_loop, Vec::new());
            assert!(ctx.watch_tx.is_some(), "a watcher");
            let mut spyc = Self {
                app,
                ctx,
                heard,
                _to_loop: to_loop,
            };
            patience::until("the note", Duration::from_millis(5), || spyc.turn());
            spyc
        }

        /// One turn of the loop: whether the watcher had something to say.
        fn turn(&mut self) -> bool {
            for message in self.heard.try_iter() {
                if let Message::FsEvent(event) = message {
                    self.ctx.fs_pending.push(event);
                }
            }
            let now = RunCtx::for_test().last_refresh;
            let _landed = self.app.apply_file_outcomes();
            let told = self.app.apply_watch_notes();
            self.app.ingest_fs_and_maybe_refresh(now, &mut self.ctx);
            self.app.poll_git_cadence(now, &mut self.ctx);
            self.app.sync_watch(&mut self.ctx);
            told
        }

        /// Turn until the row `name` is marked, or isn't.
        fn until_marked(&mut self, name: &str, is: bool) {
            let what = format!("{name} to be marked: {is}");
            patience::until(&what, Duration::from_millis(20), || {
                self.turn();
                marked(&self.app, name) == is
            });
        }

        fn go(&mut self, dir: &Path) {
            self.app.state.chdir(dir).unwrap();
        }
    }

    /// [`repository`] with more folders than a listing's watch takes, all of
    /// them ignored.
    fn large_repository(tmp: &Path) -> PathBuf {
        let root = repository(tmp);
        for i in 0..16_500 {
            std::fs::create_dir_all(root.join(format!("many/{i}"))).unwrap();
        }
        root
    }

    /// A file changed far down is marked in its own folder, and so is each
    /// folder above it on the way back up.
    #[test]
    fn a_change_far_down_is_marked_where_the_user_goes() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let root = large_repository(tmp.path());
            let mut spyc = Browsing::at(&root);
            std::fs::write(root.join("src/a/b/deep.txt"), "changed\n").unwrap();
            spyc.go(&root.join("src/a/b"));
            spyc.until_marked("deep.txt", true);
            assert_eq!(spyc.app.state.cur().git.info.as_deref(), Some("main*"));
            spyc.go(&root);
            spyc.until_marked("src", true);
        });
    }

    /// A change made far down while the user is elsewhere is marked once they
    /// are back.
    #[test]
    fn a_change_far_down_while_the_user_is_elsewhere_is_marked_on_the_way_back() {
        let tmp = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let root = large_repository(tmp.path());
            let mut spyc = Browsing::at(&root);
            spyc.go(elsewhere.path());
            spyc.turn();
            std::fs::write(root.join("src/a/b/deep.txt"), "changed\n").unwrap();
            spyc.go(&root);
            spyc.until_marked("src", true);
        });
    }

    /// `^L` looks again, with the user where they are.
    #[test]
    fn a_change_far_down_is_marked_at_a_redraw() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let root = large_repository(tmp.path());
            let mut spyc = Browsing::at(&root);
            let deep = root.join("src/a/b/deep.txt");
            for (text, is) in [("changed\n", true), ("one\n", false)] {
                std::fs::write(&deep, text).unwrap();
                spyc.app.apply(&Action::Redraw).unwrap();
                spyc.until_marked("src", is);
            }
        });
    }
}
