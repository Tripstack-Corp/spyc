//! The half of opening a folder that changes the Model. Nothing here, or
//! called from here, may touch the disk: a slow one would stop the loop.
//! `state/tests/folder.rs` holds it to that.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::{FolderOnDisk, FolderRead, FolderRequest, KnownRepo, KnownStatus, RepoRead};
use crate::app::View;
use crate::app::state::{AppState, Side};
use crate::state::Cursor;

impl AppState {
    /// The request that opens `path` in `side`. A relative `path` starts from
    /// the column's own directory.
    pub fn folder_request(&self, side: Side, path: &Path) -> FolderRequest {
        let col = self.col(side);
        let cache = &col.git_cache;
        FolderRequest {
            path: col.listing.dir.join(path),
            mounts: self
                .mounts
                .iter()
                .map(|mount| mount.archive().to_path_buf())
                .collect(),
            known: KnownRepo {
                root: cache.current_repo_root.clone(),
                place: cache.place(),
                head: cache.head_branch_cache.clone(),
                status: KnownStatus {
                    of: cache
                        .git_status_cache
                        .as_ref()
                        .map(|held| (held.repo_root.clone(), (held.index_mtime, held.head_mtime))),
                    heard: (!self.misses_beneath(side)).then(|| col.listing.dir.clone()),
                    owed: cache.pending_worktree_rewalk,
                },
            },
            walk: !self.git_worker_available,
        }
    }

    /// Move `side` to a folder a [`FolderRequest`] read. Returns the folder
    /// when it is one on disk: a visit is saved to disk, so recording it is
    /// the caller's.
    ///
    /// Fails, and moves nothing, when the read found a place in an archive that
    /// is no longer mounted.
    pub fn install_folder(&mut self, side: Side, read: FolderRead) -> Result<Option<PathBuf>> {
        match read {
            FolderRead::InMount(at) => {
                if !self.chdir_into_mount(side, &at) {
                    bail!("{}: the archive is closed", at.display());
                }
                Ok(None)
            }
            FolderRead::Far(listing) => {
                self.install_far(side, *listing);
                Ok(None)
            }
            FolderRead::OnDisk(folder) => Ok(Some(self.install_on_disk(side, *folder))),
            FolderRead::Same => Ok(None),
            FolderRead::NotAFolder | FolderRead::Project(_) => bail!("not a folder"),
        }
    }

    fn install_on_disk(&mut self, side: Side, folder: FolderOnDisk) -> PathBuf {
        let FolderOnDisk { listing, repo } = folder;
        let dir = listing.dir.clone();
        // A change is heard beneath the folder the column stands in, and there
        // only as far down as it is watched. One anywhere else in the
        // repository, or before the column came to it, went unheard.
        let missed = self.misses_beneath(side) || !dir.starts_with(&self.col(side).listing.dir);
        let to_show = self.col_mut(side).to_show.take();
        let to_show = to_show.filter(|_| self.col(side).listing.dir == dir);
        let focused = self.focused_side() == side;
        if focused && !self.col(side).unread && self.col(side).listing.dir != dir {
            self.active_project_mut().prev_dir = Some(self.col(side).listing.dir.clone());
        }
        // If the directory had more than `MAX_ENTRIES`, the read
        // stopped early. Surface that to the user with a flash so a
        // partial listing isn't mistaken for the whole picture.
        if listing.truncated {
            self.flash_info(format!(
                "the list stops at {} entries; the folder has more",
                crate::fs::listing::MAX_ENTRIES
            ));
        }
        self.install_listing(side, listing);
        self.col_mut(side).unwatched |= missed;
        self.drop_opening(side);
        self.install_repo(side, &dir, repo, missed);
        self.col_mut(side).picks.clear();
        self.col_mut(side).temp_filter = None;
        // Optimistic-delete ghosts are keyed by bare basename within the OLD
        // dir; carrying them across a chdir would ghost a same-named file in the
        // new dir. The new dir's own git status governs ghosts here.
        self.col_mut(side).pending_ghosts.clear();
        self.col_mut(side).cursor = Cursor::new();
        self.col_mut(side).view = View::Dir;
        self.rebuild_rows_for(side);
        if let Some(saved) = to_show {
            self.restore_column(side, &saved);
        }
        dir
    }

    /// Point `side`'s git state at the repository `dir` is in. The branch shows
    /// at once. The markers come from the status the column holds and, where
    /// that is out of date or a change was `missed`, from the walk the read made
    /// or, with a git worker, from the one asked for here.
    fn install_repo(&mut self, side: Side, dir: &Path, repo: RepoRead, missed: bool) {
        let RepoRead {
            began,
            root,
            place,
            key,
            branch,
            head,
            walked,
        } = repo;
        self.drop_status_of_another_repo(side, root.as_deref());
        self.enter_repo(side, root.clone(), place);
        let cache = &mut self.col_mut(side).git_cache;
        if head.is_some() {
            cache.head_branch_cache = head;
        }
        cache.branch.clone_from(&branch);
        cache.looked_at = began;
        cache.walked_here = false;
        cache.pending_worktree_rewalk |= missed;
        if let Some(walk) = walked {
            cache.pending_worktree_rewalk = false;
            self.install_walk(side, walk);
        } else if self.git_worker_available
            && let Some(root) = root
            && (self.take_rewalk(side) || !self.holds_status(side, &root, key))
        {
            self.queue_status_walk(side);
        }
        let files = self.listed_statuses(side, dir);
        let info = branch.map(|branch| self.branch_with_dirty(side, branch));
        self.col_mut(side).git.set(info, files);
        // The key the read took, not one taken now: whatever changed since
        // then, the next poll sees.
        self.col_mut(side).git_cache.git_poll_cache = key;
    }
}
