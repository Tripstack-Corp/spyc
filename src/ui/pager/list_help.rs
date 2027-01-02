//! A list's own help (`H`): what the list shows, what its columns and marks
//! mean and what each of its keys does.
//!
//! The keys are the ones in the list's header, each with its sentence in
//! [`super::list_keys`], so the help can't miss one. What is here is what no
//! key says. It is laid out for the columns it has, and again when they change.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::PagerView;
use super::list_keys::{ListKey, ListKeys, MOVE};
use crate::ui::theme::Theme;
use crate::ui::wrap::word_wrap_ranges;
use crate::ui::{display_pad_right, display_width};

/// What a help says of its list beside the keys.
#[derive(Debug, PartialEq, Eq)]
pub struct About {
    title: &'static str,
    /// What the list shows, in a few sentences.
    shows: &'static str,
    /// Each column or mark, by its name or as it is drawn, and what it means.
    parts: &'static [(&'static str, &'static str)],
    /// Keys of the list that its header leaves out.
    more: &'static [ListKey],
}

pub const HOSTS: About = About {
    title: "Help: remote hosts",
    shows: "This project's remote hosts, then the others spyc knows. Opening the list connects \
            to none of them.",
    parts: &[
        ("host", "The name you gave the host."),
        (
            "address",
            "The host name you gave, or that your ssh configuration has, then the IP address ssh \
             goes to in brackets, where there is room. A host given by its IP address shows that.",
        ),
        (
            "production",
            "You marked it as a production host, so spyc asks before it disconnects it.",
        ),
        (
            "state",
            "Whether the host is connected. A lost one had a tab open as its connection broke, \
             and spyc tries it again. A failed one says why.",
        ),
        (
            "tabs",
            "How many tabs of this project are on the host. 1 in web is one of another project, \
             called web.",
        ),
        (
            "other programs",
            "How many programs spyc started on the host have no tab here. Another session or \
             another machine may have them, or nobody. Enter lists them. In a narrow window it \
             says 3 programs without a tab here.",
        ),
        (
            "system",
            "The host's system and processor, once it is connected.",
        ),
    ],
    more: &[MOVE],
};

pub const PROGRAMS: About = About {
    title: "Help: programs on a host",
    shows: "The programs spyc started on this host, from here or from elsewhere. Those that \
            Enter can open come first, and the others are dim.",
    parts: &[
        ("program", "The name of its tab, or else its command."),
        (
            "who has it",
            "Where the program is open. With in a tab here, or in a tab in web, a project of \
             that name, Enter goes to that tab. With no tab has it, Enter opens it in one. \
             With open in another spyc, Enter brings that session's tabs here. With other \
             words, Enter says why it can't open it.",
        ),
        ("project", "The project it was started in."),
        ("directory", "The directory it was started in."),
    ],
    more: &[MOVE],
};

pub const PROJECTS: About = About {
    title: "Help: projects",
    shows: "The open projects in their order. Under them, dim, are the ones you closed lately.",
    parts: &[
        ("[1]", "The number that picks the row."),
        (
            "\u{25a0} \u{25cf} \u{25cb}",
            "What the project's agents need most: a red \u{25a0} needs you, a teal \u{25a0} has \
             finished, a \u{25cf} works and a \u{25cb} waits for its own background work. With no \
             colours, \u{25ca} has finished.",
        ),
        (
            "2 tabs",
            "How many tabs the project has, or had as it was closed.",
        ),
        ("\u{2190} current", "The project you are in."),
        ("closed 2h", "How long ago the project was closed."),
        ("/src/web", "The project's home."),
    ],
    more: &[],
};

pub const AGENTS: About = About {
    title: "Help: agents",
    shows: "Every agent of every open project, those that need you first. Under them are the \
            threads on the board of the project you are in: a post, and the answers to it.",
    parts: &[
        (
            "\u{25a0} \u{25cf} \u{25cb}",
            "A red \u{25a0} needs you, a teal \u{25a0} has finished, a \u{25cf} works and a \
             \u{25cb} waits for its own background work. A \u{2715} is a program that reported \
             an error. With no colours, \u{25ca} has finished.",
        ),
        ("\u{25b2}", "The tab is on a production host."),
        ("agent", "The name of the agent's tab."),
        (
            "tab",
            "Where the agent is: web:2 is tab 2 of the project web.",
        ),
        ("for", "How long the agent has been in its state."),
        (
            "state",
            "What the agent does or needs. After it come its git branch and its last post.",
        ),
        (
            "says: asks:",
            "What follows is the agent's own words. You answer a question in its tab.",
        ),
        ("#3", "The number of a thread's first post."),
        ("age", "How long ago the thread was last posted in."),
        ("by", "The agent that began the thread, and its tab."),
        (
            "kind",
            "Whether the first post is a question, a result or progress.",
        ),
        ("title", "The title of the first post."),
        (
            "answers",
            "How many answers the thread has, after the pages of a long first post. A stopped \
             thread takes no more.",
        ),
    ],
    more: &[MOVE],
};

pub const THREAD: About = About {
    title: "Help: a thread",
    shows: "One thread on the project's board: its first post, then each answer, the oldest \
            first. A long text shows only its start here.",
    parts: &[
        (
            "#3",
            "The number of a post. After it come its time, its kind and the agent that wrote it.",
        ),
        (
            "says: asks:",
            "The title of the post, in the agent's words.",
        ),
        ("\u{2502}", "The text of the post, in the agent's words."),
        (">", "The row goes on from the one above."),
    ],
    more: &[MOVE],
};

pub const WORKTREES: About = About {
    title: "Help: git worktrees",
    shows: "The worktrees of this repository: the main one, then the others, the one updated \
            last first. The column you are in goes to the one you choose.",
    parts: &[
        ("[1]", "The number to type before Enter."),
        ("branch", "The branch that is checked out there."),
        ("commit", "The commit it is on, in short."),
        (
            "updated",
            "When a file git doesn't ignore last changed there, and how long ago. A \u{2026} is \
             still being looked up, a ? couldn't be, and a \u{2014} has no directory.",
        ),
        (
            "folder",
            "Where the worktree is. \u{2190} current is the one that the column you are in is at \
             the top of.",
        ),
    ],
    more: &[],
};

pub const SESSIONS: About = About {
    title: "Help: sessions",
    shows: "The sessions spyc saved, the last one first. A restored session has its projects \
            and tabs back.",
    parts: SESSION_PARTS,
    more: &[],
};

const SESSION_PARTS: &[(&str, &str)] = &[
    ("[1]", "The number that picks the row."),
    ("session", "The name of the session."),
    (
        "status",
        "A session is checking until spyc knows which of its programs still run, and \
         running when another spyc has it. With no answer, one of its programs didn't say.",
    ),
    ("saved", "How long ago the session was saved."),
    (
        "project",
        "The project's directory, its tabs and its agents' conversations, or the names of \
         several projects.",
    ),
];

pub const SESSION_COMING: About = About {
    title: "Help: a session on its way",
    shows: "The session you chose. spyc looks at which of its programs still run, and then \
            restores it by itself.",
    parts: SESSION_PARTS,
    more: &[],
};

pub const SESSION_GOES_ON: About = About {
    title: "Help: a session on its way",
    shows: "The session you chose, which was saved again while spyc waited for a disk. spyc \
            looks at which of its programs still run, and then restores it by itself. Esc and \
            ^C don't stop it.",
    parts: SESSION_PARTS,
    more: &[],
};

pub const SESSION_WAITS: About = About {
    title: "Help: a session that waits for a disk",
    shows: "The session you chose, and the folders of it whose disk hasn't answered yet. spyc \
            restores it by itself once they all have. Esc or ^C restores it without them: a \
            list there fills once its disk answers, and a tab there that no longer runs stays \
            saved, unopened.",
    parts: &[],
    more: &[],
};

pub const HISTORY: About = About {
    title: "Help: command history",
    shows: "The commands you ran, the last one first. You can change the highlighted one before \
            you run it, with the keys of vi.",
    parts: &[("1", "The number of the command in the list.")],
    more: &[],
};

pub const JUMPS: About = About {
    title: "Help: jump history",
    shows: "The directories you went to with J, the last one first.",
    parts: &[("1", "The number of the directory in the list.")],
    more: &[],
};

/// The names of the columns of `W l`'s rows, after their numbers.
pub const WORKTREE_NAMES: [&str; 4] = ["branch", "commit", "updated", "folder"];

/// The names of the columns of `spyc -r`'s rows, after their numbers.
pub const SESSION_NAMES: [&str; 4] = ["session", "status", "saved", "project"];

/// The blanks before a name, and between it and what is said of it.
const BEFORE: usize = 2;
const BETWEEN: usize = 2;

/// The help of the list that has `keys`, in `room` columns.
pub fn build(keys: ListKeys, room: usize, theme: &Theme) -> PagerView {
    let mut view = PagerView::new_styled(keys.about().title, lines(keys, room, theme));
    view.help_of = Some(keys);
    view.show_line_numbers = false;
    view.no_history = true;
    view.wrap = false;
    view
}

fn lines(keys: ListKeys, room: usize, theme: &Theme) -> Vec<Line<'static>> {
    let about = keys.about();
    let section = Style::default()
        .fg(theme.status_user)
        .add_modifier(Modifier::BOLD);
    let plain = Style::default().fg(theme.status_path);
    let mut lines: Vec<Line<'static>> = wrapped(about.shows, room)
        .map(|row| Line::from(Span::styled(row, plain)))
        .collect();
    let all = keys.with_more(about.more);
    let keys: Vec<(&str, &str)> = all.iter().map(|key| (key.key, key.help)).collect();
    for (title, rows) in [("Columns and marks", about.parts), ("Keys", &keys[..])] {
        if rows.is_empty() {
            continue;
        }
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(title, section)));
        let widest = rows.iter().map(|(name, _)| display_width(name)).max();
        let widest = widest.unwrap_or(0);
        for (name, says) in rows {
            named(name, widest, says, room, theme, &mut lines);
        }
    }
    lines.push(Line::default());
    let ends = "H again shows the keys of every pager. Esc or q gives the list back.";
    lines.extend(wrapped(ends, room).map(|row| Line::from(Span::styled(row, plain))));
    lines
}

/// `name`, bold, then `says` beside it in rows of its own columns.
fn named(
    name: &str,
    widest: usize,
    says: &str,
    room: usize,
    theme: &Theme,
    lines: &mut Vec<Line<'static>>,
) {
    let bold = Style::default().fg(theme.pick).add_modifier(Modifier::BOLD);
    let plain = Style::default().fg(theme.status_path);
    let left = room.saturating_sub(BEFORE + widest + BETWEEN);
    for (n, row) in wrapped(says, left).enumerate() {
        let name = if n == 0 { name } else { "" };
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(BEFORE)),
            Span::styled(display_pad_right(name, widest), bold),
            Span::raw(" ".repeat(BETWEEN)),
            Span::styled(row, plain),
        ]));
    }
}

/// `text` in rows of `room` columns, parted between words.
fn wrapped(text: &str, room: usize) -> impl Iterator<Item = String> {
    let rows = word_wrap_ranges(text, room.max(8));
    rows.into_iter()
        .map(move |(from, to)| text[from..to].to_owned())
}

/// The columns a view of its size and frame has for text in a terminal of `area`.
fn room(area: Rect, view: &PagerView) -> usize {
    let frame = super::pager_inner_area(area, view);
    let border = if view.is_borderless() { 0 } else { 2 };
    usize::from(frame.width.saturating_sub(border))
}

impl PagerView {
    /// The help of the list that has `keys`, for a terminal of `area`.
    pub fn list_help(keys: ListKeys, area: Rect, theme: &Theme) -> Self {
        let as_wide = Self::new_plain("", Vec::new());
        build(keys, room(area, &as_wide), theme)
    }

    /// Lay a list's help out again for a terminal of `area`.
    pub fn fit_list_help(&mut self, area: Rect, theme: &Theme) {
        if let Some(keys) = self.help_of {
            self.lines = lines(keys, room(area, self), theme).into();
            self.find_matches_again();
            self.clamp_state_to_lines();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::list_keys::ALL;
    use super::*;

    fn text(keys: ListKeys, room: usize) -> Vec<String> {
        let view = build(keys, room, &Theme::default());
        view.lines.iter().map(ToString::to_string).collect()
    }

    /// Every key of every list, whichever row it is on, is in the list's help
    /// with its sentence, and nothing there is wider than the help.
    #[test]
    fn a_help_has_every_key_with_a_sentence() {
        for keys in ALL {
            let help = text(keys, 500);
            let sets = keys.sets();
            assert!(!sets.is_empty() && !keys.about().shows.is_empty());
            for key in sets.iter().copied().flatten().chain(keys.about().more) {
                let is_its = |line: &&String| {
                    let rest = line
                        .strip_prefix("  ")
                        .and_then(|l| l.strip_prefix(key.key));
                    rest.is_some_and(|rest| rest.starts_with("  ") && rest.trim() == key.help)
                };
                let found = help.iter().filter(is_its).count();
                assert_eq!(found, 1, "{key:?} in {help:#?}");
            }
            for width in [34, 52, 86] {
                for line in text(keys, width) {
                    assert!(display_width(&line) <= width, "{width}: {line:?}");
                }
            }
        }
    }

    /// What a help says are sentences.
    #[test]
    fn a_help_is_in_sentences() {
        for keys in ALL {
            let about = keys.about();
            let of_keys = keys.sets().iter().copied().flatten().map(|key| key.help);
            let of_parts = about.parts.iter().map(|(_, says)| *says);
            for says in of_keys.chain(of_parts).chain([about.shows]) {
                assert!(says.ends_with('.') && says.contains(' '), "{says:?}");
                assert!(!says.contains("  "), "{says:?}");
            }
        }
    }

    /// What a help says of a list's words is so: a program in another project's tab
    /// is gone to as well, only a connected host lists its programs, and the mark on
    /// a worktree is for a column at the top of it.
    #[test]
    fn a_help_says_what_the_list_does() {
        for (keys, says) in [
            (ListKeys::PROGRAMS, "in a tab in web"),
            (ListKeys::HOSTS, "the programs on a connected host"),
            (ListKeys::WORKTREES, "at the top of"),
        ] {
            let help = text(keys, 500).join("\n");
            assert!(help.contains(says), "no {says:?} in\n{help}");
        }
    }

    /// A list's column names are in its help.
    #[test]
    fn a_help_explains_every_named_column() {
        use crate::ui::{agent_board, remote_hosts, remote_programs};
        let mut checked = 0;
        for (about, names) in [
            (&HOSTS, &remote_hosts::NAMES[..]),
            (&PROGRAMS, &remote_programs::NAMES[..]),
            (&AGENTS, &agent_board::NAMES[..]),
            (&AGENTS, &agent_board::threads::NAMES[..]),
            (&WORKTREES, &WORKTREE_NAMES[..]),
            (&SESSIONS, &SESSION_NAMES[..]),
        ] {
            for name in names.iter().filter(|name| !name.is_empty()) {
                let has = about.parts.iter().any(|(part, _)| part == name);
                assert!(has, "{}: no {name:?}", about.title);
                checked += 1;
            }
        }
        assert!(checked > 20, "premise: {checked} names");
    }
}
