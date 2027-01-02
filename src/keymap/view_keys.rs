//! The few keys worth knowing in each view, the one list behind the idle
//! prompt row and the first section of `?`. Each names what it does by its
//! `Action`, so the key shown is the one that fires it as the user has the
//! keys bound (`live_key`), or as the view's own, which no binding moves.

use super::action::Action;
use super::live_key::{Place, first_key, live_key};
use super::user::UserKeymap;

/// A view the keyboard can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumIter)]
pub enum KeyView {
    List,
    Inventory,
    Graveyard,
    Pane,
    /// A pager that shares the frame: the split's preview, a `D` pager beside
    /// a column, or the pane's scrollback.
    Pager,
}

/// What a key does.
#[derive(Debug, Clone)]
pub enum Does {
    /// An action of the keymap's, whose key the user can change.
    Act(Action),
    /// The view's own, taken before the keymap sees it, in `?`'s words.
    Own(&'static str),
}

#[derive(Debug, Clone)]
pub struct ViewKey {
    /// The default keys, best first; a later one stands in for one the user
    /// took.
    pub keys: &'static [&'static str],
    pub does: Does,
    /// Its name on the prompt row.
    pub label: &'static str,
}

/// A row with its key as the user types it.
pub type Shown = (String, &'static ViewKey);

const fn act(keys: &'static [&'static str], action: Action, label: &'static str) -> ViewKey {
    ViewKey {
        keys,
        does: Does::Act(action),
        label,
    }
}

const fn own(keys: &'static [&'static str], says: &'static str, label: &'static str) -> ViewKey {
    ViewKey {
        keys,
        does: Does::Own(says),
        label,
    }
}

/// Each list runs from the most useful key to the least, then the way to all
/// the keys, which the prompt row always keeps. The app leaves out what would
/// do nothing just now (`App::offers`): of the list's three ways to the pane,
/// two.
static LIST: [ViewKey; 13] = [
    act(&["Enter"], Action::EnterOrDisplay, "open"),
    act(&["t"], Action::TogglePick, "pick"),
    act(&["."], Action::ContextMenu, "menu"),
    act(&["/"], Action::SearchPrompt, "search"),
    act(&["F"], Action::FindFile, "find"),
    act(&["!"], Action::ShellCapturedPrompt, "run"),
    act(&["^a j"], Action::PaneFocusDown, "pane"),
    act(&["^\\", "F10"], Action::TogglePane, "pane"),
    act(&["^a c"], Action::PaneNewTab, "new tab"),
    act(&["yy"], Action::Take, "yank"),
    act(&["c"], Action::CopyPrompt, "copy"),
    act(&[":"], Action::CommandPrompt, "command"),
    act(&["?", "F1", "Space ?"], Action::Help, "help"),
];

static INVENTORY: [ViewKey; 5] = [
    own(
        &["t", "Space"],
        "tag / untag the item for a partial put",
        "tag",
    ),
    own(&["p"], "put the tagged items, or all, here", "put"),
    own(&["x", "d"], "remove the item (to the graveyard)", "remove"),
    own(&["Esc"], "back to the folder", "back"),
    act(&["?", "F1", "^a Space ?"], Action::Help, "help"),
];

static GRAVEYARD: [ViewKey; 6] = [
    own(&["p"], "restore the entry here", "restore here"),
    own(&["P"], "restore the entry to its original path", "restore"),
    own(&["x"], "move the entry to the system trash", "purge"),
    own(
        &["Z"],
        "move every entry to the system trash (confirm)",
        "all to the system trash",
    ),
    own(&["Esc"], "back to the folder", "back"),
    own(&["?"], "help", "help"),
];

static PANE: [ViewKey; 7] = [
    act(&["^a k"], Action::PaneFocusUp, "up"),
    act(&["^a n"], Action::PaneNextTab, "next tab"),
    act(&["^a c"], Action::PaneNewTab, "new tab"),
    act(&["^a v"], Action::PaneScrollEnter, "scroll"),
    act(&["^a z"], Action::TogglePaneZoom, "zoom"),
    act(&["^a ."], Action::PaneContextMenu, "menu"),
    act(&["^a Space ?"], Action::Help, "help"),
];

static PAGER: [ViewKey; 5] = [
    own(&["/"], "search forward", "search"),
    own(&["y"], "copy the source to the clipboard", "copy"),
    own(&["O"], "show / hide the outline beside the text", "outline"),
    own(&["q"], "close the pager", "close"),
    own(&["H"], "the pager's own keys", "keys"),
];

/// Cells between two keys on the prompt row, and before the first.
pub const GAP: usize = 2;
pub const MARGIN: usize = 1;

impl KeyView {
    pub fn keys(self) -> &'static [ViewKey] {
        match self {
            Self::List => &LIST,
            Self::Inventory => &INVENTORY,
            Self::Graveyard => &GRAVEYARD,
            Self::Pane => &PANE,
            Self::Pager => &PAGER,
        }
    }

    /// Its name in `?`.
    pub const fn describe(self) -> &'static str {
        match self {
            Self::List => "the file list",
            Self::Inventory => "the inventory",
            Self::Graveyard => "the graveyard",
            Self::Pane => "the pane",
            Self::Pager => "the pager",
        }
    }

    /// The view's keys that work under `user`, each as it is typed.
    pub fn live(self, user: &UserKeymap) -> impl Iterator<Item = Shown> {
        self.keys()
            .iter()
            .filter_map(move |row| Some((self.live_key(row, user)?, row)))
    }

    /// The key that fires `action` in this view under `user`, where `keys` are its
    /// defaults. `None` when no key does.
    pub fn key_for(
        self,
        keys: &'static [&'static str],
        action: Action,
        user: &UserKeymap,
    ) -> Option<String> {
        self.live_key(&act(keys, action, ""), user)
    }

    fn live_key(self, row: &ViewKey, user: &UserKeymap) -> Option<String> {
        let action = match &row.does {
            Does::Own(_) => return row.keys.first().map(ToString::to_string),
            Does::Act(action) => action,
        };
        // The user's own key first, and a default that works where theirs
        // doesn't reach the keymap from here.
        let places: &[Place] = if self == Self::Pane {
            &[Place::Pane]
        } else {
            &[Place::List, Place::Chord]
        };
        places
            .iter()
            .flat_map(|place| row.keys.iter().map(move |keys| (keys, *place)))
            .filter_map(|(keys, place)| live_key(keys, action, user, place))
            // Typed in the pane, the list's key goes to the program.
            .find(|key| !key.ends_with(" (list)") && !self.takes(key))
    }

    /// Whether the view takes the first press of `keys` itself.
    fn takes(self, keys: &str) -> bool {
        let press = |keys: &str| {
            let keys = keys.trim_start_matches('<').trim_end_matches('>');
            first_key(keys).map(|(_, press)| press)
        };
        press(keys).is_some_and(|typed| {
            self.keys()
                .iter()
                .filter(|row| matches!(row.does, Does::Own(_)))
                .flat_map(|row| row.keys)
                .any(|own| press(own) == Some(typed))
        })
    }
}

/// The `rows` that fit `width` cells of the prompt row, in order: the last
/// before any other, and none cut.
pub fn fitting(mut rows: Vec<Shown>, width: usize) -> Vec<Shown> {
    let cells = |(key, row): &Shown| {
        GAP + crate::ui::display_width(key) + 1 + crate::ui::display_width(row.label)
    };
    let Some(last) = rows.pop() else {
        return rows;
    };
    // The first starts at the margin, with no gap before it.
    let mut left = (width + GAP).saturating_sub(MARGIN);
    if cells(&last) > left {
        return Vec::new();
    }
    left -= cells(&last);
    let fit = rows
        .iter()
        .take_while(|row| {
            let fits = cells(row) <= left;
            left = left.saturating_sub(cells(row));
            fits
        })
        .count();
    rows.truncate(fit);
    rows.push(last);
    rows
}

impl Does {
    /// What `?` says of it.
    pub const fn describe(&self) -> &'static str {
        match self {
            Self::Act(action) => action.describe(),
            Self::Own(says) => says,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{BoundAction, Resolver, ResolverOutcome};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use strum::IntoEnumIterator;

    fn keymap(lines: &[&str]) -> UserKeymap {
        UserKeymap::from_bindings(
            lines
                .iter()
                .map(|line| crate::config::dsl::parse(line).unwrap().unwrap())
                .collect(),
        )
    }

    /// The presses a shown key stands for: `^a Space ?`, `yy`, `<F5>`.
    fn presses(keys: &str) -> Vec<KeyEvent> {
        let mut out = Vec::new();
        for word in keys.split_whitespace() {
            let word = word.trim_start_matches('<').trim_end_matches('>');
            let (written, press) = first_key(word).unwrap_or_else(|| panic!("{keys}: {word}"));
            out.push(press);
            let rest = word[written.len()..].chars();
            out.extend(rest.map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
        }
        out
    }

    /// Whatever the user has bound, each key shown fires the action it is
    /// shown for. The views' own keys are typed in
    /// `harness_tests::view_keys`.
    #[test]
    fn every_key_shown_fires_its_action() {
        for lines in [
            vec![],
            vec!["map K toggle_pick", "map ? down", "map <F5> help"],
            vec!["map ? down", "map <F1> down"],
            vec!["unmap t", "map y down", "map <Space> down"],
            vec!["map ^A down", "map x pane_next_tab"],
        ] {
            let user = keymap(&lines);
            let mut checked = 0;
            for view in KeyView::iter() {
                for (key, row) in view.live(&user) {
                    let Does::Act(action) = &row.does else {
                        continue;
                    };
                    let mut resolver = Resolver::new();
                    let fired = presses(&key)
                        .into_iter()
                        .map(|press| resolver.feed(press, &user))
                        .last();
                    let (default, own) = (
                        ResolverOutcome::Action(action.clone()),
                        ResolverOutcome::User(BoundAction::Plain(action.clone())),
                    );
                    assert!(
                        fired == Some(default) || fired == Some(own),
                        "{lines:?}, {view:?}: {key} for {} fires {fired:?}",
                        row.label
                    );
                    checked += 1;
                }
            }
            assert!(checked >= 9, "{lines:?}: only {checked} keys checked");
        }
    }

    /// Every key shows until the user binds it away, and then the row goes
    /// rather than name a key that does something else.
    #[test]
    fn only_a_key_nothing_fires_is_left_out() {
        let shown = |lines: &[&str], view: KeyView| view.live(&keymap(lines)).count();
        for view in KeyView::iter() {
            assert_eq!(shown(&[], view), view.keys().len(), "{view:?}");
        }
        assert_eq!(shown(&["unmap t"], KeyView::List), LIST.len() - 1);
        // `x` steps the tabs from the list alone, so the pane shows nothing.
        let taken = ["map ^A down", "map x pane_next_tab"];
        assert_eq!(shown(&taken, KeyView::Pane), 0);
        let own = ["map x down", "unmap p"];
        assert_eq!(shown(&own, KeyView::Inventory), INVENTORY.len());
    }

    /// Every key shown has its row in the full reference below it in `?`, or
    /// for a pager in the pager's own help.
    #[test]
    fn every_key_shown_is_in_the_reference() {
        let squeezed = |keys: &str| keys.replace(' ', "").to_lowercase();
        let documented: Vec<String> = crate::ui::help::key_column()
            .flat_map(|(_, keys)| keys.split("  "))
            .map(squeezed)
            .collect();
        for view in KeyView::iter().filter(|view| *view != KeyView::Pager) {
            for row in view.keys() {
                // `^a Space` is the leader's `Space`, whose rows name it so.
                let key = squeezed(row.keys[0]).replace("^aspace", "space");
                assert!(
                    documented.contains(&key)
                        || documented.iter().any(|k| k.split('/').any(|k| k == key)),
                    "{view:?}: `?` has no row for {key}"
                );
            }
        }
    }
}
