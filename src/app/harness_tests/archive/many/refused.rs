//! `R` on picks that spyc refuses as a whole: they stay as they were, so the next `R` is
//! about the same files and not the one under the cursor (#2776).

use super::*;
use crate::app::file_ops::{FileOp, run_file_op};

/// `pkg.zip`, opened once, and `z1.zip`, both picked.
fn two_picked(t: &mut Many, archive: &Path) {
    t.leave();
    for at in [archive.to_path_buf(), t.at(1)] {
        t.app.state.focus_on_path(&at);
        let fx = t.app.apply(&Action::TogglePick).unwrap();
        settle(&mut t.app, fx);
    }
    assert_eq!(t.app.state.cur().picks.len(), 2, "premise");
}

/// Remove them, which is refused with `why`.
fn is_refused(t: &mut Many, archive: &Path, why: &str) {
    t.app.state.note_flash_drawn();
    t.app.apply(&Action::RemovePrompt(None)).unwrap();
    let fx = t.app.handle_key(key('y')).unwrap();
    settle(&mut t.app, fx);
    let said = t.app.flash_text().unwrap_or_default();
    assert!(said.contains(why), "premise: {said:?}");
    assert!(archive.exists() && t.at(1).exists(), "{said:?}");
    let picks = t.app.state.cur().picks.sorted();
    assert_eq!(picks, [archive.to_path_buf(), t.at(1)], "picked still");
}

#[test]
fn a_refused_removal_leaves_the_picks() {
    many(|t| {
        let archive = t.at(0);
        t.enter(0);
        let to = t.dir.join("out");
        std::fs::create_dir(&to).unwrap();
        let paths = vec![archive.join("README.md")];
        let copy = Effect::FileOp(FileOp::Copy { paths, dest: to });
        let Some(Effect::FileOp(copy)) = t.app.screen_archive_effect(copy) else {
            panic!("premise: a copy: {:?}", t.app.flash_text());
        };
        two_picked(t, &archive);
        is_refused(t, &archive, "try again");
        drop(run_file_op(copy));
    });
}

#[test]
fn a_removal_refused_for_unwritten_changes_leaves_the_picks() {
    many(|t| {
        let archive = t.at(0);
        t.change(0);
        two_picked(t, &archive);
        is_refused(t, &archive, "unwritten changes");
    });
}
