//! Opening a folder on disk, in two halves. [`FolderRequest::read`] does every
//! file and repository read, with no `AppState` to reach, so any thread can run
//! it. [`install`] puts what it read in the column and touches no disk. What
//! passes between them is plain data.

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use anyhow::{Context as _, Result};

use super::find_repo_root;
use super::git::{HeadBranch, RepoPlace, Walk, read_head_branch, walk_status};
use crate::fs::Listing;

mod asked;
mod blank;
mod install;
mod opening;
mod project;
mod real;
mod seek;
mod shown;
pub(in crate::app) use asked::AskedOn;
pub(in crate::app) use blank::BlankRequest;
pub(in crate::app) use opening::{
    After, DROPPED, FolderAsked, FolderOpen, Folders, Found, Opening, TypedAhead, Want,
};
pub(in crate::app) use project::{NewProject, ProjectFound, ProjectSeek};
pub(in crate::app) use seek::{Bases, Seek};
pub(in crate::app) use shown::ListsThen;

/// A folder a column is to open, with what the Model knows that the read needs.
#[derive(Debug)]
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
#[derive(Debug)]
struct KnownRepo {
    root: Option<PathBuf>,
    place: RepoPlace,
    head: Option<HeadBranch>,
    status: KnownStatus,
}

/// What tells whether the status the column holds still serves.
#[derive(Debug)]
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
    /// A folder on another host, as it was listed there.
    Far(Box<Listing>),
    /// A project to open, not a folder for the column.
    Project(Box<ProjectFound>),
    /// The path leads to no folder, which the request allowed for.
    NotAFolder,
    /// The folder the column stands in, which has what is asked for and isn't
    /// read again.
    Same,
}

/// A folder on disk, listed. `listing.dir` is its canonical path.
pub struct FolderOnDisk {
    listing: Listing,
    repo: RepoRead,
}

/// The repository a folder is in; every field empty when it is in none.
#[derive(Default)]
pub struct RepoRead {
    /// Before the first read of the repository's files.
    began: Option<Instant>,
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
        let began = Some(Instant::now());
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
            began,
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

#[cfg(test)]
mod tests {
    use super::FolderRead;
    use crate::app::state::{AppState, Side};
    use crate::git::test_support::run_git;

    /// Opening the repository is the slow part of resolving it, so a read
    /// inside the column's own takes the column's word for where its gitdir
    /// is. One in another repository looks for itself.
    #[test]
    fn a_read_inside_the_columns_repository_does_not_open_it_again() {
        let tmp = tempfile::tempdir().unwrap();
        let tmp = std::fs::canonicalize(tmp.path()).unwrap();
        let (here, there) = (tmp.join("here"), tmp.join("there"));
        for repo in [&here, &there] {
            std::fs::create_dir_all(repo.join("sub")).unwrap();
            run_git(repo, &["init", "-q", "--initial-branch=main"]);
        }
        let mut s = AppState::test_default(here.clone());
        let read = s.folder_request(Side::Left, &here).read().unwrap();
        s.install_folder(Side::Left, read).unwrap();
        assert_eq!(
            s.cur().git_cache.current_gitdir,
            Some(here.join(".git")),
            "premise"
        );
        // Still the gitdir, spelled as only the column could have given it.
        let known = here.join("sub/../.git");
        s.cur_mut().git_cache.current_gitdir = Some(known.clone());

        let gitdir = |repo: &std::path::Path| {
            let read = s.folder_request(Side::Left, &repo.join("sub")).read();
            match read.unwrap() {
                FolderRead::OnDisk(folder) => folder.repo.place.gitdir,
                _ => panic!("a folder on disk"),
            }
        };
        assert_eq!(gitdir(&here), Some(known));
        assert_eq!(gitdir(&there), Some(there.join(".git")));
    }
}
