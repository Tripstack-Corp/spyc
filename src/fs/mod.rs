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
#[cfg(test)]
mod walk_tests;

pub use atomic::{write_atomic, write_atomic_unsynced, write_atomic_with_permissions};
pub use entry::{Entry, EntryKind, target_is_dir};
pub use listing::Listing;
pub use not_here::Tally;
pub use waking_sender::WakingSender;

/// Whether a column's folder is still there. Blocks for as long as the disk
/// takes, so a worker asks.
pub fn folder_is_there(dir: &std::path::Path) -> bool {
    #[cfg(test)]
    read_watch::on_look(dir);
    dir.is_dir()
}

/// `path`, canonical. Blocks as [`folder_is_there`] does.
pub fn real_path(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    #[cfg(test)]
    read_watch::on_look(path);
    std::fs::canonicalize(path)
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

    /// Hand `each` what is in `root`, for as long as it wants more: the walk
    /// that `:grep` and `F` share, gitignore and the hidden-file rules kept, no
    /// ignore file from above `root`. What isn't here is left to `passed`:
    /// folders, and files too in a search that `reads` them.
    ///
    /// It is the parallel walk, with one thread. The plain one opens a folder
    /// before it asks its filter, and that may fetch the names in it.
    fn walk(
        self,
        root: &std::path::Path,
        reads: bool,
        passed: &Tally,
        each: impl FnMut(&ignore::DirEntry) -> bool + Send,
    ) {
        let mut walk = ignore::WalkBuilder::new(root);
        walk.standard_filters(true)
            .max_filesize(None)
            .parents(false)
            .threads(1);
        let is = |e: &ignore::DirEntry, kind: fn(&std::fs::FileType) -> bool| {
            e.file_type().is_some_and(|t| kind(&t))
        };
        let passed = passed.clone();
        walk.filter_entry(move |e| {
            let is_dir = is(e, std::fs::FileType::is_dir);
            let looked_at = is_dir || reads && is(e, std::fs::FileType::is_file);
            let passes = |md: std::fs::Metadata| passed.passes(e.path(), &md);
            if not_here::LOOKS && looked_at && e.metadata().is_ok_and(passes) {
                return false;
            }
            !is_dir || !self.keeps_back(e.path())
        });
        // Asked for one for each thread, and one more for what is wrong with `root`.
        let each = std::sync::Mutex::new(each);
        walk.build_parallel().run(|| {
            Box::new(|entry| {
                let mut each = each
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match entry {
                    Ok(entry) if !each(&entry) => ignore::WalkState::Quit,
                    _ => ignore::WalkState::Continue,
                }
            })
        });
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
