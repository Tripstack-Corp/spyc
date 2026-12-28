//! What a menu says above its rows: who claimed the entry (#2819), under a
//! heading, one line for each agent and a rule before the rows. Each line that
//! goes to an agent is an entry of the menu, the first of them; a heading and
//! the rule are none, so the keys pass over them and a click there does
//! nothing.
//!
//! No line wraps. In a narrow box the agents' names are cut first, down to
//! [`NAME_LEAST`] columns, then the times go, then what each agent does.

use crate::ui::{display_truncate, display_truncate_tail, display_width};

/// The columns before a line's key, and between its parts.
const INDENT: usize = 4;
const AFTER_KEY: usize = 2;
const AFTER_NAME: usize = 3;

/// The most columns a name takes, and the fewest it is cut to while something
/// after it can go instead.
const NAME_MOST: usize = 36;
const NAME_LEAST: usize = 12;

/// The most columns a line of paths asks for, and the most paths it names.
const PATHS_MOST: usize = 60;
const PATHS_NAMED: usize = 3;

/// What an agent's line says after its name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// `3 files`, of a directory.
    pub count: Option<String>,
    /// `editing`.
    pub intent: String,
    /// `2 h ago`; `None` where the claim has no time.
    pub since: Option<String>,
}

impl Facts {
    /// The facts in words, less the `gone` that go first.
    fn words(&self, gone: usize) -> String {
        let intent = (gone < 2).then_some(self.intent.as_str());
        let since = self.since.as_deref().filter(|_| gone < 1);
        let said = [self.count.as_deref(), intent, since];
        let said: Vec<&str> = said.into_iter().flatten().collect();
        said.join(" · ")
    }
}

/// A line above a menu's rows. `entry` is the menu's entry it fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadLine {
    Heading(&'static str),
    Agent {
        entry: usize,
        name: String,
        facts: Facts,
    },
    /// What the agent of the line before claimed.
    Paths {
        entry: usize,
        paths: Vec<String>,
    },
    More {
        entry: usize,
        words: String,
    },
    Rule,
}

impl HeadLine {
    const fn entry(&self) -> Option<usize> {
        match self {
            Self::Heading(_) | Self::Rule => None,
            Self::Agent { entry, .. } | Self::Paths { entry, .. } | Self::More { entry, .. } => {
                Some(*entry)
            }
        }
    }
}

/// How a part of a line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Plain,
    Key,
    Dim,
}

/// A line as it is drawn, as wide as the box is inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadRow {
    pub entry: Option<usize>,
    pub parts: Vec<(Part, String)>,
}

/// How many of a menu's first entries `head` has.
pub fn entries(head: &[HeadLine]) -> usize {
    let last = head.iter().filter_map(HeadLine::entry).max();
    last.map_or(0, |last| last + 1)
}

/// The columns before a name, with keys `key_w` wide.
const fn lead(key_w: usize) -> usize {
    if key_w == 0 {
        INDENT
    } else {
        INDENT + key_w + AFTER_KEY
    }
}

/// The width of the widest of `head`'s names, uncut, and of what follows it
/// with `gone` facts gone.
fn widths(head: &[HeadLine], gone: usize) -> (usize, usize) {
    let each = head.iter().filter_map(|line| match line {
        HeadLine::Agent { name, facts, .. } => {
            Some((display_width(name), display_width(&facts.words(gone))))
        }
        _ => None,
    });
    each.fold((0, 0), |(name, rest), (n, r)| {
        (name.max(n.min(NAME_MOST)), rest.max(r))
    })
}

fn key_width(keys: &[&str]) -> usize {
    keys.iter().map(|k| display_width(k)).max().unwrap_or(0)
}

/// The columns `head` asks for, with its entries' `keys`.
pub fn wanted(head: &[HeadLine], keys: &[&str]) -> usize {
    let lead = lead(key_width(keys));
    let (name, rest) = widths(head, 0);
    let after = if rest == 0 { 0 } else { AFTER_NAME + rest };
    let each = head.iter().map(|line| match line {
        HeadLine::Heading(words) => display_width(words) + 2,
        HeadLine::Agent { .. } => lead + name + after + 1,
        HeadLine::Paths { paths, .. } => {
            lead + display_width(&some_paths(paths, PATHS_NAMED)).min(PATHS_MOST) + 1
        }
        HeadLine::More { words, .. } => lead + display_width(words) + 1,
        HeadLine::Rule => 0,
    });
    each.max().unwrap_or(0)
}

/// The first `n` of `paths`, and how many more there are.
fn some_paths(paths: &[String], n: usize) -> String {
    let n = n.min(paths.len());
    let named = paths[..n].join(", ");
    match paths.len() - n {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// Says that what stood here is cut.
const CUT: &str = "…";

/// `text` in `room` columns, its end cut.
fn cut_end(text: &str, room: usize) -> String {
    if display_width(text) <= room || room == 0 {
        return display_truncate(text, room).to_owned();
    }
    format!("{}{CUT}", display_truncate(text, room - 1))
}

/// `path` in `room` columns, cut before its end, which names the file.
fn cut_path(path: &str, room: usize) -> String {
    if display_width(path) <= room || room == 0 {
        return display_truncate(path, room).to_owned();
    }
    let start = display_truncate(path, (room - 1) / 3);
    let end = display_truncate_tail(path, room - 1 - display_width(start));
    format!("{start}{CUT}{end}")
}

/// `paths` in `room` columns: as many as fit, at least one, that one cut.
fn fit_paths(paths: &[String], room: usize) -> String {
    let fits = (1..=PATHS_NAMED).rev().map(|n| some_paths(paths, n));
    let fits = fits.into_iter().find(|text| display_width(text) <= room);
    fits.unwrap_or_else(|| {
        let after = some_paths(paths, 1).split_off(paths.first().map_or(0, String::len));
        let first = paths.first().map_or("", String::as_str);
        let left = room.saturating_sub(display_width(&after));
        cut_end(&format!("{}{after}", cut_path(first, left)), room)
    })
}

/// `head`'s lines in `width` columns, its entries' keys being `keys`.
pub fn lay_out(head: &[HeadLine], keys: &[&str], width: usize) -> Vec<HeadRow> {
    let key_w = key_width(keys);
    let lead = lead(key_w);
    let room = width.saturating_sub(lead + 1);
    let fitted = (0..3).find_map(|gone| {
        let (name, rest) = widths(head, gone);
        let after = if rest == 0 { 0 } else { AFTER_NAME + rest };
        let left = room.checked_sub(after)?;
        (left >= name.min(NAME_LEAST)).then_some((name.min(left), Some(gone)))
    });
    let (name_w, gone) = fitted.unwrap_or((room, None));
    let row = |line: &HeadLine| {
        let parts = match line {
            HeadLine::Heading(words) => vec![(Part::Plain, format!(" {words}"))],
            HeadLine::Agent { entry, name, facts } => {
                let key = keys.get(*entry).copied().unwrap_or_default();
                let indent = lead - if key_w == 0 { 0 } else { key_w + AFTER_KEY };
                let before = " ".repeat(indent + key_w - display_width(key));
                let gap = " ".repeat(lead - indent - key_w);
                let name = cut_end(name, name_w);
                let pad = " ".repeat(name_w - display_width(&name) + AFTER_NAME);
                vec![
                    (Part::Key, format!("{before}{key}{gap}")),
                    (Part::Plain, name),
                    (
                        Part::Dim,
                        gone.map_or_default(|gone| format!("{pad}{}", facts.words(gone))),
                    ),
                ]
            }
            HeadLine::Paths { paths, .. } => {
                vec![(
                    Part::Dim,
                    format!("{}{}", " ".repeat(lead), fit_paths(paths, room)),
                )]
            }
            HeadLine::More { words, .. } => {
                vec![(Part::Plain, format!("{}{words}", " ".repeat(lead)))]
            }
            HeadLine::Rule => {
                vec![(
                    Part::Dim,
                    format!(" {}", "─".repeat(width.saturating_sub(2))),
                )]
            }
        };
        HeadRow {
            entry: line.entry(),
            parts: filled(parts, width),
        }
    };
    head.iter().map(row).collect()
}

/// `parts` cut or padded to `width` columns.
fn filled(parts: Vec<(Part, String)>, width: usize) -> Vec<(Part, String)> {
    let mut left = width;
    let mut out: Vec<(Part, String)> = Vec::with_capacity(parts.len() + 1);
    for (part, text) in parts {
        let text = display_truncate(&text, left).to_owned();
        left -= display_width(&text);
        out.push((part, text));
    }
    out.push((Part::Plain, " ".repeat(left)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(entry: usize, name: &str, intent: &str, since: &str) -> HeadLine {
        HeadLine::Agent {
            entry,
            name: name.to_owned(),
            facts: Facts {
                count: None,
                intent: intent.to_owned(),
                since: Some(since.to_owned()),
            },
        }
    }

    fn text(rows: &[HeadRow]) -> Vec<String> {
        let line = |row: &HeadRow| {
            row.parts
                .iter()
                .map(|(_, t)| t.as_str())
                .collect::<String>()
        };
        rows.iter()
            .map(|row| line(row).trim_end().to_owned())
            .collect()
    }

    /// The name is cut first, then the time goes, then the intent, on every
    /// line at once, and no line is ever wider than the box.
    #[test]
    fn a_narrow_line_loses_its_name_then_its_time_then_its_intent() {
        let head = [
            HeadLine::Heading("Claimed by:"),
            agent(0, "a_long_campaign_name", "editing", "2 weeks ago"),
            agent(1, "claude", "merging", "3 min ago"),
        ];
        let keys = ["^a 1", ""];
        let at = |w| text(&lay_out(&head, &keys, w));
        assert_eq!(wanted(&head, &keys), 55);
        assert_eq!(
            at(55),
            [
                " Claimed by:",
                "    ^a 1  a_long_campaign_name   editing · 2 weeks ago",
                "          claude                 merging · 3 min ago",
            ]
        );
        assert_eq!(
            at(47)[1..],
            [
                "    ^a 1  a_long_camp…   editing · 2 weeks ago",
                "          claude         merging · 3 min ago",
            ]
        );
        assert_eq!(at(46)[1], "    ^a 1  a_long_campaign_name   editing");
        assert_eq!(at(32)[1], "    ^a 1  a_long_campaign_name");
        assert_eq!(at(18)[1], "    ^a 1  a_long…");
        for w in 0..80 {
            for row in lay_out(&head, &keys, w) {
                let drawn: usize = row.parts.iter().map(|(_, t)| display_width(t)).sum();
                assert_eq!(drawn, w);
            }
        }
    }

    /// As many paths as fit, up to three, and how many more there are.
    #[test]
    fn paths_are_cut_to_a_few() {
        let paths: Vec<String> = ["a.rs", "deep/b.rs", "c.rs", "d.rs", "e.rs"]
            .map(String::from)
            .into();
        assert_eq!(fit_paths(&paths, 60), "a.rs, deep/b.rs, c.rs and 2 more");
        assert_eq!(fit_paths(&paths, 30), "a.rs, deep/b.rs and 3 more");
        assert_eq!(fit_paths(&paths, 20), "a.rs and 4 more");
        assert_eq!(fit_paths(&paths[1..2], 9), "deep/b.rs");
        assert_eq!(fit_paths(&paths[1..2], 7), "de…b.rs");
        for room in 0..40 {
            assert!(display_width(&fit_paths(&paths, room)) <= room);
        }
    }
}
