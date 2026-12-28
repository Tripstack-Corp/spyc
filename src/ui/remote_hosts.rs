//! The remote hosts' rows and the lines they draw (`Space h`, `:remote list`):
//! this project's hosts, then the others spyc knows, each with its address, its
//! state, its system, the tabs open there and what else runs there.
//!
//! Pure. `app::remote_hosts` gathers the rows and keeps the board on its pager
//! beside the lines drawn from it. A row is its host's name.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::project_chips::cut;
use crate::ui::theme::Theme;
use crate::ui::{display_pad_right, display_truncate, display_width};

/// What a list with no host in it says.
pub const NONE: &str = "No remote hosts yet: a adds one";

/// What the row of a production host says beside its name.
const PRODUCTION: &str = "production";

/// How a host is, as a row says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connected,
    Connecting,
    /// Its link was lost and a tab waits for it: in how many seconds spyc tries
    /// it again, when that is known.
    Lost(Option<u64>),
    NotConnected,
    /// The last connect failed, for this reason.
    Failed(String),
    /// It is on the project's list, and nothing names its `ssh` alias.
    Unnamed,
}

impl State {
    fn words(&self) -> String {
        match self {
            Self::Connected => "connected".into(),
            Self::Connecting => "connecting".into(),
            Self::Lost(Some(secs)) => format!("lost, trying again in {secs} s"),
            Self::Lost(None) => "lost, trying again".into(),
            Self::NotConnected => "not connected".into(),
            Self::Failed(_) => "failed".into(),
            Self::Unnamed => "not in your configuration".into(),
        }
    }

    /// [`Self::words`], then shorter ones for a row with no room for them.
    fn shorter(&self) -> Vec<String> {
        let mut words = vec![self.words()];
        if let Self::Lost(next) = self {
            words.extend(next.map(|secs| format!("lost, again in {secs} s")));
            words.push("lost".into());
        }
        words
    }
}

/// What spyc knows of the programs on a host that no tab here has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum More {
    /// Nobody has asked, as nobody can of a host that isn't connected.
    #[default]
    Unasked,
    Asking,
    /// So many run.
    Runs(usize),
    /// The host gave no answer spyc can use.
    Unknown,
}

impl More {
    fn words(&self) -> String {
        match self {
            Self::Unasked | Self::Runs(0) => String::new(),
            Self::Asking => "asking what runs".into(),
            Self::Runs(n) => format!("{n} more running"),
            Self::Unknown => "can't tell what runs".into(),
        }
    }
}

/// One host, its text cleaned already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub host: String,
    /// It is on this project's list.
    pub ours: bool,
    /// Where it is: an address, or the name `ssh` goes by; empty when nobody knows.
    pub address: String,
    /// The user marked it as a production host.
    pub production: bool,
    pub state: State,
    /// `linux-x86_64`; empty until it is connected.
    pub system: String,
    /// How many tabs of this project are on it.
    pub tabs: usize,
    /// The other projects with a tab on it, by name, and how many each has.
    pub elsewhere: Vec<(String, usize)>,
    pub more: More,
}

/// `text` in at most `columns`, its end given up for an ellipsis when it doesn't
/// fit: a sentence says most at its start.
pub(super) fn cut_end(text: &str, columns: usize) -> String {
    if display_width(text) <= columns {
        return text.to_owned();
    }
    let room = columns.checked_sub(1);
    room.map_or_default(|room| format!("{}\u{2026}", display_truncate(text, room)))
}

fn tabs(n: usize) -> String {
    format!("{n} tab{}", if n == 1 { "" } else { "s" })
}

impl Row {
    /// `2 tabs`, `1 tab in web`, `2 tabs, 1 in web`; the names give way to how
    /// many projects there are once there are several.
    pub fn tabs_words(&self) -> String {
        let away: usize = self.elsewhere.iter().map(|(_, n)| n).sum();
        let place = match self.elsewhere.as_slice() {
            [] if self.tabs == 0 => return String::new(),
            [] => return tabs(self.tabs),
            [(project, _)] => project.clone(),
            several => format!("{} other projects", several.len()),
        };
        if self.tabs == 0 {
            format!("{} in {place}", tabs(away))
        } else {
            format!("{}, {away} in {place}", tabs(self.tabs))
        }
    }

    /// Why it isn't connected, or what else runs there.
    fn last_words(&self) -> String {
        match &self.state {
            State::Failed(why) => why.clone(),
            _ => self.more.words(),
        }
    }

    const fn mark(&self) -> &'static str {
        if self.production { PRODUCTION } else { "" }
    }

    /// Its name in `width` columns, which what follows comes `gap` after.
    fn head(&self, width: usize, gap: usize) -> String {
        let name = display_pad_right(&cut(&self.host, width), width);
        format!("  {name}{}", " ".repeat(gap))
    }

    /// Its line in columns of `widths`, `gap` apart, and where its mark starts.
    fn in_columns(
        &self,
        [name, address, widths @ ..]: [usize; 6],
        gap: usize,
        room: usize,
    ) -> (String, usize) {
        let cells = [
            self.mark().to_string(),
            self.state.words(),
            self.system.clone(),
            self.tabs_words(),
        ];
        let mut text = self.head(name, gap);
        if address > 0 {
            text.push_str(&display_pad_right(&self.address, address));
            text.push_str(&" ".repeat(gap));
        }
        let at = text.len();
        // Where each of the empty cells at the end starts.
        let mut empty = Vec::new();
        for (cell, width) in cells.iter().zip(widths) {
            if width > 0 {
                if cell.is_empty() {
                    empty.push(text.len());
                } else {
                    empty.clear();
                }
                text.push_str(&display_pad_right(&cut(cell, width), width));
                text.push_str(&" ".repeat(gap));
            }
        }
        let last = self.last_words();
        let left = |text: &str| room.saturating_sub(display_width(text));
        // A reason with no room after the columns starts in the empty ones.
        while matches!(self.state, State::Failed(_))
            && display_width(&last) > left(&text)
            && let Some(start) = empty.pop()
        {
            text.truncate(start);
        }
        let left = left(&text);
        text.push_str(&cut_end(&last, left));
        (text, at)
    }

    /// Its line where the columns don't fit, the name `width` wide, and where its
    /// mark starts. The system is left out where it has no room; anything else shows
    /// where it was cut. The address and the state come first: a state gives way to
    /// fewer words, and then a long address loses its middle.
    fn run_on(&self, width: usize, gap: usize, room: usize) -> (String, usize) {
        let comma = |word: &str| if word.is_empty() { "" } else { ", " };
        let mut text = self.head(width, gap);
        let marked = format!("{}{}", self.mark(), comma(self.mark()));
        let rest: String = [self.tabs_words(), self.last_words()]
            .iter()
            .flat_map(|words| [comma(words), words])
            .collect();
        // The least that shows there is a rest: `, …`.
        let sign = if rest.is_empty() { 0 } else { 3 };
        let taken = display_width(&text) + marked.len() + comma(&self.address).len();
        let left = room.saturating_sub(taken + sign);
        let wide = display_width(&self.address);
        let mut states = self.state.shorter();
        let fitting = states
            .iter()
            .position(|state| wide + display_width(state) <= left);
        let state = states.swap_remove(fitting.unwrap_or(states.len() - 1));
        let left = left.saturating_sub(display_width(&state));
        let address = crate::ui::status::truncate_middle(&self.address, left);
        text.push_str(&address);
        text.push_str(comma(&address));
        let at = text.len();
        text.push_str(&marked);
        text.push_str(&state);
        text.push_str(&rest);
        let whole = format!("{text}, {}", self.system);
        if !self.system.is_empty() && display_width(&whole) <= room {
            return (whole, at);
        }
        (cut_end(&text, room), at)
    }

    /// Every tab on it, in any project.
    pub fn all_tabs(&self) -> usize {
        self.tabs + self.elsewhere.iter().map(|(_, n)| n).sum::<usize>()
    }
}

/// The hosts, this project's first, each part by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board {
    rows: Vec<Row>,
}

/// One line of the board.
enum Entry<'a> {
    Heading(&'static str),
    Host(&'a Row),
}

impl Board {
    pub fn new(mut rows: Vec<Row>) -> Self {
        rows.sort_by(|a, b| (!a.ours, &a.host).cmp(&(!b.ours, &b.host)));
        Self { rows }
    }

    pub const fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        self.rows
            .chunk_by(|a, b| a.ours == b.ours)
            .flat_map(|part| {
                let heading = if part[0].ours {
                    "This project's hosts"
                } else {
                    "Other hosts"
                };
                std::iter::once(Entry::Heading(heading)).chain(part.iter().map(Entry::Host))
            })
    }

    /// The host on `line`: on a heading, the first under it, and past the end,
    /// the last. `None` only with no host.
    pub fn row_at(&self, line: usize) -> Option<&Row> {
        self.entries()
            .skip(line)
            .find_map(|entry| match entry {
                Entry::Host(row) => Some(row),
                Entry::Heading(_) => None,
            })
            .or_else(|| self.rows.last())
    }

    /// `host`'s row.
    pub fn row(&self, host: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.host == host)
    }

    /// The line `host` is on.
    pub fn line_of(&self, host: &str) -> Option<usize> {
        self.entries()
            .position(|entry| matches!(entry, Entry::Host(row) if row.host == host))
    }

    /// The line of the host after the one on `line`, or before it: the same
    /// one's at either end.
    pub fn step(&self, line: usize, down: bool) -> Option<usize> {
        let here = &self.row_at(line)?.host;
        let at = self.rows.iter().position(|row| row.host == *here)?;
        let to = if down { at + 1 } else { at.saturating_sub(1) };
        self.line_of(&self.rows[to.min(self.rows.len() - 1)].host)
    }

    /// The board drawn for `room` columns. A reason, or what else runs there, goes
    /// last. Where the columns don't all fit, what follows a name runs on in one
    /// line, the system last. An address too long for the columns has only its own
    /// host's line run on.
    pub fn lines(&self, room: usize, theme: &Theme) -> Vec<Line<'static>> {
        if self.is_empty() {
            return vec![Line::from(NONE)];
        }
        let gap = if room < WIDE { 2 } else { 3 };
        let widest = |text: &dyn Fn(&Row) -> String, most: usize| {
            let widths = self.rows.iter().map(|row| display_width(&text(row)));
            widths.max().unwrap_or(0).min(most)
        };
        let address = |most: usize| {
            let widths = self.rows.iter().map(|row| display_width(&row.address));
            widths.filter(|width| *width <= most).max().unwrap_or(0)
        };
        let name = widest(&|r| r.host.clone(), (room / 4).max(NAME_MIN));
        let widths = |address: usize| {
            [
                name,
                address,
                widest(&|r| r.mark().to_string(), usize::MAX),
                widest(&|r| r.state.words(), STATE_MOST),
                widest(&|r| r.system.clone(), SYSTEM_MOST),
                widest(&Row::tabs_words, (room / 4).max(NAME_MIN)),
            ]
        };
        let heading = Style::default()
            .fg(theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        let more = widest(&|r| r.more.words(), usize::MAX);
        let fits = |widths: &[usize; 6]| {
            let columns = widths.iter().filter(|w| **w > 0).map(|w| w + gap);
            2 + columns.sum::<usize>() + more <= room
        };
        let tried = [usize::MAX, ADDRESS_MOST].map(|most| widths(address(most)));
        let columns = tried.into_iter().find(fits);
        let dim = Style::default().add_modifier(Modifier::DIM);
        self.entries()
            .map(|entry| {
                let row = match entry {
                    Entry::Heading(words) => return Line::from(Span::styled(words, heading)),
                    Entry::Host(row) => row,
                };
                let (text, at) = match columns {
                    Some(widths) if display_width(&row.address) <= widths[1] => {
                        row.in_columns(widths, gap, room)
                    }
                    Some(_) => row.run_on(name, gap, room),
                    None => row.run_on(name, 2, room),
                };
                let quiet = !matches!(row.state, State::Connected) && row.all_tabs() == 0;
                let style = if quiet { dim } else { Style::default() };
                let text = text.trim_end();
                match text.get(at..).and_then(|t| t.strip_prefix(row.mark())) {
                    Some(rest) if row.production => Line::from(vec![
                        Span::styled(text[..at].to_owned(), style),
                        Span::styled(PRODUCTION, theme.production()),
                        Span::styled(rest.to_owned(), style),
                    ]),
                    _ => Line::from(Span::styled(text.to_owned(), style)),
                }
            })
            .collect()
    }
}

/// The columns from which a row's parts have three blanks between them.
const WIDE: usize = 80;

/// The fewest a name and the tabs each get.
const NAME_MIN: usize = 10;

/// The widest address that every host's columns make room for: any IPv4 one, and an
/// IPv6 one with a run of zeros.
const ADDRESS_MOST: usize = 19;

/// The most of a state and of a system: the longest of each.
const STATE_MOST: usize = 27;
const SYSTEM_MOST: usize = 14;

#[cfg(test)]
mod tests {
    use super::*;

    fn row(host: &str, ours: bool, state: State) -> Row {
        Row {
            host: host.into(),
            ours,
            address: String::new(),
            production: false,
            state,
            system: String::new(),
            tabs: 0,
            elsewhere: Vec::new(),
            more: More::Unasked,
        }
    }

    pub(super) fn sample() -> Board {
        Board::new(vec![
            Row {
                elsewhere: vec![("web".into(), 1)],
                ..row("staging", false, State::Lost(Some(8)))
            },
            row("gpu", true, State::NotConnected),
            row(
                "old",
                false,
                State::Failed("can't connect: Connection refused".into()),
            ),
            Row {
                system: "linux-x86_64".into(),
                tabs: 2,
                more: More::Runs(1),
                ..row("buildbox", true, State::Connected)
            },
        ])
    }

    fn drawn(board: &Board, room: usize) -> Vec<String> {
        let lines = board.lines(room, &Theme::default());
        lines.iter().map(ToString::to_string).collect()
    }

    /// This project's hosts come first, each row with its state, its system, its
    /// tabs and what else runs there, at 120 columns and at 60, where nothing
    /// runs past the edge.
    #[test]
    fn a_board_reads_the_same_wide_and_narrow() {
        let wide = drawn(&sample(), 106);
        assert_eq!(
            wide,
            [
                "This project's hosts",
                "  buildbox   connected                   linux-x86_64   2 tabs         1 more running",
                "  gpu        not connected",
                "Other hosts",
                "  old        failed                                                    can't connect: Connection refused",
                "  staging    lost, trying again in 8 s                  1 tab in web",
            ]
        );
        for line in drawn(&sample(), 52) {
            assert!(display_width(&line) <= 52, "{line:?}");
        }
        assert_eq!(
            drawn(&sample(), 52),
            [
                "This project's hosts",
                "  buildbox  connected, 2 tabs, 1 more running",
                "  gpu       not connected",
                "Other hosts",
                "  old       failed, can't connect: Connection refus…",
                "  staging   lost, trying again in 8 s, 1 tab in web",
            ]
        );
    }

    /// A production host says so right after its name, on red, wide and narrow; no
    /// other row says anything.
    #[test]
    fn a_production_hosts_row_says_so_after_its_name() {
        let mut board = sample();
        board.rows[0].production = true;
        let theme = Theme::default();
        for (room, marked, other) in [
            (
                120,
                "  buildbox   production   connected ",
                "  gpu                     not connected",
            ),
            (
                52,
                "  buildbox  production, connected, 2 tabs",
                "  gpu       not connected",
            ),
        ] {
            let lines = board.lines(room, &theme);
            let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
            assert!(text[1].starts_with(marked), "{text:?}");
            assert_eq!(text[2], other);
            assert!(
                text.iter().all(|line| display_width(line) <= room),
                "{text:?}"
            );
            let mark = &lines[1].spans[1];
            assert_eq!(mark.content, PRODUCTION);
            assert_eq!(mark.style.bg, Some(theme.delete_warning));
            assert_eq!(lines[2].spans.len(), 1);
        }
    }

    /// [`sample`], each host with an address.
    fn addressed() -> Board {
        let mut board = sample();
        let at = ["192.0.2.14", "192.0.2.31", "198.51.100.7", "2001:db8::1:7"];
        for (row, at) in board.rows.iter_mut().zip(at) {
            row.address = at.into();
        }
        board
    }

    /// The address is second, in a column of its own at 120 columns and after the
    /// name at 60, where the counts are cut and the system is left out, and the name, the
    /// address and how it stands are not.
    #[test]
    fn an_address_comes_after_the_name() {
        assert_eq!(
            drawn(&addressed(), 106),
            [
                "This project's hosts",
                "  buildbox   192.0.2.14      connected                   linux-x86_64   2 tabs         1 more running",
                "  gpu        192.0.2.31      not connected",
                "Other hosts",
                "  old        198.51.100.7    failed                                     can't connect: Connection refused",
                "  staging    2001:db8::1:7   lost, trying again in 8 s                  1 tab in web",
            ]
        );
        assert_eq!(
            drawn(&addressed(), 52),
            [
                "This project's hosts",
                "  buildbox  192.0.2.14, connected, 2 tabs, 1 more r…",
                "  gpu       192.0.2.31, not connected",
                "Other hosts",
                "  old       198.51.100.7, failed, can't connect: Co…",
                "  staging   2001:db8::1:7, lost, again in 8 s, 1 ta…",
            ]
        );
    }

    /// An address too long for the columns has its own host's line run on, and the
    /// others keep theirs. Where even that has no room, the address loses its middle
    /// and the state stays.
    #[test]
    fn a_long_address_pushes_no_other_host_off() {
        let long = "2001:db8:85a3:1111:2222:8a2e:370:7334";
        let mut board = addressed();
        board.rows[1].address = long.into();
        let wide = drawn(&board, 106);
        assert_eq!(wide[2], format!("  gpu        {long}, not connected"));
        let mut others = wide;
        others.remove(2);
        let mut before = drawn(&addressed(), 106);
        before.remove(2);
        assert_eq!(others, before);

        let narrow = drawn(&board, 52);
        assert_eq!(
            narrow[2],
            "  gpu       2001:db...2:8a2e:370:7334, not connected"
        );
        for room in [106, 70, 52] {
            for line in drawn(&board, room) {
                assert!(display_width(&line) <= room, "{line:?}");
            }
        }
    }

    /// A production host's word comes after its address, on red.
    #[test]
    fn a_production_host_is_marked_after_its_address() {
        let mut board = addressed();
        board.rows[0].production = true;
        for (room, starts) in [
            (120, "  buildbox   192.0.2.14      production   connected "),
            (52, "  buildbox  192.0.2.14, production, connected"),
        ] {
            let line = &board.lines(room, &Theme::default())[1];
            assert!(line.to_string().starts_with(starts), "{line}");
            assert_eq!(line.spans[1].content, PRODUCTION);
        }
    }

    /// The tabs on a host are counted for this project and named for another.
    #[test]
    fn a_hosts_tabs_say_which_project_has_them() {
        let of = |tabs, elsewhere: &[(&str, usize)]| {
            let elsewhere = elsewhere.iter().map(|(p, n)| ((*p).into(), *n)).collect();
            Row {
                tabs,
                elsewhere,
                ..row("a", true, State::Connected)
            }
            .tabs_words()
        };
        assert_eq!(of(0, &[]), "");
        assert_eq!(of(1, &[]), "1 tab");
        assert_eq!(of(0, &[("web", 2)]), "2 tabs in web");
        assert_eq!(of(2, &[("web", 1)]), "2 tabs, 1 in web");
        assert_eq!(
            of(0, &[("web", 1), ("api", 2)]),
            "3 tabs in 2 other projects"
        );
    }

    /// The highlight steps from host to host, over the headings, and stops at
    /// either end.
    #[test]
    fn a_step_passes_over_a_heading() {
        let board = sample();
        let at = |line| board.row_at(line).map(|r| r.host.as_str());
        assert_eq!(at(0), Some("buildbox"));
        assert_eq!(board.step(1, true), Some(2));
        assert_eq!(board.step(2, true), Some(4), "over the second heading");
        assert_eq!(board.step(5, true), Some(5));
        assert_eq!(board.step(1, false), Some(1));
        assert_eq!(Board::default().step(0, true), None);
        assert_eq!(drawn(&Board::default(), 80), [NONE]);
    }

    /// Where a row has no room for all it says of the tabs, the programs there or a
    /// reason, it shows that something is left out.
    #[test]
    fn a_row_too_narrow_for_its_words_says_so() {
        let lost = Row {
            system: "linux-x86_64".into(),
            tabs: 2,
            elsewhere: vec![("web".into(), 1)],
            ..row("buildbox-east", true, State::Lost(Some(30)))
        };
        let refused = State::Failed("can't connect: Connection refused by its host".into());
        let lines = drawn(&Board::new(vec![lost, row("old", true, refused)]), 52);
        assert!(lines[1].contains("30 s, "), "{lines:?}");
        for line in &lines[1..] {
            assert!(line.contains('…'), "{lines:?}");
            assert!(display_width(line) <= 52, "{lines:?}");
        }
    }
}
