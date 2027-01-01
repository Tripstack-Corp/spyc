//! The keys that wait for a removal hold up nothing but themselves, however long
//! it takes, and act only on the rows the user left them at.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::refute::split;
use super::*;
use crate::app::Wake;
use crate::app::graveyard_ops::{GraveyardOp, GraveyardOutcome};
use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
use crate::app::state::Side;
use crate::fs::WakingSender;

pub(super) type Removal = WakingSender<(crate::app::state::ProjectId, GraveyardOutcome)>;

/// `Enter ddy` and `then`, typed before the folder is open, with one more
/// removal under way, which ends once the test sends its outcome.
pub(super) fn removes_and(on: &mut Loop, then: &str) -> Removal {
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        std::fs::write(on.sub.join(name), "").unwrap();
    }
    let results = &on.app.runtime.graveyard.results;
    let other = results.sender_awaited(on.app.loop_waker(Wake::Graveyard));
    on.keys("\nddy");
    on.keys(then);
    super::jumps::land_all(on);
    on.settle();
    // The count the question names lands as the removal does.
    while on.app.runtime.graveyard.results.awaited() > 1 {
        on.app.runtime.graveyard.results.wait_for_one();
        on.pass();
    }
    assert!(!on.sub.join("a.txt").exists(), "premise: {:?}", on.said());
    assert_eq!(on.asked_to_delete(), None, "premise: they wait");
    other
}

pub(super) fn ends(on: &mut Loop, removal: &Removal) {
    let failed = GraveyardOutcome::Failed("R: no".to_owned());
    assert!(removal.send((on.app.state.active, failed)).is_ok());
    on.pass();
    on.pass();
}

/// The prompt row says so for as long as they wait, not only until the next key.
#[test]
fn the_prompt_row_says_so_while_keys_wait_for_a_removal() {
    with_loop(|on| {
        let removal = removes_and(on, "j");
        for _ in 0..3 {
            on.keys("j");
            let shown = drawn(&mut on.app);
            assert!(shown.contains("Esc drops them"), "{:?}", on.said());
        }
        ends(on, &removal);
        assert!(!drawn(&mut on.app).contains("Esc drops them"));
    });
}

/// The count that a question names lands beside a removal, and isn't its end.
#[test]
fn a_count_that_lands_ends_no_wait() {
    with_loop(|on| {
        let removal = removes_and(on, "jdd");
        let paths = std::sync::Arc::new(vec![on.sub.clone()]);
        on.app
            .spawn_graveyard_op(GraveyardOp::Count { ask: 0, paths });
        on.app.runtime.graveyard.results.wait_for_one();
        on.pass();
        assert_eq!(on.asked_to_delete(), None, "{:?}", on.said());
        ends(on, &removal);
        assert!(on.asked_to_delete().is_some(), "{:?}", on.said());
    });
}

/// The other column takes keys at once, and those left behind don't act.
#[test]
fn the_other_column_takes_keys_while_a_removal_runs() {
    with_loop(|on| {
        split(on, Side::Left, 50);
        let removal = removes_and(on, "jdd");
        on.ctrl('w');
        on.keys("l");
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
        on.keys("G");
        let at = |on: &Loop| on.app.state.cur().cursor.index;
        assert_eq!(at(on), 2, "`G` waits: {:?}", on.said());
        ends(on, &removal);
        assert_eq!(at(on), 2);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// So does another project.
#[test]
fn another_project_takes_keys_while_a_removal_runs() {
    with_loop(|on| {
        let first = on.app.state.active;
        let (sub, other) = (on.sub.clone(), on.other());
        on.app.ask_for_project(other.clone(), None, String::new());
        super::jumps::land_all(on);
        let second = on.app.state.active;
        assert_ne!(first, second, "premise: {:?}", on.said());
        on.app.switch_project(first);
        super::jumps::land_all(on);
        on.on(&sub);
        let removal = removes_and(on, "jdd");
        on.app.switch_project(second);
        super::jumps::land_all(on);
        on.keys("dd");
        let asked = [other.join("o.txt")];
        let said = on.said().to_owned();
        assert_eq!(on.asked_to_delete(), Some(&asked[..]), "waits: {said:?}");
        ends(on, &removal);
        assert_eq!(on.asked_to_delete(), Some(&asked[..]));
    });
}

/// A click or a wheel turn moves the cursor under them, so `jdd` would ask about
/// the row after that one.
#[test]
fn keys_that_wait_do_not_act_from_a_row_clicked_since() {
    let _lock = crate::mouse_test_lock();
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::ScrollDown,
    ] {
        with_loop(|on| {
            let removal = removes_and(on, "jdd");
            drawn(&mut on.app);
            let (w, h) = on.app.view.term_size;
            let list = on.app.frame_layout(Rect::new(0, 0, w, h)).list;
            let before = on.app.state.cur().cursor.index;
            crate::set_mouse_capture_for_test(true);
            on.app.handle_mouse(MouseEvent {
                kind,
                column: list.x + 1,
                row: list.y + 2,
                modifiers: KeyModifiers::NONE,
            });
            crate::set_mouse_capture_for_test(false);
            let at = on.app.state.cur().cursor.index;
            assert_ne!(at, before, "premise: {kind:?} moved the cursor");
            ends(on, &removal);
            assert_eq!(on.asked_to_delete(), None, "{kind:?}");
            on.keys("dd");
            assert!(on.asked_to_delete().is_some(), "the list takes keys again");
        });
    }
}

/// A second `p` finds nothing left once the first has landed, and leaves the
/// word on what that one put.
#[test]
fn a_p_pressed_twice_says_what_was_put() {
    with_loop(|on| {
        let results = &on.app.runtime.inventory_results;
        let yank = results.sender_awaited(on.app.loop_waker(Wake::Inventory));
        let done = run_inventory_op(InventoryOp::Yank {
            sources: vec![YankSource::plain(on.other().join("o.txt"))],
        });
        assert!(yank.send((on.app.state.active, done)).is_ok());
        on.pass();
        on.keys("pp");
        on.app.runtime.inventory_results.wait_for_one();
        on.pass();
        assert!(on.here.join("o.txt").is_file(), "{:?}", on.said());
        assert!(!on.said().contains("empty"), "{:?}", on.said());
    });
}
