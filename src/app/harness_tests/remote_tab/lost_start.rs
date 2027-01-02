//! A start whose answer is lost once its program may run there: the tab asks
//! its host for that start's own jar, and nothing starts beside it. One whose answer
//! comes too late finds its jar gone, which ran nothing (#2913).

use super::*;

/// An `ssh` that loses the answer of the first start sent through it, once
/// the far side has run it: a mark in `dir` says it has.
fn losing_the_first_start(scene: &Scene) -> PathBuf {
    let path = scene.dir.path().join("losing-ssh");
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *--detach*)\n if mkdir '{mark}' 2>/dev/null; then\n  \
         '{ssh}' \"$@\" >/dev/null\n  exit 255\n fi;;\nesac\nexec '{ssh}' \"$@\"\n",
        mark = lost(scene).display(),
        ssh = scene.ssh.client().program.display(),
    );
    crate::fork_lock::write_program(&path, body).expect("write the losing ssh");
    path
}

fn lost(scene: &Scene) -> PathBuf {
    scene.dir.path().join("answer-lost")
}

/// The start's answer lost, the tab takes that start's own program: it is
/// never said not to have started, and nothing starts a second one.
#[test]
fn a_start_whose_answer_is_lost_is_found_and_not_sent_again() {
    let Some(scene) = Scene::new("rt-lost") else {
        return;
    };
    scene.run(|scene| {
        scene.note_way(Some(losing_the_first_start(scene)), &[]);
        let mut app = scene.app_as_noted();
        app.dispatch_command(&format!("tab @rt-lost {}", scene.noting()));
        land(&mut app);
        assert!(lost(scene).exists(), "premise: an answer was lost");
        assert!(
            tabs(&mut app).active().jarred(),
            "not taken: {}\n{}",
            shown(&mut app),
            scene.ssh.said()
        );
        let pid = scene.start(1);
        type_into(&mut app, b"found\r");
        shows(&mut app, "found");
        scene.close(&mut app);
        assert!(!alive(pid));
        assert_eq!(scene.starts().len(), 1);
    });
}

/// While the host can't say what became of the start, the tab says its
/// program may be running there, a save names that start, and `^a R` starts
/// nothing until the host answers.
#[test]
fn a_start_its_host_cant_speak_of_yet_is_never_said_not_to_have_started() {
    let Some(scene) = Scene::new("rt-unheard") else {
        return;
    };
    scene.run(|scene| {
        scene.note_way(Some(losing_the_first_start(scene)), &[]);
        let mut app = scene.app_as_noted();
        // Ready first, so the way there can go with the start's answer.
        let _ready = crate::remote::ssh::hosts()
            .reach("rt-unheard")
            .unwrap_or_else(|e| panic!("{e}\n{}", scene.ssh.said()));
        app.dispatch_command(&format!("tab @rt-unheard {}", scene.noting()));
        eventually("the start's answer to be lost", || lost(scene).exists());
        scene.unreachable();
        eventually("the tab to say its program may run there", || {
            let said = shown(&mut app);
            assert!(!said.contains("nothing was started"), "{said}");
            said.contains("may still be running") || said.contains("may still run on")
        });
        saved_as_remote(&mut app, "rt-unheard");
        let (_, tab) = saved(&mut app);
        assert!(
            tab.remote.is_some_and(|r| !r.socket.is_empty()),
            "the save doesn't name the start"
        );
        restart(&mut app);
        eventually("the restart to wait for the host", || {
            shown(&mut app).contains("may still be running")
        });
        assert!(scene.starts().len() <= 1, "{:?}", scene.starts());
        scene.note_way(None, &[]);
        lands_jarred(&mut app);
        eventually("one copy to run", || {
            let running = scene.starts().iter().filter(|(p, _, _)| alive(*p)).count();
            running == 1
        });
        assert!(scene.starts().len() <= 2, "{:?}", scene.starts());
        scene.close(&mut app);
    });
}

/// How long the active tab's next start has its jar wait for spyc.
fn holds_for(app: &mut App, hold: Duration) {
    let far = tabs(app).active_info_mut().far.as_mut();
    let place = far.and_then(|far| far.place.as_mut());
    place.expect("a remote tab, in the test's place").hold = hold;
}

/// spyc comes to a start's jar once that has given it up, as when this machine stood
/// still: the host ran nothing, the tab says so and starts nothing by itself, and `^a R`
/// starts the program once.
#[test]
fn a_start_spyc_comes_to_too_late_ran_nothing_and_says_so() {
    let Some(scene) = Scene::new("rt-too-late") else {
        return;
    };
    scene.run(|scene| {
        let (began, go) = (scene.dir.path().join("began"), scene.dir.path().join("go"));
        let path = scene.dir.path().join("slow-ssh");
        let ssh = scene.ssh.client().program;
        let body = crate::test_programs::ssh_answering_on_go(&began, &go, &ssh);
        crate::fork_lock::write_program(&path, body).expect("write the slow ssh");
        scene.note_way(Some(path), &[]);
        let mut app = scene.app_as_noted();
        // The jar says that it is ready before it begins to wait.
        let place = app.runtime.jar_place.as_mut().expect("the test's place");
        place.hold = Duration::from_millis(1);
        app.dispatch_command(&format!("tab @rt-too-late {}", scene.noting()));
        eventually("the start to be answered there", || began.exists());
        let socket = super::stall::far_socket(&mut app);
        assert!(
            socket.is_absolute(),
            "premise: its jar is named: {socket:?}"
        );
        eventually("its jar to give spyc up", || !socket.exists());
        crate::fork_lock::write_file(&go, b"").expect("let the answer go");
        let records = scene.ssh.remote_dir().join(".local/state/spyc/jar-starts");
        let sent = || std::fs::read_dir(&records).map_or(0, Iterator::count);
        eventually("the tab to say it has no program", || {
            app.apply_pane_starts();
            assert!(sent() <= 1, "started again unasked: {}", shown(&mut app));
            shown(&mut app).contains("has ended or never started")
        });
        assert_eq!(sent(), 1, "premise: the host has a record of each start");
        assert!(scene.starts().is_empty(), "{:?}", scene.starts());
        saved_as_remote(&mut app, "rt-too-late");

        holds_for(&mut app, HOLD);
        assert!(!restart(&mut app), "asked about a program that never ran");
        lands_jarred(&mut app);
        let pid = scene.start(1);
        type_into(&mut app, b"started\r");
        shows(&mut app, "started");
        scene.close(&mut app);
        assert!(!alive(pid));
        assert_eq!(scene.starts().len(), 1);
    });
}

/// A tab closed once its start has gone to the host, and before the answer
/// came back, leaves nothing running there: its jar is found by the name the
/// tab kept, and ends.
#[test]
fn a_tab_closed_before_its_start_is_answered_leaves_nothing_on_its_host() {
    let Some(scene) = Scene::new("rt-early") else {
        return;
    };
    scene.run(|scene| {
        let (began, go) = (scene.dir.path().join("began"), scene.dir.path().join("go"));
        let path = scene.dir.path().join("slow-ssh");
        let ssh = scene.ssh.client().program;
        let body = crate::test_programs::ssh_answering_on_go(&began, &go, &ssh);
        crate::fork_lock::write_program(&path, body).expect("write the slow ssh");
        scene.note_way(Some(path), &[]);
        let mut app = scene.app_as_noted();
        app.dispatch_command(&format!("tab @rt-early {}", scene.noting()));
        eventually("the start to be sent and run", || began.exists());
        app.close_active_tab_now();
        crate::fork_lock::write_file(&go, b"").expect("let the answer go");
        app.see_closes_out("test");
        let events: Vec<String> = app.state.events.iter().map(|e| e.text.clone()).collect();
        assert!(
            !events
                .iter()
                .any(|e| e.contains("its program may still run")),
            "{events:?}"
        );
        assert!(scene.starts().is_empty(), "{:?}", scene.starts());
    });
}
