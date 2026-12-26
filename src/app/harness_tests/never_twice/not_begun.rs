//! A tab saved before its start had begun anything (#2563): what the save says,
//! who may go by it, and that it is off the record before anything starts.

use super::saved::saved_now;
use super::*;
use crate::app::pane_tabs::TabSlot;
use crate::state::sessions::{Manifest, SavedProgramState, SavedTab, load_manifests, save_session};

/// The restored tab `id` of a program that had ended, as its save has it.
fn ended_tab(id: &str, dir: &Path) -> SavedTab {
    serde_json::from_value(serde_json::json!({
        "command": marking(dir), "label": "marking", "cwd": dir, "pane_id": id,
        "program_state": "ended",
    }))
    .expect("a saved tab")
}

/// Run `then` as the next start of the tab `id` is about to go to its jar.
fn as_it_starts(id: &str, then: impl FnOnce() + Send + 'static) {
    let before = &crate::app::pane_starts::BEFORE_LAUNCH;
    before
        .lock()
        .unwrap()
        .push((id.to_string(), Box::new(then)));
}

/// `app` with the tab `id`, its start standing before it goes to its jar until
/// what this returns is dropped, and then stopping.
fn waiting(app: &mut App, id: &str, dir: &Path) -> std::sync::mpsc::Sender<()> {
    let (go, held) = std::sync::mpsc::channel::<()>();
    as_it_starts(id, move || {
        let _ = held.recv();
        panic!("before its jar");
    });
    let tab = ended_tab(id, dir);
    assert!(app.spawn_pane_tab(&tab.command, dir, TabSlot::Append, None, Some(&tab), None));
    assert!(tabs(app).active().starting(), "premise: it stands");
    go
}

/// The one session saved, its spyc gone.
fn left_saved() -> Manifest {
    let mut saved = load_manifests().remove(0);
    super::super::left_by_a_gone_spyc(&mut saved);
    save_session(&saved).unwrap();
    load_manifests().remove(0)
}

/// What the file of session `id` says of its tabs: the pid of its spyc, and
/// whether a tab says that nothing had begun.
fn on_disk(id: u64) -> (Option<u64>, bool) {
    let path = crate::state::sessions::sessions_dir()
        .unwrap()
        .join(format!("{id}.json"));
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut tabs =
        (json["projects"].as_array().unwrap().iter()).flat_map(|p| p["tabs"].as_array().unwrap());
    (json["pid"].as_u64(), tabs.any(|t| t["not_begun"] == true))
}

/// The save says so, a restore starts the tab, once, and by the time it starts
/// the record says so of no tab but where the restoring spyc has saved it since,
/// its own start not begun.
#[test]
fn a_restore_starts_a_tab_whose_start_had_begun_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let go = waiting(&mut app, "waits-once", dir.path());
        app.save_session();
        let saved = left_saved();
        let tab = &saved.projects[0].tabs[0];
        assert_eq!(tab.program_state, SavedProgramState::Starting);
        assert_eq!(on_disk(saved.id), (saved.pid.map(u64::from), true));
        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (said, saw) = std::sync::mpsc::channel();
        let (id, own) = (saved.id, u64::from(std::process::id()));
        let root = dir.path().to_path_buf();
        as_it_starts("waits-once", move || {
            let _ = said.send(crate::state::with_state_root(&root, || on_disk(id)));
        });
        next.restore_session(&saved);
        assert_eq!(on_disk(id).0, Some(own), "saved at once");
        eventually("the restored tab's program started", || {
            next.apply_pane_starts();
            !starts(dir.path()).is_empty()
        });
        let _ends = Ends(starts(dir.path()));
        let (pid, says) = saw.recv().unwrap();
        assert!(
            !says || pid == Some(own),
            "the record it was read from still says so"
        );
        lands(&mut next);
        assert_eq!(
            saved_now(&mut next).program_state,
            SavedProgramState::Running
        );
        drop(go);
        lands(&mut app);
        assert_eq!(starts(dir.path()).len(), 1);
    });
}

/// A session restored in part keeps its record, which says so no more: the next
/// restore of it starts nothing beside this one's program.
#[test]
fn a_session_restored_in_part_says_so_no_more() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let go = waiting(&mut app, "waits-in-part", dir.path());
        app.save_session();
        let mut saved = left_saved();
        let mut away = saved.projects[0].clone();
        away.id = crate::project_id::ProjectId::new();
        let gone = dir.path().join("away");
        (away.home, away.start_dir, away.left_cwd) = (Some(gone.clone()), gone.clone(), Some(gone));
        away.tabs.clear();
        saved.projects.push(away);
        save_session(&saved).unwrap();
        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.state.session_id = Some(saved.id + 1);
        let (said, saw) = std::sync::mpsc::channel();
        let (id, root) = (saved.id, dir.path().to_path_buf());
        as_it_starts("waits-in-part", move || {
            let _ = said.send(crate::state::with_state_root(&root, || on_disk(id)));
        });
        next.restore_session(&saved);
        assert_ne!(
            next.state.session_id,
            Some(saved.id),
            "premise: a part of it"
        );
        eventually("the restored tab's program started", || {
            next.apply_pane_starts();
            !starts(dir.path()).is_empty()
        });
        let _ends = Ends(starts(dir.path()));
        assert!(!saw.recv().unwrap().1, "as the tab started");
        assert!(!on_disk(saved.id).1, "once it was restored");
        drop(go);
        lands(&mut app);
        lands(&mut next);
    });
}

/// A project closed, and a session handed over, say so of no tab: the start of
/// the one goes on once it has closed, and the other's next spyc knows nothing
/// of it. Nor does a tab whose save says so be restarted without its next start
/// knowing.
#[test]
fn a_closed_project_and_a_handover_say_so_of_no_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let go = waiting(&mut app, "waits-handed", dir.path());
        assert!(app.build_manifest().says_not_begun(), "premise");
        let project = app.state.active;
        let closed = app.closed_snapshot(project).project;
        assert!(!closed.tabs[0].not_begun, "a closed project's");
        let _ = app.save_released(crate::handover_fault::Point::DetachSaved);
        assert!(
            !load_manifests()[0].projects[0].tabs[0].not_begun,
            "a handover's"
        );
        let (forget, _) = app.forget_in(TabSlot::Replace(0), "next");
        assert!(forget.saved_not_begun(), "its next start");
        drop(go);
        lands(&mut app);
        assert!(
            !app.build_manifest().says_not_begun(),
            "a start that failed"
        );
    });
}
