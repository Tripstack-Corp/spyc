//! Lines that arrive above the ones a view shows, as an agent's transcript is
//! read back from its newest message ([`PagerView::prepend`]).
//!
//! Every line's index moves by the number of lines added, so all that holds an
//! index moves with it and the screen doesn't. The text there already is
//! neither read nor moved: an add costs the lines added, a new number for each
//! search hit and diagram, and now and then the room for as many lines again.
//! In several columns it costs what a frame does, since each column's part of
//! the lines is found anew.

use ratatui::text::Line;

use super::layout::partition_lines_static;
use super::scroll_search::hits_in;
use super::tall::Inside;
use super::{DisplayOnly, PagerView, Search};
use crate::ui::markdown::MermaidBlock;

/// What a view has yet to get.
pub(super) const LOADING_ABOVE: &str = "older lines are still loading";

/// What going to the top says while lines are still to come above it.
const MORE_ABOVE: &str = "the top so far: older lines are still loading";

/// What a view with nothing in it yet says while lines are still to come.
const NOTHING_YET: &str = "nothing yet: still loading older lines";

/// Where the user is in a view: the top row's line and byte, both ends of a
/// selection or the cursor placed for one, and the search hit they are at.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    top: (usize, usize),
    selection: Option<((usize, usize), (usize, usize))>,
    cursor: Option<(usize, usize)>,
    hit: Option<usize>,
}

impl PagerView {
    /// Put `lines` above the view's own, with their display-only `marks` and
    /// their `diagrams`, both numbered from the first of `lines`. The line at
    /// the top of the screen stays there, and a search and a selection stay on
    /// their text; an active search finds its hits in `lines` too. Lines that
    /// left rows of the screen free are its last ones after, as they would have
    /// been with `lines` there from the start.
    ///
    /// The line numbers' gutter grows when the count gains a digit, which
    /// narrows the text: a caller that knows how many lines are to come sets
    /// [`Self::line_count_hint`]. Not for a view with a second side (`m`) or
    /// folds, whose other copy of the lines would not have these, nor for a
    /// picker, whose rows its owner numbers.
    pub fn prepend(
        &mut self,
        lines: Vec<Line<'static>>,
        marks: DisplayOnly,
        diagrams: Vec<MermaidBlock>,
    ) {
        debug_assert!(self.alt_lines.is_none() && self.md_fold.is_none());
        debug_assert!(self.picker_cursor.is_none());
        let n = lines.len();
        let top = self.top_line();
        let inside = self.inside.filter(|inside| inside.line == self.scroll);
        let short = top.is_some() && self.leaves_rows_free();
        let to_the_top = self.is_going_to_the_top();
        let to_a_hit = self.is_going_to_a_hit();
        if let Some(place) = self.page_up_short.take() {
            self.page_up_once_settled = place == self.place();
            if self.page_up_once_settled {
                self.pending_scroll_to_bottom.set(true);
            }
        }
        let tabs = self.tab_rule();
        if let Search::Active {
            query,
            matches,
            cursor,
            ..
        } = &mut self.search
        {
            let mut all = hits_in(&lines, query, tabs);
            *cursor += all.len();
            all.append(std::mem::take(matches), n);
            *matches = all;
        }
        self.holds_hidden = self.holds_hidden || crate::ui::hidden::any_marked(&lines);
        self.lines.reserve(n);
        for line in lines.into_iter().rev() {
            self.lines.push_front(line);
        }
        self.display_only.prepend(n, marks);
        for block in &mut self.mermaid_blocks {
            block.line_range = block.line_range.start + n..block.line_range.end + n;
        }
        self.mermaid_blocks.splice(0..0, diagrams);
        if let Some(sel) = &mut self.visual {
            sel.anchor += n;
            sel.cursor += n;
        }
        if let Some(placed) = &mut self.placement {
            placed.row += n;
        }
        if let Some(top) = top {
            self.put_on_top_row(top + n);
        }
        self.inside = inside.map(|inside| Inside {
            line: inside.line + n,
            ..inside
        });
        if short {
            self.scroll_to_bottom(self.last_viewport_h.get());
            // Away from the top the footer has no more to say of what is
            // loading, and its row goes back to the text.
            self.scroll_to_bottom(self.next_viewport_h());
        }
        self.keep_n_near_the_reader();
        self.top_wanted = to_the_top.then(|| self.place());
        self.hit_wanted = to_a_hit.then(|| self.place());
    }

    /// The first lines there are were put in the view, from the newest on: show
    /// the last of them, and look for a search begun before in them.
    pub fn show_the_newest(&mut self) {
        // The next frame knows the height; a search goes on from here till then.
        self.pending_scroll_to_bottom.set(true);
        if !self.is_going_to_a_hit() {
            return;
        }
        self.scroll_to_bottom(self.height_or_a_guess());
        let rule = self.tab_rule();
        if let Search::Active { query, matches, .. } = &mut self.search {
            *matches = hits_in(&self.lines, query, rule);
        }
        self.keep_n_near_the_reader();
        self.hit_wanted = Some(self.place());
    }

    /// Put the last lines on a screen of `height` rows, as is still owed, or the
    /// page above them the first time there are lines, if that is what is owed.
    /// Where the lines there are end before a page does, it is owed again once
    /// older ones land, for as long as the user stays there.
    pub fn settle_tail(&mut self, height: u16) {
        let to_a_hit = self.is_going_to_a_hit();
        self.scroll_to_bottom(height);
        if self.page_up_once_settled && !self.lines.is_empty() {
            // As `PgUp` counts a page: the footer's row isn't text.
            let page = height.saturating_sub(u16::from(self.has_footer())).max(1);
            self.scroll_by(-i32::from(page), page);
            let short = self.top_place() == (0, 0) && self.has_more_to_come_above();
            self.page_up_once_settled = short;
            self.page_up_short = short.then(|| self.place());
        }
        self.pending_scroll_to_bottom.set(false);
        self.hit_wanted = to_a_hit.then(|| self.place());
    }

    /// Whether older lines are to come, with those there are or before any is.
    pub(super) fn has_more_to_come_above(&self) -> bool {
        self.more_above || (self.pane_scroll && self.streaming && self.lines.is_empty())
    }

    /// Go on with a search that found nothing in the lines still to come above,
    /// if any are. Whether they are.
    pub(super) fn wants_a_hit_above(&mut self) -> bool {
        if !self.has_more_to_come_above() {
            return false;
        }
        self.top_wanted = None;
        self.hit_wanted = Some(self.place());
        true
    }

    /// Whether the search has yet to go to one of its hits.
    #[cfg(test)]
    pub const fn has_yet_to_go_to_a_hit(&self) -> bool {
        self.no_hit_yet
    }

    /// Whether a search has yet to go to a hit, and the user is still where it
    /// left them.
    fn is_going_to_a_hit(&self) -> bool {
        self.hit_wanted.is_some_and(|place| place == self.place())
            && matches!(self.search, Search::Active { .. })
    }

    /// Go to the hit a search was begun for, once it is sure which that is: the
    /// nearest one the way the search goes, or past the end of the lines the
    /// one furthest from it, of all of them.
    fn go_on_to_a_hit(&mut self) {
        if !self.is_going_to_a_hit() {
            return;
        }
        let top = self.search_begins(self.height_or_a_guess());
        let Search::Active {
            matches, backward, ..
        } = &self.search
        else {
            return;
        };
        let one_is_that_way = if *backward {
            matches.get(0).is_some_and(|hit| hit.place() <= top)
        } else {
            matches.last().is_some_and(|hit| hit.place() >= top)
        };
        if matches.is_empty() || (self.more_above && !one_is_that_way) {
            return;
        }
        self.go_to_the_first_hit(self.height_or_a_guess());
        self.pending_scroll_to_bottom.set(false);
        self.unsay(LOADING_ABOVE);
    }

    /// The text's height in the next frame, on a screen like the last one's.
    fn next_viewport_h(&self) -> u16 {
        let drawn = self.last_viewport_h.get() + u16::from(self.last_had_footer.get());
        drawn.saturating_sub(u16::from(self.has_footer()))
    }

    fn place(&self) -> Place {
        Place {
            top: self.top_place(),
            selection: self
                .visual
                .map(|v| ((v.anchor, v.anchor_col), (v.cursor, v.cursor_col))),
            cursor: self.placement.map(|p| (p.row, p.col)),
            hit: self.current_match_line(),
        }
    }

    /// Whether `g` asked for the first line before it was there, and the user
    /// is still where that left them.
    fn is_going_to_the_top(&self) -> bool {
        self.top_wanted.is_some_and(|place| place == self.place())
    }

    /// Give up on the first line that `g` asked for, and on a search's hit, if
    /// the user has moved since. Called before each key, so that moving away and back counts.
    /// Any key ends a page up that waits for older lines.
    pub fn forget_the_top_if_moved(&mut self) {
        if self.page_up_short.take().is_some() {
            self.page_up_once_settled = false;
        }
        if !self.is_going_to_the_top() {
            self.top_wanted = None;
        }
        if !self.is_going_to_a_hit() {
            self.hit_wanted = None;
        }
    }

    /// The line on the top row: in several columns, the first column's that
    /// has one there. `None` in an empty view.
    fn top_line(&self) -> Option<usize> {
        if self.columns <= 1 {
            return (!self.lines.is_empty()).then_some(self.scroll);
        }
        partition_lines_static(&self.lines, self.columns.into())
            .into_iter()
            .map(|(start, end)| (start + self.scroll, end))
            .find_map(|(line, end)| (line < end).then_some(line))
    }

    /// Scroll so that `line` is on the top row, of its own column if there are
    /// several. A blank line that falls between two columns is in neither, and
    /// the one after it is put there.
    fn put_on_top_row(&mut self, line: usize) {
        self.scroll = line;
        if self.columns > 1 {
            let parts = partition_lines_static(&self.lines, self.columns.into());
            let part = parts.into_iter().find(|(_, end)| line < *end);
            self.scroll = part.map_or(0, |(start, _)| line.saturating_sub(start));
        }
    }

    /// Whether lines are still to come above the first one, which going to the
    /// top then says ([`Self::go_top`]). Once none are, a user who went to the
    /// top meanwhile and stayed there is taken to the first line. A search
    /// begun meanwhile goes on to its hit.
    pub fn set_more_above(&mut self, more: bool) {
        self.more_above = more;
        self.go_on_to_a_hit();
        if more {
            return;
        }
        self.unsay(LOADING_ABOVE);
        if self.is_going_to_the_top() {
            self.go_top(self.last_viewport_h.get());
        }
        self.top_wanted = None;
        self.say_if_nothing_was_found();
    }

    /// Say that nothing has come to show yet, and that more is to come.
    pub fn say_nothing_yet(&mut self) {
        self.more_above = true;
        self.flash = Some(NOTHING_YET.to_owned());
    }

    /// Take that back, now that something has.
    pub fn unsay_nothing_yet(&mut self) {
        if self.flash.as_deref() == Some(NOTHING_YET) {
            self.flash = None;
        }
    }

    /// What the footer says with the first line there is on the top row, while
    /// more is to come above it.
    pub(super) fn top_so_far(&self) -> Option<&'static str> {
        (self.more_above && self.scroll == 0).then_some(MORE_ABOVE)
    }

    /// Whether what `key` does has to wait for the first lines of a view being
    /// filled, or for those still to come above, which it then says: it counts
    /// from the view's first line. A file's own last lines don't keep it.
    pub fn waits_for_the_first_line(&mut self, key: &str) -> bool {
        let why = if self.streaming && self.lines.is_empty() && !self.more_below() {
            "nothing is here yet"
        } else if self.more_above {
            LOADING_ABOVE
        } else {
            return false;
        };
        self.flash = Some(format!("{key} waits: {why}"));
        true
    }

    /// Say, after going to the top, that it isn't the last of it, and go on to
    /// the first line once that has come.
    pub(super) fn say_if_more_above(&mut self) {
        if self.more_above {
            self.flash = Some(MORE_ABOVE.to_owned());
            self.top_wanted = Some(self.place());
            self.hit_wanted = None;
        }
    }
}
