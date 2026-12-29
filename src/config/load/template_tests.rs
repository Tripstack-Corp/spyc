//! `spyc --print-config` as a start (#2793): each setting its text shows commented out,
//! taken on its own as a user takes the `#` off it, is in force.

use std::collections::BTreeSet;
use std::path::Path;

use super::super::{Config, DEFAULT_TEMPLATE, FileConfig};
use crate::state::ignore::IgnoreMasks;
use crate::ui::theme::Theme;

/// Settings that show an example: they have no default, or none a line can say.
const EXAMPLES: &[&str] = &[
    "keymap",
    "pane.default_command",
    "pane.tabs",
    "pane.tab",
    "pane.agent_hud",
    "clipboard.command",
    "scan.patterns",
    "remote.hosts",
    "prompts",
];

fn lines() -> Vec<&'static str> {
    DEFAULT_TEMPLATE.lines().collect()
}

fn is_header(line: &str) -> bool {
    line.starts_with("# [") && line.ends_with(']')
}

fn is_setting(line: &str) -> bool {
    let named = line.strip_prefix("# ").and_then(|l| l.split_once('='));
    named.is_some_and(|(name, _)| {
        let name = name.trim_end();
        !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    })
}

/// The last line of the setting that starts at `at`: a list may go over several.
fn end_of(lines: &[&str], at: usize) -> usize {
    if !lines[at].trim_end().ends_with('[') {
        return at;
    }
    let closes = lines[at..].iter().position(|line| *line == "# ]");
    at + closes.expect("the list is closed")
}

/// The lines to take the `#` off together, for each setting: its own, or a table's
/// header with what is in it. Each line of a list over several is one alone, too.
fn settings() -> Vec<Vec<usize>> {
    let lines = lines();
    let mut found = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let mut end = at;
        if is_header(lines[at]) {
            while end + 1 < lines.len() && is_setting(lines[end + 1]) {
                end = end_of(&lines, end + 1);
            }
        } else if is_setting(lines[at]) {
            end = end_of(&lines, at);
            found.extend((at + 1..end).map(|one| vec![at, one, end]));
        } else {
            at += 1;
            continue;
        }
        found.push((at..=end).collect());
        at = end + 1;
    }
    found
}

/// The template with the `#` off `these` lines.
fn without_hash(these: &[usize]) -> String {
    let off = |(n, line): (usize, &str)| {
        let line = if these.contains(&n) { &line[2..] } else { line };
        format!("{line}\n")
    };
    DEFAULT_TEMPLATE.lines().enumerate().map(off).collect()
}

/// `text` loaded as the user's own file, with nothing to say of it.
fn load(dir: &Path, text: &str) -> anyhow::Result<Config> {
    let rc = dir.join("rc.toml");
    std::fs::write(&rc, text).unwrap();
    let config = Config::load_layered(Some(&rc), &dir.join("none"))?;
    anyhow::ensure!(config.warnings.is_empty(), "{:?}", config.warnings);
    Ok(config)
}

/// The settings in `text`, as `table.key`; `prompts` has names of the user's.
fn set_in(text: &str) -> BTreeSet<String> {
    let file: toml::Table = text.parse().expect("TOML");
    let mut found = BTreeSet::new();
    for (name, value) in file {
        match value.as_table().filter(|_| name != "prompts") {
            Some(table) => found.extend(table.keys().map(|key| format!("{name}.{key}"))),
            None => {
                found.insert(name);
            }
        }
    }
    found
}

/// What is wrong with the setting that `these` lines are, if anything.
fn wrong(dir: &Path, these: &[usize]) -> Option<String> {
    let text = without_hash(these);
    let config = match load(dir, &text) {
        Ok(config) => config,
        Err(e) => return Some(format!("{e:#}")),
    };
    let untouched = load(dir, DEFAULT_TEMPLATE).expect("the template loads");
    let same = format!("{config:?}") == format!("{untouched:?}");
    let keys: Vec<String> = set_in(&text).into_iter().collect();
    let [key] = &keys[..] else {
        return Some(format!("it sets {keys:?}"));
    };
    if key.starts_with("colors.") {
        let theme = Theme::default();
        let is_default = theme.clone().with_overrides(&config.colors) == theme;
        return (same || !is_default).then(|| "it isn't the default colour".into());
    }
    if key == "ignore_masks" {
        let (mut masks, builtin) = (IgnoreMasks::default(), IgnoreMasks::default());
        masks.apply_config(&config.ignore_masks);
        let is_builtin = format!("{masks:?}") == format!("{builtin:?}");
        return (same || !is_builtin).then(|| "it isn't spyc's own mask".into());
    }
    if key == "pane.jars" {
        // On by default, but not in a unit test.
        return (!config.pane.jars).then(|| "it isn't in force".into());
    }
    match (EXAMPLES.contains(&key.as_str()), same) {
        (true, true) => Some("nothing changed".into()),
        (false, false) => Some("it isn't the default".into()),
        _ => None,
    }
}

#[test]
fn each_setting_of_the_template_is_in_force_with_its_hash_off() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = settings();
    assert!(settings.len() > 60, "found only {}", settings.len());
    let faults: Vec<String> = (settings.iter())
        .filter_map(|these| {
            let shown = if these.len() == 3 { these[1] } else { these[0] };
            let why = wrong(tmp.path(), these)?;
            Some(format!("{}: {}: {why}", shown + 1, lines()[shown]))
        })
        .collect();
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// Off all of them at once, but for one of the two ways to list tabs.
#[test]
fn the_template_loads_with_every_hash_off() {
    let tmp = tempfile::tempdir().unwrap();
    let all: Vec<usize> = (settings().into_iter().flatten())
        .filter(|n| !lines()[*n].starts_with("# tabs = "))
        .collect();
    if let Err(e) = load(tmp.path(), &without_hash(&all)) {
        panic!("{e:#}");
    }
}

/// Each colour's line sets that colour: with another value there, the theme differs. One
/// spyc can't read would leave the default, and pass for it.
#[test]
fn each_colour_of_the_template_can_be_read() {
    let theme = Theme::default();
    let tmp = tempfile::tempdir().unwrap();
    let mut seen = 0;
    for these in settings() {
        let text = without_hash(&these);
        if !set_in(&text).iter().any(|key| key.starts_with("colors.")) {
            continue;
        }
        seen += 1;
        let line = lines()[these[0]];
        let value = line.split('"').nth(1).expect("a value");
        assert!(crate::ui::theme::parse_color(value).is_some(), "{line}");
        let set = line.trim_start_matches("# ");
        let other = text.replace(set, &set.replace(value, "#010203"));
        let other = load(tmp.path(), &other).expect("it loads");
        assert_ne!(theme.clone().with_overrides(&other.colors), theme, "{line}");
    }
    assert!(seen > 20, "found only {seen}");
}

/// Every setting a file may have is shown, by the names of [`FileConfig`]'s fields.
#[test]
fn the_template_shows_every_setting() {
    let shown: BTreeSet<String> = (settings().iter())
        .flat_map(|these| set_in(&without_hash(these)))
        .collect();
    let fields = format!("{:#?}", FileConfig::default());
    let mut table = "";
    let mut all = BTreeSet::new();
    for line in fields.lines() {
        let depth = line.len() - line.trim_start().len();
        let Some((name, value)) = line.trim_start().split_once(": ") else {
            continue;
        };
        if depth == 4 && value.ends_with(" {") {
            table = name;
        } else if depth == 4 {
            all.insert(name.to_string());
        } else if depth == 8 {
            all.insert(format!("{table}.{name}"));
        }
    }
    assert!(all.len() > 60, "found only {all:?}");
    // For a file under `projects/` alone, which `:project config` makes with it.
    all.remove("home");
    let missing: Vec<_> = all.difference(&shown).collect();
    assert!(missing.is_empty(), "{missing:?}");
}
