//! What runs on one remote host, as `Enter` on it in `Space h` lists it: each
//! program with its project, its directory and who has it.
//!
//! Pure, as `ui::remote_hosts` is. `app::remote_hosts` gathers the rows, their
//! text cleaned already, and a row is its jar's socket there.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::pager::column_names::ColumnNames;
use crate::ui::project_chips::cut;
use crate::ui::remote_hosts::cut_end;
use crate::ui::theme::Theme;
use crate::ui::{display_pad_right, display_width};

/// The fewest columns that say something of a text that is cut.
const CUT: usize = 4;

/// The names of the columns before the directory's.
pub const NAMES: [&str; 3] = ["program", "who has it", "project"];

/// One program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub socket: String,
    pub name: String,
    pub project: String,
    pub cwd: String,
    /// Who has it, in words.
    pub has: String,
    /// `Enter` does something with it.
    pub opens: bool,
}

/// The programs on `host`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Programs {
    pub host: String,
    rows: Vec<Program>,
    /// What is said with no row: that it is being asked, or why it can't tell.
    pub said: String,
}

impl Programs {
    /// `rows`, those `Enter` can open or go to first, each part by name.
    pub fn new(host: String, mut rows: Vec<Program>, said: String) -> Self {
        rows.sort_by(|a, b| (!a.opens, &a.name, &a.socket).cmp(&(!b.opens, &b.name, &b.socket)));
        Self { host, rows, said }
    }

    /// The program on `line`, the last one past the end.
    pub fn row_at(&self, line: usize) -> Option<&Program> {
        self.rows.get(line).or_else(|| self.rows.last())
    }

    pub fn line_of(&self, socket: &str) -> Option<usize> {
        self.rows.iter().position(|row| row.socket == socket)
    }

    /// The line after `line`, or before it, no further than either end.
    pub fn step(&self, line: usize, down: bool) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        let to = if down {
            line + 1
        } else {
            line.saturating_sub(1)
        };
        Some(to.min(last))
    }

    /// The columns of a program's name, of who has it and of its project in `room`,
    /// 0 for one that has no room. A few are left for the directory.
    fn widths(&self, room: usize) -> [usize; 3] {
        let widest = |text: fn(&Program) -> &String, most: usize| {
            let widths = self.rows.iter().map(|row| display_width(text(row)));
            widths.max().unwrap_or(0).min(most)
        };
        // Two before the first, and a directory cut short.
        let mut left = room.saturating_sub(2 + CUT);
        [
            (widest(|r| &r.name, (room / 3).max(12)), NAMES[0]),
            (widest(|r| &r.has, (room / 3).max(20)), NAMES[1]),
            (widest(|r| &r.project, (room / 6).max(8)), NAMES[2]),
        ]
        .map(|(wanted, name)| {
            let named = if wanted > 0 { name.len() } else { 0 };
            // Two after each.
            let width = wanted.max(named).min(left.saturating_sub(2));
            if width < wanted.min(CUT) {
                return 0;
            }
            left -= if width > 0 { width + 2 } else { 0 };
            width
        })
    }

    /// The names of the columns [`Self::lines`] has for `room`; `None` with no row,
    /// or where one is narrower than its name.
    pub fn column_names(&self, room: usize) -> Option<ColumnNames> {
        let widths = self.widths(room);
        let cut = |(width, name): (&usize, &str)| *width > 0 && *width < name.len();
        if self.rows.is_empty() || widths.iter().zip(NAMES).any(cut) {
            return None;
        }
        let cells = |width: usize| if width > 0 { width + 2 } else { 0 };
        let columns = NAMES.into_iter().zip(widths.map(cells));
        Some(ColumnNames::of(2, columns.chain([("directory", 1)])))
    }

    /// The rows drawn for `room` columns. Who has it comes before the directory,
    /// which takes what is left.
    pub fn lines(&self, room: usize, theme: &Theme) -> Vec<Line<'static>> {
        if self.rows.is_empty() {
            return vec![Line::from(Span::styled(
                cut_end(&self.said, room),
                Style::default().fg(theme.prompt_prefix),
            ))];
        }
        let widths = self.widths(room);
        let draw = |row: &Program| {
            let mut text = String::from("  ");
            for (cell, width) in [&row.name, &row.has, &row.project].into_iter().zip(widths) {
                if width > 0 {
                    text.push_str(&display_pad_right(&cut(cell, width), width));
                    text.push_str("  ");
                }
            }
            let left = room.saturating_sub(display_width(&text));
            text.push_str(&cut(&row.cwd, left));
            let style = if row.opens {
                Style::default()
            } else {
                Style::default().add_modifier(Modifier::DIM)
            };
            Line::from(Span::styled(text.trim_end().to_owned(), style))
        };
        self.rows.iter().map(draw).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(socket: &str, name: &str, has: &str, opens: bool) -> Program {
        Program {
            socket: socket.into(),
            name: name.into(),
            project: "web".into(),
            cwd: "/srv/web".into(),
            has: has.into(),
            opens,
        }
    }

    fn drawn(programs: &Programs, room: usize) -> Vec<String> {
        let lines = programs.lines(room, &Theme::default());
        lines.iter().map(ToString::to_string).collect()
    }

    /// What can be opened comes first, and nothing runs past the edge.
    #[test]
    fn the_programs_that_open_come_first() {
        let rows = vec![
            row("c", "make", "started from elsewhere", false),
            row("b", "claude@gpu", "no tab has it", true),
            row("a", "claude@gpu", "in a tab here", true),
        ];
        let programs = Programs::new("gpu".into(), rows, String::new());
        assert_eq!(
            drawn(&programs, 80),
            [
                "  claude@gpu  in a tab here           web      /srv/web",
                "  claude@gpu  no tab has it           web      /srv/web",
                "  make        started from elsewhere  web      /srv/web",
            ]
        );
        let names = programs.column_names(80).map(|n| n.line(0, 80).to_string());
        assert_eq!(
            names.as_deref(),
            Some("  program     who has it              project  directory")
        );
        assert_eq!(programs.line_of("c"), Some(2));
        assert_eq!(programs.step(2, true), Some(2));
        assert_eq!(programs.step(0, false), Some(0));
        for line in drawn(&programs, 40) {
            assert!(display_width(&line) <= 40, "{line:?}");
        }
    }

    /// However narrow, a row ends at the edge, and one with no room for its directory
    /// shows that there is one.
    #[test]
    fn a_narrow_row_keeps_its_directory() {
        let mut wide = row("a", "claude@gpu", "in a tab in web-service", true);
        wide.project = "web-service".into();
        let programs = Programs::new("gpu".into(), vec![wide], String::new());
        for room in 4..100 {
            let line = drawn(&programs, room).remove(0);
            assert!(display_width(&line) <= room, "{room}: {line:?}");
            if room >= 24 {
                assert!(line.contains("  claude@gpu  i"), "{room}: {line:?}");
                assert!(line.contains("  /"), "{room}: {line:?}");
            }
        }
    }

    /// With nothing to list the reason is the one line, and no row is stepped to.
    #[test]
    fn an_empty_list_says_why() {
        let programs = Programs::new("gpu".into(), Vec::new(), "asking gpu".into());
        assert_eq!(drawn(&programs, 80), ["asking gpu"]);
        assert_eq!(programs.step(0, true), None);
        assert!(programs.row_at(0).is_none());
    }

    /// A reason with no room for all of it shows that it was cut, and so does a
    /// directory.
    #[test]
    fn what_is_cut_says_so() {
        let said = "buildbox can't tell what runs there: no answer within 15 s";
        let programs = Programs::new("buildbox".into(), Vec::new(), said.into());
        assert!(drawn(&programs, 52)[0].contains('…'));
        let rows = vec![row("a", "claude@gpu", "no tab has it", true)];
        let programs = Programs::new("gpu".into(), rows, String::new());
        assert!(drawn(&programs, 38)[0].contains('…'));
    }
}
