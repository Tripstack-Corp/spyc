//! Filesystem model and operations.

pub mod atomic;
pub mod entry;
pub mod finder;
pub mod grep;
pub mod listing;
pub mod long_listing;
pub mod ops;
pub mod private;
#[cfg(test)]
mod private_tests;
pub mod waking_sender;

pub use atomic::{write_atomic, write_atomic_with_permissions};
pub use entry::{Entry, EntryKind, target_is_dir};
pub use listing::Listing;
pub use waking_sender::WakingSender;
