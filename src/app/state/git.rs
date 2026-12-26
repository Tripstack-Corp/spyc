//! `AppState` git display/cache state: status refresh, the cached-status
//! lookup, fast info/mtime probes, and repo-root resolution. Split from
//! `state` verbatim.
//!
//! Git state is **per-column** (`Commander.git` + `Commander.git_cache`): each
//! file-commander resolves its own repo/worktree, so `b` in a different
//! worktree shows its own markers and the two columns never collide on a single
//! generation. These methods take a `Side` and operate on `self.col(side)`; the
//! orchestrators (`refresh_git_state`) iterate `active_sides()`.

use std::path::Path;

use super::{AppState, GitStatusCache, Side, WatchReach};

use super::find_repo_root;

impl AppState {
    /// Re-poll git state for **every** active column, rebuilding each column
    /// whose git actually changed. The 1 Hz safety-net poll (see
    /// [`Self::refresh_git_state_for`] for the per-column mechanics + the mtime
    /// short-circuit). Returns `true` iff any column's git changed.
    pub fn refresh_git_state(&mut self) -> bool {
        // Each column's rebuild is addressed to ITS side. The row cache is per
        // column, keyed on that column's own `list_generation`, so one
        // `cur()`-targeted rebuild left the other column drawing stale markers
        // until something else happened to bump its generation.
        let mut any = false;
        for side in self.active_sides() {
            let changed = self.refresh_git_state_for(side);
            if changed {
                self.rebuild_rows_for(side);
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
    /// ([`Self::refresh_git_state_for`]) can't see such a change (no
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
    /// after the walk it has under way.
    fn walk_where(&mut self, wanted: impl Fn(&Self, Side) -> bool) -> bool {
        let mut any = false;
        for side in self.active_sides() {
            if !wanted(self, side) {
                continue;
            }
            self.col_mut(side).git_cache.pending_worktree_rewalk = true;
            let changed = self.refresh_git_state_for(side);
            if changed {
                self.rebuild_rows_for(side);
            }
            any |= changed;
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

    /// Re-poll one column's git state (`git.info` + `git.files`) and update only
    /// if it changed. Returns `true` iff that column was different. Does NOT
    /// rebuild rows — the [`Self::refresh_git_state`] orchestrator does that once
    /// across all columns.
    ///
    /// **Mtime short-circuit.** Before the gix status walk + branch read, stat
    /// `.git/index` + `.git/HEAD` and compare against this column's cache from
    /// the last successful call. When both match, the inputs to `git status` are
    /// bit-identical and we return false immediately — on a 100k-file tree the
    /// walk costs real CPU, so skipping it on the idle path drops background load
    /// to near zero. The cache is intentionally scoped to *this* poll; the
    /// event-driven `refresh_listing` path never consults it (working-tree edits
    /// move file mtimes but NOT `.git/index`/`HEAD`, so a hit there would miss
    /// the ` M filename` markers refresh exists to surface).
    pub(super) fn refresh_git_state_for(&mut self, side: Side) -> bool {
        self.read_worktree_lock(side);
        let key = self.compute_git_mtime_key_fast(side);
        // A throttled working-tree change (refresh_listing deferred its
        // invalidation) forces a re-walk: the mtime key can't see an unstaged
        // edit, so honouring this flag is the only thing that converges a stale
        // ` ~`/clean marker without waiting for a chdir.
        let force_rewalk = self.take_rewalk(side);
        let settled =
            !force_rewalk && key.is_some() && key == self.col(side).git_cache.git_poll_cache;
        if settled && !self.excludes_need_a_walk(side) {
            return false;
        }
        // A re-walk is warranted (mtime moved, or `force_rewalk` — a working-tree
        // edit the mtime key can't see). `git_file_statuses_cached` hands it to
        // the background worker and returns the CURRENT (stale-but-same-repo)
        // markers rather than blanking the cache, so the dirty star + gutter hold
        // steady until `apply_git_worker_result` swaps in the fresh walk. Nulling
        // here is what made the status bar flicker under worktree churn.
        let listing_dir = self.col(side).listing.dir.clone();
        let new_git_files =
            self.git_file_statuses_cached(side, &listing_dir, force_rewalk || settled);
        let new_git_info = self.compute_git_info_fast(side);
        // Stash on success so the next idle poll skips the subprocesses.
        self.col_mut(side).git_cache.git_poll_cache = key;
        if new_git_info == self.col(side).git.info && new_git_files == self.col(side).git.files {
            return false;
        }
        self.col_mut(side).git.set(new_git_info, new_git_files);
        true
    }

    /// Whether an exclude file changed since the walk `side` shows, which its
    /// key can't tell. The worker looks, and walks if one did: the user's own
    /// may be on a mount that doesn't answer, so this thread reads none (#2558).
    /// With no worker the look is made here, as the walk is.
    fn excludes_need_a_walk(&mut self, side: Side) -> bool {
        let available = self.git_worker_available;
        let project = self.active;
        let cache = &mut self.col_mut(side).git_cache;
        if !available {
            return !cache.excludes.is_current();
        }
        cache.look_at_excludes(project, side);
        false
    }

    /// Whether `side`'s cached statuses are `repo_root`'s, walked at the key its
    /// files have now.
    fn git_status_cache_is_current(&self, side: Side, repo_root: &Path) -> bool {
        let key = self.compute_git_mtime_key_fast(side);
        let cached = self.col(side).git_cache.git_status_cache.as_ref();
        cached
            .is_some_and(|c| c.repo_root == repo_root && key == Some((c.index_mtime, c.head_mtime)))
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
    pub fn git_file_statuses_cached(
        &mut self,
        side: Side,
        canonical: &Path,
        force: bool,
    ) -> std::collections::HashMap<String, crate::ui::list_view::GitFileStatus> {
        let Some(repo_root) = self.col(side).git_cache.current_repo_root.clone() else {
            // Not in a repo — nothing to do, no cache to maintain.
            return std::collections::HashMap::new();
        };
        // Decide whether to reuse the cached raw output.
        let reuse = self.git_status_cache_is_current(side, &repo_root);
        if force || !reuse {
            let mtimes = self.compute_git_mtime_key_fast(side);
            // A walk is needed. The `git status` spawn walks the entire index
            // (200-500 ms on a ~110k-file repo) and would block the UI thread,
            // so hand it to the background worker (stamped with this column's
            // `side` + generation so the result routes back to the right column
            // and stale results are discarded) and fall through to return the
            // CURRENT cache below — the display holds steady until the walk lands
            // (`apply_git_worker_result`). Returning an empty map / nulling here
            // flickers the dirty star + gutter for the ~1 poll the walk takes
            // under worktree churn.
            self.col_mut(side).git_cache.walked_here = true;
            if self.git_worker_available {
                let project = self.active;
                self.col_mut(side)
                    .git_cache
                    .ask_for_a_walk(repo_root, project, side);
            } else {
                // No worker (tests, App::new bootstrap) — walk synchronously and
                // refill in-band; the fresh entries are immediate, no async
                // window to flicker.
                let c = self.col_mut(side);
                c.git_cache.git_status_cache = None;
                c.git_cache.excludes = crate::git::excludes::Stamp::of(&repo_root);
                if let Some(entries) = crate::git::status::repo_status(&repo_root)
                    && let Some((index_mtime, head_mtime)) = mtimes
                {
                    self.col_mut(side).git_cache.git_status_cache = Some(GitStatusCache {
                        repo_root: repo_root.clone(),
                        index_mtime,
                        head_mtime,
                        entries,
                    });
                }
            }
        }
        // Re-filter the cached repo-wide entries to this listing dir's prefix — no
        // repo re-walk needed (the cache survives chdir within the repo). On the
        // async path this is the previous (stale-but-same-repo) snapshot; with no
        // cache yet (first walk / just switched repos) it's empty — the correct
        // "nothing to show yet".
        let Some(cache) = self.col(side).git_cache.git_status_cache.as_ref() else {
            return std::collections::HashMap::new();
        };
        let prefix = canonical
            .strip_prefix(&cache.repo_root)
            .unwrap_or(Path::new(""))
            .to_string_lossy()
            .into_owned();
        crate::git::status::map_to_listing(&cache.entries, &prefix)
    }

    /// Compute `side`'s `git_info` display string (`main`, `main*`, `abc1234`,
    /// or `None` outside a repo) from cached state without spawning any
    /// subprocesses.
    ///
    /// - Branch comes from gix (`head_name` / `head_id`), resolving
    ///   worktree/submodule gitlinks, packed refs, and detached HEAD.
    /// - Dirty flag comes from the raw porcelain cached in
    ///   [`Self::git_file_statuses_cached`] for *this* column.
    pub fn compute_git_info_fast(&mut self, side: Side) -> Option<String> {
        let repo_root = self.col(side).git_cache.current_repo_root.clone()?;
        let branch = self.cached_head_branch(side, &repo_root)?;
        // Only trust the raw cache for the dirty marker if it was captured for
        // *this* repo — without the filter a worktree switch left the bar
        // showing the previous worktree's dirty state for a frame.
        let dirty = self
            .col(side)
            .git_cache
            .git_status_cache
            .as_ref()
            .filter(|c| c.repo_root == repo_root)
            .is_some_and(|c| !c.entries.is_empty());
        Some(if dirty { format!("{branch}*") } else { branch })
    }

    /// Branch-display string for `repo_root`, memoized by `HEAD`'s mtime in
    /// `side`'s [`super::GitCache::head_branch_cache`] so `gix::open` only fires
    /// when `HEAD` is rewritten (checkout / branch-switch / detached-HEAD
    /// commit). When `HEAD` can't be stat'd we skip the cache and re-resolve.
    fn cached_head_branch(&mut self, side: Side, repo_root: &Path) -> Option<String> {
        let head_mtime = self
            .col(side)
            .git_cache
            .current_gitdir
            .as_ref()
            .and_then(|d| std::fs::metadata(d.join("HEAD")).ok())
            .and_then(|m| m.modified().ok());
        if let Some(mtime) = head_mtime
            && let Some((cached_root, cached_mtime, branch)) =
                self.col(side).git_cache.head_branch_cache.as_ref()
            && cached_root == repo_root
            && *cached_mtime == mtime
        {
            return Some(branch.clone());
        }
        let branch = crate::git::discovery::head_branch(repo_root)?;
        if let Some(mtime) = head_mtime {
            self.col_mut(side).git_cache.head_branch_cache =
                Some((repo_root.to_path_buf(), mtime, branch.clone()));
        }
        Some(branch)
    }

    /// The hot-path (1 Hz poll) freshness key for `side` —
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

    /// Set `side`'s `current_repo_root` and the derived `current_gitdir`
    /// together so they never drift. The gitdir resolution (gix) follows a
    /// linked worktree's `.git` *file* to its real gitdir. Early-returns when
    /// the repo root is unchanged, so the gix repo-open only fires when actually
    /// crossing into a different repo.
    pub(super) fn set_repo_root(&mut self, side: Side, repo_root: Option<std::path::PathBuf>) {
        if self.col(side).git_cache.current_repo_root == repo_root {
            return;
        }
        // Resolve the gitdir before borrowing `col_mut` (it doesn't touch self).
        let gitdir = repo_root.as_deref().and_then(crate::git::discovery::gitdir);
        let config_path = gitdir
            .as_deref()
            .and_then(crate::git::discovery::shared_config_path);
        let c = self.col_mut(side);
        c.git_cache.current_config_path = config_path;
        c.git_cache.excludes = crate::git::excludes::Stamp::default();
        c.git_cache.current_gitdir = gitdir;
        c.git_cache.current_repo_root = repo_root;
        self.read_worktree_lock(side);
    }

    /// Read whether `side`'s worktree is locked into its git cache, where the
    /// git segment's menu looks. A lock is a file beside the gitdir's `HEAD`,
    /// so the poll's mtime key can't see one come or go: it is read on every
    /// poll, one `stat`, before the key short-circuits.
    fn read_worktree_lock(&mut self, side: Side) {
        let locked = self
            .col(side)
            .git_cache
            .current_gitdir
            .as_deref()
            .is_some_and(crate::git::worktree::is_locked);
        self.col_mut(side).git_cache.worktree_locked = locked;
    }

    /// Resolve + cache `side`'s active repo root (and gitdir) for `canonical`,
    /// called on every chdir of that column. Also wipes the raw-status cache
    /// when crossing into a *different* repo (worktree switch), so the dirty
    /// marker doesn't briefly reflect the previous worktree.
    pub fn update_repo_root(&mut self, side: Side, canonical: &Path) {
        let repo_root = find_repo_root(canonical);
        if let Some(new_root) = repo_root.as_ref()
            && let Some(c) = self.col(side).git_cache.git_status_cache.as_ref()
            && &c.repo_root != new_root
        {
            self.col_mut(side).git_cache.git_status_cache = None;
        }
        self.set_repo_root(side, repo_root);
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
