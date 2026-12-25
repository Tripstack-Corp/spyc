//! What waits while a folder opens, and what doesn't (#60).

use super::jumps::land_all;
use super::*;

/// The user may leave a folder that never answers, so its read isn't work they
/// wait on: the pepper would simmer for good.
#[test]
fn a_folder_that_is_slow_does_not_cook() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        slow.until_held();
        assert!(!on.app.runtime.cooking.any(), "as it opens");
        on.press(KeyCode::Esc);
        assert!(!on.app.runtime.cooking.any(), "once given up");
    });
}

/// The folder has landed under a `^a`, which goes first, so the keys typed for
/// it wait still. The chord ends with no key of its own, and `Esc` drops them.
#[test]
fn esc_drops_the_keys_that_wait_behind_a_chord() {
    with_loop(|on| {
        on.keys("\ndd");
        on.ctrl('a');
        on.land();
        assert_eq!(on.dir(), on.sub, "premise");
        assert!(on.app.state.folders.typed_ahead.is_some(), "premise");
        on.app.state.resolver.cancel();
        on.press(KeyCode::Esc);
        on.pass();
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// A folder that opens within 50 ms is never said to be opening.
#[test]
fn the_notice_waits_fifty_milliseconds() {
    with_loop(|on| {
        let _slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        let asked = on.app.state.cur().opening.as_ref().unwrap().asked;
        for (after, says) in [(0, false), (49, false), (50, true)] {
            let now = asked + Duration::from_millis(after);
            assert_eq!(on.app.settle_folder_notice(now, &mut on.ctx), says);
            let said = drawn(&mut on.app).contains("opening");
            assert_eq!(said, says, "{after} ms");
        }
    });
}

/// A path chosen from `J`'s history goes back to its top once it has opened.
#[test]
fn a_folder_chosen_from_the_history_goes_to_its_top() {
    with_loop(|on| {
        let [sub, newest] = [on.sub.clone(), on.other()].map(|dir| dir.display().to_string());
        for dir in [&sub, &newest] {
            on.app.state.jump_history.push(dir);
        }
        let top = |on: &Loop| on.app.state.jump_history.entries().last().cloned();
        on.keys("J");
        on.press(KeyCode::Esc);
        on.keys(" ");
        let shown = on.app.view.pending_jump_history.clone().expect("the popup");
        on.app.snapshot_pane_routing();
        for _ in 0..shown.iter().position(|dir| *dir == sub).unwrap() {
            on.keys("j");
        }
        assert_eq!(top(on), Some(newest), "premise");
        on.keys("\n");
        land_all(on);
        assert_eq!(on.dir(), on.sub);
        assert_eq!(top(on), Some(sub));
    });
}
