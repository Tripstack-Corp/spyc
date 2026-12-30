//! A key held for a folder arrives once and acts once. What its arrival did
//! (the trace's `RX`, the bounce of a chord, the end of a mouse selection) isn't
//! done again as the list is given it.

use super::*;
use crate::app::state::Commander;
use crate::key_trace::capture;

const HELD: &str = "  held: a folder is opening";
const GIVEN: &str = "  given to the list";

/// The trace's lines of the keys and pastes that came, were held and were
/// given, each `RX` cut before what varies.
fn traced() -> Vec<String> {
    let mut lines = capture::end();
    lines.retain(|line| line.starts_with("RX") || [HELD, GIVEN].contains(&line.as_str()));
    for line in &mut lines {
        let end = line.find(" kind=").or_else(|| line.find(" pane_focused="));
        line.truncate(end.unwrap_or(line.len()));
    }
    lines
}

/// The column as at a launch: its folder is still to be read.
fn launch(on: &mut Loop) -> ReadWatch {
    let here = on.here.clone();
    let slow = ReadWatch::holding(&here);
    let unread = Commander::unread_at(&here, &on.app.state.active_project().config);
    *on.app.state.cur_mut() = unread;
    on.app.open_at_launch();
    slow.until_held();
    slow
}

/// A key typed before the launch folder has answered is traced as it comes, and
/// moves the cursor by one row.
#[test]
fn a_held_key_is_traced_once_and_acts_once() {
    with_loop(|on| {
        let slow = launch(on);
        capture::start();
        on.press(KeyCode::Down);
        slow.let_go();
        on.land();
        assert_eq!(on.app.state.cur().rows.len(), 3, "premise: it is open");
        assert_eq!(on.app.state.cur().cursor.index, 1);
        assert_eq!(traced(), ["RX", HELD, GIVEN]);
    });
}

#[test]
fn a_held_paste_is_traced_once_and_acts_once() {
    with_loop(|on| {
        let slow = launch(on);
        capture::start();
        on.send(Event::Paste("some".into()));
        assert_eq!(on.said(), "", "held");
        slow.let_go();
        on.land();
        assert!(on.said().contains("paste ignored"), "{:?}", on.said());
        assert_eq!(traced(), ["RX paste len=4", HELD, GIVEN]);
    });
}

/// A key no folder holds is traced as ever, and so is the `Esc` that gives the
/// folder up.
#[test]
fn a_key_that_is_not_held_is_not_said_to_be() {
    with_loop(|on| {
        capture::start();
        on.keys("G");
        assert_eq!(traced(), ["RX"]);
        let _slow = launch(on);
        capture::start();
        on.press(KeyCode::Esc);
        assert_eq!(traced(), ["RX"]);
    });
}

/// A key typed at an open menu closes it and goes on to the list, one key.
#[test]
fn a_key_that_closes_a_menu_is_traced_once() {
    with_loop(|on| {
        on.keys(".");
        assert!(on.app.menu_is_open(), "premise");
        capture::start();
        on.keys("G");
        assert!(!on.app.menu_is_open(), "premise");
        assert_eq!(on.app.state.cur().cursor.index, 2);
        assert_eq!(traced(), ["RX"]);
    });
}

/// `Enter k ^a k`: the `k` was typed before the chord, so it is no bounce of the
/// chord's, however soon after it the folder lands. It wraps to the last row.
#[test]
fn a_held_key_is_no_bounce_of_a_chord_typed_after_it() {
    with_loop(|on| {
        on.keys("\nk");
        on.ctrl('a');
        on.keys("k");
        assert!(on.app.view.focus_chord_completed.is_some(), "premise");
        on.land();
        assert_eq!(on.dir(), on.sub, "premise");
        assert_eq!(on.app.state.cur().cursor.index, 1);
    });
}

/// Pane text selected with the mouse since the key was typed stays selected.
#[test]
fn a_held_key_leaves_a_later_selection() {
    with_loop(|on| {
        on.keys("\nj");
        on.app.view.pane_selection = Some(((1, 1), (4, 1)));
        on.land();
        assert_eq!(on.app.state.cur().cursor.index, 1, "premise: it was given");
        assert_eq!(on.app.view.pane_selection, Some(((1, 1), (4, 1))));
    });
}

/// A pager that takes a held key has its message moved into it with that key,
/// as with one typed at the pager: the mark for it doesn't outlast the key.
#[test]
fn a_held_key_a_pager_takes_ends_as_a_typed_one() {
    with_loop(|on| {
        let link = on.here.join("1file");
        std::os::unix::fs::symlink(on.sub.join("inner.txt"), &link).unwrap();
        on.app.state.refresh_listing();
        on.on(&link);
        on.keys("\nj");
        super::jumps::land_all(on);
        assert!(on.app.view.project().pager.is_some(), "premise");
        assert!(!on.app.view.input_went_to_pager);
    });
}
