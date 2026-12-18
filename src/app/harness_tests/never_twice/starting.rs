//! A restart of a jarred tab still starting (#1825, case 1): `^a R` and
//! `:hooks on!` start nothing beside the start in flight, whose program
//! runs at most once and ends, and say why, `:hooks on!` with jars turned
//! off meanwhile too; and `^a x` on a starting tab takes its start with it.

use super::*;

/// What the tab at `idx` shows.
fn screen_of(app: &mut App, idx: usize) -> String {
    app.drain_pane_output();
    tabs(app).tabs()[idx]
        .pane
        .with_screen(crate::pane::engine::TerminalScreen::contents)
}

/// `^a R` on a jarred tab still starting (its jar has its first owner and is
/// about to start the program) starts nothing beside that start, and the tab
/// says why: one jar ran, and the program that start ran, if any, ran once
/// and has ended.
#[test]
fn a_restart_of_a_tab_still_starting_starts_nothing_beside_it_and_says_why() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "program-spawn");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        let holding = reached(&dir.path().join("program-spawn"));
        let jar = jar_pids(dir.path())[0];
        assert!(
            tabs(&mut app).active().starting(),
            "premise: the tab is still starting"
        );
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        drop(holding);
        eventually("the tab to say why nothing was started", || {
            app.apply_pane_starts();
            all_shown(&mut app).contains("still starting")
        });
        eventually("the start's jar and program to end", || {
            app.apply_pane_starts();
            !alive(jar) && starts(dir.path()).into_iter().all(|p| !alive(p))
        });
        assert_eq!(
            jars_started(dir.path()),
            1,
            "a jar was started beside the tab's start"
        );
        assert!(starts(dir.path()).len() <= 1, "its program ran twice");
        let shown = all_shown(&mut app);
        assert!(!says_it_may_still_run(&shown), "{shown}");
    });
}

/// `:hooks on!`'s restart of a Claude tab still starting starts nothing
/// beside that start, and never says it restarted Claude: the tab's screen
/// says why nothing was started, as `^a R`'s does. Another Claude tab's
/// restart goes ahead.
#[test]
fn a_hooks_restart_of_a_tab_still_starting_never_says_it_restarted_and_another_goes_ahead() {
    let dir = short_dir();
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    std::fs::create_dir(&one).unwrap();
    std::fs::create_dir(&two).unwrap();
    let jar = pausing_jar(dir.path(), "program-spawn", "");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&claude_in(&one), &one));
        land(&mut app);
        eventually("the first tab's program started", || {
            !starts(&one).is_empty()
        });
        let first = starts(&one)[0];
        let point = dir.path().join("program-spawn");
        fifo(&point);
        assert!(app.open_pane_tab_in(&claude_in(&two), &two));
        let holding = reached(&point);
        let ids: Vec<String> = tabs(&mut app)
            .tabs()
            .iter()
            .map(|e| e.info.id.clone())
            .collect();
        assert!(
            tabs(&mut app).tabs()[1].pane.starting(),
            "premise: the second tab is still starting"
        );

        app.restart_claude_tab(&ids[1]);
        let flash = app.flash_text().unwrap_or_default().to_string();
        app.restart_claude_tab(&ids[0]);
        // Its restart's note is flashed as its start lands, after its
        // program runs: the flash is cleared once it has, so `later` holds
        // only what the second tab's start says.
        eventually("the first tab's restart to land", || {
            app.apply_pane_starts();
            starts(&one).len() == 2 && !tabs(&mut app).tabs()[0].pane.starting()
        });
        assert!(!alive(first), "the first tab's program ran twice");
        app.state.flash = None;
        drop(holding);
        eventually("the second tab to say why nothing was started", || {
            app.apply_pane_starts();
            let landed = !tabs(&mut app).tabs()[1].pane.starting();
            landed && screen_of(&mut app, 1).contains("still starting")
        });
        eventually("the second tab's start's program, if any, to end", || {
            app.apply_pane_starts();
            starts(&two).into_iter().all(|p| !alive(p))
        });
        let later = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(
            jars_started(dir.path()),
            3,
            "a jar was started beside the second tab's start"
        );
        assert!(starts(&two).len() <= 1, "its program ran twice");
        for said in [&flash, &later] {
            assert!(
                !said.contains("restarting claude") && !said.contains("fresh claude"),
                "a restart that started nothing says it restarted Claude: {said:?}"
            );
        }
        for entry in tabs(&mut app).tabs_mut() {
            entry.pane.shutdown_reporting(END, || {});
        }
    });
}

/// `^a x` on a tab still starting takes its start with it: the start's jar
/// and any program it started end, and no pane lands for the tab.
#[test]
fn closing_a_tab_still_starting_ends_its_start_and_lands_nothing() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "program-spawn");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marking(dir.path()), dir.path()));
        let holding = reached(&dir.path().join("program-spawn"));
        let jar = jar_pids(dir.path())[0];
        assert!(
            tabs(&mut app).active().starting(),
            "premise: the tab is still starting"
        );
        app.close_active_tab();
        if matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane))
        {
            app.handle_key(key('y')).unwrap();
        }
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "premise: ^a x closed the tab"
        );
        drop(holding);
        land(&mut app);
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "a pane landed for the closed tab"
        );
        eventually("the start's jar and program to end", || {
            !alive(jar) && starts(dir.path()).into_iter().all(|p| !alive(p))
        });
    });
}

/// `:hooks on!` on a Claude tab still starting in a jar, jars turned off
/// meanwhile: the start in its place, on a PTY of spyc's, is refused on the
/// loop, since nothing names what the start in flight ran, so the tab names
/// no process and is starting nothing. Nothing says Claude was restarted,
/// and nothing starts beside the start in flight.
#[test]
fn a_hooks_restart_with_jars_off_of_a_tab_still_starting_never_says_it_restarted() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "program-spawn");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&claude_in(dir.path()), dir.path()));
        let holding = reached(&dir.path().join("program-spawn"));
        let jar = jar_pids(dir.path())[0];
        let id = tabs(&mut app).active_info().id.clone();
        assert!(
            tabs(&mut app).active().starting(),
            "premise: the tab is still starting"
        );
        app.state.active_project_mut().config.pane.jars = false;
        app.state.flash = None;
        app.restart_claude_tab(&id);
        let flash = app.flash_text().unwrap_or_default().to_string();
        let shown = all_shown(&mut app);
        let tab = tabs(&mut app);
        let refused = tab.active_info().id != id
            && !tab.active().starting()
            && tab.active().process_id().is_none();
        drop(holding);
        assert!(
            refused,
            "premise: a start in its place, refused on the loop: {shown}"
        );
        eventually("the start's jar and program to end", || {
            app.apply_pane_starts();
            !alive(jar) && starts(dir.path()).into_iter().all(|p| !alive(p))
        });
        let later = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(
            jars_started(dir.path()),
            1,
            "a jar was started beside the tab's start"
        );
        assert!(starts(dir.path()).len() <= 1, "its program ran twice");
        for said in [&flash, &later] {
            assert!(
                !said.contains("restarting claude") && !said.contains("fresh claude"),
                "a restart that started nothing says it restarted Claude: {said:?}"
            );
        }
    });
}
