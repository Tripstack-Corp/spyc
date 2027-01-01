//! A remote tab where another piece of 3.1 meets it: a thread that can't be had
//! as its program is taken back, and a question about it as the user goes to
//! another tab.

use super::stall::turn;
use super::*;

/// spyc goes as a crash does, its tabs' programs running on.
fn crash(scene: &Scene, mut app: App) {
    crate::remote::ssh::hosts().end(scene.name);
    tabs(&mut app).active().host.sever_jar();
    std::mem::forget(app);
}

/// `spyc -r` with only so many threads to be had: whether the tab's take-back
/// is refused at the look at its folder, at its stand-in, at its worker or not
/// at all, the program that runs on its host is still the tab's, for this
/// spyc's save and the next's restore.
#[test]
fn a_take_back_refused_its_thread_keeps_the_program_on_its_host() {
    let Some(scene) = Scene::new("rt-no-thread") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        crash(scene, app);
        let mut wrong = Vec::new();
        for left in 0..LOOKS + 6 {
            let mut app = scene.app();
            crate::threads::with_threads(left, || app.restore_session(&manifest));
            if app.runtime.project().pane_tabs.is_none() {
                std::mem::forget(app);
                continue;
            }
            land(&mut app);
            turn(&mut app);
            let (_, tab) = saved(&mut app);
            crash(scene, app);
            if tab.program_state == SavedProgramState::Ended {
                wrong.push(left);
            }
        }
        let (started, runs) = (scene.starts().len(), alive(first));
        for (pid, _, _) in scene.starts() {
            let pid = rustix::process::Pid::from_raw(pid).unwrap();
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
        assert!(runs, "the first ended, {started} started");
        assert!(
            wrong.is_empty(),
            "saved as ended with this many threads to be had: {wrong:?}"
        );
        assert_eq!(started, 1, "started again beside the first");
    });
}

/// The same tab, its take-back refused: `^a R`, as it says to, leaves one program
/// of it running, not a second beside the first.
#[test]
fn a_restart_after_a_refused_take_back_starts_none_beside_the_first() {
    let Some(scene) = Scene::new("rt-turned-away") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        crash(scene, app);
        let mut app = scene.app();
        crate::threads::with_threads(LOOKS + 3, || app.restore_session(&manifest));
        land(&mut app);
        turn(&mut app);
        assert!(shown(&mut app).contains("no thread"), "premise");
        app.restart_active_tab_now();
        lands_jarred(&mut app);
        eventually("a second start, or the first back", || {
            turn(&mut app);
            scene.starts().len() == 2 || tabs(&mut app).active().adopted()
        });
        std::thread::sleep(Duration::from_secs(1));
        let (starts, runs) = (scene.starts().len(), alive(first));
        for (pid, _, _) in scene.starts() {
            let pid = rustix::process::Pid::from_raw(pid).unwrap();
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
        assert!(starts == 1 || !runs, "{starts} started, the first runs on");
    });
}

/// `^a R` on a tab whose link dropped asks, the user goes to another tab with
/// the question up, then `y`: nothing of either tab is ended or started, and the
/// tab can be asked about again.
#[test]
fn a_restart_asked_of_a_dropped_tab_is_not_answered_from_another() {
    let Some(scene) = Scene::new("rt-asked") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        scene.unreachable();
        eventually("the tab to say its link dropped", || {
            turn(&mut app);
            super::back::says_its_link_went(&shown(&mut app)) && !tabs(&mut app).active().jarred()
        });
        app.dispatch_command(&format!("tab @rt-asked {}", scene.noting()));
        assert_eq!(tabs(&mut app).len(), 2);
        // The first goes on waiting for its host.
        eventually("the second to have come to nothing", || {
            turn(&mut app);
            !tabs(&mut app).active().starting()
        });
        for back in [false, true] {
            tabs(&mut app).switch_to(0);
            app.state.mode = Mode::Normal;
            app.restart_active_tab();
            assert!(
                matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane)),
                "premise: it asks, {:?}",
                app.flash_text()
            );
            tabs(&mut app).switch_to(1);
            if back {
                tabs(&mut app).switch_to(0);
            }
            app.handle_key(key('y')).expect("answer y");
            if !back {
                assert_eq!(scene.starts().len(), 1, "started from another tab");
                assert!(alive(first), "ended from another tab");
                assert!(!tabs(&mut app).active().starting(), "the other restarted");
            }
        }
        scene.note_way(None, &[]);
        tabs(&mut app).switch_to(0);
        lands_jarred(&mut app);
        eventually("the restart on the host", || scene.starts().len() == 2);
        assert!(!alive(first), "the first copy runs beside the second");
        app.close_active_tab_now();
        app.close_active_tab_now();
        app.see_closes_out("test");
        scene.all_ended();
    });
}
