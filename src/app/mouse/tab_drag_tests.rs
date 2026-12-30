//! Dragging a pane tab's label along the divider moves that tab, as
//! `:tab-order` does (#1679). The press goes to it, as a click does, and each
//! label the pointer moves onto gives up its place, the divider drawn again as
//! it goes. Every case goes through `handle_mouse`, with a frame drawn before
//! each motion as the loop draws one, and sees that every program ran on.

use super::tests::at;
use crate::app::harness_tests::tab_order::{divider, in_view, named_tabs, order, programs, ran_on};
use crate::app::{App, Effect};
use crate::pane::jar::test_dir::TestDir;
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::layout::Rect;

/// Run `body` over a tab for each of `names`, the last in view, `width` columns
/// wide, with mouse reporting on.
fn with_tabs(names: &[&str], width: u16, body: impl FnOnce(&mut App)) {
    let _lock = crate::mouse_test_lock();
    let tmp = TestDir::new("js");
    crate::state::with_state_root(tmp.path(), || {
        crate::set_mouse_capture_for_test(true);
        let mut app = named_tabs(&tmp, names, width);
        let before = programs(&mut app);
        body(&mut app);
        ran_on(&mut app, &before);
        crate::set_mouse_capture_for_test(false);
    });
}

fn send(app: &mut App, kind: MouseEventKind, (col, row): (u16, u16)) -> Vec<Effect> {
    divider(app);
    app.handle_mouse(at(kind, col, row))
}

fn press(app: &mut App, to: (u16, u16)) -> Vec<Effect> {
    send(app, MouseEventKind::Down(MouseButton::Left), to)
}

fn drag(app: &mut App, to: (u16, u16)) -> Vec<Effect> {
    send(app, MouseEventKind::Drag(MouseButton::Left), to)
}

fn release(app: &mut App, to: (u16, u16)) -> Vec<Effect> {
    send(app, MouseEventKind::Up(MouseButton::Left), to)
}

/// The cell `text` starts at on the divider.
fn on_divider(app: &mut App, text: &str) -> (u16, u16) {
    let row = divider(app);
    let byte = row.find(text).unwrap_or_else(|| panic!("{text}: {row}"));
    let (w, h) = app.view.term_size;
    let y = app.frame_layout(Rect::new(0, 0, w, h)).divider;
    let x = row[..byte].chars().count();
    (u16::try_from(x).unwrap(), y.expect("a divider").y)
}

/// Press at `from` and drag along the divider a cell at a time to column `to`:
/// the order after each step.
fn drag_along(app: &mut App, from: (u16, u16), to: u16) -> Vec<Vec<String>> {
    press(app, from);
    let steps: Vec<u16> = if to < from.0 {
        (to..from.0).rev().collect()
    } else {
        (from.0 + 1..=to).collect()
    };
    let step = |x| {
        drag(app, (x, from.1));
        order(app)
    };
    steps.into_iter().map(step).collect()
}

/// A label dragged onto the first or the last goes there, the others moving
/// along, and is the tab in view with the keyboard. Letting go says where.
#[test]
fn a_label_dragged_onto_another_takes_its_place() {
    for (label, onto, expected, n) in [
        ("cc", "aa", ["cc", "aa", "bb"], 1),
        ("aa", "cc", ["bb", "cc", "aa"], 3),
        ("aa", "bb", ["bb", "aa", "cc"], 2),
    ] {
        for width in [80, 200] {
            with_tabs(&["aa", "bb", "cc"], width, |app| {
                let from = on_divider(app, label);
                let to = on_divider(app, onto).0;
                drag_along(app, from, to);
                release(app, (to, from.1));
                assert_eq!(order(app), expected, "{width}: {:?}", app.flash_text());
                assert_eq!(in_view(app), label);
                assert!(app.state.pane_focused());
                let said = format!("tab-order: {label} is tab {n}");
                assert_eq!(app.flash_text(), Some(&*said));
            });
        }
    }
}

/// The labels move while the button is held, and dragging back undoes it.
#[test]
fn the_order_follows_the_pointer_and_back() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let from = on_divider(app, "aa");
        let to = on_divider(app, "cc").0;
        let mut out = drag_along(app, from, to);
        out.dedup();
        assert_eq!(
            out,
            [["aa", "bb", "cc"], ["bb", "aa", "cc"], ["bb", "cc", "aa"]],
            "while held"
        );
        for x in (from.0..to).rev() {
            drag(app, (x, from.1));
        }
        app.state.flash = None;
        release(app, from);
        assert_eq!(order(app), ["aa", "bb", "cc"]);
        assert_eq!(app.flash_text(), None, "it is where it was");
    });
}

/// A short label dragged across a long one passes it once: after that the
/// pointer is over the long one again, which must not send it back.
#[test]
fn a_short_label_crossing_a_long_one_does_not_flip_back() {
    with_tabs(&["amuchlongername", "b"], 120, |app| {
        let from = on_divider(app, "b ");
        let to = on_divider(app, "amuch").0;
        let out = drag_along(app, from, to);
        let first = out.iter().position(|o| o[0] == "b");
        let first = first.unwrap_or_else(|| panic!("b never moved: {out:?}"));
        assert!(out[first..].iter().all(|o| o[0] == "b"), "{out:?}");
        release(app, (to, from.1));
        assert_eq!(order(app), ["b", "amuchlongername"]);
    });
}

/// A press and a release on one label only go there, though the pointer moved a
/// cell between them.
#[test]
fn a_click_on_a_label_only_goes_there() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let on = on_divider(app, "bb");
        press(app, on);
        drag(app, (on.0 + 1, on.1));
        assert!(release(app, (on.0 + 1, on.1)).is_empty());
        assert_eq!(in_view(app), "bb");
        assert_eq!(order(app), ["aa", "bb", "cc"]);
    });
}

/// Past the last label, or off the divider, no label gives up its place. The
/// drag stays spyc's: no motion of it reaches the program under the pointer.
#[test]
fn a_drag_off_the_labels_moves_nothing() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let from = on_divider(app, "aa");
        press(app, from);
        for to in [(from.0 + 60, from.1), (from.0, from.1 + 2), (from.0, 1)] {
            assert!(drag(app, to).is_empty(), "{to:?}");
            assert_eq!(order(app), ["aa", "bb", "cc"], "{to:?}");
        }
        assert!(release(app, (from.0, 1)).is_empty());
        assert!(app.view.mouse_selection.is_none(), "still held");
        let after = on_divider(app, "cc");
        drag(app, after);
        assert_eq!(order(app), ["aa", "bb", "cc"], "moved after the release");
    });
}

/// With more tabs than the divider has room for, a label goes no further than
/// the last one shown.
#[test]
fn a_label_goes_no_further_than_the_last_one_shown() {
    let names: Vec<String> = (0..12).map(|i| format!("t{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    with_tabs(&names, 40, |app| {
        let shown = order(app).len();
        assert!((3..12).contains(&shown), "premise: {}", divider(app));
        let from = on_divider(app, "[1]");
        drag_along(app, from, 39);
        release(app, (39, from.1));
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(tabs.active_info().shown_label(), "t0");
        assert_eq!(tabs.active_index() + 1, shown, "{}", divider(app));
    });
}

/// A program that ends its tab while its label is held ends the drag's hold on
/// it: another tab isn't moved for it.
#[test]
fn a_tab_that_closes_while_held_moves_no_other() {
    let _lock = crate::mouse_test_lock();
    let tmp = TestDir::new("js");
    crate::state::with_state_root(tmp.path(), || {
        crate::set_mouse_capture_for_test(true);
        let mut app = named_tabs(&tmp, &["aa", "bb", "cc"], 120);
        let from = on_divider(&mut app, "aa");
        let to = on_divider(&mut app, "cc").0;
        press(&mut app, from);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.remove_at(0, &crate::pane::Closes::default());
        for x in from.0 + 1..=to {
            drag(&mut app, (x, from.1));
        }
        release(&mut app, (to, from.1));
        assert_eq!(order(&mut app), ["bb", "cc"]);
        crate::set_mouse_capture_for_test(false);
    });
}

/// A pointer that leaves the divider and comes back straight up onto another
/// label takes its place, as one that went along the divider does.
#[test]
fn a_label_comes_back_to_the_divider_onto_another() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let from = on_divider(app, "cc");
        let to = on_divider(app, "aa");
        press(app, from);
        for at in [(from.0, from.1 + 2), (to.0, to.1 + 2), to] {
            drag(app, at);
        }
        release(app, to);
        assert_eq!(order(app), ["cc", "aa", "bb"]);
    });
}

/// With something open over the divider no label is under the pointer, so none
/// gives up its place.
#[test]
fn a_label_held_under_a_pager_moves_nothing() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let from = on_divider(app, "aa");
        let to = on_divider(app, "cc").0;
        press(app, from);
        app.apply(&crate::keymap::Action::Help).unwrap();
        assert!(app.view.project().pager.is_some(), "premise");
        for x in from.0 + 1..=to {
            drag(app, (x, from.1));
        }
        release(app, (to, from.1));
        app.view.project_mut().pager = None;
        assert_eq!(order(app), ["aa", "bb", "cc"]);
    });
}

/// A tab that closes to the left of the held one changes its number, which
/// isn't a move of it.
#[test]
fn a_tab_that_closes_beside_the_held_one_is_no_move() {
    let _lock = crate::mouse_test_lock();
    let tmp = TestDir::new("js");
    crate::state::with_state_root(tmp.path(), || {
        crate::set_mouse_capture_for_test(true);
        let mut app = named_tabs(&tmp, &["aa", "bb", "cc"], 120);
        let on = on_divider(&mut app, "cc");
        press(&mut app, on);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.remove_at(0, &crate::pane::Closes::default());
        app.state.flash = None;
        release(&mut app, on);
        assert_eq!(app.flash_text(), None, "it says the tab moved");
        crate::set_mouse_capture_for_test(false);
    });
}

/// Text on the divider is selected by a drag that starts beside the labels, and
/// a double click there takes the whole line, the tabs' names with it.
#[test]
fn text_beside_the_labels_is_still_selected() {
    let copied = |effects: Vec<Effect>| match &effects[..] {
        [Effect::CopyToClipboard { text, .. }] => text.clone(),
        other => panic!("no copy: {other:?}"),
    };
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let from = on_divider(app, "work");
        press(app, from);
        drag(app, (from.0 + 3, from.1));
        assert_eq!(copied(release(app, (from.0 + 3, from.1))), "work");

        let t0 = std::time::Instant::now();
        app.view.last_chrome_click = None;
        let mut effects = Vec::new();
        for _ in 0..2 {
            divider(app);
            let down = at(MouseEventKind::Down(MouseButton::Left), from.0, from.1);
            app.handle_mouse_at(down, t0);
            let up = at(MouseEventKind::Up(MouseButton::Left), from.0, from.1);
            effects = app.handle_mouse_at(up, t0);
        }
        let line = copied(effects);
        assert!(
            ["aa", "bb", "cc", "work"].iter().all(|w| line.contains(w)),
            "{line}"
        );
        assert_eq!(order(app), ["aa", "bb", "cc"]);
    });
}

/// Wheel ticks up over a pane are one gesture though its tab moves between two
/// of them.
#[test]
fn a_wheel_gesture_goes_on_over_a_moved_tab() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let pane = app.frame_layout(Rect::new(0, 0, 120, 24)).pane;
        let pane = pane.expect("a pane");
        let point = (pane.x + 2, pane.y + 1);
        for _ in 1..super::route::OPEN_AFTER_UP_TICKS {
            send(app, MouseEventKind::ScrollUp, point);
        }
        assert!(app.runtime.pane_scroll_settle.is_none(), "premise");
        app.dispatch_command("tab-order 1");
        // One clock for both: the gap between two ticks isn't what is tested.
        let streak = app.view.pane_scroll_streak.as_mut().expect("premise");
        streak.last_at = std::time::Instant::now();
        send(app, MouseEventKind::ScrollUp, point);
        assert!(
            app.runtime.pane_scroll_settle.is_some(),
            "the gesture began again"
        );
        app.runtime.pane_scroll_settle = None;
    });
}
