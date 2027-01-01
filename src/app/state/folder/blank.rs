//! The request for a folder by a column that holds nothing yet, which a worker
//! can make for any path.

use std::path::{Path, PathBuf};

use super::{FolderRequest, KnownRepo, KnownStatus, RepoPlace, RepoRead};
use crate::app::state::AppState;

/// What the Model knows that every such request needs.
#[derive(Debug, Clone)]
pub(in crate::app) struct BlankRequest {
    mounts: Vec<PathBuf>,
    walk: bool,
}

impl BlankRequest {
    pub(in crate::app) fn of(&self, path: &Path) -> FolderRequest {
        FolderRequest {
            path: path.to_path_buf(),
            mounts: self.mounts.clone(),
            known: KnownRepo::nothing(),
            walk: self.walk,
        }
    }
}

impl KnownRepo {
    /// What a column that has read nothing knows.
    pub(super) fn nothing() -> Self {
        Self {
            root: None,
            place: RepoPlace::default(),
            head: None,
            status: KnownStatus {
                of: None,
                heard: None,
                owed: false,
            },
        }
    }
}

impl RepoRead {
    /// The repository `dir` is in, for a column that knows none. Blocks for as
    /// long as the disk takes.
    pub(in crate::app) fn of(dir: &Path) -> Self {
        KnownRepo::nothing().read_repo(dir, false)
    }
}

impl AppState {
    pub(in crate::app) fn blank_request(&self) -> BlankRequest {
        let mounts = self.mounts.iter();
        BlankRequest {
            mounts: mounts.map(|mount| mount.archive().to_path_buf()).collect(),
            walk: !self.git_worker_available,
        }
    }
}
