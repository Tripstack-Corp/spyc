//! A start looks for the program its tab had before anything that can
//! refuse it, and one refused before that look, or stopped, leaves a tab
//! that never reads as ended, here or in its save (#1851). A restart whose
//! program's end wasn't seen, its jar left running without this spyc, names
//! that program while it runs and never starts beside what another spyc
//! started there meanwhile (#2025).

use super::super::unseen_ends::unseen_tab;
use super::saved::{restored, saved_now};
use super::survivors::{end_it, gives_its_kill, refuses_beside, restart_shows, saved_and_crashed};
use super::*;
use crate::pane::earlier::Earlier;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// A tab without a jar, its program ignoring the hangup, its spyc crashed:
/// the program, which runs on, and the tab's save.
fn outlived_its_spyc(app: &mut App, dir: &Path) -> (i32, SavedTab) {
    app.open_tab_outside_a_jar(&hup_ignoring(dir), dir);
    eventually("its program started", || !starts(dir).is_empty());
    let first = starts(dir)[0];
    let saved = saved_and_crashed(app);
    assert!(
        saved.jar_socket.is_none() && saved.jar_program.is_some(),
        "premise: the save names the program and no jar"
    );
    (first, saved)
}

/// Give `app` a socket directory whose path is too long for a socket; the
/// place it had.
fn too_long_a_directory(app: &mut App, dir: &Path) -> crate::pane::jar::Place {
    let short = app.runtime.jar_place.clone().unwrap();
    let mut long = short.clone();
    let base = dir.join("d".repeat(100));
    long.dirs = vec![base.clone(), base.join("jars")];
    app.runtime.jar_place = Some(long);
    short
}

/// A tab restored beside its program, which runs on, by a spyc whose socket
/// directory has too long a path. Nothing starts beside the program: not at
/// the restore, nor at a restore of the save that tab makes, by a spyc whose
/// directory will do, nor at `^a R`.
#[test]
fn a_start_refused_for_its_long_directory_never_runs_a_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let short = too_long_a_directory(&mut app, dir.path());
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let again = saved_and_crashed(&mut app);
        app.runtime.jar_place = Some(short);
        let then = restored(&mut app, dir.path(), &again, 1);
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a copy started beside the program, saved as {:?}: {shown} | {then}",
            again.program_state
        );
        assert!(runs(first), "premise: the program runs on");
        assert_eq!(again.program_state, SavedProgramState::Running, "{shown}");
        assert!(
            gives_its_kill(&shown, first),
            "the tab doesn't name what runs: {shown}"
        );
        refuses_beside(&mut app, dir.path(), first);
    });
}

/// A start whose worker stops before it has looked (a test's fault, as a
/// panic stops it) leaves a tab whose program may run on: `^a R` starts no
/// copy beside it, and its save never says it ended.
#[test]
fn a_start_that_stops_before_its_look_never_reads_as_ended() {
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
                Box::new(|| panic!("a test's fault, before the look")),
            ));
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let state = saved_now(&mut app).program_state;
        let then = restart_shows(&mut app, dir.path(), 1);
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a copy started beside the program, the tab saved as {state:?}: {shown} | {then}"
        );
        assert_eq!(state, SavedProgramState::Running, "{shown}");
    });
}

/// A restart of `app`'s tab whose jar `jar` is stopped, refused as that
/// jar doesn't answer; the jar then runs on.
fn refused_by_a_silent_jar(app: &mut App, jar: rustix::process::Pid) {
    app.restart_active_tab();
    assert!(restart_asked(app), "premise: ^a R asks");
    stop(jar);
    app.handle_key(key('y')).unwrap();
    eventually("the restart to refuse, its jar silent", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
    rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
}

/// A restart refused by a silent jar leaves the jar running without this
/// spyc; another spyc takes the tab back, restarts it, and then loses that
/// jar, the new copy running on. `then`, given the first spyc and its save of
/// the tab as refused, starts nothing beside that copy; it returns what the
/// tab shows.
fn beside_another_spycs_copy(then: impl FnOnce(&mut App, &Path, &SavedTab) -> String) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut one = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut one, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_now(&mut one);
        refused_by_a_silent_jar(&mut one, jar);
        let refused = saved_now(&mut one);
        eventually("the jar has no owner", || owner_none(&socket));
        let mut two = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        restored(&mut two, dir.path(), &saved, 1);
        assert!(
            tabs(&mut two).active().adopted(),
            "premise: the other spyc took the tab back"
        );
        restart_shows(&mut two, dir.path(), 1);
        eventually("the other spyc's copy", || starts(dir.path()).len() == 2);
        let second = starts(dir.path())[1];
        let _second = Ends(vec![second]);
        let theirs = tabs(&mut two).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&theirs, "pid").unwrap().parse().unwrap();
        killed(&theirs, rustix::process::Pid::from_raw(jar).unwrap());
        eventually("both jars to have gone", || {
            !runs(jar)
                && [&theirs, &socket]
                    .iter()
                    .all(|s| crate::pane::jar::held(Some(s), None).is_none())
        });
        assert!(
            !runs(first) && runs(second),
            "premise: only the second runs"
        );
        let shown = then(&mut one, dir.path(), &refused);
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()),
            vec![first, second],
            "a copy started beside the other spyc's: {shown}"
        );
    });
}

/// The first spyc can't see that copy, so its `^a R` starts nothing.
#[test]
fn a_restart_refused_by_a_silent_jar_never_starts_beside_another_spycs_copy() {
    beside_another_spycs_copy(|one, dir, _| restart_shows(one, dir, 2));
}

/// A save of the refused tab says neither that its program ended, which
/// nothing saw, nor which it was: the program has ended since, so a restore
/// that went by it would start a copy beside the other spyc's.
#[test]
fn a_save_never_ends_or_names_a_program_its_restart_never_saw_end() {
    beside_another_spycs_copy(|one, dir, refused| {
        std::mem::forget(one.runtime.project_mut().pane_tabs.take());
        let shown = restored(one, dir, refused, 2);
        let all = starts(dir);
        let _started = Ends(all.clone());
        assert_eq!(
            (refused.program_state, refused.jar_program, all.len()),
            (SavedProgramState::Running, None, 2),
            "(what the save says of the program, the program it names, the copies started \
             once it was restored): {shown}"
        );
        shown
    });
}

/// #2571: a key at an exited tab promises `^a R` starts it only when its
/// program's end was seen: beside a program that may run on, `^a R` refuses.
#[test]
fn a_key_at_an_exited_tab_promises_no_restart_beside_what_may_run() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, saved) = outlived_its_spyc(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        too_long_a_directory(&mut app, dir.path());
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert!(runs(first), "premise: the program runs on: {shown}");
        let said = said_at_a_key(&mut app);
        let earlier = tabs(&mut app).active().earlier();
        assert!(
            matches!(earlier, Earlier::Ran { program: p, .. } if p.pid == first.cast_unsigned()),
            "a program that runs on reads as {earlier:?}"
        );
        assert!(
            said.contains("once its program ends"),
            "above it: {shown}; the status line: {said:?}"
        );
        end_it(first);
        // A tab whose first start failed: that start looked first, and nothing of
        // the tab's ran.
        app.open_pane_tab_in("cat", dir.path());
        let said = said_at_a_key(&mut app);
        assert_eq!(
            tabs(&mut app).active().earlier(),
            Earlier::Ended,
            "premise: nothing ran in it"
        );
        assert!(
            said.contains("`^a R` restarts it,"),
            "it never had a program: {said:?}"
        );
        app.open_tab_outside_a_jar("true", dir.path());
        its_end_is_seen(&mut app);
        let said = said_at_a_key(&mut app);
        assert!(
            said.contains("`^a R` restarts it,"),
            "its end was seen: {said:?}"
        );
    });
}

/// A tab's terminal can close before its program ends (#2311), for a moment as
/// any program exits and for as long as one that lets go of it likes. A key
/// meanwhile promises a restart once the program has ended, and one typed once
/// that end was seen promises it outright.
#[test]
fn a_key_at_a_tab_whose_program_outlives_its_terminal_promises_a_restart_at_its_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let held = dir.path().join("held");
        std::fs::create_dir(&held).unwrap();
        let program = unseen_tab(&mut app, &held);
        let said = said_at_a_key(&mut app);
        let earlier = tabs(&mut app).active().earlier();
        assert!(
            matches!(earlier, Earlier::Ran { program: p, .. } if p.pid == program),
            "premise: its program runs on: {earlier:?}"
        );
        assert!(
            said.contains("once its program has ended"),
            "its program runs on: {said:?}"
        );
        // The program ends as its directory goes.
        std::fs::remove_dir_all(&held).unwrap();
        its_end_is_seen(&mut app);
        let said = said_at_a_key(&mut app);
        assert!(
            said.contains("`^a R` restarts it,"),
            "its end was seen: {said:?}"
        );
    });
}

/// #2571: `^a R` refuses for good a tab whose save names no program to look
/// for, so a key there promises no restart, now or later.
#[test]
fn a_key_at_a_tab_that_cant_be_restarted_promises_no_restart() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, mut saved) = outlived_its_spyc(&mut app, dir.path());
        saved.jar_program = None;
        end_it(first);
        let shown = restored(&mut app, dir.path(), &saved, 1);
        let earlier = tabs(&mut app).active().earlier();
        assert!(
            matches!(earlier, Earlier::Unknown { .. }),
            "premise: nothing names its program: {earlier:?}: {shown}"
        );
        let said = said_at_a_key(&mut app);
        let refused = restart_shows(&mut app, dir.path(), 1);
        let _started = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()), vec![first], "premise: {refused}");
        assert!(
            said.contains("can't be restarted") && said.contains("`^a x`"),
            "above it: {shown}; the status line: {said:?}; the restart: {refused}"
        );
    });
}

/// The active tab has its program's exit, which can come after its terminal's
/// close.
fn its_end_is_seen(app: &mut App) {
    eventually("the tab to have its program's exit", || {
        app.drain_pane_output();
        tabs(app).active().exit_status().is_some()
    });
}

/// What the status line says at a key typed to the active tab, which has
/// exited.
fn said_at_a_key(app: &mut App) -> String {
    eventually("the tab reads as exited", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        tabs(app).mark_exited();
        tabs(app).active().is_closed()
    });
    app.set_pane_focus(true);
    app.snapshot_pane_routing();
    app.state.flash = None;
    app.handle_key(key('x')).unwrap();
    let said = app.flash_text().unwrap_or_default().to_string();
    assert!(said.contains("`^a x` closes"), "premise: {said:?}");
    said
}
