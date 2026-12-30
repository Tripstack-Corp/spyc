//! A link to the host that stands still as spyc ends (#2805): the end doesn't
//! wait for ssh to give up on it. A bound ends the wait at a quit, and `^c`
//! ends it after a crash too. Each says which host it left, and that its
//! program likely runs on there.

use super::*;

/// The words of a host whose end wasn't seen.
fn unavailable(host: &str) -> String {
    format!("remote host {host} was unavailable and likely still has running jars")
}

/// The event log's lines, one text.
fn events(app: &App) -> String {
    let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
    events.join("\n")
}

/// The end's last ask goes nowhere, as the process would be gone, and the
/// program it left runs on there: the next spyc takes it back from `manifest`
/// and closes it.
fn the_next_spyc_takes_it_back(scene: &Scene, app: App, manifest: &Manifest, pid: i32) {
    scene.note_way(None, &["-o", "Port=1"]);
    scene.ssh.drop_link();
    eventually("the ask to come to nothing", || {
        !app.closes().wait().is_empty()
    });
    assert!(alive(pid), "the end ended its program");
    drop(app);
    let mut next = scene.app();
    next.restore_session(manifest);
    lands_jarred(&mut next);
    assert_eq!(scene.start(1), pid, "another copy was started");
    scene.close(&mut next);
}

/// With no `^c`, a quit waits for the host no longer than its bound, here a
/// bound of the test's, well short of ssh's own.
#[test]
fn a_quit_in_a_stall_ends_its_wait_at_its_bound() {
    let Some(mut scene) = Scene::new("rt-quit-bound") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        let link = scene.ssh.stall_link();
        app.runtime.handover_state.far_wait = Some(Duration::from_millis(200));
        app.run_teardown();
        let events = events(&app);
        for words in [
            unavailable("rt-quit-bound").as_str(),
            "not waited for after ",
        ] {
            assert!(events.contains(words), "no {words:?}: {events}");
        }
        assert!(!events.contains("after ^c"), "{events}");
        std::mem::forget(link);
        the_next_spyc_takes_it_back(scene, app, &manifest, pid);
    });
}

/// The host answers once spyc has gone, what spyc sent it as it left arriving late: the
/// next spyc goes by the quit's save, and never has two of the tab's program run.
#[test]
fn a_host_that_answers_after_the_quit_runs_one_program() {
    let Some(mut scene) = Scene::new("rt-late-on") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        app.state.session_id = Some(crate::state::sessions::new_id());
        app.save_session();
        let id = app.state.session_id.expect("a session");
        let link = scene.ssh.stall_link();
        app.runtime.handover_state.far_wait = Some(Duration::from_millis(200));
        app.run_teardown();
        assert!(events(&app).contains(&unavailable("rt-late-on")));
        let mut manifests = crate::state::sessions::load_manifests().into_iter();
        let mut manifest = manifests.find(|m| m.id == id).expect("the quit's save");
        let remote = manifest.projects[0].tabs[0].remote.as_ref();
        assert_ne!(
            remote.expect("a remote tab").socket,
            "",
            "the save says that a program nobody saw end has ended"
        );
        // The quit's process would be gone by now, and its connection with it.
        scene.unreachable();
        drop(link);
        eventually("the ask to come to nothing", || {
            !app.closes().wait().is_empty()
        });
        drop(app);
        left_by_a_gone_spyc(&mut manifest);
        let mut next = scene.app();
        next.restore_session(&manifest);
        lands_jarred(&mut next);
        eventually("the tab's program to run", || {
            scene.starts().iter().any(|(pid, ..)| alive(*pid))
        });
        let starts = scene.starts();
        assert_eq!(starts[0].0, pid);
        let run = starts.iter().filter(|(pid, ..)| alive(*pid)).count();
        assert_eq!(run, 1, "{starts:?}");
        scene.close(&mut next);
    });
}

/// After a crash spyc waits for a tab closed just before it (#2559), and `^c`
/// leaves that wait as it does a quit's.
#[test]
fn a_crash_in_a_stall_is_left_by_ctrl_c() {
    let Some(mut scene) = Scene::new("rt-crash-stall") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        let link = scene.ssh.stall_link();
        app.close_active_tab_now();
        // The wait is there before the crash, which is where a `^c` begins to
        // count: one is pressed at each look until the end is over.
        let interrupts = Arc::clone(&app.runtime.handover_state.interrupts);
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ctrl_c = std::thread::spawn({
            let over = Arc::clone(&over);
            move || {
                while !over.load(std::sync::atomic::Ordering::SeqCst) {
                    interrupts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        let gone = anyhow::anyhow!("gone");
        app.end_loop(&Err(crate::app::proc::lost_on_write(gone)));
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        ctrl_c.join().expect("the ^c");
        let events = events(&app);
        for words in [
            "^c leaves",
            unavailable("rt-crash-stall").as_str(),
            "not waited for after ^c",
        ] {
            assert!(events.contains(words), "no {words:?}: {events}");
        }
        std::mem::forget(link);
        the_next_spyc_takes_it_back(scene, app, &manifest, pid);
    });
}
