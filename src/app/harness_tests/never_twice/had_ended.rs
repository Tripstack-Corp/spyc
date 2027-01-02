//! #2788: a command that its save says had ended stays ended, before a quit as
//! before a crash. [`super::ended_away`] has the ones saved as they ran.

use super::ended_away::{command_tab, label, restore, saved_running, settles, the_quits_save};
use super::survivors::end_it;
use super::*;
use crate::app::harness_tests::restore_prompts::session_of;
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
        assert!(label(&mut app).ends_with("(exit unknown)"), "{said}");
        assert!(said.contains("^a R runs it again"), "{said}");
    });
}

/// Left ended by one restore, it is by the next too: the save between them
/// goes on saying that it ran.
#[test]
fn a_command_left_ended_stays_so_over_two_restores() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let mut saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        end_it(first);
        end_it(jar_says(&socket, "pid").unwrap().parse().unwrap());
        for nth in 1..=3 {
            restore(&mut app, &saved);
            let said = held_text(&mut app);
            assert_eq!(starts(dir.path()), [first], "restore {nth} ran it: {said}");
            saved = app.build_manifest();
            left_by_a_gone_spyc(&mut saved);
            let tab = &saved.projects[0].tabs[0];
            assert_eq!(tab.program_state, SavedProgramState::Ended, "{nth}");
            assert!(tab.jar_program.is_some(), "save {nth} names nothing");
            app.runtime.project_mut().pane_tabs = None;
        }
    });
}

/// `^a R` ended the command, and spyc crashed before the start in its place
/// began anything. The user asked for that start, so `spyc -r` makes it. A mark
/// that another spyc left may be older than the save, and says nothing.
#[test]
fn a_command_whose_restart_began_nothing_is_run_again() {
    for own in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let here = crate::proc_group::table::here();
            let mut saved = session_of(&[command_tab(dir.path())]);
            saved.process_table = here.clone();
            saved.process_exact.start_us = Some(7);
            crate::state::sessions::save_session(&saved).unwrap();
            let mut mark = serde_json::to_value(here).unwrap();
            let said = serde_json::json!({
                "pid": saved.pid, "started": 1, "start_us": if own { 7 } else { 8 },
                "start": {
                    "tab": "q", "replaces": ["p"], "unasked": true,
                    "socket": dir.path().join("none.sock"),
                },
            });
            let fields = mark.as_object_mut().unwrap();
            fields.extend(said.as_object().unwrap().clone());
            let sessions = crate::state::sessions::sessions_dir().unwrap();
            let tokens = sessions.with_file_name("jar-tokens");
            crate::state::private::make_dir(&tokens).unwrap();
            let path = tokens.join(".0123456789abcdef.starting");
            crate::state::private::write(&path, mark.to_string().as_bytes()).unwrap();

            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let read = crate::state::sessions::load_manifests().remove(0);
            restore(&mut app, &read);
            if own {
                eventually("the command to run again", || starts(dir.path()).len() == 1);
                end(&mut app);
            } else {
                // A program that has just started has yet to note it.
                let ended = tabs(&mut app).active().is_closed();
                assert!(ended, "it was started: {}", held_text(&mut app));
                let said = held_text(&mut app);
                assert!(starts(dir.path()).is_empty(), "it was run: {said}");
            }
        });
    }
}

/// `ended` is also what a tab is saved whose start ran nothing: nothing says
/// that its command ran, so the next restore starts it, as it does any tab.
#[test]
fn a_command_whose_start_ran_nothing_is_started_by_a_restore() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let none = dir.path().join("no-such-jar");
        let mut app = jar_app(dir.path(), none, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        settles(&mut app);
        assert!(
            tabs(&mut app).active_info().ended.is_some(),
            "premise: it didn't start"
        );
        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        let state = saved.projects[0].tabs[0].program_state;
        assert_eq!(state, SavedProgramState::Ended, "premise");
        assert!(starts(dir.path()).is_empty(), "premise: nothing ran");

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert!(!tabs(&mut app).active().is_closed(), "left ended: {said}");
        eventually("the command to run", || starts(dir.path()).len() == 1);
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

/// #2680: the log says once that a tab's program ended: a restore of a tab saved as
/// ended doesn't say so again. One that ended with no
/// spyc there is news.
#[test]
fn an_end_the_save_had_is_not_noted_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let mut saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        end_it(first);
        end_it(jar_says(&socket, "pid").unwrap().parse().unwrap());
        for noted in [1, 0, 0] {
            app.state.events = state::EventLog::default();
            app.restore_session(&saved);
            eventually("the tab to read as ended", || {
                let _ = app.apply_sessions_judged();
                app.apply_pane_starts();
                app.drain_pane_output();
                (app.runtime.project_mut().pane_tabs.as_ref())
                    .is_some_and(|tabs| tabs.active_info().ended.is_some())
            });
            app.settle_events();
            let events: Vec<&str> = app.state.events.iter().map(|e| e.text.as_str()).collect();
            let ends = events.iter().filter(|e| e.starts_with("tab ended: "));
            assert_eq!(ends.count(), noted, "{events:?}");
            saved = app.build_manifest();
            left_by_a_gone_spyc(&mut saved);
            app.runtime.project_mut().pane_tabs = None;
        }
    });
}
