//! The threads that look at the repositories on screen, so that a disk that
//! doesn't answer holds a thread and never the loop. The Model says which
//! looks are due, one out at a time for each repository, and takes what they
//! find (`state::git_look`); a look that finds nothing new wakes nothing.

use std::sync::Arc;

use super::landing::spawn_worker;
use super::{App, Wake};
use crate::fs::WakingSender;

impl App {
    /// Start a thread for each look the Model asked for. With no git worker
    /// (the test harness) none is made.
    pub(super) fn start_git_looks(&mut self) {
        for look in self.state.git_looks.take() {
            let Some(walks) = self.runtime.git_worker.requests.clone() else {
                continue;
            };
            let found = self
                .runtime
                .git_looks
                .sender_waking(self.loop_waker(Wake::GitLook));
            // Nothing waits for its end, which so lands nowhere and wakes nothing.
            let ended = WakingSender::new(std::sync::mpsc::channel().0, Arc::new(|| {}));
            // Detached: a quit doesn't wait for a look the disk holds.
            spawn_worker(
                ended,
                move || {
                    look.make(
                        |look| drop(found.send(look)),
                        |request| drop(walks.send(request)),
                    );
                },
                // A look that couldn't be made is asked for again by the poll.
                drop,
            );
        }
    }

    /// Take what the looks found. Whether a column's git changed.
    pub(super) fn apply_git_looks(&mut self) -> bool {
        let mut changed = false;
        for look in self.runtime.git_looks.drain() {
            changed |= self.state.apply_git_look(&look);
        }
        if changed {
            self.view.project_mut().context_dirty = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use crate::app::App;
    use crate::app::state::{GitLook, Side};
    use crate::git::test_support::run_git;
    use crate::keymap::Action;

    /// A repository at `name` in `tmp`, one file committed on `main`.
    fn repository(tmp: &Path, name: &str) -> PathBuf {
        let root = std::fs::canonicalize(tmp).unwrap().join(name);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("sub/b.txt"), "one\n").unwrap();
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-q", "-m", "c1"]);
        root
    }

    /// spyc at `dir`, its markers read, with a git worker to ask.
    fn browsing(dir: &Path) -> App {
        let mut app = App::test_app(dir.to_path_buf());
        app.state.chdir(dir).unwrap();
        app.wire_git_worker();
        app
    }

    /// Past the file times' granularity, so what follows moves them.
    fn later() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    /// What the looks asked for so far find.
    fn found(app: &mut App) -> Vec<GitLook> {
        let mut found = Vec::new();
        for look in app.state.git_looks.take() {
            look.make(|look| found.push(look), |_| {});
        }
        found
    }

    fn walks(app: &App, side: Side) -> usize {
        let asked = &app.state.col(side).git_cache.pending_git_requests;
        asked.iter().filter(|r| r.look.is_none()).count()
    }

    fn info(app: &App) -> Option<&str> {
        app.state.cur().git.info.as_deref()
    }

    /// Run `test` with a state root and a scratch directory of its own.
    fn with_scratch(test: impl FnOnce(&Path)) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || test(tmp.path()));
    }

    /// Polls while a look is out, on a disk that doesn't answer, ask for no
    /// other: a lost disk holds one thread, not one more each second.
    #[test]
    fn a_repository_has_one_look_out_at_a_time() {
        with_scratch(|tmp| {
            let mut app = browsing(&repository(tmp, "r"));
            app.state.poll_git_state();
            let held = app.state.git_looks.take();
            assert_eq!(held.len(), 1);
            for _ in 0..3 {
                app.state.poll_git_state();
                app.state.refresh_git_state();
            }
            assert!(app.state.git_looks.take().is_empty(), "one is out");
            drop(held);
            app.state.poll_git_state();
            assert_eq!(app.state.git_looks.take().len(), 1, "that one is over");
        });
    }

    /// A look held in one repository holds up none in another, there and back.
    #[test]
    fn a_held_look_leaves_other_repositories_theirs() {
        with_scratch(|tmp| {
            let (lost, well) = (repository(tmp, "lost"), repository(tmp, "well"));
            let mut app = browsing(&lost);
            app.state.poll_git_state();
            let held = app.state.git_looks.take();
            app.state.chdir(&well).unwrap();
            app.state.poll_git_state();
            assert_eq!(app.state.git_looks.take().len(), 1, "the other's own");
            app.state.chdir(&lost).unwrap();
            app.state.poll_git_state();
            assert!(app.state.git_looks.take().is_empty(), "still out");
            drop(held);
        });
    }

    /// Idle, a look finds what the column shows: it says nothing, so the loop
    /// isn't woken, and passes the look at the exclude files on.
    #[test]
    fn a_look_that_finds_nothing_new_says_nothing() {
        with_scratch(|tmp| {
            let mut app = browsing(&repository(tmp, "r"));
            for _ in 0..3 {
                app.state.poll_git_state();
                let mut passed_on = 0;
                for look in app.state.git_looks.take() {
                    look.make(|look| panic!("said {look:?}"), |_| passed_on += 1);
                }
                assert_eq!(passed_on, 1, "the exclude files are looked at");
            }
            assert_eq!(walks(&app, Side::Left), 0);
        });
    }

    /// The thread a look is made on wakes the loop for what it found, and for
    /// nothing else.
    #[test]
    fn a_looks_thread_wakes_the_loop_only_with_news() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            let (walks, asked) = std::sync::mpsc::channel();
            app.runtime.git_worker.requests = Some(walks);
            let (tx, woken) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(tx);
            app.state.poll_git_state();
            app.start_git_looks();
            asked.recv().expect("the exclude files are looked at last");
            assert_eq!(woken.try_iter().count(), 0, "nothing new");

            app.state.git_looks = crate::app::state::GitLooks::default();
            later();
            run_git(&root, &["checkout", "-q", "-b", "other"]);
            app.state.poll_git_state();
            app.start_git_looks();
            woken.recv().expect("a branch");
            assert_eq!(app.runtime.git_looks.drain().len(), 1);
        });
    }

    /// What no file event told of is found by the next poll: a commit, a
    /// change to the config, another branch and a lock.
    #[test]
    fn a_poll_finds_what_the_watcher_missed() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            type Change = fn(&Path);
            let commit: Change = |r| {
                run_git(r, &["commit", "-q", "--allow-empty", "-m", "c2"]);
            };
            let config: Change = |r| {
                run_git(r, &["config", "spyc.probe", "x"]);
            };
            let branch: Change = |r| {
                run_git(r, &["checkout", "-q", "-b", "other"]);
            };
            let lock: Change = |r| std::fs::write(r.join(".git/locked"), "").unwrap();
            let changes = [
                ("a commit", commit, 1),
                ("the config", config, 1),
                ("a branch", branch, 1),
                ("a lock", lock, 0),
            ];
            for (what, change, walked) in changes {
                later();
                change(&root);
                app.state.poll_git_state();
                let looks = found(&mut app);
                assert_eq!(looks.len(), 1, "{what} is told of");
                app.state.apply_git_look(&looks[0]);
                assert_eq!(walks(&app, Side::Left), walked, "{what}");
                let asked = std::mem::take(&mut app.state.cur_mut().git_cache.pending_git_requests);
                for walk in asked.into_iter().filter_map(crate::app::git_state::answer) {
                    app.apply_git_worker_result(walk);
                }
                app.state.poll_git_state();
                assert!(found(&mut app).is_empty(), "{what} is told of once");
            }
            assert_eq!(info(&app), Some("other"));
            assert!(app.state.cur().git_cache.worktree_locked);
        });
    }

    /// Something happens while a look is out, after it read the disk: another
    /// look follows it, without waiting for the next poll.
    #[test]
    fn what_happens_during_a_look_is_looked_at_after_it() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            later();
            run_git(&root, &["checkout", "-q", "-b", "first"]);
            app.state.refresh_git_state();
            let look = app.state.git_looks.take().remove(0);
            let mut seen = Vec::new();
            look.make(
                |look| {
                    app.state.apply_git_look(&look);
                    seen.push(app.state.cur().git.info.clone().unwrap());
                    if seen.len() == 1 {
                        later();
                        run_git(&root, &["checkout", "-q", "-b", "second"]);
                        app.state.refresh_git_state();
                        assert!(app.state.git_looks.take().is_empty(), "none beside it");
                    }
                },
                |_| {},
            );
            assert_eq!(seen, ["first", "second"]);
        });
    }

    /// A look that was slow to come back is dropped once the column has moved:
    /// to another repository, or away and back, which read the disk since.
    #[test]
    fn a_look_out_of_date_is_dropped() {
        with_scratch(|tmp| {
            let (root, other) = (repository(tmp, "r"), repository(tmp, "other"));
            run_git(&other, &["checkout", "-q", "-b", "elsewhere"]);
            let mut app = browsing(&root);
            later();
            run_git(&root, &["checkout", "-q", "-b", "old"]);
            app.state.poll_git_state();
            let slow = found(&mut app);
            assert_eq!(slow.len(), 1, "premise");

            app.state.chdir(&other).unwrap();
            assert!(!app.state.apply_git_look(&slow[0]), "another repository's");
            assert_eq!(info(&app), Some("elsewhere"));

            later();
            run_git(&root, &["checkout", "-q", "-b", "new"]);
            app.state.chdir(&root).unwrap();
            let key = app.state.cur().git_cache.git_poll_cache;
            assert!(
                !app.state.apply_git_look(&slow[0]),
                "from before the return"
            );
            assert_eq!(info(&app), Some("new"));
            assert_eq!(app.state.cur().git_cache.git_poll_cache, key);
        });
    }

    /// Polls while a look is out ask for none after it: it would only say again
    /// what the next poll finds.
    #[test]
    fn a_poll_during_a_look_asks_for_no_other_after_it() {
        with_scratch(|tmp| {
            let mut app = browsing(&repository(tmp, "r"));
            app.state.poll_git_state();
            let held = app.state.git_looks.take().remove(0);
            app.state.poll_git_state();
            held.make(|look| panic!("said {look:?}"), |_| {});
        });
    }

    /// A branch the column doesn't show is told of though the key is the same,
    /// and so is one that had to be looked up, once, for the column to remember.
    #[test]
    fn a_branch_not_shown_or_not_remembered_is_told_of_once() {
        with_scratch(|tmp| {
            let mut app = browsing(&repository(tmp, "r"));
            type Forget = fn(&mut crate::app::state::GitCache);
            let forgets: [Forget; 2] = [
                |cache| cache.branch = Some("stale".to_owned()),
                |cache| cache.head_branch_cache = None,
            ];
            for forget in forgets {
                forget(&mut app.state.cur_mut().git_cache);
                app.state.poll_git_state();
                let looks = found(&mut app);
                assert_eq!(looks.len(), 1);
                app.state.apply_git_look(&looks[0]);
                assert_eq!(app.state.cur().git_cache.branch.as_deref(), Some("main"));
                app.state.poll_git_state();
                assert!(found(&mut app).is_empty(), "told of once");
            }
        });
    }

    /// Something that lands with the key as it was, a lock here, has the
    /// exclude files looked at then, not a poll later.
    #[test]
    fn a_look_lands_with_its_look_at_the_exclude_files_over() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            std::fs::write(root.join(".git/locked"), "").unwrap();
            app.state.poll_git_state();
            let look = app.state.git_looks.take().remove(0);
            look.make(|look| assert!(!app.state.apply_git_look(&look)), |_| {});
            let asked = &app.state.cur().git_cache.pending_git_requests;
            assert_eq!(asked.iter().filter(|r| r.look.is_some()).count(), 1);
        });
    }

    /// A column that comes to another repository shows no branch until that
    /// one's is read.
    #[test]
    fn the_last_repositorys_branch_isnt_shown_in_the_next() {
        with_scratch(|tmp| {
            let (root, other) = (repository(tmp, "r"), repository(tmp, "other"));
            let mut app = browsing(&root);
            app.state.update_repo_root(Side::Left, &other);
            assert_eq!(app.state.shown_branch(Side::Left), None);
        });
    }

    /// Two columns in one repository share its look, and both take it.
    #[test]
    fn columns_in_one_repository_share_a_look() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            app.open_second_commander_at(&root.join("sub"));
            app.land_git_looks();
            later();
            run_git(&root, &["checkout", "-q", "-b", "other"]);
            app.state.poll_git_state();
            let looks = found(&mut app);
            assert_eq!(looks.len(), 1);
            app.state.apply_git_look(&looks[0]);
            for side in [Side::Left, Side::Right] {
                let info = app.state.col(side).git.info.as_deref();
                assert_eq!(info, Some("other"), "{side:?}");
            }

            app.land_git_looks();
            app.state.refresh_git_state();
            assert!(found(&mut app).is_empty(), "one look, and none after it");
        });
    }

    /// Columns in two repositories take each its own look.
    #[test]
    fn a_column_takes_no_look_at_another_repository() {
        with_scratch(|tmp| {
            let (left, right) = (repository(tmp, "left"), repository(tmp, "right"));
            let mut app = browsing(&left);
            app.open_second_commander_at(&right);
            app.land_git_looks();
            later();
            run_git(&left, &["checkout", "-q", "-b", "other"]);
            app.state.poll_git_state();
            for look in found(&mut app) {
                app.state.apply_git_look(&look);
            }
            for (side, branch) in [(Side::Left, "other"), (Side::Right, "main")] {
                let info = app.state.col(side).git.info.as_deref();
                assert_eq!(info, Some(branch), "{side:?}");
            }
        });
    }

    /// `^L` where the disk has yet to answer asks for no walk, which would
    /// hold the one git worker for every repository, until it answers.
    #[test]
    fn a_walk_waits_for_the_look_that_is_out() {
        with_scratch(|tmp| {
            let mut app = browsing(&repository(tmp, "r"));
            app.state.poll_git_state();
            let held = app.state.git_looks.take().remove(0);
            app.apply(&Action::Redraw).unwrap();
            assert_eq!(walks(&app, Side::Left), 0);
            let mut looks = Vec::new();
            held.make(|look| looks.push(look), |_| {});
            assert_eq!(looks.len(), 1, "it answers, and says so");
            app.state.apply_git_look(&looks[0]);
            assert_eq!(walks(&app, Side::Left), 1);
        });
    }

    /// A listing read again while a look is out puts its walk off too, a linked
    /// worktree on a good disk whose repository's is lost among them.
    #[test]
    fn a_listing_read_again_walks_once_the_look_answers() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            app.state.poll_git_state();
            let held = app.state.git_looks.take().remove(0);
            std::fs::write(root.join("a.txt"), "two\n").unwrap();
            let listing = crate::fs::Listing::read(&root).unwrap();
            app.state.apply_refreshed_listing(listing);
            assert_eq!(walks(&app, Side::Left), 0);
            held.make(|look| assert!(!app.state.apply_git_look(&look)), |_| {});
            assert_eq!(walks(&app, Side::Left), 1);
        });
    }

    /// A walk that lands and a listing read again leave the repository's files
    /// to the look: with those gone they show the branch the column holds.
    #[test]
    fn what_lands_on_the_loop_reads_no_repository() {
        with_scratch(|tmp| {
            let root = repository(tmp, "r");
            let mut app = browsing(&root);
            std::fs::write(root.join("a.txt"), "two\n").unwrap();
            let listing = crate::fs::Listing::read(&root).unwrap();
            app.state.apply_refreshed_listing(listing);
            let asked = std::mem::take(&mut app.state.cur_mut().git_cache.pending_git_requests);
            let walked = asked.into_iter().find_map(crate::app::git_state::answer);
            let walked = walked.expect("the listing asks for a walk");

            std::fs::rename(root.join(".git"), root.join("gone")).unwrap();
            assert!(app.apply_git_worker_result(walked));
            assert_eq!(info(&app), Some("main*"));
            let listing = crate::fs::Listing::read(&root).unwrap();
            app.state.apply_refreshed_listing(listing);
            assert_eq!(info(&app), Some("main*"));
        });
    }
}
