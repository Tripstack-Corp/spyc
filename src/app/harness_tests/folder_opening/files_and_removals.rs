//! A file on its way, to the list's pager or the split (#2837), while keys typed
//! behind a removal wait for its end: each key is for one of them, and `Esc` and
//! the prompt row speak of the same one.

use super::files::{land_file, pager, split, z};
use super::held_by_removal::{ends, removes_and};
use super::*;
use crate::lua::LuaRequest;

/// `z.txt` is long, on its way to the split, and `sub` is the row.
fn split_on_its_way(on: &mut Loop) -> ReadWatch {
    std::fs::write(z(on), "a line\n".repeat(400)).unwrap();
    let slow = ReadWatch::holding(&z(on));
    split(on);
    slow.until_held();
    on.on(&on.sub.clone());
    slow
}

/// Have the prompt row say what is slow to come, as it does after a while.
fn after_a_while(on: &mut Loop) {
    for _ in 0..3 {
        let now = on.ctx.last_refresh + Duration::from_secs(3600);
        on.app.settle_folder_notice(now, &mut on.ctx);
    }
}

fn notice(on: &Loop) -> String {
    on.app.folder_notice().unwrap_or_default()
}

/// `^a l` to a split on its way leaves the list, so what waited there is
/// dropped, as when the split is open, and what follows is the split's.
#[test]
fn going_on_to_a_split_on_its_way_drops_what_waited_for_a_removal() {
    with_loop(|on| {
        let slow = split_on_its_way(on);
        let removal = removes_and(on, "jdd");
        let at = on.app.state.cur().cursor.index;
        on.ctrl('a');
        on.keys("l");
        assert!(on.said().contains("worked on files"), "{:?}", on.said());
        on.keys("jj");
        ends(on, &removal);
        assert_eq!(on.asked_to_delete(), None);
        assert_eq!(on.app.state.cur().cursor.index, at);
        slow.let_go();
        on.land();
        let view = on.app.view.project().right_pager.as_ref();
        assert_eq!(view.expect("the split").scroll, 2, "`jj` was for it");
    });
}

/// With the list's keys left to the list, a split that opens meanwhile changes
/// nothing for what waits there.
#[test]
fn a_split_that_opens_leaves_the_list_what_waits_for_a_removal() {
    with_loop(|on| {
        let slow = split_on_its_way(on);
        let removal = removes_and(on, "j");
        slow.let_go();
        on.land();
        assert!(on.app.view.project().right_pager.is_some(), "premise");
        on.keys("dd");
        assert_eq!(on.asked_to_delete(), None, "they wait");
        ends(on, &removal);
        assert!(on.asked_to_delete().is_some(), "{:?}", on.said());
    });
}

/// The row says what `Esc` would give up: what waits for the removal first, then
/// the split.
#[test]
fn esc_gives_up_what_the_prompt_row_names() {
    with_loop(|on| {
        let _slow = split_on_its_way(on);
        let removal = removes_and(on, "jdd");
        after_a_while(on);
        assert!(notice(on).starts_with("working on files"), "{}", notice(on));
        on.press(KeyCode::Esc);
        assert!(on.app.split_waits(), "the split still comes");
        assert!(notice(on).contains("z.txt"), "{}", notice(on));
        on.press(KeyCode::Esc);
        assert!(!on.app.split_waits());
        assert_eq!(notice(on), "");
        ends(on, &removal);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// So it does with a file on its way to the list and another to the split,
/// whichever of them has the keys.
#[test]
fn the_prompt_row_names_the_file_that_has_the_keys() {
    with_loop(|on| {
        let next = on.here.join("next.txt");
        std::fs::write(&next, "next\n").unwrap();
        on.app.state.refresh_listing();
        let _slow = [ReadWatch::holding(&z(on)), ReadWatch::holding(&next)];
        split(on);
        on.on(&next);
        on.keys("\n");
        after_a_while(on);
        assert!(notice(on).contains("next.txt"), "{}", notice(on));
        on.ctrl('a');
        on.keys("l");
        assert!(notice(on).contains("z.txt"), "{}", notice(on));
        on.press(KeyCode::Esc);
        assert!(!on.app.split_waits(), "{}", on.said());
        assert!(notice(on).contains("next.txt"), "{}", notice(on));
    });
}

/// Typed for a file that was still to open: `q` closes it, and what follows a
/// removal in the list under it waits there.
#[test]
fn keys_after_a_file_was_closed_wait_for_a_removal_too() {
    with_loop(|on| {
        for name in ["a.txt", "b.txt"] {
            std::fs::write(on.here.join(name), "").unwrap();
        }
        on.app.state.refresh_listing();
        let results = &on.app.runtime.graveyard.results;
        let removal = results.sender_awaited(on.app.loop_waker(crate::app::Wake::Graveyard));
        on.on(&on.here.join("a.txt"));
        on.keys("\nqddyjdd");
        land_file(on);
        while on.app.runtime.graveyard.results.awaited() > 1 {
            on.app.runtime.graveyard.results.wait_for_one();
            on.pass();
        }
        assert!(!on.here.join("a.txt").exists(), "premise: {:?}", on.said());
        assert_eq!(on.asked_to_delete(), None, "premise: they wait");
        ends(on, &removal);
        assert!(on.asked_to_delete().is_some(), "{:?}", on.said());
    });
}

/// A script opens a file over the list as keys wait there. What is typed next is
/// the file's, and those before it aren't, though the removal ends first.
#[test]
fn a_file_a_script_opens_drops_what_waited_and_says_so() {
    with_loop(|on| {
        let removal = removes_and(on, "jdd");
        let file = on.sub.join("b.txt");
        std::fs::write(&file, "a line\n".repeat(400)).unwrap();
        on.on(&file);
        let slow = ReadWatch::holding(&file);
        let effects = on.app.apply_lua_requests(vec![LuaRequest::Action {
            name: "enter_or_display".into(),
            count: None,
        }]);
        on.app.runtime.lua_events.applying_requests = false;
        on.run(effects);
        on.settle();
        assert!(on.said().contains("worked on files"), "{:?}", on.said());
        on.keys("jj");
        ends(on, &removal);
        slow.let_go();
        land_file(on);
        assert_eq!(pager(on).expect("a pager").scroll, 2, "`jj` was for it");
        assert_eq!(on.asked_to_delete(), None);
    });
}
