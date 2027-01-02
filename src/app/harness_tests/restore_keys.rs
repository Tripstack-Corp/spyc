//! `p` and `P` in the graveyard unpack on a worker (#2673): a large folder takes long.
//!
//! No restore gets on while a test keeps [`graveyard::none_begins`], so no test measures
//! a time.

use std::path::{Path, PathBuf};

use super::*;
use crate::state::graveyard::{self, Graveyard};

/// An app in the empty folder `here`, showing a graveyard with one entry, `a.txt` from the
/// folder `was`, which has gone.
fn with_an_entry(test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (here, was) = (root.join("here"), root.join("was"));
        for dir in [&here, &was] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::write(was.join("a.txt"), "alpha").unwrap();
        Graveyard::write_entry(&was.join("a.txt")).unwrap();
        std::fs::remove_dir_all(&was).unwrap();
        let mut app = App::test_app(here);
        app.state.refresh_listing();
        app.toggle_graveyard_view();
        test(&mut app, &root);
    });
}

/// Press `c` and start what it asks for, as the loop does. How many workers that was.
fn press(app: &mut App, c: char) -> usize {
    let mut started = 0;
    for effect in app.handle_key(key(c)).unwrap() {
        let Effect::Graveyard(op) = effect else {
            panic!("{effect:?}");
        };
        app.spawn_graveyard_op(op);
        started += 1;
    }
    started
}

fn until_landed(app: &mut App, workers: usize) {
    let look = std::time::Duration::from_millis(2);
    crate::patience::until("the restores land", look, || {
        app.runtime.graveyard.results.len() == workers
    });
    app.apply_graveyard_outcomes();
}

fn question(app: &mut App) -> String {
    app.quit_command();
    match std::mem::replace(&mut app.state.mode, Mode::Normal) {
        Mode::Prompting(p) => p.prefix,
        Mode::Normal => String::new(),
    }
}

/// The keys go on and a quit asks while an entry is unpacked, and spyc says when it is back.
#[test]
fn a_restore_by_keys_is_a_workers_and_a_quit_asks() {
    for (c, to, place) in [('p', "here", "cwd"), ('P', "was", "original")] {
        with_an_entry(|app, root| {
            let back: PathBuf = root.join(to).join("a.txt");
            let held = graveyard::none_begins();
            assert_eq!(press(app, c), 1, "{c}: {:?}", app.flash_text());
            assert!(!back.exists(), "{c}");
            assert_eq!(app.flash_text(), Some("restoring a.txt\u{2026}"));
            let asked = question(app);
            let is = "the restore of a.txt is still running and would be cut short";
            assert!(asked.contains(is), "{c}: {asked:?}");
            assert!(!app.state.should_quit, "{c}");
            drop(held);
            until_landed(app, 1);
            let said = format!("restored a.txt ({place})");
            assert_eq!(app.flash_text(), Some(said.as_str()));
            assert_eq!(std::fs::read_to_string(&back).unwrap(), "alpha", "{c}");
            assert!(app.state.cur().rows.is_empty(), "{c}: its row has gone");
        });
    }
}

/// `p` twice brings one file back, and the second says that it is no entry any more.
#[test]
fn a_second_p_restores_nothing_and_says_so() {
    with_an_entry(|app, root| {
        let held = graveyard::none_begins();
        assert_eq!(press(app, 'p') + press(app, 'p'), 2);
        drop(held);
        until_landed(app, 2);
        // The flash keeps an error until it is drawn: the event log has each.
        app.settle_events();
        let said: Vec<String> = (app.state.events.iter())
            .map(|e| e.text.clone())
            .filter(|text| text.contains("restore"))
            .collect();
        let count = |words: &[&str]| {
            let says = |text: &&String| words.iter().any(|w| text.contains(w));
            said.iter().filter(says).count()
        };
        let refused = [
            "couldn't restore: it has left the graveyard already",
            "couldn't restore: it is being restored already",
        ];
        assert_eq!(count(&refused), 1, "{said:?}");
        assert_eq!(count(&["restored a.txt (cwd)"]), 1, "{said:?}");
        let back = std::fs::read_to_string(root.join("here/a.txt"));
        assert_eq!(back.unwrap(), "alpha");
        assert!(Graveyard::load().entries.is_empty());
    });
}

/// One that something is in the way of says what, and the entry stays.
#[test]
fn a_restore_that_cant_be_made_says_why_and_keeps_the_entry() {
    with_an_entry(|app, root| {
        let there = root.join("here/a.txt");
        std::fs::write(&there, "mine").unwrap();
        assert_eq!(press(app, 'p'), 1);
        until_landed(app, 1);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.starts_with("couldn't restore: "), "{said}");
        assert!(said.contains("already exists"), "{said}");
        assert_eq!(std::fs::read_to_string(&there).unwrap(), "mine");
        assert_eq!(app.state.cur().rows.len(), 1);
    });
}

/// Another spyc took the entry: the row goes, as there is nothing behind it.
#[test]
fn a_row_whose_entry_another_spyc_took_goes_once_p_finds_out() {
    with_an_entry(|app, _root| {
        Graveyard::delete_entry(&Graveyard::load().entries[0]);
        assert_eq!(app.state.cur().rows.len(), 1, "premise: it is still shown");
        assert_eq!(press(app, 'p'), 1);
        until_landed(app, 1);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("has left the graveyard already"), "{said}");
        assert!(app.state.cur().rows.is_empty(), "its row stays");
    });
}

/// The user may be elsewhere by the time the file is back: its folder is named then.
#[test]
fn a_restore_that_lands_once_the_user_has_left_names_its_folder() {
    with_an_entry(|app, root| {
        let held = graveyard::none_begins();
        assert_eq!(press(app, 'p'), 1);
        app.toggle_graveyard_view();
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        app.state.cur_mut().listing.dir = elsewhere;
        drop(held);
        until_landed(app, 1);
        let here = root.join("here");
        assert!(here.join("a.txt").exists());
        let said = format!("restored a.txt → {}", here.display());
        assert_eq!(app.flash_text(), Some(said.as_str()));
    });
}
