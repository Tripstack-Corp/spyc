//! A restart of a live jarred tab whose jar has lost its socket and lock
//! file and names no jar process (#1825, case 2): the restart ends its
//! program over the tab's own connection only once the jar answers there,
//! and starts nothing until the program's end is seen; a refused restart
//! promises no restart `^a R` won't make; and a second `^a R` while the
//! first waits on that jar says the program still runs there.

use super::*;

/// Take away the socket and lock file of the jar at `socket`, as a logout
/// and a login within a minute leave a running jar: its socket directory,
/// removed and made again, empty and `0700`.
pub(super) fn files_gone(socket: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let sockets = socket.parent().unwrap();
    std::fs::remove_dir_all(sockets).unwrap();
    std::fs::create_dir(sockets).unwrap();
    std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        crate::pane::jar::place::socket_state(socket),
        crate::pane::jar::place::SocketState::Missing,
        "premise: no socket and no lock file"
    );
}

/// Whether `shown` says `^a R` starts the tab's program again with no
/// condition, however its lines wrap.
fn promises_a_restart(shown: &str) -> bool {
    let shown = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    shown
        .match_indices("starts it again")
        .any(|(at, _)| !shown[at..].starts_with("starts it again once"))
}

/// `SPYC_JAR_SOCKET_*` settings under which no look of the jar's at its
/// socket and lock file falls inside a test.
fn no_checks() -> String {
    format!("SPYC_JAR_SOCKET_FIRST_CHECK_MS={NO_CHECK_MS} SPYC_JAR_SOCKET_CHECK_MS={NO_CHECK_MS}")
}

/// A live tab whose jar has neither socket nor lock file and names no jar
/// process still ends its program over its own connection only once the
/// jar answers there. Its jar stopped, the restart sends the program
/// nothing and starts nothing beside it: once the jar runs again, the
/// program still answers.
#[test]
fn a_restart_whose_jar_lost_its_files_and_names_no_process_pings_before_its_kill() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        // Once it runs again, the jar binds its socket within a tenth of a second.
        let checking = checking_every(dir.path(), 100);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (scene, token) = restart_asked_of(&mut app, dir.path());
        tabs(&mut app).active_mut().host.forget_jar_process();
        stop(scene.jar_pid());
        files_gone(&scene.socket);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to end one way or the other", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting() || starts(dir.path()).len() > 1
        });
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started beside its jar"
        );
        assert!(
            still_answers(&scene, &token),
            "its program was sent a kill its jar hadn't answered for"
        );
    });
}

/// A live tab whose jar has neither socket nor lock file and names no jar
/// process ends its program over its own connection, and starts nothing
/// until the program's end is seen: the jar held before it acts on the
/// kill, nothing starts, and once it lets the program end, the program is
/// started again, once.
#[test]
fn a_restart_whose_jar_lost_its_files_and_names_no_process_starts_once_its_program_ended() {
    let dir = short_dir();
    fifo(&dir.path().join("signal-looked"));
    let jar = pausing_jar(dir.path(), "signal-looked", &no_checks());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        tabs(&mut app).active_mut().host.forget_jar_process();
        files_gone(&scene.socket);
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        eventually("the restart to wait for its program, or a start", || {
            app.apply_pane_starts();
            screen(&mut app).contains("waiting for it to end") || starts(dir.path()).len() > 1
        });
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started before its program's end was seen"
        );
        let shown = all_shown(&mut app);
        assert!(!says_it_may_still_run(&shown), "{shown}");
        drop(holding);
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(!alive(scene.first), "its program ran twice");
        let shown = all_shown(&mut app);
        assert!(!says_it_may_still_run(&shown), "{shown}");
        end(&mut app);
    });
}

/// Once its kill has gone over the tab's own connection, a restart whose
/// jar goes before the program's exit came starts nothing, and the tab says
/// the program was told to end and its end wasn't seen, never that it
/// still runs or may.
#[test]
fn a_restart_whose_jar_lost_its_files_and_names_no_process_says_its_kill_went_if_no_end_is_seen() {
    let dir = short_dir();
    fifo(&dir.path().join("signal-looked"));
    let jar = pausing_jar(dir.path(), "signal-looked", &no_checks());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        tabs(&mut app).active_mut().host.forget_jar_process();
        files_gone(&scene.socket);
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::KILL).unwrap();
        drop(holding);
        eventually("the restart to end one way or the other", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting() || starts(dir.path()).len() > 1
        });
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started though its program's end wasn't seen"
        );
        eventually("the tab to say its program was told to end", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            all_shown(&mut app).contains("told to end")
        });
        let shown = all_shown(&mut app);
        assert!(!says_it_may_still_run(&shown), "{shown}");
    });
}

/// The refuter's M1, refused: while its jar can't be reached, the tab
/// promises no restart `^a R` won't make, and `^a R` again refuses at
/// once, saying why, and starts nothing.
#[test]
fn a_restart_refused_as_its_jar_cant_be_reached_promises_nothing_r_wont_do() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        stop(scene.jar_pid());
        files_gone(&scene.socket);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse, its wait run out", || {
            app.apply_pane_starts();
            screen(&mut app).contains("can't be reached")
        });
        let shown = all_shown(&mut app);
        assert!(!promises_a_restart(&shown), "{shown}");
        app.restart_active_tab();
        assert!(
            !restart_asked(&app),
            "^a R asked to end a program it can't reach"
        );
        app.apply_pane_starts();
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("can't be reached") && flash.contains("nothing was started"),
            "{flash}"
        );
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started beside its jar"
        );
    });
}

/// Once a restart whose jar lost its files and named no process refuses,
/// its jar not answering, the tab promises no restart `^a R` won't make,
/// and `^a R` again starts nothing beside the stopped jar, whose program
/// still answers once the jar runs again.
#[test]
fn a_restart_refused_over_its_own_connection_leaves_a_tab_that_refuses_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        // Once it runs again, the jar binds its socket within a tenth of a second.
        let checking = checking_every(dir.path(), 100);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (scene, token) = restart_asked_of(&mut app, dir.path());
        tabs(&mut app).active_mut().host.forget_jar_process();
        stop(scene.jar_pid());
        files_gone(&scene.socket);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        let shown = all_shown(&mut app);
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        eventually("the second restart to end one way or the other", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting() || starts(dir.path()).len() > 1
        });
        let started = starts(dir.path());
        if started.len() > 1 {
            end(&mut app);
        }
        assert_eq!(started, vec![scene.first], "started beside its stopped jar");
        assert!(!promises_a_restart(&shown), "{shown}");
        assert!(
            still_answers(&scene, &token),
            "its program was ended though its jar never answered"
        );
    });
}

/// Whether `shown` holds `needle`, however its lines wrap, a word split
/// across two of them too.
fn says(shown: &str, needle: &str) -> bool {
    let bare = |s: &str| s.split_whitespace().collect::<String>();
    bare(shown).contains(&bare(needle))
}

/// A second `^a R` while the first restart pings, over the tab's own
/// connection, a stopped jar that lost its files and names no jar process
/// (the refuter's R5) starts nothing beside it, and the tab never says its
/// jar has gone while the jar runs and holds the program: it says the
/// program still runs in its jar, and that `^a R` restarts it once the jar
/// can be reached.
#[test]
fn a_second_restart_while_the_first_pings_its_stopped_jar_never_says_the_jar_has_gone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        // Once it runs again, the jar binds its socket within a tenth of a second.
        let checking = checking_every(dir.path(), 100);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (scene, token) = restart_asked_of(&mut app, dir.path());
        tabs(&mut app).active_mut().host.forget_jar_process();
        stop(scene.jar_pid());
        files_gone(&scene.socket);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to ping its jar", || {
            app.apply_pane_starts();
            held_text(&mut app).contains("Ending its program in its jar first")
        });
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let shown = settled_shows(&mut app, dir.path());
        let started = starts(dir.path());
        if started.len() > 1 {
            end(&mut app);
        }
        assert_eq!(
            started,
            vec![scene.first],
            "started beside its stopped jar: {shown}"
        );
        assert!(
            still_answers(&scene, &token),
            "premise: its jar runs and holds its program: {shown}"
        );
        assert!(
            !says(&shown, "jar has gone"),
            "the tab says its jar has gone while its jar runs and holds its program: {shown}"
        );
        assert!(
            says(&shown, "still runs in its jar") && says(&shown, "once its jar can be reached"),
            "the tab doesn't say its program still runs in its jar and ^a R restarts it once \
             the jar can be reached: {shown}"
        );
    });
}

/// Until the active tab's restart has landed, or started a second copy; a
/// pane that landed having started its program is waited on until that
/// program has noted its pid.
fn settle(app: &mut App, dir: &Path) {
    eventually("the restart to land, or a second copy to start", || {
        app.apply_pane_starts();
        !tabs(app).active().starting() || starts(dir).len() > 1
    });
    if let Some(program) = tabs(app).active().host.jar_facts().program() {
        eventually("the program it started to note its pid", || {
            starts(dir)
                .iter()
                .any(|p| u32::try_from(*p) == Ok(program.pid))
        });
    }
}

/// A restart whose jar lost its files and names no jar process, the jar
/// stopped, then SIGKILLed while the restart waits for its answer over the
/// tab's own connection (the refuter's R2): the program, which ignores the
/// hangup, outlives the jar, and nothing starts beside it, then or on the
/// next `^a R`. A connection that has closed holds nothing.
#[test]
fn a_jar_killed_while_its_restart_pings_over_its_own_connection_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        tabs(&mut app).active_mut().host.forget_jar_process();
        stop(jar);
        files_gone(&socket);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to ping its jar", || {
            app.apply_pane_starts();
            held_text(&mut app).contains("Ending its program in its jar first")
        });
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
        settle(&mut app, dir.path());
        let _started = Ends(starts(dir.path()));
        let shown = all_shown(&mut app);
        assert!(
            runs(first),
            "premise: the program outlived its jar: {shown}"
        );
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy beside the program: {shown}"
        );
        app.state.flash = None;
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        settle(&mut app, dir.path());
        let _again = Ends(starts(dir.path()));
        let shown = all_shown(&mut app);
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "the next ^a R started a second copy beside the program: {shown}"
        );
    });
}

/// #1800: a restored tab left `[detached]` because its jar's process ran
/// while its socket and lock file were gone is looked at again when that
/// process ends, with no key pressed and no `^a R`: it reads `[jar lost]`,
/// no longer says its jar runs, and nothing is started. While the jar runs,
/// it isn't looked at again.
#[test]
fn an_unreached_tab_is_looked_at_again_when_its_jars_process_ends() {
    use rustix::process::{Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let scene = relogin(&mut app, dir.path(), false);
        app.restore_session(&saved_session());
        landed(&mut app, dir.path());
        says_unreached(&mut app, scene.jar);
        assert!(
            !app.retake_lapsed_tabs(),
            "looked at again while its jar runs"
        );
        kill_process(scene.jar_pid(), Signal::KILL).unwrap();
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
        let shown = all_shown(&mut app);
        assert!(!says(&shown, "jar still runs"), "{shown}");
        assert_eq!(starts(dir.path()), vec![scene.first], "{shown}");
    });
}
