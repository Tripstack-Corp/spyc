//! What stands of a config file with a mistake in it: all but the smallest thing that has
//! the mistake, which is named by its line.
//!
//! That is a setting, an entry of a list (whole: a scan pattern without its `regex` means
//! nothing), a `keymap` line, or a section that is written as a list. Two mistakes cost more, as the rest wouldn't be clear:
//!
//! - One in the startup tabs costs them all: without one tab, `^a 2` is another's.
//! - A text that isn't TOML has no settings to tell apart, so the file fails.

use std::cell::LazyCell;

use serde::Deserialize as _;
use toml::de::{DeTable, DeValue, Error};
use toml::{Spanned, Table, Value};

use super::super::{FileConfig, dsl};
use super::{WHY_AT_MOST, key_path};
use crate::keymap::user::UserBinding;

/// A file's tables, with what was wrong in it left out.
#[derive(Debug)]
pub(super) struct Parsed {
    pub(super) file: FileConfig,
    /// [`FileConfig::keymap`], parsed.
    pub(super) bindings: Vec<UserBinding>,
    /// The path of each key this spyc doesn't know, which is skipped too.
    pub(super) unknown: Vec<String>,
    /// By line.
    pub(super) mistakes: Vec<Mistake>,
}

/// What was left out, and why.
#[derive(Debug)]
pub(super) struct Mistake {
    /// From 1, or 0 when it can't be told.
    pub(super) line: usize,
    /// `pager.tab_width`, `scan.patterns[1]`.
    pub(super) at: String,
    /// The path of the setting or section, unless only an entry of its list is left out.
    pub(super) whole: Option<Vec<String>>,
    pub(super) why: String,
}

impl Mistake {
    /// Why, made safe to show: it quotes the file.
    pub(super) fn why(&self) -> String {
        spyc_jar::clean::shown(&self.why, WHY_AT_MOST)
    }

    /// It as a warning says it.
    pub(super) fn said(&self) -> String {
        let why = self.why();
        if self.at.starts_with("keymap[") {
            return format!("keymap line skipped: {why}");
        }
        let at = spyc_jar::clean::shown_name(&self.at);
        format!("`{at}` skipped: {why}")
    }
}

/// The paths in `text` of the settings and sections that are left out of it whole, but for
/// those that add to another file's rather than take its place.
pub(super) fn left_out_of(text: &str) -> Vec<Vec<String>> {
    let mistakes = parse(text, &[]).map_or_default(|parsed| parsed.mistakes);
    let whole = mistakes.into_iter().filter_map(|mistake| mistake.whole);
    whole.filter(|path| !adds_up(path)).collect()
}

/// Whether what is at `path` is a list that each file adds to, or the startup tabs: a repo's
/// open only once they are approved.
fn adds_up(path: &[String]) -> bool {
    matches!(path[0].as_str(), "keymap" | "ignore_masks" | "scan") || are_startup_tabs(path)
}

/// `text`'s settings, without those at the paths `but`. An error is its not being TOML.
pub(super) fn parse(text: &str, but: &[Vec<String>]) -> Result<Parsed, Error> {
    let mut mistakes = Vec::new();
    let keymap = LazyCell::new(|| keymap_lines(text));
    let mut doc = DeTable::parse(text)?;
    for path in but {
        drop_from_doc(doc.get_mut(), path);
    }
    let all = if has_a_listed_section(doc.get_ref()) {
        None
    } else {
        whole(toml::Deserializer::from(doc)).ok()
    };
    let (mut file, unknown) = match all {
        Some(all) => all,
        None => {
            let mut kept = without_mistakes(text, &mut mistakes)?;
            for path in but {
                drop_from(&mut kept, path);
            }
            whole(Value::Table(kept))?
        }
    };
    let mut bindings = Vec::new();
    for (nth, line) in std::mem::take(&mut file.keymap).iter().enumerate() {
        match dsl::parse(line) {
            Ok(binding) => bindings.extend(binding),
            Err(why) => mistakes.push(Mistake {
                line: keymap.get(nth).copied().unwrap_or(0),
                at: format!("keymap[{nth}]"),
                whole: None,
                why,
            }),
        }
    }
    mistakes.sort_by_key(|mistake| mistake.line);
    Ok(Parsed {
        file,
        bindings,
        unknown,
        mistakes,
    })
}

/// Every table of a file, and the path of each key in it this spyc doesn't know.
fn whole<'de>(
    from: impl serde::Deserializer<'de, Error = Error>,
) -> Result<(FileConfig, Vec<String>), Error> {
    let mut unknown = Vec::new();
    let file = serde_ignored::deserialize(from, |path| unknown.push(key_path(&path)))?;
    Ok((file, unknown))
}

/// `text` without what can't be read as the setting it is.
fn without_mistakes(text: &str, mistakes: &mut Vec<Mistake>) -> Result<Table, Error> {
    let doc = DeTable::parse(text)?;
    let lines = Lines::of(text);
    let mut left_out = Vec::new();
    let mut kept = sound(&[], text.parse()?, &mut left_out);
    if left_out.iter().any(|(path, ..)| are_startup_tabs(path))
        && let Some(Value::Table(pane)) = kept.get_mut("pane")
    {
        // Nor those of the other form: a file has one or the other.
        pane.retain(|key, _| !is_startup_tabs(key));
    }
    mistakes.extend(left_out.into_iter().map(|(path, nth, why)| {
        let at = nth.map_or_else(|| path.join("."), |n| format!("{}[{n}]", path.join(".")));
        let line = line_of(&lines, doc.get_ref(), &path, nth);
        let whole = nth.is_none().then_some(path);
        Mistake {
            line,
            at,
            whole,
            why,
        }
    }));
    Ok(kept)
}

/// Take what is at `path` out of `table`, if it is there.
fn drop_from(table: &mut Table, path: &[String]) {
    match path {
        [] => {}
        [key] => drop(table.remove(key)),
        [key, rest @ ..] => {
            if let Some(Value::Table(within)) = table.get_mut(key) {
                drop_from(within, rest);
            }
        }
    }
}

/// [`drop_from`] a text's own tables, which hold a number that [`Table`] can't.
fn drop_from_doc(table: &mut DeTable<'_>, path: &[String]) {
    match path {
        [] => {}
        [key] => drop(table.remove(key.as_str())),
        [key, rest @ ..] => {
            let within = table.get_mut(key.as_str()).map(Spanned::get_mut);
            if let Some(DeValue::Table(within)) = within {
                drop_from_doc(within, rest);
            }
        }
    }
}

/// The path of a key, and which of its list's entries, if one of them is meant.
type LeftOut = (Vec<String>, Option<usize>, String);

/// The keys of `table`, which is at `path`, that can be read, each with as much of it as
/// can be.
fn sound(path: &[String], table: Table, left_out: &mut Vec<LeftOut>) -> Table {
    let mut kept = Table::new();
    for (key, value) in table {
        let mut at = path.to_vec();
        at.push(key.clone());
        if value.is_array() && is_section(&at) {
            left_out.push((at, None, "it is a section, not a list".into()));
            continue;
        }
        let why = match reads(&at, value.clone()) {
            Ok(()) => {
                kept.insert(key, value);
                continue;
            }
            Err(e) => e.message().to_string(),
        };
        match value {
            Value::Table(within) if reads(&at, Value::Table(Table::new())).is_ok() => {
                kept.insert(key, Value::Table(sound(&at, within, left_out)));
            }
            Value::Array(list) if !are_startup_tabs(&at) && reads(&at, list_of(None)).is_ok() => {
                let mut entries = Vec::new();
                for (nth, entry) in list.into_iter().enumerate() {
                    match reads(&at, list_of(Some(entry.clone()))) {
                        Ok(()) => entries.push(entry),
                        Err(e) => left_out.push((at.clone(), Some(nth), e.message().to_string())),
                    }
                }
                kept.insert(key, Value::Array(entries));
            }
            _ => left_out.push((at, None, why)),
        }
    }
    kept
}

fn list_of(entry: Option<Value>) -> Value {
    Value::Array(entry.into_iter().collect())
}

/// Whether a section of `doc` is written as a list. That can be read all the same, its
/// entries as the section's first settings, which nobody means.
fn has_a_listed_section(doc: &DeTable<'_>) -> bool {
    doc.iter().any(|(name, value)| {
        matches!(value.get_ref(), DeValue::Array(_)) && is_section(&[name.get_ref().to_string()])
    })
}

/// Whether what is at `path` is a table of settings. A key this spyc doesn't know can be
/// anything, so that is none.
fn is_section(path: &[String]) -> bool {
    reads(path, Value::Table(Table::new())).is_ok() && reads(path, Value::Boolean(true)).is_err()
}

fn are_startup_tabs(path: &[String]) -> bool {
    matches!(path, [pane, key] if pane == "pane" && is_startup_tabs(key))
}

/// Whether `key` of `[pane]` is one of the two forms of them.
fn is_startup_tabs(key: &str) -> bool {
    matches!(key, "tabs" | "tab")
}

/// Whether a file with nothing but `value` at `path` can be read.
fn reads(path: &[String], value: Value) -> Result<(), Error> {
    let nested = (path.iter().rev()).fold(value, |within, key| {
        Value::Table(Table::from_iter([(key.clone(), within)]))
    });
    FileConfig::deserialize(nested).map(drop)
}

/// The line of the key at `path` in `doc`, or of the `nth` entry of the list there.
fn line_of(lines: &Lines, doc: &DeTable<'_>, path: &[String], nth: Option<usize>) -> usize {
    let Some((key, above)) = path.split_last() else {
        return 0;
    };
    let mut table = doc;
    for name in above {
        let Some(DeValue::Table(within)) = table.get(name.as_str()).map(Spanned::get_ref) else {
            return 0;
        };
        table = within;
    }
    let Some((key, value)) = table.get_key_value(key.as_str()) else {
        return 0;
    };
    let entry = match (value.get_ref(), nth) {
        (DeValue::Array(list), Some(nth)) => list.get(nth),
        _ => None,
    };
    lines.at(entry.map_or_else(|| key.span(), Spanned::span).start)
}

/// The line of each text of `keymap`'s list: an entry that is something else was left
/// out before.
fn keymap_lines(text: &str) -> Vec<usize> {
    let Ok(doc) = DeTable::parse(text) else {
        return Vec::new();
    };
    let Some(DeValue::Array(list)) = doc.get_ref().get("keymap").map(Spanned::get_ref) else {
        return Vec::new();
    };
    let lines = Lines::of(text);
    list.iter()
        .filter(|entry| matches!(entry.get_ref(), DeValue::String(_)))
        .map(|entry| lines.at(entry.span().start))
        .collect()
}

/// Where the lines of a text end. A repo's file may have thousands of mistakes, so the
/// text is read once for all of them.
struct Lines(Vec<usize>);

impl Lines {
    fn of(text: &str) -> Self {
        let ends = text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n');
        Self(ends.map(|(at, _)| at).collect())
    }

    /// The line, from 1, of what is at the byte `at`.
    fn at(&self, at: usize) -> usize {
        self.0.partition_point(|end| *end < at) + 1
    }
}
