//! #2788: a command that its save says had ended stays ended, before a quit as
//! before a crash. [`super::ended_away`] has the ones saved as they ran.

use super::ended_away::{label, restore, saved_running, settles, the_quits_save};
use super::survivors::end_it;
use super::*;
use crate::state::sessions::SavedProgramState;

/// `spyc attach` found the command ended and saved it so, then that spyc
/// crashed: `spyc -r` leaves it ended, as the attach did.
#[test]
fn a_command_an_attach_found_ended_isnt_run_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        end_it(first);
        end_it(jar_says(&socket, "pid").unwrap().parse().unwrap());
        app.set_handed_save(Some(saved.id));
        restore(&mut app, &saved);
        assert_eq!(starts(dir.path()), [first], "premise: it is left alone");
        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        app.set_handed_save(None);
        let state = saved.projects[0].tabs[0].program_state;
        assert_eq!(state, SavedProgramState::Ended, "premise");
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert_eq!(starts(dir.path()), [first], "it ran again: {said}");
        assert!(label(&mut app).ends_with("[exit unknown]"), "{said}");
        assert!(said.contains("^a R runs it again"), "{said}");
    });
}

/// `ended` is also what a tab is saved whose start ran nothing: its command
/// waits for `^a R`, which runs it once.
#[test]
fn a_command_whose_start_ran_nothing_waits_too() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let none = dir.path().join("no-such-jar");
        let mut app = jar_app(dir.path(), none, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        settles(&mut app);
        assert!(label(&mut app).ends_with(']'), "premise: it didn't start");
        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        let state = saved.projects[0].tabs[0].program_state;
        assert_eq!(state, SavedProgramState::Ended, "premise");

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert!(starts(dir.path()).is_empty(), "it was run: {said}");
        assert!(said.contains("had ended, or never started"), "{said}");
        app.restart_tab_now(0);
        land(&mut app);
        eventually("^a R to run it", || starts(dir.path()).len() == 1);
        end(&mut app);
    });
}

/// A quit ends only what still runs, so a command that had ended before it is
/// saved `ended`, and isn't run again beside the one that is.
#[test]
fn a_command_that_ended_before_a_quit_isnt_run_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("true", dir.path()));
        settles(&mut app);
        eventually("`true` to have ended", || {
            app.drain_pane_output();
            tabs(&mut app).active().is_closed()
        });
        let (first, _) = marked_tab(&mut app, dir.path());
        app.save_session();
        app.run_teardown();
        assert!(!alive(first), "premise: the quit ended it");
        let saved = the_quits_save();
        let state = saved.projects[0].tabs[0].program_state;
        assert_eq!(state, SavedProgramState::Ended, "premise");

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&saved);
        app.land_starting_tabs();
        eventually("the command the quit ended to run again", || {
            starts(dir.path()).len() == 2
        });
        let had_ended = &tabs(&mut app).tabs()[0].pane;
        assert!(had_ended.process_id().is_none(), "`true` ran again");
        end(&mut app);
    });
}
