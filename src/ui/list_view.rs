//! The multi-column file list that is the heart of spyc's UI.
//!
//! Layout is **column-major** (`ls -C` / spy style): items fill the first
//! column top-to-bottom before spilling into the next column. Rows per
//! column always equals the screen height, so the first column is used
//! fully before the second begins. When the columns don't all fit across
//! the screen the remainder paginates.
//!
//! Each column's width is the longest display string in that column plus
//! the marker prefix, so one long filename only widens its own
//! column. Column widths are computed per page.
//!
//! The marker prefix is Git's pair of cells, and left of it one for the mark of
//! a file an agent claimed (#2443), there only while the list has marks to
//! show or may get some (`app::claimed_files`): [`gutter`] is its width, for the
//! grid, the pages and the hit-test alike. What isn't on this Mac yet has a mark
//! after its name (#2837), which none of them counts.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::Widget,
};

use crate::fs::EntryKind;
use crate::ui::theme::Theme;

/// One half of a git porcelain XY pair — either the index/staged side
/// or the working-tree/unstaged side. `Untracked` is special: it
/// applies to a file as a whole (porcelain `??`), not to either side
/// in isolation, so it lives on `GitFileStatus` itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitChange {
    Modified,
    Added,
    Deleted,
    Renamed,
    Conflicted,
}

/// Git status for a single file in the listing. Models the full XY
/// porcelain shape so the renderer can show "staged but also further
/// modified", "staged-only", "unstaged-only", etc. as distinct states
/// — previously collapsed to one marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitFileStatus {
    pub staged: Option<GitChange>,
    pub unstaged: Option<GitChange>,
    pub untracked: bool,
}

impl GitFileStatus {
    pub const fn clean() -> Self {
        Self {
            staged: None,
            unstaged: None,
            untracked: false,
        }
    }

    pub const fn is_clean(self) -> bool {
        self.staged.is_none() && self.unstaged.is_none() && !self.untracked
    }

    /// Convenience for callers (tests, parent-dir aggregation) that
    /// just want a generic "this row has changes" marker.
    pub const fn unstaged(change: GitChange) -> Self {
        Self {
            staged: None,
            unstaged: Some(change),
            untracked: false,
        }
    }

    /// True when either half marks this path as deleted — used to surface
    /// git-deleted files (gone from disk) as struck-through "ghost" rows.
    pub const fn is_deleted(self) -> bool {
        matches!(self.staged, Some(GitChange::Deleted))
            || matches!(self.unstaged, Some(GitChange::Deleted))
    }
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub struct Row {
    pub display: String,
    pub kind: EntryKind,
    pub picked: bool,
    pub taken: bool,
    /// A git-deleted file that no longer exists on disk — rendered
    /// struck-through. The path is its would-be location (for restore).
    pub deleted: bool,
    /// It is here in name only: opening it downloads it. Marked with [`AWAY`].
    pub away: bool,
    pub git_status: GitFileStatus,
    /// True while this entry is among the targets of an active
    /// `RemoveConfirm` prompt. Drives the warning-colour row
    /// highlight: the user sees exactly which files the next `y`
    /// keystroke will affect. Always `false` outside the prompt.
    pub pending_delete: bool,
}

/// Whose claim a row is marked with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimMark {
    One,
    Several,
}

pub struct ListView<'a> {
    pub rows: &'a [Row],
    /// Each row's claim mark, an empty slice when no row has one; `None` for a
    /// list without the marks' cell. Beside the rows rather than in them, as claims
    /// change without the listing.
    pub claims: Option<&'a [Option<ClaimMark>]>,
    pub cursor: usize,
    pub view_top: usize,
    /// What a list with no rows says in its middle: why, then the keys that
    /// change that. Two lines at most.
    pub no_rows: &'a [String],
    pub focused: bool,
    pub theme: &'a Theme,
    /// Inclusive row-index range of a mouse text selection, if any.
    ///
    /// Lives here rather than as a `Row` flag because `Row`s are cached against
    /// `list_generation`: a per-row flag would need the generation bumped on every
    /// drag motion, defeating the cache the field exists to protect. `cursor` is
    /// styled the same way for the same reason.
    pub selection: Option<(usize, usize)>,
}

/// Geometry of the rendered grid for the currently visible page.
#[derive(Debug, Clone)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    /// Width of each column (includes the marker prefix).
    pub col_widths: Vec<u16>,
}

/// The geometry subset of [`Grid`] that update-time cursor / page math needs
/// — `cols` × `rows_per_col` and the derived `items_per_page`. The
/// render-only `col_widths` / `col_x_offsets` are deliberately excluded so
/// they never leak into `AppState` as read-back state (the "render cache read
/// back as state" smell). Render keeps the full `Grid` local for drawing and
/// stores only this slice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GridDims {
    pub cols: u16,
    pub rows_per_col: u16,
}

impl GridDims {
    pub const fn new(cols: u16, rows_per_col: u16) -> Self {
        Self { cols, rows_per_col }
    }

    pub const fn items_per_page(self) -> usize {
        self.cols as usize * self.rows_per_col as usize
    }
}

/// The page holding the cursor and its neighbours, for update-time paging.
/// Pages are counted from the top (see [`Pages`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PageSpan {
    /// The page's first row: the `view_top` drawn.
    pub start: usize,
    /// First row and length of the page before. `None` on the first page:
    /// the last page, where it would wrap, is only known after measuring them
    /// all, which opening a large directory shouldn't pay for.
    pub prev: Option<(usize, usize)>,
    /// First row and length of the page after, or of the first page from the
    /// last, so a one-page listing is its own neighbour.
    pub next: (usize, usize),
}

impl PageSpan {
    /// The row after the page's last, in a list of `len` rows.
    pub const fn end(&self, len: usize) -> usize {
        match self.next.0 {
            0 => len,
            next => next,
        }
    }

    /// The row beside `was` on this page's side, where this page is the one
    /// right after `was` or right before it, by the same cut: the first row
    /// past it or the last before it. `None` for a page that wrapped round,
    /// and between the first page and the last, which in a list of two pages
    /// is a turn either way.
    pub const fn beside(&self, was: &Self, len: usize) -> Option<usize> {
        let after = was.end(len);
        if (was.start == 0 && self.next.0 == 0) || (was.next.0 == 0 && self.start == 0) {
            None
        } else if self.start == after && after < len {
            Some(after)
        } else if self.end(len) == was.start && was.start > 0 {
            Some(was.start - 1)
        } else {
            None
        }
    }

    /// Whether this page, of a list of `len` rows cut anew, can be shown for
    /// `turned`, the one the user turned to from `was`: it is on the same side
    /// of that and, where `turned` meets it, passes no name between them by. The
    /// first page after the last is the list's start either way; in a list of two
    /// pages it is the one before as well.
    pub fn can_stand_for(&self, turned: &Self, was: &Self, len: usize) -> bool {
        if turned.start == 0 && was.next.0 == 0 && self.start != 0 {
            return false;
        }
        let down = turned.start > was.start;
        let meets = |page: &Self| {
            if down {
                page.start <= was.end(len)
            } else {
                page.end(len) >= was.start
            }
        };
        let same_side = self.start.cmp(&was.start) == turned.start.cmp(&was.start);
        same_side && (meets(self) || !meets(turned))
    }
}

/// Where the listing's fixed pages start. The first starts at row 0 and each
/// starts where the one before it ends. A page holds as many columns as fit,
/// and a column is as wide as its longest name, so pages differ in length and
/// their starts can only be found by walking from the top.
///
/// A row's page therefore never depends on how the cursor reached it. The walk
/// runs once per listing and list size, and only as far as it is asked.
#[derive(Debug, Default)]
pub struct Pages {
    /// The rows' generation, the list's rect and the marker prefix's width the
    /// starts were measured for.
    key: Option<(u64, Rect, u16)>,
    /// Ascending, from 0.
    starts: Vec<usize>,
    /// Where the last measured page ends.
    end: usize,
}

impl Pages {
    /// The page holding `index`, with its neighbours. `generation` names the
    /// rows: a new one, or a new `area` or `marker_w`, restarts the walk.
    pub fn around(
        &mut self,
        rows: &[Row],
        marker_w: u16,
        area: Rect,
        generation: u64,
        index: usize,
    ) -> PageSpan {
        let key = Some((generation, area, marker_w));
        if self.key != key {
            *self = Self {
                key,
                ..Self::default()
            };
        }
        let len = rows.len();
        if len == 0 {
            return PageSpan::default();
        }
        let index = index.min(len - 1);
        self.measure_while(rows, marker_w, area, |pages| pages.end <= index);
        let k = self.starts.partition_point(|&s| s <= index) - 1;
        // The page after: the next one, or the first from the last.
        self.measure_while(rows, marker_w, area, |pages| pages.starts.len() <= k + 1);
        let next = if k + 1 < self.starts.len() {
            self.page(k + 1)
        } else {
            self.page(0)
        };
        PageSpan {
            start: self.starts[k],
            prev: k.checked_sub(1).map(|k| self.page(k)),
            next,
        }
    }

    /// First row and length of page `k`, which must be measured.
    fn page(&self, k: usize) -> (usize, usize) {
        let end = self.starts.get(k + 1).copied().unwrap_or(self.end);
        (self.starts[k], end - self.starts[k])
    }

    /// Measure pages, one after another, while `more` holds and rows remain.
    fn measure_while(
        &mut self,
        rows: &[Row],
        marker_w: u16,
        area: Rect,
        more: impl Fn(&Self) -> bool,
    ) {
        while self.end < rows.len() && more(self) {
            let start = self.end;
            // `grid_at` always yields at least one row-tall column, so this ends.
            let len = grid_at(rows, marker_w, start, area).items_per_page();
            self.starts.push(start);
            self.end = (start + len).min(rows.len());
        }
    }
}

impl Grid {
    pub const fn items_per_page(&self) -> usize {
        self.cols as usize * self.rows as usize
    }

    /// The update-time geometry slice (drops the render-only column widths).
    pub const fn dims(&self) -> GridDims {
        GridDims {
            cols: self.cols,
            rows_per_col: self.rows,
        }
    }

    /// Left-edge x-coordinate (relative to list area) of each column.
    pub fn col_x_offsets(&self, gap: u16) -> Vec<u16> {
        let mut xs = Vec::with_capacity(self.col_widths.len());
        let mut x = 0u16;
        for (i, w) in self.col_widths.iter().enumerate() {
            xs.push(x);
            x = x.saturating_add(*w);
            if i + 1 < self.col_widths.len() {
                x = x.saturating_add(gap);
            }
        }
        xs
    }
}

const COL_GAP: u16 = 2;
/// The marker prefix's cells for Git's pair, a pick or a take.
const MARKER_W: u16 = 2;
/// And for a claim's mark.
const CLAIM_W: u16 = 1;
const MIN_NAME_WIDTH: u16 = 8;
/// The mark of what isn't on this Mac yet, right after its name (#2837). It is
/// one cell wide in every terminal, as its East Asian width is neutral.
const AWAY: &str = "⇣";

/// The width of the marker prefix of a list `width` wide, with the cell of the
/// claims' marks or without. One too narrow for a short name beside it has none.
pub const fn gutter(claims: bool, width: u16) -> u16 {
    if !claims || width < CLAIM_W + MARKER_W + MIN_NAME_WIDTH {
        MARKER_W
    } else {
        CLAIM_W + MARKER_W
    }
}

impl ListView<'_> {
    /// Map a pointer position to the row index under it, or `None` when it names
    /// no row (past the last entry, or in the gap between columns).
    ///
    /// Lives here, next to `grid` / `col_x_offsets` / `COL_GAP`, so the hit-test and
    /// the renderer derive the grid the same way. The pager learned this the hard
    /// way: a second, independent geometry derivation is how the highlight and the
    /// copied text come to disagree about what was selected.
    pub fn row_at(&self, area: Rect, col: u16, row: u16) -> Option<usize> {
        if self.rows.is_empty()
            || col < area.x
            || row < area.y
            || col >= area.x.saturating_add(area.width)
            || row >= area.y.saturating_add(area.height)
        {
            return None;
        }
        let grid = self.grid(area);
        let rel_x = col - area.x;
        let rel_y = usize::from(row - area.y);
        if rel_y >= usize::from(grid.rows) {
            return None;
        }
        // Which on-screen column the pointer is in. The gap between columns belongs
        // to neither, so a pointer there selects nothing rather than guessing.
        let offsets = grid.col_x_offsets(COL_GAP);
        let which = offsets
            .iter()
            .zip(grid.col_widths.iter())
            .position(|(&x, &w)| rel_x >= x && rel_x < x.saturating_add(w))?;
        let idx = self.view_top + which * usize::from(grid.rows) + rel_y;
        (idx < self.rows.len()).then_some(idx)
    }

    /// The row whose claim mark is drawn at (`col`, `row`): the one cell of the
    /// mark, where the row has one.
    pub fn mark_at(&self, area: Rect, col: u16, row: u16) -> Option<usize> {
        let index = self.row_at(area, col, row)?;
        self.claims?.get(index).copied().flatten()?;
        let starts = self.grid(area).col_x_offsets(COL_GAP);
        let is_mark = gutter(true, area.width) > MARKER_W && starts.contains(&(col - area.x));
        is_mark.then_some(index)
    }

    /// Compute the grid for the page that starts at `self.view_top`.
    pub fn grid(&self, area: Rect) -> Grid {
        let marker_w = gutter(self.claims.is_some(), area.width);
        grid_at(self.rows, marker_w, self.view_top, area)
    }

    /// Why the list has no rows, in its middle. The second line is there only
    /// where both are whole; the first is cut as a name is.
    fn draw_no_rows(&self, area: Rect, buf: &mut Buffer) {
        let width = usize::from(area.width);
        let whole = (self.no_rows.iter()).all(|line| super::display_width(line) <= width);
        let lines = match self.no_rows {
            [first, _, ..] if !whole || area.height < 2 => std::slice::from_ref(first),
            lines => lines,
        };
        let style = Style::default().fg(self.theme.empty_marker);
        let top = area.y + area.height.saturating_sub(lines.len() as u16) / 2;
        for (y, line) in (top..area.bottom()).zip(lines) {
            let line = super::display_truncate(line, width);
            let x = area.x + (area.width - super::display_width(line) as u16) / 2;
            buf.set_string(x, y, line, style);
        }
    }

    /// The pair of cells left of `row`'s name. A pick or a take overrides
    /// Git's, whose two each carry a style of their own, so
    /// green-staged-vs-amber-unstaged is legible at a glance.
    fn markers(&self, row: &Row) -> [(char, Style); 2] {
        let one = |mark, style| [(mark, style), (' ', style)];
        if row.picked {
            one('*', self.theme.pick_style())
        } else if row.taken {
            one('+', self.theme.take_style())
        } else {
            git_marker_pair(row.git_status, self.theme)
        }
    }

    /// The cell of a row's claim mark. No colour tells the two marks apart
    /// where there is none, and neither is Git's, a pick's or a take's. On a
    /// row with a `bar`, which may be of the mark's own colour, it has the
    /// name's.
    fn claim_glyph(&self, claim: Option<ClaimMark>, bar: bool) -> (&'static str, Style) {
        let (mark, style, colour) = match claim {
            None => return (" ", Style::default()),
            Some(ClaimMark::One) => ("=", Style::default(), self.theme.status_user),
            Some(ClaimMark::Several) => {
                let bold = Style::default().add_modifier(Modifier::BOLD);
                ("#", bold, self.theme.cursor_bg)
            }
        };
        let colour = if bar { self.theme.cursor_fg } else { colour };
        (mark, style.fg(colour))
    }

    /// `style`, a mark's, for a row whose bar is `bar`: in the name's colour
    /// where its own is the bar's, as a deletion's and a conflict's are the
    /// cursor's. The character says what it is.
    fn seen_on(&self, bar: Option<Color>, style: Style) -> Style {
        if bar.is_some() && style.fg == bar {
            style.fg(self.theme.cursor_fg)
        } else {
            style
        }
    }

    /// The bar a row gets: its background and modifiers, or `None`
    /// for a plain row. The cursor row forces the bright bar bg + fg over both
    /// marker cells and the filename; DIM doesn't apply to it, and
    /// `cursor_bg_dim` handles the unfocused case.
    ///
    /// A row pending delete (active `RemoveConfirm` prompt) overrides the
    /// cursor bg with the warning colour so the user sees the consequence of
    /// the next `y` keystroke. The warning wins even when the row is also the
    /// cursor. Mono underlines what only the shade of its bar would tell from
    /// another: a row pending delete, and the cursor's in a selection.
    const fn row_highlight(
        &self,
        pending_delete: bool,
        selected: bool,
        highlighted: bool,
    ) -> (Option<Color>, Modifier) {
        if pending_delete {
            let bold = Modifier::BOLD.union(self.theme.mono_underline());
            (Some(self.theme.delete_warning), bold)
        } else if selected && !highlighted {
            // A selected row that isn't the cursor. Uses the dim cursor bg so a
            // selection reads as a contiguous band with the cursor as its bright
            // end — and so it stays distinct from the delete warning above it in
            // this ladder, which must keep winning.
            (Some(self.theme.cursor_bg_dim), Modifier::empty())
        } else if highlighted {
            let bg = if self.focused {
                self.theme.cursor_bg
            } else {
                self.theme.cursor_bg_dim
            };
            let bold = if self.focused {
                Modifier::BOLD
            } else {
                Modifier::empty()
            };
            let line = if selected {
                self.theme.mono_underline()
            } else {
                Modifier::empty()
            };
            (Some(bg), bold.union(line))
        } else {
            (None, Modifier::empty())
        }
    }
}

/// The grid for the page starting at `view_top`: the one geometry the
/// renderer, the hit-test and the page walk ([`Pages`]) all derive.
pub fn grid_at(rows: &[Row], marker_w: u16, view_top: usize, area: Rect) -> Grid {
    let height = area.height.max(1) as usize;
    let width = area.width as usize;

    if rows.is_empty() {
        return Grid {
            cols: 1,
            rows: height as u16,
            col_widths: vec![MIN_NAME_WIDTH + marker_w],
        };
    }

    // Columns are always R = screen_height rows deep. Walk columns
    // starting at view_top, adding columns while the total width still
    // fits on screen. What doesn't fit paginates.
    let rows_per_col = height;
    let tail_start = view_top.min(rows.len());
    let tail = &rows[tail_start..];
    let count = tail.len();

    // Max display width of column `col`'s rows, measured lazily. Only the
    // columns that actually fit on screen are measured below, so the work
    // is O(items_per_page + one overflow column) — NOT O(rows to the end
    // of the listing). The old code collected display_width for *every*
    // tail row on *every* frame: a 100k-entry dir near the top meant 100k
    // width calls + an ~800 KB Vec per frame (typing jank / agent-stream
    // redraw cost that grew linearly with directory size).
    let col_max_width = |col: usize| -> usize {
        let start = col * rows_per_col;
        let end = (start + rows_per_col).min(count);
        tail[start..end]
            .iter()
            .map(|r| super::display_width(&r.display))
            .max()
            .unwrap_or(0)
    };

    let mut col_widths: Vec<u16> = Vec::new();
    let mut total = 0usize;
    let mut col_idx = 0usize;
    loop {
        let start = col_idx * rows_per_col;
        if start >= count {
            break;
        }
        let col_w = col_max_width(col_idx) + marker_w as usize;
        let addition = col_w + if col_idx > 0 { COL_GAP as usize } else { 0 };
        if total + addition > width {
            break;
        }
        total += addition;
        col_widths.push(col_w as u16);
        col_idx += 1;
    }
    if col_idx == 0 {
        // Screen narrower than one cell. Render one clamped column —
        // measured from the first column's rows only (what's drawn), not
        // the whole tail.
        let widest = col_max_width(0).max(MIN_NAME_WIDTH as usize);
        col_widths.push((widest + marker_w as usize).min(width.max(1)) as u16);
        col_idx = 1;
    }
    Grid {
        cols: col_idx as u16,
        rows: rows_per_col as u16,
        col_widths,
    }
}

impl Widget for ListView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        // `set_string` panics on a row outside the buffer, and a frame squeezed
        // to nothing can lay the list out there (#1874).
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        if self.rows.is_empty() {
            self.draw_no_rows(area, buf);
            return;
        }

        let marker_w = gutter(self.claims.is_some(), area.width);
        let grid = self.grid(area);
        let x_offsets = grid.col_x_offsets(COL_GAP);
        let rows_per_col = grid.rows as usize;
        let per_page = grid.items_per_page();

        let start = self.view_top.min(self.rows.len());
        let end = (start + per_page).min(self.rows.len());
        let slice = &self.rows[start..end];

        // When the list isn't the input target (pane focused), fade
        // the non-cursor rows so the user can tell where focus lives
        // at a glance. The cursor row already gets its own dimmed
        // treatment via `cursor_bg_dim` below; this dims everything
        // else. SGR 2 (Modifier::DIM) is rendered as ~50% lightness
        // by every supported terminal.
        let dim = if self.focused {
            Modifier::empty()
        } else {
            Modifier::DIM
        };

        for (i, row) in slice.iter().enumerate() {
            let col_idx = i / rows_per_col;
            let row_idx = i % rows_per_col;
            if col_idx >= grid.cols as usize {
                break;
            }
            let cell_w = grid.col_widths[col_idx];
            let x = area.x + x_offsets[col_idx];
            let y = area.y + row_idx as u16;

            let name_style = row_style(row.kind, row.git_status, self.theme);
            let abs_idx = start + i;
            let highlighted = abs_idx == self.cursor;
            let selected = self
                .selection
                .is_some_and(|(lo, hi)| abs_idx >= lo && abs_idx <= hi);

            let (cursor_bg, cursor_bold) =
                self.row_highlight(row.pending_delete, selected, highlighted);

            let apply_row_style = |s: Style| -> Style {
                if let Some(bg) = cursor_bg {
                    s.bg(bg).add_modifier(cursor_bold)
                } else {
                    s.add_modifier(dim)
                }
            };

            if marker_w > MARKER_W {
                let claims = self.claims.unwrap_or_default();
                let claim = claims.get(abs_idx).copied().flatten();
                let bar = highlighted || row.pending_delete;
                let (mark, style) = self.claim_glyph(claim, bar);
                buf.set_string(x, y, mark, apply_row_style(style));
            }
            let git_x = x + marker_w - MARKER_W;
            for (i, (mark, style)) in (0..).zip(self.markers(row)) {
                let style = self.seen_on(cursor_bg, style);
                buf.set_string(git_x + i, y, mark.to_string(), apply_row_style(style));
            }

            let final_name_style = if highlighted || row.pending_delete {
                // Pending-delete rows always force the bright fg +
                // bold treatment over the warning bg so the
                // filename stays readable against the strong colour.
                // Cursor rows do the same against the cursor bg.
                Style::default()
                    .fg(self.theme.cursor_fg)
                    .bg(cursor_bg.unwrap_or_default())
                    .add_modifier(cursor_bold)
            } else {
                apply_row_style(name_style)
            };

            // The mark is in the gap after the column where its name is the
            // longest, so that no column is wider for it. A name that goes to
            // the list's edge gives it a cell.
            let at_edge = row.away && x + cell_w >= area.right();
            let name_w = cell_w.saturating_sub(marker_w + u16::from(at_edge)) as usize;
            let drawn = super::display_truncate(&row.display, name_w);
            let drawn_w = super::display_width(drawn) as u16;
            // A git-deleted "ghost" row (the file is gone from disk) strikes
            // through ONLY the filename glyphs — not the trailing pad — so the
            // line stops at the name. SGR 9 on the pad spaces would otherwise
            // run the strikethrough out to the column edge.
            let drawn_style = if row.deleted {
                final_name_style.add_modifier(Modifier::CROSSED_OUT)
            } else {
                final_name_style
            };
            buf.set_string(x + marker_w, y, drawn, drawn_style);

            let used = marker_w + drawn_w;
            if used < cell_w {
                let pad: String = " ".repeat((cell_w - used) as usize);
                buf.set_string(x + used, y, &pad, final_name_style);
            }
            if row.away && x + used < area.right() {
                let style = if cursor_bg.is_some() {
                    final_name_style
                } else {
                    apply_row_style(self.theme.other_style())
                };
                buf.set_string(x + used, y, AWAY, style);
            }
        }
    }
}

fn row_style(kind: EntryKind, _git: GitFileStatus, theme: &Theme) -> Style {
    match kind {
        EntryKind::Dir => theme.dir_style(),
        EntryKind::Executable => theme.exec_style(),
        EntryKind::Symlink => theme.symlink_style(),
        EntryKind::File => theme.file_style(),
        EntryKind::Other => theme.other_style(),
    }
}

/// Glyph + colour for a single XY half. Returns the same per-change
/// glyph for either side; the *position* in the marker column tells
/// the user which half it is (column 0 = staged, column 1 = unstaged).
/// Colour encodes the kind (modified/added/etc.).
fn change_glyph(change: GitChange, theme: &Theme) -> (char, Style) {
    match change {
        GitChange::Modified => ('~', Style::default().fg(theme.pick)),
        GitChange::Added => ('+', Style::default().fg(theme.exec)),
        GitChange::Deleted => ('-', Style::default().fg(theme.cursor_bg)),
        GitChange::Renamed => ('>', Style::default().fg(theme.symlink)),
        GitChange::Conflicted => (
            '!',
            Style::default()
                .fg(theme.cursor_bg)
                .add_modifier(Modifier::BOLD),
        ),
    }
}

/// Two-character marker for the left gutter: column 0 = staged side,
/// column 1 = unstaged side. The *positions* mirror `git status -s`; the
/// glyphs are [`change_glyph`]'s, not git's letters. Untracked files have no
/// staged side (porcelain `??`) and render as ` ?` so the `?` lines up with
/// the unstaged column.
///
/// Each char carries its own style — staged and unstaged colours don't
/// have to match, which is the whole point: at a glance the user can
/// tell `~ ` (ready to commit) from ` ~` (still working) from `~~`
/// (partially staged + further edits).
///
/// Note `!!` (conflicted, both halves) means the OPPOSITE urgency to
/// porcelain's `!!` (ignored). Ignored files are dropped in
/// `git::status`, so they never reach this function.
fn git_marker_pair(git: GitFileStatus, theme: &Theme) -> [(char, Style); 2] {
    if git.is_clean() {
        return [(' ', Style::default()), (' ', Style::default())];
    }
    if git.untracked {
        // Untracked: no staged side; the `?` in the unstaged column.
        return [
            (' ', Style::default()),
            ('?', Style::default().fg(theme.exec)),
        ];
    }
    let staged = git
        .staged
        .map_or((' ', Style::default()), |c| change_glyph(c, theme));
    let unstaged = git
        .unstaged
        .map_or((' ', Style::default()), |c| change_glyph(c, theme));
    [staged, unstaged]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list handed a rect past the buffer's edge draws only what fits
    /// (#1874): a frame squeezed to 0 rows laid the list out below it.
    #[test]
    fn a_list_past_the_buffer_edge_draws_only_what_fits() {
        let theme = Theme::default();
        let names: Vec<Row> = ["a", "b", "c"].iter().map(|n| row(n)).collect();
        let said = ["None".to_string()];
        for (rows, no_rows) in [(&names[..], &[][..]), (&[][..], &said[..])] {
            for (buffer_h, list_h) in [(0, 1), (1, 3)] {
                let mut buf = Buffer::empty(Rect::new(0, 0, 20, buffer_h));
                ListView {
                    rows,
                    claims: None,
                    cursor: 0,
                    view_top: 0,
                    no_rows,
                    focused: true,
                    theme: &theme,
                    selection: None,
                }
                .render(Rect::new(0, 0, 20, list_h), &mut buf);
                if buffer_h > 0 {
                    let (x, want) = if rows.is_empty() { (8, "N") } else { (2, "a") };
                    assert_eq!(buf.cell((x, 0)).map_or(" ", |c| c.symbol()), want);
                }
            }
        }
    }

    fn row(name: &str) -> Row {
        Row {
            display: name.to_string(),
            kind: EntryKind::File,
            picked: false,
            taken: false,
            deleted: false,
            away: false,
            git_status: GitFileStatus::clean(),
            pending_delete: false,
        }
    }

    fn grid_for(names: &[&str], w: u16, h: u16) -> Grid {
        let theme = Theme::default();
        let rows: Vec<Row> = names.iter().map(|n| row(n)).collect();
        let lv = ListView {
            rows: &rows,
            claims: None,
            cursor: 0,
            view_top: 0,
            no_rows: &[],
            focused: true,
            theme: &theme,
            selection: None,
        };
        lv.grid(Rect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        })
    }

    /// A 20×2 list over rows on pages of 2, 2 and 8: a column holding a long
    /// name is the only one its page fits.
    fn uneven() -> Vec<Row> {
        let long = "long-name-xxxxx";
        ["a", "b", long, long, "c", "d", "e", "f", "g", "h", "i", "j"]
            .iter()
            .map(|n| row(n))
            .collect()
    }

    const UNEVEN_AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 20,
        height: 2,
    };

    #[test]
    fn pages_are_counted_from_the_top_and_wrap() {
        let rows = uneven();
        let mut pages = Pages::default();
        let mut span = |i| pages.around(&rows, MARKER_W, UNEVEN_AREA, 0, i);
        let page = |start, prev, next| PageSpan { start, prev, next };
        assert_eq!(span(0), page(0, None, (2, 2)));
        assert_eq!(span(3), page(2, Some((0, 2)), (4, 8)));
        assert_eq!(span(11), page(4, Some((2, 2)), (0, 2)));
    }

    /// A row's page doesn't depend on which rows were asked about before it.
    #[test]
    fn a_rows_page_ignores_what_was_asked_before() {
        let rows = uneven();
        let fresh = |i| Pages::default().around(&rows, MARKER_W, UNEVEN_AREA, 0, i);
        let mut warm = Pages::default();
        for i in [11, 0, 5, 2, 7, 1] {
            assert_eq!(
                warm.around(&rows, MARKER_W, UNEVEN_AREA, 0, i),
                fresh(i),
                "row {i}"
            );
        }
    }

    /// New rows, or a new list size, measure the pages again.
    #[test]
    fn new_rows_or_a_new_size_measure_again() {
        let rows = uneven();
        let mut pages = Pages::default();
        assert_eq!(pages.around(&rows, MARKER_W, UNEVEN_AREA, 0, 5).start, 4);
        let wide = Rect {
            width: 200,
            ..UNEVEN_AREA
        };
        let one_page = PageSpan {
            start: 0,
            prev: None,
            next: (0, 12),
        };
        assert_eq!(pages.around(&rows, MARKER_W, wide, 0, 5), one_page);
        let short: Vec<Row> = (0..12).map(|_| row("a")).collect();
        assert_eq!(pages.around(&short, MARKER_W, UNEVEN_AREA, 1, 5).start, 0);
    }

    /// Placing the first page measures it and the next, not the whole listing.
    #[test]
    fn the_first_page_measures_only_what_it_shows() {
        let rows: Vec<Row> = (0..10_000).map(|_| row("a")).collect();
        let mut pages = Pages::default();
        pages.around(&rows, MARKER_W, UNEVEN_AREA, 0, 0);
        assert_eq!(pages.starts, [0, 8]);
    }

    #[test]
    fn an_empty_listing_has_no_pages() {
        let span = Pages::default().around(&[], MARKER_W, UNEVEN_AREA, 0, 0);
        assert_eq!(span, PageSpan::default());
    }

    #[test]
    fn rows_always_match_screen_height() {
        // 12 items on a 10-row screen → 2 columns of up to 10 each.
        let names: Vec<String> = (0..12).map(|i| format!("f{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let g = grid_for(&refs, 80, 10);
        assert_eq!(g.rows, 10);
        assert_eq!(g.cols, 2);
    }

    #[test]
    fn few_items_use_one_tall_column() {
        // 5 items on a 30-row screen should use one column (fill vertically).
        let g = grid_for(&["a", "b", "c", "d", "e"], 80, 30);
        assert_eq!(g.cols, 1);
        assert_eq!(g.rows, 30);
    }

    #[test]
    fn one_long_name_does_not_stretch_other_columns() {
        // With R=4, items split into [a,b,c,d] and [long,e,f,g]. The column
        // containing the long name should be much wider than the other.
        let g = grid_for(
            &[
                "a",
                "b",
                "c",
                "d",
                "this_is_a_very_long_filename_indeed",
                "e",
                "f",
                "g",
            ],
            80,
            4,
        );
        assert_eq!(g.rows, 4);
        assert!(g.col_widths.len() >= 2);
        let short_col = g.col_widths.iter().min().copied().unwrap();
        let long_col = g.col_widths.iter().max().copied().unwrap();
        assert!(
            long_col > short_col + 5,
            "expected long col to be wider: {:?}",
            g.col_widths
        );
    }

    #[test]
    fn narrow_screen_falls_back_to_one_column() {
        let g = grid_for(&["apple", "banana", "cherry"], 10, 10);
        assert_eq!(g.cols, 1);
    }

    #[test]
    fn offscreen_wide_row_does_not_affect_visible_columns() {
        // height 2 → 2 rows/col. Only column 0 ([aa, bb]) fits in width 20;
        // the huge name lands in column 1, which doesn't fit. The visible
        // column's width must come from column 0 alone — and with lazy
        // measurement the huge (off-screen) name is never even measured.
        let huge = "x".repeat(100);
        let g = grid_for(&["aa", "bb", &huge, "cc"], 20, 2);
        assert_eq!(g.cols, 1);
        assert_eq!(g.col_widths, vec![2 + MARKER_W]); // "aa"/"bb" = 2 cols + marker
    }

    // ── snapshot tests (TestBackend) ──────────────────────────────
    //
    // These capture the rendered glyphs (no styling) for the file list
    // at a fixed geometry. Mirrors the pattern in `ui::status::tests`:
    // a regression that changes layout, marker prefixes, or row
    // truncation will diff visibly.

    use ratatui::{Terminal, backend::TestBackend};

    fn render_list_to_string(rows: &[Row], cursor: usize, focused: bool, w: u16, h: u16) -> String {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme = Theme::default();
        terminal
            .draw(|f| {
                let area = Rect::new(0, 0, w, h);
                let lv = ListView {
                    rows,
                    claims: None,
                    cursor,
                    view_top: 0,
                    no_rows: &[],
                    focused,
                    theme: &theme,
                    selection: None,
                };
                f.render_widget(lv, area);
            })
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf.cell((x, y)).map_or(" ", |c| c.symbol()));
            }
            out.push('\n');
        }
        out.trim_end().to_string()
    }

    #[test]
    fn snapshot_list_basic_focused() {
        let rows = vec![row("README.md"), row("Cargo.toml"), row("src")];
        let out = render_list_to_string(&rows, 0, true, 30, 4);
        insta::assert_snapshot!(out);
    }

    #[test]
    fn snapshot_list_picks_and_takes() {
        let rows = vec![
            Row {
                display: "alpha.txt".into(),
                kind: EntryKind::File,
                picked: true,
                taken: false,
                deleted: false,
                away: false,
                git_status: GitFileStatus::clean(),
                pending_delete: false,
            },
            Row {
                display: "beta.txt".into(),
                kind: EntryKind::File,
                picked: false,
                taken: true,
                deleted: false,
                away: false,
                git_status: GitFileStatus::clean(),
                pending_delete: false,
            },
            Row {
                display: "gamma".into(),
                kind: EntryKind::Dir,
                picked: false,
                taken: false,
                deleted: false,
                away: false,
                git_status: GitFileStatus::unstaged(GitChange::Modified),
                pending_delete: false,
            },
        ];
        let out = render_list_to_string(&rows, 1, true, 30, 4);
        insta::assert_snapshot!(out);
    }

    /// `rows`, each with its claim mark, in a list `w` wide with the cursor on
    /// the last.
    fn claimed(
        rows: &[Row],
        claims: Option<&[Option<ClaimMark>]>,
        w: u16,
        theme: &Theme,
    ) -> Buffer {
        let area = Rect::new(0, 0, w, rows.len() as u16);
        let mut buf = Buffer::empty(area);
        ListView {
            rows,
            claims,
            cursor: rows.len() - 1,
            view_top: 0,
            no_rows: &[],
            focused: true,
            theme,
            selection: None,
        }
        .render(area, &mut buf);
        buf
    }

    fn shown(buf: &Buffer) -> String {
        let row = |y| (0..buf.area.width).map(move |x| buf[(x, y)].symbol());
        let rows = (0..buf.area.height).map(|y| row(y).collect::<String>().trim_end().to_owned());
        rows.collect::<Vec<_>>().join("\n")
    }

    const MARKS: [Option<ClaimMark>; 5] = [
        None,
        Some(ClaimMark::One),
        Some(ClaimMark::Several),
        Some(ClaimMark::One),
        None,
    ];

    /// A row beside each mark the gutter has, the names long enough to be cut
    /// at 40 columns.
    fn marked_rows() -> Vec<Row> {
        let long = "x".repeat(40);
        let mut rows = ["docs/", "src/", "a.rs", "b.rs", &long].map(row);
        rows[1].git_status = GitFileStatus::unstaged(GitChange::Modified);
        rows[2].picked = true;
        rows[3].git_status = GitFileStatus {
            staged: Some(GitChange::Added),
            ..GitFileStatus::unstaged(GitChange::Modified)
        };
        rows[4].git_status.untracked = true;
        rows.into()
    }

    /// A claim's mark is left of the others and takes one column of every name,
    /// none when there is no mark, nor in a list under 11 columns.
    #[test]
    fn snapshot_list_claims() {
        let (rows, theme) = (marked_rows(), Theme::default());
        let list = |claims, w| shown(&claimed(&rows, claims, w, &theme));
        let [with, without, narrow, narrower] = [
            list(Some(&MARKS), 40),
            list(None, 40),
            list(Some(&MARKS), 11),
            list(Some(&MARKS), 10),
        ];
        insta::assert_snapshot!(format!(
            "40, none:\n{without}\n\n40:\n{with}\n\n11:\n{narrow}\n\n10:\n{narrower}"
        ));
    }

    /// The marks' colours differ from each other and from the cursor's bar, and
    /// with none the characters are the same.
    #[test]
    fn a_claims_mark_reads_in_colour_and_without() {
        let rows = marked_rows();
        let (colour, mono) = (Theme::default(), Theme::default().toggled());
        let all = [Some(ClaimMark::Several); 5];
        let drawn = claimed(&rows, Some(&MARKS), 40, &colour);
        assert_ne!(drawn[(0, 1)].fg, drawn[(0, 2)].fg, "one and several");
        let bar = claimed(&rows, Some(&all), 40, &colour);
        assert_ne!(bar[(0, 4)].fg, bar[(0, 4)].bg, "on the cursor's row");
        assert_eq!(
            shown(&claimed(&rows, Some(&MARKS), 40, &mono)),
            shown(&drawn)
        );
    }

    /// Each of Git's marks can be told from every bar a row can have, at both
    /// colour depths, and is the same character on all of them and with no
    /// colour.
    #[test]
    fn gits_marks_are_seen_on_every_bar() {
        use crate::ui::color_depth::{ColorDepth, downgrade_buffer, strip_buffer};
        let (theme, mono) = (Theme::default(), Theme::default().toggled());
        let mut hidden = Vec::new();
        for (change, want) in [
            (GitChange::Modified, "~"),
            (GitChange::Added, "+"),
            (GitChange::Deleted, "-"),
            (GitChange::Renamed, ">"),
            (GitChange::Conflicted, "!"),
        ] {
            for (bar, focused, selection, pending_delete, y) in [
                ("no", true, None, false, 1),
                ("the cursor's", true, None, false, 0),
                ("the unfocused cursor's", false, None, false, 0),
                ("a selection's", true, Some((0, 1)), false, 1),
                ("a delete's", true, None, true, 0),
            ] {
                let rows = ["a.rs", "b.rs"].map(|name| Row {
                    git_status: GitFileStatus {
                        staged: Some(change),
                        ..GitFileStatus::unstaged(change)
                    },
                    pending_delete,
                    ..row(name)
                });
                let drawn = |theme| {
                    let area = Rect::new(0, 0, 20, 2);
                    let mut buf = Buffer::empty(area);
                    ListView {
                        rows: &rows,
                        claims: None,
                        cursor: 0,
                        view_top: 0,
                        no_rows: &[],
                        focused,
                        theme,
                        selection,
                    }
                    .render(area, &mut buf);
                    buf
                };
                for depth in [ColorDepth::TrueColor, ColorDepth::Ansi256] {
                    let mut buf = drawn(&theme);
                    downgrade_buffer(&mut buf, depth);
                    for x in 0..2 {
                        let cell = &buf[(x, y)];
                        assert_eq!(cell.symbol(), want, "on {bar} bar");
                        if cell.fg == cell.bg {
                            hidden.push(format!("{want} on {bar} bar, {depth:?}"));
                        }
                    }
                }
                let mut bare = drawn(&mono);
                strip_buffer(&mut bare);
                for x in 0..2 {
                    let cell = &bare[(x, y)];
                    assert_eq!(cell.symbol(), want, "on {bar} bar with no colour");
                    assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
                }
            }
        }
        assert!(hidden.is_empty(), "{hidden:?}");
    }

    /// The mark of what isn't here is right after the name, can be told from
    /// every bar a row can have, and leaves the rest of the row as it was: a
    /// name's own cells but the last at the list's edge, the pick, Git's marks
    /// and a claim's.
    #[test]
    fn what_isnt_here_is_marked_after_its_name_on_every_bar() {
        use crate::ui::color_depth::strip_buffer;
        let (theme, mono) = (Theme::default(), Theme::default().toggled());
        let list = |away: bool, w, claims, focused, selection, theme: &Theme| {
            let mut rows = marked_rows();
            for row in &mut rows {
                row.away = away;
            }
            let area = Rect::new(0, 0, w, rows.len() as u16);
            let mut buf = Buffer::empty(area);
            ListView {
                rows: &rows,
                claims,
                cursor: 3,
                view_top: 0,
                no_rows: &[],
                focused,
                theme,
                selection,
            }
            .render(area, &mut buf);
            buf
        };
        for (w, claims) in [(60, None), (40, None), (40, Some(&MARKS[..])), (6, None)] {
            for (focused, selection) in [(true, None), (false, None), (true, Some((1, 3)))] {
                let drawn = |away, theme| list(away, w, claims, focused, selection, theme);
                let (was, is, mut bare) = (
                    drawn(false, &theme),
                    drawn(true, &theme),
                    drawn(true, &mono),
                );
                strip_buffer(&mut bare);
                assert_eq!(shown(&is), shown(&bare));
                for y in 0..5 {
                    let marks: Vec<u16> = (0..w).filter(|x| is[(*x, y)].symbol() == AWAY).collect();
                    let [at] = marks[..] else {
                        panic!("{w}: {marks:?}\n{}", shown(&is));
                    };
                    let ends = (0..w).rfind(|x| was[(*x, y)].symbol() != " ").unwrap();
                    assert_eq!(at, (ends + 1).min(w - 1), "{w}:\n{}", shown(&is));
                    assert_ne!(is[(at, y)].fg, is[(at, y)].bg, "row {y}");
                    for x in (0..w).filter(|x| *x != at) {
                        assert_eq!(is[(x, y)], was[(x, y)], "{w}: ({x}, {y})");
                    }
                }
            }
        }
    }

    /// Whatever its name is made of and however narrow the list, a row that isn't
    /// here has its mark once, right after what is drawn of the name, and no
    /// other row or column has anything of it.
    #[test]
    fn the_mark_is_after_any_name_at_any_width() {
        let theme = Theme::default();
        let names = [
            "a",
            "日本語のとても長い名前.txt",
            "e\u{301}te\u{301}.txt",
            "👩‍👩‍👧‍👦.png",
            "ｗｉｄｅ",
            "🇨🇦🇨🇦",
            "a name as long as it can be.pdf",
            "नमस्ते.txt",
            "\u{200b}",
            "x\u{fe0f}",
            "❤️",
            "日",
        ];
        let draw = |away: bool, w: u16, h: u16, claims: bool| {
            let rows: Vec<Row> = (names.iter().enumerate())
                .map(|(n, name)| Row {
                    away: away && n % 3 != 2,
                    picked: n % 4 == 0,
                    ..row(name)
                })
                .collect();
            let area = Rect::new(0, 0, w + 3, h);
            let mut buf = Buffer::empty(area);
            let marks = [None; 12];
            let view = ListView {
                rows: &rows,
                claims: claims.then_some(&marks[..]),
                cursor: 1,
                view_top: 0,
                no_rows: &[],
                focused: true,
                theme: &theme,
                selection: None,
            };
            let area = Rect::new(0, 0, w, h);
            let grid = view.grid(area);
            view.render(area, &mut buf);
            (buf, grid)
        };
        for w in 1..=70 {
            for h in [1, 2, 5, 12] {
                for claims in [false, true] {
                    let (was, grid) = draw(false, w, h, claims);
                    let (is, _) = draw(true, w, h, claims);
                    let on_screen = grid.items_per_page().min(names.len());
                    let want = (0..on_screen).filter(|n| n % 3 != 2).count();
                    let at = |buf: &Buffer, x, y| buf[(x, y)].symbol().to_owned();
                    let cells = (0..h).flat_map(|y| (0..w + 3).map(move |x| (x, y)));
                    let marks: Vec<_> = cells.filter(|(x, y)| at(&is, *x, *y) == AWAY).collect();
                    // Two cells are Git's marks alone.
                    let want = if w > 3 { want } else { marks.len().min(want) };
                    assert_eq!(marks.len(), want, "{w}x{h}:\n{}", shown(&is));
                    for y in 0..h {
                        for x in 0..w + 3 {
                            let edge = marks.contains(&(x, y)) || (x + 2 >= w && x < w);
                            assert!(
                                edge || at(&is, x, y) == at(&was, x, y),
                                "{w}x{h} ({x}, {y}):\n{}",
                                shown(&is)
                            );
                        }
                    }
                }
            }
        }
    }

    /// The pages are measured again when the marks come and go: four columns of
    /// one-letter names fit in 20 columns, and three with a mark each.
    #[test]
    fn a_new_gutter_measures_the_pages_again() {
        let rows = uneven();
        let mut pages = Pages::default();
        let mut start = |marker_w| pages.around(&rows, marker_w, UNEVEN_AREA, 0, 11).start;
        assert_eq!([start(2), start(3), start(2)], [4, 10, 4]);
    }

    /// The words of a list with no rows are in its middle. Where there is no room
    /// for both lines the second goes first, and then the first is cut.
    #[test]
    fn the_words_of_a_list_with_no_rows_give_way_from_the_second_line() {
        let theme = Theme::default();
        let (first, second) = ("It is empty", "yy takes files");
        let said = [first.to_string(), second.to_string()];
        let drawn = |w, h| {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            ListView {
                rows: &[],
                claims: None,
                cursor: 0,
                view_top: 0,
                no_rows: &said,
                focused: true,
                theme: &theme,
                selection: None,
            }
            .render(area, &mut buf);
            for cell in &buf.content {
                assert_eq!(cell.bg, Color::Reset, "no cursor in {w} x {h}");
            }
            shown(&buf)
        };
        assert_eq!(drawn(20, 4), format!("\n    {first}\n   {second}\n"));
        assert_eq!(drawn(14, 2), format!(" {first}\n{second}"));
        assert_eq!(drawn(14, 1), format!(" {first}"));
        assert_eq!(drawn(13, 3), format!("\n {first}\n"));
        assert_eq!(drawn(11, 2), first.to_string() + "\n");
        assert_eq!(drawn(5, 1), "It is");
        assert_eq!(drawn(1, 1), "I");
    }

    /// A deleted "ghost" row strikes through ONLY the filename glyphs, not the
    /// trailing pad — SGR 9 on the pad would run the line out to the column
    /// edge (the bug the first cut shipped). Renders a non-cursor deleted row
    /// and checks the CROSSED_OUT modifier per cell.
    #[test]
    fn deleted_row_strikes_filename_only_not_pad() {
        use ratatui::style::Modifier;
        let rows = vec![
            row("keep.md"),
            Row {
                display: "gone.txt".into(), // 8 chars at x = MARKER_W(2)..10
                kind: EntryKind::File,
                picked: false,
                taken: false,
                deleted: true,
                away: false,
                git_status: GitFileStatus {
                    staged: None,
                    unstaged: Some(GitChange::Deleted),
                    untracked: false,
                },
                pending_delete: false,
            },
        ];
        let backend = TestBackend::new(30, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme = Theme::default();
        terminal
            .draw(|f| {
                let lv = ListView {
                    rows: &rows,
                    claims: None,
                    cursor: 0, // cursor on keep.md, so the ghost row isn't highlighted
                    view_top: 0,
                    no_rows: &[],
                    focused: true,
                    theme: &theme,
                    selection: None,
                };
                f.render_widget(lv, Rect::new(0, 0, 30, 4));
            })
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let y = 1; // the ghost row
        let crossed = |x: u16| {
            buf.cell((x, y))
                .unwrap()
                .modifier
                .contains(Modifier::CROSSED_OUT)
        };
        // Filename glyphs (x = 2..10) are struck …
        for x in 2u16..10 {
            assert!(crossed(x), "filename cell {x} should be struck through");
        }
        // … but the pad past the name is not.
        for x in 12u16..30 {
            assert!(!crossed(x), "pad cell {x} must not be struck through");
        }
    }
}

#[cfg(test)]
mod row_at_tests {
    use super::{ListView, Row};
    use crate::fs::EntryKind;
    use crate::ui::list_view::GitFileStatus;
    use crate::ui::theme::Theme;
    use ratatui::layout::Rect;

    fn rows(n: usize) -> Vec<Row> {
        (0..n)
            .map(|i| Row {
                display: format!("file{i}"),
                kind: EntryKind::File,
                picked: false,
                taken: false,
                deleted: false,
                away: false,
                git_status: GitFileStatus::clean(),
                pending_delete: false,
            })
            .collect()
    }

    fn lv<'a>(rows: &'a [Row], theme: &'a Theme, view_top: usize) -> ListView<'a> {
        ListView {
            rows,
            claims: None,
            cursor: 0,
            view_top,
            no_rows: &[],
            focused: true,
            theme,
            selection: None,
        }
    }

    /// The top-left cell of the area is the first visible row, and each screen row
    /// down is the next entry.
    #[test]
    fn row_at_maps_screen_rows_to_entries() {
        let (r, t) = (rows(6), Theme::default());
        let area = Rect::new(0, 0, 40, 6);
        let v = lv(&r, &t, 0);
        assert_eq!(v.row_at(area, 0, 0), Some(0));
        assert_eq!(v.row_at(area, 0, 3), Some(3));
    }

    /// Offsets follow `view_top`, so a scrolled list doesn't report stale indices.
    #[test]
    fn row_at_follows_view_top() {
        let (r, t) = (rows(20), Theme::default());
        let area = Rect::new(0, 0, 40, 5);
        assert_eq!(lv(&r, &t, 5).row_at(area, 0, 0), Some(5));
        assert_eq!(lv(&r, &t, 5).row_at(area, 0, 2), Some(7));
    }

    /// Past the last entry names no row, so a press below the listing can't anchor
    /// a selection on a file the user didn't point at.
    #[test]
    fn row_at_returns_none_past_the_last_entry() {
        let (r, t) = (rows(3), Theme::default());
        let area = Rect::new(0, 0, 40, 10);
        let v = lv(&r, &t, 0);
        assert_eq!(v.row_at(area, 0, 3), None);
        assert_eq!(v.row_at(area, 0, 9), None);
    }

    #[test]
    fn row_at_returns_none_outside_the_area() {
        let (r, t) = (rows(6), Theme::default());
        let area = Rect::new(10, 5, 20, 4);
        let v = lv(&r, &t, 0);
        for (c, rw) in [(9, 5), (10, 4), (30, 5), (10, 9)] {
            assert_eq!(v.row_at(area, c, rw), None, "({c},{rw})");
        }
        assert_eq!(v.row_at(area, 10, 5), Some(0), "the area's own origin");
    }

    /// A multi-column grid walks the listing column-major, matching how it's drawn —
    /// so the second on-screen column continues the listing rather than restarting.
    #[test]
    fn row_at_resolves_the_second_column() {
        let (r, t) = (rows(12), Theme::default());
        // Wide + short forces more than one column.
        let area = Rect::new(0, 0, 120, 4);
        let v = lv(&r, &t, 0);
        let grid = v.grid(area);
        assert!(
            grid.cols > 1,
            "test needs a multi-column grid, got {grid:?}"
        );
        let x = grid.col_x_offsets(2)[1];
        assert_eq!(v.row_at(area, x, 0), Some(usize::from(grid.rows)));
    }
}
