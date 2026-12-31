//! A tab whose start failed, or whose jar went, once spyc knows that nothing
//! of its program runs: `^a R` starts it again, one copy (#2532, #2553).

use super::saved::{restored, saved_now};
use super::survivors::{
    end_it, outlived_its_spyc_and_jar, refuses_beside, restart_shows, saved_and_crashed,
    starts_one_copy,
};
use super::*;
use crate::app::pane_tabs::TabSlot;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// `^a R` on a live tab, the folder for the jars' sockets neither there nor to
/// be made: the program runs on, as a save says, and the next `^a R` starts it.
#[test]
fn a_restart_with_nowhere_for_its_sockets_leaves_its_program_running() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let place = app.runtime.jar_place.as_mut().unwrap();
        let nowhere = vec![dir.path().join("missing").join("spyc")];
        let dirs = std::mem::replace(&mut place.dirs, nowhere);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        lands(&mut app);
        assert!(runs(first), "the restart ended the program");
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        app.runtime.jar_place.as_mut().unwrap().dirs = dirs;
        let state = saved_now(&mut app).program_state;
        starts_one_copy(&mut app, dir.path(), first);
        assert_eq!(state, SavedProgramState::Running, "what a save says");
    });
}

/// #2532: a tab's jar that ended before spyc asked it for its program ran
/// nothing, so `^a R` starts the tab.
#[test]
fn a_tab_whose_jar_ended_unasked_starts_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let dies = crate::app::harness_tests::jar_start::script(dir.path(), "dies", "exit 3\n");
        let mut app = jar_app(dir.path(), dies, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), dir.path()));
        let starting = app.session_fingerprint();
        lands(&mut app);
        assert!(starts(dir.path()).is_empty(), "premise: nothing ran");
        assert_ne!(
            starting,
            app.session_fingerprint(),
            "a save made as it started is never replaced"
        );
        app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
        let shown = restart_shows(&mut app, dir.path(), 0);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 1, "{shown}");
    });
}

/// #2585, #2594: a save made as a restore's start has begun nothing names the
/// program its own save did. One of that save starts nothing beside it, and
/// starts the tab once it has ended.
#[test]
fn a_save_made_as_a_restore_waits_names_the_program_to_look_for() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        // The restore's jar has gone, and what it left with it.
        end_it(first);
        let (go, held) = std::sync::mpsc::channel::<()>();
        let stops = Box::new(move || {
            let _ = held.recv();
            panic!("the spyc crashed here");
        });
        let before = &crate::app::pane_starts::BEFORE_LAUNCH;
        (before.lock().unwrap()).push((saved.pane_id.clone(), stops));
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            crate::app::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None
        ));
        let waiting = saved_now(&mut app);
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        drop(go);
        assert_eq!(
            (waiting.program_state, waiting.jar_program),
            (SavedProgramState::Starting, saved.jar_program)
        );
        let shown = restored(&mut app, dir.path(), &waiting, 1);
        eventually("the tab to start", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1 || held_text(&mut app).contains("can't be restarted")
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{shown}");
    });
}

/// #2585: a quit as a tab whose lease lapsed is taken back saves the program
/// that tab ran, for a restore to look for. That program still has the tab, so
/// the tab is saved as one that runs.
#[test]
fn a_save_made_as_a_tab_is_taken_back_names_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let landed = saved_now(&mut app);
        assert!(landed.jar_program.is_some(), "premise: it is named");
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        let meanwhile = saved_now(&mut app);
        assert_eq!(
            (meanwhile.program_state, meanwhile.jar_program),
            (SavedProgramState::Running, landed.jar_program)
        );
        lands(&mut app);
    });
}

/// `tab` as `spyc -r` reads it from a session saved with it: with the marks.
fn read_back(app: &mut App, tab: &SavedTab) -> SavedTab {
    let mut session = app.build_manifest();
    session.projects[0].tabs = vec![tab.clone()];
    crate::state::sessions::save_session(&session).unwrap();
    saved_session().projects[0].tabs.remove(0)
}

/// Where the start mark of the jar of the tab `id` is kept.
pub(super) fn mark_of(app: &App, id: &str) -> PathBuf {
    let place = app.runtime.jar_place.as_ref().unwrap();
    let name = place.socket(id).file_stem().unwrap().to_owned();
    place.tokens.join(format!(".{}.starting", name.display()))
}

/// A crash with a start's program running past its jar, no save made since the
/// one that caught the start: the copies running once that is restored.
fn restored_after_a_crash(app: &mut App, dir: &Path, caught: &SavedTab) -> (Vec<i32>, String) {
    let started = starts(dir);
    if let Some(socket) = tabs(app).active().jar_socket().map(Path::to_path_buf)
        && let Some(jar) = jar_says(&socket, "pid")
    {
        crash_away(app, &socket);
        let jar = rustix::process::Pid::from_raw(jar.parse().unwrap()).unwrap();
        killed(&socket, jar);
        eventually("the jar to have gone", || {
            !runs(jar.as_raw_nonzero().get())
                && crate::pane::jar::held(Some(&socket), None).is_none()
        });
    } else {
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
    }
    let caught = read_back(app, caught);
    let shown = restored(app, dir, &caught, started.len());
    let running = (starts(dir).into_iter()).filter(|p| runs(*p)).collect();
    (running, shown)
}

/// `jar_app`, its tokens where a restore reads the marks: beside the sessions.
fn app_marking(dir: &Path) -> App {
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let sessions = crate::state::sessions::sessions_dir().unwrap();
    app.runtime.jar_place.as_mut().unwrap().tokens = sessions.with_file_name("jar-tokens");
    app
}

/// The control for [`a_start_that_cant_be_marked_begins_nothing`]: the same
/// start, marked. The crash's restore reads the mark, and starts no second copy.
#[test]
fn a_marked_start_crashed_before_its_save_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let program = hup_ignoring(dir.path());
        let (first, mut caught) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        end_it(first);
        caught.program_state = SavedProgramState::Starting;
        let shown = restored(&mut app, dir.path(), &caught, 1);
        let _second = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()).len(), 2, "premise: it started: {shown}");
        assert!(mark_of(&app, &caught.pane_id).exists(), "premise: marked");
        let (running, again) = restored_after_a_crash(&mut app, dir.path(), &caught);
        let _started = Ends(starts(dir.path()));
        assert_eq!(running.len(), 1, "{running:?}: {again}");
        assert_eq!(starts(dir.path()).len(), 2, "{again}");
    });
}

/// The same crash, come before the start's pane lands on its tab: what the
/// start took of the jar goes with its spyc too.
#[test]
fn a_marked_start_crashed_before_it_lands_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let program = hup_ignoring(dir.path());
        let (first, mut caught) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        end_it(first);
        caught.program_state = SavedProgramState::Starting;
        assert!(app.spawn_pane_tab(
            &caught.command,
            dir.path(),
            crate::app::pane_tabs::TabSlot::Append,
            None,
            Some(&caught),
            None
        ));
        eventually("the program to start, its pane still to land", || {
            app.runtime.pane_starts.wait(Duration::from_millis(20)) && starts(dir.path()).len() > 1
        });
        let _second = Ends(starts(dir.path()));
        assert!(tabs(&mut app).active().starting(), "premise: not landed");
        let (running, again) = restored_after_a_crash(&mut app, dir.path(), &caught);
        let _started = Ends(starts(dir.path()));
        assert_eq!(running.len(), 1, "{running:?}: {again}");
        assert_eq!(starts(dir.path()).len(), 2, "{again}");
    });
}

/// A start whose mark can't be written begins nothing, and says why: a crash
/// before the next save would leave nothing that names what it began, and the
/// save made meanwhile names the program before it. Once the mark can be
/// written, `^a R` starts the tab.
#[test]
fn a_start_that_cant_be_marked_begins_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let program = hup_ignoring(dir.path());
        let (first, mut caught) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        end_it(first);
        // A folder there takes the token and not the mark.
        let mark = mark_of(&app, &caught.pane_id);
        let _ = std::fs::remove_file(&mark);
        std::fs::create_dir_all(mark.join("held")).unwrap();
        caught.program_state = SavedProgramState::Starting;
        let shown = restored(&mut app, dir.path(), &caught, 1);
        let _second = Ends(starts(dir.path()));
        let place = app.runtime.jar_place.as_ref().unwrap();
        let socket = place.socket(&caught.pane_id);
        let (running, again) = restored_after_a_crash(&mut app, dir.path(), &caught);
        let _started = Ends(starts(dir.path()));
        assert!(running.len() <= 1, "two copies at once: {running:?}");
        assert_eq!(starts(dir.path()), vec![first], "unmarked: {shown}");
        assert!(!token_of(&app, &socket).exists(), "its token was left");
        for said in [shown, again] {
            let bare: String = said.split_whitespace().collect();
            assert!(bare.contains("can'twrite"), "{said}");
        }
        std::fs::remove_dir_all(&mark).unwrap();
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// A start that fails once its jar runs tells that jar to end. A tab's mark says
/// so, and stays with the jar's token until the jar has gone: no look offers the
/// jar. So do a capture's.
#[test]
fn a_tabs_start_that_fails_once_its_jar_runs_leaves_its_mark_and_token() {
    for tab in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, socket, _) = hup_tab(&mut app, dir.path());
            let _ends = Ends(vec![first]);
            let id = tabs(&mut app).active_info().id.clone();
            let mark = mark_of(&app, &id);
            let token = token_of(&app, &socket);
            assert!(mark.exists() && token.exists(), "premise: both are there");
            let signals = tabs(&mut app).active().host.jar_signals();
            let forget = crate::pane::earlier::Forget::default();
            if tab {
                forget.of_tab(&id);
            }
            drop(crate::pane::jar::start_mark::Unfinished::for_started_jar(
                app.runtime.jar_place.as_ref(),
                Some(&socket),
                signals,
                false,
                crate::pane::earlier::LeftToEnd {
                    jar: None,
                    program: None,
                },
                &forget,
            ));
            assert!(mark.exists() && token.exists(), "tab: {tab}");
            let place = app.runtime.jar_place.as_ref();
            let told = crate::pane::jar::start_mark::told_to_end(place, &socket);
            assert!(told, "a look could offer the jar, tab: {tab}");
            eventually("the program told to end", || !runs(first));
        });
    }
}

/// #2563: `^a R` while the tokens folder can't be written ends nothing: the
/// program runs on. Once it can be, `^a R` ends it and starts one copy, and a
/// restore of what was saved meanwhile takes it back.
fn restarted_with_no_place_for_a_token(restore: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let tokens = app.runtime.jar_place.as_ref().unwrap().tokens.clone();
        let mode = |m| std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(m));
        mode(0o500).unwrap();
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        lands(&mut app);
        mode(0o700).unwrap();
        assert!(runs(first), "the restart ended the program");
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        if restore {
            let saved = saved_now(&mut app);
            crash_away(&mut app, &socket);
            let shown = restored(&mut app, dir.path(), &saved, 1);
            assert!(tabs(&mut app).active().adopted(), "{shown}");
            assert_eq!(starts(dir.path()), vec![first], "{shown}");
        } else {
            starts_one_copy(&mut app, dir.path(), first);
        }
    });
}

#[test]
fn a_restart_with_no_place_for_a_token_starts_again_once_there_is() {
    restarted_with_no_place_for_a_token(false);
}

#[test]
fn a_restore_after_a_restart_with_no_place_for_a_token_starts_the_tab() {
    restarted_with_no_place_for_a_token(true);
}

/// `^a R` while no jar can start in the directory for their sockets, its mode
/// `unfit`, ends nothing: the program runs on and the tab says `why`. Once one
/// can, `^a R` ends it and starts one copy.
fn restarted_with_no_place_for_a_socket(unfit: u32, why: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    // Root writes in any directory.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let sockets = app.runtime.jar_place.as_ref().unwrap().sockets().to_owned();
        let mode = |m| std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(m));
        mode(unfit).unwrap();
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        lands(&mut app);
        eventually("the tab to say why", || has_its_text(&mut app));
        let shown = held_text(&mut app).replace('\n', "");
        mode(0o700).unwrap();
        assert!(runs(first), "the restart ended the program: {shown}");
        assert_eq!(starts(dir.path()), vec![first], "a second copy: {shown}");
        assert!(shown.contains(why), "{shown}");
        assert!(shown.contains("XDG_RUNTIME_DIR"), "{shown}");
        starts_one_copy(&mut app, dir.path(), first);
        assert!(!runs(first), "two copies run");
    });
}

#[test]
fn a_restart_with_no_place_for_a_socket_leaves_its_program_running() {
    restarted_with_no_place_for_a_socket(0o500, "Permission denied");
}

#[test]
fn a_restart_with_the_sockets_open_to_others_leaves_its_program_running() {
    restarted_with_no_place_for_a_socket(0o755, "open to other");
}

/// The same save, the program it names running on: refused beside it, with
/// its `kill`.
#[test]
fn a_restore_of_such_a_save_starts_nothing_beside_the_program_it_names() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        saved.program_state = SavedProgramState::Starting;
        restored(&mut app, dir.path(), &saved, 1);
        refuses_beside(&mut app, dir.path(), first);
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// A `spyc-jar` that never looks for its own socket and lock file, and stops
/// at `files-gone` when that FIFO has been made.
fn never_checking(dir: &Path) -> PathBuf {
    let never = "SPYC_JAR_SOCKET_FIRST_CHECK_MS=3600000 SPYC_JAR_SOCKET_CHECK_MS=3600000";
    pausing_jar(dir, "files-gone", never)
}

/// #2680: a tab restored as its jar ends, its program over, waits for that
/// jar and starts once it has gone, never beside it.
#[test]
fn a_tab_restored_as_its_jar_ends_starts_once_that_has_gone() {
    let dir = short_dir();
    let at = dir.path().join("files-gone");
    fifo(&at);
    let ends_slowly = never_checking(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), ends_slowly, crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        end_it(first);
        let holding = reached(&at);
        let slot = TabSlot::Append;
        assert!(app.spawn_pane_tab(&saved.command, dir.path(), slot, None, Some(&saved), None));
        eventually("the tab to wait for its jar, or give up", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
                || held_text(&mut app).contains("once its jar has gone")
        });
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
        drop(holding);
        eventually("the tab to have started or not", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        eventually("its program's start", || starts(dir.path()).len() > 1);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{}", all_shown(&mut app));
    });
}

/// The same, the jar going between the restore's two looks at it: it isn't taken
/// for another's, whose program nothing would name.
#[test]
fn a_tab_restored_as_its_jar_goes_between_two_looks_starts_again() {
    let dir = short_dir();
    let at = dir.path().join("files-gone");
    fifo(&at);
    let ends_slowly = never_checking(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), ends_slowly, crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        let jar = i32::try_from(saved.jar_process.unwrap().pid).unwrap();
        end_it(first);
        let holding = reached(&at);
        crate::app::pane_starts::BETWEEN_LOOKS.set(Some(Box::new(move || {
            drop(holding);
            eventually("the jar to have gone", || !alive(jar));
        })));
        let slot = TabSlot::Append;
        assert!(app.spawn_pane_tab(&saved.command, dir.path(), slot, None, Some(&saved), None));
        assert!(
            crate::app::pane_starts::BETWEEN_LOOKS.take().is_none(),
            "premise: it went between the two"
        );
        eventually("the tab to have started or not", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        eventually("its program to start, or the tab to say why not", || {
            app.drain_pane_output();
            starts(dir.path()).len() > 1 || held_text(&mut app).contains("nothing was started")
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{}", all_shown(&mut app));
    });
}

/// The jar killed between the two looks, its program running on: nothing starts
/// beside that, and the tab starts again once it has gone. On macOS a killed
/// jar's lock outlasts its process by a moment, so nothing waits here.
#[test]
fn a_tab_restored_as_its_jar_is_killed_between_two_looks_starts_again_once_its_program_ends() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        crate::app::pane_starts::BETWEEN_LOOKS.set(Some(Box::new(move || {
            rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
            crate::patience::until("the jar to have gone", Duration::ZERO, || {
                !runs(jar.as_raw_nonzero().get())
            });
        })));
        restored(&mut app, dir.path(), &saved, 1);
        assert!(
            crate::app::pane_starts::BETWEEN_LOOKS.take().is_none(),
            "premise: it went between the two"
        );
        refuses_beside(&mut app, dir.path(), first);
        end_it(first);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// Between the two looks the save's jar ends, and another spyc's start of the
/// tab begins its program again in a jar at the same socket, which has gone too
/// by the time this start looks, that program outliving it. The save doesn't
/// name it, so nothing starts beside it.
#[test]
fn a_tab_whose_jar_another_replaces_between_two_looks_starts_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        let (at, tab) = (dir.path().to_path_buf(), saved.clone());
        crate::app::pane_starts::BETWEEN_LOOKS.set(Some(Box::new(move || {
            end_it(first);
            eventually("the jar to have gone", || {
                !runs(jar.as_raw_nonzero().get())
                    && crate::pane::jar::held(Some(&socket), None).is_none()
            });
            let mut other = jar_app(&at, built_jar(), crate::pane::jar::place::HOLD);
            restored(&mut other, &at, &tab, 1);
            eventually("the other spyc's program started", || {
                starts(&at).len() == 2
            });
            let newer: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
            crash_away(&mut other, &socket);
            let goes = Box::new(move || {
                panics_away(&socket, rustix::process::Pid::from_raw(newer).unwrap());
                eventually("the newer jar to have gone", || {
                    !runs(newer) && crate::pane::jar::held(Some(&socket), None).is_none()
                });
            });
            let before = &crate::app::pane_starts::BEFORE_LAUNCH;
            before.lock().unwrap().push((tab.pane_id, goes));
        })));
        let shown = restored(&mut app, dir.path(), &saved, 2);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "started beside the newer program: {shown}");
        assert!(runs(all[1]), "premise: the newer program runs on");
        let shown = restart_shows(&mut app, dir.path(), 2);
        assert_eq!(starts(dir.path()), all, "{shown}");
    });
}

/// #2680: a logout took the jars' folder, and the program ended meanwhile.
/// `^a R` as the restored tab waits, its jar then putting its files back: the
/// tab starts once, whatever becomes of that jar.
#[test]
fn a_restart_as_a_tab_waits_for_a_jar_that_comes_back_starts_it_once() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = short_dir();
    let env = "SPYC_JAR_SOCKET_FIRST_CHECK_MS=4000 SPYC_JAR_SOCKET_CHECK_MS=4000";
    let looks_soon = pausing_jar(dir.path(), "never", env);
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), looks_soon, crate::pane::jar::place::HOLD);
        let (first, socket, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_now(&mut app);
        crash_away(&mut app, &socket);
        let jars = socket.parent().unwrap();
        std::fs::remove_dir_all(jars).unwrap();
        std::fs::create_dir(jars).unwrap();
        std::fs::set_permissions(jars, std::fs::Permissions::from_mode(0o700)).unwrap();
        end_it(first);
        let slot = TabSlot::Append;
        assert!(app.spawn_pane_tab(&saved.command, dir.path(), slot, None, Some(&saved), None));
        eventually("the tab to wait for its jar, or start", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
                || held_text(&mut app).contains("once its jar has gone")
        });
        // A jar that was back sooner has let the tab start already.
        if tabs(&mut app).active().starting() {
            app.restart_active_tab();
            assert!(!restart_asked(&app), "there is no program to end");
        }
        eventually("the tab to have started or not", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        eventually("its program to start, or its end to show", || {
            app.drain_pane_output();
            starts(dir.path()).len() > 1 || tabs(&mut app).active().exit_status().is_some()
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{}", all_shown(&mut app));
    });
}

/// #2639: `^a R` again as the start of the first press is under way, the program it
/// replaces ended: the tab starts once, and isn't left with a start that knows only
/// of another, which would refuse for good. So it is by the `y` of a question
/// asked before.
#[test]
fn a_second_restart_once_the_first_ended_the_program_leaves_the_tab_to_start() {
    for asked_before in [false, true] {
        let dir = short_dir();
        let jar = pausing_jar(dir.path(), "program-spawn", "");
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
            let (first, _, _) = hup_tab(&mut app, dir.path());
            let _ends = Ends(vec![first]);
            let point = dir.path().join("program-spawn");
            fifo(&point);
            app.restart_active_tab();
            assert!(restart_asked(&app), "premise: ^a R asks");
            app.handle_key(key('y')).unwrap();
            let holding = reached(&point);
            assert!(!runs(first), "premise: its program has ended");
            assert!(
                tabs(&mut app).active().starting(),
                "premise: not yet landed"
            );
            if asked_before {
                app.restart_active_tab_now();
            } else {
                app.restart_active_tab();
                if restart_asked(&app) {
                    app.handle_key(key('y')).unwrap();
                }
            }
            // A start that hangs is ended only so.
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert!(said.contains("^a x closes it"), "{asked_before}: {said}");
            drop(holding);
            eventually("the tab to have started or not", || {
                app.apply_pane_starts();
                !tabs(&mut app).active().starting()
            });
            eventually("its program to run, or its end to show", || {
                app.drain_pane_output();
                let ended = tabs(&mut app).active().exit_status().is_some();
                starts(dir.path()).len() > 1 || ended
            });
            let all = starts(dir.path());
            let _started = Ends(all.clone());
            let shown = all_shown(&mut app);
            assert_eq!(all.len(), 2, "asked before {asked_before}: {shown}");
            assert!(runs(all[1]), "asked before {asked_before}: {shown}");
            let pid = tabs(&mut app).active().process_id();
            assert_eq!(pid, u32::try_from(all[1]).ok(), "{asked_before}: {shown}");
        });
    }
}

/// #2553: a tab restored while its program runs and its jar can't be reached
/// is left `detached`; once that program and its jar have gone, `^a R`
/// starts it, whether or not spyc has seen the jar go.
fn restored_out_of_reach(seen: bool) {
    let dir = short_dir();
    let never_checks = never_checking(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), never_checks, crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let saved = saved_and_crashed(&mut app);
        super::files_gone::files_gone(&socket);
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert!(tabs(&mut app).active().detached(), "premise: {shown}");
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
        end_it(first);
        eventually("the jar to have gone", || !runs(jar.as_raw_nonzero().get()));
        if seen {
            eventually("the tab to read that its jar has gone", || {
                app.apply_pane_starts();
                app.drain_pane_output();
                tabs(&mut app).mark_exited();
                app.retake_lapsed_tabs();
                let tab = tabs(&mut app).active_info();
                tab.end_words().as_deref() == Some("jar lost")
            });
        }
        starts_one_copy(&mut app, dir.path(), first);
    });
}

#[test]
fn a_tab_restored_out_of_its_jars_reach_starts_once_that_has_gone() {
    restored_out_of_reach(false);
}

#[test]
fn a_tab_restored_out_of_its_jars_reach_starts_once_spyc_has_seen_that_go() {
    restored_out_of_reach(true);
}
