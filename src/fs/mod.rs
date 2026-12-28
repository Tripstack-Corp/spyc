//! Filesystem model and operations.

pub mod atomic;
pub mod disk_tree;
pub mod entry;
pub mod file_parts;
pub mod finder;
pub mod grep;
pub mod listing;
pub mod long_listing;
pub mod ops;
pub mod picture;
#[cfg(test)]
pub mod read_watch;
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
