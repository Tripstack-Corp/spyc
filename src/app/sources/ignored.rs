//! The watcher's events under gitignored subtrees (`target/`,
//! `node_modules/`, `.claude/`, …), dropped before they drive a refresh: the
//! recursive watch can't skip those subtrees (one FSEvents stream for the
//! whole tree), and their churn, a cargo build or a fuzz run, would flood the
//! loop and starve the git poll, leaving dirty markers stale.
//!
//! Which paths are ignored is read from the exclude files, and
//! `core.excludesFile` names any path, one on a mount that doesn't answer too
//! (#2614). So the loop reads none: it takes at once every path that is kept
//! whatever they say, and a worker judges the rest, one batch at a time, what
//! it keeps being taken on a later pass. While a batch never comes back, the
//! paths behind it wait, and past [`MAX_WAITING`] events are taken unjudged:
//! a refresh too many is better than a change unseen.

use std::path::{Path, PathBuf};

use notify::Event;

use crate::app::landing::{Landing, spawn_worker};
use crate::app::{App, Wake};

/// The most events held behind a batch that is out.
const MAX_WAITING: usize = 4096;

/// The events a worker is judging, and those waiting for the next.
#[derive(Default)]
pub struct IgnoredEvents {
    waiting: Vec<Event>,
    /// A batch is with a worker.
    out: bool,
    /// What a batch kept.
    kept: Landing<Vec<Event>>,
}

/// True when `path` is at the listing level — the dir itself (macOS FSEvents
/// coalesces intra-dir changes onto it) or a direct child. Such paths bypass
/// the gitignore-excludes drop so the cwd the user is viewing stays an
/// always-current class even for gitignored entries (e.g. spyc's own
/// `.spyc-context-*` files); only gitignored *subtree* churn the user isn't
/// looking at is dropped.
fn is_cwd_level(path: &Path, listing_dir: &Path) -> bool {
    path == listing_dir || path.parent() == Some(listing_dir)
}

/// What decides whether a path is dropped, as the columns are now.
struct Judge {
    /// Each active column that is in a repo: its root, and its listing.
    columns: Vec<(PathBuf, PathBuf)>,
    /// The vertical split's previewed file, which stays even from a
    /// gitignored subtree, else its save never reaches the live reload.
    preview: Option<PathBuf>,
}

impl Judge {
    /// Whether the exclude files have a say in `path`. They have none in one
    /// outside every column's tree, nor in one at a listing's level.
    fn must_look(&self, path: &Path) -> bool {
        self.preview.as_deref() != Some(path)
            && (self.columns.iter())
                .any(|(_, listing)| path.starts_with(listing) && !is_cwd_level(path, listing))
    }

    /// Drop the ignored paths, and the events left with none. Fails open: with
    /// no repo or no matcher, everything stays. Each column's checker judges
    /// only paths under its own tree.
    ///
    /// Reads the exclude files, so off spyc's first thread.
    fn drop_ignored(&self, events: &mut Vec<Event>) {
        for (root, listing) in &self.columns {
            // Building a checker reopens the repo and SHA-1s the whole index.
            if events.is_empty() {
                return;
            }
            crate::git::excludes::with_checker(root, |is_excluded| {
                events.retain_mut(|ev| {
                    ev.paths.retain(|p| {
                        !p.starts_with(listing)
                            || is_cwd_level(p, listing)
                            || self.preview.as_deref() == Some(p.as_path())
                            || !is_excluded(p)
                    });
                    !ev.paths.is_empty()
                });
            });
        }
    }
}

impl App {
    /// Take the gitignored paths out of `pending`: those that need a look at
    /// the exclude files go to the worker, and what its last batch kept joins
    /// `pending`. With no worker (the test harness) they are judged here, as
    /// the status walk is made there.
    pub(crate) fn drop_gitignored_fs_events(&mut self, pending: &mut Vec<Event>) {
        if !self.state.git_worker_available {
            self.judge().drop_ignored(pending);
            return;
        }
        let held = &mut self.runtime.ignored_events;
        let landed = held.kept.drain();
        held.out &= landed.is_empty();
        // Runs every loop iteration, most of which carry no event.
        if pending.is_empty() && landed.is_empty() && held.waiting.is_empty() {
            return;
        }
        let judge = self.judge();
        let mut taken: Vec<Event> = landed.into_iter().flatten().collect();
        for mut ev in pending.drain(..) {
            // A commit's own files are never ignored, and are taken at once.
            let (look, take): (Vec<PathBuf>, Vec<PathBuf>) = std::mem::take(&mut ev.paths)
                .into_iter()
                .partition(|p| judge.must_look(p) && !self.is_gitdir_status_path(p));
            if !look.is_empty() {
                let mut ev = ev.clone();
                ev.paths = look;
                self.runtime.ignored_events.waiting.push(ev);
            }
            if !take.is_empty() {
                ev.paths = take;
                taken.push(ev);
            }
        }
        let held = &mut self.runtime.ignored_events;
        if held.waiting.len() > MAX_WAITING {
            taken.append(&mut held.waiting);
        }
        *pending = taken;
        if held.out || held.waiting.is_empty() {
            return;
        }
        held.out = true;
        let mut events = std::mem::take(&mut held.waiting);
        let unjudged = events.clone();
        let kept = held
            .kept
            .sender(self.runtime.pane_wake_tx.clone(), Wake::IgnoredEvents);
        spawn_worker(
            kept,
            move || {
                judge.drop_ignored(&mut events);
                events
            },
            move |_| unjudged,
        );
    }

    fn judge(&self) -> Judge {
        let columns = self.state.active_sides().filter_map(|side| {
            let column = self.state.col(side);
            let root = column.git_cache.current_repo_root.clone()?;
            Some((root, column.listing.dir.clone()))
        });
        Judge {
            columns: columns.collect(),
            preview: (self.view.project().right_pager.as_ref()).and_then(|v| v.source_path.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::Side;

    fn event(path: &Path) -> Event {
        Event::new(notify::EventKind::Any).add_path(path.to_path_buf())
    }

    fn paths(events: &[Event]) -> Vec<PathBuf> {
        events.iter().flat_map(|e| e.paths.clone()).collect()
    }

    /// The gitignore-excludes pre-filter keeps cwd-level paths (the dir itself
    /// or a direct child) so a gitignored file created/removed there still
    /// refreshes the listing; only deeper subtree paths fall to the exclude
    /// check.
    #[test]
    fn cwd_level_paths_bypass_the_excludes_drop() {
        let dir = Path::new("/repo");
        assert!(is_cwd_level(dir, dir), "the dir itself (macOS coalesce)");
        assert!(
            is_cwd_level(Path::new("/repo/.spyc-context-1.json"), dir),
            "direct child — kept even if gitignored"
        );
        assert!(
            !is_cwd_level(Path::new("/repo/target/debug/foo.o"), dir),
            "deep subtree path — subject to the exclude check"
        );
        assert!(
            !is_cwd_level(Path::new("/other/foo"), dir),
            "outside the listing dir"
        );
    }

    /// An app with its git worker, in a repository that ignores `target/`.
    fn in_a_repo(body: impl FnOnce(&mut App, &Path)) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let repo = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
            std::fs::create_dir(&repo).unwrap();
            gix::init(&repo).unwrap();
            std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
            let mut app = App::test_app(repo.clone());
            app.wire_git_worker();
            app.state.update_repo_root(Side::Left, &repo);
            body(&mut app, &repo);
        });
    }

    /// #2614: the loop builds no checker, which reads the exclude files. It
    /// takes at once what is kept whatever they say, and the rest once a
    /// worker has judged it.
    #[test]
    fn a_worker_judges_what_the_exclude_files_decide() {
        in_a_repo(|app, repo| {
            let [listed, commit, source, built] =
                ["a.txt", ".git/index", "src/main.rs", "target/debug/x.o"].map(|p| repo.join(p));
            // One event of two paths, as a rename is.
            let mut pending = vec![event(&built).add_path(listed.clone())];
            pending.extend([event(&commit), event(&source)]);
            crate::git::excludes::reset_checker_builds();
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [listed, commit], "taken at once");

            assert!(
                (app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)),
                "the worker answered nothing"
            );
            pending.clear();
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [source], "kept by the worker");
            assert_eq!(crate::git::excludes::checker_builds(), 0, "read here");
            assert!(!app.runtime.ignored_events.out, "the batch is over");
        });
    }

    /// While a batch is out, as one whose excludes file never answers stays,
    /// no other is asked for; what waits is judged after it, and is taken
    /// unjudged rather than held without end.
    #[test]
    fn one_batch_is_out_at_a_time_and_few_events_wait_behind_it() {
        in_a_repo(|app, repo| {
            let (source, built) = (repo.join("src/main.rs"), repo.join("target/x.o"));
            app.runtime.ignored_events.out = true;
            for _ in 0..MAX_WAITING {
                let mut pending = vec![event(&built)];
                app.drop_gitignored_fs_events(&mut pending);
                assert_eq!(paths(&pending), [] as [PathBuf; 0]);
            }
            assert_eq!(app.runtime.ignored_events.waiting.len(), MAX_WAITING);
            let mut pending = vec![event(&source)];
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(pending.len(), MAX_WAITING + 1, "taken unjudged");
            assert!(app.runtime.ignored_events.kept.is_empty(), "a second batch");

            let mut pending = vec![event(&built), event(&source)];
            app.drop_gitignored_fs_events(&mut pending);
            app.runtime.ignored_events.kept.land(Vec::new());
            app.drop_gitignored_fs_events(&mut pending);
            assert!(
                (app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)),
                "what waited is judged once the batch is back"
            );
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [source]);
        });
    }

    /// A build writes thousands of files while a batch is judged. None is taken
    /// unjudged, and the change of the user's among them is.
    #[test]
    fn a_builds_files_are_judged_however_many_wait() {
        in_a_repo(|app, repo| {
            app.runtime.ignored_events.out = true;
            let built = |n: usize| repo.join(format!("target/debug/deps/c{}/{n}.o", n % 300));
            for part in 0..24 {
                let mut pending: Vec<_> = (part * 500..(part + 1) * 500)
                    .map(|n| event(&built(n)))
                    .collect();
                pending.push(event(&repo.join("src/main.rs")));
                app.drop_gitignored_fs_events(&mut pending);
                assert_eq!(
                    pending.len(),
                    0,
                    "taken unjudged, with {part} parts waiting"
                );
            }
            let mut pending = Vec::new();
            app.runtime.ignored_events.kept.land(Vec::new());
            app.drop_gitignored_fs_events(&mut pending);
            assert!(
                (app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)),
                "the worker answered nothing"
            );
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [repo.join("src")], "a change unseen");
        });
    }
}
