//! A start that fails before it looks for the program its tab had has started
//! nothing, and seen nothing end (#2494): its stand-in keeps that program, so
//! the next start looks for it, and a save made meanwhile names it. A start
//! looks before it asks for a place (#1851), so one with no place refuses
//! beside the program it found, and one that stops before its look is one
//! whose worker panicked. Every test counts the starts of one program that
//! outlives its spyc, or its jar.

use super::saved::{restored, saved_now};
use super::survivors::{
    end_it, gives_its_kill, outlived_its_spyc_and_jar, restart_shows, saved_and_crashed,
    starts_one_copy,
};
use super::*;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// `f`, while no jar has a place: a start of a tab in a jar fails, once it has
/// looked for the program the tab had.
fn with_no_place<T>(app: &mut App, dir: &Path, f: impl FnOnce(&mut App) -> T) -> T {
    let nowhere = vec![dir.join("missing").join("spyc")];
    let place = app.runtime.jar_place.as_mut().unwrap();
    let dirs = std::mem::replace(&mut place.dirs, nowhere);
    let done = f(app);
    app.runtime.jar_place.as_mut().unwrap().dirs = dirs;
    done
}

/// A program of a tab that ran without a jar, outliving its spyc: its pid and
/// the tab's save. What this spyc starts from here on, it starts in jars.
fn outlived_its_spyc(app: &mut App, dir: &Path) -> (i32, SavedTab) {
    app.state.active_project_mut().config.pane.jars = false;
    assert!(app.open_pane_tab_in(&hup_ignoring(dir), dir));
    eventually("its program started", || !starts(dir).is_empty());
    let first = starts(dir)[0];
    let saved = saved_and_crashed(app);
    assert!(
        saved.jar_socket.is_none() && saved.jar_program.is_some(),
        "premise: the save names the program, and no jar"
    );
    app.state.active_project_mut().config.pane.jars = true;
    (first, saved)
}

/// What the active tab holds once `why` is there: a stand-in's text comes
/// through its reader thread, after the start has landed.
fn says(app: &mut App, why: &str) -> String {
    let mut patience = crate::patience::Patience::new(format!("the tab to say {why:?}"));
    loop {
        let shown = held_text(app).replace('\n', "");
        if shown.contains(why) {
            return shown;
        }
        patience.tick(|| format!("it shows {shown:?}"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What a tab whose start failed for want of a place says.
const NO_PLACE: &str = "no place for the tab's jar";

/// What a tab whose start looked first and refused says.
const REFUSED: &str = "nothing was started";

/// The tab's start looked before it asked for a place, and refused, starting
/// nothing beside `first`: what the tab shows.
fn failed_beside(app: &mut App, dir: &Path, first: i32) -> String {
    let shown = says(app, REFUSED);
    assert!(!shown.contains(NO_PLACE), "it asked for a place: {shown}");
    assert_eq!(starts(dir), vec![first], "premise: nothing started");
    assert!(runs(first), "premise: the program runs");
    shown
}

/// Restore `saved` with no place for its jar.
fn restore_fails(app: &mut App, dir: &Path, saved: &SavedTab, first: i32) -> String {
    with_no_place(app, dir, |app| restored(app, dir, saved, 1));
    failed_beside(app, dir, first)
}

/// Restore `saved`, the start's worker panicking before it looks.
fn stopped(app: &mut App, dir: &Path, saved: &SavedTab) {
    let held = &crate::app::pane_starts::BEFORE_LAUNCH;
    held.lock().unwrap().push((
        saved.pane_id.clone(),
        Box::new(|| panic!("before the look")),
    ));
    restored(app, dir, saved, 1);
    assert!(
        held.lock()
            .unwrap()
            .iter()
            .all(|(t, _)| *t != saved.pane_id),
        "premise: the worker panicked"
    );
}

/// [`stopped`], and what a tab whose save names its program then says.
fn restore_stops(app: &mut App, dir: &Path, saved: &SavedTab, first: i32) -> String {
    stopped(app, dir, saved);
    let shown = says(app, "the tab's start stopped: before the look");
    assert_eq!(starts(dir), vec![first], "premise: nothing started");
    assert!(runs(first), "premise: the program runs");
    shown
}

/// `^a R` on the active tab with no place for its jar, once it has failed.
fn restart_fails(app: &mut App, dir: &Path) {
    with_no_place(app, dir, |app| {
        app.restart_active_tab();
        if restart_asked(app) {
            app.handle_key(key('y')).unwrap();
        }
        assert!(tabs(app).active().starting(), "premise: a start began");
        eventually("the restart to settle", || {
            app.apply_pane_starts();
            !tabs(app).active().starting()
        });
    });
    says(app, REFUSED);
}

/// Nothing started beside `first`, which runs on; `shown` says what did.
fn still_one_copy(dir: &Path, first: i32, shown: &str) {
    let all = starts(dir);
    let now: Vec<i32> = all.iter().copied().filter(|p| runs(*p)).collect();
    // The copies too many go with the test; `first` runs on for what comes next.
    let _copies = Ends(all.iter().copied().filter(|p| *p != first).collect());
    assert_eq!(
        (all, now),
        (vec![first], vec![first]),
        "a second copy started beside the program (started, running): {shown}"
    );
}

/// `^a R` starts nothing beside `first` and names it, and starts the tab, one
/// copy, once it has gone.
fn looks_first(app: &mut App, dir: &Path, first: i32) {
    let shown = restart_shows(app, dir, 1);
    still_one_copy(dir, first, &shown);
    assert!(
        shown.contains(&format!("kill {first}")),
        "the refusal doesn't name the program: {shown}"
    );
    end_it(first);
    starts_one_copy(app, dir, first);
}

/// A restore that failed, with no place for its jar or, where `failing`
/// restarts then have none, before it looked.
fn fails_then_looks(failing: usize) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let mut said = if failing == 0 {
            restore_fails(&mut app, dir.path(), &saved, first)
        } else {
            restore_stops(&mut app, dir.path(), &saved, first)
        };
        for _ in 0..failing {
            restart_fails(&mut app, dir.path());
            said = failed_beside(&mut app, dir.path(), first);
        }
        looks_first(&mut app, dir.path(), first);
        assert!(
            gives_its_kill(&said, first) && said.contains("and then ^a R starts this tab"),
            "the tab promised a start its program holds up: {said}"
        );
    });
}

#[test]
fn a_restart_after_a_restore_that_failed_first_looks_for_the_program() {
    fails_then_looks(0);
}

/// The restart's own start fails too, and its stand-in keeps the program.
#[test]
fn a_restart_after_a_restart_that_failed_first_looks_for_the_program() {
    fails_then_looks(1);
}

/// A restore whose worker panicked before it looked leaves the program too,
/// for a save to name and the next start to look for.
#[test]
fn a_restart_after_a_restore_whose_worker_panicked_first_looks_for_the_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        crate::app::pane_starts::BEFORE_LAUNCH
            .lock()
            .unwrap()
            .push((
                saved.pane_id.clone(),
                Box::new(|| panic!("before the look")),
            ));
        restored(&mut app, dir.path(), &saved, 1);
        let said = says(&mut app, "the tab's start stopped: before the look");
        still_one_copy(dir.path(), first, &said);
        assert!(
            said.contains("once the program this tab had has ended"),
            "the tab promised a start its program holds up: {said}"
        );
        let named = saved_now(&mut app).jar_program;
        looks_first(&mut app, dir.path(), first);
        assert_eq!(named, saved.jar_program, "the failed tab's save");
    });
}

/// `y` to running tabs without jars starts the failed tab again on a PTY of
/// spyc's: it looks first too.
#[test]
fn the_offer_to_run_without_jars_looks_for_a_failed_tabs_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        restore_stops(&mut app, dir.path(), &saved, first);
        let tab = tabs(&mut app).active_info().id.clone();
        app.tab_has_no_usable_jar(app.state.active, tab, (None, None), "none here");
        app.handle_key(key('y')).unwrap();
        app.run_tabs_without_jars();
        eventually("the tab to start or refuse", || {
            starts(dir.path()).len() > 1
                || held_text(&mut app)
                    .replace('\n', "")
                    .contains("nothing was started")
        });
        let shown = held_text(&mut app).replace('\n', "");
        still_one_copy(dir.path(), first, &shown);
        looks_first(&mut app, dir.path(), first);
    });
}

/// A save of the failed tab names the program, and a kill gone to it, so a
/// restore of it looks.
fn a_failed_tabs_save_names_its_program(state: SavedProgramState) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, mut saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        saved.program_state = state;
        restore_stops(&mut app, dir.path(), &saved, first);
        restart_fails(&mut app, dir.path());
        let again = saved_and_crashed(&mut app);
        let shown = restored(&mut app, dir.path(), &again, 1);
        still_one_copy(dir.path(), first, &shown);
        assert_eq!(
            (again.jar_program, again.program_state),
            (saved.jar_program, state)
        );
        looks_first(&mut app, dir.path(), first);
    });
}

#[test]
fn a_save_of_a_tab_whose_start_failed_first_names_its_program() {
    a_failed_tabs_save_names_its_program(SavedProgramState::Running);
}

#[test]
fn a_save_of_a_told_tab_whose_start_failed_first_says_it_was_told() {
    a_failed_tabs_save_names_its_program(SavedProgramState::ToldToEnd);
}

/// A save that names nobody spyc can look for refuses the tab at a restore,
/// and still does once that restore failed, with no place or before it looked:
/// `^a R` starts nothing, and a save of the tab doesn't say its program ended.
fn names_nobody_after_a_failed_start(edit: fn(&mut SavedTab)) {
    names_nobody_after(restore_fails, edit);
    names_nobody_after(
        |app, dir, saved, first| {
            stopped(app, dir, saved);
            failed_beside(app, dir, first)
        },
        edit,
    );
}

fn names_nobody_after(
    fails: fn(&mut App, &Path, &SavedTab, i32) -> String,
    edit: fn(&mut SavedTab),
) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, mut saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        edit(&mut saved);
        let said = fails(&mut app, dir.path(), &saved, first);
        let state = saved_now(&mut app).program_state;
        let shown = restart_shows(&mut app, dir.path(), 1);
        still_one_copy(dir.path(), first, &shown);
        assert_ne!(state, SavedProgramState::Ended);
        for text in [&said, &shown] {
            assert!(
                text.contains("can't be restarted") && text.contains("^a x"),
                "{text}"
            );
        }
    });
}

#[test]
fn a_mid_start_save_whose_restore_failed_first_never_restarts() {
    names_nobody_after_a_failed_start(|saved| saved.program_state = SavedProgramState::Starting);
}

#[test]
fn a_save_naming_no_program_whose_restore_failed_first_never_restarts() {
    names_nobody_after_a_failed_start(|saved| saved.jar_program = None);
}

/// A restored tab's jar runs as the restore asks it and has gone by the time
/// its start fails, the program outliving it: that jar may have run a program
/// started since the save, so nothing names it, and `^a R` starts nothing.
#[test]
fn a_restore_whose_jar_went_before_it_failed_starts_no_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_now(&mut app);
        crash_away(&mut app, &socket);
        let jar_goes = Box::new(move || {
            panics_away(&socket, jar);
            eventually("the jar to have gone", || {
                !runs(jar.as_raw_nonzero().get())
                    && crate::pane::jar::held(Some(&socket), None).is_none()
            });
        });
        crate::app::pane_starts::BEFORE_LAUNCH
            .lock()
            .unwrap()
            .push((saved.pane_id.clone(), jar_goes));
        restore_fails(&mut app, dir.path(), &saved, first);
        let shown = restart_shows(&mut app, dir.path(), 1);
        still_one_copy(dir.path(), first, &shown);
        assert!(
            !shown.contains("kill") && shown.contains("can't be restarted"),
            "the refusal goes by the save's program: {shown}"
        );
    });
}

/// The jar a save names runs a program started since the save, as one a
/// restore of an older save finds may, and has gone by the time the restore's
/// start looks, that program outliving it. The save's own program has ended,
/// which says nothing of the newer one, so the restore starts nothing.
#[test]
fn a_restore_whose_jar_went_running_a_newer_program_starts_no_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        end_it(first);
        restored(&mut app, dir.path(), &saved, 1);
        eventually("the newer program started", || {
            starts(dir.path()).len() == 2
        });
        eventually("the newer program's tab to land", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        let second = starts(dir.path())[1];
        let _ends = Ends(vec![second]);
        let socket = saved.jar_socket.clone().unwrap();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        crash_away(&mut app, &socket);
        assert!(
            crate::pane::jar::held(Some(&socket), saved.jar_process).is_some(),
            "premise: the save's jar runs as the restore asks it"
        );
        let jar_goes = Box::new(move || {
            panics_away(&socket, rustix::process::Pid::from_raw(jar).unwrap());
            eventually("the jar to have gone", || {
                !runs(jar) && crate::pane::jar::held(Some(&socket), None).is_none()
            });
        });
        crate::app::pane_starts::BEFORE_LAUNCH
            .lock()
            .unwrap()
            .push((saved.pane_id.clone(), jar_goes));
        let shown = restored(&mut app, dir.path(), &saved, 2);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert!(runs(second), "premise: the newer program runs on");
        assert_eq!(
            all,
            vec![first, second],
            "a copy started beside the newer program: {shown}"
        );
        assert!(shown.contains("can't be restarted"), "{shown}");
        let state = saved_now(&mut app).program_state;
        assert_ne!(state, SavedProgramState::Ended, "{shown}");
        let shown = restart_shows(&mut app, dir.path(), 2);
        assert_eq!(starts(dir.path()), vec![first, second], "{shown}");
    });
}

/// A restart whose jar went before its kill, with nothing of the program left,
/// and that then failed, has nothing left to look for: `^a R` starts the tab.
#[test]
fn a_restart_that_failed_once_it_found_the_program_gone_starts_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        with_no_place(&mut app, dir.path(), |app| {
            app.restart_active_tab();
            assert!(restart_asked(app), "premise: ^a R asks");
            stop(jar);
            app.handle_key(key('y')).unwrap();
            eventually("the restart to wait on its jar", || {
                app.apply_pane_starts();
                held_text(app).contains("Ending its program in its jar first")
            });
            end_it(first);
            killed(&socket, jar);
            eventually("the restart to settle", || {
                app.apply_pane_starts();
                !tabs(app).active().starting()
            });
        });
        says(&mut app, NO_PLACE);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// A new tab whose start failed had no program, so `^a R` starts it.
#[test]
fn a_new_tab_whose_start_failed_starts_at_the_next_restart() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        with_no_place(&mut app, dir.path(), |app| {
            assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
            eventually("the start to fail", || {
                app.apply_pane_starts();
                !tabs(app).active().starting()
            });
        });
        assert!(starts(dir.path()).is_empty(), "premise: nothing started");
        let shown = restart_shows(&mut app, dir.path(), 0);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 1, "{shown}");
    });
}
