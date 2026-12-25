//! Filesystem model and operations.

pub mod atomic;
pub mod disk_tree;
pub mod entry;
pub mod finder;
pub mod grep;
pub mod listing;
pub mod long_listing;
pub mod ops;
pub mod picture;
#[cfg(test)]
pub mod read_watch;
pub mod waking_sender;

pub use atomic::{write_atomic, write_atomic_unsynced, write_atomic_with_permissions};
pub use entry::{Entry, EntryKind, target_is_dir};
pub use listing::Listing;
pub use waking_sender::WakingSender;
