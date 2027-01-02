//! The words in the middle of a list with no rows (#2900): why it has none
//! (`state::no_rows`), and the key that changes that, as the user has it bound.
//! What no key does is left out, and the keys go with every other hint
//! (`:hints off`).

use crate::app::App;
use crate::app::state::{NoRows, Side};
use crate::keymap::Action;
use crate::keymap::view_keys::KeyView;

impl App {
    /// Two lines at most, the second of keys; none for a list that has rows, or
    /// where spyc doesn't know why it has none.
    pub(super) fn no_rows_said(&self, side: Side) -> Vec<String> {
        let Some(why) = self.state.no_rows(side) else {
            return Vec::new();
        };
        let keys = self.key_hints().teaches().then(|| self.ways_on(&why));
        let said = match why {
            NoRows::Inventory => "The inventory is empty".to_owned(),
            NoRows::Graveyard => "The graveyard is empty".to_owned(),
            NoRows::Folder => "This folder is empty".to_owned(),
            NoRows::CantRead => "The files here can't be read".to_owned(),
            NoRows::Hidden { entries: 1, .. } => "1 entry here is hidden".to_owned(),
            NoRows::Hidden { entries, .. } => format!("{entries} entries here are hidden"),
            NoRows::Filter(filter) => {
                format!("Nothing listed matches ={}", spyc_jar::clean::seen(&filter))
            }
        };
        std::iter::once(said).chain(keys.flatten()).collect()
    }

    /// The keys that lead on from a list with no rows, as one line.
    fn ways_on(&self, why: &NoRows) -> Option<String> {
        let user = &self.state.active_project().user_keymap;
        let key = |view: KeyView, default: &'static [&'static str], action| {
            view.key_for(default, action, user)
        };
        match why {
            NoRows::Inventory => {
                let take = key(KeyView::List, &["yy"], Action::Take);
                let back = key(KeyView::Inventory, &["i"], Action::ToggleInventoryView);
                // The view's own, whatever the user bound.
                let back = back.unwrap_or_else(|| "Esc".to_owned());
                let take = take.map_or_default(|key| format!("{key} takes files here, "));
                Some(format!("{take}{back} goes back"))
            }
            NoRows::Graveyard => Some("Deleted files wait here, Esc goes back".to_owned()),
            NoRows::Folder | NoRows::CantRead => None,
            NoRows::Hidden { entries, by } => {
                let masks = [(1, &["a"]), (2, &["o"])].into_iter().zip(by);
                let needed = masks.filter(|(_, hides)| **hides);
                // An entry may take both, so one key alone isn't named as enough.
                let keys: Option<Vec<String>> = needed
                    .map(|((mask, default), _)| {
                        key(KeyView::List, default, Action::ToggleMask(mask))
                    })
                    .collect();
                let keys = keys?;
                let show = if keys.len() == 1 { "shows" } else { "show" };
                let what = if *entries == 1 { "it" } else { "them" };
                Some(format!("{} {show} {what}", keys.join(" and ")))
            }
            NoRows::Filter(_) => key(KeyView::List, &["="], Action::LimitPrompt)
                .map(|key| format!("{key} then Enter clears the filter")),
        }
    }
}
