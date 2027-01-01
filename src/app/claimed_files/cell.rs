//! Whether a list has the cell its claims' marks go in (#2443).
//!
//! The cell takes a column of every name, so one that came and went with the
//! claims would move the names, and turn the page, under the user's hands. It
//! is settled only as the user changes what the list shows: another folder,
//! view, filter, sort or size, another project's list, or a page turned
//! (`app::render`'s `settle_page`). The list then has it if a row is marked, or
//! if the project has an agent's tab, as agents are who claims. A claim that
//! lands in between is marked where the cell is there, and at the next such
//! change where it isn't.
//!
//! The pages of a list are cut by the width of its names, so the cell cuts them
//! anew. A page turned brings or takes it. Where the page that then holds the
//! cursor wouldn't meet the one the user was on, names between the two would
//! be on neither, so a turn to the next page or the one before goes to the page
//! of the new cut beside the old one, the cursor moved into it (#2738). A turn
//! that wraps round to the other end of the list leaves the cell as it is
//! until the next change.

use std::path::PathBuf;

use ratatui::layout::Rect;

use crate::app::state::{ProjectId, Side};
use crate::app::{App, View, agent_board};
use crate::fs::listing::SortMode;

/// Whether a column's list has the cell.
#[derive(Default)]
pub(in crate::app) struct ClaimCell {
    /// What the list showed as this was settled.
    shown: Option<Shown>,
    on: bool,
    /// Whether it would have the cell if it were settled now.
    due: bool,
}

/// What a list shows, by what the user sets.
#[derive(PartialEq, Eq)]
struct Shown {
    dir: PathBuf,
    view: View,
    filter: Option<String>,
    masks: [bool; 2],
    sort: (SortMode, bool),
    size: (u16, u16),
}

impl ClaimCell {
    pub(in crate::app) const fn is_on(&self) -> bool {
        self.on
    }

    /// Whether a page turned now changes it.
    pub(in crate::app) const fn is_changing(&self) -> bool {
        self.on != self.due
    }

    pub(in crate::app) const fn change(&mut self) {
        self.on = self.due;
    }
}

impl App {
    /// Forget what the lists showed when another project's were in view last.
    pub(in crate::app) fn note_project_in_view(&mut self) {
        let now: Option<ProjectId> = Some(self.state.active);
        if std::mem::replace(&mut self.view.claimed_files.in_view, now) != now {
            self.view.project_mut().claim_cells = <[ClaimCell; 2]>::default();
        }
    }

    /// Settle whether `side`'s list, drawn in `rect`, has the cell, once its
    /// marks are settled. `None` is a column that isn't drawn.
    pub(in crate::app) fn settle_claim_cell(&mut self, side: Side, rect: Option<Rect>) {
        let Some((c, rect)) = self.state.get_col(side).zip(rect) else {
            self.view.project_mut().claim_cells[side as usize] = ClaimCell::default();
            return;
        };
        let shown = Shown {
            dir: c.listing.dir.clone(),
            view: c.view,
            filter: c.temp_filter.clone(),
            masks: [c.masks.mask1.enabled, c.masks.mask2.enabled],
            sort: (c.sort_order, c.sort_reversed),
            size: (rect.width, rect.height),
        };
        let files = c.view == View::Dir;
        let marked = !self.view.project().claim_marks[side as usize]
            .rows()
            .is_empty();
        let has = files && (marked || self.has_agent_tab());
        let unsure = files && !self.marks_are_known(side);
        let cell = &mut self.view.project_mut().claim_cells[side as usize];
        let before = cell.shown.as_ref();
        let entered = before.is_none_or(|was| (&was.dir, was.view) != (&shown.dir, shown.view));
        // Where a claimed folder is, and where its links lead, is known a frame
        // or more after it is entered: a list that may turn out to have marks
        // has their cell, rather than move its names then.
        cell.due = has || unsure && (entered || cell.on);
        if before != Some(&shown) {
            cell.shown = Some(shown);
            cell.change();
        }
    }

    /// Whether an agent runs in a tab of the project in view.
    fn has_agent_tab(&self) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.is_some_and(|tabs| {
            let mut tabs = tabs.tabs().iter();
            tabs.any(|tab| !tab.pane.is_closed() && agent_board::listed(&tab.info))
        })
    }
}
