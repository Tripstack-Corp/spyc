//! A list's keys, in a section of their own between its title and its rows, over
//! a rule. The pager lays them out for the width it has and the rows scroll
//! under them; no list draws its own.
//!
//! The words of every list's keys are here, each once, and the sentence that its
//! help says of it ([`super::list_help`]). The names of a list's columns
//! ([`super::column_names`]) come under the rule. A list whose keys depend
//! on the row it is on has a [`ListKeys`] for each, and its section is as high as
//! the highest of them, so the rows stay where they are as the highlight moves.
//!
//! In a short window the rows come first: the section is one row of keys where
//! all of them would leave the list under [`ROWS_UNDER_ALL`], and none where
//! that would leave it under [`ROWS_UNDER_ONE`].

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::{Frame, widgets::Paragraph};

use super::PagerView;
use super::list_help::{self, About};
use crate::ui::theme::Theme;
use crate::ui::{display_truncate, display_width};

/// The rows a list keeps under all of its keys, and under one row of them.
const ROWS_UNDER_ALL: usize = 8;
const ROWS_UNDER_ONE: usize = 4;

/// Cells before a row's first key, and between two.
const MARGIN: usize = 1;
const GAP: usize = 3;

/// A key and what it does in the list, in a word or two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListKey {
    pub key: &'static str,
    pub words: &'static str,
    /// The same as a sentence.
    pub help: &'static str,
}

/// The most useful first, and last the one that leaves the list, which goes
/// last of all when there is no room.
type Keys = &'static [ListKey];

const fn key(key: &'static str, words: &'static str, help: &'static str) -> ListKey {
    ListKey { key, words, help }
}

const SEARCH: ListKey = key(
    "/",
    "search",
    "Searches the list. n goes to the next match and N to the one before.",
);
pub(super) const MOVE: ListKey = key("j/k", "move", "Moves the highlight down or up.");
const HELP: ListKey = key("H", "help", "Shows this help. F1 does too.");
const CLOSE: ListKey = key("q", "close", "Closes the list. Esc does too.");
const BACK: ListKey = key("q", "back", "Goes back to the list before. Esc does too.");
const REOPENS: &str = "Goes to the project. One that was closed is opened again.";
const RUNS_BY_NUMBER: &str = "Picks the row with that number at once.";

/// The keys a list shows, and all the sets it shows by the row it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListKeys {
    shown: Keys,
    sets: &'static [Keys],
    about: &'static About,
}

impl ListKeys {
    const fn one(sets: &'static [Keys; 1], about: &'static About) -> Self {
        Self {
            shown: sets[0],
            sets,
            about,
        }
    }

    /// `Space h`.
    pub const HOSTS: Self = Self::one(
        &[&[
            key(
                "Enter",
                "programs",
                "Lists the programs on a connected host, to open one in a tab.",
            ),
            key("t", "shell tab", "Opens a tab on the host with your shell."),
            key(
                "c",
                "connect",
                "Connects to the host. Esc gives up while it connects.",
            ),
            key(
                "D",
                "disconnect",
                "Disconnects the host. Its tabs stay and their programs run on there.",
            ),
            key(
                "a",
                "add",
                "Adds a host: type its name, then what ssh is given for it.",
            ),
            key(
                "P",
                "production",
                "Marks the host as a production host, or clears the mark.",
            ),
            key(
                "x",
                "take off",
                "Takes the host off this project's list. One that isn't on it, and that you \
                 added in spyc, is forgotten.",
            ),
            SEARCH,
            HELP,
            CLOSE,
        ]],
        &list_help::HOSTS,
    );

    /// What runs on one of the hosts.
    pub const PROGRAMS: Self = Self::one(
        &[&[
            key(
                "Enter",
                "open in a tab",
                "Goes to the program's tab, or opens the program in one.",
            ),
            SEARCH,
            HELP,
            BACK,
        ]],
        &list_help::PROGRAMS,
    );

    /// `Space j`, and once closed projects are listed under the open ones.
    pub const PROJECTS: Self = Self::projects(0);
    pub const PROJECTS_AND_CLOSED: Self = Self::projects(1);

    const fn projects(set: usize) -> Self {
        const BY_NUMBER: ListKey = key("1-9", "by number", RUNS_BY_NUMBER);
        const REORDER: ListKey = key(
            "K/J",
            "reorder",
            "Moves an open project up or down in the order.",
        );
        const SETS: &[Keys] = &[
            &[
                key("Enter", "go", REOPENS),
                BY_NUMBER,
                REORDER,
                MOVE,
                SEARCH,
                HELP,
                CLOSE,
            ],
            &[
                key("Enter", "go or reopen", REOPENS),
                BY_NUMBER,
                REORDER,
                MOVE,
                SEARCH,
                HELP,
                CLOSE,
            ],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
            about: &list_help::PROJECTS,
        }
    }

    /// `Space b` on an agent, on a thread and on one that has stopped.
    pub const ON_AN_AGENT: Self = Self::agents(0);
    pub const ON_A_THREAD: Self = Self::agents(1);
    pub const ON_A_STOPPED_THREAD: Self = Self::agents(2);

    const fn agents(set: usize) -> Self {
        const OPEN: ListKey = key(
            "Enter",
            "open",
            "On a thread, opens it on a page of its own.",
        );
        const SETS: &[Keys] = &[
            &[
                key("Enter", "go", "On an agent, goes to its tab."),
                key("s", "seen", "Marks the agent's finished turn as seen."),
                key(
                    "<",
                    "later",
                    "Puts the agent off until its state changes, or brings it back.",
                ),
                key("u", "posts", "Shows all that the agent has posted."),
                SEARCH,
                HELP,
                CLOSE,
            ],
            &[OPEN, TAKE_OFF, SEARCH, HELP, CLOSE],
            &[OPEN, GO_ON, TAKE_OFF, SEARCH, HELP, CLOSE],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
            about: &list_help::AGENTS,
        }
    }

    /// A thread's page, that of one that has stopped, and what is left of one
    /// that was taken off the board.
    pub const THREAD: Self = Self::thread(0);
    pub const STOPPED_THREAD: Self = Self::thread(1);
    pub const THREAD_GONE: Self = Self::thread(2);

    const fn thread(set: usize) -> Self {
        const OPEN: ListKey = key(
            "Enter",
            "whole post",
            "Opens the whole text of the post under the highlight.",
        );
        const SETS: &[Keys] = &[
            &[OPEN, TAKE_OFF, SEARCH, HELP, BACK],
            &[OPEN, GO_ON, TAKE_OFF, SEARCH, HELP, BACK],
            &[HELP, BACK],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
            about: &list_help::THREAD,
        }
    }

    /// `W l`, and while its rows aren't in the order of their times.
    pub const WORKTREES: Self = Self::worktrees(0);
    pub const WORKTREES_UNSORTED: Self = Self::worktrees(1);

    const fn worktrees(set: usize) -> Self {
        const SWITCH: ListKey = key(
            "Enter",
            "switch",
            "Takes the column you are in to the worktree.",
        );
        const NUMBER: ListKey = key(
            "0-9",
            "type its number",
            "Types a worktree's number. Enter then goes to it.",
        );
        const SETS: &[Keys] = &[
            &[SWITCH, NUMBER, MOVE, SEARCH, HELP, CLOSE],
            &[
                SWITCH,
                key(
                    "s",
                    "sort by time",
                    "Sorts the rows again by when each worktree was updated.",
                ),
                NUMBER,
                MOVE,
                SEARCH,
                HELP,
                CLOSE,
            ],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
            about: &list_help::WORKTREES,
        }
    }

    /// `spyc -r`.
    pub const SESSIONS: Self = Self::one(
        &[&[
            key("Enter", "restore", "Restores the session."),
            key("1-9", "by number", RUNS_BY_NUMBER),
            key(
                "n",
                "new session",
                "Starts a new session and restores none.",
            ),
            MOVE,
            HELP,
            CLOSE,
        ]],
        &list_help::SESSIONS,
    );

    /// The one session a restore that has begun shows.
    pub const SESSION_COMING: Self = Self::one(
        &[&[
            HELP,
            key(
                "q",
                "drop it",
                "Gives up the restore. The session stays saved.",
            ),
        ]],
        &list_help::SESSION_COMING,
    );

    /// The same after a wait for a disk, where `Esc` is no way out.
    pub const SESSION_GOES_ON: Self = Self::one(
        &[&[
            HELP,
            key(
                "q",
                "drop it",
                "Gives up the restore. The session stays saved.",
            ),
        ]],
        &list_help::SESSION_GOES_ON,
    );

    /// The one session a restore shows while a disk doesn't answer.
    pub const SESSION_WAITS: Self = Self::one(
        &[&[
            key(
                "Esc",
                "go on",
                "Restores the session without waiting for the disk.",
            ),
            HELP,
            key(
                "q",
                "drop it",
                "Gives up the restore. The session stays saved.",
            ),
        ]],
        &list_help::SESSION_WAITS,
    );

    /// The shell's history and `:`'s.
    pub const HISTORY: Self = Self::one(
        &[&[
            key("Enter", "run", "Runs the command as you changed it."),
            key(
                "i",
                "edit",
                "Types into the command. Esc ends that, and the other keys here work again.",
            ),
            key("^D", "delete", "Deletes the command from the history."),
            MOVE,
            SEARCH,
            HELP,
            key("Esc", "close", "Closes the list and runs nothing."),
        ]],
        &list_help::HISTORY,
    );

    /// The folders gone to with `J`.
    pub const JUMPS: Self = Self::one(
        &[&[
            key("Enter", "go", "Goes to the directory."),
            key("x", "delete", "Deletes the directory from the history."),
            MOVE,
            HELP,
            CLOSE,
        ]],
        &list_help::JUMPS,
    );

    pub(super) const fn about(&self) -> &'static About {
        self.about
    }

    /// Each key of all its sets once, those that every set ends with last, and
    /// `more` before the search and the way out. Two that do the same are one.
    pub(super) fn with_more(&self, more: &[ListKey]) -> Vec<ListKey> {
        let ends = |n: usize| {
            let mut ends = self.sets.iter().map(|set| set.iter().rev().nth(n));
            let first = ends.next().flatten();
            first.is_some() && ends.all(|key| key == first)
        };
        let shared = (0..self.shown.len()).take_while(|n| ends(*n)).count();
        let own = self.sets.iter().flat_map(|set| &set[..set.len() - shared]);
        let shared = &self.shown[self.shown.len() - shared..];
        let mut all: Vec<ListKey> = Vec::new();
        for key in own.chain(shared) {
            let is_there = |k: &ListKey| (k.key, k.help) == (key.key, key.help);
            if !all.iter().any(is_there) {
                all.push(*key);
            }
        }
        let ends = |key: &ListKey| [SEARCH.key, HELP.key].contains(&key.key);
        let at = all.iter().position(ends).unwrap_or(all.len());
        all.splice(at..at, more.iter().copied());
        all
    }

    #[cfg(test)]
    pub(super) const fn sets(&self) -> &'static [Keys] {
        self.sets
    }

    #[cfg(test)]
    pub const fn shown(&self) -> &'static [ListKey] {
        self.shown
    }

    /// The rows of keys for a list `width` by `height` inside its box, the last
    /// ones empty where another set needs them. None where there is no room.
    fn rows(&self, width: usize, height: usize) -> Vec<Vec<ListKey>> {
        let sets = self.sets.iter().map(|keys| wrapped(keys, width).len());
        let all = sets.max().unwrap_or(0);
        if height > all + ROWS_UNDER_ALL {
            let mut rows = wrapped(self.shown, width);
            rows.resize(all, Vec::new());
            rows
        } else if height > 1 + ROWS_UNDER_ONE {
            vec![one_row(self.shown, width)]
        } else {
            Vec::new()
        }
    }
}

const TAKE_OFF: ListKey = key(
    "x",
    "take off",
    "Takes the thread off the board for good. spyc asks first.",
);
const GO_ON: ListKey = key(
    "+",
    "let it go on",
    "Lets six more answers come in a thread that has stopped.",
);

fn cells(key: &ListKey) -> usize {
    display_width(key.key) + 1 + display_width(key.words)
}

/// `keys` in rows of `width` cells, in order, a key never parted from its words.
fn wrapped(keys: Keys, width: usize) -> Vec<Vec<ListKey>> {
    let mut rows: Vec<Vec<ListKey>> = Vec::new();
    let mut end = 0;
    for key in keys {
        match rows.last_mut() {
            Some(row) if end + GAP + cells(key) <= width => {
                row.push(*key);
                end += GAP + cells(key);
            }
            _ => {
                rows.push(vec![*key]);
                end = MARGIN + cells(key);
            }
        }
    }
    rows
}

/// As many of `keys` as one row of `width` cells has room for, and the last
/// before any other.
fn one_row(keys: Keys, width: usize) -> Vec<ListKey> {
    let Some((last, others)) = keys.split_last() else {
        return Vec::new();
    };
    let mut end = MARGIN + cells(last);
    let fit = others.iter().take_while(|key| {
        end += GAP + cells(key);
        end <= width
    });
    fit.chain([last]).copied().collect()
}

/// A row of keys: each bold, its words dim, so that they part without colour.
fn line(row: &[ListKey], theme: &Theme) -> Line<'static> {
    let bold = Style::default().fg(theme.pick).add_modifier(Modifier::BOLD);
    let dim = Style::default().add_modifier(Modifier::DIM);
    let mut spans = Vec::with_capacity(row.len() * 3);
    for (i, key) in row.iter().enumerate() {
        let before = if i == 0 { MARGIN } else { GAP };
        spans.push(Span::raw(" ".repeat(before)));
        spans.push(Span::styled(key.key, bold));
        spans.push(Span::styled(format!(" {}", key.words), dim));
    }
    Line::from(spans)
}

impl PagerView {
    /// The rows that its keys and their rule take of `body`, what is inside its
    /// borders, and the row of its columns' names, whether or not a search has the
    /// last row: the list doesn't move as one begins. The names go before the keys
    /// do.
    fn heights(&self, body: Rect) -> (u16, u16) {
        let rows = self.list_keys.map_or(0, |keys| {
            keys.rows(body.width.into(), body.height.into()).len()
        });
        let keys = if rows == 0 { 0 } else { rows + 1 };
        let keys = u16::try_from(keys).unwrap_or(u16::MAX);
        let left = usize::from(body.height.saturating_sub(keys));
        let named = self.column_names.is_some()
            && left > ROWS_UNDER_ONE
            && (keys > 0 || self.list_keys.is_none());
        (keys, u16::from(named))
    }

    /// Draws its keys at the top of `body`, the rule under them, which meets the
    /// borders where it has them, and its columns' names. What is left is the
    /// list's.
    pub(super) fn draw_keys(&self, frame: &mut Frame, body: Rect, theme: &Theme) -> Rect {
        let (height, named) = self.heights(body);
        self.last_keys_h.set(height + named);
        if let Some(keys) = self.list_keys.filter(|_| height > 0) {
            self.draw_keys_and_rule(frame, body, height, keys, theme);
        }
        let row = Rect {
            y: body.y + height,
            height: named,
            ..body
        };
        if let Some(names) = self.column_names.as_ref().filter(|_| named > 0) {
            let (times, numbers, mark) = self.gutter_widths(self.lines.len());
            let line = names.line(times + numbers + mark, row.width.into());
            frame.render_widget(Paragraph::new(line), row);
        }
        Rect {
            y: row.bottom(),
            height: body.height - height - named,
            ..body
        }
    }

    fn draw_keys_and_rule(
        &self,
        frame: &mut Frame,
        body: Rect,
        height: u16,
        keys: ListKeys,
        theme: &Theme,
    ) {
        let rows = keys.rows(body.width.into(), body.height.into());
        let rows: Vec<Line> = rows.iter().map(|row| line(row, theme)).collect();
        let of_keys = Rect {
            height: height - 1,
            ..body
        };
        frame.render_widget(Paragraph::new(rows), of_keys);
        let bar = "\u{2500}".repeat(body.width.into());
        let (text, rule) = if self.is_borderless() {
            (bar, body)
        } else {
            let whole = Rect {
                x: body.x.saturating_sub(1),
                width: body.width + 2,
                ..body
            };
            (format!("\u{251c}{bar}\u{2524}"), whole)
        };
        let rule = Rect {
            y: of_keys.bottom(),
            height: 1,
            ..rule
        };
        frame.render_widget(Paragraph::new(text), rule);
    }

    /// `row`, its line `at` as it is drawn: in a list, or its help, one that runs past
    /// `room` cells ends in `…`.
    pub(super) fn with_its_end_shown(
        &self,
        row: Line<'static>,
        at: usize,
        room: usize,
    ) -> Line<'static> {
        let is_a_list = self.list_keys.or(self.help_of).is_some() || self.column_names.is_some();
        let whole = self.lines.get(at).is_none_or(|line| line.width() <= room);
        if !is_a_list || whole || room == 0 {
            return row;
        }
        let mut left = room - 1;
        let mut spans = Vec::with_capacity(row.spans.len());
        for span in row.spans {
            let wide = display_width(&span.content);
            let text = display_truncate(&span.content, left).to_owned();
            left = left.saturating_sub(wide);
            let cut = wide > display_width(&text);
            let text = if cut { text + "\u{2026}" } else { text };
            spans.push(Span::styled(text, span.style));
            if cut {
                break;
            }
        }
        Line::from(spans).style(row.style)
    }

    /// Whether `(col, row)` is on its keys, their rule or its columns' names, as last
    /// drawn.
    pub fn on_its_keys(&self, col: u16, row: u16) -> bool {
        let list = self.last_content_area.get();
        let height = self.last_keys_h.get();
        let keys = Rect {
            y: list.y.saturating_sub(height),
            height,
            ..list
        };
        keys.contains((col, row).into())
    }

    /// Fits a list to a terminal of `area` before the next frame: a highlighted
    /// row that was in view still is.
    pub fn fit_list(&mut self, area: Rect) {
        let had = usize::from(self.last_viewport_h.get());
        let (true, Some(on)) = (had > 0 && self.list_keys.is_some(), self.picker_cursor) else {
            return;
        };
        let was_shown = (self.scroll..self.scroll + had).contains(&on);
        let rows = self.rows_for_lines(area);
        let status = u16::from(self.has_footer());
        self.last_viewport_h.set(rows.saturating_sub(status).max(1));
        if was_shown {
            self.keep_picker_in_view();
        }
    }

    /// The rows it has for its lines in a terminal of `area`, no status under
    /// them: what a frame will find, for one not drawn at that size yet.
    pub fn rows_for_lines(&self, area: Rect) -> u16 {
        let mut body = super::pager_inner_area(area, self);
        if !self.is_borderless() {
            body.width = body.width.saturating_sub(2);
            body.height = body.height.saturating_sub(2);
        }
        let (keys, named) = self.heights(body);
        body.height - keys - named
    }
}

/// Each list's keys, by every row they change with.
#[cfg(test)]
pub(super) const ALL: [ListKeys; 18] = [
    ListKeys::HOSTS,
    ListKeys::PROGRAMS,
    ListKeys::PROJECTS,
    ListKeys::PROJECTS_AND_CLOSED,
    ListKeys::ON_AN_AGENT,
    ListKeys::ON_A_THREAD,
    ListKeys::ON_A_STOPPED_THREAD,
    ListKeys::THREAD,
    ListKeys::STOPPED_THREAD,
    ListKeys::THREAD_GONE,
    ListKeys::WORKTREES,
    ListKeys::WORKTREES_UNSORTED,
    ListKeys::SESSIONS,
    ListKeys::SESSION_COMING,
    ListKeys::SESSION_GOES_ON,
    ListKeys::SESSION_WAITS,
    ListKeys::HISTORY,
    ListKeys::JUMPS,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(rows: &[Vec<ListKey>]) -> Vec<String> {
        let line = |row: &Vec<ListKey>| line(row, &Theme::default()).to_string();
        rows.iter().map(line).collect()
    }

    /// The rows are full, none is past the edge, and the keys on them are the
    /// list's, whole and in order.
    #[test]
    fn keys_wrap_whole_and_in_order() {
        for keys in ALL {
            for width in 24..200 {
                let rows = keys.rows(width, 60);
                let on_them: Vec<ListKey> = rows.iter().flatten().copied().collect();
                assert_eq!(on_them, keys.shown, "{width} cells");
                for (row, next) in drawn(&rows).iter().zip(rows.iter().skip(1)) {
                    let end = display_width(row);
                    assert!(end <= width, "{width} cells: {row:?}");
                    let room = next
                        .first()
                        .is_none_or(|key| end + GAP + cells(key) > width);
                    assert!(room, "{width} cells: {row:?} has room for {next:?}");
                }
            }
        }
        assert_eq!(
            drawn(&ListKeys::HOSTS.rows(62, 60)),
            [
                " Enter programs   t shell tab   c connect   D disconnect",
                " a add   P production   x take off   / search   H help",
                " q close",
            ]
        );
    }

    /// What the window has room for: every key, one row of them, then none. The
    /// list keeps its rows, and the way out is the last key to go.
    #[test]
    fn a_short_window_keeps_the_lists_rows() {
        let mut one = 0;
        for keys in ALL {
            for width in 24..120 {
                let all = keys.rows(width, 60).len();
                for height in 0..30 {
                    let rows = keys.rows(width, height);
                    let left = height.saturating_sub(rows.len() + 1);
                    match rows.len() {
                        0 => assert!(height <= 1 + ROWS_UNDER_ONE, "{width} by {height}"),
                        n if n == all => assert!(left >= ROWS_UNDER_ONE, "{width} by {height}"),
                        n => {
                            one += 1;
                            assert_eq!(n, 1, "{width} by {height}");
                            assert!(height <= all + ROWS_UNDER_ALL, "{width} by {height}");
                            assert!(left >= ROWS_UNDER_ONE, "{width} by {height}");
                            assert_eq!(rows[0].last(), keys.shown.last());
                            let text = &drawn(&rows)[0];
                            assert!(display_width(text) <= width, "{text:?}");
                        }
                    }
                }
            }
        }
        assert!(one > 0);
        let short = |width| drawn(&ListKeys::HOSTS.rows(width, 9)).remove(0);
        assert_eq!(short(40), " Enter programs   t shell tab   q close");
        assert_eq!(short(20), " q close");
    }

    /// A list's sets take the same rows, whichever is shown.
    #[test]
    fn every_set_of_a_list_is_as_high() {
        for keys in ALL {
            for (width, height) in (24..120).flat_map(|w| (0..30).map(move |h| (w, h))) {
                let rows = |shown: &Keys| {
                    let as_shown = ListKeys { shown, ..keys };
                    as_shown.rows(width, height).len()
                };
                let mut heights: Vec<usize> = keys.sets.iter().map(rows).collect();
                heights.dedup();
                assert_eq!(heights.len(), 1, "{width} by {height}");
            }
        }
    }

    /// The row of `docs/KEYBINDINGS.md` that says what a board's keys do names
    /// each that the board shows.
    #[test]
    fn the_documented_boards_name_every_key() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let page = std::fs::read_to_string(root.join("docs/KEYBINDINGS.md")).expect("the page");
        for (opens, sets) in [
            ("Space h", ListKeys::HOSTS.sets),
            ("Space j", ListKeys::PROJECTS.sets),
            ("Space b", ListKeys::ON_AN_AGENT.sets),
        ] {
            let row = page
                .lines()
                .find(|l| l.starts_with(&format!("| `{opens}` |")));
            let row = row.unwrap_or_else(|| panic!("no row for {opens}"));
            for key in sets.iter().copied().flatten() {
                let each: Vec<&str> = if key.key == "/" {
                    vec!["/"]
                } else {
                    key.key.split(['/', '-']).collect()
                };
                for one in each {
                    assert!(row.contains(&format!("`{one}`")), "{opens}: no `{one}`");
                }
            }
        }
    }
}
