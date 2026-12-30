//! A tab or a project that leaves this spyc alive takes its remote program
//! along, running: each way out, by the code every such way goes through.
//! `tests/remote_host/moved_tab.rs` has `:detach tab` by the real binaries.

use super::*;
use crate::handover_fault::Point;
use crate::pane::jar::remote::Why;

/// An `ssh` that holds the first start sent through it, before it goes, until
/// `go` is there. The path of it, of what says that it holds, and of `go`.
fn holding_the_first_start(scene: &Scene) -> (PathBuf, PathBuf, PathBuf) {
    let dir = scene.dir.path();
    let (path, began, go) = (dir.join("holding"), dir.join("held"), dir.join("go"));
    let ssh = scene.ssh.client().program;
    let body = crate::test_programs::ssh_holding_a_start(&began, &go, &ssh);
    crate::fork_lock::write_program(&path, body).expect("write the holding ssh");
    (path, began, go)
}

/// The next spyc restores `manifest` and has the one program there is.
fn goes_on(scene: &Scene, manifest: &Manifest, first: i32) {
    let mut next = scene.app();
    next.restore_session(manifest);
    lands_jarred(&mut next);
    assert_eq!(scene.start(1), first, "not the program that ran");
    assert!(alive(first));
    type_into(&mut next, b"here\r");
    shows(&mut next, "here");
    scene.close(&mut next);
}

/// `:detach tab` lets a remote tab go, its program running on, and the
/// session it moves to takes it.
#[test]
fn a_remote_tab_moved_out_runs_on() {
    let Some(scene) = Scene::new("rt-mvtab").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let info = tabs(&mut app).active_info();
        let (id, owner) = (info.id.clone(), info.claim_owner.clone());
        let manifest = app
            .moved_tab_manifest(&id, &owner, "MOVED")
            .expect("the tab's session");
        app.let_tab_go(&id, owner, "MOVED");
        app.see_closes_out("test");
        assert!(alive(first), "moving the tab out ended its program");
        goes_on(scene, &manifest, first);
    });
}

/// `:detach project` does the same for each remote tab of the project.
#[test]
fn a_remote_tab_of_a_project_moved_out_runs_on() {
    let Some(scene) = Scene::new("rt-mvproject").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let id = app.state.active;
        let there = scene.dir.path().join("another-project");
        std::fs::create_dir_all(&there).expect("another project");
        let places = crate::config::ConfigPlaces::here();
        app.add_project(crate::app::state::folder::NewProject::read(
            &there, &there, &places,
        ));
        let manifest = app.moved_manifest(id, "MOVED");
        app.let_project_go(id, "MOVED");
        app.see_closes_out("test");
        assert!(alive(first), "moving the project out ended its program");
        goes_on(scene, &manifest, first);
    });
}

/// `^d`, `:upgrade` and another spyc's `:attach` each let every jar go by
/// `release_jars`: a remote program runs on, and is the next spyc's.
#[test]
fn a_remote_tab_handed_over_runs_on() {
    let Some(scene) = Scene::new("rt-over").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        for (saved, released) in [
            (Point::DetachSaved, Point::DetachReleased),
            (Point::UpgradeSaved, Point::UpgradeReleased),
            (Point::ReleaseSaved, Point::ReleaseReleased),
        ] {
            let done = app.save_released(saved).expect("saved");
            let mut manifest = app.build_manifest();
            manifest.pid = None;
            manifest.process_started = None;
            app.release_jars(done, released);
            app.see_closes_out("test");
            drop(app);
            assert!(alive(first), "{released:?} ended its program");
            app = scene.app();
            app.restore_session(&manifest);
            lands_jarred(&mut app);
            assert_eq!(scene.start(1), first, "{released:?}");
        }
        scene.close(&mut app);
    });
}

/// A terminal that closes ends spyc as a crash does: a remote program runs
/// on, and `spyc -r` takes it back.
#[test]
fn a_remote_tab_of_a_closed_terminal_runs_on() {
    let Some(scene) = Scene::new("rt-hangup") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
            "gone"
        ))));
        drop(app);
        assert!(alive(first), "the closed terminal ended its program");
        goes_on(scene, &manifest, first);
    });
}

/// `spyc -r` with no thread to be had for the tab's take-back: the tab still
/// names the program on its host, which the next restore takes back.
#[test]
fn a_take_back_with_no_thread_keeps_its_program() {
    let Some(scene) = Scene::new("rt-thread") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        app.end_loop(&Err(crate::app::proc::lost_on_write(anyhow::anyhow!(
            "gone"
        ))));
        drop(app);
        let mut next = scene.app();
        // Its stand-in has the three it needs; the worker gets none.
        crate::threads::with_threads(3, || next.restore_session(&manifest));
        land(&mut next);
        eventually("the tab to say why", || {
            shown(&mut next).contains("no thread could be started")
        });
        let said = shown(&mut next);
        assert!(said.contains("may still run on rt-thread"), "{said}");
        let (after, tab) = saved(&mut next);
        assert_eq!(tab.program_state, SavedProgramState::Running);
        drop(next);
        goes_on(scene, &after, first);
    });
}

/// A start still on its way as spyc hands its tabs over: once let go it may
/// not run anything the next spyc doesn't know of.
fn handed_over_with_a_start_held(name: &'static str, sent_first: bool) {
    let Some(scene) = Scene::new(name).map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let (ssh, held, go) = holding_the_first_start(scene);
        scene.note_way(Some(ssh), &[]);
        let mut app = scene.app_as_noted();
        app.dispatch_command(&format!("tab @{name} {}", scene.noting()));
        eventually("the start to be held", || held.exists());
        let (mut manifest, _) = saved(&mut app);
        manifest.pid = None;
        manifest.process_started = None;
        let done = app.save_released(Point::DetachSaved).expect("saved");
        app.release_jars(done, Point::DetachReleased);
        let let_go = || crate::fork_lock::write_file(&go, b"").expect("let the start go");
        if sent_first {
            let_go();
        }
        let mut next = scene.app_as_noted();
        next.restore_session(&manifest);
        lands_jarred(&mut next);
        let_go();
        // The first spyc's own start has come to its end.
        eventually("the first spyc's start to end", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        assert!(!tabs(&mut app).active().jarred(), "both spycs have a tab");
        scene.start(1);
        scene.close(&mut next);
        std::mem::forget(app);
    });
}

#[test]
fn a_start_held_as_spyc_hands_over_runs_once() {
    handed_over_with_a_start_held("rt-over-held", false);
}

#[test]
fn a_start_sent_as_spyc_hands_over_runs_once() {
    handed_over_with_a_start_held("rt-over-sent", true);
}

/// A start that has just taken its jar as spyc hands over, not yet the tab's
/// pane: its connection ends with the others, so the next spyc has the jar.
#[test]
fn a_start_that_has_just_taken_its_jar_is_let_go() {
    let Some(scene) = Scene::new("rt-over-made").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        app.dispatch_command(&format!("tab @rt-over-made {}", scene.noting()));
        let first = scene.start(1);
        eventually("its pane, for the loop to take in", || {
            app.runtime.pane_starts.wait(Duration::from_millis(50))
        });
        assert!(tabs(&mut app).active().starting(), "premise: not taken in");
        let done = app.save_released(Point::DetachSaved).expect("saved");
        let mut manifest = app.build_manifest();
        manifest.pid = None;
        manifest.process_started = None;
        app.release_jars(done, Point::DetachReleased);
        let mut next = scene.app();
        next.restore_session(&manifest);
        lands_jarred(&mut next);
        assert_eq!(scene.start(1), first);
        app.apply_pane_starts();
        app.see_closes_out("test");
        assert!(alive(first), "the first spyc ended it as it took it in");
        scene.close(&mut next);
        std::mem::forget(app);
    });
}

/// A tab that waits for its host as its session is handed over holds up
/// neither `:detach tab` nor `:detach project`: the next spyc waits for it.
#[test]
fn a_remote_tab_still_waiting_for_its_host_holds_up_no_move() {
    let Some(scene) = Scene::new("rt-mvwait").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);

        let mut app = scene.app();
        scene.unreachable();
        app.restore_session(&manifest);
        eventually("the tab to say it waits for its host", || {
            shown(&mut app).contains("can't be reached")
        });
        assert_eq!(app.what_cant_move(app.state.active), None);
        assert_eq!(app.tab_to_move(""), Some(0), "{:?}", app.flash_text());
        let info = tabs(&mut app).active_info();
        let (id, owner) = (info.id.clone(), info.claim_owner.clone());
        let manifest = app
            .moved_tab_manifest(&id, &owner, "MOVED")
            .expect("the tab's session");
        app.let_tab_go(&id, owner, "MOVED");
        app.see_closes_out("test");
        assert!(alive(first));
        goes_on(scene, &manifest, first);
    });
}

/// A start named after the save a restore goes by, and after that restore
/// first looked, is found before another is sent: a spyc that handed the tab
/// over sent it as it left.
#[test]
fn a_start_named_since_the_restore_looked_is_found() {
    let Some(scene) = Scene::new("rt-since").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (mut manifest, _) = saved(&mut app);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);
        // As the save and the disk were before that start named its jar.
        let tab = &mut manifest.projects[0].tabs[0];
        let remote = tab.remote.as_mut().expect("a remote tab");
        remote.socket = String::new();
        remote.instance = String::new();
        tab.program_state = SavedProgramState::Starting;
        let marks = scene.dir.path().join("remote-tabs");
        let aside = scene.dir.path().join("marks-to-come");
        std::fs::rename(&marks, &aside).expect("the start's mark");

        let mut app = scene.app();
        scene.unreachable();
        app.restore_session(&manifest);
        eventually("the tab to have looked, and to wait for its host", || {
            shown(&mut app).contains("Its program starts there once it can be")
        });
        std::fs::rename(&aside, &marks).expect("the mark put back");
        scene.note_way(None, &[]);
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), first);
        scene.close(&mut app);
    });
}

/// A program that ended after its tab was handed over isn't started again:
/// the tab says that it ended.
#[test]
fn a_handed_over_program_that_ended_isnt_started_again() {
    let Some(scene) = Scene::new("rt-over-end").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (mut manifest, _) = saved(&mut app);
        manifest.pid = None;
        manifest.process_started = None;
        // The first spyc ends it after its save.
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(!alive(first));

        let mut next = scene.app();
        next.restore_session(&manifest);
        land(&mut next);
        eventually("the tab to say its program ended", || {
            shown(&mut next).contains("ended before this spyc took")
        });
        assert!(!tabs(&mut next).active().jarred());
        assert_eq!(scene.starts().len(), 1);
    });
}

/// A copy of a session keeps nothing of the original's jar: closing its tab
/// or restarting it leaves the original's program alone.
#[test]
fn a_copys_remote_tab_names_no_jar_of_the_originals() {
    let Some(scene) = Scene::new("rt-copied") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (_, tab) = saved(&mut app);
        let mut copy = scene.app();
        assert!(copy.restore_far_tab(&tab, Some("another-spyc"), Why::Restored));
        let (_, held) = saved(&mut copy);
        let remote = held.remote.expect("a remote tab");
        assert_eq!(
            (remote.host.as_str(), remote.socket.as_str()),
            ("rt-copied", "")
        );
        assert!(!tabs(&mut copy).active().starting(), "a copy started it");
        copy.close_active_tab_now();
        copy.see_closes_out("test");
        assert!(alive(first), "closing the copy's tab ended the original's");
        assert_eq!(scene.start(1), first);
        scene.close(&mut app);
    });
}

/// `:start-held` in a copy starts a remote tab on its own host, which the
/// question names, and counts it as started.
#[test]
fn start_held_starts_a_copys_remote_tab_on_its_host() {
    let Some(scene) = Scene::new("rt-held") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (_, tab) = saved(&mut app);
        let mut copy = scene.app();
        assert!(copy.restore_far_tab(&tab, Some("another-spyc"), Why::Restored));
        let _ = copy.dispatch_command("start-held");
        let mut rows = Vec::new();
        if let Mode::Prompting(p) = &copy.state.mode
            && let PromptKind::StartHeld { tabs, .. } = &p.kind
        {
            rows.extend(tabs.iter().map(|t| t.row.clone()));
        }
        copy.note_frame_drawn(copy.runtime.inputs_handled);
        copy.runtime.inputs_handled += 1;
        copy.handle_key(key('y')).expect("answer y");
        let said = copy.flash_text().unwrap_or_default().to_owned();
        lands_jarred(&mut copy);
        let second = scene.start(2);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("may still run on rt-held"), "{rows:?}");
        assert_eq!(said, "start-held: starting 1 held tab");
        assert!(alive(first) && alive(second), "the original was ended");
        copy.close_active_tab_now();
        copy.see_closes_out("test");
        scene.close(&mut app);
    });
}

/// A handed-over tab whose program ran and has gone, nothing left that names
/// it, isn't started: a handover starts nothing.
#[test]
fn a_handed_over_tab_that_names_no_program_starts_none() {
    let Some(scene) = Scene::new("rt-over-none").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        let (mut manifest, _) = saved(&mut app);
        scene.close(&mut app);
        manifest.pid = None;
        manifest.process_started = None;
        let tab = &mut manifest.projects[0].tabs[0];
        let remote = tab.remote.as_mut().expect("a remote tab");
        remote.socket = String::new();
        remote.instance = String::new();
        let mut next = scene.app();
        next.restore_session(&manifest);
        land(&mut next);
        eventually("the tab to say its program ended", || {
            shown(&mut next).contains("ended before this spyc took")
        });
        assert_eq!(scene.starts().len(), 1);
    });
}

/// A session is saved as a remote tab opens, before its program runs there: a
/// spyc killed ahead of its next save has the tab to take back.
#[test]
fn a_new_remote_tab_is_saved_as_it_opens() {
    let Some(scene) = Scene::new("rt-saved") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        app.state.session_id = Some(crate::state::sessions::new_id());
        app.dispatch_command(&format!("tab @rt-saved {}", scene.noting()));
        let mut manifest = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| Some(m.id) == app.state.session_id)
            .expect("the session saved as the tab opened");
        assert_eq!(manifest.projects[0].tabs.len(), 1);
        lands_jarred(&mut app);
        let first = scene.start(1);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);
        left_by_a_gone_spyc(&mut manifest);
        goes_on(scene, &manifest, first);
    });
}
