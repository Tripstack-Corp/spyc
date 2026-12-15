//! A restart of a live jarred tab whose jar has lost its socket and lock
//! file and names no jar process (#1825, case 2): the restart ends its
//! program over the tab's own connection only once the jar answers there,
//! and starts nothing until the program's end is seen.

use super::*;

/// Take away the socket and lock file of the jar at `socket`, as a logout
/// and a login within a minute leave a running jar: its socket directory,
/// removed and made again, empty and `0700`.
fn files_gone(socket: &Path) {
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
