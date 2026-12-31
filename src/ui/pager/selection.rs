//! `PagerView` visual / placement selection: Line and Block visual modes, the
//! placement cursor (vi-motion positioning), and visual-range yank. Verbatim.

use super::{PagerView, PlacementCursor, Search, VisualKind, VisualSelection};

use super::layout::{char_at, line_plain_text, next_word_start, prev_word_start, rows_from};
use super::tabs::{TabRule, Tabs};
use crate::ui::hidden;
use ratatui::text::Line;

impl PagerView {
    pub(super) const fn tab_rule(&self) -> TabRule {
        TabRule {
            width: self.tab_width,
            stops: self.tab_stops,
        }
    }

    /// How `line`, one of the view's, lays out its tabs.
    pub(super) fn tabs(&self, line: &Line<'_>) -> Tabs {
        self.tab_rule().of(line)
    }

    /// True while the user is selecting a line range with `V`.
    pub const fn is_visual(&self) -> bool {
        self.visual.is_some()
    }

    /// Whether the user is marking rows of this view: they placed a cursor or
    /// opened a selection, or are `dragging` one. A drag that is over was
    /// copied as it ended.
    pub fn is_marking(&self, dragging: bool) -> bool {
        let open = |v: VisualSelection| dragging || v.kind != VisualKind::Char;
        self.placement.is_some() || self.visual.is_some_and(open)
    }

    /// Start a line visual selection immediately at the top visible
    /// line, skipping the placement-arm step. Test-only: the `V` key
    /// arms a line placement first (see [`Self::enter_placement_line`]),
    /// so production never enters a line visual without a chosen anchor.
    /// Tests use this to exercise the visual-mode mechanics directly.
    #[cfg(test)]
    pub fn enter_visual(&mut self) {
        self.enter_visual_with_kind(VisualKind::Line);
    }

    /// Enter (or upgrade to) `Block` visual mode. Anchors at the
    /// top visible line, column 0. If a `Line` selection is
    /// already active, preserve its anchor / cursor and just
    /// flip the kind — vim does the same when you press `^v`
    /// inside an active `V` selection.
    pub fn enter_visual_block(&mut self) {
        if let Some(sel) = self.visual.as_mut() {
            sel.kind = VisualKind::Block;
            // Keep anchor/cursor lines as-is. Columns default to
            // 0/0 if they were never set (Line mode ignored them).
        } else {
            self.enter_visual_with_kind(VisualKind::Block);
        }
    }

    /// Enter pre-visual-block "placement" state (`^v`). A navigation
    /// cursor lands at (top visible line, col 0); the user can
    /// then move it with vi motions (`hjkl`, `w`/`b`, `0`/`$`,
    /// `gg`/`G`) before committing to a visual block selection
    /// via a second `^v` or to Line visual via `V`. `Esc` cancels.
    pub fn enter_placement(&mut self) {
        self.enter_placement_with_kind(VisualKind::Block);
    }

    /// Enter line "placement" state (`V`). The double-tap `V` arm:
    /// the first `V` drops a line cursor at the top visible line so
    /// the user can move it (`j`/`k`/`gg`/`G`/…) to the *exact* line
    /// the selection should start on; the second `V` anchors a visual
    /// line selection there. `Esc` cancels.
    pub fn enter_placement_line(&mut self) {
        self.enter_placement_with_kind(VisualKind::Line);
    }

    fn enter_placement_with_kind(&mut self, kind: VisualKind) {
        self.stop_wanting();
        if self.lines.is_empty() {
            return;
        }
        // Clear any active selection so placement and visual are
        // mutually exclusive (they share the cursor highlight).
        self.visual = None;
        let row = self.scroll.min(self.lines.len() - 1);
        self.placement = Some(PlacementCursor { row, col: 0, kind });
    }

    pub const fn cancel_placement(&mut self) {
        self.stop_wanting();
        self.placement = None;
    }

    pub const fn is_placement(&self) -> bool {
        self.placement.is_some()
    }

    /// Commit placement → visual block. Anchor lands at the
    /// placement cursor; initial selection is the single cell.
    pub const fn commit_placement_to_visual_block(&mut self) {
        self.stop_wanting();
        let Some(p) = self.placement.take() else {
            return;
        };
        self.visual = Some(VisualSelection {
            anchor: p.row,
            cursor: p.row,
            anchor_col: p.col,
            cursor_col: p.col,
            kind: VisualKind::Block,
        });
    }

    /// Commit placement → visual line at the placement cursor row.
    /// `V` from placement: skip block setup, start a line-visual
    /// selection from the row the cursor is on.
    pub const fn commit_placement_to_visual_line(&mut self) {
        self.stop_wanting();
        let Some(p) = self.placement.take() else {
            return;
        };
        self.visual = Some(VisualSelection {
            anchor: p.row,
            cursor: p.row,
            anchor_col: 0,
            cursor_col: 0,
            kind: VisualKind::Line,
        });
    }

    /// Number of columns in `lines[row]` for cursor-clamp math.
    /// Returns 0 if the row is out of range or empty.
    pub(super) fn placement_row_len(&self, row: usize) -> usize {
        self.lines.get(row).map_or(0, |l| {
            self.tabs(l).columns(l.spans.iter().map(|s| &*s.content))
        })
    }

    /// Text of a line, joined across spans, its tabs laid out. Used for
    /// vi-style word motions where styling is irrelevant.
    fn placement_row_text(&self, row: usize) -> String {
        self.lines.get(row).map_or_else(String::new, |l| {
            self.tabs(l).laid_out(&line_plain_text(l)).into_owned()
        })
    }

    pub fn placement_move(&mut self, delta_row: isize, delta_col: isize, viewport_height: u16) {
        self.stop_wanting();
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let Some(p) = self.placement else {
            return;
        };
        let new_row = (p.row as isize + delta_row).clamp(0, n as isize - 1) as usize;
        // Compute the clamp bound via the shared row-length helper before
        // re-borrowing `placement` mutably.
        let max_col = self.placement_row_len(new_row).saturating_sub(1);
        let new_col = (p.col as isize + delta_col).max(0).min(max_col as isize) as usize;
        if let Some(p) = self.placement.as_mut() {
            p.row = new_row;
            p.col = new_col;
        }
        self.scroll_to_keep_visible(new_row, viewport_height);
    }

    pub const fn placement_line_start(&mut self) {
        self.stop_wanting();
        if let Some(p) = self.placement.as_mut() {
            p.col = 0;
        }
    }

    pub fn placement_line_end(&mut self) {
        self.stop_wanting();
        let Some(row) = self.placement.as_ref().map(|p| p.row) else {
            return;
        };
        let row_len = self.placement_row_len(row);
        if let Some(p) = self.placement.as_mut() {
            p.col = row_len.saturating_sub(1);
        }
    }

    /// Vi `w`: jump to the next word start on the current row.
    /// Wraps to col 0 of the next non-empty row when no word
    /// remains. Word characters are alphanumeric + `_` (vi's
    /// default `iskeyword`); transitions in/out of that class
    /// count as a word boundary.
    pub fn placement_word_forward(&mut self) {
        self.stop_wanting();
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let (row, col) = match self.placement {
            Some(p) => (p.row, p.col),
            None => return,
        };
        let chars: Vec<char> = self.placement_row_text(row).chars().collect();
        let target = next_word_start(&chars, col);
        // Read the next row's text up front if we'll need to wrap,
        // so the second `placement.as_mut()` borrow below doesn't
        // overlap with an immutable borrow of `self`.
        let next_row_text = if target.is_none() && row + 1 < n {
            Some(self.placement_row_text(row + 1))
        } else {
            None
        };
        let Some(p) = self.placement.as_mut() else {
            return;
        };
        if let Some(next_col) = target {
            p.col = next_col;
        } else if let Some(next_text) = next_row_text {
            p.row = row + 1;
            p.col = next_text
                .chars()
                .position(|c| !c.is_whitespace())
                .unwrap_or(0);
        }
    }

    /// Vi `b`: jump to the previous word start on the current row.
    /// Wraps to the last word of the previous row when no word
    /// precedes the cursor on this row.
    pub fn placement_word_backward(&mut self) {
        self.stop_wanting();
        if self.lines.is_empty() {
            return;
        }
        let (row, col) = match self.placement {
            Some(p) => (p.row, p.col),
            None => return,
        };
        let chars: Vec<char> = self.placement_row_text(row).chars().collect();
        let target = prev_word_start(&chars, col);
        let prev_row_chars: Option<Vec<char>> = if target.is_none() && row > 0 {
            Some(self.placement_row_text(row - 1).chars().collect())
        } else {
            None
        };
        let Some(p) = self.placement.as_mut() else {
            return;
        };
        if let Some(prev_col) = target {
            p.col = prev_col;
        } else if let Some(prev_chars) = prev_row_chars {
            p.row = row - 1;
            // End-of-line: the previous word-start is `prev_word_start` from
            // one-past-the-last char (equivalent to a dedicated last-word scan).
            p.col = prev_word_start(&prev_chars, prev_chars.len()).unwrap_or(0);
        }
    }

    pub fn placement_jump_to(&mut self, row: usize, viewport_height: u16) {
        self.stop_wanting();
        self.put_placement_on(row, viewport_height);
    }

    pub(super) fn put_placement_on(&mut self, row: usize, viewport_height: u16) {
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let target = row.min(n - 1);
        let row_len = self.placement_row_len(target);
        let Some(p) = self.placement.as_mut() else {
            return;
        };
        p.row = target;
        p.col = p.col.min(row_len.saturating_sub(1));
        self.scroll_to_keep_visible(target, viewport_height);
    }

    fn enter_visual_with_kind(&mut self, kind: VisualKind) {
        self.stop_wanting();
        if self.lines.is_empty() {
            return;
        }
        let max = self.lines.len() - 1;
        let start = self.scroll.min(max);
        self.visual = Some(VisualSelection {
            anchor: start,
            cursor: start,
            anchor_col: 0,
            cursor_col: 0,
            kind,
        });
    }

    pub const fn cancel_visual(&mut self) {
        self.stop_wanting();
        self.visual = None;
    }

    /// Move the visual-mode cursor by `delta` lines (clamped to the
    /// buffer), and auto-scroll the viewport so the cursor stays
    /// visible. No-op when not in visual mode.
    pub fn visual_move(&mut self, delta: isize, viewport_height: u16) {
        self.stop_wanting();
        let Some(sel) = self.visual.as_mut() else {
            return;
        };
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let new = (sel.cursor as isize + delta).clamp(0, n as isize - 1) as usize;
        sel.cursor = new;
        self.scroll_to_keep_visible(new, viewport_height);
    }

    /// Jump the visual-mode cursor to a specific line, scrolling as
    /// needed. Used by `g`/`G`/`:N` while a selection is active.
    pub fn visual_jump_to(&mut self, line: usize, viewport_height: u16) {
        self.stop_wanting();
        self.put_selection_end_on(line, viewport_height);
    }

    pub(super) fn put_selection_end_on(&mut self, line: usize, viewport_height: u16) {
        let Some(sel) = self.visual.as_mut() else {
            return;
        };
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let target = line.min(n - 1);
        sel.cursor = target;
        self.scroll_to_keep_visible(target, viewport_height);
    }

    /// Adjust `scroll` so `line` is in the viewport. Visual cursor
    /// helper, factored out so both `visual_move` and `visual_jump_to`
    /// share the same edge logic.
    ///
    /// Wrap-aware: when `wrap` is on, a logical line can occupy several
    /// visual rows, so the naive "1 logical line = 1 row" math
    /// (`bot = top + vh`) let the cursor slide off the bottom without
    /// scrolling. With a cached `body_w`, we count *visual* rows between
    /// the top and `line`; if they overflow the viewport, scroll down just
    /// enough to pin `line` to the bottom (walking back from `line`
    /// accumulating visual rows). A single logical line taller than the
    /// whole viewport pins to its own top.
    pub(super) fn scroll_to_keep_visible(&mut self, line: usize, viewport_height: u16) {
        let vh = viewport_height as usize;
        if vh == 0 {
            return;
        }
        // Above the top → pin `line` to the top regardless of wrap.
        if line < self.scroll {
            self.scroll = line;
            self.inside = None;
            return;
        }
        let body_w = self.last_body_w.get() as usize;
        if !self.wrap || body_w == 0 {
            // Logical-row math: one line per row.
            if line >= self.scroll + vh {
                self.scroll = (line + 1).saturating_sub(vh);
            }
            return;
        }
        // Wrap on: scroll down only if `line` would fall off the bottom.
        // Walk *back* from `line` accumulating visual rows until the budget is
        // spent; the earliest line that still fits is where the viewport must
        // start to keep `line` at the bottom. This is also the fits-check —
        // if the walk reaches `self.scroll` before overflowing, the cursor is
        // already visible and `new_top <= self.scroll`, so we never scroll up
        // here (the `line < self.scroll` case is handled above). O(vh), not
        // O(line - scroll): it stops as soon as the budget overflows.
        let mut acc = 0usize;
        let mut new_top = line;
        for i in (0..=line).rev() {
            // The top line's rows are those from the top one on.
            let (from, before) = self.starts_at(i);
            let line = &self.lines[i];
            let tabs = self.tabs(line).after(before);
            // One row over the budget is enough to know that it doesn't fit.
            acc += rows_from(line, from, body_w, tabs, vh + 1 - acc);
            if acc > vh {
                break;
            }
            new_top = i;
        }
        // Only ever scroll *down* to follow the cursor: if the cursor is
        // already visible from the current top, `new_top` lands at or before
        // it, and we must not yank the view downward.
        if new_top > self.scroll {
            self.scroll = new_top;
        }
    }

    /// Move the block-mode column cursor by `delta` characters.
    /// Clamped at column 0 on the left; uncapped on the right
    /// (selection past the line end is allowed — vim does the same;
    /// short rows in the rectangle just contribute fewer chars to
    /// the yanked output). No-op outside block mode.
    pub fn visual_col_move(&mut self, delta: isize) {
        self.stop_wanting();
        let Some(sel) = self.visual.as_mut() else {
            return;
        };
        if sel.kind != VisualKind::Block {
            return;
        }
        let new = (sel.cursor_col as isize + delta).max(0) as usize;
        sel.cursor_col = new;
    }

    /// Yank the visual-mode selection to the clipboard and exit.
    /// `Line` mode joins whole rows with newlines; `Block` mode
    /// joins the rectangular slice (rows × columns), where each
    /// row contributes `line[lo_col..=hi_col]` (character indices,
    /// not display columns) — rows shorter than the range
    /// contribute their available chars and stop. A tab is taken
    /// whole and once, wherever the range touches it. Returns the
    /// number of rows yanked. The header rule is the same as the
    /// full-buffer yank — when partial-range, the source context
    /// is *more* useful, not less.
    /// Extract the visual selection text for clipboard yank (`y/Y` in visual
    /// mode). Clears the selection. Returns `(text, count, in_block)` where
    /// `count` is the number of lines/rows and `in_block` distinguishes block
    /// vs. line mode for the flash message. Returns `None` on no selection or
    /// empty buffer — caller can skip the copy.
    pub fn visual_yank_text(&mut self, include_title: bool) -> Option<(String, usize, bool)> {
        let sel = self.visual?;
        if self.lines.is_empty() {
            self.visual = None;
            return None;
        }
        let in_block = sel.kind == crate::ui::pager::VisualKind::Block;
        let max = self.lines.len() - 1;
        let (lo, hi) = sel.range();
        let (lo, hi) = (lo.min(max), hi.min(max));
        let text = match sel.kind {
            crate::ui::pager::VisualKind::Line => self.copy_text(lo..hi + 1).join("\n"),
            crate::ui::pager::VisualKind::Block => {
                let (lo_col, hi_col) = sel.col_range();
                let row = |i: usize| {
                    let line = &self.lines[i];
                    let plain = self.display_only.text(i, line)?;
                    let tabs = self.tabs(line);
                    // All of an emoji whose cell an edge of the block is in.
                    let drawn = tabs.laid_out(&plain);
                    let (from, to) = (
                        hidden::cell_start(&drawn, lo_col),
                        hidden::cell_end(&drawn, hi_col),
                    );
                    Some(tabs.between(&plain, from, to))
                };
                (lo..=hi).filter_map(row).collect::<Vec<_>>().join("\n")
            }
            // Charwise: the first line from its start column to the end, whole
            // lines between, the last line up to its end column. A single-line
            // selection is the intersection of both bounds.
            //
            // Trailing whitespace is trimmed per line, not globally: `lines`
            // carries render-padded content, and an untrimmed multi-line copy
            // pastes a ragged block of spaces. A tab is never padding.
            crate::ui::pager::VisualKind::Char => {
                let ((s_line, s_col), (e_line, e_col)) = sel.char_endpoints();
                let (s_line, e_line) = (s_line.min(max), e_line.min(max));
                let mut out: Vec<String> = Vec::with_capacity(e_line - s_line + 1);
                for idx in s_line..=e_line {
                    let Some(plain) = self.display_only.text(idx, &self.lines[idx]) else {
                        continue;
                    };
                    let tabs = self.tabs(&self.lines[idx]);
                    // All of an emoji that `s_col` or `e_col` is inside.
                    let from = if idx == s_line {
                        hidden::cell_start(&tabs.laid_out(&plain), s_col)
                    } else {
                        0
                    };
                    let to = if idx == e_line {
                        hidden::cell_end(&tabs.laid_out(&plain), e_col)
                    } else {
                        usize::MAX
                    };
                    let mut piece = tabs.between(&plain, from, to);
                    let padding = |c: char| c.is_whitespace() && c != '\t';
                    piece.truncate(piece.trim_end_matches(padding).len());
                    out.push(piece);
                }
                out.join("\n")
            }
        };
        let count = hi - lo + 1;
        self.visual = None;
        Some((self.with_title_header(text, include_title), count, in_block))
    }

    /// Map an **absolute screen position** to `(line_index, char_col)` in this
    /// view, or `None` when it names no character.
    ///
    /// Everything it needs comes from what the renderer recorded on the last
    /// frame — `last_content_area` for where the content landed and `last_body_w`
    /// for the wrap width. Nothing is re-derived, because every re-derivation
    /// (mount→rect, borders, `full_width`, the gutter formula) is a chance for the
    /// highlight and the copied text to disagree about which character the pointer
    /// was on. `visual_rows_capped` stays the sole owner of the wrap math for the same
    /// reason.
    ///
    /// `None` for: a pointer outside the content rect, over a time or line-number
    /// gutter, or past the last line. None of those is a character position.
    pub fn hit_test(&self, col: u16, row: u16) -> Option<(usize, usize)> {
        let area = self.last_content_area.get();
        if area.width == 0
            || area.height == 0
            || col < area.x
            || row < area.y
            || col >= area.x.saturating_add(area.width)
            || row >= area.y.saturating_add(area.height)
        {
            return None;
        }
        let row_off = row - area.y;
        let gutter_w = self.gutter_width();
        let col_off = usize::from(col - area.x);
        if col_off < gutter_w {
            return None; // over a gutter
        }
        let body_w = usize::from(self.last_body_w.get()).max(1);
        let target = usize::from(row_off);

        // Walk forward from the scroll position, spending each line's visual rows,
        // until `target` lands inside one. With wrap off every line is one row, so
        // this degenerates to `scroll + target`.
        let mut consumed = 0usize;
        for (offset, line) in self.lines.iter().enumerate().skip(self.scroll) {
            // The top row can start inside its line.
            let (from, before) = self.starts_at(offset);
            let tabs = self.tabs(line).after(before);
            let rows = if self.wrap {
                rows_from(line, from, body_w, tabs, target + 1 - consumed)
            } else {
                1
            };
            if target < consumed + rows {
                let wrapped_row = target - consumed;
                // Past the end of the line it is the last character: that
                // selects to the end rather than nothing, as every editor does.
                let at = (wrapped_row, col_off - gutter_w);
                let width = self.wrap.then_some(body_w);
                let char = char_at(line, from, width, tabs, at);
                return Some((offset, before + char));
            }
            consumed += rows;
        }
        None // past the last line
    }

    /// The gutters' width in cells, as `render.rs` draws them.
    pub fn gutter_width(&self) -> usize {
        let basis = self.lines.len().max(self.line_count_hint.unwrap_or(0));
        let (times, numbers, mark) = self.gutter_widths(basis);
        times + numbers + mark
    }

    /// Begin a charwise selection at `(line, col)` — the mouse-press half of a
    /// drag. Anchor and cursor coincide until the pointer moves.
    pub const fn begin_char_selection(&mut self, line: usize, col: usize) {
        self.stop_wanting();
        self.visual = Some(VisualSelection {
            anchor: line,
            anchor_col: col,
            cursor: line,
            cursor_col: col,
            kind: VisualKind::Char,
        });
    }

    /// Extend an in-progress charwise selection to `(line, col)`. Ignored unless a
    /// charwise selection is active, so a `V`/`^v` selection can't be hijacked
    /// mid-drag.
    pub const fn extend_char_selection(&mut self, line: usize, col: usize) {
        if let Some(sel) = self.visual.as_mut()
            && matches!(sel.kind, VisualKind::Char)
        {
            sel.cursor = line;
            sel.cursor_col = col;
        }
    }

    /// Whether a charwise selection is active and actually spans something — the
    /// release-time test for "was this a drag or just a click?".
    pub fn char_selection_is_nonempty(&self) -> bool {
        self.visual.is_some_and(|s| {
            matches!(s.kind, VisualKind::Char)
                && (s.anchor != s.cursor || s.anchor_col != s.cursor_col)
        })
    }

    /// Clamp any state holding line indices into the buffer after `lines`
    /// has been replaced wholesale (e.g. a streaming task viewer front-trims
    /// at `TASK_BUFFER_CAP`, or `apply_exit_event` rebuilds the view). A
    /// visual selection / placement cursor whose rows now point past the end
    /// would otherwise yank the wrong content (or, before the yank clamp,
    /// panic), and `Search::Active` match indices would highlight the wrong
    /// lines. Call this at every site that reassigns `self.lines` under a
    /// potentially-active selection or search.
    pub fn clamp_state_to_lines(&mut self) {
        let len = self.lines.len();
        if len == 0 {
            self.visual = None;
            self.placement = None;
        } else {
            let max = len - 1;
            if let Some(sel) = self.visual.as_mut() {
                sel.anchor = sel.anchor.min(max);
                sel.cursor = sel.cursor.min(max);
            }
            if let Some(p) = self.placement.as_mut() {
                p.row = p.row.min(max);
            }
        }
        let cleared = if let Search::Active {
            matches, cursor, ..
        } = &mut self.search
        {
            let lines = &self.lines;
            *matches = matches
                .iter()
                .filter(|hit| lines.get(hit.line).is_some_and(|line| hit.is_in(line)))
                .collect();
            if *cursor >= matches.len() {
                *cursor = matches.len().saturating_sub(1);
            }
            matches.is_empty()
        } else {
            false
        };
        if cleared {
            self.search = Search::Off;
        }
        self.settle_inside();
    }
}
