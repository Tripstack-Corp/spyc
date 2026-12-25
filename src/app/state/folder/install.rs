//! The half of opening a folder that changes the Model. Nothing here, or
//! called from here, may touch the disk: a slow one would stop the loop.
//! `state/tests/folder.rs` holds it to that.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::{FolderOnDisk, FolderRead, FolderRequest};
use crate::app::View;
use crate::app::state::{AppState, Side};
use crate::state::Cursor;

impl AppState {
    /// The request that opens `path` in `side`. A relative `path` starts from
    /// the column's own directory.
    pub fn folder_request(&self, side: Side, path: &Path) -> FolderRequest {
        FolderRequest {
            path: self.col(side).listing.dir.join(path),
            mounts: self
                .mounts
                .iter()
                .map(|mount| mount.archive().to_path_buf())
                .collect(),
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
            FolderRead::OnDisk(folder) => Ok(Some(self.install_on_disk(side, *folder))),
        }
    }

    fn install_on_disk(&mut self, side: Side, folder: FolderOnDisk) -> PathBuf {
        let FolderOnDisk { listing } = folder;
        let dir = listing.dir.clone();
        // A change is heard beneath the folder the column stands in, and there
        // only as far down as it is watched. One anywhere else in the
        // repository, or before the column came to it, went unheard.
        let missed = self.misses_beneath(side) || !dir.starts_with(&self.col(side).listing.dir);
        let focused = self.focused_side() == side;
        if focused && self.col(side).listing.dir != dir {
            self.active_project_mut().prev_dir = Some(self.col(side).listing.dir.clone());
        }
        // If the directory had more than `MAX_ENTRIES`, the read
        // stopped early. Surface that to the user with a flash so a
        // partial listing isn't mistaken for the whole picture.
        if listing.truncated {
            self.flash_info(format!(
                "listing capped at {} entries — directory has more",
                crate::fs::listing::MAX_ENTRIES
            ));
        }
        self.install_listing(side, listing);
        self.install_repo(side, &dir, missed);
        self.col_mut(side).picks.clear();
        self.col_mut(side).temp_filter = None;
        // Optimistic-delete ghosts are keyed by bare basename within the OLD
        // dir; carrying them across a chdir would ghost a same-named file in the
        // new dir. The new dir's own git status governs ghosts here.
        self.col_mut(side).pending_ghosts.clear();
        self.col_mut(side).cursor = Cursor::new();
        self.col_mut(side).view = View::Dir;
        self.rebuild_rows_for(side);
        dir
    }

    /// Point `side`'s git state at the repository `dir` is in. `missed` is
    /// whether the status the column holds may lack a change.
    fn install_repo(&mut self, side: Side, dir: &Path, missed: bool) {
        // Resolve + cache the repo root for the new dir *before* the git
        // calls below so they see the right root on the first run after chdir.
        self.update_repo_root(side, dir);
        let cache = &mut self.col_mut(side).git_cache;
        cache.walked_here = false;
        cache.pending_worktree_rewalk |= missed;
        let force = self.take_rewalk(side);
        let files = self.git_file_statuses_cached(side, dir, force);
        let info = self.compute_git_info_fast(side);
        self.col_mut(side).git.set(info, files);
        let key = self.compute_git_mtime_key_fast(side);
        self.col_mut(side).git_cache.git_poll_cache = key;
    }
}
