//! A look for a column's folder: whether it is there, and what is in it for a
//! column that had never shown it, its disk having been silent.

use std::path::PathBuf;

use super::super::state::Side;
use super::super::state::folder::RepoRead;
use super::{FileOutcome, read_listing};
use crate::fs::Listing;

/// What a look for a column's folder found.
pub struct Look {
    pub side: Side,
    pub dir: PathBuf,
    pub gone: bool,
    /// The folder and its repository, for a column that had never shown it.
    pub listing: Option<(Listing, RepoRead)>,
}

impl Look {
    /// Whether it leaves the column as it is.
    pub const fn found_nothing(&self) -> bool {
        !self.gone && self.listing.is_none()
    }
}

/// Look for a column's folder, for a [`FileOp::FindGone`].
pub(super) fn find_gone(side: Side, dir: PathBuf, unread: bool) -> FileOutcome {
    let gone = !crate::fs::folder_is_there(&dir);
    let listing = (unread && !gone).then(|| read_listing(&dir).ok()).flatten();
    let listing = listing.map(|listing| (listing, RepoRead::of(&dir)));
    FileOutcome::FoundGone(Look {
        side,
        dir,
        gone,
        listing,
    })
}
