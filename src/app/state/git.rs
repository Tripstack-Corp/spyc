//! `AppState` git display/cache state: status refresh, the cached-status
//! lookup, fast info/mtime probes, and repo-root resolution. Split from
//! `state` verbatim.
//!
//! Git state is **per-column** (`Commander.git` + `Commander.git_cache`): each
//! file-commander resolves its own repo/worktree, so `b` in a different
//! worktree shows its own markers and the two columns never collide on a single
//! generation. These methods take a `Side` and operate on `self.col(side)`; the
//! orchestrators (`refresh_git_state`) iterate `active_sides()`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{AppState, GitStatusCache, Side, WatchReach};
use crate::git::excludes::Stamp;

use super::find_repo_root;

/// A branch-display string and what it was read at: the repo root and
/// `HEAD`'s mtime ([`super::GitCache::head_branch_cache`]).
pub(super) type HeadBranch = (PathBuf, SystemTime, String);

/// Where a repository's gitdir and shared config are, and whether its worktree
/// is locked. Resolving it opens the repository.
#[derive(Debug, Default)]
pub(super) struct RepoPlace {
    pub gitdir: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub locked: bool,
}

impl RepoPlace {
    /// Resolve `root`'s, following a linked worktree's `.git` *file* to its
    /// real gitdir.
    pub fn read(root: &Path) -> Self {
        let gitdir = crate::git::discovery::gitdir(root);
        let config_path = gitdir
            .as_deref()
            .and_then(crate::git::discovery::shared_config_path);
        let locked = gitdir
            .as_deref()
            .is_some_and(crate::git::worktree::is_locked);
        Self {
            gitdir,
            config_path,
            locked,
        }
    }

    /// The git poll's freshness key, now ([`crate::git::status::poll_key`]).
    pub fn poll_key(&self) -> Option<(SystemTime, SystemTime)> {
        crate::git::status::poll_key(self.gitdir.as_deref()?, self.config_path.as_deref())
    }
}

/// Branch-display string for `repo_root`: `known`'s while `HEAD`'s mtime
/// hasn't moved, so `gix::open` only fires when `HEAD` is rewritten (checkout /
/// branch-switch / detached-HEAD commit). With it, the branch to remember when
/// it had to be looked up; none when `HEAD` can't be stat'd.
pub(super) fn read_head_branch(
    repo_root: &Path,
    gitdir: Option<&Path>,
    known: Option<&HeadBranch>,
) -> (Option<String>, Option<HeadBranch>) {
    let head_mtime = gitdir
        .and_then(|d| std::fs::metadata(d.join("HEAD")).ok())
        .and_then(|m| m.modified().ok());
    if let Some(mtime) = head_mtime
        && let Some((known_root, known_mtime, branch)) = known
        && known_root == repo_root
        && *known_mtime == mtime
    {
        return (Some(branch.clone()), None);
    }
    let branch = crate::git::discovery::head_branch(repo_root);
    let remember = head_mtime
        .zip(branch.clone())
        .map(|(mtime, branch)| (repo_root.to_path_buf(), mtime, branch));
    (branch, remember)
}

/// What a walk made without the git worker found.
pub(super) struct Walk {
    /// None when the walk failed, or had no key to hold it by.
    status: Option<GitStatusCache>,
    /// The exclude files as they were before the walk.
    excludes: Stamp,
}

/// Walk `repo_root`'s status on this thread. `key` is the freshness key taken
/// before the walk.
pub(super) fn walk_status(repo_root: &Path, key: Option<(SystemTime, SystemTime)>) -> Walk {
    let excludes = Stamp::of(repo_root);
    let status = key.and_then(|(index_mtime, head_mtime)| {
        Some(GitStatusCache {
            repo_root: repo_root.to_path_buf(),
            index_mtime,
            head_mtime,
            entries: crate::git::status::repo_status_as_listed(repo_root)?,
        })
    });
    Walk { status, excludes }
}

impl AppState {
    /// Look at git again for **every** active column, as something that has just
    /// happened asks: a look already out may have missed it, so another follows.
    /// With a git worker the looks are made off this thread, and what they find
    /// lands later ([`Self::apply_git_look`]). Returns `true` iff any column's
    /// git changed here.
    pub fn refresh_git_state(&mut self) -> bool {
        self.look_at_git(true)
    }

    /// The 1 Hz safety-net poll: [`Self::refresh_git_state`], but a repository
    /// whose look is still out is left to it until the next poll.
    pub fn poll_git_state(&mut self) -> bool {
        self.look_at_git(false)
    }

    fn look_at_git(&mut self, after_it: bool) -> bool {
        if self.git_worker_available {
            self.ask_for_looks(after_it);
            return false;
        }
        // Each column's rebuild is addressed to ITS side. The row cache is per
        // column, keyed on that column's own `list_generation`, so one
        // `cur()`-targeted rebuild left the other column drawing stale markers
        // until something else happened to bump its generation.
        let mut any = false;
        for side in self.active_sides() {
            let changed = self.refresh_git_state_for(side);
            if changed {
                self.rebuild_rows_keeping_cursor_for(side);
            }
            any |= changed;
        }
        any
    }

    /// Force the next git poll to re-walk every active column whose working
    /// tree contains `path`, wherever in it the column stands: its header
    /// speaks for the whole repository (#2633). Called for a working-tree
    /// fs-event (an edit / `git restore` / external write — anything that is
    /// NOT a `.git/index` or `HEAD` change). The poll's mtime short-circuit
    /// ([`Self::take_look`]) can't see such a change (no
    /// `.git/index`/`HEAD` mtime moves), and the listing-refresh path only
    /// invalidates the **focused** column — so without this an UNFOCUSED
    /// column's `~ `/` ~` markers stay stale after an external edit until a git
    /// op or chdir. Sets the existing `pending_worktree_rewalk` escape hatch,
    /// which the next 1 Hz poll honours (re-walking once, off-thread). Flagging
    /// the focused column too is harmless — its listing refresh clears the flag
    /// on success. Returns whether any column was flagged.
    pub fn flag_worktree_rewalk_for_path(&mut self, path: &Path) -> bool {
        let mut flagged = false;
        for side in self.active_sides() {
            let column = self.col(side);
            let within = |dir: Option<&Path>| dir.is_some_and(|dir| path.starts_with(dir));
            let cache = &column.git_cache;
            let beside = within(cache.current_repo_root.as_deref())
                && !within(cache.current_gitdir.as_deref());
            if beside || path.starts_with(&column.listing.dir) {
                self.col_mut(side).git_cache.pending_worktree_rewalk = true;
                flagged = true;
            }
        }
        flagged
    }

    /// Whether a change beneath `side`'s listing may have gone unheard: the
    /// watcher hears a large tree at its top alone (`app::watch`).
    pub(super) fn misses_beneath(&self, side: Side) -> bool {
        self.watch_reach.misses_beneath(&self.col(side).listing.dir)
    }

    /// Whether `side`'s repository reaches past its listing. The watcher hears
    /// what changes beneath a listing, so a change beside it goes unheard,
    /// whatever the size of the tree.
    fn misses_beside(&self, side: Side) -> bool {
        let column = self.col(side);
        let root = column.git_cache.current_repo_root.as_deref();
        root.is_some_and(|root| root != column.listing.dir)
    }

    /// Take the watcher's word on how far down it hears, and walk each column
    /// that came to its folder without a walk and may have missed a change.
    /// Whether a column's git changed.
    pub fn note_watch_reach(&mut self, reach: WatchReach) -> bool {
        self.watch_reach = reach;
        self.walk_where(|state, side| {
            state.misses_beneath(side) && !state.col(side).git_cache.walked_here
        })
    }

    /// Walk each column that may have missed a change, beneath its listing or
    /// beside it, as something that has just happened asks. A folder the
    /// watcher has yet to speak of is walked at its word
    /// ([`Self::note_watch_reach`]), if that is that it misses some. Whether a
    /// column's git changed.
    pub fn walk_unheard(&mut self) -> bool {
        for side in self.active_sides() {
            if !self.watch_reach.speaks_of(&self.col(side).listing.dir) {
                self.col_mut(side).git_cache.walked_here = false;
            }
        }
        self.walk_where(|state, side| state.misses_beneath(side) || state.misses_beside(side))
    }

    /// Walk every column, as the user asks. Whether a column's git changed.
    pub fn walk_all(&mut self) -> bool {
        self.walk_where(|_, _| true)
    }

    /// Walk the columns that `wanted` picks, each at once, or at the first poll
    /// after the walk it has under way, or once its repository answers the look
    /// that is out.
    fn walk_where(&mut self, wanted: impl Fn(&Self, Side) -> bool) -> bool {
        let mut any = false;
        for side in self.active_sides() {
            if !wanted(self, side) {
                continue;
            }
            self.col_mut(side).git_cache.pending_worktree_rewalk = true;
            if !self.git_worker_available {
                let changed = self.refresh_git_state_for(side);
                if changed {
                    self.rebuild_rows_keeping_cursor_for(side);
                }
                any |= changed;
            } else if self.awaits_a_look(side) || self.take_rewalk(side) {
                self.walk_once_answered(side);
            }
        }
        any
    }

    /// Take `side`'s put-off re-walk, if it has one and may start it: it is
    /// kept while a walk is under way, so walks never queue, and outside a
    /// repository, for the return to one.
    pub(super) fn take_rewalk(&mut self, side: Side) -> bool {
        let cache = &mut self.col_mut(side).git_cache;
        cache.current_repo_root.is_some()
            && !cache.is_walking()
            && std::mem::take(&mut cache.pending_worktree_rewalk)
    }

    /// Look at one column's repository on this thread, with no git worker there
    /// to look elsewhere. Whether what it shows changed ([`Self::take_look`]).
    fn refresh_git_state_for(&mut self, side: Side) -> bool {
        let look = self.look_here(side);
        look.is_some_and(|look| self.take_look(side, &look))
    }

    /// Whether an exclude file changed since the walk `side` shows, which its
    /// key can't tell. The worker looks, and walks if one did: the user's own
    /// may be on a mount that doesn't answer, so this thread reads none (#2558).
    /// With no worker the look is made here, as the walk is.
    pub(super) fn excludes_need_a_walk(&mut self, side: Side) -> bool {
        let available = self.git_worker_available;
        let project = self.active;
        let cache = &mut self.col_mut(side).git_cache;
        if !available {
            return !cache.excludes.is_current();
        }
        cache.look_at_excludes(project, side);
        false
    }

    /// Whether `side`'s cached statuses are `repo_root`'s, walked at `key`.
    pub(super) fn holds_status(
        &self,
        side: Side,
        repo_root: &Path,
        key: Option<(SystemTime, SystemTime)>,
    ) -> bool {
        let cached = self.col(side).git_cache.git_status_cache.as_ref();
        cached
            .is_some_and(|c| c.repo_root == repo_root && key == Some((c.index_mtime, c.head_mtime)))
    }

    /// [`Self::queue_status_walk`], or, while a look at the repository is out,
    /// put the walk off until it lands: on a lost disk it would hold the one git
    /// worker for every repository.
    fn walk_once_answered(&mut self, side: Side) {
        if self.awaits_a_look(side) {
            self.col_mut(side).git_cache.pending_worktree_rewalk = true;
            self.ask_for_looks(true);
        } else {
            self.queue_status_walk(side);
        }
    }

    /// Ask the git worker to walk the status of the repository `side` is in.
    pub(in crate::app) fn queue_status_walk(&mut self, side: Side) {
        let project = self.active;
        let cache = &mut self.col_mut(side).git_cache;
        if let Some(repo_root) = cache.current_repo_root.clone() {
            cache.walked_here = true;
            cache.ask_for_a_walk(repo_root, project, side);
        }
    }

    /// Put what a walk without the worker found in `side`'s cache.
    pub(super) fn install_walk(&mut self, side: Side, walk: Walk) {
        let cache = &mut self.col_mut(side).git_cache;
        cache.walked_here = true;
        cache.git_status_cache = walk.status;
        cache.excludes = walk.excludes;
    }

    /// Get the file-status map for `canonical` in `side`'s column, using that
    /// column's raw-status cache when valid. The cache hit path skips the
    /// `git status` subprocess and just re-parses the previously-captured
    /// porcelain against the new dir's prefix — the slow part of the spawn is
    /// the index walk, identical for every chdir within the same repo. On a
    /// ~110k-file monorepo this drops per-chdir cost from 200-500 ms to
    /// sub-millisecond.
    ///
    /// Caller must have already called [`Self::update_repo_root`] for `side` so
    /// its `current_repo_root` reflects the new dir.
    ///
    /// `force` requests a fresh walk even when the mtime cache would be reused —
    /// a working-tree edit moves no `.git/index`/`HEAD` mtime, so the poll and
    /// the listing refresh flag it to converge a stale ` ~`/clean marker. When a
    /// walk is needed and the worker is live, it runs off-thread and this returns
    /// the CURRENT cache's markers (stale but same-repo), NOT an empty map, and
    /// does not clear the cache — [`Self::apply_git_worker_result`] swaps in the
    /// fresh entries when the walk lands.
    ///
    /// `key` is the freshness key as just read; this reads nothing itself with a
    /// worker there.
    pub fn git_file_statuses_cached(
        &mut self,
        side: Side,
        canonical: &Path,
        force: bool,
        key: Option<(SystemTime, SystemTime)>,
    ) -> std::collections::HashMap<String, crate::ui::list_view::GitFileStatus> {
        let Some(repo_root) = self.col(side).git_cache.current_repo_root.clone() else {
            // Not in a repo — nothing to do, no cache to maintain.
            return std::collections::HashMap::new();
        };
        if force || !self.holds_status(side, &repo_root, key) {
            // A walk is needed. The `git status` spawn walks the entire index
            // (200-500 ms on a ~110k-file repo) and would block the UI thread,
            // so hand it to the background worker (stamped with this column's
            // `side` + generation so the result routes back to the right column
            // and stale results are discarded) and fall through to return the
            // CURRENT cache below — the display holds steady until the walk lands
            // (`apply_git_worker_result`). Returning an empty map / nulling here
            // flickers the dirty star + gutter for the ~1 poll the walk takes
            // under worktree churn.
            if self.git_worker_available {
                self.queue_status_walk(side);
            } else {
                // No worker (tests, App::new bootstrap) — walk synchronously and
                // refill in-band; the fresh entries are immediate, no async
                // window to flicker.
                self.install_walk(side, walk_status(&repo_root, key));
            }
        }
        self.listed_statuses(side, canonical)
    }

    /// Bring `side` to its listing `canonical`, just read again: the status map
    /// and the branch to show. `walk` asks for a walk now. With a git worker
    /// nothing is read here: the poll sees to the branch, and to the walk when
    /// this asks for none.
    pub(super) fn git_beside_listing(
        &mut self,
        side: Side,
        canonical: &Path,
        walk: bool,
    ) -> (
        Option<String>,
        std::collections::HashMap<String, crate::ui::list_view::GitFileStatus>,
    ) {
        if self.git_worker_available {
            if walk {
                self.walk_once_answered(side);
            }
            let files = self.listed_statuses(side, canonical);
            return (self.shown_branch(side), files);
        }
        let key = self.compute_git_mtime_key_fast(side);
        let files = self.git_file_statuses_cached(side, canonical, walk, key);
        (self.compute_git_info_fast(side), files)
    }

    /// The status `side` holds, filtered to the listing dir `canonical` — no
    /// repo re-walk (the cache survives chdir within the repo). With a git
    /// worker this can be the previous (stale-but-same-repo) snapshot; with none
    /// held yet (first walk / just switched repos) it's empty — the correct
    /// "nothing to show yet".
    pub(super) fn listed_statuses(
        &self,
        side: Side,
        canonical: &Path,
    ) -> std::collections::HashMap<String, crate::ui::list_view::GitFileStatus> {
        let gc = &self.col(side).git_cache;
        let (Some(_), Some(cache)) = (&gc.current_repo_root, &gc.git_status_cache) else {
            return std::collections::HashMap::new();
        };
        let prefix = canonical
            .strip_prefix(&cache.repo_root)
            .unwrap_or(Path::new(""))
            .to_string_lossy()
            .into_owned();
        crate::git::status::map_to_listing(&cache.entries, &prefix)
    }

    /// `side`'s branch as last read, with its dirty `*`: what
    /// [`Self::compute_git_info_fast`] says, reading nothing.
    pub fn shown_branch(&self, side: Side) -> Option<String> {
        let cache = &self.col(side).git_cache;
        cache.current_repo_root.as_ref()?;
        let branch = cache.branch.clone()?;
        Some(self.branch_with_dirty(side, branch))
    }

    /// Compute `side`'s `git_info` display string (`main`, `main*`, `abc1234`,
    /// or `None` outside a repo), reading `HEAD`: for startup, a column just
    /// opened and an `App` with no git worker, not for the running loop.
    ///
    /// - Branch comes from gix (`head_name` / `head_id`), resolving
    ///   worktree/submodule gitlinks, packed refs, and detached HEAD.
    /// - Dirty flag comes from the raw porcelain cached in
    ///   [`Self::git_file_statuses_cached`] for *this* column.
    pub fn compute_git_info_fast(&mut self, side: Side) -> Option<String> {
        let repo_root = self.col(side).git_cache.current_repo_root.clone()?;
        let branch = self.cached_head_branch(side, &repo_root);
        self.col_mut(side).git_cache.branch.clone_from(&branch);
        Some(self.branch_with_dirty(side, branch?))
    }

    /// `branch` with `*` after it when the status `side` holds has changes.
    pub(super) fn branch_with_dirty(&self, side: Side, branch: String) -> String {
        let gc = &self.col(side).git_cache;
        // Only trust the raw cache for the dirty marker if it was captured for
        // *this* repo — without the filter a worktree switch left the bar
        // showing the previous worktree's dirty state for a frame.
        let dirty = gc
            .git_status_cache
            .as_ref()
            .filter(|c| Some(&c.repo_root) == gc.current_repo_root.as_ref())
            .is_some_and(|c| !c.entries.is_empty());
        if dirty { format!("{branch}*") } else { branch }
    }

    /// Branch-display string for `repo_root`, memoized by `HEAD`'s mtime in
    /// `side`'s [`super::GitCache::head_branch_cache`] ([`read_head_branch`]).
    fn cached_head_branch(&mut self, side: Side, repo_root: &Path) -> Option<String> {
        let gc = &mut self.col_mut(side).git_cache;
        let (branch, remember) = read_head_branch(
            repo_root,
            gc.current_gitdir.as_deref(),
            gc.head_branch_cache.as_ref(),
        );
        if remember.is_some() {
            gc.head_branch_cache = remember;
        }
        branch
    }

    /// The 1 Hz poll's freshness key for `side`, read on this thread, so not for
    /// the running loop, whose looks take theirs ([`super::GitLook`]) —
    /// [`crate::git::status::poll_key`] over the `current_gitdir` /
    /// `current_config_path` resolved once at chdir, so this never opens gix;
    /// it's pure `lstat` + `modified()`.
    ///
    /// SPYC-TRAP(git-poll-key-single-source): the walk that fills the cache
    /// stamps its result with the same fn — keep them one function.
    pub(super) fn compute_git_mtime_key_fast(
        &self,
        side: Side,
    ) -> Option<(std::time::SystemTime, std::time::SystemTime)> {
        let gc = &self.col(side).git_cache;
        crate::git::status::poll_key(
            gc.current_gitdir.as_deref()?,
            gc.current_config_path.as_deref(),
        )
    }

    /// Set `side`'s `current_repo_root` and what follows from it
    /// ([`RepoPlace`]). Early-returns when the repo root is unchanged, so the
    /// gix repo-open only fires when actually crossing into a different repo.
    pub(super) fn set_repo_root(&mut self, side: Side, repo_root: Option<PathBuf>) {
        if self.col(side).git_cache.current_repo_root == repo_root {
            return;
        }
        let place = repo_root.as_deref().map_or_default(RepoPlace::read);
        self.enter_repo(side, repo_root, place);
    }

    /// Set `side`'s repo root and its already resolved `place` together, so
    /// they never drift, and forget the last repo's exclude files. A no-op when
    /// the root is unchanged.
    pub(super) fn enter_repo(&mut self, side: Side, repo_root: Option<PathBuf>, place: RepoPlace) {
        let gc = &mut self.col_mut(side).git_cache;
        if gc.current_repo_root == repo_root {
            return;
        }
        gc.current_repo_root = repo_root;
        gc.current_gitdir = place.gitdir;
        gc.current_config_path = place.config_path;
        gc.worktree_locked = place.locked;
        gc.excludes = Stamp::default();
        gc.branch = None;
        gc.looked_at = None;
    }

    /// Resolve + cache `side`'s active repo root (and gitdir) for `canonical`,
    /// for a column that didn't get there by opening a folder
    /// ([`Self::install_folder`]).
    pub fn update_repo_root(&mut self, side: Side, canonical: &Path) {
        let repo_root = find_repo_root(canonical);
        self.drop_status_of_another_repo(side, repo_root.as_deref());
        self.set_repo_root(side, repo_root);
    }

    /// Wipe the raw-status cache when `side` crosses into a *different* repo
    /// (worktree switch), so the dirty marker doesn't briefly reflect the
    /// previous worktree.
    pub(super) fn drop_status_of_another_repo(&mut self, side: Side, repo_root: Option<&Path>) {
        let gc = &mut self.col_mut(side).git_cache;
        if let Some(root) = repo_root
            && gc
                .git_status_cache
                .as_ref()
                .is_some_and(|c| c.repo_root != root)
        {
            gc.git_status_cache = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::app::state::Side;
    use std::path::Path;

    #[test]
    fn working_tree_event_flags_rewalk_for_the_owning_column() {
        let dir = std::env::temp_dir().join("spyc-flag-rewalk-test");
        let _ = std::fs::create_dir_all(&dir);
        let mut app = App::test_app(dir.clone());
        // A path inside the column's tree forces its next poll to re-walk —
        // this is what converges an UNFOCUSED column after a working-tree edit
        // the mtime short-circuit can't see.
        assert!(
            app.state
                .flag_worktree_rewalk_for_path(&dir.join("src/lib.rs"))
        );
        assert!(
            app.state.col(Side::Left).git_cache.pending_worktree_rewalk,
            "an in-tree edit flags the column for a forced re-walk"
        );

        // A path outside every column's tree flags nothing (and doesn't churn
        // the flag back on).
        app.state
            .col_mut(Side::Left)
            .git_cache
            .pending_worktree_rewalk = false;
        assert!(
            !app.state
                .flag_worktree_rewalk_for_path(Path::new("/nowhere/near/here"))
        );
        assert!(!app.state.col(Side::Left).git_cache.pending_worktree_rewalk);
    }
}

#[cfg(test)]
mod config_key_tests {
    use crate::app::App;
    use crate::app::state::Side;
    use crate::git::test_support::run_git;

    /// A git-config change must invalidate the status cache.
    ///
    /// It reports through the *same* mtime key as HEAD, so this asserts the
    /// key moves at all — which is what makes the 1 Hz poll re-walk instead of
    /// short-circuiting. Without it a repo flipped to `core.bare` reports
    /// clean forever: gix sees no worktree, spyc caches "no changes", and
    /// neither `index` nor `HEAD` ever moves to say otherwise.
    #[test]
    fn a_config_change_moves_the_status_cache_key() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = std::fs::canonicalize(tmp.path())
            .expect("canonical")
            .join("r");
        std::fs::create_dir(&repo).expect("mkdir");
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "one\n").expect("write");
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);

        let mut app = App::test_app(repo.clone());
        app.state.update_repo_root(Side::Left, &repo);
        let before = app
            .state
            .compute_git_mtime_key_fast(Side::Left)
            .expect("key resolves in a repo");

        // Filesystem mtime granularity is coarse enough that an immediate
        // write can land in the same tick; nudge past it.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        run_git(&repo, &["config", "spyc.probe", "changed"]);

        let after = app
            .state
            .compute_git_mtime_key_fast(Side::Left)
            .expect("key still resolves");
        assert_ne!(
            before, after,
            "a config write must move the key — otherwise the poll short-circuits \
             on a stale status answer and markers never come back"
        );
    }

    /// #2558: a line added to or taken from an exclude file, or the file's own
    /// removal, shows in the markers at the next poll, though no file in the
    /// worktree changed. In a linked worktree the file is the shared one.
    #[test]
    fn a_change_to_the_exclude_file_reaches_the_markers() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(tmp.path()).expect("canonical");
        let (repo, linked) = (base.join("r"), base.join("linked"));
        std::fs::create_dir(&repo).expect("mkdir");
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(repo.join("a.txt"), "one\n").expect("write");
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "c1"]);
        let linked_arg = linked.to_str().expect("utf-8");
        run_git(&repo, &["worktree", "add", "-q", "-b", "side", linked_arg]);

        let own = base.join("own-excludes");
        let named = own.to_str().expect("utf-8").to_owned();
        for (tree, file) in [
            (&repo, repo.join(".git/info/exclude")),
            (&linked, repo.join(".git/info/exclude")),
            (&repo, own),
        ] {
            if file.ends_with("own-excludes") {
                run_git(&repo, &["config", "core.excludesFile", &named]);
            }
            std::fs::write(tree.join("scratch.txt"), "x\n").expect("write");
            let mut app = App::test_app(tree.clone());
            app.state.update_repo_root(Side::Left, tree);
            let marked = |app: &mut App| {
                // Past the file times' granularity.
                std::thread::sleep(std::time::Duration::from_millis(50));
                app.state.refresh_git_state();
                app.state.cur().git.files.contains_key("scratch.txt")
            };
            assert!(marked(&mut app), "premise: {} is new", tree.display());
            std::fs::write(&file, "scratch.txt\n").expect("write");
            assert!(!marked(&mut app), "excluded in {}", file.display());
            std::fs::write(&file, "# nothing\n").expect("write");
            assert!(marked(&mut app), "let go in {}", file.display());
            std::fs::write(&file, "scratch.txt\n").expect("write");
            assert!(!marked(&mut app), "excluded again in {}", file.display());
            std::fs::remove_file(&file).expect("remove");
            assert!(marked(&mut app), "{} removed", file.display());
        }
    }
}
