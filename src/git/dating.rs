//! Dating many worktrees ([`super::last_updated`]) without waiting for any:
//! the trees of a list are walked by a few threads, and each time is said as
//! it is known.
//!
//! No system call says that a disk won't answer, so a walk that has come to
//! nothing new for [`QUIET`] gives up its place, not its thread: another
//! begins beside it. The clock decides only that. A walk's time is said
//! whenever it ends, however late.
//!
//! Each repository has a share of its own, [`AT_ONCE`] and [`MOST`], over
//! every list of it one [`Dating`] was given, so a silent disk under one keeps
//! no other waiting. Within it the trees of one folder are likely on one disk, so
//! a folder may hold no more than [`BESIDE`], and once a walk is quiet the folder
//! with the fewest walks goes first.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::last_updated::last_updated_while;

/// How many trees of a repository are walked at once while each walk goes on.
const AT_ONCE: usize = 4;

/// The most threads that walk the trees of one repository, those a silent disk
/// holds included.
const MOST: usize = 32;

/// The most of them in one folder.
pub const BESIDE: usize = 8;

/// How long a walk comes to nothing new before another may begin beside it.
const QUIET: Duration = Duration::from_millis(500);

/// A worktree to date.
#[derive(Clone)]
pub struct Tree {
    pub path: PathBuf,
    /// Its own git dir, read with it, which it is known by: git may have two
    /// records of one folder.
    pub git_dir: PathBuf,
}

/// What a list being dated is told, from the threads that walk.
pub enum Said {
    /// When the tree of this git dir was last updated, as
    /// [`super::last_updated::last_updated`] has it.
    Updated(PathBuf, Option<SystemTime>),
    /// The walk of the tree of this git dir stopped, and nothing is known.
    Stopped(PathBuf),
    /// Every tree is dated, or waits on a disk that doesn't answer.
    Settled,
}

/// The walks of every list given to [`Self::start`].
#[derive(Default)]
pub struct Dating(Arc<Shared>);

/// A list's hold on its walks: dropped, they end, and it is told no more.
pub struct Wanted {
    list: Arc<List>,
    shared: Arc<Shared>,
}

impl Drop for Wanted {
    fn drop(&mut self) {
        self.list.wanted.store(false, Ordering::Relaxed);
        self.shared.changed.notify_all();
    }
}

struct List {
    /// The repository of its trees, which shares the threads that walk them.
    repo: PathBuf,
    wanted: AtomicBool,
    say: Box<dyn Fn(Said) + Send + Sync>,
}

impl List {
    fn is_wanted(&self) -> bool {
        self.wanted.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// A walk ended, or a list came or went.
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct State {
    /// The trees no walk has begun, the next first.
    queue: VecDeque<(Tree, Arc<List>)>,
    /// The walks that haven't ended, one to a path.
    walks: Vec<Walk>,
    /// The lists yet to be told [`Said::Settled`].
    unsettled: Vec<Arc<List>>,
    /// Whether a thread runs [`manage`].
    managed: bool,
}

struct Walk {
    path: PathBuf,
    list: Arc<List>,
    /// How many files and directories it has come to.
    seen: Arc<AtomicUsize>,
    /// `seen` at the last look; `None` before the first, which finds no walk
    /// quiet.
    had_seen: Option<usize>,
    quiet: bool,
}

impl State {
    /// The walks of `repo`'s trees, those of a list since closed included.
    fn of<'a>(&'a self, repo: &'a Path) -> impl Iterator<Item = &'a Walk> {
        self.walks.iter().filter(move |walk| walk.list.repo == repo)
    }

    /// How many walks of `repo`'s trees go on finding files.
    fn going(&self, repo: &Path) -> usize {
        self.of(repo).filter(|walk| !walk.quiet).count()
    }

    fn any_going(&self) -> bool {
        self.walks.iter().any(|walk| !walk.quiet)
    }

    /// How many walks of `repo`'s trees are in the folder `tree` is in.
    fn beside(&self, tree: &Tree, repo: &Path) -> usize {
        let beside = |walk: &&Walk| walk.path.parent() == tree.path.parent();
        self.of(repo).filter(beside).count()
    }

    /// Whether `tree` of `repo` may be walked now.
    fn has_room(&self, tree: &Tree, repo: &Path) -> bool {
        self.going(repo) < AT_ONCE
            && self.of(repo).count() < MOST
            && self.beside(tree, repo) < BESIDE
    }

    /// How many walks to let go before `tree` of `repo`: those in its folder,
    /// once any in `repo` is quiet.
    fn after(&self, tree: &Tree, repo: &Path) -> usize {
        if self.of(repo).any(|walk| walk.quiet) {
            self.beside(tree, repo)
        } else {
            0
        }
    }

    /// The tree to walk next, if one may be now.
    fn next(&mut self) -> Option<(Tree, Arc<List>)> {
        self.queue.retain(|(_, list)| list.is_wanted());
        let free = |tree: &Tree| self.walks.iter().all(|walk| walk.path != tree.path);
        let may = self.queue.iter().enumerate();
        let may = may.filter(|(_, (tree, list))| self.has_room(tree, &list.repo) && free(tree));
        let (at, _) = may.min_by_key(|(_, (tree, list))| self.after(tree, &list.repo))?;
        self.queue.remove(at)
    }

    /// Note which walks have come to nothing new since the last look.
    fn look(&mut self) {
        for walk in &mut self.walks {
            let seen = walk.seen.load(Ordering::Relaxed);
            walk.quiet = walk.had_seen == Some(seen);
            walk.had_seen = Some(seen);
        }
    }

    /// Take the lists to tell [`Said::Settled`]: those with no walk that goes
    /// on, and no tree that one going on may yet make room for.
    fn take_settled(&mut self) -> Vec<Arc<List>> {
        let (walks, queue) = (&self.walks, &self.queue);
        let settled = self.unsettled.extract_if(.., |list| {
            let mut going = walks.iter().filter(|walk| !walk.quiet);
            let walked = going.clone().any(|walk| Arc::ptr_eq(&walk.list, list));
            let queued = going.any(|walk| walk.list.repo == list.repo)
                && queue.iter().any(|(_, of)| Arc::ptr_eq(of, list));
            !walked && !queued
        });
        settled.filter(|list| list.is_wanted()).collect()
    }
}

impl Dating {
    /// Date `trees`, all of the repository `repo`, in that order, telling `say`
    /// each time from the threads that walk, until what this returns is dropped. The error is why no
    /// thread could be had.
    pub fn start(
        &self,
        repo: PathBuf,
        trees: Vec<Tree>,
        say: impl Fn(Said) + Send + Sync + 'static,
    ) -> std::io::Result<Wanted> {
        let list = Arc::new(List {
            repo,
            wanted: AtomicBool::new(true),
            say: Box::new(say),
        });
        let wanted = Wanted {
            list: Arc::clone(&list),
            shared: Arc::clone(&self.0),
        };
        let mut state = self.0.lock();
        let trees = trees.into_iter().map(|tree| (tree, Arc::clone(&list)));
        state.queue.extend(trees);
        state.unsettled.push(list);
        if !state.managed {
            let shared = Arc::clone(&self.0);
            crate::threads::refusable(std::thread::Builder::new())
                .spawn(move || manage(&shared))?;
            state.managed = true;
        }
        drop(state);
        self.0.changed.notify_all();
        Ok(wanted)
    }
}

/// Begin the walks as there is room for them, until none waits and none goes
/// on.
fn manage(shared: &Arc<Shared>) {
    let mut look_at = Instant::now() + QUIET;
    let mut state = shared.lock();
    loop {
        while let Some((tree, list)) = state.next() {
            state = begin(shared, state, tree, list);
        }
        let settled = state.take_settled();
        if !settled.is_empty() {
            drop(state);
            for list in settled {
                (list.say)(Said::Settled);
            }
            state = shared.lock();
            continue;
        }
        if state.any_going() {
            let left = look_at.saturating_duration_since(Instant::now());
            let waited = shared.changed.wait_timeout(state, left);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
            if Instant::now() >= look_at {
                state.look();
                look_at = Instant::now() + QUIET;
            }
        } else if state.queue.is_empty() {
            state.managed = false;
            return;
        } else {
            let waited = shared.changed.wait(state);
            state = waited.unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Walk `tree` on a thread of its own, or on this one with none to be had.
fn begin<'a>(
    shared: &'a Arc<Shared>,
    mut state: MutexGuard<'a, State>,
    tree: Tree,
    list: Arc<List>,
) -> MutexGuard<'a, State> {
    let seen = Arc::new(AtomicUsize::new(0));
    state.walks.push(Walk {
        path: tree.path.clone(),
        list: Arc::clone(&list),
        seen: Arc::clone(&seen),
        had_seen: None,
        quiet: false,
    });
    drop(state);
    let started = crate::threads::refusable(std::thread::Builder::new()).spawn({
        let (shared, tree) = (Arc::clone(shared), tree.clone());
        let (list, seen) = (Arc::clone(&list), Arc::clone(&seen));
        move || walk(&shared, &tree, &list, &seen)
    });
    if started.is_err() {
        walk(shared, &tree, &list, &seen);
    }
    shared.lock()
}

/// Date `tree` for `list`, counting in `seen` what the walk comes to.
fn walk(shared: &Shared, tree: &Tree, list: &List, seen: &AtomicUsize) {
    let mut walking = Walking {
        shared,
        tree,
        list,
        done: false,
    };
    let updated = last_updated_while(&tree.path, Some(&tree.git_dir), || {
        seen.fetch_add(1, Ordering::Relaxed);
        list.is_wanted()
    });
    walking.done = true;
    if list.is_wanted() {
        (list.say)(Said::Updated(tree.git_dir.clone(), updated));
    }
}

/// A walk's entry in [`State::walks`], gone when this is, a panic included.
struct Walking<'a> {
    shared: &'a Shared,
    tree: &'a Tree,
    list: &'a List,
    done: bool,
}

impl Drop for Walking<'_> {
    fn drop(&mut self) {
        if !self.done && self.list.is_wanted() {
            (self.list.say)(Said::Stopped(self.tree.git_dir.clone()));
        }
        let mut state = self.shared.lock();
        state.walks.retain(|walk| walk.path != self.tree.path);
        drop(state);
        self.shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// `n` trees of one file each, in `root`.
    fn trees(root: &Path, n: usize) -> Vec<Tree> {
        (0..n)
            .map(|i| {
                let path = root.join(format!("t{i}"));
                std::fs::create_dir(&path).unwrap();
                std::fs::write(path.join("f"), "").unwrap();
                let git_dir = path.join(".git");
                Tree { path, git_dir }
            })
            .collect()
    }

    /// A hundred trees are each told of once, then that the list is settled,
    /// by a few threads however many the trees, and none is left at the end.
    #[test]
    fn a_hundred_trees_are_dated_by_a_few_threads() {
        let tmp = tempfile::tempdir().unwrap();
        let dating = Dating::default();
        let (tx, rx) = mpsc::channel();
        let shared = Arc::clone(&dating.0);
        let most = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&most);
        let wanted = dating
            .start("repo".into(), trees(tmp.path(), 100), move |said| {
                seen.fetch_max(shared.lock().walks.len(), Ordering::Relaxed);
                let _ = tx.send(said);
            })
            .unwrap();
        let mut dated = std::collections::HashSet::new();
        loop {
            match rx.recv().unwrap() {
                Said::Updated(path, at) => {
                    assert!(at.is_some());
                    assert!(dated.insert(path), "a tree told of twice");
                }
                Said::Stopped(path) => panic!("{} stopped", path.display()),
                // A stall of the whole machine settles it early.
                Said::Settled if dated.len() < 100 => {}
                Said::Settled => break,
            }
            if dated.len() == 100 {
                break;
            }
        }
        let most = most.load(Ordering::Relaxed);
        assert!((1..=MOST).contains(&most), "{most} walks at once");
        crate::patience::until("the threads to end", Duration::from_millis(5), || {
            let state = dating.0.lock();
            !state.managed && state.walks.is_empty()
        });
        drop(wanted);
    }

    /// A walk of the tree at `path`, for a list of `repo`.
    fn walk_of(repo: &str, path: &str, quiet: bool) -> Walk {
        Walk {
            path: path.into(),
            list: list_of(repo),
            seen: Arc::default(),
            had_seen: None,
            quiet,
        }
    }

    fn list_of(repo: &str) -> Arc<List> {
        Arc::new(List {
            repo: repo.into(),
            wanted: AtomicBool::new(true),
            say: Box::new(|_| ()),
        })
    }

    /// The path of the tree walked next, with `walks` under way and `queue`
    /// waiting, each `(repository, path)`.
    fn next_of(walks: Vec<Walk>, queue: &[(&str, &str)]) -> Option<PathBuf> {
        let tree = |path: &str| Tree {
            path: path.into(),
            git_dir: PathBuf::from(path).join(".git"),
        };
        let queue = queue.iter().map(|(repo, path)| (tree(path), list_of(repo)));
        let mut state = State {
            queue: queue.collect(),
            walks,
            ..State::default()
        };
        state.next().map(|(tree, _)| tree.path)
    }

    /// A repository with all its threads held keeps none of another's waiting,
    /// and one whose walks go on takes no more than its own.
    #[test]
    fn each_repository_has_a_share_of_its_own() {
        let held = || (0..MOST).map(|i| walk_of("a", &format!("/a{i}/t"), true));
        assert_eq!(next_of(held().collect(), &[("a", "/x/t")]), None);
        let queue = [("a", "/x/t"), ("b", "/b/t")];
        assert_eq!(next_of(held().collect(), &queue), Some("/b/t".into()));
        let busy = (0..AT_ONCE).map(|i| walk_of("a", &format!("/a/{i}"), false));
        assert_eq!(next_of(busy.collect(), &queue), Some("/b/t".into()));
    }

    /// A silent folder takes its own share of its repository's threads, and
    /// leaves the rest to the others.
    #[test]
    fn each_folder_has_a_share_of_its_repositorys() {
        let held = || (0..BESIDE).map(|i| walk_of("a", &format!("/a/{i}"), true));
        assert_eq!(next_of(held().collect(), &[("a", "/a/t")]), None);
        let queue = [("a", "/a/t"), ("a", "/x/t")];
        assert_eq!(next_of(held().collect(), &queue), Some("/x/t".into()));
    }

    /// From the top while each walk goes on. Once one is quiet the folder with
    /// the fewest walks is next, those not yet quiet counted.
    #[test]
    fn a_folder_beside_a_quiet_walk_comes_last() {
        let queue = [("a", "/a/2"), ("a", "/b/2"), ("a", "/c/1")];
        let going = vec![walk_of("a", "/a/1", false)];
        assert_eq!(next_of(going, &queue), Some("/a/2".into()));
        let one_quiet = vec![walk_of("a", "/a/1", true), walk_of("a", "/b/1", false)];
        assert_eq!(next_of(one_quiet, &queue), Some("/c/1".into()));
    }

    /// A walk that panics is told as stopped, and leaves its place.
    #[test]
    fn a_walk_cut_short_is_told_as_stopped() {
        let (tx, rx) = mpsc::channel();
        let shared = Shared::default();
        let list = Arc::new(List {
            repo: "/r".into(),
            wanted: AtomicBool::new(true),
            say: Box::new(move |said| tx.send(said).unwrap()),
        });
        let tree = Tree {
            path: "/t".into(),
            git_dir: "/t/.git".into(),
        };
        shared.lock().walks.push(Walk {
            path: tree.path.clone(),
            list: Arc::clone(&list),
            seen: Arc::default(),
            had_seen: None,
            quiet: false,
        });
        drop(Walking {
            shared: &shared,
            tree: &tree,
            list: &list,
            done: false,
        });
        assert!(matches!(rx.recv().unwrap(), Said::Stopped(of) if of == tree.git_dir));
        assert!(shared.lock().walks.is_empty());
    }
}
