//! A start in a tab's place looks at the program the tab had at the moment
//! it would start another, not at what an earlier read said (#1792, the
//! refuter's round 4): a jar that dies between a restart's read and its
//! start, a jar that ended unwelcomed with the program started, and a
//! jars-off restored tab whose jar goes, each start no second copy beside
//! a program that outlived its jar. A tab from a session saved before jars
//! names no program, and starts as it did.

use super::*;

/// Run `f` once a restart of the tab whose jar is at `socket` has read
/// that jar, before its start looks again.
fn between(socket: &Path, f: impl FnOnce() + Send + 'static) {
    crate::app::pane_tabs::BETWEEN_READ_AND_START
        .lock()
        .unwrap()
        .push((socket.to_path_buf(), Box::new(f)));
}

/// Whether what [`between`] listed for `socket` has run.
fn ran_between(socket: &Path) -> bool {
    !crate::app::pane_tabs::BETWEEN_READ_AND_START
        .lock()
        .unwrap()
        .iter()
        .any(|(s, _)| s == socket)
}

/// The jar `jar` at `socket` ends as one that panics does, and is seen gone.
fn goes(
    socket: PathBuf,
    jar: rustix::process::Pid,
    process: Option<crate::pane::jar::JarProcess>,
) -> impl FnOnce() + Send + 'static {
    move || {
        panics_away(&socket, jar);
        eventually("the jar to have gone", || {
            crate::pane::jar::held(Some(&socket), process).is_none()
        });
    }
}

/// `^a R` and `y` on a live tab whose jar dies, as one that panics does,
/// after the restart read it and before its start: no second copy starts
/// beside the program, which outlived its jar.
#[test]
fn a_restart_whose_jar_dies_after_its_read_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let process = tabs(&mut app).active().host.jar_facts().process;
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        between(&socket, goes(socket.clone(), jar, process));
        app.handle_key(key('y')).unwrap();
        assert!(ran_between(&socket), "premise: the jar died in the window");
        let shown = settled_shows(&mut app, dir.path());
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(all, vec![first], "a second copy started: {shown}");
        assert!(names_what_outlived(&shown, first), "{shown}");
    });
}

/// As [`a_restart_whose_jar_dies_after_its_read_starts_no_second_copy`],
/// through `:hooks on!`'s restart.
#[test]
fn a_hooks_restart_whose_jar_dies_after_its_read_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let process = tabs(&mut app).active().host.jar_facts().process;
        let idx = tabs(&mut app).active_index();
        assert!(
            !app.refuses_restart_beside_its_jar(idx),
            "premise: the restart goes ahead"
        );
        between(&socket, goes(socket.clone(), jar, process));
        let cmd = tabs(&mut app).active_info().command.clone();
        let spawned = app.spawn_agent_into_tab(idx, &cmd, dir.path(), None);
        assert!(ran_between(&socket), "premise: the jar died in the window");
        let shown = if spawned {
            settled_shows(&mut app, dir.path())
        } else {
            app.flash_text().unwrap_or_default().to_string()
        };
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(all, vec![first], "a second copy started: {shown}");
    });
}

/// A tab restored with jars off whose jar runs a program that ignores the
/// hangup: left `[detached]` (C1). Its program's pid, socket and jar. The
/// save names the program, as a session's does.
fn jars_off_detached(app: &mut App, dir: &Path) -> (i32, PathBuf, rustix::process::Pid) {
    let (first, socket, jar) = hup_tab(app, dir);
    let mut saved = saved_tab(app, dir, &socket);
    saved.jar_program = tabs(app).active().host.jar_facts().program();
    assert!(
        saved.jar_program.is_some(),
        "premise: the save names the program"
    );
    crash_away(app, &socket);
    app.state.active_project_mut().config.pane.jars = false;
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        crate::app::pane_tabs::TabSlot::Append,
        None,
        Some(&saved),
        None,
    ));
    eventually("the restored tab is left to its jar", || {
        app.drain_pane_output();
        tabs(app).active().detached() || starts(dir).len() > 1
    });
    assert!(
        tabs(app).active().detached(),
        "premise: [detached], jars off"
    );
    (first, socket, jar)
}

/// What the active tab and the flash show once a jars-off start has
/// started a second copy or settled.
fn jars_off_settled(app: &mut App, dir: &Path) -> String {
    eventually("the restart to start or refuse", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        starts(dir).len() > 1 || !tabs(app).active().starting()
    });
    std::thread::sleep(Duration::from_millis(500));
    app.apply_pane_starts();
    format!(
        "{} | flash: {}",
        held_text(app).replace('\n', ""),
        app.flash_text().unwrap_or_default()
    )
}

/// Jars off, the start on spyc's own PTY: `^a R` and `y` on a
/// `[detached]` tab whose jar dies in the same window start no second copy.
#[test]
fn a_jars_off_restart_whose_jar_dies_after_its_read_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = jars_off_detached(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let process = tabs(&mut app).active().host.jar_facts().process;
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        between(&socket, goes(socket.clone(), jar, process));
        app.handle_key(key('y')).unwrap();
        assert!(ran_between(&socket), "premise: the jar died in the window");
        let shown = jars_off_settled(&mut app, dir.path());
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(all, vec![first], "a second copy started: {shown}");
    });
}

/// Jars off: the jar dies between `^a R`'s question and `y`.
#[test]
fn a_jars_off_restart_whose_jar_died_before_y_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = jars_off_detached(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        panics_away(&socket, jar);
        eventually("the jar to have gone", || {
            crate::pane::jar::held(Some(&socket), None).is_none()
        });
        app.handle_key(key('y')).unwrap();
        let shown = jars_off_settled(&mut app, dir.path());
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all, vec![first], "a second copy started: {shown}");
        assert!(!shown.contains("still run"), "{shown}");
    });
}

/// A jars-off restored tab left `[detached]` (C1, the table's D9) names no
/// program, none having welcomed this spyc (option 1): once its jar has
/// gone, `^a R` refuses, naming the jar and `^a x`, and starts no copy, and
/// still refuses once the program has ended.
#[test]
fn a_jars_off_restored_tab_names_no_program_and_a_restart_refuses_naming_its_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = jars_off_detached(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        panics_away(&socket, jar);
        eventually("the jar to have gone", || {
            crate::pane::jar::held(Some(&socket), None).is_none()
        });
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let shown = jars_off_settled(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started: {shown}"
        );
        assert!(names_its_jar(&shown, &socket), "{shown}");
        let pid = rustix::process::Pid::from_raw(first).unwrap();
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        eventually("the program to end", || !runs(first));
        app.state.flash = None;
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let shown = jars_off_settled(&mut app, dir.path());
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(
            all,
            vec![first],
            "a restart started a program nothing named: {shown}"
        );
        assert!(names_its_jar(&shown, &socket), "{shown}");
    });
}

/// C11: a new tab's jar that started the program, which ignores the
/// hangup, then ended without welcoming spyc: `[jar lost]`, no socket and
/// no program named. `^a R` starts no second copy while that one runs.
#[test]
fn a_restart_after_a_jar_that_ended_unwelcomed_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = crate::app::harness_tests::jar_start::script(
            dir.path(),
            "unwelcoming-jar",
            &format!(
                "echo $$ >> '{began}'\n{program} &\nexec tail -f /dev/null\n",
                began = began.display(),
                program = hup_ignoring(dir.path()),
            ),
        );
        let jars = || -> Vec<i32> {
            std::fs::read_to_string(&began)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        let socket = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        eventually("the jar and its program began", || {
            !jars().is_empty() && !starts(dir.path()).is_empty()
        });
        let _jars = Ends(jars());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (_hello, _) = listening.accept().unwrap();
        let pid = rustix::process::Pid::from_raw(jars()[0]).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        land(&mut app);
        eventually("the tab is marked lost", || {
            app.drain_pane_output();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with("[jar lost]")
        });
        assert!(alive(first), "premise: the program outlived its jar");
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        eventually("the restart to start or say why it didn't", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || format!(
                    "{}{}",
                    held_text(&mut app),
                    app.flash_text().unwrap_or_default()
                )
                .replace('\n', "")
                .contains("nothing was started")
        });
        let shown = format!(
            "{} | flash: {}",
            held_text(&mut app).replace('\n', ""),
            app.flash_text().unwrap_or_default()
        );
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        let _later_jars = Ends(jars());
        assert_eq!(all, vec![first], "a second copy started: {shown}");
    });
}

/// A jars-off tab's program, which ignores the hangup, outlives its spyc,
/// as a crash leaves it: the tab's restore starts no second copy, and says
/// spyc's `kill` on a line of its own, naming no jar, since the tab never
/// had one.
#[test]
fn a_restore_beside_what_a_jarless_tab_left_names_no_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.active_project_mut().config.pane.jars = false;
        assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
        eventually("its program started", || !starts(dir.path()).is_empty());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let saved = {
            let tabs = tabs(&mut app);
            let i = tabs.active_index();
            let mut claims = std::collections::HashMap::default();
            crate::app::session::claimed_saved_tab(&tabs.tabs()[i], &mut claims, None)
        };
        assert!(saved.jar_socket.is_none(), "premise: the tab has no jar");
        // A crash: nothing ends the program.
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        assert!(alive(first), "premise: the program outlived its spyc");
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            crate::app::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        let shown = jars_off_settled(&mut app, dir.path());
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all, vec![first], "a second copy started: {shown}");
        let held = held_text(&mut app);
        assert!(
            held.lines().any(|l| l.trim() == format!("kill {first}")),
            "spyc's kill on a line of its own: {held}"
        );
        assert!(!held.to_lowercase().contains("jar"), "{held}");
    });
}

/// A tab from a session saved before jars names no jar and no program: it
/// restores and starts, and `^a R` starts it again, as before.
#[test]
fn a_tab_saved_before_jars_restores_and_restarts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let saved = crate::state::sessions::SavedTab {
            command: marking(dir.path()),
            label: "sh".into(),
            cwd: dir.path().to_path_buf(),
            agent_kind: crate::state::sessions::AgentKind::Other,
            agent_session_id: None,
            agent_session_name: None,
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: "saved-before-jars".into(),
            agent_hint: None,
            unopened: false,
            jar_socket: None,
            live: None,
            jar_process: None,
            jar_program: None,
            program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
            copy_of: None,
            built_by_spyc: false,
            remote: None,
        };
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            crate::app::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        land(&mut app);
        eventually("the restored tab started", || starts(dir.path()).len() == 1);
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        eventually("the restart started it again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{all:?}");
    });
}
