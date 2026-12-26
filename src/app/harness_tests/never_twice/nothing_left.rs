//! Tabs that refused a restart though spyc could know that nothing of them
//! runs (#2532, #2563), and what must go on refusing beside them.

use super::saved::{restored, saved_now};
use super::survivors::{end_it, restart_shows, saved_and_crashed, starts_one_copy};
use super::*;
use crate::pane::jar::start_mark::{Start, left_in};
use crate::state::sessions::SavedProgramState;

/// Have the start that first asks the jar of `key`, a tab's id or a jar's
/// socket, stand until what this returns is dropped, and then stop as one whose
/// worker panicked, having looked for nothing.
fn stands_then_stops(key: &str) -> std::sync::mpsc::Sender<()> {
    let (go, held) = std::sync::mpsc::channel::<()>();
    let stops = Box::new(move || {
        let _ = held.recv();
        panic!("before the look");
    });
    let before = &crate::app::pane_starts::BEFORE_LAUNCH;
    before.lock().unwrap().push((key.to_string(), stops));
    go
}

/// #2532: `^a R` on a live tab, its start slow and then failing before it has
/// told the program to end. That ended by itself meanwhile, as the tab's own
/// connection to the jar said: `^a R` starts the tab.
#[test]
fn a_restart_that_failed_as_its_program_ended_by_itself_starts_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        let go = stands_then_stops(socket.to_str().unwrap());
        app.handle_key(key('y')).unwrap();
        assert!(tabs(&mut app).active().starting(), "premise: it stands");
        end_it(first);
        eventually("its jar to go", || !runs(jar.as_raw_nonzero().get()));
        drop(go);
        lands(&mut app);
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        let state = saved_now(&mut app).program_state;
        starts_one_copy(&mut app, dir.path(), first);
        assert_eq!(state, SavedProgramState::Ended, "what a save says");
    });
}

/// The same start, the program running on in a jar that is killed as the start
/// stands: no exit came, so nothing says that it ended, and nothing starts.
#[test]
fn a_restart_that_failed_as_its_jar_was_killed_starts_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        let go = stands_then_stops(socket.to_str().unwrap());
        app.handle_key(key('y')).unwrap();
        killed(&socket, jar);
        eventually("its jar to go", || !runs(jar.as_raw_nonzero().get()));
        drop(go);
        lands(&mut app);
        let shown = restart_shows(&mut app, dir.path(), 1);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all, vec![first], "a copy beside {first}: {shown}");
    });
}

/// A tab whose program has exited, its jar held at the end of its own: the
/// program, and what holds the jar.
fn exited_beside_its_jar(app: &mut App, dir: &Path) -> (i32, spyc_jar::pause::Gate) {
    let (first, socket, _) = hup_tab(app, dir);
    end_it(first);
    let holding = reached(&dir.join("files-gone"));
    eventually("the tab to read that its program ended", || {
        app.drain_pane_output();
        tabs(app).mark_exited();
        tabs(app).active().exit_status().is_some()
    });
    let process = tabs(app).active().host.jar_facts().process;
    assert!(
        crate::pane::jar::held(Some(&socket), process).is_some(),
        "premise: its jar lingers"
    );
    (first, holding)
}

/// #2532: a tab saved once its program had exited, its jar lingering. The
/// restore's start stops before it looks, and the jar goes: the save said that
/// the program ended, so `^a R` starts the tab.
#[test]
fn a_tab_saved_as_exited_whose_start_failed_beside_its_jar_starts_again() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "files-gone");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, holding) = exited_beside_its_jar(&mut app, dir.path());
        let saved = saved_and_crashed(&mut app);
        assert_eq!(saved.program_state, SavedProgramState::Ended, "premise");
        drop(stands_then_stops(&saved.pane_id));
        let shown = restored(&mut app, dir.path(), &saved, 1);
        assert_eq!(starts(dir.path()), vec![first], "premise: {shown}");
        drop(holding);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// The same on the screen: `^a R` on the exited tab stops before it looks.
#[test]
fn an_exited_tab_whose_restart_failed_beside_its_jar_starts_again() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "files-gone");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, holding) = exited_beside_its_jar(&mut app, dir.path());
        let nowhere = vec![dir.path().join("missing").join("spyc")];
        let place = app.runtime.jar_place.as_mut().unwrap();
        let dirs = std::mem::replace(&mut place.dirs, nowhere);
        app.restart_active_tab();
        assert!(!restart_asked(&app), "premise: its program has ended");
        lands(&mut app);
        app.runtime.jar_place.as_mut().unwrap().dirs = dirs;
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        drop(holding);
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// #2563: `^a R` with no `spyc-jar` to run, and `n` to running without jars:
/// the restart ended the program, so once `spyc-jar` is back `^a R` starts the
/// tab.
#[test]
fn a_restart_with_no_spyc_jar_starts_again_once_it_is_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let missing = dir.path().join("no-such-jar");
        let place = app.runtime.jar_place.as_mut().unwrap();
        let binary = std::mem::replace(&mut place.binary, missing);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        lands(&mut app);
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p)
                if matches!(p.kind, PromptKind::JarlessFallback)),
            "premise: it offers to run without jars"
        );
        app.handle_key(key('n')).unwrap();
        app.runtime.jar_place.as_mut().unwrap().binary = binary;
        starts_one_copy(&mut app, dir.path(), first);
    });
}

/// The starts marked where a program on a PTY of spyc's marks its own.
fn marked() -> Vec<Start> {
    let sessions = crate::state::sessions::sessions_dir().unwrap();
    left_in(&sessions.with_file_name("jar-tokens")).starts
}

/// With jars off, a saved tab restarted since: the program that restart
/// started, which its mark names and no save does.
fn restarted_without_jars(app: &mut App, dir: &Path) -> i32 {
    app.state.active_project_mut().config.pane.jars = false;
    // Its marks go beside this user's sessions, as such a program's do.
    app.runtime.jar_place = None;
    // As one a spyc runs has, so a save with no tab left is still made.
    app.state.session_id = Some(1);
    assert!(app.open_pane_tab_in(&hup_ignoring(dir), dir));
    eventually("its program started", || !starts(dir).is_empty());
    assert!(app.autosave_now());
    let shown = restart_shows(app, dir, 1);
    let all = starts(dir);
    assert_eq!(all.len(), 2, "premise: restarted: {shown}");
    let named: Vec<Option<u32>> = (marked().iter())
        .map(|s| s.program.map(|p| p.pid))
        .collect();
    assert_eq!(named, [u32::try_from(all[1]).ok()], "premise: marked");
    all[1]
}

/// The mark is the last word of a program no save names: a restore refused
/// beside that program leaves it, so the next one, after a crash with no save
/// between, refuses too.
#[test]
fn a_restore_refused_beside_a_marked_program_leaves_its_mark() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let second = restarted_without_jars(&mut app, dir.path());
        let _ends = Ends(starts(dir.path()));
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        for time in ["first", "second"] {
            let saved = saved_session().projects[0].tabs.remove(0);
            let shown = restored(&mut app, dir.path(), &saved, 2);
            let all = starts(dir.path());
            assert!(runs(second), "premise: it runs on");
            if all.len() > 2 {
                drop(Ends(all));
                panic!("the {time} restore started a copy: {shown}");
            }
            std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        }
    });
}

/// #2563: the mark of a restart with jars off goes with its tab: closed before
/// a save listed it, its program ended, the next save takes it.
#[test]
fn a_closed_tabs_mark_with_jars_off_goes_once_its_program_has_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let second = restarted_without_jars(&mut app, dir.path());
        let _ends = Ends(starts(dir.path()));
        // The tab goes, its program running on: the mark is all that names it.
        let closed = app.runtime.project_mut().pane_tabs.take();
        app.save_session();
        assert_eq!(marked().len(), 1, "the last word of what runs");
        app.runtime.project_mut().pane_tabs = closed;
        app.close_active_tab();
        app.handle_key(key('y')).unwrap();
        assert!(app.runtime.project().pane_tabs.is_none(), "premise: closed");
        end_it(second);
        eventually("a save to take the mark", || {
            app.save_session();
            marked().is_empty()
        });
    });
}
