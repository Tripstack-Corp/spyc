//! `spyc -r` of an old save of a tab a later session started again (#2571).
//! The later session's save took the start's mark, so the old one alone says
//! nothing of the program that runs now.

use super::saved::restored;
use super::survivors::{end_it, outlived_its_spyc_and_jar, restart_shows};
use super::*;
use crate::state::sessions::{Manifest, SavedTab};

/// `jar_app`, its tokens where a restore reads the marks: beside the sessions.
fn app_marking(dir: &Path) -> App {
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let sessions = crate::state::sessions::sessions_dir().unwrap();
    app.runtime.jar_place.as_mut().unwrap().tokens = sessions.with_file_name("jar-tokens");
    app
}

/// Save `app`'s session as `id`, one of `tab` alone where one is given, as
/// spyc's own save does: a mark it says as much as goes. The spyc it was saved
/// by will have gone, and this process, which hasn't, isn't named.
fn save_as(app: &mut App, id: u64, tab: Option<&SavedTab>) -> Manifest {
    let mut session = app.build_manifest();
    session.pid = None;
    session.id = id;
    session.epoch_secs = id;
    if let Some(tab) = tab {
        session.projects[0].tabs = vec![tab.clone()];
    }
    crate::state::sessions::save_session(&session).unwrap();
    if tab.is_none() {
        app.listed_in_a_save(&session);
    }
    session
}

/// The one tab of the session saved as `id`, as `spyc -r` reads it.
fn tab_of(id: u64) -> SavedTab {
    let mut sessions = crate::state::sessions::load_manifests();
    let at = sessions.iter().position(|s| s.id == id).expect("saved");
    sessions[at].projects[0].tabs.remove(0)
}

/// Spyc crashes and its tab's jar dies, the program running on.
fn crashed_with_its_jar(app: &mut App, program: i32) {
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    crash_away(app, &socket);
    killed(&socket, rustix::process::Pid::from_raw(jar).unwrap());
    eventually("the jar to have gone", || {
        !runs(jar) && crate::pane::jar::held(Some(&socket), None).is_none()
    });
    assert!(runs(program), "premise: the program outlived its jar");
}

/// The old save's program and jar have gone; a later session restored the tab,
/// saved it, and crashed with its jar, the program it started running on. The
/// old save restored starts nothing beside that program, and once it has
/// ended `^a R` starts the tab.
#[test]
fn an_old_save_starts_nothing_beside_the_program_a_later_session_started() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let program = hup_ignoring(dir.path());
        let (first, old) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        end_it(first);
        save_as(&mut app, 7, Some(&old));
        let shown = restored(&mut app, dir.path(), &old, 1);
        let _second = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()).len(), 2, "premise: it started: {shown}");
        let second = starts(dir.path())[1];
        lands(&mut app);
        let later = save_as(&mut app, 8, None);
        let named = later.projects[0].tabs[0].jar_program.map(|p| p.pid);
        assert_eq!(named, u32::try_from(second).ok(), "premise: it is saved");
        crashed_with_its_jar(&mut app, second);

        let shown = restored(&mut app, dir.path(), &tab_of(7), 2);
        let _started = Ends(starts(dir.path()));
        let copies = starts(dir.path()).len();
        assert_eq!(copies, 2, "started beside {second}: {shown}");
        assert!(tabs(&mut app).active().detached(), "{shown}");
        end_it(second);
        let shown = restart_shows(&mut app, dir.path(), 2);
        let _third = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()).len(), 3, "once it had ended: {shown}");
    });
}

/// The same with that session's jar alive too: the old save takes it back.
#[test]
fn an_old_save_takes_back_the_jar_a_later_session_started() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let program = hup_ignoring(dir.path());
        let (first, old) = outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        end_it(first);
        save_as(&mut app, 7, Some(&old));
        restored(&mut app, dir.path(), &old, 1);
        let _second = Ends(starts(dir.path()));
        lands(&mut app);
        save_as(&mut app, 8, None);
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        crash_away(&mut app, &socket);

        let shown = restored(&mut app, dir.path(), &tab_of(7), 2);
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{shown}");
        let runs_now = tabs(&mut app).active().process_id();
        assert_eq!(runs_now, u32::try_from(all[1]).ok(), "{shown}");
    });
}

/// #2540: two sessions name one tab, as after a restore of part of a session
/// that kept the tab, its jar silent, for later: the session it came from and
/// the restoring spyc's own, the copy. Another spyc takes the tab from the
/// first, restarts it, which gives it a new id and a new jar, saves and
/// crashes. The copy restored later takes back the program that runs, and
/// starts none beside it.
#[test]
fn a_copy_restored_after_its_tab_was_restarted_elsewhere_starts_no_second() {
    copy_restored_after(1);
}

/// The same, restarted twice there with a save between: the last one's program
/// is the one that runs.
#[test]
fn a_copy_restored_after_its_tab_was_restarted_twice_starts_no_second() {
    copy_restored_after(2);
}

fn copy_restored_after(restarts: usize) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let (_, socket) = marked_tab(&mut app, dir.path());
        lands(&mut app);
        let saved = saved_in_two(&mut app);
        crash_away(&mut app, &socket);

        // Another spyc takes the tab, restarts it, saves and crashes.
        let shown = restored(&mut app, dir.path(), &tab_of(8), 1);
        lands(&mut app);
        assert_eq!(starts(dir.path()).len(), 1, "premise: taken back: {shown}");
        let mut again = saved.clone();
        for before in 1..=restarts {
            let shown = restart_shows(&mut app, dir.path(), before);
            let all = starts(dir.path()).len();
            assert_eq!(all, before + 1, "premise: restarted: {shown}");
            lands(&mut app);
            let was = std::mem::replace(
                &mut again,
                save_as(&mut app, 8, None).projects[0].tabs[0].clone(),
            );
            assert_ne!(again.pane_id, was.pane_id, "premise: its id is new");
            // A second save of the same, as spyc makes: the copy still names it.
            save_as(&mut app, 8, None);
        }
        let _started = Ends(starts(dir.path()));
        let last = starts(dir.path())[restarts];
        crash_away(&mut app, &again.jar_socket.unwrap());

        let shown = restored(&mut app, dir.path(), &tab_of(7), restarts + 1);
        lands(&mut app);
        let all = starts(dir.path());
        let _all = Ends(all.clone());
        assert!(runs(last), "premise: it runs on");
        assert_eq!(
            all.len(),
            restarts + 1,
            "a copy started beside {last}: {shown}"
        );
        let runs_now = tabs(&mut app).active().process_id();
        assert_eq!(runs_now, u32::try_from(last).ok(), "{shown}");
    });
}

/// A tab saved as session 8, and kept in session 7, the copy, its jar silent.
fn saved_in_two(app: &mut App) -> SavedTab {
    let saved = save_as(app, 8, None).projects[0].tabs[0].clone();
    let kept = SavedTab {
        unopened: true,
        ..saved.clone()
    };
    save_as(app, 7, Some(&kept));
    saved
}

/// The copy, session 7, restored once the last of `count` starts was saved in
/// session 8 and its spyc crashed: that program comes back, and no other starts.
fn copy_takes_back_the_last(app: &mut App, dir: &Path, count: usize) {
    save_as(app, 8, None);
    let last = starts(dir)[count - 1];
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    crash_away(app, &socket);
    let shown = restored(app, dir, &tab_of(7), count);
    lands(app);
    let all = starts(dir);
    let _all = Ends(all.clone());
    assert!(runs(last), "premise: it runs on");
    assert_eq!(all.len(), count, "a copy started beside {last}: {shown}");
    let runs_now = tabs(app).active().process_id();
    assert_eq!(runs_now, u32::try_from(last).ok(), "{shown}");
}

/// #2540: the restarted tab's spyc crashes with its jar, and the next one's
/// restore leaves the tab `[detached]` beside its program. Restarted there once
/// that has ended, it is still known by the id the copy has.
#[test]
fn a_copy_finds_a_tab_restarted_from_a_stand_in() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        let program = hup_ignoring(dir.path());
        assert!(app.open_pane_tab_in(&program, dir.path()));
        eventually("it started", || !starts(dir.path()).is_empty());
        lands(&mut app);
        saved_in_two(&mut app);
        end_it(starts(dir.path())[0]);
        let shown = restart_shows(&mut app, dir.path(), 1);
        let _second = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()).len(), 2, "premise: restarted: {shown}");
        lands(&mut app);
        save_as(&mut app, 8, None);
        let second = starts(dir.path())[1];
        crashed_with_its_jar(&mut app, second);

        let shown = restored(&mut app, dir.path(), &tab_of(8), 2);
        assert!(tabs(&mut app).active().detached(), "premise: {shown}");
        save_as(&mut app, 8, None);
        end_it(second);
        let shown = restart_shows(&mut app, dir.path(), 2);
        let _third = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()).len(), 3, "premise: restarted: {shown}");
        lands(&mut app);
        copy_takes_back_the_last(&mut app, dir.path(), 3);
    });
}

/// #2540: a restart that fails leaves no mark, and a save is made before the
/// next one starts the tab: it is still known by the id the copy has.
#[test]
fn a_copy_finds_a_tab_whose_first_restart_failed() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = app_marking(dir.path());
        marked_tab(&mut app, dir.path());
        lands(&mut app);
        saved_in_two(&mut app);
        super::unsaved::restart_fails(&mut app, dir.path());
        save_as(&mut app, 8, None);
        let shown = restart_shows(&mut app, dir.path(), 1);
        let _second = Ends(starts(dir.path()));
        assert_eq!(starts(dir.path()).len(), 2, "premise: restarted: {shown}");
        lands(&mut app);
        copy_takes_back_the_last(&mut app, dir.path(), 2);
    });
}
