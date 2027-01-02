//! In-app scrollable pager overlay with incremental search.
//!
//! Used for spyc-internal content where shelling out to `less` would be
//! overkill — long listings, file contents, captured `!` output, version
//! info. Arbitrary terminal-output viewing lives here too, with ANSI
//! colours preserved via `ansi-to-tui`.

use std::collections::VecDeque;

use ratatui::text::Line;

mod above;
pub mod below;
pub mod column_names;
mod construct;
pub mod diff;
mod display_only;
mod held;
pub mod held_keys;
mod hits;
mod hits_shown;
mod layout;
pub mod list_help;
pub mod list_keys;
pub mod outline;
mod output;
pub mod panel;
mod place;
mod render;
mod replaced;
mod scroll_search;
mod selection;
pub mod table;
mod tabs;
mod tall;
mod whitespace;

pub use construct::{build_pager_help, build_scrollback_help};
pub use display_only::{DisplayOnly, TIME_GUTTER_COLS};
pub use layout::pager_inner_area;
pub use layout::{centered_body_width, centered_col_width};
pub use output::Output;
pub use render::render;
pub use tabs::{TabStops, tabs_as_spaces};

/// Search mode inside the pager.
enum Search {
    /// No search in progress; j/k scroll normally.
    Off,
    /// The user is typing a query. `backward` is the direction the search was
    /// initiated in — `/` forward, `?` backward — carried through to the
    /// committed `Active` so the landing match and `n`/`N` honour it.
    Typing { query: String, backward: bool },
    /// A query has been committed. `matches` holds the hits in order;
    /// `cursor` is an index into `matches`. `backward`
    /// is the initiating direction (see `Typing`): `n` repeats along it,
    /// `N` against it.
    Active {
        query: String,
        matches: hits::Hits,
        cursor: usize,
        backward: bool,
    },
}

/// A place a search found: several in a line are a hit each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hit {
    line: usize,
    /// The bytes of the line it is at. Empty for a line that is one hit, as
    /// every line is for an empty query.
    bytes: (usize, usize),
}

/// Which picker a pager is ([`PagerView::picker`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Worktrees,
    Projects,
    Sessions,
    History,
    JumpHistory,
    Agents,
    /// One thread of a project's board, over the board.
    Thread,
    Hosts,
    /// `F`: its keys are the finder's before any pager's.
    Finder,
}

/// Where to render the pager. v1.5 introduces this so the same
/// `PagerView` can be a centred popup, embedded into the top-pane
/// slot (replacing the file list — like `;less` does today via the
/// pty overlay path), or embedded into the lower-pane slot
/// (replacing the pty pane — used by `^a-v` scrollback in v1.5).
///
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mount {
    /// Centred (or full-width / fit-to-content) overlay drawn on
    /// top of the file list and pane. Default; matches every
    /// pre-v1.5 caller.
    #[default]
    Overlay,
    /// Mounted in place of the file list. The bottom pane is still
    /// visible below; focus-switching with `^a-j` / `^a-k` works
    /// the same way it does for the `;cmd` top overlay.
    TopPane,
    /// Mounted in place of the lower pane (the pty). Used by
    /// pane-scrollback view: the pty keeps running, we just stop
    /// drawing it while the pager is up.
    LowerPane,
    /// The right column of a vertical split (the live-reloading preview).
    /// Drawn into `layout.right`; held in its own `view.right_pager` slot.
    RightPane,
}

/// What flavour of visual selection is active.
///
/// - `Line` — vi's `V`: whole rows from `min(anchor, cursor)` to
///   `max(anchor, cursor)`. The column fields on
///   `VisualSelection` are ignored.
/// - `Block` — vi's `^v`: a rectangular slice of rows × columns.
///   Both axes (line and column) read off the anchor / cursor
///   pair. Wrap is suppressed during block mode so the rectangle
///   maps cleanly onto on-screen rows; vim does the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualKind {
    Line,
    Block,
    /// Charwise (vim `v`): starts mid-line and ends mid-line, taking everything
    /// between. What a mouse drag means, and expressible as neither `Line` (whole
    /// lines only) nor `Block` (a rectangle).
    ///
    /// Unlike `Block`, the two columns are **not** an independent range: the
    /// endpoints are ordered as `(line, col)` pairs, so a backwards drag keeps
    /// the columns attached to their own lines. See
    /// [`VisualSelection::char_endpoints`].
    Char,
}

/// vi-style visual selection inside the pager. Active when
/// `PagerView::visual` is `Some(_)`. `V` toggles `Line` mode,
/// `^v` toggles `Block`. `j`/`k`/`G`/etc. move the row cursor;
/// in block mode, `h`/`l` extend the column cursor. `y` yanks
/// the selection (lines for `Line`, the rectangular slice for
/// `Block`) and exits.
///
/// Column indices are character indices (chars(), not display
/// columns), so wide-char glyphs (CJK / emoji) count as 1 in
/// the rectangle even though they paint as 2 cells, and a tab
/// counts as each of the cells it is laid out in (`tabs`). Vim does the
/// same — full display-width-aware block selection is future
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualSelection {
    pub anchor: usize,
    pub cursor: usize,
    /// Anchor column (character index). Meaningful only in
    /// `Block` mode; ignored in `Line` mode.
    pub anchor_col: usize,
    /// Cursor column (character index). Meaningful only in
    /// `Block` mode; ignored in `Line` mode.
    pub cursor_col: usize,
    pub kind: VisualKind,
}

impl VisualSelection {
    /// Inclusive `(low, high)` line indices.
    pub const fn range(&self) -> (usize, usize) {
        if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        }
    }

    /// Inclusive `(low, high)` column indices. Only meaningful
    /// in `Block` mode.
    pub const fn col_range(&self) -> (usize, usize) {
        if self.anchor_col <= self.cursor_col {
            (self.anchor_col, self.cursor_col)
        } else {
            (self.cursor_col, self.anchor_col)
        }
    }

    /// The `Char`-mode endpoints as `((start_line, start_col), (end_line, end_col))`,
    /// ordered by the `(line, col)` pair.
    ///
    /// **Not** `range()` + `col_range()`. Those order the two axes independently,
    /// which is right for a `Block` rectangle and wrong for charwise: dragging
    /// from `(3, 10)` up-right to `(5, 2)` would yield start col 2 on line 3,
    /// selecting text the pointer never crossed. Ordering the pairs keeps each
    /// column attached to the line it was taken on.
    pub const fn char_endpoints(&self) -> ((usize, usize), (usize, usize)) {
        let a = (self.anchor, self.anchor_col);
        let c = (self.cursor, self.cursor_col);
        // Tuple comparison isn't const-friendly, so compare the pair by hand.
        if a.0 < c.0 || (a.0 == c.0 && a.1 <= c.1) {
            (a, c)
        } else {
            (c, a)
        }
    }
}

/// A "navigation cursor" used to position the anchor before
/// committing to a visual selection. Two entry points: `^v` once
/// (`kind == Block`) lets the user place a cell cursor before
/// committing to a visual block; `V` once (`kind == Line`) lets
/// the user place a line cursor before arming a visual *line*
/// selection at the exact start line. From either, vi motions move
/// the cursor, a second `^v` commits to Block, a second `V` commits
/// to Line, and `Esc` cancels. `kind` only drives the placement
/// highlight (a single cell for Block, the whole row for Line) and
/// which commit key is the "natural" one — both commits work from
/// either kind. Stored on [`PagerView::placement`].
#[derive(Debug, Clone, Copy)]
pub struct PlacementCursor {
    /// 0-indexed line in `lines`.
    pub row: usize,
    /// 0-indexed character column within that line. Column 0 is
    /// the leftmost cell. Ignored when committing to a Line selection.
    pub col: usize,
    /// What the eventual commit defaults to, and how the cursor is
    /// drawn while positioning (cell for Block, full row for Line).
    pub kind: VisualKind,
}

/// A file on a remote host.
#[derive(Debug, Clone)]
pub struct OnHost {
    /// The user marked the host as a production one as the file was opened.
    pub production: bool,
    pub host: String,
    pub path: std::path::PathBuf,
}

#[allow(clippy::struct_excessive_bools)]
pub struct PagerView {
    pub title: String,
    /// The keys of the list it shows, drawn over its lines.
    pub list_keys: Option<list_keys::ListKeys>,
    /// The names of its rows' columns, drawn under its keys.
    pub column_names: Option<column_names::ColumnNames>,
    /// The list this is the help of.
    pub help_of: Option<list_keys::ListKeys>,
    /// The rows its keys, their rule and its columns' names took in the last frame.
    last_keys_h: std::cell::Cell<u16>,
    /// Pre-styled lines. ANSI escapes in source are already converted to
    /// styled spans; plain text becomes a single unstyled span per line.
    /// Double-ended, so that lines can go above these at their own cost.
    pub lines: VecDeque<Line<'static>>,
    /// Top line currently shown in the viewport (0-indexed). `usize`, not
    /// `u16`: a `u16` silently capped every pager at 65 535 lines, so content
    /// in a longer file (a big log, a generated source file) was unreachable
    /// past line 65 536. Line indices into `lines` are `usize` everywhere
    /// else; this matches.
    pub scroll: usize,
    /// Where in that line its top row starts, for one taller than the screen.
    inside: Option<tall::Inside>,
    search: Search,
    /// When true, show line numbers in the gutter.
    pub show_line_numbers: bool,
    /// When true, a view whose lines carry times (a transcript's) shows them
    /// in a gutter left of the line numbers. `c` toggles it.
    pub show_times: bool,
    /// What the gutter shows beside each of a wrapped line's rows but the
    /// first, so that no text can pass for the start of a line.
    pub wrap_mark: Option<&'static str>,
    /// When true, show whitespace markers (·, $, etc.).
    pub show_whitespace: bool,
    /// Columns a tab takes where `tab_stops` doesn't say. Defaults to 4; set
    /// from `[pager] tab_width`.
    pub tab_width: usize,
    /// Where the view's tabs reach, if not each `tab_width` columns on.
    pub tab_stops: Option<TabStops>,
    /// When true, `s` saves the content to a file. Only for command
    /// output — not for files the user opened with `d`/Enter (they
    /// already exist on disk).
    pub saveable: bool,
    /// When true, the pager fills the entire terminal instead of the
    /// centred 90×92% box. Toggled with `f`.
    pub full_width: bool,
    /// When true (and not `full_width`), shrink the pager box to fit its
    /// content -- height grows with line count, width grows with the
    /// widest line, both clamped to the centred 90×92% bound and floored
    /// at a usable minimum. For short summaries (single-file long
    /// listing, version info) so a 5-line block doesn't sit inside a
    /// nearly-full-screen frame.
    pub fit_to_content: bool,
    /// When true, this view should NOT be saved to the buffer-history
    /// stack on close. Used for the help overlay so accidentally hitting
    /// `[b` doesn't surface a stale help screen and confuse "what page
    /// am I on?".
    pub no_history: bool,
    /// When set, this pager view is a "task viewer" -- a peek into the
    /// buffered output of a backgrounded shell task. `[t`/`]t` cycles
    /// among task viewers; the main loop refreshes the contents from
    /// the task buffer while the task is running.
    pub task_id: Option<u32>,
    /// When set, this pager is the `:stderr` log as it stood at this many
    /// bytes; the main loop rebuilds it once the log has grown past that.
    pub stderr_log: Option<u64>,
    /// An `:events` pager: the log's generation it shows, to be rebuilt
    /// when the log moves on.
    pub events_log: Option<u64>,
    /// A `:pane-info` pager: the request whose answer fills it in.
    pub pane_info: Option<u64>,
    /// When set, this pager view is backed by a [`crate::app`] *pager stream*
    /// (the unified worker→pager abstraction: grep / git-view diff·show·blame /
    /// agent transcript). The main tick loop drains the active stream into this
    /// view while the id matches; a wake for a replaced / closed / stashed
    /// pager self-discards.
    pub stream_id: Option<u32>,
    /// Number of columns for multi-column layout (1 = normal single column).
    /// Lines flow top-to-bottom within each column, then left-to-right.
    pub columns: u8,
    /// When set, the pager is showing a file on disk. `v` opens this path
    /// directly in `$EDITOR`. When `None`, content is a buffer (command
    /// output, help, etc.) and `v` uses a temp file.
    pub source_path: Option<std::path::PathBuf>,
    /// Where the file shown is, when it is on a remote host: spyc has only read
    /// it there, so `v` and `p` are refused.
    pub far: Option<OnHost>,
    /// What the place in that file is remembered by (`state::pager_positions`),
    /// worked out as it opened: its disk may not answer when it closes.
    pub position_key: Option<std::path::PathBuf>,
    /// The size and time of the file at `source_path` when its text was read.
    /// `None` for what can't be read again.
    pub file: Option<crate::fs::file_parts::Stamp>,
    /// Set on the row left of a closed view whose text was let go of.
    pub let_go: Option<held::LetGo>,
    /// The rest of how that view was, till its text is in again.
    pub kept: Option<Box<held::Kept>>,
    /// The file on disk isn't all UTF-8: `lines` has U+FFFD where it has other
    /// bytes, so a copy of them isn't the file's text ([`Self::copied`]).
    pub not_utf8: bool,
    /// The text holds a character the pager marks ([`crate::ui::hidden`]), in
    /// as much of it as has been read: the title says so.
    pub holds_hidden: bool,
    /// The first frame that puts the end in view puts it a page lower: a
    /// pane's history opened by `Shift-PgUp` (#66).
    pub page_up_once_settled: bool,
    /// Where that page up stopped short, at the first line there was, with
    /// older ones still to come.
    page_up_short: Option<above::Place>,
    /// When set, the pager acts as a picker: j/k move a highlighted cursor
    /// instead of scrolling, and Enter selects. The value is the 0-based
    /// line index of the highlighted row.
    pub picker_cursor: Option<usize>,
    /// Which picker this pager is, if it is one. A picker's keys act only
    /// while its own pager is the one in view, never on a pager opened over
    /// it: the help, an older buffer, a worker's late pager.
    pub picker: Option<PickerKind>,
    /// The agent board's rows, on the pager that shows them: `lines` is drawn
    /// from these and the two change together.
    pub agent_board: Option<crate::ui::agent_board::Board>,
    /// Whose board's posts the pager shows (`:board`).
    pub board_page: Option<crate::agent::board_posts::Whose>,
    /// Which thread of a board the pager shows, and which post each line is of.
    pub board_thread: Option<crate::ui::agent_board::threads::ThreadPage>,
    /// The remote hosts the picker shows, kept beside `lines` as the board is.
    pub remote_hosts: Option<crate::ui::remote_hosts::Board>,
    /// What runs on one of them, while the picker lists that instead.
    pub remote_programs: Option<crate::ui::remote_programs::Programs>,
    /// When set, render a vi cursor on the picker line at this column offset.
    /// Used by the history editor to show the editing cursor inline.
    pub picker_edit_cursor: Option<(usize, crate::ui::line_edit::Mode)>,
    /// When true, suppress [EOF] and tilde markers (content is still arriving).
    pub streaming: bool,
    /// Which capture this is the pager of (`PendingCapture::pager`).
    pub capture: Option<u32>,
    /// What it reads a program's output with, while more may come.
    pub output: Option<Output>,
    /// The load that fills this view from a large file, while it runs.
    pub loading: Option<below::Loading>,
    /// The copy that waited for the lines of a load, now that they are in.
    pub copy_due: Option<below::WaitingCopy>,
    /// Gone with the view, so that who asked for its copy can tell.
    pub copy_asked: Option<std::sync::Arc<()>>,
    /// The keys that wait for the line the view goes to.
    held_keys: Option<held_keys::HeldKeys>,
    /// Lines are still to come above the first one ([`Self::set_more_above`]).
    pub more_above: bool,
    /// Where `g` left the user before the first line had come.
    top_wanted: Option<above::Place>,
    /// The search has gone to none of its hits yet, since it began before the
    /// first of them was in.
    no_hit_yet: bool,
    /// Where that search left the user, if its hit is to come above.
    hit_wanted: Option<above::Place>,
    /// True when the last line of `lines` is already an EOF marker
    /// (appended by the capture-finish / task-viewer paths). When
    /// set, the render-time `[EOF]` push is suppressed so it doesn't
    /// double up; tilde fill below short content still happens.
    /// Stays false for file pagers and any other source where the
    /// "below content" `[EOF]` is the only marker.
    pub eof_in_content: bool,
    /// When true, long lines wrap at the right edge instead of being
    /// truncated. Continuation rows get a gutter-width indent (no
    /// line number, no whitespace marker) so the wrap doesn't break
    /// alignment. Default true for content pagers; false for picker
    /// UIs (find finder, task viewer) where each source line maps to
    /// a single selectable row.
    ///
    /// Scrolling moves a logical line at a time, and a row at a time in a line
    /// with more rows than the viewport ([`tall`]).
    pub wrap: bool,
    /// Alternate-view buffer used by the Markdown viewer. When
    /// `Some`, `m` toggles `lines` ↔ `alt_lines` (rendered ↔
    /// source). `markdown_rendered` tracks which side is active so
    /// `yank` / `save` always work on the source.
    pub alt_lines: Option<Vec<Line<'static>>>,
    /// True when `lines` currently holds the rendered Markdown view
    /// and `alt_lines` holds the source. Flipped by `toggle_markdown`.
    pub markdown_rendered: bool,
    /// Scroll position remembered for the *other* side of the
    /// Markdown toggle. `m` saves the just-departed side's scroll
    /// here and restores it next time the user comes back to that
    /// side, so round-tripping rendered ↔ source preserves the
    /// reading position. `None` until the first toggle (we fall
    /// back to a proportional projection of the departing scroll
    /// in that case — better than always resetting to the top).
    saved_alt_scroll: Option<usize>,
    /// Lower bound for the line-number gutter width. Streaming views
    /// use this to lock the gutter at the expected final size so it
    /// doesn't widen mid-scan as `ilog10(lines.len())` grows -- which
    /// would otherwise shift visible content right by one column each
    /// time the result count crossed a power of 10. `None` means
    /// "size the gutter to current line count" (the default).
    pub line_count_hint: Option<usize>,
    /// When set, show `:` + digits at the bottom of the pager (inline jump prompt).
    pub jump_buf: Option<String>,
    /// Temporary message shown in the title bar (e.g. "yanked to clipboard").
    /// Cleared on the next keypress.
    pub flash: Option<String>,
    /// Last viewport height the renderer drew this view into (in
    /// rows). Cached on `&Cell` so callers using `&PagerView` (e.g.
    /// the streaming-capture tick loop) can auto-scroll-to-bottom
    /// using a real number instead of a hard-coded estimate. 0 until
    /// the first render. Updated from `render_single_column` /
    /// `render_multi_column` each frame.
    pub last_viewport_h: std::cell::Cell<u16>,
    /// Whether the last frame had a footer, a row `last_viewport_h` is without.
    last_had_footer: std::cell::Cell<bool>,
    /// Last content width the renderer used for line wrapping
    /// (terminal width minus line-number gutter, etc.). 0 until
    /// the first render. Used by `scroll_max` to size the bottom
    /// of the document in *visual* rows when wrap is on, so long
    /// lines that wrap to multiple rows don't cause the trailing
    /// logical lines to fall off the viewport at "Bot".
    pub last_body_w: std::cell::Cell<u16>,
    /// Last screen rect the renderer drew this view's *content* into — borders,
    /// title and search row already excluded. Zero-sized until the first render.
    ///
    /// Exists so the mouse hit-test can work in absolute screen coordinates
    /// without re-deriving where the pager landed. Re-deriving means duplicating
    /// the mount→rect choice, `full_width`, the border inset and the search-row
    /// split; each is a place the highlight and the copied text could disagree
    /// about which character the pointer was on. Same reason (and same shape) as
    /// `last_body_w` / `last_viewport_h`.
    pub last_content_area: std::cell::Cell<ratatui::layout::Rect>,
    /// vi-style visual line selection. `None` outside the mode;
    /// `Some({ anchor, cursor })` while the user is selecting a
    /// range with `V` + `j`/`k`/`G`/etc. `y` yanks the inclusive
    /// range `[min..=max]` and exits. Mutually exclusive with the
    /// search/jump prompts (entering them cancels visual mode).
    pub visual: Option<VisualSelection>,
    /// Pre-visual-block placement cursor. While `Some`, the user is
    /// positioning the anchor before entering visual block mode —
    /// `hjkl` / `w`/`b` / `0`/`$` / `gg`/`G` move the cursor without
    /// yet defining a selection. A second `^v` commits the position
    /// as the anchor and transitions to `visual: Some(Block)`;
    /// `V` commits to Line visual at the cursor row; `Esc` cancels.
    /// Mutually exclusive with `visual`. A reverse-video cell at
    /// `(row, col)` and a footer flash give the visual cue.
    pub placement: Option<PlacementCursor>,
    /// The view a help (`H`) was opened over, which `Esc`/`q` gives back. It
    /// goes where its help goes: with its tab, its project and its slot, and
    /// away with it when another view takes the help's place.
    pub covered: Option<Box<Self>>,
    /// Where this pager renders — overlay / top pane / lower pane.
    /// Default `Mount::Overlay` for every pre-v1.5 caller (set in
    /// each `new_*` constructor); v1.5 phases swap callers over to
    /// `TopPane` (`D`) and `LowerPane` (`^a-v`).
    pub mount: Mount,
    /// True when this pager is the v1.5 pane-scrollback view
    /// (opened via `^a-v`). Drives a couple of pieces of behaviour
    /// that differ from the regular pager: Esc tells the underlying
    /// pty pane to exit scroll mode (so the divider's `[SCROLL]`
    /// indicator clears), and the view is never pushed to buffer
    /// history (it's an ephemeral snapshot of pane state, not a
    /// page-of-content the user wants to revisit).
    pub pane_scroll: bool,
    /// Set true by callers that want the pager to land at the
    /// *bottom* of the buffer on its first render — `^a-v` does
    /// this so the recent output is visible immediately, without
    /// computing the scroll value before the actual viewport
    /// height is known. The renderer reads the live viewport,
    /// calls `scroll_to_bottom(viewport)`, and clears the flag
    /// (interior mutability via `Cell`). Subsequent frames don't
    /// re-snap, so user scrolling is preserved.
    pub pending_scroll_to_bottom: std::cell::Cell<bool>,
    /// ` ```mermaid ` blocks in this view (rendered-line range + source),
    /// collected by `markdown::render_doc`. Empty for non-markdown views.
    /// Drives the `o`-to-open hook (and later the inline image). See
    /// `docs/archive/MERMAID_PAGER_PLAN.md`.
    pub mermaid_blocks: Vec<crate::ui::markdown::MermaidBlock>,
    /// A transcript's date lines, shown for display only and left out of a
    /// copy of the text, and the times its gutter shows beside its lines.
    pub display_only: DisplayOnly,
    /// The unfolded rendered markdown plus its outline, retained so folding
    /// rebuilds `lines` instead of re-parsing the document. `None` for every
    /// non-markdown pager. Boxed: one `Option` pointer on the common path
    /// rather than four fields nothing else uses.
    pub md_fold: Option<Box<outline::MarkdownFold>>,
    /// For each line currently in `lines`, its index in the unfolded document.
    /// Empty when nothing is folded, in which case the mapping is the identity
    /// and every lookup falls back to it.
    pub md_kept: Vec<usize>,
    /// The files and hunks of the diff the view shows.
    diff: Option<Box<diff::DiffPage>>,
    /// The columns the outline takes beside the diff as it was last laid out.
    pub diff_beside: u16,
    /// The diff is from the history: nothing lays it out anew, so its outline
    /// stays as it was.
    pub diff_kept: bool,
    /// The outline beside the page.
    pub outline: panel::Panel,
    /// A CSV or TSV file's rows, shown in place of `lines`, which has none.
    pub table: Option<Box<table::Table>>,
}

/// The end of the title of a file that isn't all UTF-8
/// ([`PagerView::not_utf8`]).
pub const NOT_UTF8: &str = " · not UTF-8";

/// Said after the title of a text that holds characters the pager marks
/// ([`PagerView::holds_hidden`]), where the row has room for all of it.
pub const HIDDEN: &str = " · hidden characters";

/// Said in the title of a file whose colours and layout would take too much
/// (`ui::room`).
pub const TOO_MUCH: &str = " \u{26a0} plain text: too much to lay out";

/// Sentinel title used to identify the pager-help overlay so the
/// `Esc` handler can dismiss just the help and pop back to the
/// underlying pager that was active when `?` was pressed.
pub const PAGER_HELP_TITLE: &str = "Pager help";

/// Sentinel title for the scrollback / transcript help view (`H` in the
/// `^a v` scrollback). Shown in the bottom `scroll_pager` slot over the
/// scrollback it covers; `H` toggles it with [`PAGER_HELP_TITLE`] and `Esc`/`q`
/// restores the scrollback. Both titles are how the motion + close handlers
/// recognize a help view sitting in the scroll slot.
pub const SCROLLBACK_HELP_TITLE: &str = "Scrollback / transcript help";

#[cfg(test)]
mod tests;
