//! The native agent strip: one template that every agent with a metrics source
//! fills. Its rows are laid out as a grid, so each column starts at the same x
//! on every row. The template owns the activity row, the health cells and all
//! styling; an agent supplies only its own usage, tools and mode cells
//! (`agy`, `claude`, `codex`). The caller supplies every source, timestamp and
//! attention state: nothing here reads a clock or collects.

use jiff::Timestamp;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use super::project_chips::ProjectAttention;
use super::{display_truncate, display_truncate_tail, display_width, theme::Theme};
use crate::agent::tail::Availability;
use crate::agent::{agy_metrics, claude_metrics, codex_metrics};
use crate::config::AgentHudMode;

mod agy;
mod claude;
mod codex;
pub mod resets;

pub use agy::{ARGON_SURFACE_USED_PCT, active_model as agy_active_model};

/// Spaces between columns.
const GAP: usize = 3;
/// Value columns are at least this wide, so a count gaining a digit rarely
/// moves the next column.
const MIN_COLUMN: usize = 12;
/// A cell with a column after it is cut to this width, so one long branch
/// can't push every other column off the strip.
const MAX_CELL: usize = 32;
/// Tool names are cut to this width in the most-called list.
const MAX_TOOL_NAME: usize = 12;
/// How many of the most-called tools the collapsed row names.
const TOP_TOOLS: usize = 3;
/// The activity dot and the space after it.
const DOT: usize = 2;
/// Repository and branch are cut tighter than [`MAX_CELL`]: a long branch name
/// still widens its column, but not enough to push the row's later fields off
/// a typical terminal.
const MAX_PLACE: usize = 28;

pub struct HudLayout {
    pub child: Rect,
    pub strip: Option<Rect>,
}

/// The strip's first row: the rule between the agent and the strip.
const RULE: u16 = 1;

/// The rows an agent keeps above a strip the user asked for.
const ASKED_KEEPS: u16 = 6;
/// The rows an agent keeps above one nobody asked for: the tallest question an
/// agent is known to ask at an ordinary width (`codex-approval-exec.txt`), so
/// the strip never cuts one off.
const UNASKED_KEEPS: u16 = 14;
/// A narrower pane gets no strip nobody asked for: the same question wraps to
/// 19 rows at 40 columns, where the strip has room for little but the model.
const UNASKED_COLS: u16 = 50;

/// The strip a tab is to have, before its pane's size is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strip {
    /// The mode the user's file or `:agent hud` names.
    Asked(AgentHudMode),
    /// The default mode, which the user named nowhere.
    Unasked,
}

impl Strip {
    pub const NONE: Self = Self::Asked(AgentHudMode::Off);
}

impl From<AgentHudMode> for Strip {
    fn from(mode: AgentHudMode) -> Self {
        Self::Asked(mode)
    }
}

/// `rect` shared between the agent and its strip. Full gives way to compact,
/// then the strip and its rule go, before the agent has fewer rows than the
/// strip is to leave it.
pub fn partition(rect: Rect, strip: impl Into<Strip>) -> HudLayout {
    let (mode, keeps) = match strip.into() {
        Strip::Asked(mode) => (mode, ASKED_KEEPS),
        Strip::Unasked if rect.width < UNASKED_COLS => (AgentHudMode::Off, 0),
        Strip::Unasked => (AgentHudMode::default(), UNASKED_KEEPS),
    };
    let fits = |rows| rect.width != 0 && rect.height >= rows + RULE + keeps;
    let rows = match mode {
        AgentHudMode::Full if fits(4) => 4 + RULE,
        AgentHudMode::Compact | AgentHudMode::Full if fits(2) => 2 + RULE,
        _ => 0,
    };
    let child = Rect {
        height: rect.height.saturating_sub(rows),
        ..rect
    };
    let strip = (rows != 0).then_some(Rect {
        y: child.y + child.height,
        height: rows,
        ..rect
    });
    HudLayout { child, strip }
}

/// Which rows a strip `partition` made shows: compact unless it has room for full.
pub const fn shown_mode(strip: Rect) -> AgentHudMode {
    if strip.height < 4 + RULE {
        AgentHudMode::Compact
    } else {
        AgentHudMode::Full
    }
}

/// The dim rule that heads the strip, so it reads as spyc's text rather than
/// more of the agent's footer.
///
/// `hint` ends it, where at least a third of the row is left to the rule.
pub fn rule(width: u16, hint: Option<&str>, theme: &Theme) -> Line<'static> {
    let width = usize::from(width);
    let hint = hint
        .map(|hint| format!(" {hint} ─"))
        .filter(|hint| display_width(hint) * 3 <= width * 2)
        .unwrap_or_default();
    let line = "─".repeat(width - display_width(&hint)) + &hint;
    let mut span = Palette::of(theme).label(&line);
    if theme.mono {
        span.style.fg = Some(Color::Reset);
    }
    Line::from(span)
}

/// The agent's own metrics, `None` until its source is available.
#[derive(Clone, Copy)]
pub enum Metrics<'a> {
    Codex(Option<&'a codex_metrics::Snapshot>),
    Claude {
        snapshot: Option<&'a claude_metrics::Snapshot>,
        /// The read began part-way through the transcript, so its totals
        /// miss what came before.
        tail_only: bool,
        reported: Reported<'a>,
    },
    Agy {
        snapshot: Option<&'a agy_metrics::Snapshot>,
        tail_only: bool,
        reported: AgyReported<'a>,
    },
}

/// What Claude Code's statusline (through `spyc --statusline`) and its status
/// hook reported: its own figures, which its transcript doesn't carry.
#[derive(Clone, Copy, Default)]
pub struct Reported<'a> {
    /// This session's share of its context window.
    pub context_percent: Option<u8>,
    /// The plan's rate-limit windows, from this tab's own report: the input
    /// names no account, and another tab can run under another one.
    pub plan: Option<&'a crate::agent::claude_statusline::Statusline>,
    /// Which credential this tab's Claude Code sends its requests with.
    pub credential: Option<crate::agent::claude_credential::Credential>,
}

/// What Antigravity's statusline (through `spyc --statusline`) reported: this
/// tab's context share, model, effort, mode and live subagents, plus the
/// newest multi-bucket quota snapshot any Antigravity tab sent.
#[derive(Clone, Copy, Default)]
pub struct AgyReported<'a> {
    pub statusline: Option<&'a crate::agent::claude_statusline::Statusline>,
    pub plan: Option<&'a crate::agent::agy_statusline::AgyStatusline>,
}

/// What the tab's status hooks have shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hooks {
    /// Events arrived.
    Reported,
    /// Defined at launch; no event yet.
    Unverified,
    /// A startup-only hook config changed after launch.
    RestartNeeded,
    /// Not present at launch.
    Absent,
}

/// What the activity row says the agent is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Working,
    Waiting,
    NeedsYou,
    Done,
    Idle,
    Suspended,
    Unknown,
}

impl Attention {
    /// Every state, so the first column can be as wide as the widest.
    const ALL: [Self; 7] = [
        Self::Working,
        Self::Waiting,
        Self::NeedsYou,
        Self::Done,
        Self::Idle,
        Self::Suspended,
        Self::Unknown,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Working => ProjectAttention::Working.words(),
            Self::Waiting => ProjectAttention::Waiting.words(),
            Self::NeedsYou => ProjectAttention::Blocked.words(),
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Suspended => "suspended",
            Self::Unknown => "status --",
        }
    }
}

/// The first column's width: the widest activity, dot included, so a change
/// of state never moves the columns after it. The headings below it are
/// narrower.
fn first_column_width() -> usize {
    Attention::ALL
        .iter()
        .map(|a| DOT + display_width(a.label()))
        .max()
        .unwrap_or(0)
}

pub struct HudView<'a> {
    pub session: Option<&'a str>,
    /// The tab's activity dot, in its own colour.
    pub dot: Option<Span<'static>>,
    pub attention: Attention,
    /// What a `waiting` or blocked agent waits on.
    pub note: Option<&'a str>,
    pub repository: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub elapsed_secs: Option<u64>,
    pub metrics: Metrics<'a>,
    pub availability: Option<Availability>,
    pub now: Option<Timestamp>,
    /// The reader's time zone, for a reset shown as clock time.
    pub local_tz: Option<&'a jiff::tz::TimeZone>,
    pub resets: crate::config::AgentHudResets,
    pub hooks: Hooks,
    pub mcp_connections: usize,
    /// Each row says what it will hold: the agent has nothing to show yet, and
    /// the user didn't ask for the strip.
    pub introduce: bool,
}

pub fn lines(
    view: &HudView<'_>,
    mode: AgentHudMode,
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if mode == AgentHudMode::Off || width == 0 {
        return Vec::new();
    }
    let p = Palette::of(theme);
    let agent = match view.metrics {
        _ if view.introduce => introduction(view.metrics, p),
        Metrics::Codex(snapshot) => codex::rows(snapshot, view, p),
        Metrics::Claude {
            snapshot,
            tail_only,
            reported,
        } => claude::rows(snapshot, tail_only, reported, view, p),
        Metrics::Agy {
            snapshot,
            tail_only,
            reported,
        } => agy::rows(snapshot, tail_only, reported, view, p),
    };
    let mut rows = vec![activity(view, p), agent.usage];
    let mut measured = Vec::new();
    if mode == AgentHudMode::Full {
        let mut mode_row = agent.mode;
        mode_row.cells.push(hooks(view.hooks, p));
        mode_row.cells.push(mcp(view.mcp_connections, p));
        mode_row.cells.extend(claude::organization(view, p));
        mode_row.cells.extend(agy::plan_tier(view, p));
        mode_row.trailer = claude::subagents(view, p)
            .or_else(|| agy::subagents(view, p))
            .or(mode_row.trailer);
        rows.push(agent.tools);
        match thinking_row(view, p) {
            // The mode row still sizes the columns, so none moves as the
            // thinking row comes and goes.
            Some(thinking) => {
                rows.push(thinking);
                measured.push(mode_row);
            }
            None => rows.push(mode_row),
        }
    } else if let Some(field) =
        claude::running_subagents(view, p).or_else(|| agy::running_subagents(view, p))
    {
        rows[1].trailer = Some(Trailer::Field(field));
    }
    // The rows below hang from the dot, each heading under the activity label.
    for row in rows[1..].iter_mut().chain(&mut measured) {
        if let Some(first) = row.cells.first_mut() {
            first.0.splice(0..0, [p.label("│"), Span::raw(" ")]);
        }
    }
    let mut lines = grid(rows, measured, usize::from(width), first_column_width());
    if theme.mono {
        // Shape and weight carry the meaning; no span keeps a colour.
        for span in lines.iter_mut().flat_map(|line| line.spans.iter_mut()) {
            span.style.fg = Some(Color::Reset);
        }
    }
    lines
}

/// An agent's rows, below the shared activity row.
struct AgentRows {
    usage: Row,
    tools: Row,
    /// The template appends the health cells.
    mode: Row,
}

/// The rows of an agent with nothing to show yet, each saying what it will.
fn introduction(metrics: Metrics<'_>, p: Palette) -> AgentRows {
    let row = |heading: &str, says: &str| Row {
        cells: vec![Field(vec![p.heading(heading)])],
        trailer: Some(Trailer::Field(Field(vec![p.label(says)]))),
    };
    let usage = |says| row("context", says);
    let (usage, tools, mode) = match metrics {
        Metrics::Codex(_) => (
            usage("once it answers: tokens by request, turn and thread, and plan limits"),
            row("recent", "the tools it called last and what failed"),
            row("mode", "what it may do unasked"),
        ),
        Metrics::Claude { .. } | Metrics::Agy { .. } => (
            usage("once it answers: tokens in use, cache hits and plan limits"),
            row("tools", "calls made, failures and what runs now"),
            row("agents", "subagents and background work"),
        ),
    };
    AgentRows { usage, tools, mode }
}

#[derive(Default)]
struct Row {
    cells: Vec<Field>,
    /// Placed after the last cell and outside the grid, so it widens no column.
    trailer: Option<Trailer>,
}

/// What follows a row's cells, and how it is cut to the room left.
enum Trailer {
    /// Cut from the right.
    Field(Field),
    /// Cut from the left, keeping the end in view.
    Tail(Field),
    /// As many items as fit, in order and at most `most`, `separator` between
    /// them, then `+N more` in `more`'s style for the rest.
    List {
        items: Vec<Field>,
        most: usize,
        separator: Field,
        more: Style,
    },
}

impl Row {
    const fn new(cells: Vec<Field>) -> Self {
        Self {
            cells,
            trailer: None,
        }
    }
}

/// Styled spans the grid places but never splits.
#[derive(Clone, Default)]
struct Field(Vec<Span<'static>>);

impl Field {
    fn width(&self) -> usize {
        self.0.iter().map(|span| display_width(&span.content)).sum()
    }

    /// At most `max` columns wide, ending in `…` when cut.
    fn clip(self, max: usize) -> Self {
        if self.width() <= max {
            return self;
        }
        let mut room = max.saturating_sub(1);
        let mut spans = Vec::new();
        let mut last = Style::default();
        for span in self.0 {
            if room == 0 {
                break;
            }
            let kept = display_truncate(&span.content, room).to_owned();
            room -= display_width(&kept);
            last = span.style;
            spans.push(Span::styled(kept, span.style));
        }
        if max > 0 {
            spans.push(Span::styled("…", last));
        }
        Self(spans)
    }

    /// At most `max` columns wide, starting with `…` when cut, so the end
    /// stays in view.
    fn clip_tail(self, max: usize) -> Self {
        if self.width() <= max {
            return self;
        }
        let mut room = max.saturating_sub(1);
        let mut spans = Vec::new();
        let mut first = Style::default();
        for span in self.0.into_iter().rev() {
            if room == 0 {
                break;
            }
            let kept = display_truncate_tail(&span.content, room).to_owned();
            let cut = kept.len() < span.content.len();
            room -= display_width(&kept);
            first = span.style;
            spans.push(Span::styled(kept, span.style));
            // A wide character that didn't fit leaves room no earlier span
            // may use without skipping it.
            if cut {
                break;
            }
        }
        if let Some(cut) = spans.last_mut() {
            cut.content = cut.content.trim_start().to_owned().into();
        }
        if max > 0 {
            spans.push(Span::styled("…", first));
        }
        spans.reverse();
        Self(spans)
    }
}

/// Lays `rows` out so column `j` starts at the same x on every row. A cell
/// past the right edge is dropped, never wrapped, except in the first two
/// columns: the activity and the session have first claim on the width, so
/// they are cut instead. The first column is at least `first` wide. The
/// `measured` rows size the columns without being drawn.
fn grid(rows: Vec<Row>, measured: Vec<Row>, width: usize, first: usize) -> Vec<Line<'static>> {
    let columns = rows
        .iter()
        .chain(&measured)
        .map(|row| row.cells.len())
        .max()
        .unwrap_or(0);
    // The last column moves nothing, so only the width of the strip cuts it.
    let clip = |row: Row| Row {
        cells: row
            .cells
            .into_iter()
            .enumerate()
            .map(|(j, c)| if j + 1 < columns { c.clip(MAX_CELL) } else { c })
            .collect(),
        trailer: row.trailer,
    };
    let rows: Vec<Row> = rows.into_iter().map(clip).collect();
    let measured: Vec<Row> = measured.into_iter().map(clip).collect();
    let mut starts = Vec::with_capacity(columns);
    let mut x = 0;
    for j in 0..columns {
        starts.push(x);
        let widest = rows
            .iter()
            .chain(&measured)
            .filter_map(|row| row.cells.get(j))
            .map(Field::width)
            .max()
            .unwrap_or(0);
        let floor = if j == 0 { first } else { MIN_COLUMN };
        x += widest.max(floor) + GAP;
    }
    rows.into_iter()
        .map(|row| place(row, &starts, width))
        .collect()
}

fn place(row: Row, starts: &[usize], width: usize) -> Line<'static> {
    let mut spans = Vec::new();
    let mut x = 0;
    for (j, cell) in row.cells.into_iter().enumerate() {
        let start = starts[j];
        if start >= width {
            break;
        }
        let room = width - start;
        let cell = if cell.width() <= room {
            cell
        } else if j < 2 {
            cell.clip(room)
        } else {
            break;
        };
        pad(&mut spans, start - x);
        x = start + cell.width();
        spans.extend(cell.0);
    }
    if let Some(trailer) = row.trailer {
        let start = if x == 0 {
            0
        } else {
            (x + GAP).max(starts.get(1).copied().unwrap_or(0))
        };
        if start < width {
            let room = width - start;
            let field = match trailer {
                Trailer::Field(field) => field.clip(room),
                Trailer::Tail(field) => field.clip_tail(room),
                Trailer::List {
                    items,
                    most,
                    separator,
                    more,
                } => fit_list(&items, most, &separator, more, room),
            };
            pad(&mut spans, start - x);
            spans.extend(field.0);
        }
    }
    Line::from(spans)
}

/// The most of `items`, at most `most`, that fit in `room`, joined by
/// `separator`, then `+N more` for the rest; cut if even that doesn't fit.
fn fit_list(items: &[Field], most: usize, separator: &Field, more: Style, room: usize) -> Field {
    let joined = |shown: &[Field], rest: usize| {
        let mut spans: Vec<Span<'static>> = Vec::new();
        for item in shown {
            if !spans.is_empty() {
                spans.extend(separator.0.iter().cloned());
            }
            spans.extend(item.0.iter().cloned());
        }
        if rest > 0 {
            if !spans.is_empty() {
                spans.extend(separator.0.iter().cloned());
            }
            spans.push(Span::styled(format!("+{rest} more"), more));
        }
        Field(spans)
    };
    for shown in (1..=items.len().min(most)).rev() {
        let field = joined(&items[..shown], items.len() - shown);
        if field.width() <= room {
            return field;
        }
    }
    joined(&[], items.len()).clip(room)
}

fn pad(spans: &mut Vec<Span<'static>>, n: usize) {
    if n > 0 {
        spans.push(Span::raw(" ".repeat(n)));
    }
}

/// The strip's colours, from the theme. Monochrome keeps only the weights.
#[derive(Clone, Copy)]
struct Palette {
    mono: bool,
    label: Color,
    value: Color,
    session: Color,
    repository: Color,
    branch: Color,
    good: Color,
    bad: Color,
    warn: Color,
    active: Color,
}

impl Palette {
    const fn of(theme: &Theme) -> Self {
        Self {
            mono: theme.mono,
            label: theme.status_suffix,
            value: theme.status_path,
            session: theme.status_user,
            repository: theme.dir,
            branch: theme.diff_add_fg,
            good: theme.diff_add_fg,
            bad: theme.diff_del_fg,
            warn: theme.prompt_prefix,
            active: theme.prompt_prefix,
        }
    }

    /// A row's heading, in the first column: bright and bold, so it reads
    /// apart from the dim names and placeholders beside it.
    fn heading(self, text: &str) -> Span<'static> {
        Span::styled(
            safe_label(text),
            Style::default().fg(self.value).add_modifier(Modifier::BOLD),
        )
    }

    /// A field's name, or a value that is only a placeholder.
    fn label(self, text: &str) -> Span<'static> {
        let style = Style::default().fg(self.label);
        let style = if self.mono {
            style.add_modifier(Modifier::DIM)
        } else {
            style
        };
        Span::styled(safe_label(text), style)
    }

    fn value(self, text: &str) -> Span<'static> {
        Span::styled(safe_label(text), Style::default().fg(self.value))
    }

    fn strong(self, text: &str) -> Span<'static> {
        Span::styled(
            safe_label(text),
            Style::default().fg(self.value).add_modifier(Modifier::BOLD),
        )
    }

    /// A share of a limit, coloured by how close it is: green, then amber from
    /// half, then red from four fifths.
    fn meter(self, percent: u8) -> Span<'static> {
        let color = match percent {
            0..50 => self.good,
            50..80 => self.warn,
            _ => self.bad,
        };
        self.tint(&format!("{percent}%"), color)
    }

    fn tint(self, text: &str, color: Color) -> Span<'static> {
        Span::styled(safe_label(text), Style::default().fg(color))
    }

    /// `name value`, the name dimmed.
    fn pair(self, name: &str, value: Span<'static>) -> Field {
        Field(vec![self.label(name), Span::raw(" "), value])
    }

    /// Why an agent has no metrics, in place of its usage cells.
    fn unavailable(self, availability: Option<Availability>, file: &str) -> Row {
        let reason = match availability {
            None | Some(Availability::Available) => self.label("awaiting metrics"),
            Some(other) => self.tint(&source_label(other, file), self.warn),
        };
        Row::new(vec![
            Field(vec![self.heading("context")]),
            Field(vec![reason]),
        ])
    }
}

/// A stale sample is dimmed, not labelled: an idle session's last report is
/// still its last report.
fn dim_if(mut cell: Field, stale: bool) -> Field {
    if stale {
        for span in &mut cell.0 {
            span.style = span.style.add_modifier(Modifier::DIM);
        }
    }
    cell
}

fn activity(view: &HudView<'_>, p: Palette) -> Row {
    let colour = view.dot.as_ref().and_then(|dot| dot.style.fg);
    let mut first = Vec::new();
    if let Some(dot) = &view.dot {
        first.push(dot.clone());
        first.push(Span::raw(" "));
    } else {
        first.push(Span::raw(" ".repeat(DOT)));
    }
    first.push(Span::styled(
        view.attention.label(),
        Style::default()
            .fg(colour.unwrap_or(p.value))
            .add_modifier(Modifier::BOLD),
    ));
    let session = view.session.map_or_else(
        || p.label("--"),
        |id| p.tint(display_truncate_tail(id, 8), p.session),
    );
    let place = view.repository.map_or_else(
        || Field(vec![p.label("--")]),
        |repository| {
            let mut spans = vec![p.tint(repository, p.repository)];
            if let Some(branch) = view.branch {
                spans.push(p.label(" ⎇ "));
                spans.push(p.tint(branch, p.branch));
            }
            Field(spans).clip(MAX_PLACE)
        },
    );
    let elapsed = view
        .elapsed_secs
        .map_or_else(|| p.label("--"), |secs| p.label(&elapsed_label(secs)));
    Row {
        cells: vec![
            Field(first),
            Field(vec![session]),
            model(view, p),
            place,
            Field(vec![elapsed]),
        ],
        trailer: view.note.map(|note| {
            Trailer::Field(Field(vec![Span::styled(
                safe_label(note),
                Style::default().fg(colour.unwrap_or(p.value)),
            )]))
        }),
    }
}

/// A `working` Antigravity (`agy`) agent's latest reasoning line, which stands
/// in for the mode row and runs to the right edge.
fn thinking_row(view: &HudView<'_>, p: Palette) -> Option<Row> {
    if view.attention != Attention::Working {
        return None;
    }
    let Metrics::Agy { snapshot, .. } = view.metrics else {
        return None;
    };
    let text = snapshot
        .and_then(|s| s.reasoning.as_ref())
        .map(|r| r.value.as_str())
        .filter(|text| !text.is_empty())?;
    Some(Row {
        cells: vec![Field(vec![p.heading("thinking")])],
        trailer: Some(Trailer::Tail(Field(vec![p.value(text)]))),
    })
}

/// The model and effort, from either agent's latest mode report.
fn model(view: &HudView<'_>, p: Palette) -> Field {
    if let Metrics::Agy {
        snapshot, reported, ..
    } = view.metrics
        && let Some(active) = agy::active_model(snapshot, reported)
    {
        let prefix = match active.role {
            Some(role) => format!("Orch \u{2192} {} ", role.short()),
            None => "Orch \u{2192} ".to_owned(),
        };
        return Field(vec![p.label(&prefix), p.strong(&active.compact)]);
    }
    let reported: Option<(Option<&str>, Option<&str>, bool)> = match view.metrics {
        Metrics::Codex(snapshot) => snapshot.and_then(|s| s.mode.as_ref()).map(|m| {
            (
                m.value.model.as_deref(),
                m.value.effort.as_deref(),
                view.now.is_some_and(|now| m.is_stale_at(now, STALE)),
            )
        }),
        Metrics::Claude { snapshot, .. } => snapshot.and_then(|s| s.mode.as_ref()).map(|m| {
            (
                m.value.model.as_deref(),
                m.value.effort.as_deref(),
                view.now.is_some_and(|now| m.is_stale_at(now, STALE)),
            )
        }),
        Metrics::Agy {
            snapshot, reported, ..
        } => reported
            .statusline
            .and_then(|r| r.agy.as_ref())
            .filter(|a| a.model.is_some())
            .map(|a| (a.model.as_deref(), a.effort.as_deref(), false))
            .or_else(|| {
                snapshot.and_then(|s| s.mode.as_ref()).map(|m| {
                    (
                        m.value.model.as_deref(),
                        None,
                        view.now.is_some_and(|now| m.is_stale_at(now, STALE)),
                    )
                })
            }),
    };
    let Some((model, effort, stale)) = reported else {
        return Field(vec![p.label("model --")]);
    };
    let mut spans = vec![model.map_or_else(
        || p.label("model --"),
        |model| p.strong(model.trim_prefix("claude-")),
    )];
    if let Some(effort) = effort
        && !model.is_some_and(|m| model_includes_effort(m, effort))
    {
        spans.push(Span::raw(" "));
        spans.push(p.label(effort));
    }
    dim_if(Field(spans), stale)
}

/// True when `model` already ends with `(<effort>)` case-insensitively, as
/// Antigravity's `Gemini 4 Neon (High)` does alongside `model.effort = "high"`.
fn model_includes_effort(model: &str, effort: &str) -> bool {
    let Some(inner) = model.trim_end().strip_suffix(')') else {
        return false;
    };
    let Some((_, tail)) = inner.rsplit_once('(') else {
        return false;
    };
    tail.trim().eq_ignore_ascii_case(effort.trim())
}

const STALE: i64 = crate::config::HUD_STALE_AFTER_SECS;

fn hooks(hooks: Hooks, p: Palette) -> Field {
    p.pair(
        "hooks",
        match hooks {
            Hooks::Reported => p.tint("✓", p.good),
            Hooks::Unverified => p.tint("unverified", p.warn),
            Hooks::RestartNeeded => p.tint("restart", p.warn),
            Hooks::Absent => p.label("off"),
        },
    )
}

fn mcp(connections: usize, p: Palette) -> Field {
    p.pair(
        "mcp",
        match connections {
            0 => p.label("--"),
            1 => p.tint("✓", p.good),
            n => p.tint(&format!("✓{n}"), p.good),
        },
    )
}

/// One tool's calls and failures.
struct Tally {
    name: String,
    calls: u32,
    failed: u32,
}

/// The tools row, collapsed: every call, every failure, what is running and
/// the most called. The dump lists every tool. `running` is `None` for an
/// agent whose records can't show a call still running.
fn tools_row(label: &str, tallies: &[Tally], running: Option<&[String]>, p: Palette) -> Row {
    let calls: u32 = tallies.iter().map(|t| t.calls).sum();
    let failed: u32 = tallies.iter().map(|t| t.failed).sum();
    let mut cells = vec![
        Field(vec![p.heading(label)]),
        Field(vec![p.strong(&calls.to_string()), p.label(" calls")]),
        if failed == 0 {
            Field(vec![p.label("0 failed")])
        } else {
            Field(vec![
                p.tint(&format!("✗ {failed}"), p.bad),
                p.label(" failed"),
            ])
        },
    ];
    if let Some(running) = running {
        cells.push(match running {
            [] => Field(vec![p.label("◌ none")]),
            [first, rest @ ..] => {
                let mut spans = vec![p.tint("◐ ", p.active), p.value(first)];
                if !rest.is_empty() {
                    spans.push(p.label(&format!(" +{}", rest.len())));
                }
                Field(spans)
            }
        });
    }
    let mut top = Vec::new();
    for (i, tally) in tallies.iter().take(TOP_TOOLS).enumerate() {
        if i > 0 {
            top.push(p.label(" · "));
        }
        if tally.failed == 0 {
            top.push(p.tint("✓ ", p.good));
        }
        top.extend(Field(vec![p.value(&tally.name)]).clip(MAX_TOOL_NAME).0);
        top.push(Span::raw(" "));
        top.push(p.strong(&tally.calls.to_string()));
        if tally.failed > 0 {
            top.push(Span::raw(" "));
            top.push(p.tint(&format!("✗{}", tally.failed), p.bad));
        }
    }
    if !top.is_empty() {
        cells.push(Field(top));
    }
    Row::new(cells)
}

fn elapsed_label(secs: u64) -> String {
    let minutes = secs / 60;
    if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h{:02}m", minutes / 60, minutes % 60)
    }
}

fn short_count(n: u64) -> String {
    for (scale, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")] {
        if n >= scale {
            return format!("{}.{}{suffix}", n / scale, n % scale / (scale / 10));
        }
    }
    n.to_string()
}

/// Why the metrics are unknown. `file` names the agent's session file.
fn source_label(source: Availability, file: &str) -> String {
    match source {
        Availability::Available => "available".to_owned(),
        Availability::Missing => format!("{file} missing"),
        Availability::Unreadable => format!("{file} unreadable"),
        Availability::IdentityMismatch => "identity mismatch".to_owned(),
        Availability::InvalidHeader => format!("invalid {file} header"),
        Availability::WatchFailed => "watch unavailable".to_owned(),
    }
}

/// Paths and labels can contain control and format characters: each is
/// escaped by the one cleaner, so none emits a terminal command or reorders
/// the row. The HUD bounds its cells itself, so nothing is cut here.
pub fn safe_label(text: &str) -> String {
    spyc_jar::clean::seen(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::claude_metrics::{self as claude, ToolCount};
    use crate::agent::codex_metrics::{Sample, Snapshot, Source, Tokens};

    /// #1868: a HUD label or note shows a bidi override escaped.
    #[test]
    fn a_label_shows_its_format_characters_escaped() {
        assert_eq!(safe_label("a\u{202e}b\u{2066}c"), r"a\u{202e}b\u{2066}c");
    }

    fn codex_view(snapshot: Option<&Snapshot>) -> HudView<'_> {
        HudView {
            session: Some("01a133b2-dc16-74c8-af3c-111111111111"),
            dot: None,
            attention: Attention::Idle,
            note: None,
            repository: Some("spyc"),
            branch: Some("main"),
            elapsed_secs: None,
            metrics: Metrics::Codex(snapshot),
            availability: snapshot.map(|_| Availability::Available),
            now: None,
            local_tz: None,
            resets: crate::config::AgentHudResets::Clock,
            hooks: Hooks::Unverified,
            mcp_connections: 0,
            introduce: false,
        }
    }

    /// A list trailer names as many items as fit the room, at most its most,
    /// and counts the rest; cut, the count alone still says how many.
    #[test]
    fn a_list_trailer_names_what_fits_and_counts_the_rest() {
        let item = |name: &str| Field(vec![Span::raw(name.to_owned())]);
        let items = [item("aaaa"), item("bbbb"), item("cccc")];
        let separator = item(" | ");
        let fit = |most: usize, room: usize| -> String {
            fit_list(&items, most, &separator, Style::default(), room)
                .0
                .iter()
                .map(|span| span.content.to_string())
                .collect()
        };
        assert_eq!(fit(3, 100), "aaaa | bbbb | cccc");
        assert_eq!(fit(2, 100), "aaaa | bbbb | +1 more");
        assert_eq!(fit(3, 17), "aaaa | +2 more");
        assert_eq!(fit(3, 13), "+3 more");
        assert_eq!(fit(3, 4), "+3 …");
    }

    fn text(lines: &[Line<'_>]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    /// Where `needle` starts on `line`, in display columns.
    fn x_of(line: &str, needle: &str) -> Option<usize> {
        line.find(needle).map(|i| display_width(&line[..i]))
    }

    fn claude_session(branch: &'static str) -> (claude::Snapshot, &'static str) {
        let at = Timestamp::from_second(1_791_892_800).unwrap();
        let count = |name: &str, calls, failed| ToolCount {
            name: name.into(),
            calls,
            failed,
        };
        let snapshot = claude::Snapshot {
            context_tokens: Some(claude::Sample { at, value: 336_600 }),
            totals: claude::Usage {
                input: 1_000,
                cache_write: 2_400_000,
                cache_read: 118_500_000,
                output: 370_200,
            },
            mode: Some(claude::Sample {
                at,
                value: claude::Mode {
                    model: Some("claude-opus-5-5".into()),
                    effort: Some("xhigh".into()),
                    permission_mode: None,
                    code_mode: None,
                },
            }),
            tool_counts: vec![
                count("Read", 141, 0),
                count("mcp__spyc__get_spyc_context", 19, 0),
                count("Edit", 9, 1),
                count("Grep", 6, 0),
            ],
            tools: vec![claude::Tool {
                name: Some("Edit".into()),
                status: claude::ToolStatus::Started,
                at,
                background: false,
                in_script: false,
            }],
            subagent_calls: 7,
            background_calls: 5,
            tools_complete: true,
            ..claude::Snapshot::default()
        };
        (snapshot, branch)
    }

    fn claude_view<'a>(snapshot: &'a claude::Snapshot, branch: &'a str) -> HudView<'a> {
        HudView {
            session: Some("537fb604-0a1b-478f-be17-3c76df17b585"),
            dot: Some(Span::raw("●")),
            attention: Attention::Working,
            note: None,
            repository: Some("spyc"),
            branch: Some(branch),
            elapsed_secs: Some(32 * 60),
            metrics: Metrics::Claude {
                snapshot: Some(snapshot),
                tail_only: false,
                reported: Reported::default(),
            },
            availability: Some(Availability::Available),
            now: None,
            local_tz: None,
            resets: crate::config::AgentHudResets::Clock,
            hooks: Hooks::Reported,
            mcp_connections: 1,
            introduce: false,
        }
    }

    /// The point of the layout: a column starts at the same x on every row
    /// that reaches it, whatever the cells hold and however wide the strip is.
    #[test]
    fn every_column_starts_at_the_same_x_on_every_row() {
        let columns: [&[&str]; 4] = [
            &["●", "df17b585", "opus-5-5", "spyc", "32m"],
            &["│ context", "336.6k", "out ", "hit ", "compacted "],
            &["│ tools", "175", "✗", "◐", "✓ Read 141"],
            &["│ agents", "7", "background", "hooks", "mcp"],
        ];
        for branch in ["main", "feat/a-branch-name-much-longer-than-any-column"] {
            let (snapshot, branch) = claude_session(branch);
            let view = claude_view(&snapshot, branch);
            for width in 20..=200 {
                let rows = text(&lines(&view, AgentHudMode::Full, width, &Theme::default()));
                for row in &rows {
                    assert!(display_width(row) <= usize::from(width), "{row:?}");
                }
                for j in 0..5 {
                    let starts: Vec<usize> = rows
                        .iter()
                        .zip(columns)
                        .filter_map(|(row, cells)| x_of(row, cells.get(j)?))
                        .collect();
                    assert!(
                        starts.windows(2).all(|pair| pair[0] == pair[1]),
                        "column {j} at width {width}: {starts:?}\n{}",
                        rows.join("\n")
                    );
                }
            }
        }
    }

    /// The organization the session is logged into ends the full strip's
    /// `agents` row, after the health cells, cut like any other cell; a strip
    /// without one, or a compact one, has no `org`.
    #[test]
    fn the_logged_in_organization_ends_the_agents_row() {
        let draw = |snapshot: &claude::Snapshot, mode| {
            text(&lines(
                &claude_view(snapshot, "main"),
                mode,
                160,
                &Theme::default(),
            ))
        };
        let (mut snapshot, _) = claude_session("main");
        let rows = draw(&snapshot, AgentHudMode::Full);
        assert!(!rows[3].contains("org "), "{rows:?}");

        snapshot.organization = Some("Acme Corp".into());
        let rows = draw(&snapshot, AgentHudMode::Full);
        assert!(rows[3].trim_end().ends_with("org Acme Corp"), "{rows:?}");
        assert!(x_of(&rows[3], "mcp") < x_of(&rows[3], "org"), "{rows:?}");
        let compact = draw(&snapshot, AgentHudMode::Compact);
        assert!(
            compact.iter().all(|row| !row.contains("org ")),
            "{compact:?}"
        );

        snapshot.organization = Some("An organization named at unusual length".into());
        let rows = draw(&snapshot, AgentHudMode::Full);
        let org = &rows[3][rows[3].find("org ").unwrap()..];
        assert!(org.trim_end().ends_with('…'), "{rows:?}");
        assert_eq!(display_width(org.trim_end()), MAX_CELL, "{rows:?}");
    }

    /// A personal login's organization is named after its address, which has no
    /// place on a screen others may see.
    #[test]
    fn an_organization_named_after_an_address_is_left_out() {
        let (mut snapshot, _) = claude_session("main");
        for name in ["sam@example.com's Organization", "sam@example.com"] {
            snapshot.organization = Some(name.into());
            for width in [50, 80, 120, 200] {
                let view = claude_view(&snapshot, "main");
                let rows = text(&lines(&view, AgentHudMode::Full, width, &Theme::default()));
                assert!(
                    rows.iter().all(|r| !r.contains('@') && !r.contains("org ")),
                    "{rows:?}"
                );
            }
        }
    }

    /// Once the status hook says another credential is in use, the cell names
    /// it in place of the saved login's organization, which isn't the one
    /// billed. Before any report, the login is assumed.
    #[test]
    fn another_credential_takes_the_organizations_place() {
        use crate::agent::claude_credential::Credential;
        let (mut snapshot, _) = claude_session("main");
        snapshot.organization = Some("Acme Corp".into());
        let draw = |credential| {
            let mut view = claude_view(&snapshot, "main");
            view.metrics = Metrics::Claude {
                snapshot: Some(&snapshot),
                tail_only: false,
                reported: Reported {
                    credential,
                    ..Reported::default()
                },
            };
            let rows = text(&lines(&view, AgentHudMode::Full, 160, &Theme::default()));
            rows[3].trim_end().to_owned()
        };
        assert!(draw(Some(Credential::Login)).ends_with("org Acme Corp"));
        assert!(draw(None).ends_with("org Acme Corp"));
        for (credential, cell) in [
            (Credential::ApiKey, "auth api key"),
            (Credential::Bedrock, "auth bedrock"),
            (Credential::OauthToken, "auth oauth token"),
            (Credential::Unknown, "auth unknown"),
        ] {
            let row = draw(Some(credential));
            assert!(row.ends_with(cell), "{row:?}");
            assert!(!row.contains("Acme"), "{row:?}");
        }
    }

    /// The repository and branch field is capped tighter than most cells, so an
    /// unusually long branch name can only push the columns after it so far.
    #[test]
    fn a_long_branch_name_only_widens_its_column_up_to_max_place() {
        let (snapshot, _) = claude_session("main");
        // The field's own rendered width: from where "spyc" starts to where the
        // next column's "32m" starts, less the gap between them.
        let place_width = |branch: &str| {
            let view = claude_view(&snapshot, branch);
            let rows = text(&lines(&view, AgentHudMode::Full, 200, &Theme::default()));
            let start = x_of(&rows[0], "spyc").unwrap();
            let next = x_of(&rows[0], "32m").unwrap();
            next - start - GAP
        };
        assert_eq!(
            place_width("main"),
            display_width("spyc ⎇ main").max(MIN_COLUMN)
        );
        for branch in [
            "a-branch-name-well-past-the-cap-on-this-field",
            &"x".repeat(200),
        ] {
            assert_eq!(
                place_width(branch),
                MAX_PLACE,
                "branch {branch:?} should be cut to exactly the {MAX_PLACE}-column cap"
            );
        }
    }

    #[test]
    fn a_cell_past_the_edge_is_dropped_whole_and_the_first_two_are_cut() {
        let (snapshot, branch) = claude_session("main");
        let view = claude_view(&snapshot, branch);
        let wide = text(&lines(&view, AgentHudMode::Full, 200, &Theme::default()));
        let edge = x_of(&wide[1], "hit ").unwrap() + 3;
        let narrow = text(&lines(
            &view,
            AgentHudMode::Full,
            edge as u16,
            &Theme::default(),
        ));
        assert!(
            narrow[1].trim_end().ends_with("out 370.2k"),
            "a partial cell is never drawn: {narrow:?}"
        );
        let last = text(&lines(&view, AgentHudMode::Full, 200, &Theme::default()));
        assert!(
            last[2].ends_with("✓ Read 141 · ✓ spyc:get_sp… 19 · Edit 9 ✗1"),
            "the last column is cut only by the strip: {last:?}"
        );
        let tight = text(&lines(&view, AgentHudMode::Compact, 16, &Theme::default()));
        assert!(tight[0].starts_with("● working"));
        assert!(
            tight[0].ends_with('…'),
            "the session is cut, not dropped: {tight:?}"
        );
    }

    #[test]
    fn the_waiting_note_trails_the_activity_row_without_moving_a_column() {
        let (snapshot, branch) = claude_session("main");
        let mut view = claude_view(&snapshot, branch);
        let before = text(&lines(&view, AgentHudMode::Full, 200, &Theme::default()));
        view.attention = Attention::Waiting;
        view.note = Some("CI on #641, the long way round");
        let after = text(&lines(&view, AgentHudMode::Full, 200, &Theme::default()));
        assert!(
            after[0].ends_with("32m   CI on #641, the long way round"),
            "the note follows the row's last cell, not a column: {after:?}"
        );
        assert_eq!(before[1..], after[1..]);
    }

    #[test]
    fn monochrome_keeps_the_weights_and_drops_every_colour() {
        let (snapshot, branch) = claude_session("main");
        let view = claude_view(&snapshot, branch);
        let mono = Theme {
            mono: true,
            ..Theme::default()
        };
        let lines = lines(&view, AgentHudMode::Full, 160, &mono);
        let spans: Vec<&Span<'_>> = lines.iter().flat_map(|l| &l.spans).collect();
        assert!(spans.iter().all(|s| s.style.fg == Some(Color::Reset)));
        let style = |text: &str| spans.iter().find(|s| s.content == text).unwrap().style;
        assert!(style("working").add_modifier.contains(Modifier::BOLD));
        assert!(style("context").add_modifier.contains(Modifier::BOLD));
        assert!(!style("context").add_modifier.contains(Modifier::DIM));
        assert!(style("compacted").add_modifier.contains(Modifier::DIM));
        assert!(style("336.6k").add_modifier.contains(Modifier::BOLD));
    }

    /// A change of state never moves a column: the first is as wide as the
    /// widest activity it can show.
    #[test]
    fn every_activity_leaves_the_columns_where_they_were() {
        let (snapshot, branch) = claude_session("main");
        let mut view = claude_view(&snapshot, branch);
        let session_x = |view: &HudView<'_>| {
            let rows = text(&lines(view, AgentHudMode::Full, 200, &Theme::default()));
            (x_of(&rows[0], "df17b585"), x_of(&rows[1], "336.6k"))
        };
        let expected = session_x(&view);
        for attention in Attention::ALL {
            for dot in [Some(Span::raw("●")), None] {
                view.attention = attention;
                view.dot = dot;
                assert_eq!(session_x(&view), expected, "{attention:?}");
            }
        }
    }

    /// Every heading starts where the activity label does, under a dim bar
    /// that continues the dot's column, in every state and whether or not a
    /// dot is shown: a suspended tab has none.
    #[test]
    fn the_headings_line_up_with_the_activity_label_under_a_dim_bar() {
        let (snapshot, branch) = claude_session("main");
        let mut view = claude_view(&snapshot, branch);
        let theme = Theme::default();
        for attention in Attention::ALL {
            for dot in [Some(Span::raw("●")), None] {
                view.attention = attention;
                view.dot = dot;
                for mode in [AgentHudMode::Compact, AgentHudMode::Full] {
                    let rendered = lines(&view, mode, 200, &theme);
                    let rows = text(&rendered);
                    let label = x_of(&rows[0], attention.label());
                    for (row, heading) in rows[1..].iter().zip(["context", "tools", "agents"]) {
                        assert_eq!(
                            x_of(row, heading),
                            label,
                            "{attention:?} {mode:?}:\n{}",
                            rows.join("\n")
                        );
                    }
                    for line in &rendered[1..] {
                        let bar = &line.spans[0];
                        assert_eq!(bar.content, "│", "{line}");
                        assert_eq!(bar.style.fg, Some(theme.status_suffix), "dim: {line}");
                    }
                }
            }
        }
    }

    /// Row headings read apart from the field names and placeholders beside
    /// them: bright and bold, where those are dim and plain.
    #[test]
    fn headings_stand_apart_from_the_names_beside_them() {
        let (snapshot, branch) = claude_session("main");
        let view = claude_view(&snapshot, branch);
        let theme = Theme::default();
        let lines = lines(&view, AgentHudMode::Full, 200, &theme);
        let spans: Vec<&Span<'_>> = lines.iter().flat_map(|l| &l.spans).collect();
        let style = |text: &str| spans.iter().find(|s| s.content == text).unwrap().style;
        for heading in ["context", "tools", "agents"] {
            let style = style(heading);
            assert_eq!(style.fg, Some(theme.status_path), "{heading}");
            assert!(style.add_modifier.contains(Modifier::BOLD), "{heading}");
        }
        for name in ["compacted", "background"] {
            let style = style(name);
            assert_eq!(style.fg, Some(theme.status_suffix), "{name}");
            assert!(!style.add_modifier.contains(Modifier::BOLD), "{name}");
        }
    }

    #[test]
    fn health_is_a_tick_when_it_works_and_a_word_when_it_does_not() {
        let (snapshot, branch) = claude_session("main");
        let mut view = claude_view(&snapshot, branch);
        let theme = Theme::default();
        let row = |view: &HudView<'_>| lines(view, AgentHudMode::Full, 200, &theme).pop().unwrap();
        let ok = row(&view);
        assert!(ok.to_string().contains("hooks ✓") && ok.to_string().contains("mcp ✓"));
        let tick = ok.spans.iter().find(|s| s.content == "✓").unwrap();
        assert_eq!(tick.style.fg, Some(theme.diff_add_fg));
        for (hooks, word) in [
            (Hooks::Unverified, "hooks unverified"),
            (Hooks::RestartNeeded, "hooks restart"),
            (Hooks::Absent, "hooks off"),
        ] {
            view.hooks = hooks;
            assert!(row(&view).to_string().contains(word));
        }
        view.mcp_connections = 0;
        assert!(row(&view).to_string().contains("mcp --"));
        view.mcp_connections = 2;
        assert!(row(&view).to_string().contains("mcp ✓2"));
    }

    #[test]
    fn parallel_session_labels_remain_distinct_and_untrusted_labels_cannot_escape() {
        let mut view = codex_view(None);
        view.repository = Some("中文❤️\x1b[31m");
        view.branch = Some("a\tb");
        let first = text(&lines(&view, AgentHudMode::Compact, 20, &Theme::default()))[0].clone();
        view.session = Some("01a133b2-dc16-74c8-af3c-222222222222");
        let second = text(&lines(&view, AgentHudMode::Compact, 20, &Theme::default()))[0].clone();
        assert_ne!(
            first, second,
            "parallel sessions sharing a timestamp prefix need distinct labels"
        );
        view.note = Some("note\x07with a bell");
        let wide = text(&lines(&view, AgentHudMode::Full, 180, &Theme::default()));
        assert!(
            wide[0].contains("中文") && wide[0].contains("❤️"),
            "{wide:?}"
        );
        for row in &wide {
            assert!(
                !row.chars().any(char::is_control),
                "HUD labels must be terminal-safe: {row:?}"
            );
        }
    }

    /// The rule costs a row, and the agent keeps its six: full gives way to
    /// compact, then the strip and its rule hide together.
    #[test]
    fn the_rule_costs_a_row_and_the_agent_keeps_six() {
        let strip = |height, mode| partition(Rect::new(0, 0, 80, height), mode).strip;
        assert_eq!(strip(8, AgentHudMode::Compact), None);
        assert_eq!(strip(9, AgentHudMode::Compact).map(|r| r.height), Some(3));
        assert_eq!(strip(10, AgentHudMode::Full).map(|r| r.height), Some(3));
        assert_eq!(strip(11, AgentHudMode::Full).map(|r| r.height), Some(5));
    }

    #[test]
    fn every_height_keeps_six_child_rows_or_hides_the_strip() {
        for height in 0..40 {
            for mode in [AgentHudMode::Off, AgentHudMode::Compact, AgentHudMode::Full] {
                let rect = Rect::new(7, 11, 32, height);
                let parts = partition(rect, mode);
                if let Some(strip) = parts.strip {
                    assert!(parts.child.height >= 6);
                    assert_eq!(strip.y, parts.child.y + parts.child.height);
                    assert_eq!(parts.child.height + strip.height, rect.height);
                    assert_eq!(strip.width, rect.width);
                } else {
                    assert_eq!(parts.child, rect);
                }
            }
        }
        assert_eq!(
            partition(Rect::new(0, 0, 80, 9), AgentHudMode::Full)
                .strip
                .unwrap()
                .height,
            3
        );
        assert!(
            partition(Rect::new(0, 0, 0, 20), AgentHudMode::Full)
                .strip
                .is_none()
        );
    }

    /// A strip nobody asked for leaves the agent more: its tallest known
    /// question fits, and in a narrow pane there is none.
    #[test]
    fn an_unasked_strip_leaves_the_agent_room_for_its_questions() {
        let question = include_str!("../../tests/fixtures/codex-approval-exec.txt");
        let tallest = u16::try_from(question.lines().count()).unwrap();
        let strip = |width, height| {
            let parts = partition(Rect::new(0, 0, width, height), Strip::Unasked);
            assert_eq!(
                parts.child.height + parts.strip.map_or(0, |s| s.height),
                height
            );
            assert!(parts.strip.is_none() || parts.child.height >= tallest);
            parts.strip.map(|s| s.height)
        };
        for height in 0..60 {
            strip(120, height);
        }
        assert_eq!(strip(120, tallest + 2), None);
        assert_eq!(strip(120, tallest + 3), Some(3), "compact first");
        assert_eq!(strip(120, tallest + 5), Some(5), "then full");
        assert_eq!(strip(UNASKED_COLS - 1, 60), None);
        assert_eq!(strip(UNASKED_COLS, 60), Some(5));
    }

    #[test]
    fn a_rule_is_as_wide_as_the_strip_with_its_hint_or_without_room_for_it() {
        for width in 0..=60 {
            let line = rule(width, Some("a hint"), &Theme::default()).to_string();
            assert_eq!(display_width(&line), usize::from(width));
            assert_eq!(line.ends_with("─ a hint ─"), width >= 14, "{width}: {line}");
        }
    }

    #[test]
    fn unknown_context_stays_unknown_even_when_lifetime_tokens_exceed_the_window() {
        let at = "2026-10-13T12:00:00Z".parse().unwrap();
        let snapshot = Snapshot {
            thread: Some(Sample {
                at,
                source: Source::UsageRecord,
                value: Tokens {
                    total: Some(900_000_000),
                    ..Tokens::default()
                },
            }),
            model_context_window: Some(Sample {
                at,
                source: Source::LegacyTokenCount,
                value: 100,
            }),
            ..Snapshot::default()
        };
        let mut view = codex_view(Some(&snapshot));
        view.attention = Attention::NeedsYou;
        view.session = Some("12345678");
        view.now = Some(at);
        for width in 1..130 {
            for mode in [AgentHudMode::Compact, AgentHudMode::Full] {
                let rendered = text(&lines(&view, mode, width, &Theme::default()));
                assert!(
                    rendered
                        .iter()
                        .all(|line| display_width(line) <= usize::from(width))
                );
                if width >= 24 {
                    assert!(rendered[0].starts_with("  needs you"), "{rendered:?}");
                    assert!(rendered[0].contains("12345678"), "{rendered:?}");
                }
                assert!(!rendered.iter().any(|line| line.contains('%')));
            }
        }
        let rendered = text(&lines(&view, AgentHudMode::Full, 160, &Theme::default()));
        assert_eq!(rendered.len(), 4);
        assert!(rendered[1].starts_with("│ context") && rendered[1].contains(" -- "));
        assert!(rendered[1].contains("thread 900.0M"));
        assert!(rendered[2].starts_with("│ recent") && rendered[2].contains("0 calls"));
    }

    fn agy_thinking() -> agy_metrics::Snapshot {
        let at = Timestamp::from_second(1_791_892_800).unwrap();
        agy_metrics::Snapshot {
            context_tokens: Some(agy_metrics::Sample { at, value: 22_800 }),
            totals: agy_metrics::Usage {
                input: 10_000,
                cache_write: 0,
                cache_read: 90_000,
                output: 12_400,
            },
            mode: Some(agy_metrics::Sample {
                at,
                value: agy_metrics::Mode {
                    model: Some("Gemini 4 Argon (High)".into()),
                },
            }),
            reasoning: Some(agy_metrics::Sample {
                at,
                value: "Pinpointing `scan_image_candidates` bounds in `agy_transcript.rs`.".into(),
            }),
            subagent_calls: 2,
            ..agy_metrics::Snapshot::default()
        }
    }

    fn agy_working(snapshot: &agy_metrics::Snapshot, hooks: Hooks) -> HudView<'_> {
        HudView {
            session: Some("537fb604-0a1b-478f-be17-3c76df17b585"),
            dot: Some(Span::raw("●")),
            attention: Attention::Working,
            note: None,
            repository: Some("spyc"),
            branch: Some("main"),
            elapsed_secs: Some(32 * 60),
            metrics: Metrics::Agy {
                snapshot: Some(snapshot),
                tail_only: false,
                reported: AgyReported::default(),
            },
            availability: Some(Availability::Available),
            now: None,
            local_tz: None,
            resets: crate::config::AgentHudResets::Clock,
            hooks,
            mcp_connections: 1,
            introduce: false,
        }
    }

    #[test]
    fn working_agy_agent_with_reasoning_shares_row_four_and_restores_mode_row_when_settled() {
        let snapshot = agy_thinking();
        let mut view = agy_working(&snapshot, Hooks::Reported);
        let working = text(&lines(&view, AgentHudMode::Full, 120, &Theme::default()));
        assert!(
            working[3].starts_with("│ thinking"),
            "working row 4 should show thinking: {:?}",
            working[3]
        );
        assert!(working[3].contains("Pinpointing `scan_image_candidates` bounds"));
        assert_eq!(
            x_of(&working[3], "Pinpointing"),
            x_of(&working[0], "df17b585"),
            "thinking text aligns with column 1 without shifting upper columns"
        );

        // Narrow width clips from the left (`…` + tail) so the end of the thought stays visible.
        let narrow = text(&lines(&view, AgentHudMode::Full, 48, &Theme::default()));
        assert!(narrow[3].starts_with("│ thinking"));
        assert!(narrow[3].contains('…'));
        assert!(narrow[3].ends_with("in `agy_transcript.rs`."));
        assert!(display_width(&narrow[3]) <= 48);

        // Once settled, row 4 returns to the normal agents/hooks/mcp row.
        for settled in [
            Attention::Done,
            Attention::NeedsYou,
            Attention::Waiting,
            Attention::Idle,
            Attention::Suspended,
            Attention::Unknown,
        ] {
            view.attention = settled;
            let rows = text(&lines(&view, AgentHudMode::Full, 120, &Theme::default()));
            assert!(
                rows[3].starts_with("│ agents") && rows[3].contains("hooks ✓"),
                "{settled:?} should restore mode row: {:?}",
                rows[3]
            );
        }
    }

    /// The thinking row stands in for the mode row, which still sizes the
    /// columns: with no model reported, `hooks unverified` is the widest cell
    /// of its column, and the rows above must not shift each time the agent
    /// starts or settles.
    #[test]
    fn the_thinking_row_moves_no_column_above_it() {
        let snapshot = agy_metrics::Snapshot {
            mode: None,
            ..agy_thinking()
        };
        let mut view = agy_working(&snapshot, Hooks::Unverified);
        let working = text(&lines(&view, AgentHudMode::Full, 160, &Theme::default()));
        assert!(working[3].starts_with("│ thinking"), "{:?}", working[3]);
        view.attention = Attention::Done;
        let settled = text(&lines(&view, AgentHudMode::Full, 160, &Theme::default()));
        assert!(settled[3].contains("hooks unverified"), "{:?}", settled[3]);
        assert_eq!(working[1..3], settled[1..3]);
    }

    #[test]
    fn a_cut_from_the_left_skips_nothing_around_a_wide_character() {
        let field = Field(vec![Span::raw("ab"), Span::raw("中文字")]);
        let cut = field.clip_tail(6);
        let shown: String = cut.0.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(shown, "…文字");
        assert!(cut.width() <= 6);
    }
}
