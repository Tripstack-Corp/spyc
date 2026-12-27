//! The looks at a repository's own files: whether its worktree is locked, the
//! poll's freshness key ([`crate::git::status::poll_key`]) and the branch. A disk
//! that doesn't answer holds whoever looks, so with a git worker there a look
//! is made on a thread of its own (`app::git_look`), and the Model asks for it
//! here and takes what it found. With none (a test), it is made in place.
//!
//! A repository has one look out at a time, whichever columns show it, so a
//! lost disk holds one thread. What happens during a look asks for one more
//! after it. A look that finds what the columns show says nothing, and so
//! wakes nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Instant, SystemTime};

use super::git::{HeadBranch, RepoPlace, read_head_branch};
use super::{AppState, GitWorkerRequest, Side};

/// Where a repository's look stands, between the loop and the look's thread.
const OVER: u8 = 0;
const OUT: u8 = 1;
/// Out, and something has happened since that it may have missed.
const WANTED_AGAIN: u8 = 2;

/// Each repository's look, and those asked for that no thread has yet.
#[derive(Debug, Default)]
pub struct GitLooks {
    out: HashMap<PathBuf, Arc<AtomicU8>>,
    pending: Vec<GitLookRequest>,
}

impl GitLooks {
    /// The next look at `root`, unless one is out, which is then followed by
    /// another when `after_it`.
    fn begin(&mut self, root: &Path, after_it: bool) -> Option<Turn> {
        self.out.retain(|_, at| at.load(Ordering::Acquire) != OVER);
        if let Some(at) = self.out.get(root) {
            let now = if after_it {
                at.compare_exchange(OUT, WANTED_AGAIN, Ordering::AcqRel, Ordering::Acquire)
                    .unwrap_or_else(|now| now)
            } else {
                at.load(Ordering::Acquire)
            };
            if now != OVER {
                return None;
            }
        }
        let at = Arc::new(AtomicU8::new(OUT));
        self.out.insert(root.to_path_buf(), Arc::clone(&at));
        Some(Turn(at))
    }

    /// Whether `root`'s look has yet to end.
    fn is_out(&self, root: &Path) -> bool {
        let at = self.out.get(root);
        at.is_some_and(|at| at.load(Ordering::Acquire) != OVER)
    }

    /// The looks asked for since the last call, each for a thread to make.
    pub fn take(&mut self) -> Vec<GitLookRequest> {
        std::mem::take(&mut self.pending)
    }
}

/// A repository's one look, over once this drops, a panic's unwind included.
#[derive(Debug)]
struct Turn(Arc<AtomicU8>);

impl Turn {
    /// End the look, unless another was asked for since it began: whether it
    /// is to be made again.
    fn goes_on(&self) -> bool {
        self.0
            .compare_exchange(OUT, OVER, Ordering::AcqRel, Ordering::Acquire)
            .is_err_and(|_| {
                self.0.store(OUT, Ordering::Release);
                true
            })
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(OVER, Ordering::Release);
    }
}

/// What a column shows of its repository.
#[derive(Debug, PartialEq, Eq)]
struct Shown {
    key: Option<(SystemTime, SystemTime)>,
    locked: bool,
    branch: Option<String>,
}

/// A look at one repository's files, for a thread that may wait on them.
#[derive(Debug)]
pub struct GitLookRequest {
    root: PathBuf,
    place: RepoPlace,
    head: Option<HeadBranch>,
    /// What each column in the repository shows.
    shown: Vec<Shown>,
    /// A column has a re-walk put off, which it starts when this lands.
    owed: bool,
    /// Each column's look at the exclude files, for the git worker once this
    /// one has found the disk answering and nothing changed.
    excludes: Vec<GitWorkerRequest>,
    turn: Turn,
}

/// What a look found.
#[derive(Debug)]
pub struct GitLook {
    root: PathBuf,
    /// Before the first read, so it is no older than what it was asked about.
    began: Instant,
    locked: bool,
    key: Option<(SystemTime, SystemTime)>,
    branch: Option<String>,
    /// The branch to remember, when it had to be looked up.
    head: Option<HeadBranch>,
}

impl GitLook {
    /// Look at `root`'s files. Blocks for as long as the disk takes.
    fn read(root: PathBuf, place: &RepoPlace, known: Option<&HeadBranch>) -> Self {
        let began = Instant::now();
        crate::pause::at_once_made("git.look");
        let gitdir = place.gitdir.as_deref();
        let locked = gitdir.is_some_and(crate::git::worktree::is_locked);
        let key = place.poll_key();
        let (branch, head) = read_head_branch(&root, gitdir, known);
        Self {
            root,
            began,
            locked,
            key,
            branch,
            head,
        }
    }

    fn is_shown(&self, shown: &Shown) -> bool {
        self.head.is_none()
            && self.key == shown.key
            && self.locked == shown.locked
            && self.branch == shown.branch
    }
}

impl GitLookRequest {
    /// Make the look, and again for as long as one was asked for meanwhile.
    /// `land` gets what the columns have yet to hear, and `look_on` the looks at
    /// the exclude files that are due when nothing changed.
    pub fn make(self, mut land: impl FnMut(GitLook), mut look_on: impl FnMut(GitWorkerRequest)) {
        let Self {
            root,
            place,
            head,
            shown,
            owed,
            excludes,
            turn,
        } = self;
        let mut look = GitLook::read(root.clone(), &place, head.as_ref());
        if !owed && shown.iter().all(|shown| look.is_shown(shown)) {
            excludes.into_iter().for_each(&mut look_on);
        } else {
            // Over before it lands, where the walk it asks for looks for itself.
            drop(excludes);
            land(look);
        }
        while turn.goes_on() {
            look = GitLook::read(root.clone(), &place, head.as_ref());
            land(look);
        }
    }
}

impl AppState {
    /// Ask for a look at each repository on screen, one for the columns that
    /// share it. A repository whose look is out is left to it, and looked at
    /// once more after it when `after_it`.
    pub(super) fn ask_for_looks(&mut self, after_it: bool) {
        let sides: Vec<Side> = self.active_sides().collect();
        let root_of = |state: &Self, side| state.col(side).git_cache.current_repo_root.clone();
        for (at, &side) in sides.iter().enumerate() {
            let Some(root) = root_of(self, side) else {
                continue;
            };
            let shares = |other: &Side| root_of(self, *other).as_ref() == Some(&root);
            if sides[..at].iter().any(shares) {
                continue;
            }
            let shown_in: Vec<Side> = sides[at..].iter().copied().filter(shares).collect();
            let Some(turn) = self.git_looks.begin(&root, after_it) else {
                continue;
            };
            let project = self.active;
            let known = &self.col(side).git_cache;
            let mut request = GitLookRequest {
                root,
                place: known.place(),
                head: known.head_branch_cache.clone(),
                shown: Vec::new(),
                owed: false,
                excludes: Vec::new(),
                turn,
            };
            for side in shown_in {
                let cache = &mut self.col_mut(side).git_cache;
                request.shown.push(Shown {
                    key: cache.git_poll_cache,
                    locked: cache.worktree_locked,
                    branch: cache.branch.clone(),
                });
                request.owed |= cache.pending_worktree_rewalk && !cache.is_walking();
                request
                    .excludes
                    .extend(cache.excludes_request(project, side));
            }
            self.git_looks.pending.push(request);
        }
    }

    /// Whether the repository `side` is in has yet to answer a look. Its disk
    /// may be lost, and a walk asked for there would hold the one git worker.
    pub(super) fn awaits_a_look(&self, side: Side) -> bool {
        let root = self.col(side).git_cache.current_repo_root.as_deref();
        root.is_some_and(|root| self.git_looks.is_out(root))
    }

    /// Take what a look found into every column in that repository, but one
    /// that has heard from the disk since the look began. Whether a column's
    /// git changed.
    pub fn apply_git_look(&mut self, look: &GitLook) -> bool {
        let mut any = false;
        for side in self.active_sides() {
            let cache = &self.col(side).git_cache;
            if cache.current_repo_root.as_ref() != Some(&look.root)
                || cache.looked_at.is_some_and(|at| at > look.began)
            {
                continue;
            }
            let changed = self.take_look(side, look);
            if changed {
                self.rebuild_rows_keeping_cursor_for(side);
            }
            any |= changed;
        }
        any
    }

    /// Look at the repository `side` is in, on this thread; none outside one.
    pub(super) fn look_here(&self, side: Side) -> Option<GitLook> {
        let cache = &self.col(side).git_cache;
        let root = cache.current_repo_root.clone()?;
        let known = cache.head_branch_cache.as_ref();
        Some(GitLook::read(root, &cache.place(), known))
    }

    /// Bring `side` to what `look` found. Whether what it shows changed; its
    /// rows are the caller's to rebuild.
    ///
    /// **Key short-circuit.** While the key is the one the shown markers were
    /// walked at, the inputs to `git status` are the same, so nothing is walked:
    /// on a 100k-file tree a walk costs real CPU. A working-tree edit moves no
    /// part of the key, so one the watcher heard puts a re-walk off until here
    /// ([`Self::take_rewalk`]).
    pub(super) fn take_look(&mut self, side: Side, look: &GitLook) -> bool {
        self.note_look(side, look);
        let force_rewalk = self.take_rewalk(side);
        let settled = !force_rewalk
            && look.key.is_some()
            && look.key == self.col(side).git_cache.git_poll_cache;
        let files = if settled && !self.excludes_need_a_walk(side) {
            let dir = self.col(side).listing.dir.clone();
            self.listed_statuses(side, &dir)
        } else {
            // With a git worker this is the status the column holds, stale but
            // the same repository's, until the walk lands: blanked instead,
            // the markers and the dirty star would flicker.
            let dir = self.col(side).listing.dir.clone();
            let force = force_rewalk || settled;
            let files = self.git_file_statuses_cached(side, &dir, force, look.key);
            self.col_mut(side).git_cache.git_poll_cache = look.key;
            files
        };
        let info = self.shown_branch(side);
        let git = &mut self.col_mut(side).git;
        if info == git.info && files == git.files {
            return false;
        }
        git.set(info, files);
        true
    }

    /// Note what `look` found, but the key, which goes with the markers.
    pub(super) fn note_look(&mut self, side: Side, look: &GitLook) {
        let cache = &mut self.col_mut(side).git_cache;
        cache.looked_at = Some(look.began);
        cache.worktree_locked = look.locked;
        cache.branch.clone_from(&look.branch);
        if look.head.is_some() {
            cache.head_branch_cache.clone_from(&look.head);
        }
    }
}
