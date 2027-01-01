//! The threads of a project's board (#817): a row for each under the agents,
//! and the lines of the page one opens on.
//!
//! Pure. What an agent wrote is cleaned already, and is only ever drawn as text.
//! It can say anything, so what tells it from spyc's own words is where it
//! stands. On a row spyc's last word has a column of its own, which every row
//! fills. On the page only a post's first line starts at the edge, and each row
//! of an agent's words has a mark before it: `says:`, `>`, `│`.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::{age, lead, next_age};
use crate::agent::board_posts::{ANSWERS, Kind, Post, Thread, Whose};
use crate::ui::pager::column_names::ColumnNames;
use crate::ui::project_chips::cut;
use crate::ui::wrap::word_wrap_ranges;
use crate::ui::{display_pad_right, display_truncate, display_width};

/// The columns from one tab stop to the next in a body.
const TAB: usize = 4;

/// A body with no more rows than this is on its thread's page whole, and of a
/// longer one the first [`SHOWN`] are.
const WHOLE: usize = 12;
const SHOWN: usize = 8;

/// The fewest columns a title has before a row gives up something else for it.
const TITLE_MIN: usize = 20;
/// The same once its place and its pages are given up.
const TITLE_LEAST: usize = 10;

/// `n` of `what`, in words.
pub fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What is said of a thread with `n` answers that takes no more.
fn stopped_at(n: usize) -> String {
    format!("stopped at {}", counted(n, "answer"))
}

/// One thread's row, by its first post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadRow {
    /// Which thread it is ([`Thread::root`]).
    pub root: u64,
    pub number: u64,
    /// How long ago its last post came.
    age: String,
    agent: String,
    place: String,
    kind: Kind,
    title: String,
    pages: usize,
    pub answers: usize,
    /// It takes no more until the user lets it go on.
    pub stopped: bool,
}

impl ThreadRow {
    fn of(thread: &Thread<'_>, secs: u64) -> Self {
        let first = thread.posts[0];
        Self {
            root: thread.root,
            number: first.number,
            age: age(secs),
            agent: first.agent.clone(),
            place: first.place.clone(),
            kind: first.kind,
            title: first.text.clone(),
            pages: first.pages(),
            answers: thread.posts.len() - 1,
            stopped: thread.stopped,
        }
    }

    /// What stands at the row's end.
    fn end(&self, pages: bool) -> String {
        let answers = match self.answers {
            n if self.stopped && pages => stopped_at(n),
            _ if self.stopped => "stopped".to_owned(),
            0 => "no answer".to_owned(),
            n => counted(n, "answer"),
        };
        match self.pages {
            n if n > 0 && pages => format!("{}, {answers}", counted(n, "page")),
            _ => answers,
        }
    }
}

/// What the rows were made from and for: with the same they are the same, until
/// an age changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeFor {
    pub whose: Whose,
    /// `Posts::changes` as they were made.
    pub changes: u64,
    /// The project's name, cleaned.
    pub label: String,
    /// The columns a row has.
    pub room: usize,
    pub heading: Color,
}

/// The threads of a board, at least one, and the lines they draw. Two are equal
/// that show the same.
#[derive(Debug)]
pub struct Threads {
    pub made_for: MadeFor,
    /// The seconds since 1970 from which, and before which, the ages are right.
    from: i64,
    until: i64,
    rows: Vec<ThreadRow>,
    /// A heading, then a line for each row.
    lines: Vec<Line<'static>>,
    column_names: ColumnNames,
}

/// The names of a row's columns after its number: how long ago, who began it and
/// where, its kind, its title and its end.
pub const NAMES: [&str; 6] = ["age", "by", "", "kind", "title", "answers"];

impl PartialEq for Threads {
    fn eq(&self, other: &Self) -> bool {
        (&self.rows, &self.lines) == (&other.rows, &other.lines)
    }
}

impl Eq for Threads {}

impl Threads {
    /// The rows of `threads` as they are at `now`, in seconds since 1970.
    pub fn new(threads: &[Thread<'_>], made_for: MadeFor, now: i64) -> Self {
        let mut until = i64::MAX;
        let row = |thread: &Thread<'_>| {
            let last = thread.posts.last().map_or(now, |post| post.at);
            let secs = u64::try_from(now.saturating_sub(last)).unwrap_or(0);
            let next = i64::try_from(next_age(secs)).unwrap_or(i64::MAX);
            until = until.min(last.saturating_add(next));
            ThreadRow::of(thread, secs)
        };
        let rows: Vec<ThreadRow> = threads.iter().map(row).collect();
        let (lines, column_names) = lines(&rows, &made_for);
        Self {
            made_for,
            from: now,
            until,
            rows,
            lines,
            column_names,
        }
    }

    pub(super) const fn column_names(&self) -> &ColumnNames {
        &self.column_names
    }

    /// Whether these are the rows for `made_for` at `now`, too.
    pub fn are_for(&self, made_for: &MadeFor, now: i64) -> bool {
        self.made_for == *made_for && (self.from..self.until).contains(&now)
    }

    /// When an age next reads differently, in seconds since 1970.
    pub const fn until(&self) -> i64 {
        self.until
    }

    pub(super) fn rows(&self) -> &[ThreadRow] {
        &self.rows
    }

    pub(super) fn lines(&self) -> &[Line<'static>] {
        &self.lines
    }
}

/// Which parts a row has beside its number, its age, its title and its end.
#[derive(Clone, Copy)]
struct Parts {
    agent: bool,
    place: bool,
    kind: bool,
    pages: bool,
}

/// From all to none: a narrow board gives up the first of these that it has to.
const NARROWER: [Parts; 5] = {
    let all = Parts {
        agent: true,
        place: true,
        kind: true,
        pages: true,
    };
    let no_place = Parts {
        place: false,
        ..all
    };
    let no_pages = Parts {
        pages: false,
        ..no_place
    };
    let no_kind = Parts {
        kind: false,
        ..no_pages
    };
    let title_alone = Parts {
        agent: false,
        ..no_kind
    };
    [all, no_place, no_pages, no_kind, title_alone]
};

/// A heading, then a line for each of `rows`: its number, how long ago its last
/// post came, who wrote the first, its kind and its title, and at the end how
/// long that one is and how many answers it has. With them the names of the
/// columns that there is room for.
fn lines(rows: &[ThreadRow], made_for: &MadeFor) -> (Vec<Line<'static>>, ColumnNames) {
    let room = made_for.room;
    let name_most = (room / 8).clamp(6, 24);
    let widest = |text: &dyn Fn(&ThreadRow) -> String| {
        let widths = rows.iter().map(|row| display_width(&text(row)));
        widths.max().unwrap_or(0)
    };
    let number_w = widest(&|row| format!("#{}", row.number));
    let age_w = widest(&|row| row.age.clone()).max(3);
    let agent_w = widest(&|row| row.agent.clone()).min(name_most);
    let place_w = widest(&|row| row.place.clone()).min(name_most);
    let laid_out = |parts: Parts| {
        let end_w = widest(&|row| row.end(parts.pages));
        let before = [
            (true, 1 + number_w + 2 + age_w + 2),
            (parts.agent, agent_w + 2),
            (parts.place, place_w + 1),
            (parts.kind, 8 + 2),
        ];
        let before: usize = before.iter().filter(|(has, _)| *has).map(|(_, w)| w).sum();
        (room.saturating_sub(before + 2 + end_w), end_w)
    };
    let fits = |(n, parts): &(usize, Parts)| {
        let least = if *n < 2 { TITLE_MIN } else { TITLE_LEAST };
        laid_out(*parts).0 >= least
    };
    let parts = NARROWER.into_iter().enumerate().find(fits);
    let parts = parts.map_or(NARROWER[NARROWER.len() - 1], |(_, parts)| parts);
    let (title_w, end_w) = laid_out(parts);
    let has = |part: bool, width: usize| if part { width } else { 0 };
    let widths = [
        age_w + 2,
        has(parts.agent, agent_w + if parts.place { 1 } else { 2 }),
        has(parts.agent && parts.place, place_w + 2),
        has(parts.kind, 8 + 2),
        has(title_w > 0, title_w + 2),
        has(title_w > 0, end_w),
    ];
    let names = ColumnNames::of(1 + number_w + 2, NAMES.into_iter().zip(widths));
    let dim = Style::default().add_modifier(Modifier::DIM);
    let line = |row: &ThreadRow| {
        let number = format!("#{}", row.number);
        let mut text = format!(" {number:<number_w$}  {:>age_w$}  ", row.age);
        if parts.agent {
            text += &display_pad_right(&cut(&row.agent, agent_w), agent_w);
            if parts.place {
                text.push(' ');
                text += &display_pad_right(&cut(&row.place, place_w), place_w);
            }
            text += "  ";
        }
        if parts.kind {
            text += &display_pad_right(row.kind.name(), 8);
            text += "  ";
        }
        if title_w == 0 {
            return Line::from(start(&text, room));
        }
        text += &display_pad_right(&start(&row.title, title_w), title_w);
        let end = format!("  {}", row.end(parts.pages));
        Line::from(vec![Span::raw(text), Span::styled(end, dim)])
    };
    let heading = format!(
        "The board of {} ({})",
        made_for.label,
        counted(rows.len(), "thread")
    );
    let bold = Style::default()
        .fg(made_for.heading)
        .add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::from(Span::styled(cut(&heading, room), bold))];
    lines.extend(rows.iter().map(line));
    (lines, names)
}

/// The thread a page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadPage {
    pub whose: Whose,
    /// The name of the project whose board it is on, cleaned.
    pub label: String,
    pub root: u64,
    /// The number of its first post, and how many answers it has.
    pub number: u64,
    pub answers: usize,
    /// It takes no more until the user lets it go on.
    pub stopped: bool,
    /// `Posts::changes` and the columns its lines were made for.
    pub made_for: (u64, usize),
    /// For each line, which of the thread's posts it is of.
    pub of: Vec<usize>,
}

/// The page of a thread in `room` columns, `when` giving a post's time. Beside
/// the lines comes which of the thread's posts each is of.
pub fn page(
    thread: &Thread<'_>,
    room: usize,
    when: impl Fn(i64) -> String,
) -> (Vec<Line<'static>>, Vec<usize>) {
    let (mut lines, mut of) = (Vec::new(), Vec::new());
    for (n, post) in thread.posts.iter().enumerate() {
        lines.push(head(post, room, &when));
        said(post, room, &mut lines);
        body(post, room, &mut lines);
        of.resize(lines.len(), n);
    }
    if thread.stopped {
        let answers = thread.posts.len() - 1;
        let says = format!("{}: + lets {ANSWERS} more come", stopped_at(answers));
        let dim = Style::default().add_modifier(Modifier::DIM);
        lines.push(Line::from(Span::styled(start(&says, room), dim)));
        of.push(answers);
    }
    (lines, of)
}

/// The line over a post: what spyc knows of it, then its writer's names.
fn head(post: &Post, room: usize, when: impl Fn(i64) -> String) -> Line<'static> {
    let answers = post.answers;
    let answers = answers.map_or_else(String::new, |to| format!(", answers #{to}"));
    let branch = match post.branch.as_str() {
        "" => String::new(),
        branch => format!(" ({branch})"),
    };
    let text = format!(
        "#{}  {}  {}{answers}  {} {}{branch}",
        post.number,
        when(post.at),
        post.kind.name(),
        post.agent,
        post.place
    );
    let bold = Style::default().add_modifier(Modifier::BOLD);
    Line::from(Span::styled(start(&text, room), bold))
}

/// The start of `text`, in at most `columns`.
fn start(text: &str, columns: usize) -> String {
    if display_width(text) <= columns {
        return text.to_owned();
    }
    let start = display_truncate(text, columns.saturating_sub(1)).trim_end();
    format!("{start}\u{2026}")
}

/// `mark`, which is spyc's, then `text`, which is an agent's.
fn marked(mark: &'static str, text: &str) -> Line<'static> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    Line::from(vec![Span::styled(mark, dim), Span::raw(text.to_owned())])
}

/// The rows of a title.
fn said(post: &Post, room: usize, lines: &mut Vec<Line<'static>>) {
    const FIRST: [&str; 2] = ["  says: ", "  asks: "];
    const LATER: &str = "      > ";
    let asks = post.kind == Kind::Question;
    let first = FIRST[usize::from(asks)];
    debug_assert!(first.ends_with(lead(asks)));
    let rows = word_wrap_ranges(&post.text, room.saturating_sub(LATER.len()).max(2));
    for (n, (from, to)) in rows.into_iter().enumerate() {
        let mark = if n == 0 { first } else { LATER };
        lines.push(marked(mark, &post.text[from..to]));
    }
}

/// The first rows of a body, and what opens the rest.
fn body(post: &Post, room: usize, lines: &mut Vec<Line<'static>>) {
    const FIRST: &str = "  \u{2502} ";
    const LATER: &str = "  \u{2502}> ";
    if post.body.is_empty() {
        return;
    }
    // The wider mark's columns, so each row has as many.
    let width = room.saturating_sub(5).max(2);
    let before = lines.len();
    for text in post.body.split('\n') {
        let text = untabbed(text);
        for (n, (from, to)) in word_wrap_ranges(&text, width).into_iter().enumerate() {
            let mark = if n == 0 { FIRST } else { LATER };
            lines.push(marked(mark, &text[from..to]));
        }
        if lines.len() - before > WHOLE {
            lines.truncate(before + SHOWN);
            let all = counted(post.pages(), "page");
            let more = format!("  \u{2026} {all} in all: Enter opens it");
            let dim = Style::default().add_modifier(Modifier::DIM);
            lines.push(Line::from(Span::styled(start(&more, room), dim)));
            return;
        }
    }
}

/// `text` with spaces to the next stop in place of each tab.
fn untabbed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // Kept as it goes: a body may be 20,000 tabs in one line.
    let mut at = 0;
    for (n, cell) in text.split('\t').enumerate() {
        if n > 0 {
            let to = TAB - at % TAB;
            out.extend(std::iter::repeat_n(' ', to));
            at += to;
        }
        out.push_str(cell);
        at += display_width(cell);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::board_posts::BODY_CHARS;

    fn post(number: u64, at: i64, text: &str, body: &str) -> Post {
        Post {
            number,
            at,
            text: text.to_owned(),
            body: body.to_owned(),
            agent: "codex".to_owned(),
            place: "web:3".to_owned(),
            kind: Kind::Result,
            ..Post::default()
        }
    }

    fn made_for(room: usize) -> MadeFor {
        MadeFor {
            whose: Whose::Home("/web".into()),
            changes: 1,
            label: "web".to_owned(),
            room,
            heading: Color::Red,
        }
    }

    /// The rows of two threads, the second with two answers and a body.
    fn drawn(room: usize) -> Vec<String> {
        let title = "the CSV reader is done, 3 files, a1b2c3d4e5";
        let posts = [
            post(44, 600, "keep the old name?", ""),
            post(38, 0, title, "x\ny"),
            post(39, 60, "a", ""),
            post(41, 540, "b", ""),
        ];
        let threads = [
            Thread {
                root: 44,
                posts: vec![&posts[0]],
                stopped: false,
            },
            Thread {
                root: 38,
                posts: posts[1..].iter().collect(),
                stopped: false,
            },
        ];
        let threads = Threads::new(&threads, made_for(room), 660);
        threads.lines().iter().map(ToString::to_string).collect()
    }

    /// A narrow board gives up the place, then the pages, the kind and the name,
    /// and last the end of the title. What spyc says at the end stays.
    #[test]
    fn a_narrow_row_keeps_its_title_and_its_answers() {
        assert_eq!(
            drawn(96),
            [
                "The board of web (2 threads)",
                " #44   1m  codex web:3  result    keep the old name?\
                 \x20                          no answer",
                " #38   2m  codex web:3  result    the CSV reader is done, 3 files, a1b2c3d4e5\
                 \x20 1 page, 2 answers",
            ]
            .map(str::to_owned)
            .to_vec()
        );
        for room in 30..=120 {
            let rows = drawn(room);
            for row in &rows {
                assert!(display_width(row) <= room, "{room}: {row:?}");
            }
            assert!(
                rows[1].trim_end().ends_with("no answer"),
                "{room}: {rows:?}"
            );
            assert!(rows[2].ends_with("2 answers"), "{room}: {rows:?}");
            assert!(rows[2].contains("#38   2m  "), "{room}: {rows:?}");
        }
        for (room, has, not) in [
            (70, "1 page", "web:3"),
            (52, "result", "1 page"),
            (43, "codex", "result"),
            (34, "the CSV", "codex"),
        ] {
            let row = &drawn(room)[2];
            assert!(row.contains(has) && !row.contains(not), "{room}: {row:?}");
        }
    }

    /// A clock set wrongly makes an age long, not a row wider than the board.
    #[test]
    fn a_long_age_has_its_room() {
        let old = post(1, 0, &"word ".repeat(40), "");
        let thread = Thread {
            root: 1,
            posts: vec![&old],
            stopped: false,
        };
        let threads = Threads::new(&[thread], made_for(80), 1_800_000_000);
        let row = threads.lines()[1].to_string();
        assert!(row.contains("20833d"), "{row:?}");
        assert!(row.ends_with("no answer"), "{row:?}");
        assert_eq!(display_width(&row), 80, "{row:?}");
    }

    /// Rows are made again once an age reads differently, or for another board,
    /// width or change of a post, and not before.
    #[test]
    fn rows_last_until_an_age_changes() {
        let (old, new) = (post(1, 0, "a", ""), post(2, 100, "b", ""));
        let thread = |post| Thread {
            root: 1,
            posts: vec![post],
            stopped: false,
        };
        let threads = Threads::new(&[thread(&new), thread(&old)], made_for(80), 110);
        assert_eq!(threads.until(), 120, "the old one's two minutes");
        for (now, same) in [(110, true), (119, true), (120, false), (109, false)] {
            assert_eq!(threads.are_for(&made_for(80), now), same, "{now}");
        }
        assert!(!threads.are_for(&made_for(79), 110));
        let changed = MadeFor {
            changes: 2,
            ..made_for(80)
        };
        assert!(!threads.are_for(&changed, 110));
    }

    fn paged(post: &Post, room: usize) -> Vec<String> {
        let thread = Thread {
            root: post.number,
            posts: vec![post],
            stopped: false,
        };
        let (lines, of) = page(&thread, room, |_| "2026-12-28 14:02".to_owned());
        assert_eq!(of.len(), lines.len());
        lines.iter().map(ToString::to_string).collect()
    }

    /// A short body is on the page whole, its tabs where they reach, and of a
    /// longer one its first rows with how long it is.
    #[test]
    fn a_long_body_shows_its_start() {
        let short = paged(&post(38, 0, "done", "a\tb\n\n\u{6f22}\tc"), 60);
        assert_eq!(
            short,
            [
                "#38  2026-12-28 14:02  result  codex web:3",
                "  says: done",
                "  \u{2502} a   b",
                "  \u{2502} ",
                "  \u{2502} \u{6f22}  c",
            ]
        );
        let twelve = paged(&post(1, 0, "t", &"x\n".repeat(11)), 60);
        assert_eq!(twelve.len(), 2 + WHOLE, "with the empty last line");
        let long = paged(&post(1, 0, "t", &"x\n".repeat(100)), 60);
        assert_eq!(long.len(), 2 + SHOWN + 1);
        assert_eq!(long[10], "  \u{2026} 2 pages in all: Enter opens it");
    }

    /// As many tabs as a body may have hide nothing after them.
    #[test]
    fn a_line_of_tabs_hides_nothing() {
        let tabs = format!("{}x", "\t".repeat(BODY_CHARS - 1));
        let rows = paged(&post(1, 0, "t", &tabs), 60);
        assert_eq!(rows[2..], ["  \u{2502} ", "  \u{2502}> x"]);
    }

    /// Each further row of a line has another mark, and no row is wider than the
    /// page.
    #[test]
    fn a_wrapped_row_is_marked() {
        let words = "word ".repeat(20);
        let rows = paged(&post(1, 0, &words, &words), 30);
        assert!(rows[2].starts_with("      > word"), "{rows:#?}");
        let body: Vec<&String> = rows.iter().filter(|r| r.contains('\u{2502}')).collect();
        assert!(body[0].starts_with("  \u{2502} word"), "{rows:#?}");
        assert!(body[1].starts_with("  \u{2502}> word"), "{rows:#?}");
        for row in &rows {
            assert!(display_width(row) <= 30, "{row:?}");
        }
    }
}
