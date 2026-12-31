//! A list's keys, in a section of their own between its title and its rows, over
//! a rule. The pager lays them out for the width it has and the rows scroll
//! under them; no list draws its own.
//!
//! The words of every list's keys are here, each once. A list whose keys depend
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
use crate::ui::display_width;
use crate::ui::theme::Theme;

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
}

/// The most useful first, and last the one that leaves the list, which goes
/// last of all when there is no room.
type Keys = &'static [ListKey];

const fn key(key: &'static str, words: &'static str) -> ListKey {
    ListKey { key, words }
}

const SEARCH: ListKey = key("/", "search");
const MOVE: ListKey = key("j/k", "move");
const CLOSE: ListKey = key("q", "close");
const BACK: ListKey = key("q", "back");

/// The keys a list shows, and all the sets it shows by the row it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListKeys {
    shown: Keys,
    sets: &'static [Keys],
}

impl ListKeys {
    const fn one(sets: &'static [Keys; 1]) -> Self {
        Self {
            shown: sets[0],
            sets,
        }
    }

    /// `Space h`.
    pub const HOSTS: Self = Self::one(&[&[
        key("Enter", "programs"),
        key("t", "shell tab"),
        key("c", "connect"),
        key("D", "disconnect"),
        key("a", "add"),
        key("P", "production"),
        key("x", "take off"),
        SEARCH,
        CLOSE,
    ]]);

    /// What runs on one of the hosts.
    pub const PROGRAMS: Self = Self::one(&[&[key("Enter", "open in a tab"), SEARCH, BACK]]);

    /// `Space j`, and once closed projects are listed under the open ones.
    pub const PROJECTS: Self = Self::projects(0);
    pub const PROJECTS_AND_CLOSED: Self = Self::projects(1);

    const fn projects(set: usize) -> Self {
        const BY_NUMBER: ListKey = key("1-9", "by number");
        const REORDER: ListKey = key("K/J", "reorder");
        const SETS: &[Keys] = &[
            &[key("Enter", "go"), BY_NUMBER, REORDER, MOVE, SEARCH, CLOSE],
            &[
                key("Enter", "go or reopen"),
                BY_NUMBER,
                REORDER,
                MOVE,
                SEARCH,
                CLOSE,
            ],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
        }
    }

    /// `Space b` on an agent, on a thread and on one that has stopped.
    pub const ON_AN_AGENT: Self = Self::agents(0);
    pub const ON_A_THREAD: Self = Self::agents(1);
    pub const ON_A_STOPPED_THREAD: Self = Self::agents(2);

    const fn agents(set: usize) -> Self {
        const SETS: &[Keys] = &[
            &[
                key("Enter", "go"),
                key("s", "seen"),
                key("<", "later"),
                key("u", "posts"),
                SEARCH,
                CLOSE,
            ],
            &[key("Enter", "open"), TAKE_OFF, SEARCH, CLOSE],
            &[key("Enter", "open"), GO_ON, TAKE_OFF, SEARCH, CLOSE],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
        }
    }

    /// A thread's page, that of one that has stopped, and what is left of one
    /// that was taken off the board.
    pub const THREAD: Self = Self::thread(0);
    pub const STOPPED_THREAD: Self = Self::thread(1);
    pub const THREAD_GONE: Self = Self::thread(2);

    const fn thread(set: usize) -> Self {
        const OPEN: ListKey = key("Enter", "whole post");
        const SETS: &[Keys] = &[
            &[OPEN, TAKE_OFF, SEARCH, BACK],
            &[OPEN, GO_ON, TAKE_OFF, SEARCH, BACK],
            &[BACK],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
        }
    }

    /// `W l`, and while its rows aren't in the order of their times.
    pub const WORKTREES: Self = Self::worktrees(0);
    pub const WORKTREES_UNSORTED: Self = Self::worktrees(1);

    const fn worktrees(set: usize) -> Self {
        const SWITCH: ListKey = key("Enter", "switch");
        const NUMBER: ListKey = key("0-9", "type its number");
        const SETS: &[Keys] = &[
            &[SWITCH, NUMBER, MOVE, SEARCH, CLOSE],
            &[
                SWITCH,
                key("s", "sort by time"),
                NUMBER,
                MOVE,
                SEARCH,
                CLOSE,
            ],
        ];
        Self {
            shown: SETS[set],
            sets: SETS,
        }
    }

    /// `spyc -r`.
    pub const SESSIONS: Self = Self::one(&[&[
        key("Enter", "restore"),
        key("1-9", "by number"),
        key("n", "new session"),
        MOVE,
        CLOSE,
    ]]);

    /// The one session a restore that has begun shows.
    pub const SESSION_COMING: Self = Self::one(&[&[key("q", "drop it")]]);

    /// The shell's history and `:`'s.
    pub const HISTORY: Self = Self::one(&[&[
        key("Enter", "run"),
        key("i", "edit"),
        key("^D", "delete"),
        MOVE,
        SEARCH,
        key("Esc", "close"),
    ]]);

    /// The folders gone to with `J`.
    pub const JUMPS: Self = Self::one(&[&[key("Enter", "go"), key("x", "delete"), MOVE, CLOSE]]);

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

const TAKE_OFF: ListKey = key("x", "take off");
const GO_ON: ListKey = key("+", "let it go on");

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
    /// The rows its keys and their rule take of `body`, what is inside its
    /// borders, whether or not a search has the last row: the list doesn't move
    /// as one begins.
    pub(super) fn keys_height(&self, body: Rect) -> u16 {
        let rows = self.list_keys.map_or(0, |keys| {
            keys.rows(body.width.into(), body.height.into()).len()
        });
        if rows == 0 {
            return 0;
        }
        u16::try_from(rows + 1).unwrap_or(u16::MAX)
    }

    /// Draws its keys at the top of `body` and the rule under them, which meets
    /// the borders where it has them. What is left is the list's.
    pub(super) fn draw_keys(&self, frame: &mut Frame, body: Rect, theme: &Theme) -> Rect {
        let height = self.keys_height(body);
        self.last_keys_h.set(height);
        let Some(keys) = self.list_keys.filter(|_| height > 0) else {
            return body;
        };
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
        Rect {
            y: rule.bottom(),
            height: body.height - height,
            ..body
        }
    }

    /// Whether `(col, row)` is on its keys or their rule, as last drawn.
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
        body.height - self.keys_height(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [ListKeys; 16] = [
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
        ListKeys::HISTORY,
        ListKeys::JUMPS,
    ];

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
                " a add   P production   x take off   / search   q close",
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
                    let as_shown = ListKeys {
                        shown,
                        sets: keys.sets,
                    };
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
