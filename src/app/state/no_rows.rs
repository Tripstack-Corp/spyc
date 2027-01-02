//! Why a column's list has no rows (#2900), for the words drawn in their place.
//! A folder is called empty only where spyc knows that it is: it was read, the
//! whole of it, and the column isn't on its way elsewhere.

use super::{AppState, Side};
use crate::app::View;

/// What keeps a folder's entries off its list, as the rows were built.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeptOff {
    /// The filter alone: without it there would be rows.
    pub by_filter: bool,
    /// The masks, the first and the second, that hide an entry.
    pub by_masks: [bool; 2],
}

/// Why a list has no rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoRows {
    Inventory,
    Graveyard,
    /// The folder holds nothing.
    Folder,
    /// The folder has names, and nothing else of them can be read.
    CantRead,
    /// The masks hide every one of its entries.
    Hidden {
        entries: usize,
        by: [bool; 2],
    },
    /// Nothing that the masks leave matches this filter.
    Filter(String),
}

/// A list with no rows, as it stands.
#[derive(Debug, Clone, Copy)]
struct Listed<'a> {
    view: View,
    /// What the list goes by is known, and is the folder's as it is now.
    known: bool,
    entries: usize,
    /// The read met names it couldn't look at.
    unseen: bool,
    /// The read stopped before the end.
    truncated: bool,
    filter: Option<&'a str>,
    kept_off: KeptOff,
}

impl Listed<'_> {
    /// Why it has no rows; `None` where that isn't known.
    fn why(self) -> Option<NoRows> {
        match self.view {
            View::Inventory => return Some(NoRows::Inventory),
            View::Graveyard => return Some(NoRows::Graveyard),
            View::Dir if !self.known => return None,
            View::Dir => {}
        }
        if let Some(filter) = self.filter.filter(|_| self.kept_off.by_filter) {
            return Some(NoRows::Filter(filter.to_owned()));
        }
        let by = self.kept_off.by_masks;
        match self.entries {
            0 if self.unseen => Some(NoRows::CantRead),
            0 => (!self.truncated).then_some(NoRows::Folder),
            entries => (by[0] || by[1]).then_some(NoRows::Hidden { entries, by }),
        }
    }
}

impl AppState {
    /// Why the list of `side` has no rows; `None` while it has some, or where
    /// spyc doesn't know.
    pub fn no_rows(&self, side: Side) -> Option<NoRows> {
        let col = self.get_col(side).filter(|col| col.rows.is_empty())?;
        let opening = col.opening.as_ref();
        let leaving = opening.is_some_and(|opening| opening.shown && !opening.is_file());
        let filter = col.temp_filter.as_deref();
        // It goes by Git's first walk, which may still be to land.
        let waits_for_git = filter == Some("git") && col.git_cache.git_status_cache.is_none();
        let listing = &col.listing;
        Listed {
            view: col.view,
            known: !(col.unread
                || leaving
                || waits_for_git
                || self.mounts.is_reading_again(&listing.dir)),
            entries: listing.entries.len(),
            unseen: listing.unseen,
            truncated: listing.truncated,
            filter,
            kept_off: col.kept_off,
        }
        .why()
    }

    /// What keeps the entries of `side`'s folder off its list. It looks at each,
    /// so it is for when the rows are built and there are none.
    pub(super) fn what_keeps_off(&self, side: Side) -> KeptOff {
        let col = self.col(side);
        if col.temp_filter.is_some() && !self.unfiltered_dir_rows(side).is_empty() {
            return KeptOff {
                by_filter: true,
                ..KeptOff::default()
            };
        }
        let names = col.listing.entries.iter().map(|entry| &entry.name);
        let hiding: Vec<u8> = names.flat_map(|name| col.masks.hiding(name)).collect();
        KeptOff {
            by_filter: false,
            by_masks: [1, 2].map(|mask| hiding.contains(&mask)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: Listed<'_> = Listed {
        view: View::Dir,
        known: true,
        entries: 0,
        unseen: false,
        truncated: false,
        filter: None,
        kept_off: KeptOff {
            by_filter: false,
            by_masks: [false, false],
        },
    };

    fn kept_off(by_filter: bool, by_masks: [bool; 2]) -> KeptOff {
        KeptOff {
            by_filter,
            by_masks,
        }
    }

    #[test]
    fn a_folder_is_empty_only_where_that_is_known() {
        assert_eq!(EMPTY.why(), Some(NoRows::Folder));
        for (why, listed) in [
            (
                "not read",
                Listed {
                    known: false,
                    ..EMPTY
                },
            ),
            (
                "cut short",
                Listed {
                    truncated: true,
                    ..EMPTY
                },
            ),
        ] {
            assert_eq!(listed.why(), None, "{why}");
        }
        let unseen = Listed {
            unseen: true,
            ..EMPTY
        };
        assert_eq!(unseen.why(), Some(NoRows::CantRead));
    }

    #[test]
    fn the_inventory_and_the_graveyard_go_by_no_folder() {
        let over = |view| Listed {
            view,
            known: false,
            entries: 3,
            filter: Some("*.rs"),
            ..EMPTY
        };
        assert_eq!(over(View::Inventory).why(), Some(NoRows::Inventory));
        assert_eq!(over(View::Graveyard).why(), Some(NoRows::Graveyard));
    }

    #[test]
    fn what_keeps_the_entries_off_is_named() {
        let hidden = Listed {
            entries: 3,
            kept_off: kept_off(false, [true, false]),
            ..EMPTY
        };
        let by = [true, false];
        assert_eq!(hidden.why(), Some(NoRows::Hidden { entries: 3, by }));
        // A filter with nothing left to match isn't what hides them.
        let filtered = Listed {
            filter: Some("*.rs"),
            ..hidden
        };
        assert_eq!(filtered.why(), hidden.why());
        let filtered = Listed {
            kept_off: kept_off(true, [false, false]),
            ..filtered
        };
        assert_eq!(filtered.why(), Some(NoRows::Filter("*.rs".into())));
        // Nor is anything said of entries that nothing hides.
        let listed = Listed {
            entries: 3,
            ..EMPTY
        };
        assert_eq!(listed.why(), None);
    }
}
