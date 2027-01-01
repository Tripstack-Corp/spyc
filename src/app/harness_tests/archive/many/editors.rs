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
        for part in ["z0.zip", "save any open edit of README.md"] {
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

/// What waited for the archive has a word of its own as that opens.
#[test]
fn what_an_editor_lost_is_still_said_once_the_folder_has_opened() {
    many(|t| {
        in_an_editor(t);
        t.leave();
        t.app.state.note_flash_drawn();
        let there = Effect::ChangeDir {
            path: t.at(NINTH).join("src"),
            focus: None,
            on_ok: Some("there".into()),
            err_prefix: "",
        };
        settle(&mut t.app, vec![there]);
        assert!(!t.open().contains(&0), "premise: it went");
        assert_eq!(t.app.state.cur().listing.dir, t.at(NINTH).join("src"));
        let said = t.app.flash_text().unwrap_or_default();
        assert!(said.contains("save any open edit"), "{said:?}");
    });
}

/// spyc says where the save is as it can't take it back, so it has to stay there.
#[test]
fn an_archive_whose_editors_save_cant_be_put_back_isnt_closed_to_make_room() {
    many(|t| {
        let copy = in_an_editor(t);
        let saved = std::fs::File::options().write(true).open(&copy).unwrap();
        let past = crate::state::private::MAX_READ_BACK + 1;
        saved.set_len(past).unwrap();
        for n in [NINTH, NINTH + 1] {
            t.enter(n);
            let said = t.app.flash_text().unwrap_or_default();
            assert!(
                copy.exists(),
                "z{n}: the only copy of the save went: {said:?}"
            );
            assert!(t.open().contains(&0), "z{n}: {said:?}");
        }
    });
}
