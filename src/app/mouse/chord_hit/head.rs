//! What a menu says above its rows: who claimed the entry (#2819), under a
//! heading, one line for each agent and a rule before the rows. Each line that
//! goes to an agent is an entry of the menu, the first of them; a heading and
//! the rule are none, so the keys pass over them and a click there does
//! nothing.
//!
//! On a short screen the lines give way to the menu's rows, in the steps
//! [`forms`] has, and where none has room the box's border says it
//! ([`super::border`]).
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
    /// How many more agents there are; with none, it is here for when some lose
    /// their lines, and isn't drawn.
    More {
        entry: usize,
        more: usize,
    },
    /// A heading and its first agent, and the entry that is on `more` others.
    Short {
        heading: &'static str,
        entry: usize,
        name: String,
        more: Option<(usize, usize)>,
    },
    Rule,
    /// A row below the rule that drops an agent's claims once asked (#2818).
    /// On a short screen it gives way once the paths have, before any agent
    /// is counted.
    Drop {
        entry: usize,
        label: String,
    },
}

impl HeadLine {
    /// The entry the line fires, the last where it has two.
    fn entry(&self) -> Option<usize> {
        match self {
            Self::Heading(_) | Self::Rule => None,
            Self::Short { entry, more, .. } => Some(more.map_or(*entry, |(more, _)| more)),
            Self::Agent { entry, .. }
            | Self::Paths { entry, .. }
            | Self::More { entry, .. }
            | Self::Drop { entry, .. } => Some(*entry),
        }
    }
}

/// The headings: of claims on the entry itself, and on something in it.
pub const ON_IT: &str = "Claimed by:";
pub const INSIDE: &str = "Claimed inside by:";

/// How a part of a line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Plain,
    Key,
    Dim,
}

/// A part of a line, and the menu's entry it fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadPart {
    pub entry: Option<usize>,
    pub part: Part,
    pub text: String,
}

/// A line as it is drawn, as wide as the box is inside, or the box's border.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadRow {
    pub parts: Vec<HeadPart>,
}

impl HeadRow {
    /// The entry drawn `col` columns into the line.
    pub fn entry_at(&self, col: usize) -> Option<usize> {
        let mut end = 0;
        let mut parts = self.parts.iter();
        let part = parts.find(|part| {
            end += display_width(&part.text);
            col < end
        });
        part?.entry
    }
}

fn and_more(more: usize) -> String {
    format!("and {more} more")
}

/// What `head` has under one heading.
struct Group<'a> {
    heading: &'static str,
    agents: Vec<&'a HeadLine>,
    /// How many more there are, after the entry that is on those.
    more: Option<(usize, usize)>,
}

fn groups(head: &[HeadLine]) -> Vec<Group<'_>> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    for line in head {
        match (line, groups.last_mut()) {
            (HeadLine::Heading(heading), _) => groups.push(Group {
                heading,
                agents: Vec::new(),
                more: None,
            }),
            (HeadLine::Agent { .. }, Some(group)) => group.agents.push(line),
            (HeadLine::More { entry, more }, Some(group)) => group.more = Some((*entry, *more)),
            _ => {}
        }
    }
    groups
}

/// The lines `head` may be drawn as, the tallest first: whole, without the
/// paths, without the rows that drop a claim where it has them, with the agents
/// after the first counted, with a line for a heading, that without the rule,
/// and last the first heading's line alone.
pub fn forms(head: &[HeadLine]) -> Vec<Vec<HeadLine>> {
    if head.is_empty() {
        return Vec::new();
    }
    let is_more = |line: &&HeadLine| !matches!(line, HeadLine::More { more: 0, .. });
    let whole: Vec<HeadLine> = head.iter().filter(is_more).cloned().collect();
    let is_kept = |line: &&HeadLine| !matches!(line, HeadLine::Paths { .. });
    let brief: Vec<HeadLine> = whole.iter().filter(is_kept).cloned().collect();
    let is_drop = |line: &HeadLine| matches!(line, HeadLine::Drop { .. });
    let bare: Vec<HeadLine> = brief.iter().filter(|l| !is_drop(l)).cloned().collect();
    let mut tallest = vec![whole];
    if bare.len() < brief.len() {
        tallest.extend([brief, bare]);
    } else {
        tallest.push(brief);
    }
    let (mut counted, mut short) = (Vec::new(), Vec::new());
    for Group {
        heading,
        agents,
        more,
    } in groups(head)
    {
        let Some(first @ HeadLine::Agent { entry, name, .. }) = agents.first() else {
            continue;
        };
        let more = more.map(|(entry, more)| (entry, more + agents.len() - 1));
        let more = more.filter(|(_, more)| *more > 0);
        counted.extend([HeadLine::Heading(heading), (*first).clone()]);
        counted.extend(more.map(|(entry, more)| HeadLine::More { entry, more }));
        short.push(HeadLine::Short {
            heading,
            entry: *entry,
            name: name.clone(),
            more,
        });
    }
    let first = short.iter().take(1).cloned().collect();
    let mut ruled = short.clone();
    if head.contains(&HeadLine::Rule) {
        counted.push(HeadLine::Rule);
        ruled.push(HeadLine::Rule);
    }
    tallest.extend([counted, ruled, short, first]);
    tallest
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
        HeadLine::More { more, .. } => lead + display_width(&and_more(*more)) + 1,
        HeadLine::Drop { label, .. } => lead + display_width(label) + 1,
        HeadLine::Short {
            heading,
            entry,
            name,
            more,
        } => {
            let (before, after) = around_name(heading, keys.get(*entry).copied(), *more);
            let around = display_width(&format!("{before}{after}"));
            // The key has a space after it.
            around + 1 + display_width(name).min(NAME_MOST) + 1
        }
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
pub(super) fn cut_end(text: &str, room: usize) -> String {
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

/// What a [`HeadLine::Short`] has before its agent's name, less the space that
/// ends it, and after it.
fn around_name(heading: &str, key: Option<&str>, more: Option<(usize, usize)>) -> (String, String) {
    let key = key.filter(|key| !key.is_empty());
    let key = key.map_or_else(String::new, |key| format!(" {key}"));
    let after = more.map_or_else(String::new, |(_, more)| format!(" {}", and_more(more)));
    (format!(" {heading}{key}"), after)
}

/// A [`HeadLine::Short`] in `width` columns: its name gives way.
fn short_line(
    (heading, entry, name): (&str, usize, &str),
    key: Option<&str>,
    more: Option<(usize, usize)>,
    width: usize,
) -> Vec<HeadPart> {
    let part = |entry, part, text| HeadPart { entry, part, text };
    let (before, after) = around_name(heading, key, more);
    let room = width.saturating_sub(display_width(&before) + display_width(&after) + 2);
    let mut parts = vec![part(None, Part::Plain, format!(" {heading} "))];
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        parts.push(part(Some(entry), Part::Key, format!("{key} ")));
    }
    let name = cut_end(name, room.min(NAME_MOST));
    parts.push(part(Some(entry), Part::Plain, name));
    if let Some((entry, more)) = more {
        parts.push(part(None, Part::Plain, " ".to_owned()));
        parts.push(part(Some(entry), Part::Plain, and_more(more)));
    }
    parts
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
            HeadLine::Short {
                heading,
                entry,
                name,
                more,
            } => {
                let key = keys.get(*entry).copied();
                let parts = short_line((heading, *entry, name), key, *more, width);
                return HeadRow {
                    parts: filled(parts, None, width),
                };
            }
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
            HeadLine::More { more, .. } => {
                let words = and_more(*more);
                vec![(Part::Plain, format!("{}{words}", " ".repeat(lead)))]
            }
            HeadLine::Drop { label, .. } => {
                vec![(Part::Plain, format!("{}{label}", " ".repeat(lead)))]
            }
            HeadLine::Rule => {
                vec![(
                    Part::Dim,
                    format!(" {}", "─".repeat(width.saturating_sub(2))),
                )]
            }
        };
        let entry = line.entry();
        let parts = parts.into_iter();
        let parts = parts.map(|(part, text)| HeadPart { entry, part, text });
        HeadRow {
            parts: filled(parts.collect(), entry, width),
        }
    };
    head.iter().map(row).collect()
}

/// `parts` cut or padded to `width` columns, the padding being `entry`'s.
fn filled(parts: Vec<HeadPart>, entry: Option<usize>, width: usize) -> Vec<HeadPart> {
    let mut left = width;
    let mut out: Vec<HeadPart> = Vec::with_capacity(parts.len() + 1);
    for it in parts {
        let text = display_truncate(&it.text, left).to_owned();
        left -= display_width(&text);
        out.push(HeadPart { text, ..it });
    }
    let text = " ".repeat(left);
    let part = Part::Plain;
    out.push(HeadPart { entry, part, text });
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
                .map(|part| part.text.as_str())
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
                let drawn: usize = row.parts.iter().map(|part| display_width(&part.text)).sum();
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

    /// The one line cuts its name, never the count, and tells the agent's
    /// columns from the count's.
    #[test]
    fn the_one_line_has_an_entry_for_each_part() {
        let head = [HeadLine::Short {
            heading: "Claimed by:",
            entry: 0,
            name: "a_long_campaign_name".to_owned(),
            more: Some((3, 2)),
        }];
        let keys = ["^a 1", "", "", ""];
        let all = " Claimed by: ^a 1 a_long_campaign_name and 2 more";
        assert_eq!(wanted(&head, &keys), all.len() + 1);
        assert_eq!(text(&lay_out(&head, &keys, all.len() + 1)), [all]);
        let cut = lay_out(&head, &keys, 40);
        let line = " Claimed by: ^a 1 a_long_ca… and 2 more";
        assert_eq!(text(&cut), [line]);
        assert_eq!(entries(&head), 4);
        let at = |words: &str| display_width(&line[..line.find(words).unwrap()]);
        for (words, entry) in [
            ("Claimed", None),
            ("^a 1", Some(0)),
            ("a_long", Some(0)),
            ("and", Some(3)),
            ("more", Some(3)),
        ] {
            assert_eq!(cut[0].entry_at(at(words)), entry, "{words}");
        }
        assert_eq!(cut[0].entry_at(39), None);
        for w in 0..60 {
            let row = &lay_out(&head, &keys, w)[0];
            let drawn: usize = row.parts.iter().map(|p| display_width(&p.text)).sum();
            assert_eq!(drawn, w);
        }
    }

    /// Each form is no taller than the one before, and an agent that has no
    /// line is counted.
    #[test]
    fn each_form_counts_the_agents_it_does_not_name() {
        let paths = |entry| HeadLine::Paths {
            entry,
            paths: vec!["a.rs".to_owned()],
        };
        let a = |entry| agent(entry, "claude", "editing", "1 h ago");
        let head = [
            HeadLine::Heading("Claimed by:"),
            a(0),
            HeadLine::Heading("Claimed inside by:"),
            a(1),
            paths(1),
            a(2),
            paths(2),
            HeadLine::More { entry: 3, more: 4 },
            HeadLine::Rule,
        ];
        let forms = forms(&head);
        let tall: Vec<usize> = forms.iter().map(Vec::len).collect();
        assert_eq!(tall, [9, 7, 6, 3, 2, 1]);
        let said = |form: &[HeadLine]| {
            let more = form.iter().map(|line| match line {
                HeadLine::Agent { .. } => 1,
                HeadLine::More { more, .. } => *more,
                HeadLine::Short { more, .. } => 1 + more.map_or(0, |(_, more)| more),
                _ => 0,
            });
            more.sum::<usize>()
        };
        for form in &forms[..5] {
            assert_eq!(said(form), 7, "{form:?}");
        }
    }
}
