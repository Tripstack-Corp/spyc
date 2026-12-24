//! A tab whose start failed, or whose jar went, once spyc knows that nothing
//! of its program runs: `^a R` starts it again, one copy (#2532, #2553).
//! Each once refused for good.

use super::saved::{restored, saved_now};
use super::survivors::{
    end_it, outlived_its_spyc_and_jar, refuses_beside, restart_shows, saved_and_crashed,
    starts_one_copy,
};
use super::*;
use crate::state::sessions::SavedProgramState;

/// Until the active tab's start has landed.
fn lands(app: &mut App) {
    eventually("the start to land", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
}

/// #2532: `^a R` on a live tab saw its program end, and the new jar then
/// couldn't start: a save says it ended, and the next `^a R` starts it.
#[test]
fn a_restart_that_ended_its_program_and_then_failed_starts_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let place = app.runtime.jar_place.as_mut().unwrap();
        let nowhere = vec![dir.path().join("missing").join("spyc")];
        let dirs = std::mem::replace(&mut place.dirs, nowhere);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        lands(&mut app);
        assert!(!runs(first), "premise: the restart ended the program");
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        app.runtime.jar_place.as_mut().unwrap().dirs = dirs;
        let state = saved_now(&mut app).program_state;
        starts_one_copy(&mut app, dir.path(), first);
        assert_eq!(state, SavedProgramState::Ended, "what a save says");
    });
}

/// #2532: a tab's jar that ended before spyc asked it for its program ran
/// nothing, so `^a R` starts the tab.
#[test]
fn a_tab_whose_jar_ended_unasked_starts_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let dies = crate::app::harness_tests::jar_start::script(dir.path(), "dies", "exit 3\n");
        let mut app = jar_app(dir.path(), dies, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
        let starting = app.session_fingerprint();
        lands(&mut app);
        assert!(starts(dir.path()).is_empty(), "premise: nothing ran");
        assert_ne!(
            starting,
            app.session_fingerprint(),
            "a save made as it started is never replaced"
        );
        app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
        let shown = restart_shows(&mut app, dir.path(), 0);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 1, "{shown}");
    });
}

/// #2585, #2594: a save made as a restore's start has begun nothing names the
/// program its own save did. One of that save starts nothing beside it, and
/// starts the tab once it has ended.
#[test]
fn a_save_made_as_a_restore_waits_names_the_program_to_look_for() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        // The restore's jar has gone, and what it left with it.
        end_it(first);
        let (go, held) = std::sync::mpsc::channel::<()>();
        let stops = Box::new(move || {
            let _ = held.recv();
            panic!("the spyc crashed here");
        });
        let before = &crate::app::pane_starts::BEFORE_LAUNCH;
        (before.lock().unwrap()).push((saved.pane_id.clone(), stops));
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            crate::app::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None
        ));
        let waiting = saved_now(&mut app);
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        drop(go);
        assert_eq!(
            (waiting.program_state, waiting.jar_program),
            (SavedProgramState::Starting, saved.jar_program)
        );
        let shown = restored(&mut app, dir.path(), &waiting, 1);
        eventually("the tab to start", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1 || held_text(&mut app).contains("can't be restarted")
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{shown}");
    });
}

/// #2585: a quit as a tab whose lease lapsed is taken back saves the program
/// that tab ran, for a restore to look for.
#[test]
fn a_save_made_as_a_tab_is_taken_back_names_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let landed = saved_now(&mut app);
        assert!(landed.jar_program.is_some(), "premise: it is named");
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        let meanwhile = saved_now(&mut app);
        assert_eq!(
            (meanwhile.program_state, meanwhile.jar_program),
            (SavedProgramState::Starting, landed.jar_program)
        );
        lands(&mut app);
    });
}

/// The same save, the program it names running on: refused beside it, with
/// its `kill`.
#[test]
fn a_restore_of_such_a_save_starts_nothing_beside_the_program_it_names() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        saved.program_state = SavedProgramState::Starting;
        restored(&mut app, dir.path(), &saved, 1);
        refuses_beside(&mut app, dir.path(), first);
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// #2553: a tab restored as its jar ends, its program over, is left
/// `[detached]`; once that jar has gone, `^a R` starts it, whether or not
/// spyc has seen the jar go.
fn restored_as_its_jar_ends(seen: bool) {
    let dir = short_dir();
    let at = dir.path().join("files-gone");
    fifo(&at);
    let never = "SPYC_JAR_SOCKET_FIRST_CHECK_MS=3600000 SPYC_JAR_SOCKET_CHECK_MS=3600000";
    let ends_slowly = pausing_jar(dir.path(), "files-gone", never);
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), ends_slowly, crate::pane::jar::place::HOLD);
        let (first, _, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        end_it(first);
        let holding = reached(&at);
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert!(tabs(&mut app).active().detached(), "premise: {shown}");
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
        drop(holding);
        eventually("the jar to have gone", || !runs(jar.as_raw_nonzero().get()));
        if seen {
            eventually("the tab to read that its jar has gone", || {
                app.apply_pane_starts();
                app.drain_pane_output();
                tabs(&mut app).mark_exited();
                app.retake_lapsed_tabs();
                let tab = tabs(&mut app).active_info();
                tab.label
                    .as_given(crate::pane::tabs::AsGiven::ForTest)
                    .ends_with("[jar lost]")
            });
        }
        starts_one_copy(&mut app, dir.path(), first);
    });
}

#[test]
fn a_tab_restored_as_its_jar_ends_starts_once_that_has_gone() {
    restored_as_its_jar_ends(false);
}

#[test]
fn a_tab_restored_as_its_jar_ends_starts_once_spyc_has_seen_that_go() {
    restored_as_its_jar_ends(true);
}
