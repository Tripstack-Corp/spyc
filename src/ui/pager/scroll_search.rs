//! `PagerView` scrolling, search, and view toggles: line/page math, scroll
//! clamping + jumps, position indicator, incremental `/` search, and the
//! whitespace/wrap/markdown toggles. Split from `pager` verbatim.

use std::borrow::Cow;

use ratatui::text::Line;

use super::above::LOADING_ABOVE;
use super::held::Searched;
use super::hits::Hits;
use super::{Hit, Mount, PagerView, Search, VisualKind};

use super::layout::partition_lines_static;
use super::tabs::TabRule;
use super::tall::{is_boundary, text_len};

/// The footer prompt sigil for a search's direction: `?` backward, `/` forward.
const fn search_sigil(backward: bool) -> char {
    if backward { '?' } else { '/' }
}

/// The bytes past which a line's hits are marked where they are, not the line
/// as a whole: a longer line can be taller than the screen.
pub(super) const LONG_LINE: usize = 1024;

/// A place found in the part of a line that shows, in bytes, and whether it is
/// the current one.
pub(super) type Shown = ((usize, usize), bool);

/// What a search for `query` finds in `lines`, in order: each place is a hit,
/// several in one line too. Where tabs reach to a stop, as in a file, the
/// spaces drawn for one are found too.
pub(super) fn hits_in<'a>(
    lines: impl IntoIterator<Item = &'a Line<'static>>,
    query: &str,
    rule: TabRule,
) -> Hits {
    let needle = query.to_lowercase();
    let spaces_too = rule.stops.is_some() && needle.contains(' ') && !needle.contains('\t');
    // Reuse one plain-text scratch buffer across the whole buffer rather
    // than allocating a fresh `line_plain_text` String per line, and one more
    // for an ASCII line's lowercase, so that such a line allocates nothing,
    // which matters on a large file pager where a single search commit scans
    // every line. (Any other line's lowercase still allocates once per line:
    // `to_lowercase` is kept for its exact, full-string casing semantics,
    // which the query has too. It ends a word in `ς` where a character at a
    // time gives `σ`, and then `ΟΔΟΣ` isn't in `ΟΔΟΣ ΑΘΗΝΑΣ`.)
    let mut plain = String::new();
    let mut lower = String::new();
    let mut hits = Hits::default();
    for (line, text) in lines.into_iter().enumerate() {
        #[cfg(test)]
        super::layout::text_read::copied(text);
        plain.clear();
        for span in &text.spans {
            plain.push_str(&span.content);
        }
        let tabs = (spaces_too && plain.contains('\t')).then(|| rule.of(text));
        let searched = tabs.map_or(Cow::Borrowed(&*plain), |tabs| tabs.laid_out(&plain));
        if searched.is_ascii() {
            lower.clear();
            lower.push_str(&searched);
            lower.make_ascii_lowercase();
        } else {
            lower = searched.to_lowercase();
        }
        if needle.is_empty() {
            hits.push(Hit {
                line,
                bytes: (0, 0),
            });
            continue;
        }
        let found = lower.match_indices(&needle).map(|(at, _)| at);
        let places = in_the_original(&searched, &lower, found, needle.len());
        let mut add = |bytes| hits.push(Hit { line, bytes });
        match tabs {
            Some(tabs) => {
                whole_clusters(&plain, tabs.in_the_tabbed(&plain, places)).for_each(&mut add);
            }
            None => whole_clusters(&plain, places).for_each(&mut add),
        }
    }
    hits
}

/// `places` in `text`, each widened to the grapheme clusters it is in, and
/// those that then reach into one before them left out. A cluster is drawn in
/// one cell, which a hit on a part of it, such as the woman of a family emoji,
/// would cut in pieces.
fn whole_clusters(
    text: &str,
    places: impl Iterator<Item = (usize, usize)>,
) -> impl Iterator<Item = (usize, usize)> {
    // In a line of ASCII, which has no `\n`, each character is a cluster.
    let ascii = text.is_ascii();
    let edge = move |at, after| cluster_edge(text, at, after);
    let mut until = 0;
    places.filter_map(move |place| {
        if ascii {
            return Some(place);
        }
        let (from, to) = (edge(place.0, false), edge(place.1, true));
        (from >= until).then(|| {
            until = to;
            (from, to)
        })
    })
}

/// The edge of the cluster of `text` that byte `at`, where a character starts,
/// is in: the one before it or `after`, or `at` if it is an edge. It looks at
/// the characters near it and doesn't walk the line, which can be megabytes.
pub(super) fn cluster_edge(text: &str, at: usize, after: bool) -> usize {
    let mut cursor = unicode_segmentation::GraphemeCursor::new(at, text.len(), true);
    if cursor.is_boundary(text, 0).unwrap_or(true) {
        return at;
    }
    let found = if after {
        cursor.next_boundary(text, 0)
    } else {
        cursor.prev_boundary(text, 0)
    };
    let end = if after { text.len() } else { 0 };
    found.ok().flatten().unwrap_or(end)
}

/// The bytes of `plain` that `len` bytes at each place of `found` in `lower`,
/// its lower case, came from. A few letters take more or fewer bytes in lower
/// case.
fn in_the_original(
    plain: &str,
    lower: &str,
    found: impl Iterator<Item = usize>,
    len: usize,
) -> impl Iterator<Item = (usize, usize)> {
    let same = plain.is_ascii();
    let mut chars = plain.chars();
    let (mut at, mut lowered) = (0, 0);
    // The end of the character of `plain` that byte `to` of `lower` is in or
    // starts.
    let mut upto = move |to: usize| {
        if same {
            return to;
        }
        while lowered < to {
            let Some(c) = chars.next() else { break };
            at += c.len_utf8();
            lowered += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        }
        at
    };
    found.map(move |start| {
        debug_assert!(start + len <= lower.len());
        (upto(start), upto(start + len))
    })
}

impl Hit {
    /// The line and the byte in it to go to.
    pub(super) const fn place(&self) -> (usize, usize) {
        (self.line, self.bytes.0)
    }

    /// Whether `line` can have the hit where it says, once its text changed.
    pub(super) fn is_in(&self, line: &Line<'_>) -> bool {
        let (from, to) = self.bytes;
        to <= text_len(line) && is_boundary(line, from) && is_boundary(line, to)
    }
}

impl PagerView {
    pub const fn toggle_whitespace(&mut self) {
        self.show_whitespace = !self.show_whitespace;
    }

    pub const fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
    }

    /// Toggle Markdown rendered ↔ source view. No-op (returns false)
    /// if this view doesn't have an alternate buffer (i.e. wasn't
    /// opened on a `.md`/`.markdown` file).
    ///
    /// **Scroll preservation:** the two views have different line
    /// counts (one rendered line ≠ one source line) so a literal
    /// scroll-index carryover would land arbitrarily. Instead we
    /// remember each side's last scroll position in `saved_alt_scroll`
    /// and restore it when the user comes back. The first time a
    /// view is visited there's no memory yet, so we fall back to a
    /// proportional projection of the departing scroll — close to
    /// the right neighborhood, never worse than the old "always
    /// reset to top" behaviour.
    pub fn toggle_markdown(&mut self) -> bool {
        let Some(alt) = self.alt_lines.take() else {
            return false;
        };
        self.inside = None;
        self.give_outline_the_keys(false);
        let old_scroll = self.scroll;
        let old_total = self.lines.len();
        let new_total = alt.len();
        let current = std::mem::replace(&mut self.lines, alt.into());
        self.alt_lines = Some(current.into());
        self.markdown_rendered = !self.markdown_rendered;

        let restored = self.saved_alt_scroll.take().unwrap_or_else(|| {
            // First visit: project proportionally so a user halfway
            // down the source lands halfway down the rendered view
            // (and vice versa). Bottom of one side maps to bottom of
            // the other. u128 for the multiply so the product of two
            // usize line indices can't overflow.
            if old_total <= 1 || new_total == 0 {
                0
            } else {
                let num = old_scroll as u128 * (new_total - 1) as u128;
                let denom = (old_total - 1) as u128;
                usize::try_from(num / denom).unwrap_or(usize::MAX)
            }
        });
        let max_index = new_total.saturating_sub(1);
        self.scroll = restored.min(max_index);
        self.saved_alt_scroll = Some(old_scroll);
        // The two sides have other text, and so other hits.
        self.find_matches_again();
        true
    }

    pub fn line_count(&self) -> usize {
        self.table
            .as_ref()
            .map_or(self.lines.len(), |table| table.rows())
    }

    /// Lines visible per "page" — viewport_height * columns.
    pub fn page_lines(&self, viewport_height: u16) -> usize {
        viewport_height as usize * self.columns.max(1) as usize
    }

    /// Maximum useful `scroll` value for the current layout. In multi-col
    /// the static partition means each column has its own chunk; the
    /// visible range is capped by the longest chunk minus viewport_h.
    /// In single-col, the obvious answer is `lines - viewport_h`, but
    /// that's wrong when `wrap` is on and lines exceed `body_w` —
    /// each wrapped line consumes multiple visual rows, and stopping
    /// at logical-line distance `viewport_h` from the end leaves the
    /// trailing lines invisible (the renderer fills the viewport with
    /// the wrapped portions of earlier lines and runs out of space
    /// before reaching them). When wrap is on and we have a cached
    /// `body_w` from the most recent render, we walk lines from the
    /// end summing visual rows; max_scroll = the highest logical line
    /// index whose inclusion still fits the viewport.
    pub fn scroll_max(&self, viewport_height: u16) -> usize {
        if self.columns.max(1) as usize > 1 {
            // Multi-col: bound by the longest column chunk. Wrap is irrelevant
            // here because multi-col is only used for pickers (find finder,
            // task viewer) where wrap is off. No EOF reservation (per-column
            // `[EOF]` is handled in the multi-col render).
            return Self::multi_col_max_scroll(
                &partition_lines_static(&self.lines, self.columns.max(1) as usize),
                viewport_height,
            );
        }
        self.end_in(viewport_height, self.wants_marker_row())
            .place
            .0
    }

    /// Whether the document scrolls one row past its end when it leaves no
    /// spare row for the `[EOF]` / `~` end marker, so the marker is reachable
    /// (like vim/less). Not while streaming (no marker yet) or when `[EOF]` is
    /// already a content line.
    const fn wants_marker_row(&self) -> bool {
        !self.streaming && !self.eof_in_content
    }

    /// Whether the last frame had more rows than the lines take, drawn from the
    /// first one.
    pub(super) fn leaves_rows_free(&self) -> bool {
        let rows = self.last_viewport_h.get();
        // A line takes a row at least, so a long view isn't measured.
        let few = self.lines.len() < usize::from(rows);
        self.columns <= 1 && few && self.end_in(rows, true).place == (0, 0)
    }

    /// Whether the view was scrolled as far down as it goes. A page that is all
    /// in view is at its top.
    pub(super) fn is_at_its_end(&self) -> bool {
        let (top, rows) = (self.top_place(), self.height_or_a_guess());
        // A line takes a row at least, so the text is measured near the end only.
        let near = self.lines.len().saturating_sub(top.0) <= usize::from(rows);
        self.columns <= 1
            && near
            && top != (0, 0)
            && top >= self.end_in(rows, self.wants_marker_row()).place
    }

    /// Keep the top row at or above the last one there is: in a line taller than
    /// the screen, that is a row inside it, not the line's start.
    pub(super) fn clamp_scroll(&mut self, viewport_height: u16) {
        if self.columns > 1 {
            self.scroll = self.scroll.min(self.scroll_max(viewport_height));
            return;
        }
        let end = self.end_in(viewport_height, self.wants_marker_row());
        if self.top_place() > end.place {
            self.put_on_top(end.place);
        }
    }

    pub fn scroll_by(&mut self, delta: i32, viewport_height: u16) {
        if let Some(table) = &mut self.table {
            table.scroll(delta as isize, viewport_height.into());
            return;
        }
        // The wheel moves the view under a selection, not the selection.
        if !self.is_visual() {
            self.stop_wanting();
        }
        self.step(delta, viewport_height);
        self.clamp_scroll(viewport_height);
    }

    /// Scroll by `delta`, stopping at the last line of *content* rather than at
    /// [`Self::scroll_max`].
    ///
    /// `scroll_max` deliberately reserves one row past the last line so the
    /// `[EOF]` / `~` end marker is reachable (vim/less parity). That's right for
    /// ordinary scrolling and wrong while drag-selecting: there is nothing to
    /// select on the marker row, so a drag held past the bottom scrolled into
    /// empty space and showed a `~`.
    pub fn scroll_by_within_content(&mut self, delta: i32, viewport_height: u16) {
        self.step(delta, viewport_height);
        let end = self.end_in(viewport_height, false);
        if self.top_place() > end.place {
            self.put_on_top(end.place);
        }
    }

    pub const fn scroll_to_top(&mut self) {
        self.scroll = 0;
        self.inside = None;
    }

    pub fn scroll_to_bottom(&mut self, viewport_height: u16) {
        if self.columns > 1 {
            self.scroll = self.scroll_max(viewport_height);
            return;
        }
        let end = self.end_in(viewport_height, self.wants_marker_row());
        self.put_on_top(end.place);
    }

    /// Put the start of line `line`, from 0, on the top row, or the document's
    /// end on the last one if that comes first.
    pub fn go_to_line(&mut self, line: usize) {
        self.scroll = line;
        self.inside = None;
        self.clamp_scroll_auto();
    }

    /// Whether the end is in view. The height is the last frame's: a fixed 40
    /// under-shoots on a tall terminal, and an auto-tail would then leave the
    /// top half with content and `~` markers in the rest until the user scrolls.
    pub fn is_at_bottom(&self) -> bool {
        let page = self.page_lines(self.height_or_a_guess());
        self.scroll >= self.line_count().saturating_sub(page)
    }

    /// Scroll-to-bottom using the viewport height the most recent
    /// render observed (cached in `last_viewport_h`). For
    /// streaming-capture auto-tail: the tick loop appends new
    /// output and wants to keep showing the latest, but it doesn't
    /// have direct access to terminal geometry. Before the first frame it
    /// guesses 40 rows and leaves `pending_scroll_to_bottom` set, so the
    /// frame that learns the real height puts the tail there before it is
    /// shown (`App::render`).
    pub fn scroll_to_bottom_auto(&mut self) {
        self.scroll_to_bottom(self.height_or_a_guess());
        if self.last_viewport_h.get() == 0 {
            self.pending_scroll_to_bottom.set(true);
        }
    }

    /// Clamp `scroll` to the document end using the viewport height the most
    /// recent render observed (`last_viewport_h`), falling back to a 40-row
    /// guess before the first frame. Mirrors [`Self::scroll_to_bottom_auto`].
    ///
    /// Call after any wholesale `lines` replacement (e.g. the git-view `|`
    /// layout toggle) or absolute `scroll` jump (e.g. `:N`) that doesn't
    /// itself clamp — a stale `scroll` left past the new end renders nothing,
    /// blanking the viewport.
    pub fn clamp_scroll_auto(&mut self) {
        self.clamp_scroll(self.height_or_a_guess());
    }

    /// The viewport's height in the last frame, or 40 rows before the first.
    pub(super) const fn height_or_a_guess(&self) -> u16 {
        match self.last_viewport_h.get() {
            0 => 40,
            height => height,
        }
    }

    /// Greatest scroll offset for a multi-column layout: the longest column
    /// chunk (each column scrolls independently within its chunk) minus the
    /// viewport. Split out so the render pass can pass a partition it already
    /// computed instead of re-partitioning (see [`Self::position_indicator_multi`]).
    fn multi_col_max_scroll(chunks: &[(usize, usize)], viewport_height: u16) -> usize {
        let longest = chunks.iter().map(|(s, e)| e - s).max().unwrap_or(0);
        longest.saturating_sub(viewport_height as usize)
    }

    /// The "Top" / "Bot" / "All" / "NN%" label from a scroll position, its max,
    /// and whether the whole document is on screen. Shared by the single- and
    /// multi-column indicator paths.
    ///
    /// `all_visible` is passed in rather than inferred from `max_scroll == 0`:
    /// a document that exactly fills the viewport is fully visible *and* has a
    /// reserved end-marker row to scroll into, so the two are no longer the
    /// same question.
    fn indicator_string(scroll: u128, max_scroll: u128, all_visible: bool) -> String {
        if all_visible {
            return "All".to_string();
        }
        if scroll == 0 {
            return "Top".to_string();
        }
        if scroll >= max_scroll {
            return "Bot".to_string();
        }
        let pct = scroll * 100 / max_scroll;
        format!("{pct}%")
    }

    /// Position indicator: "Top", "Bot", "All", or "NN%".
    /// Percentage is based on scroll progress through the "effective"
    /// document length — in multi-col that's the longest chunk, not the
    /// total line count, since each column's chunk scrolls independently.
    pub fn position_indicator(&self, viewport_height: u16) -> String {
        if self.columns > 1 {
            // Multi-col scrolls each chunk independently; "all visible" is
            // "the longest chunk fits", which is exactly its scroll_max == 0.
            let max = self.scroll_max(viewport_height);
            return Self::indicator_string(self.scroll as u128, max as u128, max == 0);
        }
        // One walk for both, as this runs on every frame.
        let end = self.end_in(viewport_height, self.wants_marker_row());
        let top = self.top_place();
        Self::indicator_string(
            self.depth(top),
            self.depth(end.place),
            top == (0, 0) && end.all_fits,
        )
    }

    /// Like [`Self::position_indicator`] but for a multi-column layout whose
    /// partition the caller already holds — avoids re-partitioning. The render
    /// pass computes the partition once and shares it across the body layout
    /// and this indicator (previously each re-ran `partition_lines_static`).
    pub(super) fn position_indicator_multi(
        &self,
        chunks: &[(usize, usize)],
        viewport_height: u16,
    ) -> String {
        let max = Self::multi_col_max_scroll(chunks, viewport_height);
        Self::indicator_string(self.scroll as u128, max as u128, max == 0)
    }

    // ---- Search ----------------------------------------------------------

    /// True when the pager is capturing text input for a `/` or `?` search.
    pub const fn is_typing_search(&self) -> bool {
        matches!(self.search, Search::Typing { .. })
    }

    /// Begin a forward (`/`) search: subsequent chars build the query and
    /// Enter commits it, landing on the first match at or *below* the current
    /// scroll (wrapping). `n` then repeats downward, `N` upward.
    pub fn begin_search(&mut self) {
        self.search = Search::Typing {
            query: String::new(),
            backward: false,
        };
    }

    /// Begin a backward (`?`) search: like [`Self::begin_search`] but the
    /// commit lands on the first match at or *above* the current scroll, and
    /// `n` repeats upward, `N` downward.
    pub fn begin_search_backward(&mut self) {
        self.search = Search::Typing {
            query: String::new(),
            backward: true,
        };
    }

    /// Append a char to the search buffer (only meaningful while typing).
    pub fn search_push_char(&mut self, c: char) {
        if let Search::Typing { query, .. } = &mut self.search {
            query.push(c);
        }
    }

    pub fn search_backspace(&mut self) {
        if let Search::Typing { query, .. } = &mut self.search {
            query.pop();
        }
    }

    /// Cancel an in-progress search and clear any active match state.
    pub fn cancel_search(&mut self) {
        self.search = Search::Off;
    }

    /// Commit the typed query: find matching lines, then jump to the match
    /// nearest the current scroll in the search's direction (forward → first
    /// at/below, backward → first at/above; each wraps). No matches → revert
    /// to Off, or go on in the lines still to come, and return false so the
    /// caller can flash.
    pub fn commit_search(&mut self, viewport_height: u16) -> bool {
        let (query, backward) = match std::mem::replace(&mut self.search, Search::Off) {
            Search::Typing { query, backward } => (query, backward),
            other => {
                self.search = other;
                return true;
            }
        };
        if self.table.is_some() {
            return self.commit_table_search(&query, backward);
        }
        if query.is_empty() {
            return true;
        }
        let matches = hits_in(&self.lines, &query, self.tab_rule());
        let found = !matches.is_empty();
        if !found && !self.search_goes_on() {
            return false;
        }
        self.search = Search::Active {
            query,
            matches,
            cursor: 0,
            backward,
        };
        if found {
            self.stop_wanting();
            self.go_to_the_first_hit(viewport_height);
        }
        found
    }

    /// The place a new search looks from: the start of the top row, but for a
    /// backward one the end of the top line, whose hits are all in view, unless
    /// that line is taller than the viewport and read a part at a time.
    pub(super) fn search_begins(&self, viewport_height: u16) -> (usize, usize) {
        let (line, byte) = self.top_place();
        if self.search_is_backward() && !self.top_line_is_tall(viewport_height) {
            return (line, usize::MAX);
        }
        (line, byte)
    }

    /// Go to the hit a new search lands on, relative to the current scroll and
    /// honouring the search's direction (rather than always snapping to the top
    /// of the file). There is one at least.
    pub(super) fn go_to_the_first_hit(&mut self, viewport_height: u16) {
        self.has_gone_to_a_hit();
        let from = self.search_begins(viewport_height);
        let Search::Active {
            matches,
            cursor,
            backward,
            ..
        } = &mut self.search
        else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        *cursor = matches.nearest(from, *backward);
        if let Some(hit) = matches.get(*cursor) {
            self.scroll_to_match(hit, viewport_height);
        }
    }

    /// Put the search where `n` goes to the hit nearest to the picker's cursor
    /// or the top of the view, in the search's direction.
    pub(super) fn put_search_before_the_reader(&mut self) {
        let from = self.picker_cursor.map_or(self.top_place(), |row| (row, 0));
        let Search::Active {
            matches,
            cursor,
            backward,
            ..
        } = &mut self.search
        else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        let next = matches.first_from(from);
        // On the reader's line, whose match may be further in.
        *cursor = if matches.get(next).is_some_and(|hit| hit.line == from.0) {
            next
        } else if *backward {
            next % matches.len()
        } else {
            next.checked_sub(1).unwrap_or(matches.len() - 1)
        };
    }

    /// Search the lines again after they were replaced, so `n` and `N` go to
    /// lines that match now. The search goes on from the picker's cursor, or
    /// the top of the view: from its line if that matches, else `n` goes to
    /// the nearest match in the search's direction. With no match left the
    /// search ends.
    pub fn find_matches_again(&mut self) {
        if !self.has_hits_in_the_new_lines() {
            self.search = Search::Off;
        }
    }

    /// [`Self::find_matches_again`] after a fold. While something is `folded`
    /// a search with no hit left stays, to have its hits again once they are
    /// unfolded.
    pub fn find_matches_among_folds(&mut self, folded: bool) {
        if !self.has_hits_in_the_new_lines() && !folded {
            self.search = Search::Off;
        }
    }

    /// Search the lines again, and whether anything matches.
    fn has_hits_in_the_new_lines(&mut self) -> bool {
        let rule = self.tab_rule();
        let Search::Active { query, matches, .. } = &mut self.search else {
            return true;
        };
        *matches = hits_in(&self.lines, query, rule);
        if matches.is_empty() {
            return false;
        }
        self.put_search_before_the_reader();
        true
    }

    /// The search there is, once it is committed.
    pub(super) fn searched(&self) -> Option<Searched> {
        let Search::Active {
            query, backward, ..
        } = &self.search
        else {
            return None;
        };
        Some(Searched {
            query: query.clone(),
            backward: *backward,
            hit: self.current_hit(),
        })
    }

    /// Take up a search where it was, the view being at its place: on the same
    /// hit if there are as many, else before the one nearest to the reader.
    pub(super) fn search_again(&mut self, searched: Searched) {
        self.search = Search::Active {
            query: searched.query,
            matches: Hits::default(),
            cursor: 0,
            backward: searched.backward,
        };
        self.find_matches_among_folds(self.is_folded());
        self.stay_on_hit(searched.hit);
    }

    /// Step the active-search cursor by one match in match-index order
    /// (wraps). `forward` true → next index, false → previous. No-op unless a
    /// search is active.
    fn step_match(&mut self, forward: bool, viewport_height: u16) {
        if let Search::Active { matches, .. } = &self.search
            && (matches.last()).is_some_and(|hit| hit.line >= self.lines.len())
        {
            self.find_matches_again();
        }
        let Search::Active {
            matches, cursor, ..
        } = &mut self.search
        else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        // The one before it may be among the lines still to come.
        if !forward && *cursor == 0 && self.more_above && !self.no_hit_yet {
            if let Some(oldest) = matches.get(0) {
                self.scroll_to_match(oldest, viewport_height);
            }
            self.flash = Some(format!("the oldest match so far: {LOADING_ABOVE}"));
            return;
        }
        let step = |at: usize| {
            if forward {
                (at + 1) % matches.len()
            } else {
                at.checked_sub(1).unwrap_or(matches.len() - 1)
            }
        };
        let row = matches.get(*cursor).map(|hit| hit.line);
        *cursor = step(*cursor);
        // A picker's cursor goes by rows: on to a row that isn't this one.
        if self.picker_cursor.is_some() {
            for _ in 1..matches.len() {
                if matches.get(*cursor).map(|hit| hit.line) != row {
                    break;
                }
                *cursor = step(*cursor);
            }
        }
        let hit = matches.get(*cursor);
        self.has_gone_to_a_hit();
        if let Some(hit) = hit {
            self.scroll_to_match(hit, viewport_height);
        }
    }

    /// True when the active search was initiated backward (`?`).
    const fn search_is_backward(&self) -> bool {
        matches!(self.search, Search::Active { backward: true, .. })
    }

    /// Advance to the next match in match-index order (wraps). The picker
    /// pagers bind `n`/`N` straight to this / [`Self::search_prev`]; their
    /// search is always forward, so direction-awareness isn't needed.
    pub fn search_next(&mut self, viewport_height: u16) {
        self.step_match(true, viewport_height);
    }

    /// Step to the previous match in match-index order (wraps).
    pub fn search_prev(&mut self, viewport_height: u16) {
        self.step_match(false, viewport_height);
    }

    /// Repeat the active search in its initiating direction (`n`): downward
    /// for a `/` search, upward for a `?` search.
    pub fn search_repeat(&mut self, viewport_height: u16) {
        let forward = !self.search_is_backward();
        self.step_match(forward, viewport_height);
        self.picker_to_match();
    }

    /// Repeat the active search against its initiating direction (`N`).
    pub fn search_repeat_opposite(&mut self, viewport_height: u16) {
        let forward = self.search_is_backward();
        self.step_match(forward, viewport_height);
        self.picker_to_match();
    }

    /// A picker's cursor to the current match: in a picker the cursor, not a
    /// match colour, shows where `n` and `N` went.
    fn picker_to_match(&mut self) {
        if self.picker_cursor.is_some()
            && let Some(line) = self.current_match_line()
        {
            self.picker_cursor = Some(line);
        }
    }

    /// Returns the line index of the current search match, if any.
    pub fn current_match_line(&self) -> Option<usize> {
        if let Search::Active {
            matches, cursor, ..
        } = &self.search
        {
            matches.get(*cursor).map(|hit| hit.line)
        } else {
            None
        }
    }

    /// Scroll the viewport so `line_idx` is roughly a third of the way
    /// down — gives context above and more content below.
    ///
    /// In multi-column mode `scroll` is interpreted per-column (each
    /// column applies the same offset within its own chunk), so a
    /// match in column 2+ has to be translated to a chunk-local
    /// offset before being assigned to `self.scroll` — otherwise the
    /// global line index gets clamped to `scroll_max` (= longest
    /// chunk minus viewport_h) and every column pins to the bottom
    /// of its chunk, hiding the match. Symptom: `/show` then `n n n`
    /// in the help pager left the view stuck at the bottom.
    fn scroll_to_match(&mut self, hit: Hit, viewport_height: u16) {
        self.put_in_view(hit, viewport_height);
        self.now_reading(self.section_of(hit.line));
    }

    fn put_in_view(&mut self, hit: Hit, viewport_height: u16) {
        let line_idx = hit.line;
        let rows = usize::from(viewport_height) / 3;
        if let Some(place) = self.place_showing(line_idx, hit.bytes.0, rows, viewport_height) {
            self.put_on_top(place);
            self.clamp_scroll(viewport_height);
            return;
        }
        self.inside = None;
        let third = i64::from(viewport_height) / 3;
        let ncols = self.columns.max(1) as usize;
        let local_idx = if ncols > 1 {
            partition_lines_static(&self.lines, ncols)
                .into_iter()
                .find(|(s, e)| (*s..*e).contains(&line_idx))
                .map_or(line_idx, |(s, _)| line_idx - s)
        } else {
            line_idx
        };
        let target = local_idx as i64 - third;
        let scroll = target.max(0);
        self.scroll = usize::try_from(scroll).unwrap_or(usize::MAX);
        self.clamp_scroll(viewport_height);
        // The lines above it may take more rows than there are.
        if let Some(place) = self.place_if_below_the_screen(line_idx, rows, viewport_height) {
            self.put_on_top(place);
            self.clamp_scroll(viewport_height);
        }
    }

    /// The line of the hit `n` was last on.
    #[cfg(test)]
    pub fn current_hit_line(&self) -> Option<usize> {
        match &self.search {
            Search::Active {
                matches, cursor, ..
            } => matches.get(*cursor).map(|hit| hit.line),
            _ => None,
        }
    }

    /// Which hit the search is on, and of how many.
    pub(super) const fn current_hit(&self) -> Option<(usize, usize)> {
        match &self.search {
            Search::Active {
                matches, cursor, ..
            } => Some((*cursor, matches.len())),
            _ => None,
        }
    }

    /// Put the search back on `hit` of the same text wrapped anew. A wrap that
    /// broke or joined one leaves another count, and the search where
    /// [`Self::find_matches_again`] put it.
    pub(super) const fn stay_on_hit(&mut self, hit: Option<(usize, usize)>) {
        if let Search::Active {
            matches, cursor, ..
        } = &mut self.search
            && let Some((on, of)) = hit
            && matches.len() == of
        {
            *cursor = on;
        }
    }

    /// For the render layer: is the given line index one of the search
    /// matches? (Returns (is_match, is_current_match).)
    pub(super) fn match_state(&self, line_idx: usize) -> (bool, bool) {
        match &self.search {
            Search::Active {
                matches, cursor, ..
            } => (
                matches
                    .get(matches.first_from((line_idx, 0)))
                    .is_some_and(|hit| hit.line == line_idx),
                matches.get(*cursor).is_some_and(|hit| hit.line == line_idx),
            ),
            _ => (false, false),
        }
    }

    /// Whether a search has marked the lines it hit.
    pub(crate) const fn is_searched(&self) -> bool {
        matches!(self.search, Search::Active { .. })
    }

    /// Whether the view is drawn with no box around it: over the full width, or
    /// in the lower pane, whose program has none either.
    pub(super) const fn is_borderless(&self) -> bool {
        self.full_width || matches!(self.mount, Mount::LowerPane)
    }

    /// Whether the bottom row is a footer: for a status, for a flash with no
    /// title row to go in, and always in several columns, whose layout would
    /// change with the height.
    pub(super) fn has_footer(&self) -> bool {
        self.columns > 1
            || (self.is_borderless() && self.flash.is_some())
            || self.status_text().is_some()
    }

    /// Current search status for the footer line (e.g. `/foo 3/17`).
    pub(super) fn status_text(&self) -> Option<String> {
        if let Some(sel) = self.visual {
            let (lo, hi) = sel.range();
            let count = hi - lo + 1;
            return Some(match sel.kind {
                VisualKind::Line => format!(
                    "-- VISUAL --  L{}-L{}  ({count} line{})",
                    lo + 1,
                    hi + 1,
                    if count == 1 { "" } else { "s" },
                ),
                VisualKind::Char => {
                    let ((s_line, s_col), (e_line, e_col)) = sel.char_endpoints();
                    format!(
                        "-- VISUAL --  L{}C{}-L{}C{}  ({count} line{})",
                        s_line + 1,
                        s_col + 1,
                        e_line + 1,
                        e_col + 1,
                        if count == 1 { "" } else { "s" },
                    )
                }
                VisualKind::Block => {
                    let (lo_col, hi_col) = sel.col_range();
                    let cols = hi_col - lo_col + 1;
                    format!(
                        "-- VISUAL BLOCK --  L{}-L{} C{}-C{}  ({count}×{cols})",
                        lo + 1,
                        hi + 1,
                        lo_col + 1,
                        hi_col + 1,
                    )
                }
            });
        }
        if let Some(ref buf) = self.jump_buf {
            return Some(if self.picker == Some(super::PickerKind::Worktrees) {
                format!("[{buf}_]  Enter to switch, Esc to drop")
            } else {
                format!(":{buf}_")
            });
        }
        match &self.search {
            Search::Off => match &self.table {
                Some(table) => table.find_status(),
                None => self.top_so_far().map(str::to_owned),
            },
            Search::Typing { query, backward } => {
                Some(format!("{}{query}_", search_sigil(*backward)))
            }
            Search::Active {
                query,
                matches,
                backward,
                ..
            } if matches.is_empty() => {
                let none = if self.streaming || self.more_below() {
                    "0 so far"
                } else {
                    "0 shown"
                };
                Some(format!("{}{query}  {none}", search_sigil(*backward)))
            }
            Search::Active {
                query,
                matches,
                cursor,
                backward,
            } => Some(format!(
                "{}{query}  {}/{}",
                search_sigil(*backward),
                cursor + 1,
                matches.len()
            )),
        }
    }
}
