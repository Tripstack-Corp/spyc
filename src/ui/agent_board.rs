//! The agent board's rows and the lines they draw (`Space b`, #2424): every
//! agent in every project, under what it needs from the user, and under them
//! the threads of the project's own board ([`threads`], #817).
//!
//! Pure. `app::agent_board` gathers the rows, in the order they are listed,
//! and keeps the board on its pager beside the lines drawn from it, so a line
//! always names the agent it shows. A row is its tab's pane id: a tab moves,
//! and its number with it, while the board is open.

use std::sync::Arc;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::pager::column_names::ColumnNames;
use crate::ui::project_chips::{BLOCKED_RED, ProjectAttention, cut, glyph};
use crate::ui::theme::{PROD, PROD_WIDTH, Theme};
use crate::ui::{display_pad_right, display_truncate, display_width};

pub mod threads;

use threads::{ThreadRow, Threads};

/// What a listed agent wants from the user, the most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Blocked, failed, or finished and not seen: where `Space !` goes.
    NeedsYou,
    /// Needs the user too, who has put it off until its state changes.
    Later,
    /// At work, or waiting on work of its own.
    Working,
    /// Nothing new: idle, its last turn seen, suspended or ended.
    Seen,
}

impl Group {
    const fn heading(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Later => "Later",
            Self::Working => "Working",
            Self::Seen => "Nothing new",
        }
    }
}

/// A row's glyph: its tab dot's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    As(ProjectAttention),
    /// The red cross of a program that reported an error, which a project's
    /// chip shows as blocked.
    Failed,
}

impl Dot {
    fn span(self, theme: &Theme) -> Span<'static> {
        match self {
            Self::As(attention) => glyph(attention, theme.prompt_prefix, theme),
            Self::Failed => Span::styled(
                "\u{2715}",
                Style::default()
                    .fg(BLOCKED_RED)
                    .add_modifier(Modifier::BOLD),
            ),
        }
    }
}

/// The checkout an agent works in, its text cleaned already. Each part is
/// empty where there is none to say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checkout {
    pub branch: String,
    /// The worktree's name, when it isn't the project's own.
    pub worktree: String,
}

impl Checkout {
    /// As a row says it in `room` columns: `main`, `feat/rows in spyc-rows`,
    /// each part cut to share what there is, then the branch alone, then
    /// nothing where too little of that would show.
    fn shown(&self, room: usize) -> Option<String> {
        let Self { branch, worktree } = self;
        let alone = match (branch.is_empty(), worktree.is_empty()) {
            (true, true) => return None,
            (true, false) => format!("in {worktree}"),
            (false, _) => branch.clone(),
        };
        if !branch.is_empty() && !worktree.is_empty() {
            let whole = format!("{branch} in {worktree}");
            if display_width(&whole) <= room {
                return Some(whole);
            }
            if room >= BOTH_MIN {
                let room = room - " in ".len();
                let rest = room.saturating_sub(display_width(branch));
                let worktree = cut(worktree, rest.max(room / 2));
                let branch = cut(branch, room - display_width(&worktree));
                return Some(format!("{branch} in {worktree}"));
            }
        }
        (room >= display_width(&alone).min(BRANCH_MIN)).then(|| cut(&alone, room))
    }
}

/// What stands before an agent's own words, so that nobody takes them for
/// spyc's, nor another post for a question: any text can end as one does.
pub const fn lead(asks: bool) -> &'static str {
    if asks { "asks: " } else { "says: " }
}

/// What follows a question an agent posted: the board can't answer one.
pub const ANSWER_THERE: &str = " (answer in its tab)";

/// The latest an agent posted on the board, its text cleaned already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Says {
    pub text: String,
    /// It is a question.
    pub asks: bool,
}

impl Says {
    const fn after(&self) -> &'static str {
        if self.asks { ANSWER_THERE } else { "" }
    }

    /// The columns it takes whole.
    fn width(&self) -> usize {
        lead(self.asks).len() + display_width(&self.text) + self.after().len()
    }

    /// The columns a row keeps for it before its checkout has any.
    fn wants(&self) -> usize {
        let most = lead(self.asks).len() + SAID_COLS + self.after().len();
        self.width().min(most)
    }

    /// As a row says it in `room` columns, the end of the text cut. `None`
    /// where too little of it would show, so a question never goes without
    /// saying where it is answered.
    fn shown(&self, room: usize) -> Option<String> {
        let (lead, after) = (lead(self.asks), self.after());
        if self.width() <= room {
            return Some(format!("{lead}{}{after}", self.text));
        }
        let left = room.checked_sub(lead.len() + after.len() + 1)?;
        let text = display_truncate(&self.text, left).trim_end();
        (left >= SAID_MIN).then(|| format!("{lead}{text}\u{2026}{after}"))
    }
}

/// One agent on the board, its text cleaned already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Its tab's pane id, which is what Enter goes to.
    pub pane: String,
    pub group: Group,
    /// Which of its states the row shows (`Later::news`): a key pressed on it
    /// acts on no newer one.
    pub news: u64,
    /// None for one with nothing new.
    pub dot: Option<Dot>,
    /// Its tab's label.
    pub agent: String,
    /// Where it is: `web:2`, or `tab 2` with one project open.
    pub place: String,
    /// It is on a production host.
    pub production: bool,
    /// How long it has been so ([`age`]); empty when that isn't known.
    pub age: String,
    /// Why it is listed where it is: `permission: Bash`, `finished`.
    pub why: String,
    /// The branch it works on and the worktree, as far as they are known.
    pub checkout: Checkout,
    /// What it last posted itself, if it has.
    pub says: Option<Says>,
    /// Its tab has closed, or runs no agent any more. It stays while it is
    /// highlighted, so the highlight never passes to another agent by itself.
    pub gone: bool,
}

/// The board: its rows, grouped, each group in the order it was given, and the
/// threads below them, where the project has any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board {
    rows: Vec<Row>,
    threads: Option<Arc<Threads>>,
}

/// What a line of the board stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At<'a> {
    Agent(&'a Row),
    Thread(&'a ThreadRow),
}

/// The names of an agent's columns after its glyph. The state ends the columns:
/// what follows it lines up only where it can.
pub const NAMES: [&str; 4] = ["agent", "tab", "for", "state"];

/// The cells of the columns before an agent's state, in `room` less the marks.
struct Laid {
    marks: bool,
    room: usize,
    agent: usize,
    place: usize,
}

/// One line of the board.
#[derive(Clone, Copy)]
enum Entry<'a> {
    /// A group's heading, with how many agents are under it.
    Heading(Group, usize),
    Agent(&'a Row),
}

impl Board {
    pub fn new(mut rows: Vec<Row>) -> Self {
        rows.sort_by_key(|row| row.group);
        Self {
            rows,
            threads: None,
        }
    }

    /// This board with `threads` under its agents.
    #[must_use]
    pub fn with(mut self, threads: Option<Arc<Threads>>) -> Self {
        self.threads = threads;
        self
    }

    pub const fn threads(&self) -> Option<&Arc<Threads>> {
        self.threads.as_ref()
    }

    pub const fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.threads.is_none()
    }

    fn thread_rows(&self) -> &[ThreadRow] {
        self.threads.as_deref().map_or(&[], Threads::rows)
    }

    /// The line the first thread is on: past the agents and one heading.
    fn threads_at(&self) -> usize {
        self.entries().len() + 1
    }

    /// The agents' lines in order: a heading over each group that has some.
    fn entries(&self) -> Vec<Entry<'_>> {
        self.rows
            .chunk_by(|a, b| a.group == b.group)
            .flat_map(|group| {
                std::iter::once(Entry::Heading(group[0].group, group.len()))
                    .chain(group.iter().map(Entry::Agent))
            })
            .collect()
    }

    /// What is on `line`: on a heading, the first under it, and past the end,
    /// the last. `None` only on an empty board.
    pub fn at(&self, line: usize) -> Option<At<'_>> {
        let entries = self.entries();
        let agent = entries.iter().skip(line).find_map(|entry| match entry {
            Entry::Agent(row) => Some(At::Agent(row)),
            Entry::Heading(..) => None,
        });
        let threads = self.thread_rows();
        let thread = line.saturating_sub(entries.len() + 1);
        let thread = threads.get(thread).or_else(|| threads.last());
        agent
            .or_else(|| thread.map(At::Thread))
            .or_else(|| self.rows.last().map(At::Agent))
    }

    /// The agent on `line`, as [`Self::at`] has it; `None` on a thread.
    pub fn row_at(&self, line: usize) -> Option<&Row> {
        match self.at(line)? {
            At::Agent(row) => Some(row),
            At::Thread(_) => None,
        }
    }

    /// Which of the threads, from 0, that of `root` is.
    pub fn place_of_thread(&self, root: u64) -> Option<usize> {
        self.thread_rows().iter().position(|row| row.root == root)
    }

    /// The line of thread `n`, from 0, or of the last; `None` with none.
    pub fn line_of_nth_thread(&self, n: usize) -> Option<usize> {
        let last = self.thread_rows().len().checked_sub(1)?;
        Some(self.threads_at() + n.min(last))
    }

    /// The line `pane` is on.
    pub fn line_of(&self, pane: &str) -> Option<usize> {
        self.entries()
            .iter()
            .position(|entry| matches!(entry, Entry::Agent(row) if row.pane == pane))
    }

    /// The line of the agent or thread after the one on `line`, or before it:
    /// the same one's at either end.
    pub fn step(&self, line: usize, down: bool) -> Option<usize> {
        let agents = self.rows.len();
        let at = match self.at(line)? {
            At::Agent(row) => self.rows.iter().position(|r| r.pane == row.pane)?,
            At::Thread(row) => agents + self.place_of_thread(row.root)?,
        };
        let last = agents + self.thread_rows().len() - 1;
        let to = if down { at + 1 } else { at.saturating_sub(1) }.min(last);
        match self.rows.get(to) {
            Some(row) => self.line_of(&row.pane),
            None => self.line_of_nth_thread(to - agents),
        }
    }

    /// The line of the agent to go on to from one that needed the user and has
    /// been dealt with, on `line`: the next that needs them, else the one
    /// before. `None` when it didn't, or no other does.
    pub fn after(&self, line: usize) -> Option<usize> {
        let here = &self.row_at(line)?.pane;
        let needing = self.rows.partition_point(|r| r.group == Group::NeedsYou);
        let rows = &self.rows[..needing];
        let at = rows.iter().position(|r| r.pane == *here)?;
        let to = rows.get(at + 1).or_else(|| rows.get(at.checked_sub(1)?))?;
        self.line_of(&to.pane)
    }

    /// This board with `old`'s row for `pane`, marked as gone, where it was in
    /// its group, if the agent is on this one no longer. `open`: its tab is
    /// still there, what ran in it having ended.
    pub fn keeping(mut self, old: &Self, pane: &str, open: bool) -> Self {
        if self.rows.iter().any(|row| row.pane == pane) {
            return self;
        }
        let Some(row) = old.rows.iter().find(|row| row.pane == pane) else {
            return self;
        };
        let place = old
            .rows
            .iter()
            .filter(|r| r.group == row.group)
            .position(|r| r.pane == pane)
            .unwrap_or(0);
        let start = self.rows.partition_point(|r| r.group < row.group);
        let end = self.rows.partition_point(|r| r.group <= row.group);
        let gone = Row {
            gone: true,
            dot: None,
            age: String::new(),
            why: if open { "ended" } else { "tab closed" }.to_owned(),
            checkout: Checkout::default(),
            says: row.says.clone().filter(|_| open),
            ..row.clone()
        };
        self.rows.insert((start + place).min(end), gone);
        self
    }

    /// The board drawn for `room` columns: its agents, and its threads as they
    /// were made ([`Threads::new`]) under them.
    pub fn lines(&self, room: usize, theme: &Theme) -> Vec<Line<'static>> {
        self.with_threads(self.agent_lines(room, theme))
    }

    /// `agents` with the threads' lines after them.
    pub fn with_threads(&self, mut agents: Vec<Line<'static>>) -> Vec<Line<'static>> {
        if let Some(threads) = &self.threads {
            agents.extend_from_slice(threads.lines());
        }
        agents
    }

    fn laid_out(&self, room: usize) -> Laid {
        let marks = self.rows.iter().any(|row| row.production);
        let room = room.saturating_sub(if marks { 1 + PROD_WIDTH } else { 0 });
        // The name and the place share what the others leave, an odd one the name's.
        let left = room.saturating_sub(FIXED_COLS + WHY_COLS);
        let widest = |text: fn(&Row) -> &str, name: &str, cap: usize| {
            let widths = self.rows.iter().map(|row| display_width(text(row)));
            widths.max().unwrap_or(0).max(name.len()).min(cap)
        };
        Laid {
            marks,
            room,
            agent: widest(
                |row| &row.agent,
                NAMES[0],
                left.div_ceil(2).clamp(NAME_MIN, NAME_MAX),
            ),
            place: widest(
                |row| &row.place,
                NAMES[1],
                (left / 2).clamp(PLACE_MIN, NAME_MAX),
            ),
        }
    }

    /// The names of the columns that the row on `line` has, for `room`: a thread
    /// has others than an agent.
    pub fn column_names(&self, line: usize, room: usize) -> Option<ColumnNames> {
        if let At::Thread(_) = self.at(line)? {
            return self.threads.as_deref().map(|t| t.column_names().clone());
        }
        let laid = self.laid_out(room);
        let mark = if laid.marks { 1 + PROD_WIDTH } else { 0 };
        let widths = [laid.agent + 2, laid.place + 2, 3 + 2, 1];
        // After the glyph and the blank each side of it.
        Some(ColumnNames::of(3 + mark, NAMES.into_iter().zip(widths)))
    }

    /// The agents drawn for `room` columns: each group's heading, and a row for
    /// each agent with its glyph, name, place and age, then why, its checkout and
    /// what it posted. The name and the place are cut in a narrow terminal, and
    /// the checkout cut then dropped, then what it posted, so what the agent
    /// needs shows. With an agent on a production host, a column before the names has
    /// its mark, never cut.
    pub fn agent_lines(&self, room: usize, theme: &Theme) -> Vec<Line<'static>> {
        let Laid {
            marks,
            room,
            agent: agent_w,
            place: place_w,
        } = self.laid_out(room);
        let whys = self.rows.iter().map(|row| display_width(&row.why));
        let why_w = whys.filter(|w| *w <= WHY_ALIGNED).max().unwrap_or(0);
        let heading = Style::default()
            .fg(theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        let entries = self.entries();
        let begun = entries.iter().map(|entry| match entry {
            Entry::Heading(..) => None,
            Entry::Agent(row) => {
                let agent = display_pad_right(&cut(&row.agent, agent_w), agent_w);
                let place = display_pad_right(&cut(&row.place, place_w), place_w);
                let text = format!(" {agent}  {place}  {:>3}  {}", row.age, row.why);
                let left = room.saturating_sub(2 + display_width(&text));
                let left = row
                    .says
                    .as_ref()
                    .map_or(left, |says| left.saturating_sub(2 + says.wants()));
                let pad = why_w.saturating_sub(display_width(&row.why));
                let checkout = beside(&row.checkout, left, pad);
                Some((text, checkout))
            }
        });
        let begun: Vec<Option<(String, String)>> = begun.collect();
        // What agents posted lines up past the longest row that has any.
        let ends = begun.iter().zip(&entries).filter_map(|(begun, entry)| {
            let (text, checkout) = begun.as_ref()?;
            let posted = matches!(entry, Entry::Agent(row) if row.says.is_some());
            posted.then(|| 2 + display_width(text) + display_width(checkout))
        });
        let says_at = ends.max().unwrap_or(0) + 2;
        let drawn = entries.iter().zip(begun).map(|(entry, begun)| match entry {
            Entry::Agent(row) => {
                let (text, checkout) = begun.unwrap_or_default();
                let mut line = row.line((text, checkout), says_at, room, theme);
                if marks {
                    let mark = if row.production {
                        Span::styled(PROD, theme.production())
                    } else {
                        Span::raw(" ".repeat(PROD_WIDTH))
                    };
                    // After the glyph and the blank before it.
                    line.spans.insert(2, mark);
                    line.spans.insert(2, Span::raw(" "));
                }
                line
            }
            Entry::Heading(group, n) => {
                Line::from(Span::styled(format!("{} ({n})", group.heading()), heading))
            }
        });
        drawn.collect()
    }
}

impl Row {
    /// Its line in `room` columns: `begun`, the text to why and the checkout
    /// after it, then what it posted, at column `says_at` where it fits there
    /// as well as right after them.
    fn line(
        &self,
        (text, checkout): (String, String),
        says_at: usize,
        room: usize,
        theme: &Theme,
    ) -> Line<'static> {
        let quiet = self.gone || matches!(self.group, Group::Later | Group::Seen);
        let style = if quiet {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default()
        };
        let mut spans = vec![
            Span::raw(" "),
            self.dot
                .map_or_else(|| Span::raw(" "), |dot| dot.span(theme)),
        ];
        let end = 2 + display_width(&text) + display_width(&checkout);
        spans.push(Span::styled(text, style));
        spans.push(Span::styled(checkout, style.add_modifier(Modifier::DIM)));
        if let Some(says) = &self.says {
            let lined_up = says_at + says.wants() <= room;
            let at = if lined_up { says_at } else { end + 2 };
            let shown = says.shown(room.saturating_sub(at)).unwrap_or_default();
            if !shown.is_empty() {
                let gap = at.saturating_sub(end);
                spans.push(Span::styled(format!("{:gap$}{shown}", ""), style));
            }
        }
        Line::from(spans)
    }
}

/// `checkout` as it follows why in the `left` columns a row still has: past
/// `pad` more, so that branches line up, where it fits so.
fn beside(checkout: &Checkout, left: usize, pad: usize) -> String {
    let after = |gap: usize| {
        let shown = checkout.shown(left.checked_sub(gap)?)?;
        Some(format!("{:gap$}{shown}", ""))
    };
    after(pad + 2).or_else(|| after(2)).unwrap_or_default()
}

/// A row's columns beside its name, its place and why: the glyph with a blank
/// each side, the age, and two blanks after each of the three.
const FIXED_COLS: usize = 12;

/// The columns kept for why: `permission`, and the `…` for the rest of it.
const WHY_COLS: usize = 11;

/// The most columns of a post kept before a checkout has any.
const SAID_COLS: usize = 32;

/// The fewest columns of a post's text that are shown, when it is cut.
const SAID_MIN: usize = 10;

/// The longest why the branches line up past; a longer one pushes its own on.
const WHY_ALIGNED: usize = 24;

/// The fewest columns a branch is cut to: it goes before it says less.
const BRANCH_MIN: usize = 8;

/// The fewest a branch and a worktree share: with less the branch is alone.
const BOTH_MIN: usize = 20;

/// The fewest columns a name gets, and the most it and a place each get.
const NAME_MIN: usize = 6;
const NAME_MAX: usize = 24;
/// The fewest a place gets: `tab 2`.
const PLACE_MIN: usize = 5;

/// How long an agent has been as it is, in three columns: `<1m`, `12m`,
/// `3h`, `2d`.
pub fn age(secs: u64) -> String {
    match secs {
        0..60 => "<1m".to_owned(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The seconds after which [`age`] next reads differently than at `secs`.
pub const fn next_age(secs: u64) -> u64 {
    let unit = match secs {
        0..3_600 => 60,
        3_600..86_400 => 3_600,
        _ => 86_400,
    };
    (secs / unit + 1) * unit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pane: &str, group: Group) -> Row {
        Row {
            pane: pane.to_owned(),
            group,
            news: 0,
            dot: None,
            agent: "claude".to_owned(),
            place: "web:1".to_owned(),
            production: false,
            age: "5m".to_owned(),
            why: "why".to_owned(),
            checkout: Checkout::default(),
            says: None,
            gone: false,
        }
    }

    fn board() -> Board {
        Board::new(vec![
            row("s", Group::Seen),
            row("n1", Group::NeedsYou),
            row("n2", Group::NeedsYou),
            row("w", Group::Working),
        ])
    }

    fn text(board: &Board) -> Vec<String> {
        let lines = board.lines(80, &Theme::default());
        lines.iter().map(ToString::to_string).collect()
    }

    /// The groups come most urgent first, each under its heading, its agents
    /// in the order given; a group with none has no heading.
    #[test]
    fn agents_are_listed_under_what_they_need() {
        let drawn = text(&board());
        let headings: Vec<&str> = drawn
            .iter()
            .filter(|l| !l.starts_with(' '))
            .map(String::as_str)
            .collect();
        assert_eq!(
            headings,
            ["Needs you (2)", "Working (1)", "Nothing new (1)"]
        );
        let at = |pane| board().line_of(pane);
        assert_eq!(
            ["n1", "n2", "w", "s"].map(at),
            [Some(1), Some(2), Some(4), Some(6)]
        );
        assert_eq!(text(&Board::new(vec![row("w", Group::Working)])).len(), 2);
    }

    /// Every line stands for an agent, a heading for the first under it, and
    /// stepping goes from agent to agent, stopping at either end.
    #[test]
    fn every_line_is_an_agents() {
        let board = board();
        let pane = |line| board.row_at(line).map(|r| r.pane.as_str());
        let panes: Vec<_> = (0..8).map(pane).collect();
        assert_eq!(
            panes,
            ["n1", "n1", "n2", "w", "w", "s", "s", "s"].map(Some),
            "past the end, the last"
        );
        assert_eq!(board.step(2, true), Some(4), "over a heading");
        assert_eq!(board.step(4, false), Some(2));
        assert_eq!(board.step(1, false), Some(1), "the first");
        assert_eq!(board.step(6, true), Some(6), "the last");
        assert_eq!(Board::default().row_at(0), None);
        assert_eq!(Board::default().step(0, true), None);
    }

    /// The highlighted agent's row stays, marked, where it was once its tab
    /// has closed; any other's goes, and one still listed isn't doubled.
    #[test]
    fn the_highlighted_agents_row_outlives_its_tab() {
        let old = board();
        let without = |gone: &[&str]| {
            let rows = old.rows.iter().filter(|r| !gone.contains(&r.pane.as_str()));
            Board::new(rows.cloned().collect())
        };
        let kept = without(&["n2"]).keeping(&old, "n2", false);
        assert_eq!(kept.line_of("n2"), old.line_of("n2"));
        assert!(
            kept.row_at(2)
                .is_some_and(|r| r.gone && r.why == "tab closed")
        );
        let ended = without(&["n2"]).keeping(&old, "n2", true);
        assert!(ended.row_at(2).is_some_and(|r| r.gone && r.why == "ended"));
        let alone = without(&["n1", "n2", "w", "s"]).keeping(&old, "w", false);
        assert_eq!(alone.line_of("w"), Some(1), "the only row left");
        assert_eq!(
            without(&["n2"]).keeping(&old, "n1", false),
            without(&["n2"])
        );
        assert_eq!(
            without(&["n2"]).keeping(&old, "nobody", false),
            without(&["n2"])
        );
    }

    /// From an agent dealt with the highlight goes to the next that needs the
    /// user, from the last to the one before, and from any other nowhere.
    #[test]
    fn the_next_agent_that_needs_you_follows_one_dealt_with() {
        let board = board();
        for (line, to) in [(0, 2), (1, 2), (2, 1)] {
            assert_eq!(board.after(line), Some(to), "from {line}");
        }
        assert_eq!(board.after(4), None, "one at work");
        assert_eq!(Board::new(vec![row("n", Group::NeedsYou)]).after(1), None);
    }

    /// In a narrow terminal a long name and place are cut, not why it needs
    /// the user; a wide one shows them whole.
    #[test]
    fn a_narrow_board_keeps_why() {
        let long = Row {
            agent: "a-long-name-for-an-agent".to_owned(),
            place: "a-long-project:12".to_owned(),
            why: "permission".to_owned(),
            ..row("n", Group::NeedsYou)
        };
        let board = Board::new(vec![long]);
        for room in [34, 40, 60, 100] {
            let line = board.lines(room, &Theme::default())[1].to_string();
            assert!(display_width(&line) <= room, "{room}: {line:?}");
            assert!(line.contains("permission"), "{room}: {line:?}");
        }
        let wide = board.lines(100, &Theme::default())[1].to_string();
        assert!(wide.contains("a-long-name-for-an-agent  a-long-project:12"));
    }

    /// The branch follows why, in line from row to row. A narrower terminal
    /// cuts it, then drops it, and shows why whole for as long as it fits.
    #[test]
    fn a_narrow_board_drops_the_branch_before_why() {
        let on = |pane, why: &str, branch: &str, worktree: &str| Row {
            why: why.to_owned(),
            checkout: Checkout {
                branch: branch.to_owned(),
                worktree: worktree.to_owned(),
            },
            ..row(pane, Group::NeedsYou)
        };
        let board = Board::new(vec![
            on(
                "a",
                "permission: Bash",
                "feat/agent-board-rows",
                "spyc-wide",
            ),
            on("b", "finished", "main", ""),
        ]);
        let drawn = |room| -> Vec<String> {
            let lines = board.lines(room, &Theme::default());
            lines[1..].iter().map(ToString::to_string).collect()
        };
        let wide = drawn(100);
        assert!(wide[0].ends_with("permission: Bash  feat/agent-board-rows in spyc-wide"));
        assert!(wide[1].ends_with("finished          main"), "{wide:?}");
        let mut shown = usize::MAX;
        for room in (39..=100).rev() {
            let rows = drawn(room);
            for row in &rows {
                assert!(display_width(row) <= room, "{room}: {row:?}");
            }
            assert!(rows[0].contains("permission: Bash"), "{room}: {rows:?}");
            assert_eq!(
                rows[0].contains("wide"),
                rows[0].contains(" in "),
                "{room}: a worktree run into the branch: {rows:?}"
            );
            let branch = display_width(&rows[0]);
            assert!(branch <= shown, "{room}: {rows:?}");
            shown = branch;
        }
        let narrow = drawn(39);
        assert!(narrow[0].ends_with("permission: Bash"), "{narrow:?}");
        assert!(narrow[1].ends_with("finished  main"), "{narrow:?}");
    }

    /// What an agent posted follows its checkout, cut at its end, and lines up
    /// from row to row where there is room. A narrower terminal drops the
    /// checkout first, then the post, and why stays whole. A question shows
    /// with where it is answered or not at all.
    #[test]
    fn a_narrow_board_drops_the_branch_then_the_post() {
        let on = |pane, branch: &str, text: &str, asks| Row {
            why: "permission: Bash".to_owned(),
            checkout: Checkout {
                branch: branch.to_owned(),
                worktree: String::new(),
            },
            says: Some(Says {
                text: text.to_owned(),
                asks,
            }),
            ..row(pane, Group::NeedsYou)
        };
        let long = "one two three four five six seven eight nine ten";
        let board = Board::new(vec![
            on("a", "feat/agent-board-rows", long, false),
            on("b", "main", "keep the old name for it or not?", true),
        ]);
        let drawn = |room| -> Vec<String> {
            let lines = board.lines(room, &Theme::default());
            lines[1..].iter().map(ToString::to_string).collect()
        };
        let wide = drawn(140);
        assert!(
            wide[0].contains("feat/agent-board-rows  says: one two") && wide[0].ends_with("ten")
        );
        assert!(wide[1].ends_with("or not? (answer in its tab)"), "{wide:?}");
        let at = [wide[0].find("says: "), wide[1].find("asks: ")];
        assert!(at[0].is_some() && at[0] == at[1], "{wide:?}");
        for room in 39..=140 {
            let rows = drawn(room);
            for (row, lead) in rows.iter().zip(["says: ", "asks: "]) {
                assert!(display_width(row) <= room, "{room}: {row:?}");
                assert!(row.contains("permission: Bash"), "{room}: {row:?}");
                let branch = row.contains("feat") || row.contains("main");
                assert!(!branch || row.contains(lead), "{room}: {row:?}");
            }
            assert_eq!(
                rows[1].contains("asks: "),
                rows[1].contains("(answer in its tab)"),
                "{room}: {rows:?}"
            );
        }
        assert!(drawn(80)[0].contains("says: one two"), "{:?}", drawn(80));
        let narrowest = drawn(39).concat();
        let posted = narrowest.contains("says") || narrowest.contains("asks");
        assert!(!posted, "{narrowest:?}");
    }

    /// Whole units, the largest that fits, and when each next changes.
    #[test]
    fn an_age_reads_in_the_largest_whole_unit() {
        for (secs, reads, next) in [
            (0, "<1m", 60),
            (59, "<1m", 60),
            (60, "1m", 120),
            (3_599, "59m", 3_600),
            (3_600, "1h", 7_200),
            (86_399, "23h", 86_400),
            (90_000, "1d", 172_800),
        ] {
            assert_eq!(age(secs), reads);
            assert_eq!(next_age(secs), next, "at {secs}");
            assert_eq!(age(next_age(secs) - 1), reads, "until {next}");
            assert_ne!(age(next_age(secs)), reads, "at {next}");
        }
    }
}
