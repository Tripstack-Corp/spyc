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
//! it keeps being taken on a later pass.
//!
//! While a batch is out, the paths behind it wait, each once however often it
//! changes. Past [`MAX_WAITING`] paths their folders wait in their place, as
//! high up as it takes: a build's thousands of files are then still judged,
//! as one ignored folder, and a change in any other is a refresh too many
//! rather than one unseen.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use notify::{Event, EventKind};

use crate::app::landing::{Landing, spawn_worker};
use crate::app::{App, Wake};

/// The most paths held behind a batch that is out.
const MAX_WAITING: usize = 4096;

/// How far apart batches start. A checker costs one path what it costs
/// thousands, and a build would have one built the moment the last was done.
const APART: Duration = Duration::from_millis(100);

/// The paths a worker is judging, and those waiting for the next.
#[derive(Default)]
pub struct IgnoredEvents {
    /// By how each is to be judged: a column may move while a batch is out.
    waiting: Vec<(Judge, Waiting)>,
    /// A batch is with a worker.
    out: bool,
    /// When the next batch may start.
    next: Option<Instant>,
    /// What a batch kept.
    kept: Landing<Kept>,
    /// A test's word that the next batch's worker panics.
    #[cfg(test)]
    panics: bool,
}

impl IgnoredEvents {
    /// When a batch sent `now` starts, [`APART`] from the one before.
    fn start(&mut self, now: Instant) -> Instant {
        let at = self.next.map_or(now, |next| next.max(now));
        self.next = Some(at + APART);
        at
    }
}

/// What a batch kept: paths, each with what happened to it, and folders
/// something changed in.
#[derive(Default)]
struct Kept {
    paths: Vec<(PathBuf, EventKind)>,
    folders: Vec<PathBuf>,
}

/// The paths to judge, and the folders that stand for more of them.
#[derive(Default)]
struct Waiting {
    paths: HashMap<PathBuf, EventKind>,
    folders: HashSet<PathBuf>,
}

impl Waiting {
    fn add(&mut self, path: PathBuf, kind: EventKind, judge: &Judge) {
        // A folder above a listing doesn't stand for what is in the listing.
        for up in path.ancestors().skip(1) {
            if self.folders.is_empty() {
                break;
            }
            if self.folders.contains(up) {
                return;
            }
            if judge.columns.iter().any(|(_, listing)| listing == up) {
                break;
            }
        }
        // An arrival isn't lost to what happened to the path after it.
        let was = self.paths.entry(path).or_insert(kind);
        if !super::is_arrival(*was) {
            *was = kind;
        }
        if self.paths.len() > MAX_WAITING {
            self.fold(judge);
        }
    }

    /// Put each path's folder in its place, then the folders above those while
    /// there are still many, but never a listing or what is above one.
    fn fold(&mut self, judge: &Judge) {
        let paths = std::mem::take(&mut self.paths);
        let parents = paths.keys().filter_map(|path| path.parent());
        self.folders.extend(parents.map(Path::to_path_buf));
        let mut higher = true;
        while higher && self.folders.len() > MAX_WAITING / 2 {
            higher = false;
            self.folders = std::mem::take(&mut self.folders)
                .into_iter()
                .map(|folder| match folder.parent() {
                    Some(up) if judge.may_wait(up) => {
                        higher = true;
                        up.to_path_buf()
                    }
                    _ => folder,
                })
                .collect();
        }
    }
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

/// What decides whether a path is dropped, as the columns were when it came.
#[derive(Clone, PartialEq, Eq)]
struct Judge {
    /// Each active column that is in a repo: its root, and its listing.
    columns: Vec<(PathBuf, PathBuf)>,
    /// The vertical split's previewed file, which stays even from a
    /// gitignored subtree, else its save never reaches the live reload.
    preview: Option<PathBuf>,
}

impl Judge {
    /// Whether the exclude files have a say in `path`. They have none in one
    /// outside every column's tree, nor in one at any listing's level: a folder
    /// one column shows may be deep in the other's, and ignored there.
    fn must_look(&self, path: &Path) -> bool {
        let mut listings = self.columns.iter().map(|(_, listing)| listing);
        self.preview.as_deref() != Some(path)
            && !listings.clone().any(|listing| is_cwd_level(path, listing))
            && listings.any(|listing| path.starts_with(listing))
    }

    /// The repository whose exclude files decide on `path`: of those shown in
    /// the columns above it, the innermost. A worktree in an ignored folder of
    /// another repository has files of its own, and so has a submodule.
    fn root_of(&self, path: &Path) -> Option<&Path> {
        let above = (self.columns.iter()).filter(|(_, listing)| path.starts_with(listing));
        let roots = above.map(|(root, _)| root.as_path());
        roots.max_by_key(|root| root.components().count())
    }

    /// Whether `dir` may wait in place of what is in it: below a listing, and
    /// neither one nor above one, whose column would miss the change.
    fn may_wait(&self, dir: &Path) -> bool {
        let mut listings = self.columns.iter().map(|(_, listing)| listing);
        listings.clone().any(|listing| dir.starts_with(listing))
            && !listings.any(|listing| listing.starts_with(dir))
    }

    /// What of `waiting` isn't ignored. Fails open: with no matcher,
    /// everything stays. One checker judges each path ([`Self::root_of`]).
    ///
    /// Reads the exclude files, so off spyc's first thread.
    fn keep(&self, waiting: Waiting, kept: &mut Kept) {
        let mut paths: Vec<_> = waiting.paths.into_iter().collect();
        let mut folders: Vec<_> = waiting.folders.into_iter().collect();
        // A folder's paths side by side, so one look at it serves them all.
        paths.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        folders.sort_unstable();
        let is_listing = |dir: &Path| self.columns.iter().any(|(_, listing)| listing == dir);
        let mut roots: Vec<_> = self.columns.iter().map(|(root, _)| root).collect();
        roots.dedup();
        for root in roots {
            let its = |path: &Path| self.root_of(path) == Some(root.as_path());
            // Building a checker reopens the repo and SHA-1s the whole index.
            if !paths.iter().any(|(path, _)| its(path)) && !folders.iter().any(|dir| its(dir)) {
                continue;
            }
            crate::git::excludes::with_checker(root, |is_excluded| {
                let mut ignored_folder: Option<PathBuf> = None;
                let mut is_ignored = |path: &Path| {
                    if (ignored_folder.as_ref()).is_some_and(|dir| path.starts_with(dir)) {
                        return true;
                    }
                    if !is_excluded(path) {
                        return false;
                    }
                    for up in path.ancestors().skip(1) {
                        if is_listing(up) || !is_excluded(up) {
                            break;
                        }
                        ignored_folder = Some(up.to_path_buf());
                    }
                    true
                };
                // Those that need no look never got here ([`Self::must_look`]).
                paths.retain(|(path, _)| !its(path) || !is_ignored(path));
                folders.retain(|dir| !its(dir) || is_listing(dir) || !is_ignored(dir));
            });
        }
        kept.paths.append(&mut paths);
        kept.folders.append(&mut folders);
    }
}

fn judge_all(batch: Vec<(Judge, Waiting)>) -> Kept {
    let mut kept = Kept::default();
    for (judge, waiting) in batch {
        judge.keep(waiting, &mut kept);
    }
    kept
}

impl App {
    /// Take the gitignored paths out of `pending`: those that need a look at
    /// the exclude files go to the worker, and what its last batch kept joins
    /// `pending`. With no worker (the test harness) they are judged here, as
    /// the status walk is made there.
    pub(crate) fn drop_gitignored_fs_events(&mut self, pending: &mut Vec<Event>) {
        let landed = self.runtime.ignored_events.kept.drain();
        self.runtime.ignored_events.out &= landed.is_empty();
        // Runs every loop iteration, most of which carry no event.
        if pending.is_empty() && landed.is_empty() && self.runtime.ignored_events.waiting.is_empty()
        {
            return;
        }
        let mut taken = Vec::new();
        for kept in landed {
            self.take_kept(kept, &mut taken);
        }
        let judge = self.judge();
        let mut waiting = std::mem::take(&mut self.runtime.ignored_events.waiting);
        let alike = waiting.iter().position(|(other, _)| *other == judge);
        let at = alike.unwrap_or(waiting.len());
        for mut ev in pending.drain(..) {
            // A commit's own files are never ignored, and are taken at once.
            let (look, take): (Vec<PathBuf>, Vec<PathBuf>) = std::mem::take(&mut ev.paths)
                .into_iter()
                .partition(|p| judge.must_look(p) && !self.is_gitdir_status_path(p));
            for path in look {
                if at == waiting.len() {
                    waiting.push((judge.clone(), Waiting::default()));
                }
                waiting[at].1.add(path, ev.kind, &judge);
            }
            if !take.is_empty() {
                ev.paths = take;
                taken.push(ev);
            }
        }
        *pending = taken;
        if !self.state.git_worker_available {
            self.take_kept(judge_all(waiting), pending);
        } else if self.runtime.ignored_events.out || waiting.is_empty() {
            self.runtime.ignored_events.waiting = waiting;
        } else {
            self.send_to_a_worker(waiting);
        }
    }

    fn send_to_a_worker(&mut self, batch: Vec<(Judge, Waiting)>) {
        let held = &mut self.runtime.ignored_events;
        held.out = true;
        let at = held.start(Instant::now());
        let kept = (held.kept).sender(self.runtime.pane_wake_tx.clone(), Wake::IgnoredEvents);
        // What a worker that panics lands: that each listing changed.
        let listings = (batch.iter().flat_map(|(judge, _)| &judge.columns))
            .map(|(_, listing)| listing.clone())
            .collect();
        #[cfg(test)]
        let panics = std::mem::take(&mut held.panics);
        spawn_worker(
            kept,
            move || {
                #[cfg(test)]
                assert!(!panics, "a test asked for it");
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                judge_all(batch)
            },
            move |_| Kept {
                paths: Vec::new(),
                folders: listings,
            },
        );
    }

    /// Put what a batch kept in `taken`. A folder stands for the config files
    /// in it too, which only their own paths reload.
    fn take_kept(&self, kept: Kept, taken: &mut Vec<Event>) {
        let event = |path, kind| Event::new(kind).add_path(path);
        taken.extend(kept.paths.into_iter().map(|(path, kind)| event(path, kind)));
        if kept.folders.is_empty() {
            return;
        }
        let mut configs = self.candidate_config_paths();
        configs.retain(|file| kept.folders.iter().any(|dir| file.starts_with(dir)));
        let changed = kept.folders.into_iter().chain(configs);
        taken.extend(changed.map(|path| event(path, EventKind::Any)));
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
    use crate::app::Message;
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

    /// A file ignored by its own name says nothing of the folder it is in: the
    /// user's edit beside a build's file counts.
    #[test]
    fn a_change_beside_an_ignored_file_is_kept() {
        in_a_repo(|app, repo| {
            std::fs::write(repo.join(".gitignore"), "*.o\n").unwrap();
            let [built, source] = ["src/deep/a.o", "src/deep/main.rs"].map(|p| repo.join(p));
            let mut pending = vec![event(&built), event(&source)];
            app.drop_gitignored_fs_events(&mut pending);
            assert!(
                (app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)),
                "the worker answered nothing"
            );
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [source]);
        });
    }

    /// What a batch kept is taken at once, not when something else next wakes
    /// the loop.
    #[test]
    fn a_batch_that_lands_wakes_the_loop() {
        in_a_repo(|app, repo| {
            let (tx, rx) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(tx);
            let mut pending = vec![event(&repo.join("src/main.rs"))];
            app.drop_gitignored_fs_events(&mut pending);
            assert!(
                (app.runtime.ignored_events.kept).wait(Duration::from_secs(60)),
                "the worker answered nothing"
            );
            // The wake follows what landed; the worker lets go of the channel.
            app.runtime.pane_wake_tx = None;
            let woke = |m| matches!(m, Message::Wake(Wake::IgnoredEvents));
            assert!(rx.iter().any(woke), "the loop sleeps on");
        });
    }

    /// While a batch is out, as one whose excludes file never answers stays,
    /// no other is asked for, and what waits is judged after it.
    #[test]
    fn one_batch_is_out_at_a_time() {
        in_a_repo(|app, repo| {
            let (source, built) = (repo.join("src/main.rs"), repo.join("target/x.o"));
            app.runtime.ignored_events.out = true;
            let mut pending = vec![event(&built), event(&source), event(&built)];
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [] as [PathBuf; 0]);
            assert!(app.runtime.ignored_events.kept.is_empty(), "a second batch");
            assert_eq!(app.runtime.ignored_events.waiting[0].1.paths.len(), 2);

            app.runtime.ignored_events.kept.land(Kept::default());
            app.drop_gitignored_fs_events(&mut pending);
            assert!(
                (app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)),
                "what waited is judged once the batch is back"
            );
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [source]);
        });
    }

    /// A checker costs a batch of one path what it costs one of thousands, so
    /// under a build they don't follow one another at once. A change after a
    /// quiet moment is judged at once.
    #[test]
    fn batches_start_apart() {
        in_a_repo(|app, repo| {
            let mut pending = vec![event(&repo.join("src/main.rs"))];
            app.drop_gitignored_fs_events(&mut pending);
            let held = &mut app.runtime.ignored_events;
            assert!(held.kept.wait(Duration::from_secs(60)), "no answer");
            let next = held.next.expect("a batch went out");
            let quiet = next + APART;
            assert_eq!(held.start(quiet), quiet);
            assert_eq!(held.start(quiet), quiet + APART);

            app.drop_gitignored_fs_events(&mut Vec::new());
            app.runtime.ignored_events.next = Some(next + Duration::from_secs(3600));
            pending = vec![event(&repo.join("src/main.rs"))];
            app.drop_gitignored_fs_events(&mut pending);
            assert!(app.runtime.ignored_events.out, "not sent");
            let early = Duration::from_millis(300);
            assert!(!app.runtime.ignored_events.kept.wait(early), "judged early");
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
            app.runtime.ignored_events.kept.land(Kept::default());
            app.drop_gitignored_fs_events(&mut pending);
            assert!(
                (app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)),
                "the worker answered nothing"
            );
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [repo.join("src")], "a change unseen");
        });
    }

    /// However many folders a build makes, few wait, and none as high as a
    /// listing, which would hide what else is in it.
    #[test]
    fn what_waits_is_bounded_and_never_a_listing() {
        let judge = Judge {
            columns: vec![("/r".into(), "/r".into()), ("/r".into(), "/r/a/b".into())],
            preview: None,
        };
        let mut waiting = Waiting::default();
        for n in 0..5 * MAX_WAITING {
            for path in [
                format!("/r/target/{n}/x/y.o"),
                format!("/r/a/b/c{}/{n}", n % 3),
            ] {
                waiting.add(path.into(), EventKind::Any, &judge);
            }
            assert!(waiting.paths.len() <= MAX_WAITING);
            assert!(waiting.folders.len() <= MAX_WAITING, "{n}");
        }
        assert!(waiting.folders.contains(Path::new("/r/target")));
        // The listings themselves, and what is above one.
        for high in ["/r/a/b", "/r/a", "/r", "/"] {
            assert!(!waiting.folders.contains(Path::new(high)), "{high}");
        }
    }

    /// Column `a`'s crowded folder doesn't hide what changes in `b`, below it.
    #[test]
    fn a_folder_that_waits_hides_no_listing_below_it() {
        let judge = Judge {
            columns: vec![("/r".into(), "/r".into()), ("/r".into(), "/r/a/b".into())],
            preview: None,
        };
        let mut waiting = Waiting::default();
        for n in 0..=MAX_WAITING {
            waiting.add(format!("/r/a/{n}").into(), EventKind::Any, &judge);
        }
        assert!(waiting.folders.contains(Path::new("/r/a")));
        waiting.add("/r/a/b/c/d".into(), EventKind::Any, &judge);
        assert!(waiting.paths.contains_key(Path::new("/r/a/b/c/d")));
    }

    /// `b` shows a worktree in a folder that `a`'s repository ignores. What its
    /// own exclude files say of a file deep in it holds, whichever column each
    /// is in.
    #[test]
    fn a_repository_in_an_ignored_folder_judges_its_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = std::fs::canonicalize(tmp.path()).unwrap().join("outer");
        let inner = outer.join("target/inner");
        std::fs::create_dir_all(&inner).unwrap();
        for (repo, ignored) in [(&outer, "target/\n"), (&inner, "built/\n")] {
            gix::init(repo).unwrap();
            std::fs::write(repo.join(".gitignore"), ignored).unwrap();
        }
        let mut columns = [(outer.clone(), outer.clone()), (inner.clone(), inner)];
        let [source, built, elsewhere] = [
            "target/inner/src/deep/main.rs",
            "target/inner/built/deep/x.o",
            "target/debug/deep/x.o",
        ]
        .map(|path| outer.join(path));
        for _ in 0..2 {
            let judge = Judge {
                columns: columns.to_vec(),
                preview: None,
            };
            let mut waiting = Waiting::default();
            for path in [&source, &built, &elsewhere] {
                assert!(judge.must_look(path), "premise");
                waiting.add(path.clone(), EventKind::Any, &judge);
            }
            let kept = judge_all(vec![(judge, waiting)]);
            assert_eq!(kept.paths, [(source.clone(), EventKind::Any)]);
            columns.reverse();
        }
    }

    /// The projects' directory being made is told from a change in it.
    #[test]
    fn a_path_made_then_changed_still_arrives() {
        let judge = Judge {
            columns: vec![("/r".into(), "/r".into())],
            preview: None,
        };
        let made = EventKind::Create(notify::event::CreateKind::Any);
        for kinds in [[made, EventKind::Any], [EventKind::Any, made]] {
            let mut waiting = Waiting::default();
            for kind in kinds {
                waiting.add("/r/a/b".into(), kind, &judge);
            }
            assert_eq!(waiting.paths[Path::new("/r/a/b")], made);
        }
    }

    /// What waited is judged as the column stood when it came.
    #[test]
    fn a_build_that_waited_is_judged_after_the_column_has_moved() {
        in_a_repo(|app, repo| {
            std::fs::create_dir(repo.join("src")).unwrap();
            app.runtime.ignored_events.out = true;
            let mut pending = vec![event(&repo.join("target/debug/x.o"))];
            app.drop_gitignored_fs_events(&mut pending);
            app.state.chdir(&repo.join("src")).unwrap();
            app.runtime.ignored_events.kept.land(Kept::default());
            app.drop_gitignored_fs_events(&mut pending);
            assert!((app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)));
            app.drop_gitignored_fs_events(&mut pending);
            assert_eq!(paths(&pending), [] as [PathBuf; 0]);
        });
    }

    /// A kept folder stands for a config file in it, which is reloaded by its
    /// own path.
    #[test]
    fn a_kept_folder_brings_the_config_file_in_it() {
        in_a_repo(|app, repo| {
            app.runtime.ignored_events.kept.land(Kept {
                paths: Vec::new(),
                folders: vec![repo.to_path_buf()],
            });
            let mut pending = Vec::new();
            app.drop_gitignored_fs_events(&mut pending);
            let config = repo.join(".spycrc.toml");
            assert!(paths(&pending).contains(&config), "{:?}", paths(&pending));
        });
    }

    /// A worker that panics loses no change: the listing counts as changed, and
    /// the next batch goes out.
    #[test]
    fn a_worker_that_panics_says_the_listing_changed() {
        in_a_repo(|app, repo| {
            app.runtime.ignored_events.panics = true;
            let mut pending = vec![event(&repo.join("src/main.rs"))];
            app.drop_gitignored_fs_events(&mut pending);
            assert!((app.runtime.ignored_events.kept).wait(std::time::Duration::from_secs(60)));
            app.drop_gitignored_fs_events(&mut pending);
            assert!(paths(&pending).contains(&repo.to_path_buf()));
            assert!(!app.runtime.ignored_events.out, "no batch goes out again");
        });
    }
}
