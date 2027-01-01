//! `PagerView` construction + content I/O: builders, source-text extraction,
//! save/temp-write, clipboard yanks, picker movement, the full-width /
//! line-number toggles, and `build_pager_help`. Split from `pager` verbatim.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::ui::theme::Theme;

use super::{Mount, PagerView, Search};

use super::layout::line_plain_text;
use super::{PAGER_HELP_TITLE, SCROLLBACK_HELP_TITLE};

impl PagerView {
    /// Build a pager from pre-styled lines (e.g. the help overlay).
    pub fn new_styled(title: impl Into<String>, lines: Vec<Line<'static>>) -> Self {
        Self {
            title: title.into(),
            list_keys: None,
            column_names: None,
            help_of: None,
            last_keys_h: std::cell::Cell::new(0),
            holds_hidden: crate::ui::hidden::any_marked_from_the_start(&lines),
            page_up_once_settled: false,
            page_up_short: None,
            lines: lines.into(),
            scroll: 0,
            inside: None,
            search: Search::Off,
            show_line_numbers: true,
            show_times: true,
            wrap_mark: None,
            show_whitespace: false,
            tab_width: 4,
            tab_stops: None,
            saveable: false,
            full_width: false,
            fit_to_content: false,
            no_history: false,
            task_id: None,
            stderr_log: None,
            events_log: None,
            pane_info: None,
            stream_id: None,
            columns: 1,
            source_path: None,
            far: None,
            position_key: None,
            file: None,
            let_go: None,
            kept: None,
            not_utf8: false,
            picker_cursor: None,
            picker: None,
            agent_board: None,
            board_page: None,
            board_thread: None,
            remote_hosts: None,
            remote_programs: None,
            picker_edit_cursor: None,
            streaming: false,
            capture: None,
            output: None,
            loading: None,
            copy_due: None,
            copy_asked: None,
            held_keys: None,
            more_above: false,
            top_wanted: None,
            no_hit_yet: false,
            hit_wanted: None,
            eof_in_content: false,
            wrap: true,
            alt_lines: None,
            markdown_rendered: false,
            saved_alt_scroll: None,
            line_count_hint: None,
            jump_buf: None,
            flash: None,
            last_viewport_h: std::cell::Cell::new(0),
            last_had_footer: std::cell::Cell::new(false),
            last_body_w: std::cell::Cell::new(0),
            // Zero-sized until the first render, which `hit_test` reads as "this
            // view has never been drawn, so no pointer position names a character".
            last_content_area: std::cell::Cell::new(ratatui::layout::Rect::ZERO),
            visual: None,
            placement: None,
            covered: None,
            mount: Mount::Overlay,
            pane_scroll: false,
            pending_scroll_to_bottom: std::cell::Cell::new(false),
            mermaid_blocks: Vec::new(),
            display_only: super::DisplayOnly::default(),
            md_fold: None,
            md_kept: Vec::new(),
            diff: None,
            diff_beside: 0,
            diff_kept: false,
            outline: super::panel::Panel::default(),
            table: None,
        }
    }

    /// This help, opened over `covered` or turned to from another of its pages.
    #[must_use]
    pub fn over(mut self, covered: Option<Box<Self>>) -> Self {
        self.covered = covered;
        self
    }

    /// Whether this is the pager's own help, the scrollback's or a list's.
    pub fn is_help(&self) -> bool {
        self.help_of.is_some()
            || self.title == PAGER_HELP_TITLE
            || self.title == SCROLLBACK_HELP_TITLE
    }

    /// The stream that fills this view, or the one under this help.
    pub fn stream_under(&self) -> Option<u32> {
        self.covered.as_deref().unwrap_or(self).stream_id
    }

    /// Build a pager from plain strings. Each string becomes one
    /// unstyled line. Delegates to [`Self::new_styled`] after converting
    /// the strings to unstyled `Line`s — the field defaults are identical.
    pub fn new_plain(title: impl Into<String>, lines: Vec<String>) -> Self {
        Self::new_styled(
            title,
            lines.into_iter().map(crate::ui::plain_line).collect(),
        )
    }

    /// The first ` ```mermaid ` block whose rendered-line range overlaps the
    /// current viewport (`[scroll, scroll + last_viewport_h)`), for the
    /// `o`-to-open hook. `None` when no diagram is on screen (or this isn't a
    /// markdown view). Uses the viewport height cached by the last render.
    pub fn visible_mermaid_block(&self) -> Option<&crate::ui::markdown::MermaidBlock> {
        // The ranges index the *rendered* markdown lines; ignore them while the
        // source view is showing (the `m` toggle), where line numbers differ.
        if !self.markdown_rendered {
            return None;
        }
        let top = self.scroll;
        let bottom = top + (self.last_viewport_h.get() as usize).max(1);
        self.mermaid_blocks
            .iter()
            .find(|b| b.line_range.start < bottom && b.line_range.end > top)
    }

    /// Plain text of the *source* view. For Markdown buffers this
    /// is always the raw markdown, never the rendered output --
    /// yanking a README to the clipboard or editing it should give
    /// you back the file contents, not the styled rendering. POLA.
    pub(super) fn source_text(&self) -> String {
        if self.markdown_rendered
            && let Some(source) = self.alt_lines.as_deref()
        {
            return source
                .iter()
                .map(line_plain_text)
                .collect::<Vec<_>>()
                .join("\n");
        }
        if let Some(rows) = self.unfolded_diff() {
            return rows
                .iter()
                .map(line_plain_text)
                .collect::<Vec<_>>()
                .join("\n");
        }
        self.copy_text(0..self.lines.len()).join("\n")
    }

    /// The text a copy takes from `rows` of the view's lines: each line's,
    /// less what is shown for display only.
    pub(super) fn copy_text(&self, rows: std::ops::Range<usize>) -> Vec<String> {
        rows.filter_map(|i| self.display_only.text(i, &self.lines[i]))
            .collect()
    }

    /// The source content + trailing newline, for `Effect::SavePagerOutput`.
    /// The executor owns the timestamped filename, the cwd, and the write, so
    /// the file IO stays out of the pure pager type and off the input thread's
    /// inline path.
    pub fn save_content(&self) -> String {
        self.source_text() + "\n"
    }

    /// Write the source content to `path`, a file in a private scratch
    /// directory, for editing: `0600`, never through a link.
    pub fn write_to_temp(&self, path: &std::path::Path) -> std::io::Result<()> {
        crate::state::private::write(path, (self.source_text() + "\n").as_bytes())
    }

    /// Build the optional header + body string handed to the clipboard helper.
    /// Empty title or `include_title == false` ⇒ body returned as-is.
    /// Header format: `# {title}` then one blank line, so a paste
    /// into code/chat reads as a comment line followed by content.
    pub(super) fn with_title_header(&self, body: String, include_title: bool) -> String {
        if !include_title || self.title.is_empty() {
            return body;
        }
        format!("# {}\n\n{body}", self.title)
    }

    /// Move picker cursor up/down (only when `picker_cursor` is set).
    pub fn picker_move(&mut self, delta: isize, viewport_height: u16) {
        let Some(cur) = self.picker_cursor else {
            return;
        };
        let n = self.lines.len();
        if n == 0 {
            return;
        }
        let new = (cur as isize + delta).clamp(0, n as isize - 1) as usize;
        self.picker_cursor = Some(new);
        self.scroll_to_keep_visible(new, viewport_height);
    }

    /// Scroll no further than shows the highlight; nothing before the first draw,
    /// which starts at the top.
    pub fn keep_picker_in_view(&mut self) {
        let viewport = self.last_viewport_h.get();
        if viewport > 0 {
            self.picker_move(0, viewport);
        }
    }

    /// `g`/`Home`: the cursor placed for a selection, a selection's end or a
    /// picker's cursor to the first row, the view with it; any other pager to
    /// its top. It says so when more is still to come above.
    pub fn go_top(&mut self, viewport_height: u16) {
        self.stop_wanting();
        if self.is_placement() {
            self.placement_jump_to(0, viewport_height);
        } else if self.is_visual() {
            self.visual_jump_to(0, viewport_height);
        } else if self.picker_cursor.is_some() {
            self.picker_move(isize::MIN / 2, viewport_height);
        } else {
            self.scroll_to_top();
        }
        self.say_if_more_above();
    }

    /// `G`/`End`: the cursor placed for a selection, a selection's end or a
    /// picker's cursor to the last row; any other pager to its bottom. It says
    /// so when more is still to come below.
    pub fn go_bottom(&mut self, viewport_height: u16) {
        let last = self.lines.len().saturating_sub(1);
        if self.is_placement() {
            self.placement_jump_to(last, viewport_height);
        } else if self.is_visual() {
            self.visual_jump_to(last, viewport_height);
        } else if self.picker_cursor.is_some() {
            self.picker_move(isize::MAX / 2, viewport_height);
            return;
        } else {
            self.scroll_to_bottom(viewport_height);
            // The end is what is read now, also where it was in view already.
            self.now_reading(None);
        }
        self.say_if_more_below();
    }

    pub const fn toggle_full_width(&mut self) {
        self.full_width = !self.full_width;
    }

    pub const fn toggle_line_numbers(&mut self) {
        self.show_line_numbers = !self.show_line_numbers;
    }

    /// Show or hide the time gutter: `false` when the view has no times to
    /// show, and nothing changes.
    pub fn toggle_times(&mut self) -> bool {
        if !self.display_only.has_times() {
            return false;
        }
        self.show_times = !self.show_times;
        true
    }

    /// `c` (for clock) in a transcript scrollback: [`Self::toggle_times`],
    /// flashing what it did.
    pub fn toggle_times_saying_so(&mut self) {
        let said = if !self.toggle_times() {
            "no times in this view"
        } else if self.show_times {
            "times: on"
        } else {
            "times: off"
        };
        self.flash = Some(said.to_string());
    }

    /// The columns of the gutters left of the text: the time gutter while it
    /// shows, then the line numbers while they show, sized to `line_count`,
    /// then [`Self::wrap_mark`].
    pub(super) fn gutter_widths(&self, line_count: usize) -> (usize, usize, usize) {
        let times = if self.show_times && self.display_only.has_times() {
            super::TIME_GUTTER_COLS
        } else {
            0
        };
        let numbers = if self.show_line_numbers {
            line_count.max(1).ilog10() as usize + 2
        } else {
            0
        };
        (times, numbers, self.wrap_mark.map_or(0, str::len))
    }

    // ---- Visual line mode ------------------------------------------------

    /// Extract the *source* content for clipboard yank (`y` key). For Markdown
    /// views this is always the underlying markdown text (POLA for "paste into
    /// chat"). `include_title` prepends a `# {title}` header when true.
    /// Returns the string without touching the clipboard — callers route through
    /// `Effect::CopyToClipboard` so the copy stays in `run_effects`.
    pub fn source_yank_text(&self, include_title: bool) -> String {
        self.with_title_header(self.source_text(), include_title)
    }

    /// Extract the *visible* content for clipboard yank (`Y` key). For Markdown
    /// in rendered mode this is the styled-but-plain-text rendering; in source
    /// mode it equals `source_yank_text`. Returns the string without copying.
    pub fn visible_yank_text(&self, include_title: bool) -> String {
        let text = self.copy_text(0..self.lines.len()).join("\n");
        self.with_title_header(text, include_title)
    }

    /// What a copy of `text` out of this view flashes: `said`, after a warning
    /// when `text` has marks where the file has bytes that aren't UTF-8. The
    /// warning comes first, as a title row cuts off the end.
    pub fn copied(&self, text: &str, said: &str) -> String {
        if self.not_utf8 && text.contains(char::REPLACEMENT_CHARACTER) {
            format!("\u{fffd} stands for non-UTF-8 bytes · {said}")
        } else {
            said.to_string()
        }
    }
}

/// The pager help screen's keys, by section: `(title, [(keys, description)])`.
const PAGER_HELP_SECTIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "Navigation",
        &[
            ("j  ↓", "scroll down one line"),
            ("k  ↑", "scroll up one line"),
            ("^D", "half page down"),
            ("^U", "half page up"),
            ("^F  Space  PageDn", "page down"),
            ("^B  b  PageUp", "page up"),
            ("g  Home", "top of file"),
            ("G  End", "bottom of file"),
        ],
    ),
    (
        "Search",
        &[
            ("/", "search forward (from current position)"),
            ("?", "search backward (from current position)"),
            ("n", "repeat search (same direction)"),
            ("N", "repeat search (opposite direction)"),
            (":N", "jump to line N"),
        ],
    ),
    (
        "Display",
        &[
            ("l", "toggle line numbers"),
            ("|", "toggle diff layout (unified ⇄ side-by-side)"),
            ("w", "toggle whitespace markers (·, ^M, $, → tab)"),
            ("W", "toggle line wrap (default on for content pagers)"),
            ("m", "formatted ↔ source (.md .json .csv .tsv)"),
            ("f", "toggle full-width / centered"),
        ],
    ),
    (
        "Diff",
        &[
            ("[[  ]]", "previous / next file"),
            ("[c  ]c", "previous / next hunk"),
            ("za", "fold / unfold the file you're reading"),
            ("zM  zR", "fold every file / open them all"),
            ("O  Tab  <  >", "the outline of files and hunks, as below"),
        ],
    ),
    (
        "Markdown outline",
        &[
            ("za", "fold / unfold the section you're reading"),
            ("zM", "collapse every section"),
            ("zR", "expand everything"),
            ("[[  ]]", "previous / next heading"),
            ("O", "show / hide the outline beside the text"),
            (
                "Tab",
                "to the outline and back (j/k move, Enter reads there)",
            ),
            ("<  >", "outline narrower / wider (or drag its edge)"),
        ],
    ),
    (
        "Table (.csv, .tsv)",
        &[
            ("h  l  ←  →", "previous / next column"),
            ("0  $", "first / last column"),
            ("Enter", "the row on its side, a field per line, and back"),
            ("y  Y", "copy the field / the row as the file has it"),
            ("m", "the file as written, and back"),
            (":N", "go to row N"),
        ],
    ),
    (
        "Directory tree (L)",
        &[
            ("zr  zm", "open one more level / close one"),
            ("zR  zM", "open every level / only the first"),
            ("za", "open / close the directory at the top"),
        ],
    ),
    (
        "Actions",
        &[
            ("v", "open in $EDITOR"),
            ("y", "yank source to clipboard"),
            (
                "Y",
                "yank visible to clipboard (rendered markdown / current view)",
            ),
            (
                "V",
                "place a cursor; V again selects lines (j/k extend, y yanks)",
            ),
            (
                "^v",
                "place a cursor; ^v again selects a block (h/j/k/l extend, y yanks)",
            ),
            (
                "p",
                "open in $PAGER (less, full-screen takeover — for huge files)",
            ),
            ("s", "save to file (command output, a task, a scrollback)"),
        ],
    ),
    (
        "Buffer history",
        &[("[b", "previous buffer"), ("]b", "next buffer")],
    ),
    (
        "Exit",
        &[("q  Q  Esc", "close pager"), ("H  F1", "this help")],
    ),
];

/// Build a pager help overlay showing all pager-specific keybindings.
pub fn build_pager_help(theme: &Theme) -> PagerView {
    use crate::ui::display_pad_right;

    let key_style = Style::default().fg(theme.pick).add_modifier(Modifier::BOLD);
    let desc_style = Style::default().fg(theme.status_path);
    let section_style = Style::default()
        .fg(theme.status_user)
        .add_modifier(Modifier::BOLD);

    let mut lines: Vec<Line<'static>> = Vec::new();
    for (i, (title, rows)) in PAGER_HELP_SECTIONS.iter().enumerate() {
        if i > 0 {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled(*title, section_style)));
        for (keys, desc) in *rows {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(display_pad_right(keys, 24), key_style),
                Span::raw("  "),
                Span::styled((*desc).to_string(), desc_style),
            ]));
        }
    }

    let mut view = PagerView::new_styled(PAGER_HELP_TITLE, lines);
    view.show_line_numbers = false;
    // Help is a transient overlay -- never push it to buffer history,
    // and never word-wrap (its content is curated to fit).
    view.no_history = true;
    view.wrap = false;
    view
}

/// The scrollback help's intro: the "extended support" the generic pager
/// help doesn't cover.
const SCROLLBACK_BLURB: &[&str] = &[
    "Scrollback shows the pane's history in the in-app pager.",
    "For an agent tab (Claude / codex / agy) it engages the agent's",
    "on-disk transcript JSONL instead — real text, searchable, not a",
    "terminal-grid snapshot — whenever the terminal has nothing to show,",
    "and `T` swaps between the two whenever both exist. A transcript",
    "shows the local time a message was written in a column left of it",
    "wherever the minute changes, and a date line wherever the day does.",
    "Line numbers are off by default here (`l` shows them).",
    "The pty keeps running off-screen; Esc snaps back to live.",
];

/// The dedicated help for the `^a v` scrollback / transcript view. Shown in the
/// bottom `scroll_pager` slot (over the stashed scrollback); `H` toggles it with
/// [`build_pager_help`] — separate-but-linked — and `Esc`/`q` restores the
/// scrollback. Leads with a short blurb on the transcript engine, then the
/// scrollback-specific keys.
pub fn build_scrollback_help(theme: &Theme) -> PagerView {
    use crate::ui::display_pad_right;

    let key_style = Style::default().fg(theme.pick).add_modifier(Modifier::BOLD);
    let desc_style = Style::default().fg(theme.status_path);
    let section_style = Style::default()
        .fg(theme.status_user)
        .add_modifier(Modifier::BOLD);
    let blurb_style = Style::default().fg(theme.status_suffix);

    let sections: &[(&str, &[(&str, &str)])] = &[
        (
            "Transcript",
            &[
                ("T", "swap source: terminal capture ⇄ agent transcript"),
                ("t", "show / hide agent tool-use & tool-result lines"),
                ("c", "show / hide the time beside each message"),
                ("r", "reload (a full-screen agent keeps appending)"),
                ("i / o", "mermaid diagram: view here / open in viewer"),
            ],
        ),
        (
            "Jump / search",
            &[
                (":N", "jump to line N"),
                ("/  ?  n  N", "search forward / backward, repeat"),
            ],
        ),
        (
            "Select / yank",
            &[
                (
                    "V",
                    "visual line mode — double-tap to arm (place, then anchor)",
                ),
                ("^v", "visual block mode"),
                ("y  Y", "yank source / visible to clipboard"),
            ],
        ),
        (
            "Display",
            &[
                ("l", "toggle line numbers"),
                ("w", "toggle whitespace markers (·, ^M, $, → tab)"),
                ("W", "toggle line wrap"),
            ],
        ),
        (
            "Navigation",
            &[
                ("j  k", "scroll a line"),
                ("^D  ^U", "half page"),
                ("^F  ^B  Space", "page"),
                ("g  G", "top / bottom"),
            ],
        ),
        (
            "Exit",
            &[
                ("q  Q  Esc", "back to the live pane"),
                ("H", "toggle the full pager-keys help"),
            ],
        ),
    ];

    let mut lines: Vec<Line<'static>> = Vec::new();
    for b in SCROLLBACK_BLURB {
        lines.push(Line::from(Span::styled((*b).to_string(), blurb_style)));
    }
    for (title, rows) in sections {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(*title, section_style)));
        for (keys, desc) in *rows {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(display_pad_right(keys, 16), key_style),
                Span::raw("  "),
                Span::styled((*desc).to_string(), desc_style),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  press H for all pager keys · Esc to return".to_string(),
        blurb_style,
    )));

    let mut view = PagerView::new_styled(SCROLLBACK_HELP_TITLE, lines);
    view.show_line_numbers = false;
    view.no_history = true;
    view.wrap = false;
    // Renders in the bottom pane region where the scrollback was.
    view.mount = Mount::LowerPane;
    view
}
