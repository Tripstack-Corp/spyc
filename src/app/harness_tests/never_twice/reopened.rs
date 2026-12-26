//! A project closed (`Space x`) and opened again at once (`Space j`), its
//! tab's jar still on its way out (#2680): the program the close ended is
//! started again once that jar has gone, never beside it, and its tab never
//! reads `[jar lost]`.

use super::super::projects_close::leader_from_pane;
use super::super::projects_open::{Three, leader, with_three};
use super::*;

/// The active tab's label.
fn label(app: &mut App) -> String {
    let label = &tabs(app).active_info().label;
    label.as_given(crate::pane::tabs::AsGiven::ForTest).into()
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
        std::fs::write(t.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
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
            starts(dir).len() > 1 || label(app).ends_with(']')
        });
        assert_eq!(starts(dir).len(), 2, "{}", all_shown(app));
        let landed = |app: &mut App| !tabs(app).active().starting();
        runs_until(app, "its pane to land", landed);
        assert!(!label(app).ends_with(']'), "{}", label(app));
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
            starts(dir).len() > 1 || label(app).ends_with(']')
        });
        assert_eq!(starts(dir), [first], "its prompt was sent again");
        assert!(label(app).ends_with("[not started]"), "{}", all_shown(app));
        app.restart_active_tab();
        assert!(tabs(app).active().starting(), "{}", all_shown(app));
        land(app);
        eventually("^a R started it", || starts(dir).len() > 1);
        end(app);
    });
}
