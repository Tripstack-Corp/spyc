//! What a tab says or keeps that no other test pinned: the program that
//! runs on when its jar ends (#1851's refuter), the program of a jar
//! another spyc owns, a kill kept through a take-back, a kept program that
//! an autosave notices, and what a mid-start save's tab promises.

use super::files_gone::files_gone;
use super::saved::{restored, saved_now};
use super::survivors::{
    gives_its_kill, outlived_its_spyc_and_jar, restart_shows, saved_and_crashed, starts_one_copy,
};
use super::*;
use crate::state::sessions::SavedProgramState;

/// `shown` with no whitespace, so that a screen's wrapping hides nothing.
fn bare(shown: &str) -> String {
    shown.split_whitespace().collect()
}

/// As the loop does, until the active tab reads `[jar lost]`.
fn until_jar_lost(app: &mut App) {
    eventually("the tab to read [jar lost]", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        tabs(app).mark_exited();
        app.retake_lapsed_tabs();
        !tabs(app).active().starting()
            && tabs(app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[jar lost]")
    });
}

/// A tab whose jar ended while its program, ignoring the hangup, runs on
/// never says that the program went with the jar.
#[test]
fn a_tab_whose_jar_ended_never_says_its_running_program_went_with_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        files_gone(&socket);
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab to be left [detached]", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            app.retake_lapsed_tabs();
            tabs(&mut app).active().detached() && !tabs(&mut app).active().starting()
        });
        killed(&socket, jar);
        until_jar_lost(&mut app);
        eventually("the tab to say why", || {
            bare(&all_shown(&mut app)).contains("jarhasgone")
        });
        let shown = all_shown(&mut app);
        assert!(runs(first), "premise: the program runs on: {shown}");
        assert!(!bare(&shown).contains("programwithit"), "{shown}");
        assert!(bare(&shown).contains("endwasn'tseen"), "{shown}");
    });
}

/// A restart refused as another spyc owns the jar, that jar then dead and
/// the program running on: the program is the other spyc's, so this one
/// offers no `kill` for it, and starts nothing.
#[test]
fn a_restart_refused_for_another_spycs_jar_never_offers_to_kill_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let token = token_of(&app, &socket);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        tabs(&mut app).active().host.sever_jar();
        eventually("the jar has no owner", || owner_none(&socket));
        let other = OtherSpyc::owning(&socket, &token);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        eventually("the tab to show why", || has_its_text(&mut app));
        let refused = held_text(&mut app);
        assert!(
            bare(&refused).contains("ownsthistab'sjar"),
            "premise: another spyc owns it: {refused}"
        );
        killed(&socket, jar);
        drop(other);
        eventually("the jar to have gone", || {
            crate::pane::jar::held(Some(&socket), None).is_none()
                && !runs(jar.as_raw_nonzero().get())
        });
        let shown = restart_shows(&mut app, dir.path(), 1);
        let _started = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()), vec![first], "{shown}");
        assert!(runs(first), "premise: the program runs on: {shown}");
        assert!(!gives_its_kill(&shown, first), "{shown}");
    });
}

/// A tab saved as told to end, left `[detached]` as its jar can't be
/// reached: when that jar ends and the tab is looked at again, it keeps
/// that the kill went, in its save, and `^a R` finds the program its save
/// named gone and starts it once (#2553).
#[test]
fn a_told_tab_looked_at_again_as_its_jar_ends_keeps_that_its_kill_went() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let scene = relogin(&mut app, dir.path(), false);
        let mut saved = saved_session();
        for tab in saved.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.program_state = SavedProgramState::ToldToEnd;
        }
        crate::state::sessions::save_session(&saved).unwrap();
        app.restore_session(&saved);
        landed(&mut app, dir.path());
        assert!(tabs(&mut app).active().detached(), "premise: [detached]");
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::KILL).unwrap();
        until_jar_lost(&mut app);
        assert_eq!(
            saved_now(&mut app).program_state,
            SavedProgramState::ToldToEnd
        );
        let first = starts(dir.path())[0];
        eventually("the program to have gone", || !runs(first));
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// A start refused beside the tab's program lands after the save its start
/// made, which says only that one was in flight: the autosave notices the
/// program the tab keeps, so a crash since then loses it to no restore.
#[test]
fn a_kept_program_is_a_change_the_autosave_notices() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.active_project_mut().config.pane.jars = false;
        assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        app.state.active_project_mut().config.pane.jars = true;
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            crate::app::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        assert_eq!(
            saved_now(&mut app).program_state,
            SavedProgramState::Starting,
            "premise: a save now says a start is in flight"
        );
        let before = app.session_fingerprint();
        eventually("the start to refuse", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        assert_eq!(starts(dir.path()), vec![first], "premise: it refused");
        assert!(
            saved_now(&mut app).jar_program.is_some(),
            "premise: a save now names the program"
        );
        assert_ne!(before, app.session_fingerprint(), "nothing saves it");
    });
}

/// A tab restored from a save taken mid-start, which names no program,
/// refuses for good, so its screen never says that `^a R` starts it.
#[test]
fn a_tab_restored_from_a_mid_start_save_never_promises_a_restart() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        saved.program_state = SavedProgramState::Starting;
        saved.jar_program = None;
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert!(
            bare(&shown).contains("can'tberestarted") && !bare(&shown).contains("^aRstarts"),
            "{shown}"
        );
    });
}
