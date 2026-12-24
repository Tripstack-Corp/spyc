//! A tab whose jar or program spyc can't tell about never says it has
//! ended. A tab whose record names no jar process, its jar's socket and lock
//! file gone while the jar and its program run on, as a logout's cleanup
//! leaves them, says its jar can't be found or reached, never that it has
//! gone (#2061); one with a fact that its jar ended says it has gone. A tab
//! without a jar whose program outlasts a restart's kill, its start
//! unreadable, is started no second time (#2080).

use super::super::jar_paste::paste;
use super::files_gone::files_gone;
use super::*;
use crate::state::sessions::{Manifest, SavedProgramState as State};

/// The words of `shown` that say a jar has ended, however its lines wrap.
fn says_its_jar_ended(shown: &str) -> Vec<&'static str> {
    let bare = |s: &str| s.split_whitespace().collect::<String>();
    let shown = bare(shown);
    [
        "jar has gone",
        "jar, which has gone",
        "jar lost",
        "lost jar",
        "jar is lost",
        "outlived its jar",
    ]
    .into_iter()
    .filter(|said| shown.contains(&bare(said)))
    .collect()
}

/// Whether `shown` says the tab's jar can't be found or reached, however its
/// lines wrap.
fn says_it_cant_be_found(shown: &str) -> bool {
    shown
        .split_whitespace()
        .collect::<String>()
        .contains("can'tbefoundorreached")
}

/// The active tab's label.
fn label(app: &mut App) -> String {
    tabs(app)
        .active_info()
        .label
        .as_given(crate::pane::tabs::AsGiven::ForTest)
        .to_string()
}

/// `spyc -r` of `saved`, once its tab has settled: its label, and
/// everything it shows.
fn restored(app: &mut App, dir: &Path, saved: &Manifest) -> (String, String) {
    app.state.flash = None;
    app.restore_session(saved);
    eventually("the restore to start a copy or settle", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        tabs(app).mark_exited();
        let tab = tabs(app).active();
        let settled = !tab.starting() && tab.is_closed();
        starts(dir).len() > 1 || (settled && has_its_text(app))
    });
    (label(app), all_shown(app))
}

/// What `^a R` on the active tab flashes, once it has refused.
fn restart_flashes(app: &mut App) -> String {
    app.state.flash = None;
    app.restart_active_tab();
    assert!(!restart_asked(app), "^a R asked rather than refuse");
    assert!(!tabs(app).active().starting(), "^a R began a start");
    app.flash_text().unwrap_or_default().to_string()
}

/// `edit` made to the record of the one tab `saved` holds.
fn recorded(mut saved: Manifest, edit: impl Fn(&mut crate::state::sessions::SavedTab)) -> Manifest {
    let mut tabs = 0;
    for project in &mut saved.projects {
        for tab in &mut project.tabs {
            edit(tab);
            tabs += 1;
        }
    }
    assert_eq!(tabs, 1, "premise: the save holds the one tab");
    saved
}

/// #2061: `spyc -r` of a tab whose record names no jar process, its jar and
/// program running on with the jar's socket and lock file gone, for each
/// thing such a record can say of the program, jars on and off: neither the
/// tab nor its `^a R` says the jar has gone or was lost, each says it can't
/// be found or reached, and nothing starts beside the program. One whose
/// program was told to end never says that it may still run.
#[test]
fn a_restored_tab_whose_record_names_no_jar_process_never_says_its_running_jar_has_gone() {
    let mut wrong = Vec::new();
    for (state, names_program) in [
        (State::Running, false),
        (State::Running, true),
        (State::WrittenBefore, false),
        (State::ToldToEnd, false),
    ] {
        for jars in [true, false] {
            let dir = short_dir();
            crate::state::with_state_root(dir.path(), || {
                let jar = checking_every(dir.path(), NO_CHECK_MS);
                let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
                let scene = relogin(&mut app, dir.path(), false);
                let _both = Ended {
                    jar: scene.jar_pid(),
                    program: scene.first,
                };
                let saved = recorded(saved_session(), |tab| {
                    assert!(
                        tab.jar_process.is_some() && tab.jar_program.is_some(),
                        "premise: the save names the jar's process and the program"
                    );
                    tab.jar_process = None;
                    tab.program_state = state;
                    if !names_program {
                        tab.jar_program = None;
                    }
                });
                // A restore reads its session's file again (#1882).
                crate::state::sessions::save_session(&saved).unwrap();
                app.state.active_project_mut().config.pane.jars = jars;
                let (label, shown) = restored(&mut app, dir.path(), &saved);
                let flash = restart_flashes(&mut app);
                let case = format!("{state:?}, program named: {names_program}, jars: {jars}");
                assert_eq!(starts(dir.path()), vec![scene.first], "{case}: {shown}");
                assert!(
                    alive(scene.jar) && alive(scene.first),
                    "premise: {case}: the jar and its program run"
                );
                for (what, said) in [("tab", &shown), ("^a R", &flash)] {
                    let ended = says_its_jar_ended(said);
                    if !ended.is_empty() {
                        wrong.push(format!("{case}: the {what} says {ended:?}: {said}"));
                    }
                    if state == State::ToldToEnd && says_it_may_still_run(said) {
                        wrong.push(format!("{case}: the {what} says it may still run: {said}"));
                    }
                }
                if state == State::ToldToEnd && !flash.contains("told to end") {
                    wrong.push(format!("{case}: ^a R doesn't say a kill went: {flash}"));
                }
                if !says_it_cant_be_found(&flash) {
                    wrong.push(format!("{case}: ^a R doesn't say what spyc knows: {flash}"));
                }
                if !names_program && !label.ends_with("[jar unreachable]") {
                    wrong.push(format!("{case}: the tab is labelled {label:?}"));
                }
            });
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// #2061 at a take-back: a live tab that names no jar process, its lease
/// lapsed and then its jar's socket and lock file gone while the jar runs
/// on, is taken back, and finds no jar. Neither the tab nor its `^a R` says
/// the jar has gone or was lost.
#[test]
fn a_lapsed_tab_that_names_no_jar_process_never_says_its_running_jar_has_gone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let _both = Ended {
            jar: rustix::process::Pid::from_raw(jar).unwrap(),
            program: first,
        };
        tabs(&mut app).active_mut().host.forget_jar_process();
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        files_gone(&socket);
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        land(&mut app);
        eventually("the tab ended", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().is_closed() && has_its_text(&mut app)
        });
        let (label, shown) = (label(&mut app), all_shown(&mut app));
        let flash = restart_flashes(&mut app);
        assert!(alive(jar) && alive(first), "premise: the jar runs");
        assert_eq!(starts(dir.path()), vec![first], "{shown}");
        for said in [&shown, &flash] {
            let ended = says_its_jar_ended(said);
            assert!(ended.is_empty(), "the tab says {ended:?}: {said}");
            assert!(says_it_cant_be_found(said), "{said}");
        }
        assert!(label.ends_with("[jar unreachable]"), "{label:?}");
    });
}

/// #2061 at a restart: `^a R` on a lapsed tab that names no jar process, its
/// jar's socket and lock file gone while the jar and its program run on,
/// starts no second copy. It gives the `kill` for what still runs of the
/// tab's program, and never says that outlived a lost jar.
#[test]
fn a_restart_beside_a_running_program_whose_jar_cant_be_found_never_calls_that_jar_lost() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let _both = Ended {
            jar: rustix::process::Pid::from_raw(jar).unwrap(),
            program: first,
        };
        tabs(&mut app).active_mut().host.forget_jar_process();
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        files_gone(&socket);
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let shown = settled_shows(&mut app, dir.path());
        assert!(alive(jar) && alive(first), "premise: the jar runs");
        assert_eq!(starts(dir.path()), vec![first], "{shown}");
        assert!(
            shown.contains(&format!(
                "what still runs of this tab's program ends with: kill {first}"
            )),
            "{shown}"
        );
        let ended = says_its_jar_ended(&shown);
        assert!(ended.is_empty(), "the tab says {ended:?}: {shown}");
    });
}

/// #2061: a restart whose tab names no jar process still knows its jar by
/// the tab's own connection. When that jar goes before its kill went, its
/// socket and lock file with it, the restart says that what still runs
/// outlived a lost jar, never that the jar can't be found.
#[test]
fn a_restart_whose_jar_only_its_connection_named_says_that_jar_was_lost() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        tabs(&mut app).active_mut().host.forget_jar_process();
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        stop(jar);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to wait on its jar", || {
            app.apply_pane_starts();
            held_text(&mut app).contains("Ending its program in its jar first")
        });
        panics_away(&socket, jar);
        let shown = settled_shows(&mut app, dir.path());
        let _started = Ends(starts(dir.path()));
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(starts(dir.path()), vec![first], "{shown}");
        assert!(names_what_outlived(&shown, first), "{shown}");
        assert!(!says_it_cant_be_found(&shown), "{shown}");
        let label = label(&mut app);
        assert!(label.ends_with("[jar lost]"), "{label:?}");
    });
}

/// The other half of #2061: a fact that the jar ended is still said. A
/// restored tab whose jar was killed reads `[jar lost]`, and `^a R` says its
/// jar has gone, by its lock file, which nothing holds, for a record that
/// names no jar process, and by that process for one that names it, its
/// socket and lock file gone; jars on and off.
#[test]
fn a_restored_tab_with_a_fact_that_its_jar_ended_says_it_has_gone() {
    for (names_jar, jars) in [(false, true), (true, true), (false, false), (true, false)] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, socket) = marked_tab(&mut app, dir.path());
            let _ends = Ends(vec![first]);
            let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
            let saved = recorded(app.build_manifest(), |tab| {
                tab.jar_program = None;
                if !names_jar {
                    tab.jar_process = None;
                }
            });
            crash_away(&mut app, &socket);
            let pid = rustix::process::Pid::from_raw(jar).unwrap();
            if names_jar {
                panics_away(&socket, pid);
            } else {
                killed(&socket, pid);
            }
            eventually("the jar has gone", || {
                !runs(jar) && crate::pane::jar::held(Some(&socket), None).is_none()
            });
            app.state.active_project_mut().config.pane.jars = jars;
            let (label, shown) = restored(&mut app, dir.path(), &saved);
            let flash = restart_flashes(&mut app);
            let case = format!("jar named: {names_jar}, jars: {jars}");
            assert_eq!(starts(dir.path()), vec![first], "{case}: {shown}");
            assert!(label.ends_with("[jar lost]"), "{case}: {label:?}");
            assert!(flash.contains("jar has gone"), "{case}: {flash}");
        });
    }
}

/// A program a kill doesn't end, as one stuck in the kernel is for a while:
/// its exit is never there to reap.
#[derive(Debug)]
struct Stuck(Option<Box<dyn portable_pty::Child + Send + Sync>>);

impl portable_pty::ChildKiller for Stuck {
    fn kill(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
        Box::new(Self(None))
    }
}

impl portable_pty::Child for Stuck {
    fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
        Ok(None)
    }
    fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
        self.0.as_mut().map_or_else(
            || Err(std::io::ErrorKind::NotFound.into()),
            |child| child.wait(),
        )
    }
    fn process_id(&self) -> Option<u32> {
        self.0.as_ref().and_then(|child| child.process_id())
    }
}

/// Every process's start reads as unreadable on this thread until dropped,
/// as on a Linux whose boot start can't be kept (#1769).
struct Unreadable;

impl Unreadable {
    fn starts() -> Self {
        crate::proc_group::READ_FAILS.set(Some(rustix::io::Errno::AGAIN.raw_os_error()));
        Self
    }
}

impl Drop for Unreadable {
    fn drop(&mut self) {
        crate::proc_group::READ_FAILS.set(None);
    }
}

/// #2080: `^a R` on a tab without a jar whose program outlasts the kill,
/// its start unreadable, starts no second copy, and neither the refusal nor
/// the next one says anything of a jar, which the tab never had, with jars
/// turned on meanwhile too. A save says the program runs.
#[test]
fn a_jarless_restart_whose_programs_start_cant_be_read_starts_no_second_copy() {
    for jars_since in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.state.active_project_mut().config.pane.jars = false;
            let _unreadable = Unreadable::starts();
            assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
            eventually("its program started", || !starts(dir.path()).is_empty());
            let first = starts(dir.path())[0];
            let _ends = Ends(vec![first]);
            let host = &mut tabs(&mut app).active_mut().host;
            assert!(!host.jarred(), "premise: a tab without a jar");
            let program = std::mem::replace(&mut host.child, Box::new(Stuck(None)));
            host.child = Box::new(Stuck(Some(program)));
            assert_eq!(
                tabs(&mut app).active().program_state(),
                State::Running,
                "a save says the running program ended"
            );
            app.state.active_project_mut().config.pane.jars = jars_since;
            app.restart_active_tab();
            assert!(restart_asked(&app), "premise: ^a R asks");
            app.handle_key(key('y')).unwrap();
            let shown = settled_shows(&mut app, dir.path());
            let _started = Ends(starts(dir.path()));
            assert_eq!(
                starts(dir.path()),
                vec![first],
                "a second copy started beside the program: {shown}"
            );
            let screen = held_text(&mut app).replace('\n', "");
            assert!(!screen.contains("jar"), "{screen}");
            let again = restart_flashes(&mut app);
            assert!(!again.contains("jar"), "{again}");
        });
    }
}

/// #2607: `^a R` takes back a tab that `spyc -r` left `[detached]`, its jar
/// not to be reached then. Its program asked for pastes to be marked, which
/// the detached tab, with only a note on its screen, never knew: one pasted
/// while the tab is taken back is marked, and so is the next.
#[test]
fn a_paste_keeps_its_marks_in_a_detached_tab_that_a_restart_took_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), 100);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let got = dir.path().join("got");
        let program = format!(
            "sh -c 'stty raw -echo; printf \"\\033[?2004hready\" || exit 1; \
             echo $$ >> {}; exec cat > {}'",
            dir.path().join("pid").display(),
            got.display()
        );
        let tab = tab_noting_its_pid(&mut app, dir.path(), &program);
        eventually("the jar to hold a snapshot, past the asking", || {
            app.drain_pane_output();
            jar_says(&tab.1, "snapshots").is_some_and(|kept| kept.contains('@'))
        });
        let scene = relogin_of(&mut app, tab, true);
        app.restore_session(&saved_session());
        landed(&mut app, dir.path());
        assert!(
            tabs(&mut app).active().detached(),
            "premise: the tab is [detached]"
        );
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
        eventually("the jar's socket is back", || {
            crate::pane::jar::place::socket_state(&scene.socket)
                == crate::pane::jar::place::SocketState::Live
        });
        app.restart_active_tab();
        assert!(
            tabs(&mut app).active().starting(),
            "premise: ^a R takes the tab back: {:?}",
            app.flash_text()
        );
        let pasted = |app: &mut App, end: u8| {
            paste(app, "one\ntwo\n");
            tabs(app).active_mut().send_bytes(&[end]).unwrap();
            eventually("the program reads the paste and the key", || {
                app.apply_pane_starts();
                app.drain_pane_output();
                std::fs::read(&got).is_ok_and(|read| read.ends_with(&[end]))
            });
        };
        pasted(&mut app, b'k');
        pasted(&mut app, b'l');
        assert_eq!(
            String::from_utf8_lossy(&std::fs::read(&got).unwrap()),
            "\x1b[200~one\ntwo\n\x1b[201~k\x1b[200~one\ntwo\n\x1b[201~l",
            "the program read a paste without its marks"
        );
        assert_eq!(starts(dir.path()), vec![scene.first], "started once");
        end(&mut app);
    });
}
