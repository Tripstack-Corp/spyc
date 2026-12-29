//! An archive with a member an editor may still have open is closed to make room (#2762).

use super::super::replaced::opened;
use super::*;

/// `z0.zip` left with its `README.md` in an editor, and as many others open as may be.
fn in_an_editor(t: &mut Many) -> PathBuf {
    t.enter(0);
    let archive = t.at(0);
    let staged = opened(&mut t.app, &archive, "README.md");
    let copy = t.app.editor_file(&staged).expect("a copy for the editor");
    for n in 1..MAX_MOUNTS {
        t.enter(n);
    }
    assert_eq!(t.open().len(), MAX_MOUNTS, "premise");
    assert!(copy.exists(), "premise: the copy is there");
    copy
}

#[test]
fn an_archive_closed_to_make_room_says_that_an_editors_copy_went_too() {
    many(|t| {
        let copy = in_an_editor(t);
        t.app.state.note_flash_drawn();
        t.enter(NINTH);
        assert!(!t.open().contains(&0), "premise: it went");
        let said = t.app.flash_text().unwrap_or_default().to_string();
        assert!(!copy.exists(), "the copy went as well: {said:?}");
        for part in ["z0.zip", "README.md", "save it elsewhere"] {
            assert!(said.contains(part), "{part}: {said:?}");
        }
    });
}

/// With no editor to lose a save, there is nothing to say.
#[test]
fn an_archive_closed_to_make_room_with_no_editor_goes_without_a_word() {
    many(|t| {
        for n in 0..=NINTH {
            t.enter(n);
        }
        assert!(!t.open().contains(&0), "premise: it went");
        let said = t.app.flash_text().unwrap_or_default();
        assert!(!said.contains("z0.zip"), "{said:?}");
    });
}

/// The save came after the last look for one, so it is looked for before anything goes.
#[test]
fn an_archive_an_editor_has_just_saved_to_isnt_closed_to_make_room() {
    many(|t| {
        let copy = in_an_editor(t);
        std::fs::write(&copy, "an hour's work\n").unwrap();
        t.enter(NINTH);
        assert!(t.open().contains(&0), "{:?}", t.app.flash_text());
        assert_eq!(t.app.dirty_mounts(), [t.at(0)]);
    });
}
