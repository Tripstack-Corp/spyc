//! Filesystem model and operations.

pub mod atomic;
pub mod disk_tree;
pub mod entry;
pub mod file_parts;
pub mod finder;
pub mod grep;
pub mod listing;
pub mod long_listing;
pub mod not_here;
pub mod ops;
pub mod picture;
#[cfg(test)]
pub mod read_watch;
pub mod saved;
pub mod trash;
pub mod waking_sender;

pub use atomic::{write_atomic, write_atomic_unsynced, write_atomic_with_permissions};
pub use entry::{Entry, EntryKind, target_is_dir};
pub use listing::Listing;
pub use waking_sender::WakingSender;

/// Whether a column's folder is still there. Blocks for as long as the disk
/// takes, so a worker asks.
pub fn folder_is_there(dir: &std::path::Path) -> bool {
    #[cfg(test)]
    read_watch::on_look(dir);
    dir.is_dir()
}

/// Whether a search goes into git folders (a bare repository, or one by
/// another name than `.git`): an agent on another host is kept out of them, as
/// their configuration may hold a password (#2182).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFolders {
    Searched,
    KeptBack,
}

impl GitFolders {
    /// Whether `dir` is one a search is kept out of.
    fn keeps_back(self, dir: &std::path::Path) -> bool {
        self == Self::KeptBack && crate::git::discovery::is_git_folder(dir)
    }

    /// The walk of `root` that `:grep` and `F` share: gitignore and the
    /// hidden-file rules kept, no ignore file from above `root`.
    fn walk(self, root: &std::path::Path) -> ignore::Walk {
        let mut walk = ignore::WalkBuilder::new(root);
        walk.standard_filters(true)
            .max_filesize(None)
            .parents(false);
        if self == Self::KeptBack {
            let dir = |e: &ignore::DirEntry| e.file_type().is_some_and(|t| t.is_dir());
            walk.filter_entry(move |e| !dir(e) || !self.keeps_back(e.path()));
        }
        walk.build()
    }

    /// `repos` under `root`, less those in a folder kept back.
    fn outside(
        self,
        root: &std::path::Path,
        repos: Vec<std::path::PathBuf>,
    ) -> impl Iterator<Item = std::path::PathBuf> {
        repos.into_iter().filter(move |repo| {
            let mut above = repo.ancestors().take_while(|dir| dir.starts_with(root));
            !above.any(|dir| self.keeps_back(dir))
        })
    }
}
