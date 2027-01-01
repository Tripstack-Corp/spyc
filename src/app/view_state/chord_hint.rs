//! What the which-key popup and an object's menu are drawn from and fire: the
//! rows, and what a row runs.

use crate::app::mouse::chord_hit::groups::Heading;
use crate::keymap::HintGroup;

/// The which-key chord-hint popup's render data — a chord prefix's title and
/// its continuation rows (`keys → label`). Built in `settle_chord_hint` from
/// `Resolver::popup` once the hint delay elapses while a chord is still
/// pending, or by `open_menu` for the menu of an object (`menus.rs`); read
/// (never mutated) by `render_chord_hint`.
pub struct ChordHint {
    /// The armed prefix, e.g. `"^a"` or `"g"`.
    pub(in crate::app) title: String,
    /// The continuations as the resolver offers them, or an object's rows, so
    /// a click on a row fires what the row's key fires.
    pub(in crate::app) entries: Vec<HintEntry>,
    /// `(keys, label)` per entry, e.g. `("z", "zoom pane (toggle fullscreen)")`:
    /// what is drawn and hit-tested. Owned, as a task's row names its number
    /// and a make target's row its target and label.
    pub(in crate::app) rows: Vec<(String, String)>,
    /// The headings over the rows of a long chord's popup; none in any other.
    pub(in crate::app) headings: Vec<Heading>,
    /// The lines above the rows: who claimed a menu's entry. The entries that
    /// are on them are the first of `entries`.
    pub(in crate::app) head: Vec<crate::app::mouse::chord_hit::head::HeadLine>,
    /// The keys that armed the chord (`g`, `^a`, `Space`), which a row's key
    /// follows when the hint names it; empty for an object's menu, whose rows
    /// carry whole keys.
    pub(in crate::app) prefix: &'static str,
    /// An object's menu, which no chord armed and which takes its own keys;
    /// `None` for a chord's popup.
    pub(in crate::app) menu: Option<MenuState>,
}

impl ChordHint {
    /// The popup of a chord armed by `prefix`, its rows under the headings of
    /// `groups`. A group with no rows has no heading either, and with no rows at
    /// all there is no popup.
    pub(in crate::app) fn of_chord(
        title: String,
        prefix: &'static str,
        groups: Vec<HintGroup>,
    ) -> Option<Self> {
        let (mut entries, mut rows, mut headings) = (Vec::new(), Vec::new(), Vec::new());
        for group in groups.into_iter().filter(|group| !group.rows.is_empty()) {
            if !group.heading.is_empty() {
                headings.push(Heading {
                    at: rows.len(),
                    text: group.heading,
                });
            }
            for row in group.rows {
                rows.push((row.entry.keys().to_string(), row.label.to_string()));
                entries.push(HintEntry::Chord(row.entry));
            }
        }
        (!rows.is_empty()).then_some(Self {
            title,
            entries,
            rows,
            headings,
            head: Vec::new(),
            prefix,
            menu: None,
        })
    }

    /// The rows as `chord_hit` lays them out.
    pub(in crate::app) fn row_refs(&self) -> Vec<(&str, &str)> {
        self.rows
            .iter()
            .map(|(k, l)| (k.as_str(), l.as_str()))
            .collect()
    }

    /// Whether this is an open pager's menu, whose keys are the pager's.
    pub(in crate::app) fn is_pager_menu(&self) -> bool {
        matches!(self.entries.first(), Some(HintEntry::Pager(_)))
    }
}

/// One entry of the which-key popup: what a click on its row, or `Enter` on
/// its highlight, fires.
#[derive(Debug, Clone)]
pub enum HintEntry {
    /// A chord's continuation, or a row of an object's menu: an `Action`.
    Chord(crate::keymap::ChordEntry),
    /// A row of an open pager's menu, fired as the pager's key for it is.
    Pager(crate::app::pager_handler::PagerAction),
    /// A row that runs a `:` command as typing it does: a make menu's target,
    /// or a task's `:fg N`; or one that opens the `:` line holding a command
    /// to finish, as the session's `:name` does. `None` for a row that says
    /// something and runs nothing.
    Command(Option<CommandRow>),
}

/// What a command row runs.
#[derive(Debug, Clone)]
pub enum CommandRow {
    /// A make menu's target, run as `:make <target>` runs it, from its
    /// Makefile's directory.
    Make(crate::app::make_menu::MakeRun),
    /// A `:` command line, dispatched as typed: `fg 2`.
    Typed(String),
    /// A `:` command line opened for editing, as typed but not yet run:
    /// `name SAFFRON_CUMIN`. `Enter` runs it and `Esc` cancels, as on any
    /// `:` line.
    Edit(String),
    /// Go to the tab with this pane id: the agent that claimed a file.
    Agent(String),
    /// Ask whether to drop the claims `ids` of the agent `name` on a file.
    DropClaims { name: String, ids: Vec<u64> },
}

/// What an object's menu holds beside a chord popup's rows.
#[derive(Debug, Clone, Default)]
pub struct MenuState {
    /// The entry the arrows highlighted, which `Enter` fires: none until an
    /// arrow, or the first match of a make menu's filter.
    pub(in crate::app) selected: Option<usize>,
    /// A make menu's targets and the filter typed over them, which its rows
    /// are rebuilt from; `None` in any other menu.
    pub(in crate::app) make: Option<crate::app::make_menu::MakeMenu>,
    /// Whether it is a claim mark's: it has no row with a letter for its key,
    /// so `j` and `k` move the highlight.
    pub(in crate::app) is_claims: bool,
    /// What its rows act on in the list; `None` in a menu of anything else.
    pub(in crate::app) about: Option<crate::app::menus::About>,
}
