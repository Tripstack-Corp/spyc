//! Git markers where a change went unheard: far down a listing watched at its
//! top alone (#888), or beside the folder the user stands in. spyc looks again
//! where the user goes, and at `^L`.

use crate::app::App;
use crate::app::state::{Side, WatchReach};
use crate::git::test_support::run_git;
use crate::keymap::Action;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend, layout::Rect};
use std::path::{Path, PathBuf};

/// A repository in `tmp` with two committed files, `src/a/b/deep.txt` and
/// `docs/x.txt`.
fn repository(tmp: &Path) -> PathBuf {
    let root = std::fs::canonicalize(tmp).unwrap().join("repo");
    std::fs::create_dir_all(root.join("src/a/b")).unwrap();
    std::fs::create_dir(root.join("docs")).unwrap();
    std::fs::write(root.join("src/a/b/deep.txt"), "one\n").unwrap();
    std::fs::write(root.join("docs/x.txt"), "one\n").unwrap();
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

/// The watcher says how far down it hears: of each folder, whether whole.
fn hears(app: &mut App, listings: &[(&Path, bool)]) {
    let of = |(dir, whole): &(&Path, bool)| (dir.to_path_buf(), *whole);
    let reach = WatchReach(listings.iter().map(of).collect());
    let reach = crate::app::watch::WatchNote::Reach(reach);
    app.runtime.watch_notes.land(reach);
    app.apply_watch_notes();
}

/// spyc at `dir`, its markers read and its git worker's requests kept for
/// [`walks`] and [`land`].
fn browsing(dir: &Path) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    app.state.chdir(dir).unwrap();
    app.wire_git_worker();
    app
}

/// The walks the worker has yet to make.
fn walks(app: &App) -> usize {
    let asked = &app.state.cur().git_cache.pending_git_requests;
    asked.iter().filter(|r| r.look.is_none()).count()
}

/// The worker makes the walks asked of it, and the last one's result lands.
fn land(app: &mut App) {
    let cache = &mut app.state.cur_mut().git_cache;
    let asked = std::mem::take(&mut cache.pending_git_requests);
    let asked = asked.into_iter().rfind(|r| r.look.is_none());
    let result = asked.and_then(crate::app::git_state::answer);
    app.apply_git_worker_result(result.expect("a walk was asked for"));
}

/// Press `code` in the file list, and run what it asks for as the loop does.
fn press(app: &mut App, code: KeyCode) {
    let effects = app
        .handle_key(KeyEvent::new(code, KeyModifiers::NONE))
        .unwrap();
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(crate::term_out::TermOut::default()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap();
    let fg = crate::app::ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    app.run_effects(effects, &mut terminal, &fg);
    let follows = app.land_open_folders();
    assert!(follows.is_empty(), "{follows:?}");
}

/// `u`: up to the parent folder.
fn climb(app: &mut App) {
    let to = app.state.cur().listing.dir.parent().unwrap().to_path_buf();
    press(app, KeyCode::Char('u'));
    assert_eq!(app.state.cur().listing.dir, to);
}

/// `Enter`, with the cursor on the folder `name`.
fn enter(app: &mut App, name: &str) {
    let to = app.state.cur().listing.dir.join(name);
    let at = app.state.cur().rows.iter().position(|r| r.path == to);
    app.state.cur_mut().cursor.index = at.expect("the folder is listed");
    press(app, KeyCode::Enter);
    assert_eq!(app.state.cur().listing.dir, to);
}

/// What changed beside the folder the user stands in went unheard, so going up
/// looks for it, and it is marked in its own folder too.
#[test]
fn a_change_beside_the_folder_is_marked_on_going_up() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root);
        enter(&mut app, "src");
        assert_eq!(walks(&app), 0, "all of it was heard until now");
        std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
        climb(&mut app);
        assert_eq!(walks(&app), 1);
        land(&mut app);
        assert!(marked(&app, "docs"));
        assert_eq!(app.state.cur().git.info.as_deref(), Some("main*"));
        enter(&mut app, "docs");
        assert!(marked(&app, "x.txt"));
    });
}

/// What changes beside the folder the user stays in goes unheard, so an agent
/// that stops has the repository looked at once, and the header says it changed
/// (#2633). At the repository's root nothing is beside the folder, and a tree
/// heard whole is left alone.
#[test]
fn an_agents_stop_finds_a_change_beside_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root.join("src"));
        assert_eq!(app.state.cur().git.info.as_deref(), Some("main"));
        std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
        app.look_at_git();
        assert_eq!(walks(&app), 0, "the poll can't tell");
        app.state.walk_unheard();
        assert_eq!(walks(&app), 1);
        land(&mut app);
        assert_eq!(app.state.cur().git.info.as_deref(), Some("main*"));
        app.look_at_git();
        assert_eq!(walks(&app), 0, "looked at once");

        let mut app = browsing(&root);
        app.state.walk_unheard();
        assert_eq!(walks(&app), 0, "all of the repository is heard");
    });
}

/// An agent stops while a look at the repository is out: the walk waits for
/// the disk to answer, and is made then.
#[test]
fn an_agents_stop_during_a_look_is_walked_for_after_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root.join("src"));
        app.state.poll_git_state();
        std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
        app.state.walk_unheard();
        assert_eq!(walks(&app), 0, "a look is out");
        app.land_git_looks();
        assert_eq!(walks(&app), 1);
        land(&mut app);
        assert_eq!(app.state.cur().git.info.as_deref(), Some("main*"));
    });
}

/// A change one column's watch hears is a change in the repository of the
/// other, which stands beside it: its header is due a look too. What changes in
/// `.git` is not.
#[test]
fn a_change_one_column_hears_is_looked_at_for_the_other() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root.join("src"));
        app.open_second_commander_at(&root.join("docs"));
        let flagged = |app: &App| {
            [Side::Left, Side::Right].map(|s| app.state.col(s).git_cache.pending_worktree_rewalk)
        };
        app.state
            .flag_worktree_rewalk_for_path(&root.join(".git/objects/ab"));
        assert_eq!(flagged(&app), [false, false], "git's own files");
        app.state
            .flag_worktree_rewalk_for_path(&root.join("docs/x.txt"));
        assert_eq!(flagged(&app), [true, true]);
    });
}

/// `^L` looks for what went unheard, beside the folder or in it.
#[test]
fn a_redraw_finds_a_change_that_went_unheard() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        for (stands_in, row) in [("src", None), ("docs", Some("x.txt"))] {
            std::fs::write(root.join("docs/x.txt"), "one\n").unwrap();
            let mut app = browsing(&root.join(stands_in));
            std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
            app.apply(&Action::Redraw).unwrap();
            assert_eq!(walks(&app), 1, "{stands_in}");
            land(&mut app);
            let info = app.state.cur().git.info.as_deref();
            assert_eq!(info, Some("main*"), "{stands_in}");
            assert!(row.is_none_or(|name| marked(&app, name)), "{stands_in}");
        }
    });
}

/// Folders entered and `^L` pressed during a walk ask for one more between
/// them, made when that walk is over; then nothing is walked until something
/// asks again.
#[test]
fn walks_never_queue_behind_one_another() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root);
        hears(&mut app, &[(&root, false)]);
        assert_eq!(walks(&app), 0, "the walk made on arriving still holds");

        app.state.chdir(&root.join("src")).unwrap();
        assert_eq!(walks(&app), 1);
        hears(&mut app, &[(&root.join("src"), false)]);
        app.state.chdir(&root.join("src/a")).unwrap();
        app.apply(&Action::Redraw).unwrap();
        app.look_at_git();
        assert_eq!(walks(&app), 1, "one under way");

        land(&mut app);
        std::fs::write(root.join("src/a/b/deep.txt"), "changed\n").unwrap();
        app.look_at_git();
        assert_eq!(walks(&app), 1, "the one put off");
        land(&mut app);
        assert!(marked(&app, "b"));
        for _ in 0..3 {
            app.look_at_git();
        }
        assert_eq!(walks(&app), 0, "nothing asked");
    });
}

/// Keys held down, going up and back in, ask for one walk and one after it, and
/// the one after it finds what changed during the first.
#[test]
fn steps_during_a_walk_ask_for_one_more() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root.join("src"));
        for _ in 0..20 {
            climb(&mut app);
            enter(&mut app, "src");
            app.apply(&Action::Redraw).unwrap();
        }
        climb(&mut app);
        assert_eq!(walks(&app), 1, "one under way");
        land(&mut app);
        assert!(!marked(&app, "docs"), "premise: nothing had changed yet");
        std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
        app.look_at_git();
        assert_eq!(walks(&app), 1, "the one put off");
        land(&mut app);
        assert!(marked(&app, "docs"));
        app.look_at_git();
        assert_eq!(walks(&app), 0, "nothing asked");
    });
}

/// Until a repository's first walk has landed, each step asks for a walk of its
/// own, and the worker makes the last one alone: no result of the others would
/// be shown.
#[test]
fn steps_before_the_first_walk_lands_are_walked_for_once() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = App::test_app(root.clone());
        app.wire_git_worker();
        for _ in 0..10 {
            app.state.chdir(&root.join("src")).unwrap();
            app.state.chdir(&root).unwrap();
        }
        std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
        let cache = &mut app.state.cur_mut().git_cache;
        let asked = std::mem::take(&mut cache.pending_git_requests);
        assert_eq!(asked.len(), 20, "premise: each step asked");
        let mut made: Vec<_> = asked
            .into_iter()
            .filter_map(crate::app::git_state::answer)
            .collect();
        assert_eq!(made.len(), 1);
        app.apply_git_worker_result(made.remove(0));
        assert!(marked(&app, "docs"));
    });
}

/// A folder just come to, whose tree the watcher is still counting: `^L` walks
/// at once, and an agent that stops has the walk made when the watcher's word
/// is in. Either asks for one.
#[test]
fn what_asks_before_the_watchers_word_is_answered() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let small = repository(other.path());
        for redraws in [true, false] {
            std::fs::write(root.join("src/a/b/deep.txt"), "one\n").unwrap();
            let mut app = browsing(&small);
            hears(&mut app, &[(&small, true)]);
            app.state.chdir(&root).unwrap();
            assert_eq!(walks(&app), 1, "premise: another repository is walked");
            land(&mut app);
            std::fs::write(root.join("src/a/b/deep.txt"), "changed\n").unwrap();
            if redraws {
                app.apply(&Action::Redraw).unwrap();
            } else {
                app.state.walk_unheard();
            }
            hears(&mut app, &[(&root, false)]);
            app.look_at_git();
            assert_eq!(walks(&app), 1, "^L: {redraws}");
            land(&mut app);
            assert!(marked(&app, "src"), "^L: {redraws}");
            app.look_at_git();
            assert_eq!(walks(&app), 0, "nothing asked");
        }
    });
}

/// Going down a large tree faster than the watcher follows: a folder it hasn't
/// come to yet isn't taken for one heard.
#[test]
fn a_step_on_before_the_watchers_word_is_walked() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root);
        hears(&mut app, &[(&root, false)]);
        app.state.chdir(&root.join("src")).unwrap();
        land(&mut app);
        std::fs::write(root.join("src/a/b/deep.txt"), "changed\n").unwrap();
        app.state.chdir(&root.join("src/a")).unwrap();
        assert_eq!(walks(&app), 1);
        land(&mut app);
        assert!(marked(&app, "b"));
    });
}

/// A walk put off in one repository isn't made again in the next, which is
/// walked on arriving.
#[test]
fn a_walk_asked_for_answers_the_one_put_off() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let small = repository(other.path());
        let mut app = browsing(&root);
        app.apply(&Action::Redraw).unwrap();
        app.apply(&Action::Redraw).unwrap();
        app.state.chdir(&small).unwrap();
        land(&mut app);
        app.look_at_git();
        assert_eq!(walks(&app), 0);
    });
}

/// A tree heard all the way down is walked for its changes alone: entering its
/// folders walks nothing.
#[test]
fn a_tree_heard_whole_is_not_walked_again() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root);
        for whole in [&root, &root.join("src")] {
            app.state.chdir(whole).unwrap();
            hears(&mut app, &[(whole, true)]);
        }
        app.look_at_git();
        assert_eq!(walks(&app), 0);
    });
}

/// Coming in from elsewhere walks the repository at once, and the watcher's
/// word that it hears a folder's top alone asks for a walk where none was made
/// on entering it.
#[test]
fn a_large_tree_entered_is_walked_once() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let mut app = browsing(&root);
        app.state.chdir(elsewhere.path()).unwrap();
        app.state.chdir(&root).unwrap();
        assert_eq!(walks(&app), 1);
        hears(&mut app, &[(&root, false)]);
        assert_eq!(walks(&app), 1, "walked as it was entered");
        land(&mut app);

        hears(&mut app, &[(&root, true)]);
        app.state.chdir(&root.join("src")).unwrap();
        assert_eq!(walks(&app), 0, "heard until now");
        hears(&mut app, &[(&root.join("src"), false)]);
        assert_eq!(walks(&app), 1);
    });
}

/// A change unheard in a large tree is found on coming back into a small
/// folder of it from outside the repository.
#[test]
fn an_unheard_change_outlasts_a_visit_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let away = std::fs::canonicalize(elsewhere.path()).unwrap();
        let mut app = browsing(&root);
        hears(&mut app, &[(&root, false)]);
        std::fs::write(root.join("src/a/b/deep.txt"), "changed\n").unwrap();
        app.state.chdir(&away).unwrap();
        hears(&mut app, &[(&away, true)]);
        app.look_at_git();
        assert_eq!(walks(&app), 0, "no repository here");
        app.state.chdir(&root.join("src/a/b")).unwrap();
        land(&mut app);
        assert!(marked(&app, "deep.txt"));
    });
}

/// Each column is walked for itself: what spyc asks unprompted leaves alone one
/// whose tree is heard whole, and `^L` looks in both.
#[test]
fn a_redraw_walks_both_columns_and_an_agents_stop_the_one_heard_in_part() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = repository(tmp.path());
        let small = repository(other.path());
        let mut app = browsing(&small);
        app.open_second_commander_at(&root);
        app.land_git_looks();
        let asked = |app: &mut App, side| {
            let cache = &mut app.state.col_mut(side).git_cache;
            let asked = cache.pending_git_requests.drain(..);
            asked.filter(|r| r.look.is_none()).count()
        };
        let _first = asked(&mut app, Side::Right);
        hears(&mut app, &[(&small, true), (&root, false)]);
        assert_eq!(asked(&mut app, Side::Right), 0, "walked as it opened");
        app.state.walk_unheard();
        assert_eq!(asked(&mut app, Side::Left), 0);
        assert_eq!(asked(&mut app, Side::Right), 1);
        app.apply(&Action::Redraw).unwrap();
        assert_eq!(asked(&mut app, Side::Left), 1);
        assert_eq!(asked(&mut app, Side::Right), 1);
    });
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
            let mut spyc = Self::starting_at(dir);
            patience::until("the note", Duration::from_millis(5), || spyc.turn());
            spyc
        }

        /// The listing at `dir`, its watch asked for.
        fn starting_at(dir: &Path) -> Self {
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
            spyc.turn();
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

    /// In a small repository too: a change beside the folder the user stands in
    /// is marked as they go up, and in its own folder.
    #[test]
    fn a_change_beside_the_folder_is_marked_on_going_up() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let root = repository(tmp.path());
            let mut spyc = Browsing::starting_at(&root.join("src"));
            std::fs::write(root.join("docs/x.txt"), "changed\n").unwrap();
            super::climb(&mut spyc.app);
            spyc.until_marked("docs", true);
            super::enter(&mut spyc.app, "docs");
            spyc.until_marked("x.txt", true);
        });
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
