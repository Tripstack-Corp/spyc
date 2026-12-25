//! Opening a folder on disk, in two halves. [`FolderRequest::read`] does every
//! file and repository read, with no `AppState` to reach, so any thread can run
//! it. [`install`] puts what it read in the column and touches no disk. What
//! passes between them is plain data.

use std::path::PathBuf;

use anyhow::{Context as _, Result};

use crate::fs::Listing;

mod install;

/// A folder a column is to open, with what the Model knows that the read needs.
pub struct FolderRequest {
    /// Absolute, as asked for: `..` and links not resolved yet.
    path: PathBuf,
    /// The mounted archives, by the form each is keyed by.
    mounts: Vec<PathBuf>,
}

/// What a [`FolderRequest`] found.
pub enum FolderRead {
    /// A place in a mounted archive, whose listing is in the Model.
    InMount(PathBuf),
    OnDisk(Box<FolderOnDisk>),
}

/// A folder on disk, listed. `listing.dir` is its canonical path.
pub struct FolderOnDisk {
    listing: Listing,
}

impl FolderRequest {
    /// Resolve the path, list the folder and look its repository up. Blocks
    /// for as long as the disk takes.
    pub fn read(self) -> Result<FolderRead> {
        // A path inside a mounted archive is virtual: there is no directory to
        // canonicalize, since the "directory" is a file. It is found by the
        // form the mount is keyed by.
        let at = crate::paths::canonical_mount_path(&self.path);
        if self.mounts.iter().any(|archive| at.starts_with(archive)) {
            return Ok(FolderRead::InMount(at));
        }
        let dir = std::fs::canonicalize(&at)
            .with_context(|| format!("resolving {}", self.path.display()))?;
        let listing = Listing::read(&dir)?;
        Ok(FolderRead::OnDisk(Box::new(FolderOnDisk { listing })))
    }
}
