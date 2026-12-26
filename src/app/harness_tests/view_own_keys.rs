//! The keys a view takes itself, before the keymap: each one the prompt row
//! shows is typed there. The keymap's are fed to the resolver in
//! `keymap::view_keys`.

use super::clicks::drawn;
use super::view_keys::{open_a_pane, open_the_history, press, with_app};
use super::*;
use crate::keymap::UserKeymap;
use crate::keymap::live_key::first_key;
use crate::keymap::view_keys::{Does, KeyView};
use strum::IntoEnumIterator;

/// Whether `press_it` does something in `view`: changes the frame, or asks for
/// an effect.
fn acts(view: KeyView, press_it: KeyEvent) -> bool {
    let mut acted = false;
    with_app(|app, dir| {
        match view {
            KeyView::List => {}
            KeyView::Inventory => app.state.toggle_inventory_view(),
            KeyView::Graveyard => app.state.open_graveyard_view(),
            KeyView::Pane => open_a_pane(app, dir),
            KeyView::Pager => {
                open_a_pane(app, dir);
                open_the_history(app);
            }
        }
        app.state.flash = None;
        app.recompute_focus();
        assert_eq!(app.key_view(), Some(view));
        let before = drawn(app);
        acted = !press(app, &[press_it]).is_empty() || drawn(app) != before;
    });
    acted
}

#[test]
fn every_own_key_shown_is_the_views() {
    let mut checked = 0;
    for view in KeyView::iter() {
        let own: Vec<_> = view
            .live(&UserKeymap::default())
            .filter(|(_, row)| matches!(row.does, Does::Own(_)))
            .collect();
        if own.is_empty() {
            continue;
        }
        let nobodys = KeyEvent::new(KeyCode::F(24), KeyModifiers::NONE);
        assert!(!acts(view, nobodys), "{view:?}: F24 is nobody's");
        for (shown, _) in own {
            let (_, press_it) = first_key(&shown).expect("a key");
            assert!(acts(view, press_it), "{view:?}: {shown} does nothing");
            checked += 1;
        }
    }
    assert!(checked >= 14, "only {checked} keys checked");
}
