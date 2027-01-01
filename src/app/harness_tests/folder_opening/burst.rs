//! Keys typed in one burst with an opening that fails, or that is closed, act
//! on no other rows (#2676).

use super::jumps::open_b;
use super::*;
use crate::app::state::folder::DROPPED;
use crate::app::state::{Focus, Side};

/// The failure lands, and no frame has shown it yet.
fn land_undrawn(on: &mut Loop) {
    let results = &mut on.app.runtime.file_results;
    crate::patience::until("the failure", Duration::from_millis(1), || {
        results.any(|(_, outcome)| !outcome.changes_nothing())
    });
    on.app
        .drain_landed_work(&mut on.ctx, &mut on.terminal, &on.fg);
    on.settle();
    assert!(on.app.state.cur().opening.is_none(), "premise: it ended");
}

/// `Enter` and `dd` in one burst, and the folder fails between the two `d`s:
/// the second is for that folder too, so it leaves no half of a chord. What is
/// typed once a frame has said that it failed is for the rows it shows.
#[test]
fn the_rest_of_a_burst_goes_with_the_folder_that_failed() {
    with_loop(|on| {
        on.keys(":cd nowhere\nd");
        land_undrawn(on);
        on.keys("d");
        on.app.note_frame_drawn(on.app.runtime.inputs_handled);
        on.keys("d");
        assert_eq!(on.asked_to_delete(), None, "half a chord was left");
        on.keys("d");
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.clone()][..]));
    });
}

/// The whole `dd` comes after the failure and before any frame says so.
#[test]
fn a_chord_typed_before_the_failure_shows_removes_nothing() {
    with_loop(|on| {
        on.keys(":cd nowhere\n");
        land_undrawn(on);
        on.keys("dd");
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// `^s x` from `a` closes a `b` that is opening, and says that what was typed
/// for it goes too.
#[test]
fn closing_b_as_it_opens_says_what_was_typed_for_it_is_dropped() {
    with_loop(|on| {
        on.app.view.term_size = (140, 40);
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        on.keys("dd");
        let project = on.app.state.active_project_mut();
        project.focus = Focus::FileList;
        project.vsplit.as_mut().unwrap().focus = Side::Left;
        on.ctrl('s');
        on.keys("x");
        assert!(!on.app.state.has_col(Side::Right), "premise: it closed");
        assert!(on.said().contains(DROPPED), "{:?}", on.said());
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// Column `b` closes when its folder fails, and the keyboard goes back to `a`:
/// what is typed before a frame shows that was for `b`, and leaves nothing in
/// `a`.
#[test]
fn keys_typed_for_a_b_that_failed_dont_act_in_a() {
    with_loop(|on| {
        on.app.view.term_size = (140, 40);
        let gone = on.here.join("nowhere");
        open_b(on, &gone);
        on.keys("d");
        land_undrawn(on);
        assert!(!on.app.state.has_col(Side::Right), "premise: it closed");
        on.keys("d");
        on.app.note_frame_drawn(on.app.runtime.inputs_handled);
        on.keys("d");
        assert_eq!(on.asked_to_delete(), None, "half a chord was left");
        on.keys("d");
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.clone()][..]));
    });
}
