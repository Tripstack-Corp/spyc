//! A project closed (`Space x`) and opened again at once (`Space j`), its
//! tab's jar still on its way out (#2680): the program the close ended is
//! started again once that jar has gone, never beside it, and its tab never
//! reads `jar lost`.

use super::super::projects_close::leader_from_pane;
use super::super::projects_open::{Three, leader, with_three};
use super::saved::saved_now;
use super::survivors::end_it;
use super::*;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// The active tab's name, and how it ended if it has.
fn label(app: &mut App) -> String {
    tabs(app).active_info().shown_with_end()
}

/// Project `y`, running the `program` its directory gives in a jar, closed
/// and opened again while that jar, its program ended, has neither socket nor
/// lock file left and its process still runs: `test` is given the program's
/// pid and the jar, held there.
fn reopened_as_its_jar_goes(
    program: impl FnOnce(&Path) -> String,
    test: impl FnOnce(&mut App, &Path, i32, spyc_jar::pause::Gate),
) {
    with_three(|t| {
        let dir = short_dir();
        let Three { app, y, y_home, .. } = t;
        let place = app.runtime.jar_place.as_mut().unwrap();
        place.binary = pausing_at(dir.path(), "files-gone");
        leader(app, '2');
        assert_eq!(app.state.active, *y, "premise: y is in view");
        assert!(app.open_pane_tab_in(&program(dir.path()), y_home));
        land(app);
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];

        leader_from_pane(app, 'x');
        app.handle_key(key('y')).unwrap();
        assert!(!app.state.has_project(*y), "premise: y closed");
        let going = reached(&dir.path().join("files-gone"));
        assert!(!alive(first), "premise: the close ended the program");
        leader(app, 'j');
        let listed = |app: &App| app.state.pending_projects.as_ref().map_or(0, Vec::len) == 2;
        assert!(app.land_closed_rows(listed), "premise: it can be reopened");
        app.handle_key(key('2')).unwrap();
        app.land_open_folders();
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("reopened project"), "premise: {flash}");
        test(app, dir.path(), first, going);
    });
}

/// Do what the loop does for the active tab until `until` says so.
fn runs_until(app: &mut App, what: &str, until: impl Fn(&mut App) -> bool) {
    eventually(what, || {
        app.apply_pane_starts();
        app.drain_pane_output();
        tabs(app).mark_exited();
        app.retake_lapsed_tabs();
        until(app)
    });
}

/// Whether the active tab waits for its jar, and says so, or has given up.
fn waits_or_gives_up(app: &mut App) -> bool {
    !tabs(app).active().starting() || held_text(app).contains("once its jar has gone")
}

#[test]
fn a_project_opened_again_as_its_tabs_jar_goes_starts_the_program_again() {
    reopened_as_its_jar_goes(marking, |app, dir, first, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        assert_eq!(starts(dir), [first], "started beside its last jar");
        drop(going);
        runs_until(app, "the tab to start, or its jar to be lost", |app| {
            starts(dir).len() > 1 || tabs(app).active_info().ended.is_some()
        });
        assert_eq!(starts(dir).len(), 2, "{}", all_shown(app));
        let landed = |app: &mut App| !tabs(app).active().starting();
        runs_until(app, "its pane to land", landed);
        assert!(tabs(app).active_info().ended.is_none(), "{}", label(app));
        end(app);
    });
}

/// An agent whose conversation isn't known is said to start fresh once its
/// jar has gone and it does, not while its program may yet be taken back.
#[test]
fn an_unknown_conversation_is_said_once_its_agent_starts_again() {
    reopened_as_its_jar_goes(
        |dir| agent_in(dir, "zot"),
        |app, dir, _, going| {
            runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
            let said = |app: &App| app.flash_text().unwrap_or_default().to_owned();
            assert!(!said(app).contains("start fresh"), "{}", said(app));
            drop(going);
            let landed = |app: &mut App| !tabs(app).active().starting();
            runs_until(app, "its pane to land", landed);
            eventually("it started again", || starts(dir).len() == 2);
            assert!(said(app).contains("1 tab(s) start fresh"), "{}", said(app));
            let noted = app.state.events.take_pending();
            let one = |e: &str| e.contains(": started fresh: ");
            assert_eq!(noted.iter().filter(|e| one(&e.text)).count(), 1);
            end(app);
        },
    );
}

/// An agent's tab whose command gives it a prompt is never started by the
/// reopening, which would send the prompt again; `^a R` can start it.
#[test]
fn a_prompts_tab_opened_again_as_its_jar_goes_is_left_for_a_restart() {
    let program = |dir: &Path| format!("{} 'fix it'", claude_in(dir));
    reopened_as_its_jar_goes(program, |app, dir, first, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        drop(going);
        runs_until(app, "the tab to say what came of its jar", |app| {
            starts(dir).len() > 1 || tabs(app).active_info().ended.is_some()
        });
        assert_eq!(starts(dir), [first], "its prompt was sent again");
        assert!(label(app).ends_with("(not started)"), "{}", all_shown(app));
        app.restart_active_tab();
        assert!(tabs(app).active().starting(), "{}", all_shown(app));
        land(app);
        eventually("^a R started it", || starts(dir).len() > 1);
        end(app);
    });
}

/// The programs of `dir` that run now.
fn running(dir: &Path) -> Vec<i32> {
    (starts(dir).into_iter()).filter(|p| runs(*p)).collect()
}

/// `^a R` as the tab waits: it asks nothing, starts nothing yet, and says
/// what comes. The `y` of a question asked before the wait does no more.
fn restarts_as_it_waits(app: &mut App, dir: &Path) {
    restarts_saying(app, dir, "starts again once its last jar");
}

/// [`restarts_as_it_waits`], saying `what`.
fn restarts_saying(app: &mut App, dir: &Path, what: &str) {
    let before = starts(dir);
    for asked_before in [false, true] {
        app.state.flash = None;
        if asked_before {
            app.restart_active_tab_now();
        } else {
            app.restart_active_tab();
            assert!(!restart_asked(app), "there is no program to end");
        }
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(said.contains(what), "{said:?}");
        app.apply_pane_starts();
        assert!(tabs(app).active().starting(), "{}", all_shown(app));
    }
    assert_eq!(starts(dir), before, "started beside its last jar");
}

/// Its last jar gone, the active tab's program starts, once.
fn starts_once(app: &mut App, dir: &Path, going: spyc_jar::pause::Gate) {
    let before = starts(dir).len();
    drop(going);
    runs_until(app, "the tab to start, or its jar to be lost", |app| {
        starts(dir).len() > before || tabs(app).active_info().ended.is_some()
    });
    let landed = |app: &mut App| !tabs(app).active().starting();
    runs_until(app, "its pane to land", landed);
    assert_eq!(starts(dir).len(), before + 1, "{}", all_shown(app));
    assert_eq!(running(dir).len(), 1, "{:?}", starts(dir));
    assert!(tabs(app).active_info().ended.is_none(), "{}", label(app));
}

/// `^a R` while the tab waits for its jar loses nothing: the tab starts once
/// that has gone, one copy.
#[test]
fn a_restart_as_a_tab_waits_for_its_jar_starts_it_once_that_has_gone() {
    reopened_as_its_jar_goes(marking, |app, dir, _, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        restarts_as_it_waits(app, dir);
        starts_once(app, dir, going);
        end(app);
    });
}

/// So it does on a tab that waits only to be left for `^a R`: that has been
/// pressed, so its prompt goes out, once.
#[test]
fn a_restart_as_a_prompts_tab_waits_for_its_jar_starts_it_once_that_has_gone() {
    let program = |dir: &Path| format!("{} 'fix it'", claude_in(dir));
    reopened_as_its_jar_goes(program, |app, dir, _, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        restarts_as_it_waits(app, dir);
        starts_once(app, dir, going);
        end(app);
    });
}

/// `^d` as the tab waits is held for it, and goes once its program has started,
/// one copy. So it does for a tab that starts only by the `^a R` pressed then.
#[test]
fn a_detach_as_a_tab_waits_for_its_jar_goes_once_that_tab_has_started() {
    use super::super::detach_waits::{asked, flash, notice, settle};
    let prompted = |dir: &Path| format!("{} 'fix it'", claude_in(dir));
    for restarted in [false, true] {
        let program = |dir: &Path| {
            if restarted {
                prompted(dir)
            } else {
                marking(dir)
            }
        };
        reopened_as_its_jar_goes(program, |app, dir, _, going| {
            app.state.session_name = Some("ANISE".into());
            runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
            if restarted {
                restarts_as_it_waits(app, dir);
            }
            app.detach();
            settle(app);
            let said = notice(app);
            let too_soon = asked(app);
            starts_once(app, dir, going);
            settle(app);
            let went = asked(app);
            end(app);
            assert!(said.ends_with("jar to start"), "{said:?}");
            assert!(!too_soon, "it went without the tab");
            assert!(went, "it didn't go on: {:?}", flash(app));
        });
    }
}

/// `:hooks on!` while a claude tab waits for its jar leaves it to start by
/// itself, once.
#[test]
fn a_hooks_restart_as_a_tab_waits_for_its_jar_leaves_it_to_start() {
    reopened_as_its_jar_goes(claude_in, |app, dir, first, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        let id = tabs(app).active_info().id.clone();
        app.restart_claude_tab(&id);
        assert_eq!(tabs(app).active_info().id, id, "the tab was replaced");
        assert_eq!(starts(dir), [first], "started beside its last jar");
        starts_once(app, dir, going);
        end(app);
    });
}

/// This spyc goes as a crash leaves it: the active tab's start stands where
/// it is, and the tab is no more.
fn crashes(app: &mut App) {
    assert!(tabs(app).active().host.leave_start(), "premise: it waits");
    std::mem::forget(app.runtime.project_mut().pane_tabs.take());
}

/// Open `saved`, as a restore of its session does.
fn restores(app: &mut App, saved: &SavedTab) {
    let home = app.state.active_project().anchor().to_path_buf();
    let slot = crate::app::pane_tabs::TabSlot::Append;
    assert!(app.spawn_pane_tab(&saved.command, &home, slot, None, Some(saved), None));
    runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
}

/// spyc crashes while the tab waits, `^a R` pressed or not: a restore of what
/// it saved meanwhile waits too, and starts the tab once. So it is whether the
/// save restored first saw the program end or only named it.
#[test]
fn a_save_made_as_a_tab_waits_for_its_jar_starts_it_again() {
    for (seen, pressed) in [(false, true), (true, false), (true, true)] {
        reopened_as_its_jar_goes(marking, |app, dir, first, going| {
            runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
            let mut saved = saved_now(app);
            if seen {
                crashes(app);
                saved.program_state = SavedProgramState::Ended;
                restores(app, &saved);
            }
            if pressed {
                restarts_as_it_waits(app, dir);
            }
            let meanwhile = saved_now(app);
            crashes(app);
            restores(app, &meanwhile);
            assert_eq!(starts(dir), [first], "seen {seen}, pressed {pressed}");
            starts_once(app, dir, going);
            end(app);
        });
    }
}

/// A project closed and opened again twice more while the first jar goes.
#[test]
fn a_project_opened_again_and_again_as_its_jar_goes_starts_its_program_once() {
    reopened_as_its_jar_goes(marking, |app, dir, first, going| {
        for _ in 0..2 {
            runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
            leader_from_pane(app, 'x');
            if matches!(app.state.mode, Mode::Prompting(_)) {
                app.handle_key(key('y')).unwrap();
            }
            leader(app, 'j');
            let listed = |app: &App| app.state.pending_projects.as_ref().map_or(0, Vec::len) == 2;
            assert!(app.land_closed_rows(listed), "premise: it can be reopened");
            app.handle_key(key('2')).unwrap();
            app.land_open_folders();
        }
        assert_eq!(starts(dir), [first], "started beside its last jar");
        starts_once(app, dir, going);
        end(app);
    });
}

/// A tab closed while it waits starts nothing, its restart asked for or not.
#[test]
fn a_tab_closed_as_it_waits_for_its_jar_starts_nothing() {
    reopened_as_its_jar_goes(marking, |app, dir, first, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        restarts_as_it_waits(app, dir);
        app.close_active_tab_now();
        drop(going);
        eventually("its start to be over", || {
            app.apply_pane_starts();
            app.runtime.pane_starts.awaited() == 0
        });
        assert_eq!(starts(dir), [first], "a closed tab's program started");
    });
}

/// A quit while it waits ends, starts nothing, and what it saved starts the
/// program, once.
#[test]
fn a_quit_as_a_tab_waits_for_its_jar_leaves_it_to_the_next_restore() {
    reopened_as_its_jar_goes(marking, |app, dir, first, going| {
        runs_until(app, "the tab to wait for its jar", waits_or_gives_up);
        let saved = saved_now(app);
        end(app);
        app.end_starts_and_tasks_at_quit();
        assert_eq!(starts(dir), [first], "the quit started it");
        drop(app.runtime.project_mut().pane_tabs.take());
        restores(app, &saved);
        starts_once(app, dir, going);
        end(app);
    });
}

/// What the program left runs on: the tab doesn't say that it will start, and
/// nothing starts beside that, `^a R` pressed as it waits or not. Once that has
/// gone, `^a R` starts the tab.
#[test]
fn a_tab_whose_program_left_a_child_doesnt_start_as_its_jar_goes() {
    // The child ignores the close's signals from its first moment, and the pid
    // the test waits for comes last.
    let program = |dir: &Path| {
        format!(
            "sh -c 'trap \"\" HUP TERM; tail -f /dev/null & echo $! > {}; trap - HUP TERM; echo $$ >> {}; exec cat'",
            dir.join("child").display(),
            dir.join("pid").display()
        )
    };
    reopened_as_its_jar_goes(program, |app, dir, first, going| {
        let child = std::fs::read_to_string(dir.join("child")).unwrap();
        let child: i32 = child.trim().parse().unwrap();
        let _ends = EndsNamedIn(dir.join("child"));
        assert!(runs(child), "premise: it outlived the close");
        let waits = |app: &mut App| {
            !tabs(app).active().starting() || held_text(app).contains("left something running")
        };
        runs_until(app, "the tab to say what still runs", waits);
        assert!(tabs(app).active().starting(), "{}", all_shown(app));
        restarts_saying(app, dir, "what it left still runs");
        drop(going);
        let landed = |app: &mut App| !tabs(app).active().starting();
        runs_until(app, "the start to land", landed);
        assert_eq!(starts(dir), [first], "started beside what it left");
        end_it(child);
        app.restart_active_tab();
        runs_until(app, "^a R to start it", |_| starts(dir).len() > 1);
        runs_until(app, "its pane to land", landed);
        assert_eq!(running(dir).len(), 1, "{}", all_shown(app));
        end(app);
    });
}
