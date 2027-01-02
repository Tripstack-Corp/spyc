//! Who claimed an entry, as its menu says it (#2819): a heading, a line for
//! each agent that goes to its tab, and under one with claims in a directory,
//! what they are. `mouse::chord_hit::head` lays the lines out, for the menu `.`
//! opens and for the one a click on the entry's mark opens, which has no more.
//!
//! The key a line shows is the one that goes to that tab, which a tab of
//! another project and one past the ninth have not. The agents of the project
//! in view come first.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::Claimer;
use super::inside::Item;
use crate::app::mouse::chord_hit::head::{Facts, HeadLine, INSIDE, ON_IT};
use crate::app::view_state::CommandRow;
use crate::app::{App, Effect, HintEntry, Mode, Prompt, PromptKind};
use crate::keymap::Action;
use crate::keymap::live_key::Place;
use crate::paths::display_tilde;
use crate::state::scope_registry::{ScopeClaim, ScopeIntent};

/// The most agents under a heading; of more, one fewer are named and the rest
/// counted.
const NAMED: usize = 5;

/// A menu's entry: its key, its label and what it fires.
type MenuRow = (String, String, HintEntry);

/// The lines that say who claimed an entry, and the menu's entries on them.
#[derive(Default)]
pub(in crate::app) struct ClaimHead {
    pub(in crate::app) lines: Vec<HeadLine>,
    pub(in crate::app) rows: Vec<MenuRow>,
    /// A row for each agent named under `Claimed by:` that drops its claims
    /// on the entry, once asked (#2818). The menu `.` opens draws them as head
    /// lines below its rule, so on a short screen they give way with the rest
    /// of the head.
    pub(in crate::app) drops: Vec<MenuRow>,
}

impl ClaimHead {
    /// The lines and entries of the menu `.` opens: the claims, a rule and
    /// below it a line for each row that drops a claim.
    pub(in crate::app) fn for_menu(self) -> (Vec<HeadLine>, Vec<MenuRow>) {
        let (mut lines, mut rows) = (self.lines, self.rows);
        if lines.is_empty() {
            return (lines, rows);
        }
        lines.push(HeadLine::Rule);
        for drop in self.drops {
            let (entry, label) = (rows.len(), drop.1.clone());
            lines.push(HeadLine::Drop { entry, label });
            rows.push(drop);
        }
        (lines, rows)
    }
}

/// How long ago `secs` seconds are.
fn ago(secs: u64) -> String {
    let (n, unit) = match secs {
        0..60 => return "just now".to_owned(),
        60..3_600 => (secs / 60, "min"),
        3_600..86_400 => (secs / 3_600, "h"),
        86_400..604_800 => (secs / 86_400, "day"),
        _ => (secs / 604_800, "week"),
    };
    let s = if n > 1 && matches!(unit, "day" | "week") {
        "s"
    } else {
        ""
    };
    format!("{n} {unit}{s} ago")
}

/// `3 files`, `1 file, 2 folders`; `None` for nothing.
fn count(items: &[Item]) -> Option<String> {
    let folders = items.iter().filter(|item| item.is_folder).count();
    let of = |n: usize, one: &str| {
        let s = if n == 1 { "" } else { "s" };
        (n > 0).then(|| format!("{n} {one}{s}"))
    };
    let both = [of(items.len() - folders, "file"), of(folders, "folder")];
    let both: Vec<String> = both.into_iter().flatten().collect();
    (!both.is_empty()).then(|| both.join(", "))
}

/// `item` as a line shows it: a path the agent chose, so cleaned.
fn shown(item: &Item) -> String {
    let path = if item.path.is_absolute() {
        display_tilde(&item.path)
    } else {
        item.path.to_string_lossy().into_owned()
    };
    let end = if item.is_folder { "/" } else { "" };
    spyc_jar::clean::shown_path_joined(&format!("{path}{end}"), spyc_jar::clean::NAME_AT_MOST)
}

impl Claimer {
    /// Its name in a menu, after its project's when that isn't in view.
    fn in_menu(&self) -> String {
        let project = self.project.as_ref();
        let before = project.map(|project| format!("{project} › "));
        format!("{}{}", before.unwrap_or_default(), self.name)
    }
}

impl ClaimHead {
    /// Add `claimers` under `heading`, as things are at `now`.
    fn add(&mut self, heading: &'static str, mut claimers: Vec<Claimer>, now: u64) {
        if claimers.is_empty() {
            return;
        }
        claimers.sort_by_key(|c| c.project.is_some());
        let named = if claimers.len() > NAMED {
            NAMED - 1
        } else {
            claimers.len()
        };
        let (agents, more) = (claimers.len(), claimers.len() - named);
        self.lines.push(HeadLine::Heading(heading));
        for claimer in claimers.into_iter().take(named) {
            let (entry, name) = (self.rows.len(), claimer.in_menu());
            if heading == ON_IT {
                let ids = claimer.ids.clone();
                let drop = CommandRow::DropClaims {
                    name: name.clone(),
                    ids,
                };
                let label = format!("drop {name}'s claim");
                let row = (String::new(), label, HintEntry::Command(Some(drop)));
                self.drops.push(row);
            }
            let since = (claimer.since > 0).then(|| ago(now.saturating_sub(claimer.since)));
            let facts = Facts {
                count: count(&claimer.items),
                intent: claimer.intent.to_owned(),
                since,
            };
            self.rows.push((
                String::new(),
                name.clone(),
                HintEntry::Command(Some(CommandRow::Agent(claimer.pane))),
            ));
            self.lines.push(HeadLine::Agent { entry, name, facts });
            if !claimer.items.is_empty() {
                let paths = claimer.items.iter().map(shown).collect();
                self.lines.push(HeadLine::Paths { entry, paths });
            }
        }
        // A short screen counts agents that a taller one names.
        if agents > 1 {
            let entry = self.rows.len();
            let registry = CommandRow::Typed("agent registry".to_owned());
            self.rows.push((
                String::new(),
                "every claim".to_owned(),
                HintEntry::Command(Some(registry)),
            ));
            self.lines.push(HeadLine::More { entry, more });
        }
    }
}

impl App {
    /// Who claimed the entry under the cursor, for a menu that opens now.
    pub(in crate::app) fn claim_head(&self) -> ClaimHead {
        let on_it = self.claims_on_it();
        let inside = self.inside(&on_it, None);
        let now = crate::sysinfo::epoch_secs();
        let mut head = ClaimHead::default();
        head.add(ON_IT, self.claimers_of(&on_it), now);
        head.add(INSIDE, self.claimers_inside(inside.as_ref()), now);
        for (key, _, entry) in &mut head.rows {
            *key = self.claimers_key(entry);
        }
        // The drops follow the agents of `Claimed by:`, which are the first
        // rows; two of one name are told apart by the key to their tabs.
        let labels: Vec<String> = head.drops.iter().map(|drop| drop.1.clone()).collect();
        for (drop, (key, _, _)) in head.drops.iter_mut().zip(&head.rows) {
            let twins = labels.iter().filter(|label| **label == drop.1).count();
            if twins > 1 && !key.is_empty() {
                drop.1 = format!("{} ({key})", drop.1);
            }
        }
        head
    }

    /// The key that goes to the tab `entry` goes to, as the user has it bound;
    /// empty where none does.
    fn claimers_key(&self, entry: &HintEntry) -> String {
        let HintEntry::Command(Some(CommandRow::Agent(pane))) = entry else {
            return String::new();
        };
        let here = self.runtime.place_of_pane(pane);
        let here = here.filter(|(project, _)| *project == self.state.active);
        let number = here.and_then(|(_, tab)| u8::try_from(tab + 1).ok());
        let key = number.filter(|n| *n <= 9).and_then(|n| {
            let action = Action::PaneTabByIndex(n);
            self.key_now(&format!("^a {n}"), &action, Place::List)
        });
        key.unwrap_or_default()
    }

    /// Ask whether to drop the claims `ids` of the agent `name`, naming how
    /// many paths they hold, and for a merge's claim that a waiting merge goes
    /// on (#2818).
    pub(in crate::app) fn ask_to_drop_claims(&mut self, name: &str, ids: Vec<u64>) -> Vec<Effect> {
        let held = self.state.scope_registry.iter();
        let held: Vec<&ScopeClaim> = held.filter(|claim| ids.contains(&claim.id)).collect();
        if held.is_empty() {
            self.state.flash_info("that claim has gone already");
            return Vec::new();
        }
        let paths: usize = held.iter().map(|claim| claim.paths.len()).sum();
        let s = if paths == 1 { "" } else { "s" };
        let merging = held
            .iter()
            .any(|claim| claim.intent == ScopeIntent::Merging);
        let goes_on = if merging {
            " A merge waiting on it goes on."
        } else {
            ""
        };
        let question = format!("Drop {name}'s claim on {paths} path{s}?{goes_on} [y/N] ");
        let prompt = Prompt::simple(PromptKind::DropClaims(ids), question);
        self.state.mode = Mode::Prompting(prompt);
        Vec::new()
    }

    /// The question's answer: `y` drops the claims still there, anything else
    /// keeps them.
    pub(in crate::app) fn handle_drop_claims_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let asked = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let Mode::Prompting(Prompt {
            kind: PromptKind::DropClaims(ids),
            ..
        }) = asked
        else {
            return Vec::new();
        };
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if !plain || !matches!(key.code, KeyCode::Char('y' | 'Y')) {
            return Vec::new();
        }
        let before = self.state.scope_registry.len();
        self.state
            .scope_registry
            .retain(|claim| !ids.contains(&claim.id));
        let n = before - self.state.scope_registry.len();
        let s = if n == 1 { "" } else { "s" };
        self.state.flash_info(format!("released {n} claim{s}"));
        Vec::new()
    }

    /// Whether an agent that made one of the claims is still there, in the tab
    /// `pane`.
    fn still_claims(&self, pane: &str) -> bool {
        let mut claims = self.view.claimed_files.claims.iter();
        claims.any(|known| {
            let tab = self.claimers_tab(&known.claim);
            tab.is_some_and(|(_, _, entry)| entry.info.id == pane)
        })
    }

    /// Say anew who claimed the open menu's entry once an agent it names has
    /// ended (#2679). A menu of the claims alone, left with none, closes. The
    /// highlight stays on what it was on, and goes with a line that goes.
    fn renew_claim_head(&mut self) {
        let head = self.claim_head();
        let Some(hint) = self.view.chord_hint.as_mut() else {
            return;
        };
        let was = crate::app::mouse::chord_hit::head::entries(&hint.head);
        let alone = hint.menu.as_ref().is_some_and(|menu| menu.is_claims);
        if alone && head.rows.is_empty() {
            self.clear_chord_hint();
            self.state.flash_info("no agent has it claimed any more");
            return;
        }
        let (lines, rows) = if alone {
            (head.lines, head.rows)
        } else {
            head.for_menu()
        };
        let selected = hint.menu.as_ref().and_then(|menu| menu.selected);
        let on = selected.and_then(|at| hint.entries.get(at).cloned());
        let now = rows.len();
        let (keys, entries): (Vec<_>, Vec<_>) =
            rows.into_iter().map(|(k, l, e)| ((k, l), e)).unzip();
        hint.rows.splice(..was, keys);
        hint.entries.splice(..was, entries);
        hint.head = lines;
        let entries = &hint.entries;
        let same = |n: &usize| on.as_ref().is_some_and(|on| fires_alike(on, &entries[*n]));
        if let Some(menu) = hint.menu.as_mut() {
            menu.selected = selected.and_then(|at| match at.checked_sub(was) {
                Some(past) => Some(now + past),
                None => (0..now).find(same),
            });
        }
    }

    /// Bring an open menu's agents up to date: a tab that closes or moves gives
    /// its number to another, which a drop row of an agent sharing a name says
    /// too. An agent that has ended loses its line.
    pub(super) fn refresh_claimers_keys(&mut self) {
        let Some(hint) = self.view.chord_hint.as_ref() else {
            return;
        };
        let said = crate::app::mouse::chord_hit::head::entries(&hint.head);
        let ended = hint.entries.iter().take(said).any(|entry| match entry {
            HintEntry::Command(Some(CommandRow::Agent(pane))) => !self.still_claims(pane),
            _ => false,
        });
        let mut keys = hint.rows.iter().zip(&hint.entries).take(said);
        let moved = keys.any(|((key, _), entry)| *key != self.claimers_key(entry));
        if ended || moved {
            self.renew_claim_head();
        }
    }
}

/// Whether `a` and `b` fire the same: go to one tab, drop one set of claims
/// or run one command.
fn fires_alike(a: &HintEntry, b: &HintEntry) -> bool {
    let (HintEntry::Command(Some(a)), HintEntry::Command(Some(b))) = (a, b) else {
        return false;
    };
    match (a, b) {
        (CommandRow::Agent(a), CommandRow::Agent(b))
        | (CommandRow::Typed(a), CommandRow::Typed(b)) => a == b,
        (CommandRow::DropClaims { ids: a, .. }, CommandRow::DropClaims { ids: b, .. }) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn an_age_is_in_its_largest_unit() {
        let day = 86_400;
        for (secs, words) in [
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3 * 60, "3 min ago"),
            (3_600, "1 h ago"),
            (2 * 3_600, "2 h ago"),
            (day, "1 day ago"),
            (6 * day, "6 days ago"),
            (7 * day, "1 week ago"),
            (21 * day, "3 weeks ago"),
        ] {
            assert_eq!(ago(secs), words);
        }
    }

    #[test]
    fn files_and_folders_are_counted_apart() {
        let item = |path: &str, is_folder| Item {
            path: Path::new(path).to_path_buf(),
            is_folder,
        };
        let (a, b, c) = (item("a", false), item("b", false), item("c", true));
        assert_eq!(count(&[]), None);
        assert_eq!(count(std::slice::from_ref(&a)).unwrap(), "1 file");
        assert_eq!(count(&[a, b, c.clone()]).unwrap(), "2 files, 1 folder");
        assert_eq!(count(std::slice::from_ref(&c)).unwrap(), "1 folder");
        assert_eq!(shown(&c), "c/");
        assert_eq!(shown(&item("\u{202e}x", false)), "\\u{202e}x");
    }
}
