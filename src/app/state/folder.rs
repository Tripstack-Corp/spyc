//! Opening a folder on disk, in two halves. [`FolderRequest::read`] does every
//! file and repository read, with no `AppState` to reach, so any thread can run
//! it. [`install`] puts what it read in the column and touches no disk. What
//! passes between them is plain data.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, Result};

use super::find_repo_root;
use super::git::{HeadBranch, RepoPlace, Walk, read_head_branch, walk_status};
use crate::fs::Listing;

mod install;

/// A folder a column is to open, with what the Model knows that the read needs.
pub struct FolderRequest {
    /// Absolute, as asked for: `..` and links not resolved yet.
    path: PathBuf,
    /// The mounted archives, by the form each is keyed by.
    mounts: Vec<PathBuf>,
    known: KnownRepo,
    /// Walk the repository's status too: no git worker will.
    walk: bool,
}

/// What the column holds of the repository it is in. A read that lands in the
/// same one takes it from here rather than opening the repository again.
struct KnownRepo {
    root: Option<PathBuf>,
    place: RepoPlace,
    head: Option<HeadBranch>,
    status: KnownStatus,
}

/// What tells whether the status the column holds still serves.
struct KnownStatus {
    /// Its repository and key.
    of: Option<(PathBuf, (SystemTime, SystemTime))>,
    /// The folder beneath which every change was heard; none when some may
    /// have been missed there too.
    heard: Option<PathBuf>,
    /// A re-walk was put off.
    owed: bool,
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
    repo: RepoRead,
}

/// The repository a folder is in; every field empty when it is in none.
#[derive(Default)]
struct RepoRead {
    root: Option<PathBuf>,
    place: RepoPlace,
    /// The git poll's freshness key.
    key: Option<(SystemTime, SystemTime)>,
    branch: Option<String>,
    /// The branch to remember, when it had to be looked up.
    head: Option<HeadBranch>,
    /// The walk, when the request asked for one and the status the column
    /// holds didn't serve.
    walked: Option<Walk>,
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
        let repo = self.known.read_repo(&dir, self.walk);
        Ok(FolderRead::OnDisk(Box::new(FolderOnDisk { listing, repo })))
    }
}

impl KnownRepo {
    fn read_repo(self, dir: &Path, walk: bool) -> RepoRead {
        let Some(root) = find_repo_root(dir) else {
            return RepoRead::default();
        };
        let place = if self.root.as_ref() == Some(&root) {
            self.place
        } else {
            RepoPlace::read(&root)
        };
        let key = place.poll_key();
        let (branch, head) = read_head_branch(&root, place.gitdir.as_deref(), self.head.as_ref());
        let walked =
            (walk && !self.status.serves(dir, &root, key)).then(|| walk_status(&root, key));
        RepoRead {
            root: Some(root),
            place,
            key,
            branch,
            head,
            walked,
        }
    }
}

impl KnownStatus {
    /// Whether it is `root`'s as of `key` and lacks no change that `dir` shows.
    fn serves(&self, dir: &Path, root: &Path, key: Option<(SystemTime, SystemTime)>) -> bool {
        let heard = self.heard.as_ref().is_some_and(|at| dir.starts_with(at));
        let of = self.of.as_ref();
        heard && !self.owed && of.is_some_and(|(of, at)| of == root && Some(*at) == key)
    }
}
