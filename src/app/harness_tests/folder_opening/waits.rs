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

/// Each change heard in a folder asks whether the folder is still there. On a
/// disk that has died since, a worker waits for the answer and the list goes on;
/// the folder gone, the column goes home once the worker says so.
#[test]
fn a_refresh_leaves_it_to_a_worker_whether_the_folder_is_there() {
    with_loop(|on| {
        let (here, home) = (on.here.clone(), on.here.parent().unwrap().to_path_buf());
        on.app.state.active_project_mut().home = Some(home.clone());
        let slow = ReadWatch::holding_looks(&here);
        for _ in 0..3 {
            on.app.spawn_listing_refresh();
            on.settle();
        }
        slow.until_held();
        on.keys("G");
        assert_eq!(on.app.state.cur().cursor.index, 2, "the list answers");

        std::fs::rename(&here, here.with_extension("moved")).unwrap();
        slow.let_go();
        crate::patience::until("the column home", Duration::from_millis(5), || {
            on.pass();
            on.dir() == home
        });
        assert_eq!(slow.reads_on_this_thread(), 0);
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

/// A folder deleted from `J`'s history leaves no search mark on the one that takes
/// its row.
#[test]
fn a_folder_deleted_from_the_history_leaves_no_search_mark() {
    with_loop(|on| {
        for dir in ["/b/needle", "/c", "/a/needle", "/d"] {
            on.app.state.jump_history.push(dir);
        }
        on.app.show_jump_history_popup();
        on.app.snapshot_pane_routing();
        on.keys("/needle\nN");
        let marked = |on: &Loop| {
            let view = on.app.view.project().pager.as_ref().expect("the popup");
            let line = view.current_match_line().map(|line| &view.lines[line]);
            line.map(ToString::to_string)
        };
        on.keys("n");
        let first = marked(on);
        assert!(
            first.is_some_and(|row| row.contains("/a/needle")),
            "premise"
        );
        on.keys("x");
        let left = marked(on);
        let is_b = left.as_ref().is_some_and(|row| row.contains("/b/needle"));
        assert!(is_b, "{left:?}");
        on.keys("nx");
        assert_eq!(marked(on), None);
        let left = on.app.view.pending_jump_history.clone();
        assert_eq!(left, Some(vec!["/d".into(), "/c".into()]));
    });
}
