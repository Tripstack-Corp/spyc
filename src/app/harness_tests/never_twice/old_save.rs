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
