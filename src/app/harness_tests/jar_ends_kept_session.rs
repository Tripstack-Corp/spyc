//! #2501: a quit that ends the last task of a session removes the session's
//! file only where this spyc made it and the task is all it ever had to bring
//! back. With anything of the user's in it, now or at an earlier save, the
//! file stays, without the task, and the last line says it is saved.

use super::*;
use crate::app::state::{Side, VSplit, VsplitMode};
use crate::state::scope_registry::{ScopeClaim, ScopeIntent};
use crate::state::sessions::{Manifest, load_manifests, save_session, session_exists};

const ID: u64 = 4242;

/// What a user, or a restore, did before the task ran.
type Did = fn(&mut App, &Path);

/// `did`, then a task that a quit ends: the session left in the file, and the
/// quit's last line.
fn quit_after(did: Did) -> (Option<Manifest>, String) {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    for sub in ["alpha/below", "beta"] {
        std::fs::create_dir_all(dir.path().join(sub)).unwrap();
    }
    std::fs::write(dir.path().join("alpha/file.txt"), "").unwrap();
    crate::state::with_state_root(&dir.path().join("state"), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.active_project_mut().start_dir = dir.path().join("alpha");
        app.state.col_mut(Side::Left).listing.dir = dir.path().join("alpha");
        app.state.session_id = Some(ID);
        app.state.session_name = Some("DRAWN".into());
        did(&mut app, dir.path());
        start(&mut app, dir.path(), End::Lost);
        app.save_session();
        assert!(session_exists(ID), "premise: saved before the teardown");
        app.end_tasks_at_quit();
        let left = load_manifests().into_iter().find(|m| m.id == ID);
        assert_eq!(left.is_some(), session_exists(ID), "a file that isn't read");
        (left, app.exit_summary.clone().unwrap_or_default())
    })
}

fn claim() -> ScopeClaim {
    ScopeClaim {
        id: 1,
        owner: "someone".into(),
        owner_label: "claude".into(),
        paths: vec!["src/*.rs".into()],
        intent: ScopeIntent::Editing,
        pr: None,
        note: None,
        claimed_at_secs: 0,
    }
}

/// A saved session with no tab and nothing else of the user's, in `dir`.
fn bare(id: u64, dir: &Path) -> Manifest {
    let saved = Manifest::one_project(id, 1, "SAVED", dir.join("alpha"), Vec::new());
    save_session(&saved).unwrap();
    saved
}

/// Each thing that keeps the file, alone.
const KEEPS: &[(&str, Did)] = &[
    ("a name the user gave", |app, _| {
        app.name_session("WORKSHOP".into());
        assert_eq!(app.state.session_name.as_deref(), Some("WORKSHOP"));
    }),
    ("a second project", |app, dir| {
        app.add_test_project(&dir.join("beta"));
    }),
    ("a closed project", |app, dir| {
        let beta = app.add_test_project(&dir.join("beta"));
        app.remove_test_project(beta);
    }),
    ("a scope claim", |app, _| {
        app.state.scope_registry.push(claim());
    }),
    ("a tab kept unopened", |app, dir| {
        let jar = dir.join("gone.sock");
        let deferred = crate::app::state::restore::DeferredTab {
            saved_index: 0,
            tab: crate::state::sessions::elsewhere::tab("cat", dir, "pane-0", &jar),
            reason: "its jar didn't answer".into(),
        };
        (app.state.active_project_mut().deferred_tabs).push(deferred);
    }),
    ("a split", |app, _| {
        app.state.active_project_mut().vsplit = Some(VSplit {
            width_pct: 50,
            mode: VsplitMode::TopOnly,
            focus: Side::Left,
        });
    }),
    ("a saved variable", |app, _| {
        (app.state.active_project_mut().env).set("COLOUR", "blue", true);
    }),
    ("the agent strip chosen", |app, _| {
        app.state.active_project_mut().pane.agent_hud.choice =
            Some(crate::config::AgentHudMode::Full);
    }),
    ("a directory gone to", |app, dir| {
        let below = dir.join("alpha/below");
        app.state.chdir_side(Side::Left, &below).unwrap();
    }),
    ("a home set", |app, dir| {
        app.state.set_project_home(dir.join("beta"));
    }),
    ("a home cleared", |app, _| app.state.clear_project_home()),
    ("a start directory moved", |app, dir| {
        app.state.col_mut(Side::Left).listing.dir = dir.join("beta");
        app.state.move_start_dir(dir.join("beta"));
    }),
    ("a pick", |app, dir| {
        (app.state.cur_mut().picks).insert(&dir.join("alpha/file.txt"));
    }),
    ("a filter", |app, _| {
        app.state.cur_mut().temp_filter = Some("*.txt".into());
    }),
    ("a pick an earlier save had", |app, dir| {
        let file = dir.join("alpha/file.txt");
        app.state.cur_mut().picks.insert(&file);
        assert!(app.autosave_now());
        app.state.cur_mut().picks.toggle(&file);
    }),
    ("a session restored", |app, dir| {
        let saved = bare(ID, dir);
        app.state.session_id = Some(1);
        app.restore_session(&saved);
        assert_eq!(app.state.session_id, Some(ID), "premise: adopted");
    }),
    ("another session's tabs taken", |app, dir| {
        let given = bare(7, dir);
        app.take_tabs("SAVED", &given);
    }),
    ("a session jar of its own", |app, dir| {
        let jar = crate::pane::jar::session::OwnJar::named("DRAWN", dir.join("DRAWN.sock"));
        app.set_own_jar(Some(jar), crate::config::ColorMode::default());
    }),
];

/// #2501's fix removed the file whenever no tab, split, claim, variable or
/// closed project was left in it: a named session of several projects went,
/// and one `spyc -r` had brought back, its last line saying that what it had
/// to restore had ended.
#[test]
fn a_quit_keeps_a_session_with_anything_of_the_users_in_it() {
    let mut lost = Vec::new();
    for (what, did) in KEEPS {
        let (left, said) = quit_after(*did);
        let Some(left) = left else {
            lost.push(format!("{what}: the file is gone, and spyc says {said:?}"));
            continue;
        };
        assert_eq!(left.tasks, [], "{what}: the ended task is still listed");
        if !said.starts_with("session saved") || !said.contains("restore with spyc -r") {
            lost.push(format!("{what}: kept, and spyc says {said:?}"));
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

/// A quit whose save fails says so, with the cause, and keeps the older file:
/// the saves may work again by the time its task has ended.
#[test]
fn a_quit_whose_save_fails_says_so_and_keeps_the_older_file() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(&dir.path().join("state"), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.session_id = Some(ID);
        start(&mut app, dir.path(), End::Lost);
        assert!(app.autosave_now(), "premise: saved while the task ran");
        let file = crate::state::sessions::sessions_dir().unwrap();
        let file = file.join(format!("{ID}.json"));
        let older = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).expect("a folder where the file goes fails the save");
        app.save_session();
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, older).unwrap();
        app.end_tasks_at_quit();
        let said = app.exit_summary.clone().unwrap_or_default();
        assert!(
            said.starts_with("session NOT saved (") && said.contains("Is a directory"),
            "the failure isn't said: {said:?}"
        );
        assert!(session_exists(ID), "the older file went: {said:?}");
    });
}

/// The one session a quit removes: this spyc's own, that never had more than
/// the task.
#[test]
fn a_quit_removes_a_session_that_only_ever_had_the_task_it_ended() {
    let (left, said) = quit_after(|_, _| {});
    assert!(left.is_none(), "an empty session stays in the list: {said}");
    assert_eq!(said, "no session saved — what it had to restore has ended");
}

/// #2619: a background task that ended by itself leaves the session empty, as
/// spyc itself then saves it. Neither the save made while the task ran nor the
/// one after it costs the oldest of a full list.
#[test]
fn a_task_that_ended_by_itself_leaves_every_older_session_in_the_list() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let start = std::fs::canonicalize(tmp.path()).unwrap();
        let older: Vec<u64> = (1..).take(crate::state::sessions::MAX_SESSIONS).collect();
        for id in &older {
            let tab = crate::state::sessions::elsewhere::plain_tab("cat", &start);
            let saved = Manifest::one_project(*id, 1, "SAVED", &start, vec![tab]);
            save_session(&saved).unwrap();
        }
        let mut app = App::test_app(start.clone());
        app.state.session_id = Some(ID);
        app.state.session_name = Some(crate::state::session_names::generate());
        // As `App::new` starts one: at home where it was started.
        app.state.active_project_mut().home = Some(start.clone());
        let mut running = app.build_manifest();
        running.tasks.push(crate::state::sessions::SavedTask {
            title: "x".into(),
            cmd_display: "x".into(),
            jar_socket: start.join("x.sock"),
        });
        save_session(&running).unwrap();
        let gone = |older: &[u64]| -> Vec<u64> {
            let there = |id: &u64| session_exists(*id);
            older.iter().copied().filter(|id| !there(id)).collect()
        };
        assert_eq!(gone(&older), [] as [u64; 0], "gone while the task ran");

        // The task over, the autosave leaves the session empty.
        assert!(app.autosave_now());
        let own = load_manifests().into_iter().find(|m| m.id == ID);
        assert_eq!(own.map(|m| m.tasks), Some(vec![]), "premise: saved empty");
        assert_eq!(gone(&older), [] as [u64; 0], "gone once it had ended");
        // Another spyc's save, of a session already in the list.
        let tab = crate::state::sessions::elsewhere::plain_tab("cat", &start);
        save_session(&Manifest::one_project(1, 1, "SAVED", &start, vec![tab])).unwrap();
        assert_eq!(gone(&older), [] as [u64; 0], "gone at another save");
        assert!(!session_exists(ID), "the empty one makes way");
    });
}

/// `did`, then a task that ends by itself before the quit: the session left in
/// the file, and the quit's last line.
fn quit_after_a_task_ended_by_itself(did: Did) -> (Option<Manifest>, String) {
    let dir = short_dir();
    for sub in ["alpha/below", "beta"] {
        std::fs::create_dir_all(dir.path().join(sub)).unwrap();
    }
    std::fs::write(dir.path().join("alpha/file.txt"), "").unwrap();
    crate::state::with_state_root(&dir.path().join("state"), || {
        let alpha = dir.path().join("alpha");
        let mut app = App::test_app(alpha.clone());
        app.state.session_id = Some(ID);
        app.state.session_name = Some(crate::state::session_names::generate());
        // As `App::new` starts one: at home where it was started.
        app.state.active_project_mut().home = Some(alpha);
        did(&mut app, dir.path());
        let mut running = app.build_manifest();
        running.tasks.push(crate::state::sessions::SavedTask {
            title: "x".into(),
            cmd_display: "x".into(),
            jar_socket: dir.path().join("x.sock"),
        });
        save_session(&running).unwrap();
        app.save_session();
        let left = load_manifests().into_iter().find(|m| m.id == ID);
        assert_eq!(left.is_some(), session_exists(ID), "a file that isn't read");
        (left, app.exit_summary.clone().unwrap_or_default())
    })
}

/// #2619: a task that ended by itself before the quit was all its session had:
/// the quit leaves none, as when it ends the task itself. One with anything of
/// the user's in it stays.
#[test]
fn a_quit_after_its_only_task_ended_by_itself_leaves_no_session() {
    let (left, said) = quit_after_a_task_ended_by_itself(|_, _| {});
    assert!(left.is_none(), "an empty session stays in the list: {said}");
    assert_eq!(said, "no session saved — what it had to restore has ended");
    for (what, did) in KEEPS {
        let (left, said) = quit_after_a_task_ended_by_itself(*did);
        assert!(left.is_some(), "{what}: the file is gone: {said:?}");
        assert!(said.starts_with("session saved"), "{what}: {said:?}");
    }
}

/// A quit saves before it ends its tasks, so its save still lists one that
/// runs: a program that isn't seen to end is then found by a restore.
#[test]
fn a_quits_save_keeps_a_task_that_still_runs() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(&dir.path().join("state"), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.session_id = Some(ID);
        app.state.session_name = Some(crate::state::session_names::generate());
        // As `App::new` starts one, so the task is all the session has.
        app.state.active_project_mut().home = Some(app.state.active_project().start_dir.clone());
        start(&mut app, dir.path(), End::Lost);
        assert!(app.autosave_now(), "premise: saved while the task ran");
        assert!(!app.state.keeps_session, "premise: nothing else in it");
        app.save_session();
        let left = load_manifests().into_iter().find(|m| m.id == ID);
        assert_eq!(left.map(|m| m.tasks.len()), Some(1), "the task isn't saved");
        app.end_tasks_at_quit();
        assert!(!session_exists(ID), "the ended task was all it had");
    });
}
