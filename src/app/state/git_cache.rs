//! Git status/worker plumbing: the off-thread request/result pair, the
//! structured-status cache they carry, the display pair (`GitState`), and the
//! per-column cache + worker outbox (`GitCache`) that wraps them. Apart from
//! `state/mod.rs`, so the Model field block there stays legible.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use super::git::RepoPlace;
use super::{ProjectId, Side};
use crate::git::excludes::Stamp;

/// Each listing the watcher was last pointed at, and whether it hears of every
/// change beneath it, or only of those at its top (`app::watch`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WatchReach(pub Vec<(PathBuf, bool)>);

impl WatchReach {
    /// Whether a listing is heard at its top alone.
    pub fn any_flat(&self) -> bool {
        self.0.iter().any(|(_, whole)| !whole)
    }

    /// Whether the watcher has come to `dir`, so far as its last word tells: it
    /// says nothing of a tree it hears whole, unless it heard the last in part.
    pub(super) fn speaks_of(&self, dir: &Path) -> bool {
        self.0.iter().any(|(listed, _)| listed == dir)
    }

    /// Whether a change beneath `dir` may have gone unheard. Of a dir the
    /// watcher hasn't come to, so while any listing is heard at its top alone.
    pub(super) fn misses_beneath(&self, dir: &Path) -> bool {
        let known = self.0.iter().find(|(listed, _)| listed == dir);
        known.map_or_else(|| self.any_flat(), |(_, whole)| !whole)
    }
}

/// Off-main-thread git-status work item. The chdir hot path sends
/// these to a background worker on cache miss so the UI returns
/// immediately; the worker computes the repo's status via gix
/// (`git::status::repo_status`) — the heavy index/worktree walk on a
/// ~110k-file repo — and echoes results back via `GitWorkerResult`.
#[derive(Debug)]
pub struct GitWorkerRequest {
    pub generation: u64,
    pub repo_root: std::path::PathBuf,
    /// Which project and column requested this — the worker echoes both back
    /// so the result routes to that column's git state + generation gate. A
    /// generation is per column, so the project is what keeps two projects'
    /// columns apart.
    pub project: ProjectId,
    pub side: Side,
    /// Dropped with the request, once the walk is over
    /// ([`GitCache::is_walking`]).
    out: Arc<()>,
    /// The walk is wanted only if this look finds an exclude file changed.
    pub look: Option<ExcludesLook>,
}

impl GitWorkerRequest {
    /// Whether the column has asked for another walk since, or is gone: this
    /// one's result would be dropped, so the worker leaves it out.
    pub fn is_superseded(&self) -> bool {
        self.look.is_none() && Arc::weak_count(&self.out) == 0
    }
}

/// A look, on the worker, at whether the exclude files changed since the walk
/// a column shows. A column has one out at a time ([`GitCache::excludes_look`]),
/// so one that never comes back is followed by no other.
#[derive(Debug)]
pub struct ExcludesLook {
    seen: Stamp,
    /// Dropped with the look, which tells the column it is over.
    _out: Arc<()>,
}

impl ExcludesLook {
    /// Whether an exclude file changed. Reads them, so never on the first
    /// thread.
    pub fn finds_a_change(&self) -> bool {
        !self.seen.is_current()
    }
}

/// Worker reply. `generation` lets the main thread discard results
/// whose source chdir has been superseded. `entries` is the structured
/// repo-relative status (`git::status::StatusEntry`s), or `None` when
/// the status walk failed (not in a repo, etc.) — the App treats that
/// as "no markers" rather than a hard error.
#[derive(Debug)]
pub struct GitWorkerResult {
    pub generation: u64,
    pub repo_root: std::path::PathBuf,
    /// The project and column this result is for (echoed from the request) —
    /// routes it to that column's git state + generation gate.
    pub project: ProjectId,
    pub side: Side,
    pub entries: Option<Vec<crate::git::status::StatusEntry>>,
    pub index_mtime: Option<std::time::SystemTime>,
    pub head_mtime: Option<std::time::SystemTime>,
    /// The exclude files as they were before the walk.
    pub excludes: Stamp,
}

/// Cached repo status (structured `StatusEntry`s), keyed by repo root +
/// `.git/index` / `.git/HEAD` mtimes. The status doesn't depend on the
/// current listing dir — only on the repo state — so once we have it,
/// every chdir to a sibling/child path within the same repo re-filters
/// it locally (`git::status::map_to_listing` with a freshly-computed
/// prefix) instead of walking the repo again. On a ~110k-file repo that
/// walk dominates drill-in latency.
#[derive(Debug, Clone)]
pub struct GitStatusCache {
    pub repo_root: PathBuf,
    pub index_mtime: std::time::SystemTime,
    pub head_mtime: std::time::SystemTime,
    pub entries: Vec<crate::git::status::StatusEntry>,
}

/// The git **display pair** — the top-bar `info` string and the
/// basename-keyed-per-listing-dir `files` status map. The previously separate
/// `git_info` / `git_files` fields drifted when one was written without the
/// other ("files updated but not info"). Folding them here and routing the
/// recompute sites through [`GitState::set`] makes the pair atomic: top-bar and
/// per-file markers always reflect the same `git status` snapshot. (The git
/// *caches* — `raw_cache`, `repo_root`, `generation`, … — are `AppState`
/// fields; clustering them would be pure relocation, not a fix.)
#[derive(Default, Clone)]
pub struct GitState {
    pub info: Option<String>,
    pub files: std::collections::HashMap<String, crate::ui::list_view::GitFileStatus>,
}

impl GitState {
    /// The sole writer of the `info`/`files` pair — set both together so
    /// they can never drift. The recompute sites compute `info` and
    /// `files` from the same cached `git status` snapshot, then commit
    /// them here in one call.
    pub fn set(
        &mut self,
        info: Option<String>,
        files: std::collections::HashMap<String, crate::ui::list_view::GitFileStatus>,
    ) {
        self.info = info;
        self.files = files;
    }
}

/// Git status/worker plumbing cached on the Model: the 1 Hz mtime
/// short-circuit pair, the resolved repo-root/gitdir, the
/// structured-status cache, and the off-thread worker
/// outbox/generation/timing. Grouped out of `AppState`
/// (the loose git-cache fields) so the Model field block stays legible;
/// the display pair lives separately in [`GitState`].
#[derive(Default)]
pub struct GitCache {
    /// Cached mtime pair of `.git/index` and `.git/HEAD` from the
    /// last successful `refresh_git_state` call. The 1 Hz poll
    /// short-circuits when both files' current mtimes match the
    /// cache — their contents haven't changed, so re-running
    /// `git status --porcelain -unormal` would produce identical
    /// output. On a huge working tree (the original report:
    /// ~112k files) that subprocess walks every tracked file, so
    /// skipping it on the idle path drops sustained background CPU
    /// to near zero.
    ///
    /// Event-driven refreshes (from `fsevents`) never consult this
    /// cache — working-tree edits change file mtimes but NOT
    /// `.git/index`, so a cache hit there would silently miss
    /// the ` M filename` markers the refresh exists to surface.
    /// `None` until the first successful poll, or when `.git/index`
    /// can't be stat'd.
    pub git_poll_cache: Option<(std::time::SystemTime, std::time::SystemTime)>,
    /// Memoized branch-display string keyed by `(repo_root, HEAD mtime)`.
    /// `compute_git_info_fast` re-derives the branch via `gix::open` only
    /// when `HEAD`'s mtime moves (checkout / branch-switch / detached-HEAD
    /// commit) — otherwise an active filesystem trips `refresh_listing`
    /// every few seconds and each call would re-open the repo just to read
    /// an unchanged branch name. The dirty `*` flag is NOT cached here: it's
    /// recombined fresh each call from `git_status_cache`, which moves on
    /// working-tree edits that `HEAD`'s mtime can't see. Shares the coarse-
    /// FS-mtime caveat of [`Self::git_poll_cache`] (same key, same 1 Hz poll
    /// gate). `None` until the first resolve, or outside a repo.
    pub head_branch_cache: Option<(std::path::PathBuf, std::time::SystemTime, String)>,
    /// The branch the disk last gave, as the top bar shows it but for the dirty
    /// `*`; `None` outside a repo.
    pub branch: Option<String>,
    /// When the look, or the folder's read, that gave what this holds of the
    /// repository's files began: one that began before it is out of date.
    pub looked_at: Option<std::time::Instant>,
    /// Repo root of the active project (the directory containing
    /// `.git`), or `None` when the listing dir isn't inside any
    /// repo. Resolved + cached on chdir by `update_repo_root`. Used to
    /// compute the `git status --porcelain` prefix without spawning
    /// `git rev-parse --show-toplevel`, as the cache key for
    /// `git_status_cache`, and as the root for the gitignore-aware
    /// FSEvent filter (`git::excludes`).
    pub current_repo_root: Option<std::path::PathBuf>,
    /// The active repo's *resolved* gitdir — `<root>/.git` for a normal
    /// repo, or `<main>/.git/worktrees/<name>/` for a linked worktree
    /// (where `.git` is a *file* pointing there). `None` outside a repo.
    /// Cached on chdir (alongside `current_repo_root`) so the fs-event
    /// filter and the gitdir watch stay IO-free per event. Without this,
    /// a worktree's index/HEAD changes — which live outside the working
    /// tree — were never watched and markers went stale until the next
    /// poll.
    pub current_gitdir: Option<std::path::PathBuf>,
    /// The repo's shared config path, resolved with the gitdir. In the status
    /// cache key because config *changes what `status` reports* — a repo made
    /// bare reports clean with no worktree, and nothing about that moves
    /// `index` or `HEAD`.
    pub current_config_path: Option<std::path::PathBuf>,
    /// The exclude files as the last walk found them; empty until one lands.
    pub excludes: Stamp,
    /// The look at them the worker has yet to finish, if it still lives.
    pub excludes_look: Weak<()>,
    /// The worktree at `current_gitdir` is locked, as `claim_worktree` and
    /// `git worktree lock` leave it, so `Space w d` would refuse it. Read with
    /// the gitdir and again on every git poll, so a menu opening reads no disk.
    pub worktree_locked: bool,
    /// Cached structured repo-status (`Vec<StatusEntry>`). On a huge
    /// working tree the gix status walk traverses every tracked file in
    /// the index — 200-500 ms on a ~110k-file repo. After the first
    /// chdir into a project, every subsequent chdir within that
    /// project's tree hits this cache (provided `.git/index` and
    /// `.git/HEAD` mtimes match) and skips the walk; only the
    /// per-listing-dir prefix re-parse is paid.
    pub git_status_cache: Option<GitStatusCache>,
    /// Outbox of git-status worker requests the Model wants dispatched.
    /// `git_file_statuses_cached` pushes here on a cache miss; the App run
    /// loop drains it via `flush_git_requests` (sending each over the
    /// Runtime-owned `git_worker.requests`) before it next blocks on `recv`.
    /// Results arrive back via the App's `git_worker.results`, gated on
    /// `git_generation` to discard stale ones.
    pub pending_git_requests: Vec<GitWorkerRequest>,
    /// Monotonic counter bumped on every chdir-that-issues-a-git-
    /// request. The worker echoes the counter back in its result;
    /// the App event loop discards results whose generation doesn't
    /// match the current value (the user has navigated past them).
    /// Eliminates the need for explicit thread cancellation.
    pub git_generation: u64,
    /// When the last raw-status cache invalidation was performed by
    /// `refresh_listing` (i.e. the event-driven path). Throttles
    /// re-spawning the git worker on huge trees where each spawn
    /// runs full `git status` for 200-500 ms: an active filesystem
    /// (claude editing files, build outputs) could trip
    /// `refresh_listing` every 3 s and burn CPU on
    /// back-to-back worker runs. The 1 s / 10 s safety poll still
    /// invalidates on actual `.git/index` mtime changes, so the only
    /// trade-off is a small lag in working-tree ` ~` markers for
    /// edits within the throttle window.
    pub last_git_invalidation: Option<std::time::Instant>,
    /// When the last git worker request was *sent* (after dedup, etc.).
    /// Read by the activity-monitor overlay so the user can see
    /// roundtrip duration for the most recent `git status` spawn
    /// (which on huge trees can be 200-500 ms).
    pub last_git_request_at: Option<std::time::Instant>,
    /// A working-tree fs-event arrived but `refresh_listing` *throttled* its
    /// cache invalidation, so the new ` ~`/clean state was never re-walked.
    /// The 1 Hz poll's own mtime short-circuit can't cover it — an unstaged
    /// edit moves no `.git/index`/`HEAD` mtime — so without this flag a change
    /// landing inside the throttle window (with no trailing event) would stay
    /// stale until a chdir. Set on a throttle-skip; the next `refresh_git_state`
    /// honours it with a forced re-walk and clears it, bounding staleness to one
    /// poll interval instead of forever.
    pub pending_worktree_rewalk: bool,
    /// The last walk asked of the worker, while it is queued or under way.
    pub walk_out: Weak<()>,
    /// A walk was asked for since the column came to its folder, and nothing has
    /// asked again before the watcher's word on it.
    pub walked_here: bool,
}

impl GitCache {
    /// Whether the last walk asked for is still to finish.
    pub fn is_walking(&self) -> bool {
        self.walk_out.strong_count() > 0
    }

    /// Ask the worker to walk `repo_root`'s status for this column, `side` of
    /// `project`. What an earlier walk finds is out of date from now on, and
    /// so is a re-walk put off until now.
    pub fn ask_for_a_walk(&mut self, repo_root: PathBuf, project: ProjectId, side: Side) {
        let out = Arc::new(());
        self.walk_out = Arc::downgrade(&out);
        self.git_generation = self.git_generation.wrapping_add(1);
        self.pending_git_requests.push(GitWorkerRequest {
            generation: self.git_generation,
            repo_root,
            project,
            side,
            out,
            look: None,
        });
        self.last_git_request_at = Some(std::time::Instant::now());
        self.pending_worktree_rewalk = false;
    }

    /// Have the worker look at the exclude files, and walk again if one
    /// changed ([`Self::excludes_request`]).
    pub fn look_at_excludes(&mut self, project: ProjectId, side: Side) {
        let request = self.excludes_request(project, side);
        self.pending_git_requests.extend(request);
    }

    /// The request for a look at the exclude files, and a walk if one changed:
    /// none while a look is out, or before a walk has said which they are.
    pub fn excludes_request(&mut self, project: ProjectId, side: Side) -> Option<GitWorkerRequest> {
        let repo_root = self.current_repo_root.clone()?;
        let look = self.next_excludes_look()?;
        Some(GitWorkerRequest {
            generation: self.git_generation,
            repo_root,
            project,
            side,
            out: Arc::new(()),
            look: Some(look),
        })
    }

    /// Where the repository's own files are, as resolved on entering it.
    pub(super) fn place(&self) -> RepoPlace {
        RepoPlace {
            gitdir: self.current_gitdir.clone(),
            config_path: self.current_config_path.clone(),
            locked: self.worktree_locked,
        }
    }

    /// The next look at the exclude files: none while one is out, or before a
    /// walk has said which files they are.
    pub fn next_excludes_look(&mut self) -> Option<ExcludesLook> {
        if self.excludes.files().is_empty() || self.excludes_look.strong_count() > 0 {
            return None;
        }
        let out = Arc::new(());
        self.excludes_look = Arc::downgrade(&out);
        Some(ExcludesLook {
            seen: self.excludes.clone(),
            _out: out,
        })
    }
}
