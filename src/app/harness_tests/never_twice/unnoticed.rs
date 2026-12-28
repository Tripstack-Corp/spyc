//! Changes to a start's look that no other test noticed (#2571): an old save
//! that says "ended" whose jar runs a newer program, a restore that fails
//! before its look with its jar held, and a refusal that keeps that a kill went.

use super::saved::{restored, saved_now};
use super::survivors::{end_it, outlived_its_spyc_and_jar, restart_shows, saved_and_crashed};
use super::*;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// A tab whose first program ended and which a restore started again, that
/// spyc then crashed: the two programs, the jar that runs the second, its
/// socket, and the save from before the second.
fn started_since_its_save(
    app: &mut App,
    dir: &Path,
) -> ([i32; 2], rustix::process::Pid, PathBuf, SavedTab) {
    let program = hup_ignoring(dir);
    let (first, saved) = outlived_its_spyc_and_jar(app, dir, &program);
    end_it(first);
    restored(app, dir, &saved, 1);
    lands(app);
    let second = starts(dir)[1];
    let socket = saved.jar_socket.clone().unwrap();
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    crash_away(app, &socket);
    assert!(
        crate::pane::jar::held(Some(&socket), saved.jar_process).is_some(),
        "premise: the save's jar runs"
    );
    let jar = rustix::process::Pid::from_raw(jar).unwrap();
    ([first, second], jar, socket, saved)
}

/// The jar goes, the program it ran running on.
fn jar_goes(jar: rustix::process::Pid, socket: &Path) {
    panics_away(socket, jar);
    eventually("the jar to have gone", || {
        !runs(jar.as_raw_nonzero().get()) && crate::pane::jar::held(Some(socket), None).is_none()
    });
}

/// Have the start of `tab` run `first_thing` before its look.
fn before_its_look(tab: &SavedTab, first_thing: Box<dyn FnOnce() + Send>) {
    let held = &crate::app::pane_starts::BEFORE_LAUNCH;
    held.lock()
        .unwrap()
        .push((tab.pane_id.clone(), first_thing));
}

/// An old save says that its tab's program ended. Its jar runs a program
/// started since, and goes before the restore's start looks: what the save saw
/// end says nothing of that one, so nothing starts beside it.
#[test]
fn a_save_that_says_ended_starts_nothing_beside_its_jars_newer_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (both, jar, socket, mut saved) = started_since_its_save(&mut app, dir.path());
        let _ends = Ends(both.to_vec());
        saved.program_state = SavedProgramState::Ended;
        before_its_look(&saved, Box::new(move || jar_goes(jar, &socket)));
        let shown = restored(&mut app, dir.path(), &saved, 2);
        let _started = Ends(starts(dir.path()));
        assert!(runs(both[1]), "premise: the newer program runs on");
        assert_eq!(
            starts(dir.path()),
            both,
            "a copy started beside it: {shown}"
        );
        let state = saved_now(&mut app).program_state;
        assert_ne!(state, SavedProgramState::Ended, "{shown}");
    });
}

/// A restore fails before its look, its jar running a program started since
/// its save. That jar then goes: `^a R` doesn't go by the save's program, which
/// has ended, and starts nothing beside the newer one.
#[test]
fn a_restore_that_failed_with_its_jar_held_leaves_no_ended_program_to_go_by() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (both, jar, socket, saved) = started_since_its_save(&mut app, dir.path());
        let _ends = Ends(both.to_vec());
        before_its_look(&saved, Box::new(|| panic!("before the look")));
        let failed = restored(&mut app, dir.path(), &saved, 2);
        assert_eq!(starts(dir.path()), both, "premise: it failed: {failed}");
        jar_goes(jar, &socket);
        let shown = restart_shows(&mut app, dir.path(), 2);
        let _started = Ends(starts(dir.path()));
        assert!(runs(both[1]), "premise: the newer program runs on");
        assert_eq!(
            starts(dir.path()),
            both,
            "a copy started beside it: {shown}"
        );
    });
}

/// A start refused beside a program told to end keeps that a kill went, for
/// the tab's next save: without a jar, as a restore is refused.
#[test]
fn a_refused_restore_without_a_jar_keeps_that_its_program_was_told_to_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.active_project_mut().config.pane.jars = false;
        assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let mut saved = saved_and_crashed(&mut app);
        saved.program_state = SavedProgramState::ToldToEnd;
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(starts(dir.path()), vec![first], "premise: refused: {shown}");
        let state = saved_now(&mut app).program_state;
        assert_eq!(state, SavedProgramState::ToldToEnd, "{shown}");
    });
}

/// The same of a tab whose jar has gone: left beside its program by the
/// restore, and then refused by `^a R`, with jars and without.
fn a_refused_restart_keeps_the_kill(jars: bool) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        saved.program_state = SavedProgramState::ToldToEnd;
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let left = saved_now(&mut app).program_state;
        assert_eq!(
            left,
            SavedProgramState::ToldToEnd,
            "left beside it: {shown}"
        );
        app.state.active_project_mut().config.pane.jars = jars;
        let shown = restart_shows(&mut app, dir.path(), 1);
        assert_eq!(starts(dir.path()), vec![first], "premise: refused: {shown}");
        let state = saved_now(&mut app).program_state;
        assert_eq!(state, SavedProgramState::ToldToEnd, "once refused: {shown}");
    });
}

#[test]
fn a_refused_restart_keeps_that_its_program_was_told_to_end() {
    a_refused_restart_keeps_the_kill(true);
}

#[test]
fn a_refused_restart_without_jars_keeps_that_its_program_was_told_to_end() {
    a_refused_restart_keeps_the_kill(false);
}
