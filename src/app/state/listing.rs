//! `AppState` directory listing + navigation: row rebuild, temp filter,
//! refresh, and chdir/change_dir/climb. Split from `state` verbatim.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::fs::{Entry, Listing};
use crate::state::Cursor;

use crate::app::{Effect, Matcher, RowData, View, row_from_entry};

use super::{AppState, Side};

use super::format_age;

impl AppState {
    pub fn focus_on_path(&mut self, path: &Path) {
        if let Some(i) = self.cur().rows.iter().position(|r| r.path == path) {
            self.cur_mut().cursor.index = i;
        }
    }

    /// Rebuild the FOCUSED column's rows. A caller that already knows WHICH
    /// column changed must use [`Self::rebuild_rows_for`]: the render-side row
    /// cache is keyed per column on its own `list_generation`, so rebuilding
    /// `cur()` for a change in the other column leaves that column drawing
    /// whatever markers its cache was built with.
    pub fn rebuild_rows(&mut self) {
        self.rebuild_rows_for(self.focused_side());
    }

    /// [`Self::rebuild_rows`], with the cursor kept on the file it was on
    /// while that file is still listed, else on its row, clamped. The listing
    /// changed under the user (a refresh, a sort), and a row number alone
    /// would land the cursor, and the next `dd`, on another file (#62).
    pub fn rebuild_rows_keeping_cursor(&mut self) {
        self.rebuild_rows_keeping_cursor_for(self.focused_side());
    }

    /// [`Self::rebuild_rows_keeping_cursor`] for one specific column. A row
    /// with an id is left to [`Self::rebuild_rows_for`], which follows the id:
    /// its path may be another row's too.
    pub fn rebuild_rows_keeping_cursor_for(&mut self, side: Side) {
        let col = self.col(side);
        let at = col.rows.get(col.cursor.index);
        let at = at.filter(|row| row.entry_id.is_none());
        let at = at.map(|row| row.path.clone());
        self.rebuild_rows_for(side);
        let col = self.col_mut(side);
        if let Some(i) = at.and_then(|at| col.rows.iter().position(|r| r.path == at)) {
            col.cursor.index = i;
        }
    }

    /// Show in every open column what the mounts hold now: one inside an
    /// archive is re-listed from its index, and any other has its rows rebuilt,
    /// as the row of an archive with unwritten changes is marked. Nothing on
    /// disk is read, so it runs beside [`Self::refresh_listing`], which reads
    /// the focused column's directory and leaves the other column alone.
    pub fn show_mounts(&mut self) {
        for side in self.active_sides() {
            let dir = &self.col(side).listing.dir;
            let inside = self
                .mounts
                .resolve(dir)
                .map(|(mount, inner)| mount.listing_for(&inner));
            if let Some(listing) = inside {
                self.install_listing(side, listing);
            }
            self.rebuild_rows_keeping_cursor_for(side);
        }
    }

    /// `archive` was written and read again: each open column in it stays in its
    /// folder, or, where the write removed that, goes to the nearest above.
    pub fn keep_columns_in(&mut self, archive: &Path) {
        for side in self.active_sides() {
            let Some(index) = self.mounts.get(archive).map(|mount| &mount.index) else {
                return;
            };
            let Some(was) = index.inner_of(&self.col(side).listing.dir) else {
                continue;
            };
            let mut there = was.as_str();
            while !index.is_dir(there) {
                there = there.rsplit_once('/').map_or("", |(above, _)| above);
            }
            if there != was {
                let to = index.mount_path(there);
                self.chdir_into_mount(side, &to);
            }
        }
    }

    /// Rebuild one specific column's rows and bump its `list_generation`. In
    /// the graveyard and the inventory the cursor stays on its entry, by id;
    /// in a directory, or once that entry is gone, on its row number.
    pub fn rebuild_rows_for(&mut self, side: Side) {
        let was_at = self.col(side).cursor.index;
        let was_on = self.col(side).rows.get(was_at);
        let was_on = was_on.and_then(|row| row.entry_id.clone());
        self.col_mut(side).list_generation = self.col(side).list_generation.wrapping_add(1);
        self.col_mut(side).rows = match self.col(side).view {
            View::Dir => self.build_dir_rows(side),
            View::Inventory => self
                .inventory
                .items()
                .map(|item| RowData {
                    path: item.orig_path.clone(),
                    display: format!(
                        "{}  ← {}",
                        item.filename,
                        item.orig_path.parent().unwrap_or(Path::new("/")).display()
                    ),
                    kind: crate::fs::EntryKind::File,
                    deleted: false,
                    entry_id: Some(item.id.clone()),
                })
                .collect(),
            View::Graveyard => self
                .graveyard
                .iter()
                .map(|e| {
                    let glyph = match e.kind {
                        crate::state::graveyard::EntryKind::File => "[f]",
                        crate::state::graveyard::EntryKind::Dir => "[d]",
                        crate::state::graveyard::EntryKind::Symlink => "[l]",
                    };
                    let parent = e
                        .orig_path
                        .parent()
                        .map_or_else(|| "/".to_string(), |p| p.display().to_string());
                    let count_tag = if matches!(e.kind, crate::state::graveyard::EntryKind::Dir)
                        && e.file_count > 0
                    {
                        format!(" ({} files)", e.file_count)
                    } else {
                        String::new()
                    };
                    let age = format_age(e.timestamp);
                    let kind = match e.kind {
                        crate::state::graveyard::EntryKind::Dir => crate::fs::EntryKind::Dir,
                        _ => crate::fs::EntryKind::File,
                    };
                    RowData {
                        path: e.orig_path.clone(),
                        display: format!("{glyph} {}{count_tag} ({age})  ← {parent}", e.filename),
                        kind,
                        deleted: false,
                        entry_id: Some(e.id.clone()),
                    }
                })
                .collect(),
        };
        let col = self.col_mut(side);
        if was_on.is_some()
            && let Some(i) = col.rows.iter().position(|r| r.entry_id == was_on)
        {
            col.cursor.index = i;
        }
        let row_count = col.rows.len();
        col.cursor.clamp(row_count);
        self.keep_restored_cursor(side, was_at);
    }

    /// Build the `View::Dir` rows: the on-disk entries (mask-filtered, in the
    /// listing's sort order) plus synthesized "ghost" rows for files gone from
    /// disk that are either git-deleted or freshly removed (`pending_ghosts`),
    /// so a deletion stays visible (the view then renders ghosts struck-through).
    /// Ghosts are interleaved via the listing's own sort so a deleted file sorts
    /// into place — e.g. the source of an unstaged rename sits right next to its
    /// new name under name order.
    fn build_dir_rows(&self, side: Side) -> Vec<RowData> {
        use std::collections::HashSet;

        let masks = &self.col(side).masks;
        let live: Vec<&Entry> = self
            .col(side)
            .listing
            .entries
            .iter()
            .filter(|e| !masks.hides(&e.name))
            .collect();
        let live_names: HashSet<&str> = live.iter().map(|e| e.name.as_str()).collect();

        // Ghost candidates come from two sources, deduped: git-deleted files
        // (`git.files` keys in-dir files by bare basename, dirs by `name/`), and
        // `pending_ghosts` — files the user just removed (`R`) whose off-thread
        // `git status` hasn't landed yet. The latter holds the row struck-through
        // so it doesn't momentarily vanish before the async status re-adds a
        // tracked deletion as a real ghost (the post-`R` list "bounce"). Either
        // way a candidate becomes a ghost only once it's gone from disk and isn't
        // mask-hidden — one still on disk (e.g. `git rm --cached`, or a removal
        // not yet unlinked) keeps its real row.
        let git_deleted = self
            .col(side)
            .git
            .files
            .iter()
            .filter(|(name, st)| !name.ends_with('/') && st.is_deleted())
            .map(|(name, _)| name.as_str());
        let optimistic = self.col(side).pending_ghosts.iter().map(String::as_str);
        let ghost_names: Vec<&str> = git_deleted
            .chain(optimistic)
            .filter(|name| !name.ends_with('/') && !live_names.contains(name) && !masks.hides(name))
            .collect::<HashSet<&str>>()
            .into_iter()
            .collect();

        if ghost_names.is_empty() {
            // Fast path: no deletions to surface — identical to the old behaviour.
            return self
                .apply_temp_filter(side, live.iter().copied().map(row_from_entry).collect());
        }

        // Combine live + ghost placeholders and re-sort with the listing's OWN
        // comparator (a throwaway `Listing` reuses `Listing::sort` verbatim, so
        // the order — and #525's allocation-free sort — can't drift). Ghosts
        // are then identified by name to set the struck-through flag.
        let dir = self.col(side).listing.dir.clone();
        let mut combined: Vec<Entry> = live.iter().map(|&e| e.clone()).collect();
        for name in &ghost_names {
            combined.push(Entry::deleted_placeholder(&dir, name));
        }
        let ghost_set: HashSet<&str> = ghost_names.iter().copied().collect();
        let mut tmp = Listing {
            dir,
            entries: combined,
            truncated: false,
        };
        tmp.sort(self.col(side).sort_order, self.col(side).sort_reversed);
        let rows: Vec<RowData> = tmp
            .entries
            .iter()
            .map(|e| {
                let mut rd = row_from_entry(e);
                rd.deleted = ghost_set.contains(e.name.as_str());
                rd
            })
            .collect();
        self.apply_temp_filter(side, rows)
    }

    /// Re-sort the listing with the current `sort_order` / `sort_reversed` and
    /// rebuild the visible rows. Shared by the `:sort`, `:sort reverse`, and
    /// `:set sort=` command arms, which only differ in how they mutate the
    /// sort state and what they flash.
    pub fn apply_sort(&mut self) {
        let (order, reversed) = (self.cur().sort_order, self.cur().sort_reversed);
        self.cur_mut().listing.sort(order, reversed);
        self.rebuild_rows_keeping_cursor();
    }

    pub fn apply_temp_filter(&self, side: Side, rows: Vec<RowData>) -> Vec<RowData> {
        let Some(ref pattern) = self.col(side).temp_filter else {
            return rows;
        };
        if pattern == "!" {
            rows.into_iter()
                .filter(|r| self.col(side).picks.contains(&r.path))
                .collect()
        } else if pattern == "h" {
            // Harpoon filter — keep entries whose absolute path is
            // in the project's harpoon set (slot paths plus all
            // their ancestor directories). Empty set → empty list.
            rows.into_iter()
                .filter(|r| self.col(side).harpoon_filter_set.contains(&r.path))
                .collect()
        } else if pattern == "git" {
            // Show only entries that appear in `git status` with a
            // non-Clean state. `git_files` keys files by basename and
            // also marks parent directories that contain changes
            // (basename + trailing `/`), so directories show up too —
            // useful for navigating into a subtree with edits. `git_key`
            // strips the executable `*` decoration so exec files match.
            rows.into_iter()
                .filter(|r| {
                    self.col(side)
                        .git
                        .files
                        .get(r.git_key())
                        .copied()
                        .is_some_and(|s| !s.is_clean())
                })
                .collect()
        } else {
            let matcher = Matcher::build(pattern);
            rows.into_iter()
                .filter(|r| matcher.matches(&r.display))
                .collect()
        }
    }

    pub fn refresh_listing(&mut self) {
        // Self-heal first: if a column's cwd was deleted out from under us (an
        // external `git worktree remove` / `rm -rf` / another agent's teardown —
        // anything spyc didn't route through its own `remove_worktree`), snap it
        // back to PROJECT_HOME instead of leaving it stranded on a dead path with
        // stale rows. Checks both columns (cheap `is_dir` stats); no-op when none
        // is orphaned. Runs here because every fs-event / poll refresh lands in
        // this method, so an external deletion is healed on the next refresh.
        self.reset_orphaned_columns_to_home();
        // Inside an archive there is nothing on disk to re-read: the rows come
        // from the index, so a refresh rebuilds them (picking up any pending
        // change) and keeps the cursor where it was.
        let dir = self.cur().listing.dir.clone();
        if let Some((mount, inner)) = self.mounts.resolve(&dir) {
            let listing = mount.listing_for(&inner);
            let side = self.focused_side();
            self.install_listing(side, listing);
            self.rebuild_rows_for(side);
            return;
        }
        match Listing::read(&self.cur().listing.dir) {
            Ok(new) => self.apply_refreshed_listing(new),
            Err(e) => {
                crate::spyc_debug!(
                    "refresh_listing: Listing::read({}) failed: {e}",
                    self.cur().listing.dir.display(),
                );
            }
        }
    }

    /// Install a freshly-read `Listing` into `side`, ordered by that column's
    /// sort mode.
    ///
    /// The only place a column's `listing` is assigned. `Listing::read` always
    /// returns name-sorted entries, so an assignment that skips this silently
    /// reverts the user's `sort:mtime` to name while `sort_order` — and the
    /// status bar reading off it — still says mtime.
    fn install_listing(&mut self, side: Side, new: Listing) {
        self.col_mut(side).listing = new;
        let (order, reversed) = (self.col(side).sort_order, self.col(side).sort_reversed);
        self.col_mut(side).listing.sort(order, reversed);
    }

    /// Install an already-read listing into the focused column and bring its
    /// git markers + rows up to date — the back half of [`refresh_listing`],
    /// shared with the off-thread watcher refresh (`App::spawn_listing_refresh`,
    /// which does the heavy `Listing::read` on a worker and then calls this with
    /// the focused column's freshly-read `Listing`). The caller guarantees `new`
    /// is for the focused column's current dir (the sync path reads it inline;
    /// the async path staleness-checks `list_generation` before calling).
    pub fn apply_refreshed_listing(&mut self, new: Listing) {
        self.install_listing(self.focused_side(), new);
        // Event-driven refresh touches the FOCUSED column's git. With
        // dual fs-watch (PR D) both columns' trees + gitdirs fire
        // events, so the focused column refreshes here on its own edits;
        // `.git` index/HEAD events refresh BOTH columns via the
        // git-event path (`refresh_git_state`). A non-focused column's
        // working-tree edits still wait for the 1 Hz poll.
        let side = self.focused_side();
        // Refresh the top-bar branch/dirty string too — without
        // this the bar stays on `main` after edits and only
        // updates when the user changes directories. Event-
        // driven refresh would normally invalidate the raw
        // cache (file mtimes moved but `.git/index` may not
        // have — and we need fresh content for ` ~`
        // markers).
        //
        // But: an active filesystem (claude writing findings, build
        // outputs, IDE auto-saves) can trip `refresh_listing`
        // repeatedly. Throttle the raw-cache invalidation to 1 s so a
        // burst doesn't re-walk `git status` on every event. The 1 Hz
        // safety poll in `refresh_git_state` still catches `.git/index`
        // changes immediately; the only trade-off is up to ~1 s lag in
        // working-tree ` ~` markers for edits within the window.
        let throttle = std::time::Duration::from_secs(1);
        let should_invalidate = self
            .col(side)
            .git_cache
            .last_git_invalidation
            .is_none_or(|t| t.elapsed() >= throttle);
        if should_invalidate {
            self.col_mut(side).git_cache.last_git_invalidation = Some(std::time::Instant::now());
            // This walk reflects the current worktree, so any earlier
            // deferred re-walk is now satisfied.
            self.col_mut(side).git_cache.pending_worktree_rewalk = false;
        } else {
            // Throttled this round — defer the re-walk so the working-tree
            // change can't stay stale. The 1 Hz git poll's mtime
            // short-circuit won't catch it (an unstaged edit moves no
            // `.git/index`/`HEAD` mtime), so flag it for a forced re-walk
            // on the next poll instead of dropping it.
            self.col_mut(side).git_cache.pending_worktree_rewalk = true;
        }
        let dir = self.col(side).listing.dir.clone();
        // `force` a fresh walk when not throttled — a working-tree edit moves no
        // mtime, so the reuse check alone would skip it. The walk runs off-thread
        // and returns the current (stale-but-same-repo) markers, so the gutter
        // holds steady until the fresh result lands rather than blanking.
        let new_git_files = self.git_file_statuses_cached(side, &dir, should_invalidate);
        let new_git_info = self.compute_git_info_fast(side);
        let mut new_keys: Vec<&str> = new_git_files.keys().map(String::as_str).collect();
        new_keys.sort_unstable();
        crate::spyc_debug!(
            "refresh_listing: dir={} git_info: {:?} → {:?}, git_files: {} → {} (new={:?})",
            self.col(side).listing.dir.display(),
            self.col(side).git.info,
            new_git_info,
            self.col(side).git.files.len(),
            new_git_files.len(),
            new_keys,
        );
        self.col_mut(side).git.set(new_git_info, new_git_files);
        self.rebuild_rows_keeping_cursor();
    }

    /// Ready every column of the active project to be re-read, and flag each
    /// for a git re-walk, which the next [`Self::refresh_git_state`] makes: a
    /// switch does this for a project neither the watcher nor the poll looked
    /// at while the user was away (#99). A column whose directory has gone is
    /// sent home first, as a refresh does, and one inside an archive is
    /// re-listed now from its index. Returns the directories left for a worker
    /// to read ([`Self::apply_relisted_columns`]).
    pub fn relist_columns(&mut self) -> Vec<(Side, PathBuf)> {
        self.reset_orphaned_columns_to_home();
        let mut reads = Vec::new();
        for side in self.active_sides() {
            self.col_mut(side).git_cache.pending_worktree_rewalk = true;
            let dir = self.col(side).listing.dir.clone();
            if let Some((mount, inner)) = self.mounts.resolve(&dir) {
                let listing = mount.listing_for(&inner);
                self.install_listing(side, listing);
                self.rebuild_rows_for(side);
            } else {
                reads.push((side, dir));
            }
        }
        reads
    }

    /// Install the listings a worker read for [`Self::relist_columns`], each
    /// in its column if that column is still in the directory read. The
    /// directory, not `list_generation`, is the check: a git result landing
    /// first rebuilds the column's rows and bumps it. An install bumps it too,
    /// so a watcher read started before the switch is either replaced (it
    /// landed first) or dropped (it lands after). Returns whether any was
    /// installed.
    pub fn apply_relisted_columns(
        &mut self,
        reads: Vec<(Side, PathBuf, Result<Listing, String>)>,
    ) -> bool {
        let mut installed = false;
        for (side, dir, result) in reads {
            if self.get_col(side).is_none_or(|c| c.listing.dir != dir) {
                continue;
            }
            match result {
                Ok(listing) => {
                    self.install_listing(side, listing);
                    self.rebuild_rows_keeping_cursor_for(side);
                    installed = true;
                }
                Err(e) => crate::spyc_debug!("relist: reading {side:?}'s directory failed: {e}"),
            }
        }
        installed
    }

    pub fn chdir(&mut self, path: &Path) -> Result<()> {
        self.chdir_side(self.focused_side(), path)
    }

    /// `chdir`, but targeting a SPECIFIC column rather than always the focused
    /// one. `prev_dir` and frecency are *focused-column* concerns, so they move
    /// only when `side` IS the focused column — resetting a background column
    /// (e.g. `b` after its worktree is removed) must not yank the back-nav
    /// history out from under the focused one. `chdir` is the
    /// `side == focused_side()` case, behaviour-for-behaviour. In a project an
    /// agent drives in the background (`in_background`, #99) even the focused
    /// column leaves frecency alone: it is the user's.
    ///
    /// A relative `path` starts from the column's own directory. The process cwd
    /// is the loop's: `App::settle_process_cwd` brings it to the focused column.
    pub fn chdir_side(&mut self, side: Side, path: &Path) -> Result<()> {
        let path = &self.col(side).listing.dir.join(path);
        // A path inside a mounted archive is virtual — there is no directory to
        // canonicalize and nothing to `chdir` into, since the "directory" is a
        // file. `chdir_into_mount` builds the listing from the index instead,
        // found by the form the mount is keyed by.
        let at = crate::paths::canonical_mount_path(path);
        if self.chdir_into_mount(side, &at) {
            return Ok(());
        }
        let canonical =
            std::fs::canonicalize(&at).with_context(|| format!("resolving {}", path.display()))?;
        let new_listing = Listing::read(&canonical)?;
        // A change is heard beneath the folder the column stands in, and there
        // only as far down as it is watched. One anywhere else in the
        // repository, or before the column came to it, went unheard.
        let missed =
            self.misses_beneath(side) || !canonical.starts_with(&self.col(side).listing.dir);
        let focused = self.focused_side() == side;
        let users = focused && !self.in_background;
        if focused && self.col(side).listing.dir != canonical {
            self.active_project_mut().prev_dir = Some(self.col(side).listing.dir.clone());
        }
        // If the directory had more than `MAX_ENTRIES`, the read
        // stopped early. Surface that to the user with a flash so a
        // partial listing isn't mistaken for the whole picture — the
        // alternative was the pre-fix behaviour of hanging the event
        // loop for many seconds on a 1M-entry tmp dir.
        if new_listing.truncated {
            self.flash_info(format!(
                "listing capped at {} entries — directory has more",
                crate::fs::listing::MAX_ENTRIES
            ));
        }
        self.install_listing(side, new_listing);
        // Resolve + cache the repo root for the new dir *before* the git
        // calls below so they see the right root on the first run after chdir.
        self.update_repo_root(side, &canonical);
        // Refill the raw-status cache (if needed) before computing
        // branch/dirty — `compute_git_info_fast` reads `dirty` off
        // the cached raw output, so it must be current. It isn't where a
        // change was missed; the worker walks again, one walk at a time.
        let cache = &mut self.col_mut(side).git_cache;
        cache.walked_here = false;
        cache.pending_worktree_rewalk |= missed;
        let force = self.take_rewalk(side);
        let files = self.git_file_statuses_cached(side, &canonical, force);
        let info = self.compute_git_info_fast(side);
        self.col_mut(side).git.set(info, files);
        // Cache key from the cached repo root — no subprocess. The
        // chdir implicitly switched repos if the new tree has a
        // different `.git/`, so seed the cache here rather than wait
        // for the next 1 Hz poll to detect the mismatch.
        let key = self.compute_git_mtime_key_fast(side);
        self.col_mut(side).git_cache.git_poll_cache = key;
        self.col_mut(side).picks.clear();
        self.col_mut(side).temp_filter = None;
        // Optimistic-delete ghosts are keyed by bare basename within the OLD
        // dir; carrying them across a chdir would ghost a same-named file in the
        // new dir. The new dir's own git status governs ghosts here.
        self.col_mut(side).pending_ghosts.clear();
        self.col_mut(side).cursor = Cursor::new();
        self.col_mut(side).view = View::Dir;
        self.rebuild_rows_for(side);
        if users {
            self.frecency.record(&canonical);
        }
        Ok(())
    }

    /// Move `side` to a directory inside a mounted archive, or report `false`
    /// when `path` isn't in one.
    ///
    /// Deliberately *not* a `chdir`: the process cwd stays where it was, because
    /// the mount root is a regular file and no OS can make it a working
    /// directory. Everything a real chdir resets — picks, the temp filter,
    /// ghosts, the cursor — resets here too, so entering an archive behaves like
    /// entering a directory. Git state is cleared rather than computed: a member
    /// has no history, and discovery from a virtual path would climb out of the
    /// archive and report whatever repository happens to hold it.
    fn chdir_into_mount(&mut self, side: Side, path: &Path) -> bool {
        let Some((mount, inner)) = self.mounts.resolve(path) else {
            return false;
        };
        let listing = mount.listing_for(&inner);
        let truncated = listing.truncated;
        let focused = self.focused_side() == side;
        if focused && self.col(side).listing.dir != listing.dir {
            self.active_project_mut().prev_dir = Some(self.col(side).listing.dir.clone());
        }
        self.install_listing(side, listing);
        self.col_mut(side)
            .git
            .set(None, std::collections::HashMap::new());
        self.col_mut(side).git_cache.current_repo_root = None;
        self.col_mut(side).picks.clear();
        self.col_mut(side).temp_filter = None;
        self.col_mut(side).pending_ghosts.clear();
        self.col_mut(side).cursor = Cursor::new();
        self.col_mut(side).view = View::Dir;
        self.rebuild_rows_for(side);
        if truncated {
            self.flash_info(format!(
                "archive index capped at {} members — it has more",
                self.col(side).listing.entries.len()
            ));
        }
        true
    }

    /// Snap any column (A or B) whose cwd no longer exists back to a real
    /// directory with a flash, rather than stranding it on a deleted path.
    /// Cause-agnostic: covers a worktree torn down by spyc's own
    /// `remove_worktree`/`clean_worktree`, **and** one removed out from under us
    /// externally (a raw `git worktree remove`, `rm -rf`, or another agent) —
    /// the latter is caught because [`Self::refresh_listing`] calls this on every
    /// refresh. Target is PROJECT_HOME when it's still a directory; if PROJECT_HOME
    /// is unset or itself gone, falls back to the orphaned dir's nearest existing
    /// ancestor (worst case `/`) so the heal is **never** a no-op — a column is
    /// always moved to somewhere real. No-op only when no column is orphaned.
    /// (The `remove_worktree`/`clean_worktree` MCP flow no longer refuses a
    /// worktree a column is in — it relies on this.)
    pub fn reset_orphaned_columns_to_home(&mut self) {
        let home = self.active_project().home.clone().filter(|h| h.is_dir());
        for side in self.active_sides() {
            let orphaned = self.col(side).listing.dir.clone();
            if orphaned.is_dir() {
                continue; // still a valid directory — leave it
            }
            // A path inside a mounted archive is *supposed* to look like a
            // non-directory: the mount root is a file. Healing it would eject the
            // column from the archive on the next refresh, and so would healing one
            // whose archive is only being read again (#2596).
            if self.mounts.contains(&orphaned) || self.mounts.is_reading_again(&orphaned) {
                continue;
            }
            // Prefer PROJECT_HOME; else the nearest existing ancestor of the
            // dead path (so even a missing PROJECT_HOME can't leave the column
            // stranded). `to_home` only when we actually used PROJECT_HOME, so
            // the flash doesn't claim "project home" for an ancestor landing.
            let (target, to_home) = match &home {
                Some(h) => (h.clone(), true),
                None => (nearest_existing_ancestor(&orphaned), false),
            };
            if self.chdir_side(side, &target).is_ok() {
                self.flash_info(if to_home {
                    "directory not found, returning to project home".to_string()
                } else {
                    format!(
                        "directory not found, moved to {}",
                        crate::paths::display_tilde(&target)
                    )
                });
            }
        }
    }

    /// Execute an [`Effect::ChangeDir`]: `chdir`, then on success focus
    /// `focus` (by path) and flash `on_ok`; on failure flash
    /// `"{err_prefix}: {e}"`. The single implementation shared by the
    /// `run_effects` executor (the pure-Model `apply()` Action arms route
    /// their chdirs through it via the deferred effect) — kept on `AppState`
    /// so its behaviour is unit-testable without a `Tui`. Impure App-layer
    /// callers that need bespoke post-chdir work (harpoon / finder /
    /// inventory) stay on `chdir` directly.
    pub fn change_dir(
        &mut self,
        path: &Path,
        focus: Option<&Path>,
        on_ok: Option<&str>,
        err_prefix: &str,
    ) {
        match self.chdir(path) {
            Ok(()) => {
                if let Some(f) = focus {
                    self.focus_on_path(f);
                }
                if let Some(msg) = on_ok {
                    self.flash_info(msg.to_string());
                }
            }
            // `{e:#}` (anyhow alternate) renders the whole source chain. Plain
            // `{e}` shows only the outermost context, which silently dropped
            // the real cause — e.g. a macOS privacy denial arrived as the
            // unactionable "chdir: reading directory <path>".
            Err(e) => self.flash_error(format!("{err_prefix}: {e:#}")),
        }
    }

    /// `..` / `h` — climb to the parent directory (or leave the inventory
    /// view). MVU Phase 5: the parent chdir is a deferred [`Effect::ChangeDir`]
    /// (returned for the `apply()` arm to emit) so this stays a pure-Model
    /// transition. Focus is by the just-left directory's path — the parent's
    /// row for that child has `r.path == old_dir`, so it lands on the same row
    /// the former by-display-name match did. The inventory-exit branch does no
    /// IO and clamps the cursor itself (it previously relied on `apply()`'s
    /// trailing clamp, which the effect early-return now skips).
    pub fn climb(&mut self) -> Vec<Effect> {
        if self.cur().view == View::Inventory {
            self.cur_mut().view = View::Dir;
            self.rebuild_rows();
            let row_count = self.cur().rows.len();
            self.cur_mut().cursor.clamp(row_count);
            return Vec::new();
        }
        if let Some(parent) = self.cur().listing.dir.parent().map(Path::to_path_buf) {
            let old_dir = self.cur().listing.dir.clone();
            return vec![Effect::ChangeDir {
                path: parent,
                focus: Some(old_dir),
                on_ok: None,
                err_prefix: "chdir",
            }];
        }
        Vec::new()
    }

    // --- Action dispatch (pure-domain arms) ---

    /// Resolve a `:project`/`:startdir` argument to an absolute directory.
    /// Accepts `.` (current listing dir), `~`-expanded paths, absolute paths,
    /// or relative paths (resolved against the listing dir). Rejects files
    /// and non-existent paths with a descriptive error.
    pub fn resolve_dir_arg(&self, arg: &str) -> std::result::Result<PathBuf, String> {
        let target = if arg == "." {
            self.cur().listing.dir.clone()
        } else {
            crate::paths::expand(arg)
        };
        let abs = if target.is_absolute() {
            target
        } else {
            self.cur().listing.dir.join(&target)
        };
        let canon = std::fs::canonicalize(&abs).map_err(|e| e.to_string())?;
        if !canon.is_dir() {
            return Err(format!("not a directory: {}", abs.display()));
        }
        Ok(canon)
    }
}

/// The nearest existing directory at or above `path` — walk up its ancestors
/// and return the first that is a directory. Column dirs are canonicalized
/// (absolute), so the walk terminates at `/` (always a directory); the
/// `unwrap_or` is a belt-and-suspenders for a pathological relative input.
/// Used as the orphaned-column heal target when PROJECT_HOME is also gone, so
/// a column is never left on a dead path.
fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    path.ancestors()
        .find(|p| p.is_dir())
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}
