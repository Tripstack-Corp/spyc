//! Pure renderer: a [`DiffModel`] / [`CommitMeta`] → styled `ratatui` lines.
//!
//! This is the in-house replacement for piping `git diff --color=always`
//! bytes through the pager. It produces `Vec<Line<'static>>` from the
//! structured `DiffModel` (`crate::git::model`) — so search, wrap,
//! line-numbers, and visual-yank all work, and (crucially) we can lay the
//! same model out
//! either **unified** or **side-by-side**, which coloured-byte output can't.
//!
//! Two layouts over the same model:
//! * [`DiffLayout::Unified`] — git's classic one-column `+`/`-` view.
//! * [`DiffLayout::SideBySide`] — old on the left, new on the right, paired
//!   and aligned; needs a viewport width to size its columns.
//!
//! Syntax highlighting is [`crate::ui::syntax`]'s, **once per side** and from
//! the top (syntect is stateful across lines, so a multi-line string or comment
//! needs what is above it); each line gets its `+`/`-` gutter and a
//! non-destructive row-background tint overlaid (syntect sets only `fg`, so
//! language colours survive). It is slow, so a view is laid out plain first and
//! its colours follow [piece by piece](pieces), in the same rows.
//!
//! Pure: `model + &Theme → lines`, no IO, no gix, no `&mut self`. Wired into
//! the pager via the git-view session in `app/git_view_session.rs`.

use std::ops::Range;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::config::Intraline;
use crate::git::model::{CommitMeta, DiffKind, DiffModel, FileDiff, FileStatus, Hunk, NO_NEWLINE};
use crate::ui::theme::Theme;

mod intraline;
pub mod pieces;
mod split;

use pieces::{FileColours, FilePlan, Look, Side, Unit};

#[cfg(test)]
thread_local! {
    /// Diff and blame rows this thread has laid out: a test's proof of which
    /// thread did.
    pub static ROWS_LAID: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one row laid out by this thread, for a test.
#[cfg(test)]
pub fn count_row() {
    ROWS_LAID.with(|n| n.set(n.get() + 1));
}

/// Only a test counts rows.
#[cfg(not(test))]
pub const fn count_row() {}

/// How a diff is laid out in the pager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLayout {
    /// One column, git-style `+`/`-` gutter.
    Unified,
    /// Two columns: old (left) vs new (right), paired and aligned.
    SideBySide,
}

/// Every file's colours, found in full: what a whole diff is laid out from at
/// once, by the tests and the probe. A view finds them piece by piece.
pub struct DiffHighlight {
    files: Vec<std::sync::Mutex<FileColours>>,
}

impl DiffHighlight {
    /// Assemble a highlight from each file's [`highlight_file`], in
    /// `model.files` order.
    pub fn from_files(files: Vec<FileColours>) -> Self {
        Self {
            files: files.into_iter().map(std::sync::Mutex::new).collect(),
        }
    }
}

/// Syntax-highlight every file in `model`, one after another.
#[cfg(test)]
pub fn highlight_diff(model: &DiffModel) -> DiffHighlight {
    DiffHighlight::from_files(model.files.iter().map(highlight_file).collect())
}

/// Find all the colours of one file, at the default granularity.
pub fn highlight_file(file: &FileDiff) -> FileColours {
    let mut colours = FileColours::new(file, Intraline::default());
    colours.find_all(file);
    colours
}

/// Render-time knobs the app threads in from config. Bundled rather than passed
/// as loose parameters: a renderer has enough of those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOpts {
    /// `[pager] tab_width` — columns a `\t` expands to.
    pub tab_width: usize,
    /// `[diff] intraline` — granularity of the changed-region highlight.
    pub intraline: Intraline,
}

/// `[pager] tab_width`'s default, used by the test-only render helpers so the
/// existing cases don't all have to name it.
#[cfg(test)]
const TEST_TAB_WIDTH: usize = 4;

#[cfg(test)]
impl Default for DiffOpts {
    fn default() -> Self {
        Self {
            tab_width: TEST_TAB_WIDTH,
            intraline: Intraline::default(),
        }
    }
}

/// Render a whole diff to styled lines, highlighting inline. A test convenience
/// that pairs [`highlight_diff`] with [`render_diff_highlighted`] in one call;
/// production always splits the two so the highlight is computed once off-thread
/// and the layout (width/`layout`-dependent) re-runs cheaply (see
/// [`crate::app::git_view_session`]).
#[cfg(test)]
pub fn render_diff(
    model: &DiffModel,
    theme: &Theme,
    layout: DiffLayout,
    width: usize,
) -> Vec<Line<'static>> {
    render_diff_tw(model, theme, layout, width, TEST_TAB_WIDTH)
}

/// [`render_diff`] with an explicit `tab_width` — for the alignment cases where
/// tab expansion is the thing under test.
#[cfg(test)]
pub fn render_diff_tw(
    model: &DiffModel,
    theme: &Theme,
    layout: DiffLayout,
    width: usize,
    tab_width: usize,
) -> Vec<Line<'static>> {
    render_diff_opts(
        model,
        theme,
        layout,
        width,
        DiffOpts {
            tab_width,
            ..DiffOpts::default()
        },
    )
}

/// [`render_diff`] with explicit [`DiffOpts`] — for the cases where tab
/// expansion or intraline granularity is the thing under test.
#[cfg(test)]
pub fn render_diff_opts(
    model: &DiffModel,
    theme: &Theme,
    layout: DiffLayout,
    width: usize,
    opts: DiffOpts,
) -> Vec<Line<'static>> {
    render_diff_highlighted(model, &highlight_diff(model), theme, layout, width, opts)
}

/// Lay out a diff at `width`/`layout` using a precomputed [`DiffHighlight`].
/// `hl` must be `model`'s own highlight (index-aligned with
/// `model.files`); a missing entry falls back to unhighlighted text.
pub fn render_diff_highlighted(
    model: &DiffModel,
    hl: &DiffHighlight,
    theme: &Theme,
    layout: DiffLayout,
    width: usize,
    opts: DiffOpts,
) -> Vec<Line<'static>> {
    let look = Look {
        theme: theme.clone(),
        layout,
        width,
        opts,
    };
    let mut out = Vec::new();
    lay_out_diff(model, &look.theme, &mut out, |i, file, out| {
        let colours = hl.files.get(i).map(|colours| {
            let mut colours = colours
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            colours.at(opts.intraline);
            colours.find_all(file);
            colours
        });
        pieces::lay_out_file(file, colours.as_deref(), &look, || false, out)
    });
    out
}

/// Lay out `model` below what `out` holds: `each` lays out one file, by its
/// place in the diff, and stops the rest with `None`.
pub fn lay_out_diff(
    model: &DiffModel,
    theme: &Theme,
    out: &mut Vec<Line<'static>>,
    mut each: impl FnMut(usize, &FileDiff, &mut Vec<Line<'static>>) -> Option<FilePlan>,
) -> Option<Vec<FilePlan>> {
    if model.files.is_empty() {
        out.push(Line::styled("No changes.", theme.diff_meta_style()));
    }
    let mut plans = Vec::with_capacity(model.files.len());
    for (i, file) in model.files.iter().enumerate() {
        if i > 0 {
            out.push(Line::default()); // blank separator between files
        }
        plans.push(each(i, file, out)?);
    }
    if model.truncated && !model.files.is_empty() {
        out.push(Line::default());
        out.push(Line::styled(
            "… diff truncated (too large to display in full) …",
            theme.diff_meta_style(),
        ));
    }
    Some(plans)
}

/// Render `git show <rev>`: the commit-metadata header block followed by the
/// commit's diff in the chosen `layout`.
#[cfg(test)]
pub fn render_show(
    meta: &CommitMeta,
    model: &DiffModel,
    theme: &Theme,
    layout: DiffLayout,
    width: usize,
) -> Vec<Line<'static>> {
    let mut out = commit_header(meta, theme);
    out.extend(render_diff(model, theme, layout, width));
    out
}

/// The `commit / Author / Date / message` header block for `show`.
pub fn commit_header(meta: &CommitMeta, theme: &Theme) -> Vec<Line<'static>> {
    let mut out = vec![Line::styled(
        format!("commit {}", meta.id),
        theme.diff_file_style(),
    )];
    if !meta.author.is_empty() || !meta.email.is_empty() {
        out.push(Line::styled(
            format!("Author: {} <{}>", meta.author, meta.email),
            theme.diff_meta_style(),
        ));
    }
    if !meta.time.is_empty() {
        out.push(Line::styled(
            format!("Date:   {}", meta.time),
            theme.diff_meta_style(),
        ));
    }
    out.push(Line::default());
    if !meta.subject.is_empty() {
        out.push(Line::from(format!("    {}", meta.subject)));
    }
    if !meta.body.is_empty() {
        out.push(Line::default());
        for line in meta.body.lines() {
            out.push(Line::from(format!("    {line}")));
        }
    }
    out.push(Line::default());
    out
}

// ── unified layout ──────────────────────────────────────────────────────

/// The unified rows of some of a file's `units`, plain where `colours` is
/// `None`.
fn unified_rows(
    hunks: &[Hunk],
    units: &[Unit],
    colours: Option<&FileColours>,
    theme: &Theme,
    out: &mut Vec<Line<'static>>,
) {
    for unit in units {
        let (side, row) = match *unit {
            Unit::Header(h) => {
                out.push(hunk_header_line(&hunks[h as usize], theme));
                continue;
            }
            Unit::Context { new, .. } => {
                let content = side_content(hunks, new, false, None, colours, theme);
                (new, unified_row(' ', Style::default(), None, content))
            }
            Unit::Change { old, new } => {
                let is_add = old.is_none();
                let Some(side) = old.or(new) else { continue };
                let content = side_content(hunks, side, !is_add, Some(is_add), colours, theme);
                let row = unified_row(
                    if is_add { '+' } else { '-' },
                    theme.diff_gutter_style(is_add),
                    theme.diff_row_bg(is_add),
                    content,
                );
                (side, row)
            }
        };
        out.push(row);
        if side.has_no_newline(hunks) {
            out.push(Line::styled(NO_NEWLINE, theme.diff_meta_style()));
        }
    }
}

/// The styled text of `side`, a line of the old side or the new: in its syntax
/// colours, else flat ones; washed, and its changed words marked, when it was
/// added or removed (`change` is `Some(is_add)`).
fn side_content(
    hunks: &[Hunk],
    side: Side,
    is_old: bool,
    change: Option<bool>,
    colours: Option<&FileColours>,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let line = colours.and_then(|c| c.line(side, is_old));
    let content = pick(line, side.text(hunks), theme, change);
    let changed = colours.map_or(&[][..], |c| c.changed(side));
    let (wash, word) = change.map_or((None, None), |is_add| {
        let word = word_hl(changed, theme.diff_word_bg(is_add));
        (theme.diff_row_bg(is_add), word)
    });
    styled_content(content, wash, word)
}

/// One unified row: a `marker` gutter glyph (in `row_bg`) + the already-styled
/// content spans (wash + word highlight applied by [`styled_content`]).
fn unified_row(
    marker: char,
    gutter_style: Style,
    row_bg: Option<Color>,
    content: Vec<Span<'static>>,
) -> Line<'static> {
    count_row();
    let mut spans = Vec::with_capacity(content.len() + 1);
    spans.push(Span::styled(
        marker.to_string(),
        apply_bg(gutter_style, row_bg),
    ));
    spans.extend(content);
    Line::from(spans)
}

// ── shared helpers ────────────────────────────────────────────────────────

/// Shared prologue for both layouts: push the file header, then resolve the
/// hunks. The non-text kinds (binary / submodule / error) push their
/// one-line explanation and return `None`, signalling the caller to stop.
fn prepare_file<'a>(
    file: &'a FileDiff,
    theme: &Theme,
    out: &mut Vec<Line<'static>>,
) -> Option<&'a [Hunk]> {
    out.push(file_header(file, theme));
    let hunks = match &file.kind {
        DiffKind::Text(hunks) => hunks,
        DiffKind::Binary => {
            out.push(Line::styled(
                "Binary file differs.",
                theme.diff_meta_style(),
            ));
            return None;
        }
        DiffKind::Submodule { old, new } => {
            out.push(submodule_line(old, new, theme));
            return None;
        }
        DiffKind::SubmoduleConflict { ours, theirs } => {
            out.push(Line::styled(
                format!(
                    "Submodule in conflict: ours {}, theirs {}",
                    short_commit(ours),
                    short_commit(theirs)
                ),
                theme.diff_meta_style(),
            ));
            return None;
        }
        DiffKind::Error(msg) => {
            out.push(Line::styled(
                format!("diff unavailable: {msg}"),
                theme.diff_error_style(),
            ));
            return None;
        }
    };
    Some(hunks)
}

/// A line's highlighted spans, or a flat fallback span (using the +/- text
/// colour for `kind = Some(is_add)`, plain for context `None`) when it has no
/// highlighting: an unknown language, or one whose colours have yet to land.
fn pick(
    hl: Option<&Line<'static>>,
    fallback: &str,
    theme: &Theme,
    kind: Option<bool>,
) -> Vec<Span<'static>> {
    if let Some(line) = hl {
        return line.spans.clone();
    }
    let style = kind.map_or_else(Style::default, |is_add| theme.diff_text_style(is_add));
    vec![Span::styled(fallback.to_string(), style)]
}

/// Overlay a background colour onto a style (non-destructive — syntect set only
/// `fg`, so language colours survive). No-op when `bg` is `None`.
fn apply_bg(style: Style, bg: Option<Color>) -> Style {
    bg.map_or(style, |c| style.bg(c))
}

/// Style a line's content spans for display: overlay the dim `row_bg` wash on
/// every span, then (for a modified line) overlay the brighter `word` bg on each
/// changed byte range. The caller prepends the gutter / line-number prefix.
fn styled_content(
    content: Vec<Span<'static>>,
    row_bg: Option<Color>,
    word: Option<(&[Range<usize>], Color)>,
) -> Vec<Span<'static>> {
    let spans: Vec<Span<'static>> = content
        .into_iter()
        .map(|mut sp| {
            sp.style = apply_bg(sp.style, row_bg);
            sp
        })
        .collect();
    if let Some((ranges, bg)) = word {
        // Ranges are disjoint and ascending, and each overlay preserves total
        // byte length, so one linear pass handles every range in O(S + K).
        overlay_ranges_bg(spans, ranges, bg)
    } else {
        spans
    }
}

#[cfg(test)]
thread_local! {
    static OVERLAY_SPAN_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Overlay background `bg` on all disjoint ascending byte `ranges` of a styled
/// span run in one `O(spans + ranges)` pass, splitting spans at range
/// boundaries. Ranges must lie on char boundaries (they come from
/// [`intraline`], whose tokens split on chars).
fn overlay_ranges_bg(
    spans: Vec<Span<'static>>,
    ranges: &[Range<usize>],
    bg: Color,
) -> Vec<Span<'static>> {
    if ranges.is_empty() {
        return spans;
    }
    let mut out = Vec::with_capacity(spans.len() + ranges.len() * 2);
    let mut pos = 0usize;
    let mut r_idx = 0usize;
    for sp in spans {
        #[cfg(test)]
        OVERLAY_SPAN_VISITS.with(|n| n.set(n.get() + 1));
        let Span { content, style } = sp;
        let len = content.len();
        let span_start = pos;
        let span_end = pos + len;
        pos = span_end;
        while r_idx < ranges.len() && (ranges[r_idx].is_empty() || ranges[r_idx].end <= span_start)
        {
            r_idx += 1;
        }
        if r_idx >= ranges.len() || ranges[r_idx].start >= span_end {
            out.push(Span::styled(content, style));
            continue;
        }
        let text = content.as_ref();
        let mut cursor = 0usize;
        while r_idx < ranges.len() && ranges[r_idx].start < span_end {
            let r = &ranges[r_idx];
            if r.is_empty() {
                r_idx += 1;
                continue;
            }
            let lo = r.start.saturating_sub(span_start).max(cursor);
            let hi = (r.end - span_start).min(len);
            if lo > cursor {
                out.push(Span::styled(text[cursor..lo].to_string(), style));
            }
            if hi > lo {
                out.push(Span::styled(text[lo..hi].to_string(), style.bg(bg)));
                cursor = hi;
            }
            if r.end <= span_end {
                r_idx += 1;
            } else {
                break;
            }
        }
        if cursor < len {
            out.push(Span::styled(text[cursor..].to_string(), style));
        }
    }
    out
}

/// Pair a line's changed-ranges with a word-highlight colour into the `word` arg
/// `styled_content` wants — `Some` only when both are present (no ranges, or
/// `mono` dropping the colour, yields `None`).
const fn word_hl(ranges: &[Range<usize>], bg: Option<Color>) -> Option<(&[Range<usize>], Color)> {
    match bg {
        Some(c) if !ranges.is_empty() => Some((ranges, c)),
        _ => None,
    }
}

/// The path to use for syntax detection: the new path, else the old.
fn file_name(file: &FileDiff) -> &str {
    file.new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .unwrap_or("")
}

/// The `status   path` header line for one file.
fn file_header(file: &FileDiff, theme: &Theme) -> Line<'static> {
    let text = match file.status {
        FileStatus::Added => format!("{:<10} {}", "added", path_or(file.new_path.as_deref())),
        FileStatus::Deleted => format!("{:<10} {}", "deleted", path_or(file.old_path.as_deref())),
        FileStatus::Modified => format!("{:<10} {}", "modified", file_name(file)),
        FileStatus::TypeChange => format!("{:<10} {}", "typechange", file_name(file)),
        FileStatus::Renamed { similarity } => format!(
            "{:<10} {} → {} ({similarity}%)",
            "renamed",
            path_or(file.old_path.as_deref()),
            path_or(file.new_path.as_deref()),
        ),
        FileStatus::Copied { similarity } => format!(
            "{:<10} {} → {} ({similarity}%)",
            "copied",
            path_or(file.old_path.as_deref()),
            path_or(file.new_path.as_deref()),
        ),
    };
    Line::styled(text, theme.diff_file_style())
}

/// A `@@ -a,b +c,d @@` hunk header line.
fn hunk_header_line(h: &Hunk, theme: &Theme) -> Line<'static> {
    Line::styled(
        format!(
            "@@ -{},{} +{},{} @@",
            h.old_start, h.old_lines, h.new_start, h.new_lines
        ),
        theme.diff_hunk_style(),
    )
}

/// A `Submodule <old> → <new>` line (short ids; `(none)` for an empty side).
fn submodule_line(old: &str, new: &str, theme: &Theme) -> Line<'static> {
    Line::styled(
        format!("Submodule {} → {}", short_commit(old), short_commit(new)),
        theme.diff_meta_style(),
    )
}

/// A submodule's commit as a line names it; an empty one is none.
fn short_commit(hex: &str) -> String {
    if hex.is_empty() {
        "(none)".to_string()
    } else {
        hex.chars().take(7).collect()
    }
}

fn path_or(opt: Option<&str>) -> &str {
    opt.unwrap_or("?")
}

#[cfg(test)]
mod tests;
