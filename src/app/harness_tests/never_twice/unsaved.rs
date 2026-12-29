//! What a spyc that crashes before its next save leaves for a restore
//! (#2541): the marks of the starts since, which say what each restart
//! replaced. `tests/handover_faults/restarted.rs` crashes a real one.

use super::survivors::restart_shows;
use super::*;
use crate::pane::jar::start_mark::{Start, left_in};

/// The starts marked in the app's tokens directory.
fn marked(dir: &Path) -> Vec<Start> {
    left_in(&dir.join("tokens"))
}

/// The active tab's id, and its program's pid.
fn tab_now(app: &mut App) -> (String, Option<u32>) {
    let tabs = tabs(app);
    (tabs.active_info().id.clone(), tabs.active().process_id())
}

/// A tab saved once running: its id then.
fn saved_tab_running(app: &mut App, dir: &Path) -> String {
    // As one a spyc runs has, so each save goes to the one file.
    app.state.session_id = Some(1);
    marked_tab(app, dir);
    assert!(app.autosave_now());
    assert_eq!(marked(dir), [], "a save that lists the tab left its mark");
    tab_now(app).0
}

/// The one mark left says the tab as it is now replaced `before`, and a save
/// takes it.
fn follows(app: &mut App, dir: &Path, before: &[String], shown: &str) {
    let (id, program) = tab_now(app);
    let left = marked(dir);
    let last: Vec<&Start> = left.iter().filter(|s| s.tab == id).collect();
    assert_eq!(last.len(), 1, "{left:?}: {shown}");
    assert_eq!(last[0].replaces, before);
    assert_eq!(last[0].program.map(|p| p.pid), program, "{left:?}");
    assert!(last[0].jar.is_some() && last[0].socket.is_some());
    assert!(app.autosave_now());
    assert_eq!(marked(dir), [], "the save left a mark");
    let restarted = restart_shows(app, dir, starts(dir).len());
    assert_eq!(
        marked(dir)[0].replaces,
        [id],
        "an id no save names any more is said still: {restarted}"
    );
}

/// `^a R` with no `spyc-jar` to run, once it has failed.
pub(super) fn restart_fails(app: &mut App, dir: &Path) {
    let missing = dir.join("no-such-jar");
    let place = app.runtime.jar_place.as_mut().unwrap();
    let binary = std::mem::replace(&mut place.binary, missing);
    app.restart_active_tab();
    if restart_asked(app) {
        app.handle_key(key('y')).unwrap();
    }
    assert!(tabs(app).active().starting(), "premise: a start began");
    eventually("the restart to settle", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
    app.runtime.jar_place.as_mut().unwrap().binary = binary;
    // Not without a jar either, which it offers.
    app.handle_key(key('n')).unwrap();
    assert_eq!(starts(dir).len(), 1, "premise: nothing started");
}

/// `^a R` twice between two saves: the save on disk names the tab by the id it
/// had before both.
#[test]
fn a_tab_restarted_twice_since_its_save_is_marked_as_both() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = saved_tab_running(&mut app, dir.path());
        restart_shows(&mut app, dir.path(), 1);
        let second = tab_now(&mut app).0;
        let shown = restart_shows(&mut app, dir.path(), 2);
        let _ends = Ends(starts(dir.path()));
        follows(&mut app, dir.path(), &[first, second], &shown);
        let _ends = Ends(starts(dir.path()));
    });
}

/// A restart that failed started nothing, so it leaves nothing to follow; the
/// tab knows still what the save on disk calls it, for a restart that starts
/// something to say.
#[test]
fn a_restart_that_failed_leaves_no_mark_and_the_saved_id_known() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = saved_tab_running(&mut app, dir.path());
        restart_fails(&mut app, dir.path());
        assert_eq!(marked(dir.path()), [], "a failed restart left a mark");
        assert_ne!(tab_now(&mut app).0, first, "premise: the tab has a new id");
        let known = tabs(&mut app).active().host.forget.replaced();
        assert_eq!(known, [first]);
        assert!(app.autosave_now());
        let known = tabs(&mut app).active().host.forget.replaced();
        assert_eq!(known, [""; 0], "an id no save names any more");
    });
}

/// A restarted tab whose jar ended its lease before a save lists the tab:
/// taken back, it knows still what the save on disk calls it, though no mark
/// says so, as none does after a restart that failed.
#[test]
fn a_tab_taken_back_knows_still_the_id_its_save_has() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = saved_tab_running(&mut app, dir.path());
        restart_shows(&mut app, dir.path(), 1);
        let _ends = Ends(starts(dir.path()));
        for entry in std::fs::read_dir(dir.path().join("tokens")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|x| x == "starting") {
                std::fs::remove_file(path).unwrap();
            }
        }
        assert_eq!(marked(dir.path()), [], "premise: no mark is left");
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        eventually("the tab was taken back", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            tabs(&mut app).active().adopted()
        });
        let known = tabs(&mut app).active().host.forget.replaced();
        assert_eq!(known, [first]);
    });
}

/// `:hooks on!`'s restart gives the tab a new id by a path of its own: its
/// mark says the id a save knows too.
#[test]
fn a_tab_hooks_on_restarted_is_marked_with_the_saved_id() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = saved_tab_running(&mut app, dir.path());
        let idx = tabs(&mut app).active_index();
        let cmd = tabs(&mut app).active_info().command.clone();
        assert!(app.spawn_agent_into_tab(idx, &cmd, dir.path(), None));
        eventually("the restarted program to start", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2 && !tabs(&mut app).active().starting()
        });
        let _ends = Ends(starts(dir.path()));
        follows(&mut app, dir.path(), &[first], ":hooks on!");
        let _ends = Ends(starts(dir.path()));
    });
}
