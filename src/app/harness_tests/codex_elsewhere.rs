//! #2753: a codex tab moved to a spyc of its own beside others in its
//! directory. Neither spyc gives a tab the conversation of a tab the other has.

use super::codex_pins::{BESIDE, MINE, Place, another_second, at, goes_on, ids, in_jars, known};
use super::codex_pins::{program_started, scan};
use super::jar_orphans::crash;
use super::jar_start::{end, eventually, jar_says, land, tabs};
use super::restore_prompts::{saved_at, session_of};
use super::*;
use crate::state::sessions::{Manifest, SavedTab};

/// Open a codex tab, the `count`th start: when its program started.
fn opens(place: &Place, app: &mut App, count: usize) -> u64 {
    place.open(app, count);
    land(app);
    app.apply_codex_session_pins();
    let started = program_started(app);
    // The next codex starts in other seconds than this one.
    eventually("a later second", || {
        crate::sysinfo::epoch_secs() > started + 3
    });
    started
}

/// `:detach tab` of the active tab, once the session it moves to is saved and
/// its jar runs: the tab as that session has it.
fn detaches(app: &mut App) -> SavedTab {
    let info = tabs(app).active_info();
    let (pane, owner) = (info.id.clone(), info.claim_owner.clone());
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let moved = app.moved_tab_manifest(&pane, &owner, "MOVED").unwrap();
    app.let_tab_go(&pane, owner, "MOVED");
    eventually("the tab's jar hears its owner go", || {
        jar_says(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    moved.projects[0].tabs[0].clone()
}

/// The spyc of the session `tab` moved to, its program taken back.
fn has(spyc: &dyn Fn() -> App, tab: SavedTab) -> App {
    let mut app = spyc();
    let session = Manifest {
        id: crate::state::sessions::new_id(),
        ..session_of(&[tab])
    };
    app.restore_session(&session);
    land(&mut app);
    assert!(tabs(&mut app).active().adopted(), "premise: taken back");
    // The loop's next pass.
    app.apply_codex_session_pins();
    another_second();
    app
}

/// The idle one of two tabs is detached, and the one in use is gone on in: the
/// idle one isn't given that conversation, and gets its own once it begins.
#[test]
fn a_detached_idle_tab_is_never_given_the_one_left_behind() {
    in_jars(|place, spyc| {
        let mut left = spyc();
        let first = opens(place, &mut left, 1);
        let mine = place.conversation(MINE, &at(first));
        scan(&mut left);
        let second = opens(place, &mut left, 2);
        assert_eq!(ids(&mut left), known(&[Some(MINE), None]), "premise");
        let moved = detaches(&mut left);
        let mut moved = has(spyc, moved);
        goes_on(&mine);
        scan(&mut moved);
        assert_eq!(ids(&mut moved), known(&[None]), "the tab left behind is");
        another_second();
        place.conversation(BESIDE, &at(second));
        scan(&mut moved);
        assert_eq!(ids(&mut moved), known(&[Some(BESIDE)]));
        scan(&mut left);
        assert_eq!(ids(&mut left), known(&[Some(MINE)]));
        end(&mut moved);
        end(&mut left);
    });
}

/// The tab left behind ends with its spyc. What it wrote is still its own.
#[test]
fn a_detached_idle_tab_is_not_given_one_whose_codex_has_ended() {
    in_jars(|place, spyc| {
        let mut left = spyc();
        let first = opens(place, &mut left, 1);
        let mine = place.conversation(MINE, &at(first));
        scan(&mut left);
        opens(place, &mut left, 2);
        let moved = detaches(&mut left);
        let mut moved = has(spyc, moved);
        goes_on(&mine);
        assert!(left.autosave_now(), "premise: it is saved as it quits");
        let program = tabs(&mut left).active().host.jar_facts().program().unwrap();
        end(&mut left);
        eventually("codex to end", || !crate::pane::jar::runs(program));
        scan(&mut moved);
        assert_eq!(ids(&mut moved), known(&[None]));
        end(&mut moved);
    });
}

/// Two idle tabs, each detached to a session of its own. The first is used:
/// the other isn't given its conversation, whichever spyc looks first.
#[test]
fn two_idle_tabs_detached_apart_each_get_their_own() {
    in_jars(|place, spyc| {
        let mut left = spyc();
        let first = opens(place, &mut left, 1);
        let second = opens(place, &mut left, 2);
        let moved = [detaches(&mut left), detaches(&mut left)];
        let [mut b, mut a] = moved.map(|tab| has(spyc, tab));
        for app in [&mut a, &mut b] {
            assert!(app.autosave_now(), "premise: each session is saved");
        }
        place.conversation(MINE, &at(first));
        scan(&mut b);
        assert_eq!(ids(&mut b), known(&[None]), "the first one's");
        scan(&mut a);
        assert_eq!(ids(&mut a), known(&[Some(MINE)]));
        another_second();
        place.conversation(BESIDE, &at(second));
        scan(&mut a);
        scan(&mut b);
        assert_eq!(ids(&mut a), known(&[Some(MINE)]));
        assert_eq!(ids(&mut b), known(&[Some(BESIDE)]));
        end(&mut a);
        end(&mut b);
    });
}

/// A tab detached and brought back by `:attach tab` is the same codex, not a
/// second one: it is given its conversation, begun after.
#[test]
fn a_tab_that_comes_back_is_the_codex_that_left() {
    in_jars(|place, spyc| {
        let mut left = spyc();
        let first = opens(place, &mut left, 1);
        place.conversation(MINE, &at(first));
        scan(&mut left);
        let second = opens(place, &mut left, 2);
        let moved = detaches(&mut left);
        let mut moved = has(spyc, moved);
        let back = saved_at(&mut moved, 0);
        crash(moved);
        left.take_tabs("MOVED", &session_of(&[back]));
        land(&mut left);
        let last = tabs(&mut left).len() - 1;
        tabs(&mut left).switch_to(last);
        assert!(tabs(&mut left).active().adopted(), "premise: taken back");
        another_second();
        place.conversation(BESIDE, &at(second));
        scan(&mut left);
        assert_eq!(ids(&mut left), known(&[Some(MINE), Some(BESIDE)]));
        end(&mut left);
        tabs(&mut left).switch_to(0);
        end(&mut left);
    });
}
