//! The remote hosts' rows and the lines they draw (`Space h`, `:remote list`):
//! this project's hosts, then the others spyc knows, each with its address, its
//! state, its system, the tabs open there and what else runs there.
//!
//! Pure. `app::remote_hosts` gathers the rows and keeps the board on its pager
//! beside the lines drawn from it. A row is its host's name.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::pager::column_names::ColumnNames;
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
    /// As a sentence says it, then in fewer words for a row with no room.
    fn words(&self) -> [String; 2] {
        let both = |words: &str| [words.to_owned(), words.to_owned()];
        match self {
            Self::Unasked | Self::Runs(0) => both(""),
            Self::Asking => both("asking what runs"),
            Self::Runs(n) => [
                format!(
                    "{n} program{} without a tab here",
                    if *n == 1 { "" } else { "s" }
                ),
                format!("{n} without a tab"),
            ],
            Self::Unknown => both("can't tell what runs"),
        }
    }

    /// Under the name of its column.
    fn cell(&self) -> String {
        match self {
            Self::Unasked => String::new(),
            Self::Asking => "asking".into(),
            Self::Runs(n) => n.to_string(),
            Self::Unknown => "can't tell".into(),
        }
    }
}

/// Where a host is, as its row says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Address {
    /// Its name, where it goes by one, or its IP address; empty when nobody knows.
    pub shown: String,
    /// The IP address a name goes to; empty with none known.
    pub ip: String,
}

impl Address {
    /// The IP address in brackets after the name, as `web.example (192.0.2.7)`.
    fn whole(&self) -> String {
        if self.ip.is_empty() {
            return self.shown.clone();
        }
        format!("{} ({})", self.shown, self.ip)
    }

    /// What a row says while its host can't be looked at, this being what it said and
    /// `now` what is known without a look: the same, or `now` where that only adds to it.
    pub fn or_more(self, now: Self) -> Self {
        let adds = self.shown.is_empty() || (self.shown == now.shown && self.ip.is_empty());
        if adds { now } else { self }
    }
}

/// As a test writes one that is only shown.
#[cfg(test)]
impl From<&str> for Address {
    fn from(shown: &str) -> Self {
        Self {
            shown: shown.into(),
            ip: String::new(),
        }
    }
}

/// One host, its text cleaned already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub host: String,
    /// It is on this project's list.
    pub ours: bool,
    pub address: Address,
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
        self.tabs_in(tabs)
    }

    fn tabs_in(&self, counted: impl Fn(usize) -> String) -> String {
        let away: usize = self.elsewhere.iter().map(|(_, n)| n).sum();
        let place = match self.elsewhere.as_slice() {
            [] if self.tabs == 0 => return String::new(),
            [] => return counted(self.tabs),
            [(project, _)] => project.clone(),
            several => format!("{} other projects", several.len()),
        };
        if self.tabs == 0 {
            format!("{} in {place}", counted(away))
        } else {
            format!("{}, {away} in {place}", counted(self.tabs))
        }
    }

    /// [`Self::tabs_words`] under the name of its column: `2`, `1 in web`,
    /// `2, 1 in web`. A connected host with none says so.
    fn tabs_cell(&self) -> String {
        if self.all_tabs() == 0 && self.state == State::Connected {
            return "0".into();
        }
        self.tabs_in(|n| n.to_string())
    }

    /// Why it isn't connected, or what else runs there, in all its words and in
    /// fewer.
    fn last_words(&self) -> [String; 2] {
        match &self.state {
            State::Failed(why) => [why.clone(), why.clone()],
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

    /// Whether the columns of `laid` have room for its address.
    fn is_in(&self, laid: &Laid) -> bool {
        display_width(&self.address.shown) <= laid.widths[1]
    }

    /// Its line in the columns of `laid`, and where its mark starts.
    fn in_columns(&self, laid: &Laid, room: usize) -> (String, usize) {
        let [name, address, widths @ ..] = laid.widths;
        let gap = laid.gap;
        let cells = [
            self.mark().to_string(),
            self.state.words(),
            self.tabs_cell(),
            self.more.cell(),
            self.system.clone(),
        ];
        let mut text = self.head(name, gap);
        if address > 0 {
            let whole = laid.ips.then(|| self.address.whole());
            let whole = whole.filter(|whole| display_width(whole) <= address);
            let shown = whole.as_ref().unwrap_or(&self.address.shown);
            text.push_str(&display_pad_right(shown, address));
            text.push_str(&" ".repeat(gap));
        }
        let at = text.len();
        let mut end = at;
        for (cell, width) in cells.iter().zip(widths) {
            if width > 0 {
                text.push_str(&display_pad_right(&cut(cell, width), width));
                text.push_str(&" ".repeat(gap));
                if !cell.is_empty() {
                    end = text.len();
                }
            }
        }
        if let State::Failed(why) = &self.state {
            // It takes the empty columns after what the row says.
            text.truncate(end);
            let left = room.saturating_sub(display_width(&text));
            text.push_str(&cut_end(why, left));
        }
        (text, at)
    }

    /// Whether its line in the columns of `laid` has all of its reason in `room`.
    fn has_its_reason(&self, laid: &Laid, room: usize) -> bool {
        let failed = matches!(self.state, State::Failed(_));
        !failed || display_width(&self.in_columns(laid, usize::MAX).0) <= room
    }

    /// Whether its line in the columns of `laid` says why it failed, or enough of that,
    /// if it has.
    fn says_why(&self, laid: &Laid, room: usize) -> bool {
        let State::Failed(why) = &self.state else {
            return true;
        };
        let before = Self {
            state: State::Failed(String::new()),
            ..self.clone()
        };
        let (text, _) = before.in_columns(laid, room);
        let left = room.saturating_sub(display_width(&text));
        left >= display_width(why).min(REASON_LEAST)
    }

    /// Its line where the columns don't fit, the name `width` wide, and where its
    /// mark starts. The system is left out where it has no room; anything else shows
    /// where it was cut. The address and the state come first: a state gives way to
    /// fewer words, and then a long address loses its middle. The IP address after a
    /// name is there only where all of this is whole.
    fn run_on(&self, width: usize, gap: usize, room: usize) -> (String, usize) {
        let comma = |word: &str| if word.is_empty() { "" } else { ", " };
        let mut text = self.head(width, gap);
        let marked = format!("{}{}", self.mark(), comma(self.mark()));
        let [last, fewer] = self.last_words();
        let tabs = self.tabs_words();
        let rest = |last: &str| -> String {
            let words = [tabs.as_str(), last];
            words.iter().flat_map(|w| [comma(w), *w]).collect()
        };
        let (rest, fewer) = (rest(&last), rest(&fewer));
        if !self.address.ip.is_empty() {
            let start = format!("{text}{}, ", self.address.whole());
            let state = self.state.words();
            let system = format!("{}{}", comma(&self.system), self.system);
            let whole = format!("{start}{marked}{state}{rest}{system}");
            if display_width(&whole) <= room {
                return (whole, start.len());
            }
        }
        // The least that shows there is a rest: `, …`.
        let sign = if rest.is_empty() { 0 } else { 3 };
        let taken = display_width(&text) + marked.len() + comma(&self.address.shown).len();
        let left = room.saturating_sub(taken + sign);
        let wide = display_width(&self.address.shown);
        let mut states = self.state.shorter();
        let fitting = states
            .iter()
            .position(|state| wide + display_width(state) <= left);
        let state = states.swap_remove(fitting.unwrap_or(states.len() - 1));
        let left = left.saturating_sub(display_width(&state));
        let address = crate::ui::status::truncate_middle(&self.address.shown, left);
        text.push_str(&address);
        text.push_str(comma(&address));
        let at = text.len();
        text.push_str(&marked);
        text.push_str(&state);
        let left = room.saturating_sub(display_width(&text));
        text.push_str(if display_width(&rest) <= left {
            &rest
        } else {
            &fewer
        });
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

/// What each column holds, in order: the host, its address, its mark, how it
/// stands, the tabs, the programs with none and its system. The mark says itself.
pub const NAMES: [&str; 7] = [
    "host",
    "address",
    "",
    "state",
    "tabs",
    "other programs",
    "system",
];

/// The rows' columns: the cells of each, 0 for one with nothing in it or left
/// out, and the blanks after it.
struct Laid {
    widths: [usize; NAMES.len()],
    gap: usize,
    /// Whether an IP address comes after a name that leaves room for it.
    ips: bool,
}

impl Laid {
    fn fits(&self, room: usize) -> bool {
        let shown = self.widths.iter().filter(|width| **width > 0);
        let cells: usize = shown.map(|width| width + self.gap).sum();
        2 + cells <= room + self.gap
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

    /// The cells of a name.
    fn name_width(&self, room: usize) -> usize {
        let widths = self.rows.iter().map(|row| display_width(&row.host));
        widths.max().unwrap_or(0).min((room / 4).max(NAME_MIN))
    }

    /// The columns for `room` cells, or `None` where they don't fit, or leave a failed
    /// host's reason no room. The IP addresses after the names go first
    /// ([`Self::with_ips`]). Then they come closer together, then make no room for a
    /// long address, then leave the system out.
    fn laid_out(&self, room: usize) -> Option<Laid> {
        let widest = |text: &dyn Fn(&Row) -> String, most: usize| {
            let widths = self.rows.iter().map(|row| display_width(&text(row)));
            widths.max().unwrap_or(0).min(most)
        };
        let laid = |(system, longest, gap): (bool, usize, usize)| {
            let addresses = self
                .rows
                .iter()
                .map(|row| display_width(&row.address.shown));
            let mut widths = [
                self.name_width(room),
                addresses.filter(|w| *w <= longest).max().unwrap_or(0),
                widest(&|r| r.mark().to_string(), usize::MAX),
                widest(&|r| r.state.words(), STATE_MOST),
                widest(&Row::tabs_cell, (room / 4).max(NAME_MIN)),
                widest(&|r| r.more.cell(), usize::MAX),
                widest(&|r| r.system.clone(), if system { SYSTEM_MOST } else { 0 }),
            ];
            for (width, name) in widths.iter_mut().zip(NAMES).filter(|(w, _)| **w > 0) {
                *width = (*width).max(name.len());
            }
            Laid {
                widths,
                gap,
                ips: false,
            }
        };
        let gap = if room < WIDE { 2 } else { 3 };
        let fits = |laid: &Laid| {
            let mut in_columns = self.rows.iter().filter(|row| row.is_in(laid));
            laid.fits(room) && in_columns.all(|row| row.says_why(laid, room))
        };
        let whole = laid((true, usize::MAX, gap));
        if fits(&whole) {
            return Some(self.with_ips(whole, room));
        }
        let tried = [true, false].into_iter().flat_map(|system| {
            [usize::MAX, ADDRESS_MOST]
                .into_iter()
                .flat_map(move |longest| [(system, longest, gap), (system, longest, 2)])
        });
        let mut closer = tried.skip(1);
        closer.find_map(|how| Some(laid(how)).filter(fits))
    }

    /// `laid`, in which every column is whole, with as many IP addresses after a name as
    /// `room` has cells for: none where a reason would be cut.
    fn with_ips(&self, laid: Laid, room: usize) -> Laid {
        let narrow = laid.widths[1];
        let wholes = self.rows.iter().map(|row| row.address.whole());
        let mut widths: Vec<usize> = wholes.map(|whole| display_width(&whole)).collect();
        widths.retain(|width| *width > narrow);
        widths.push(narrow);
        widths.sort_unstable();
        let wider = |width: &usize| {
            let mut widths = laid.widths;
            widths[1] = *width;
            Laid {
                widths,
                gap: laid.gap,
                ips: true,
            }
        };
        let whole = |laid: &Laid| {
            laid.fits(room) && self.rows.iter().all(|row| row.has_its_reason(laid, room))
        };
        let widest = widths.iter().rev().map(wider).find(whole);
        widest.unwrap_or(laid)
    }

    /// The names of the columns [`Self::lines`] has for `room`, where it has any.
    pub fn column_names(&self, room: usize) -> Option<ColumnNames> {
        let laid = self.laid_out(room).filter(|_| !self.is_empty())?;
        let cells = |width: usize| if width > 0 { width + laid.gap } else { 0 };
        let columns = NAMES.into_iter().zip(laid.widths.map(cells));
        Some(ColumnNames::of(2, columns))
    }

    /// The board drawn for `room` columns. A reason goes last. Where the columns
    /// don't all fit, what follows a name runs on in one line, the system last. An
    /// address too long for the columns has only its own host's line run on.
    pub fn lines(&self, room: usize, theme: &Theme) -> Vec<Line<'static>> {
        if self.is_empty() {
            return vec![Line::from(NONE)];
        }
        let heading = Style::default()
            .fg(theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        let laid = self.laid_out(room);
        let dim = Style::default().add_modifier(Modifier::DIM);
        self.entries()
            .map(|entry| {
                let row = match entry {
                    Entry::Heading(words) => return Line::from(Span::styled(words, heading)),
                    Entry::Host(row) => row,
                };
                let (text, at) = match &laid {
                    Some(laid) if row.is_in(laid) => row.in_columns(laid, room),
                    Some(laid) => row.run_on(laid.widths[0], laid.gap, room),
                    None => row.run_on(self.name_width(room), 2, room),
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

/// The widest address that every host's columns make room for, with no IP address after
/// it: any IPv4 one, an IPv6 one with a run of zeros and a short name.
const ADDRESS_MOST: usize = 19;

/// The fewest columns of a reason that say something, where it is cut.
const REASON_LEAST: usize = 20;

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
            address: Address::default(),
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
                "  buildbox   connected                   2          1                linux-x86_64",
                "  gpu        not connected",
                "Other hosts",
                "  old        failed                      can't connect: Connection refused",
                "  staging    lost, trying again in 8 s   1 in web",
            ]
        );
        for line in drawn(&sample(), 52) {
            assert!(display_width(&line) <= 52, "{line:?}");
        }
        assert_eq!(
            drawn(&sample(), 52),
            [
                "This project's hosts",
                "  buildbox  connected, 2 tabs, 1 without a tab",
                "  gpu       not connected",
                "Other hosts",
                "  old       failed, can't connect: Connection refus…",
                "  staging   lost, trying again in 8 s, 1 tab in web",
            ]
        );
    }

    /// The names are over their columns, and there are none where the rows run on.
    /// The programs with no tab are said in full where the row has room.
    #[test]
    fn each_column_has_its_name() {
        let names = |board: &Board, room: usize| {
            let names = board.column_names(room);
            names.map(|names| names.line(0, room).to_string())
        };
        assert_eq!(
            names(&addressed(), 106).as_deref(),
            Some(
                "  host       address         state                       tabs       other programs   system"
            )
        );
        assert_eq!(names(&addressed(), 52), None);
        assert_eq!(names(&Board::default(), 106), None);
        let mut board = sample();
        board.rows[0].more = More::Runs(3);
        assert_eq!(
            drawn(&board, 60)[1],
            "  buildbox  connected, 2 tabs, 3 programs without a tab here"
        );
        assert_eq!(
            drawn(&board, 59)[1],
            "  buildbox  connected, 2 tabs, 3 without a tab"
        );
        let quiet = Board::new(vec![row("gpu", true, State::NotConnected)]);
        assert_eq!(names(&quiet, 52).as_deref(), Some("  host  state"));
    }

    /// A production host says so right after its name, marked, wide and narrow; no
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
            assert_eq!(mark.style.fg, Some(theme.symlink));
            assert_eq!(mark.style.bg, None);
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
                "  buildbox   192.0.2.14      connected                   2          1                linux-x86_64",
                "  gpu        192.0.2.31      not connected",
                "Other hosts",
                "  old        198.51.100.7    failed                      can't connect: Connection refused",
                "  staging    2001:db8::1:7   lost, trying again in 8 s   1 in web",
            ]
        );
        assert_eq!(
            drawn(&addressed(), 52),
            [
                "This project's hosts",
                "  buildbox  192.0.2.14, connected, 2 tabs, 1 withou…",
                "  gpu       192.0.2.31, not connected",
                "Other hosts",
                "  old       198.51.100.7, failed, can't connect: Co…",
                "  staging   2001:db8::1:7, lost, again in 8 s, 1 ta…",
            ]
        );
    }

    /// [`sample`], three of its hosts given by a name and one by its IP address.
    fn named() -> Board {
        let mut board = addressed();
        let names = ["web.example", "gpu.example", "", "db.example"];
        for (row, name) in board.rows.iter_mut().zip(names) {
            if !name.is_empty() {
                let ip = std::mem::replace(&mut row.address.shown, name.into());
                row.address.ip = ip;
            }
        }
        board
    }

    /// A host given by a name has that for its address, and its IP address in
    /// brackets where the row has room: at 140 columns, at 100 and at 60.
    #[test]
    fn a_name_has_its_ip_address_after_it_where_there_is_room() {
        assert_eq!(
            drawn(&named(), 124),
            [
                "This project's hosts",
                "  buildbox   web.example (192.0.2.14)     connected                   2          1                linux-x86_64",
                "  gpu        gpu.example (192.0.2.31)     not connected",
                "Other hosts",
                "  old        198.51.100.7                 failed                      can't connect: Connection refused",
                "  staging    db.example (2001:db8::1:7)   lost, trying again in 8 s   1 in web",
            ]
        );
        assert_eq!(
            drawn(&named(), 88),
            [
                "This project's hosts",
                "  buildbox   web.example    connected                   2          1",
                "  gpu        gpu.example    not connected",
                "Other hosts",
                "  old        198.51.100.7   failed                      can't connect: Connection refus…",
                "  staging    db.example     lost, trying again in 8 s   1 in web",
            ]
        );
        assert_eq!(
            drawn(&named(), 52),
            [
                "This project's hosts",
                "  buildbox  web.example, connected, 2 tabs, 1 witho…",
                "  gpu       gpu.example (192.0.2.31), not connected",
                "Other hosts",
                "  old       198.51.100.7, failed, can't connect: Co…",
                "  staging   db.example, lost, trying again in 8 s, …",
            ]
        );
    }

    /// `line` with one blank between its words.
    fn words(line: &str) -> String {
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// At every width a row says what it says with no IP address known, and that
    /// address after the name only where all the rest of the row is whole: it is
    /// the first to go. The system, the blanks between the columns, a state's words
    /// and the end of a reason stay longer.
    #[test]
    fn the_ip_address_is_the_first_thing_a_row_gives_up() {
        let bare = |board: &Board| {
            let mut bare = board.clone();
            for row in &mut bare.rows {
                row.address.ip.clear();
            }
            bare
        };
        let mut long = named();
        long.rows[1].address = Address {
            shown: "a-host-with-a-long-name.west.example".into(),
            ip: "2001:db8:85a3:1111:2222:8a2e:370:7334".into(),
        };
        let mut marked = named();
        marked.rows[0].production = true;
        // One that fits in the column an address of another host makes.
        let mut beside = addressed();
        beside.rows[0].address = Address {
            shown: "web".into(),
            ip: "192.0.2.14".into(),
        };
        beside.rows[1].address = "2001:db8:85a3::1:7".into();
        let boards = [
            ("named", named()),
            ("long", long),
            ("marked", marked),
            ("beside", beside),
        ];
        for (what, board) in boards {
            let mut shown = 0;
            for room in 30..220 {
                let with = drawn(&board, room);
                let without = drawn(&bare(&board), room);
                let laid = |board: &Board| board.column_names(room).is_some();
                assert_eq!(laid(&board), laid(&bare(&board)), "{what} at {room}");
                for (line, (with, without)) in with.iter().zip(&without).enumerate() {
                    assert!(display_width(with) <= room, "{what} at {room}: {with:?}");
                    let row = board
                        .rows
                        .iter()
                        .find(|r| board.line_of(&r.host) == Some(line));
                    let brackets = row.map(|r| format!(" ({})", r.address.ip));
                    let Some((row, brackets)) = row.zip(brackets).filter(|(_, b)| with.contains(b))
                    else {
                        assert_eq!(words(with), words(without), "{what} at {room}");
                        continue;
                    };
                    shown += 1;
                    assert_eq!(
                        words(&with.replace(&brackets, "")),
                        words(without),
                        "{what} at {room}"
                    );
                    assert!(
                        with.contains(&row.address.shown),
                        "{what} at {room}: {with:?}"
                    );
                    assert!(
                        with.contains(&row.state.words()),
                        "{what} at {room}: {with:?}"
                    );
                    assert!(with.contains(&row.system), "{what} at {room}: {with:?}");
                    assert!(!with.contains('\u{2026}'), "{what} at {room}: {with:?}");
                }
            }
            assert!(shown > 100, "{what}: {shown} rows had one");
        }
    }

    /// A reason that just fits is cut for no other host's IP address.
    #[test]
    fn a_reason_is_whole_before_another_hosts_ip_address() {
        let mut board = named();
        let why = "can't connect: Connection refused by the jump host on the way";
        board.rows[2].state = State::Failed(why.into());
        for room in 80..160 {
            let lines = drawn(&board, room);
            let any = lines[1].contains("(192.0.2.14)");
            assert!(!any || lines[4].ends_with(why), "{room}: {lines:#?}");
            assert_eq!(any, room >= 129, "{room}: {lines:#?}");
        }
    }

    /// A name too long for the row loses its middle, as a long address does, and
    /// its IP address with it; wide, both are there.
    #[test]
    fn a_long_name_is_cut_only_once_its_ip_address_is_gone() {
        let mut board = Board::new(vec![row("gpu", true, State::NotConnected)]);
        board.rows[0].address = Address {
            shown: "a-host-with-a-long-name.west.example".into(),
            ip: "2001:db8::1:7".into(),
        };
        let name = "a-host-with-a-long-name.west.example";
        assert_eq!(
            drawn(&board, 124)[1],
            format!("  gpu    {name} (2001:db8::1:7)   not connected")
        );
        assert_eq!(
            drawn(&board, 88)[1],
            format!("  gpu    {name} (2001:db8::1:7)   not connected")
        );
        assert_eq!(
            drawn(&board, 52)[1],
            "  gpu   a-host-w...-name.west.example, not connected"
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

    /// A production host's word comes after its address, marked.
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

    /// Why a host failed shows, or that it was cut, in a window of any width: the
    /// columns before it never take all of its row.
    #[test]
    fn a_reason_is_never_left_out_without_a_sign() {
        const WHY: &str = "can't connect: Connection refused";
        let mut in_columns = 0;
        for address in ["192.0.2.31", "gpu.lab.example", "2001:db8:85a3:1111::7334"] {
            let failed = Row {
                address: address.into(),
                ..row("gpu", true, State::Failed(WHY.into()))
            };
            let mut other = failed.clone();
            other.host = "build".into();
            other.state = State::NotConnected;
            let board = Board::new(vec![other, failed]);
            for room in 40..120 {
                let lines = drawn(&board, room);
                let line = lines.iter().find(|line| line.starts_with("  gpu"));
                let line = line.expect("its row");
                let says = line.contains(WHY) || line.ends_with('…');
                assert!(says, "{room}: {line:?}");
                in_columns += usize::from(board.column_names(room).is_some());
            }
        }
        assert!(in_columns > 100, "premise: {in_columns} in columns");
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
