//! A link to the host that stands still as spyc ends (#2805): the end doesn't
//! wait for ssh to give up on it. A bound ends the wait at a quit, and `^c`
//! ends it after a crash too. Each says which host it left, and that its
//! program likely runs on there.

use spyc_jar::proto::JarSignal::{Kill, Terminate};

use super::lines::{JOB_CONTROL, Line};
use super::shells::{pid_in, shell_there};
use super::*;
use crate::app::pane_starts::PaneStart;
use crate::pane::pty_host::take_asked;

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

/// `n` tabs on `scene`'s host, each running its program there.
fn tabs_there(scene: &Scene, app: &mut App, n: usize) {
    for _ in 0..n {
        app.dispatch_command(&format!("tab @{} {}", scene.name, scene.noting_alone()));
        land(app);
    }
    eventually("each tab's program", || scene.starts().len() == n);
}

/// The quit saw no end of the programs of `n` tabs on `scene`'s host: it says so once,
/// naming each.
fn says_it_left(scene: &Scene, app: &App, n: usize) {
    let events = events(app);
    let left = unavailable(scene.name);
    let said: Vec<&str> = events.lines().filter(|l| l.contains(&left)).collect();
    assert_eq!(said.len(), 1, "{events}");
    let named = said[0].matches("not waited for after ").count();
    assert_eq!(named, n, "{said:?}");
}

/// Each tab of a host that stands still is asked to end before the quit waits for any,
/// so five take no longer than one. The last wait gets what the first left of the quit's
/// bound, and the save forgets none of them.
#[test]
fn a_quit_ends_the_tabs_of_a_stalled_host_side_by_side() {
    let Some(mut scene) = Scene::new("rt-five") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        tabs_there(scene, &mut app, 5);
        app.state.session_id = Some(crate::state::sessions::new_id());
        app.save_session();
        let id = app.state.session_id.expect("a session");
        let link = scene.ssh.stall_link();
        app.runtime.handover_state.far_wait = Some(Duration::from_millis(200));
        take_asked();
        app.run_teardown();
        assert_eq!(take_asked(), [[Terminate; 5], [Kill; 5]].concat());
        let last = app
            .closes()
            .bound_given()
            .expect("a bound on the last wait");
        assert_eq!(
            last.rest,
            Duration::ZERO,
            "the last wait has time of its own"
        );
        says_it_left(scene, &app, 5);
        let manifests = crate::state::sessions::load_manifests();
        let saved = manifests.iter().find(|m| m.id == id).expect("the save");
        assert_eq!(saved.projects[0].tabs.len(), 5);
        for tab in &saved.projects[0].tabs {
            assert_eq!(tab.program_state, SavedProgramState::ToldToEnd);
            let remote = tab.remote.as_ref().expect("a remote tab");
            assert_ne!(remote.socket, "", "its program is forgotten");
        }
        drop(link);
        scene.all_ended();
    });
}

/// What is queued for a jar on a host that stands still is waited for in what is left of
/// the quit's bound, not in the time a jar here has to take its own.
#[test]
fn a_stalled_hosts_queue_has_no_time_past_the_bound() {
    let Some(mut scene) = Scene::new("rt-queue") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        tabs_there(scene, &mut app, 1);
        let dir = scene.dir.path().to_path_buf();
        assert!(app.open_pane_tab_in("cat", &dir), "a tab of this machine");
        land(&mut app);
        let jars: Vec<_> = (tabs(&mut app).tabs().iter())
            .map(|e| e.pane.host.jar_signals().expect("a jar"))
            .collect();
        let link = scene.ssh.stall_link();
        app.runtime.handover_state.far_wait = Some(Duration::from_millis(200));
        app.run_teardown();
        let until = |at: usize| jars[at].closed_until().expect("its connection was closed");
        assert!(until(0) < until(1), "the host had a jar's time here");
        drop(link);
        scene.all_ended();
    });
}

/// Of two hosts one stands still: the other's tab, opened last, is asked to end before
/// the quit waits for that host, and isn't said to run on.
#[test]
fn a_quit_ends_a_tab_beside_those_of_a_stalled_host() {
    let Some(mut still) = Scene::new("rt-still") else {
        return;
    };
    let Some(answers) = Scene::new("rt-answers") else {
        return;
    };
    still.keepalive = 60;
    answers.run(|answers| {
        still.run(|still| {
            let mut app = still.app();
            answers.note_way(None, &[]);
            let hosts = &mut app.state.active_project_mut().config.remote.hosts;
            hosts.insert(answers.name.into(), answers.ssh.client().host.to_string());
            tabs_there(still, &mut app, 2);
            tabs_there(answers, &mut app, 1);
            let ends = answers.starts()[0].0;
            let link = still.ssh.stall_link();
            app.runtime.handover_state.far_wait = Some(Duration::from_secs(2));
            take_asked();
            app.run_teardown();
            assert_eq!(take_asked()[..3], [Terminate; 3]);
            assert!(!alive(ends), "the host that answers kept its program");
            says_it_left(still, &app, 2);
            assert!(!events(&app).contains(&unavailable(answers.name)));
            drop(link);
            still.all_ended();
        });
    });
}

/// A line of several on the host that answers, beside tabs of one that stands still: its
/// shell is stopped and what it runs asked in its own time, it ends within a quit's
/// usual wait, and what the user let go of before it runs on there.
#[test]
fn a_line_beside_tabs_of_a_stalled_host_ends_and_leaves_what_was_let_go_of() {
    let Some(mut still) = Scene::new("rt-ln-still") else {
        return;
    };
    let Some(answers) = Scene::new("rt-ln-answers") else {
        return;
    };
    still.keepalive = 60;
    answers.run(|answers| {
        still.run(|still| {
            let mut app = still.app();
            answers.note_way(None, &[]);
            let hosts = &mut app.state.active_project_mut().config.remote.hosts;
            hosts.insert(answers.name.into(), answers.ssh.client().host.to_string());
            tabs_there(still, &mut app, 3);
            let let_go = answers.dir.path().join("let-go");
            let first = format!(
                "{JOB_CONTROL}tail -f /dev/null & echo $! > {}; ",
                let_go.display()
            );
            let line = Line::start(answers, &mut app, &first, Duration::from_secs(1));
            let let_go = pid_in(&mut app, &let_go);
            let link = still.ssh.stall_link();
            // The quit waits for the host that stands still to the end of its bound; the
            // line has gone long before.
            app.runtime.handover_state.far_wait = Some(Duration::from_secs(20));
            let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (seen, shell) = (Arc::clone(&over), line.shell);
            let watch = std::thread::spawn(move || {
                eventually("the line's shell to end", || !alive(shell));
                seen.load(std::sync::atomic::Ordering::SeqCst)
            });
            app.run_teardown();
            over.store(true, std::sync::atomic::Ordering::SeqCst);
            let at_the_end_only = watch.join().expect("the watch");
            let runs_on = alive(let_go);
            if let Some(pid) = rustix::process::Pid::from_raw(let_go) {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
            assert!(runs_on, "the job let go of was ended");
            line.ended();
            assert!(line.asked.exists(), "`a` was only killed");
            assert!(
                !at_the_end_only,
                "it ended only with the wait for the other host"
            );
            says_it_left(still, &app, 3);
            assert!(!events(&app).contains(&unavailable(answers.name)));
            drop(link);
            still.all_ended();
        });
    });
}

/// Two shells and an agent on a host that stands still, whose jars can't say who is in
/// front, beside a shell on one that answers: that one is hung up on in its own time and
/// keeps its history (#2650), and only the others are said to run on.
#[test]
fn a_shell_beside_those_of_a_stalled_host_keeps_its_history_at_a_quit() {
    let Some(mut still) = Scene::new("rt-sh-still") else {
        return;
    };
    let Some(answers) = Scene::new("rt-sh-answers") else {
        return;
    };
    still.keepalive = 60;
    answers.run(|answers| {
        still.run(|still| {
            let mut app = still.app();
            answers.note_way(None, &[]);
            let hosts = &mut app.state.active_project_mut().config.remote.hosts;
            hosts.insert(answers.name.into(), answers.ssh.client().host.to_string());
            let one = shell_there(still, &mut app, "one").0;
            let two = shell_there(still, &mut app, "two").0;
            tabs_there(still, &mut app, 1);
            let (shell, history) = shell_there(answers, &mut app, "shell");
            tabs(&mut app).active_mut().host.end_grace = Some(Duration::from_secs(20));
            let link = still.ssh.stall_link();
            app.runtime.handover_state.far_wait = Some(Duration::from_secs(5));
            app.run_teardown();
            assert!(!alive(shell), "the host that answers kept its shell");
            let history = std::fs::read_to_string(history).unwrap_or_default();
            assert!(history.contains("echo $$"), "lost the line: {history:?}");
            says_it_left(still, &app, 3);
            assert!(!events(&app).contains(&unavailable(answers.name)));
            drop(link);
            still.all_ended();
            eventually("the shells to end", || !alive(one) && !alive(two));
        });
    });
}

/// `^c` as a quit waits for a stalled host: a shell whose jar hasn't said who is in
/// front was told nothing, so the save doesn't say that it was, and the next spyc has
/// each program once.
#[test]
fn a_ctrl_c_in_a_quits_wait_leaves_each_program_there_once() {
    let Some(mut scene) = Scene::new("rt-left-once") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        let (shell, _) = shell_there(scene, &mut app, "shell");
        tabs_there(scene, &mut app, 1);
        for entry in tabs(&mut app).tabs_mut() {
            entry.pane.host.end_grace = Some(Duration::from_secs(600));
        }
        let manifest = left_by_ctrl_c(scene, app, 2);
        let mut next = scene.app();
        next.restore_session(&manifest);
        eventually("both tabs to land", || {
            next.apply_pane_starts();
            !tabs(&mut next).tabs().iter().any(|e| e.pane.starting())
        });
        assert!(alive(scene.start(1)), "the agent's program");
        let now = first_shells_pid(scene, &mut next);
        assert_eq!(now, shell, "another shell was started");
        next.close_active_tab_now();
        next.close_active_tab_now();
        next.see_closes_out("test");
        scene.all_ended();
        eventually("the shell to end", || !alive(shell));
    });
}

/// A shell that landed as the quit came is told nothing either.
#[test]
fn a_ctrl_c_leaves_a_shell_that_just_landed_untold() {
    let Some(mut scene) = Scene::new("rt-left-landed") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        app.dispatch_command(&format!("tab @{} bash --noprofile --norc", scene.name));
        eventually("the tab to land", || {
            let mut landed = app.runtime.pane_starts.drain();
            for pane in landed.iter_mut().filter_map(PaneStart::landed_pane) {
                pane.host.end_grace = Some(Duration::from_secs(600));
            }
            let one = landed.len() == 1;
            app.runtime.pane_starts.put_back(landed);
            one
        });
        take_asked();
        let manifest = left_by_ctrl_c(scene, app, 1);
        let asked = take_asked();
        assert!(asked.is_empty(), "the shell was told {asked:?}");
        let mut next = scene.app();
        next.restore_session(&manifest);
        lands_jarred(&mut next);
        let shell = first_shells_pid(scene, &mut next);
        next.close_active_tab_now();
        next.see_closes_out("test");
        eventually("the shell to end", || !alive(shell));
    });
}

/// `app` quits with its host standing still, and a `^c` leaves its `n` tabs there, the
/// first a shell's: the quit's save, which doesn't say that this one was told to end,
/// its process and its connection gone.
fn left_by_ctrl_c(scene: &Scene, mut app: App, n: usize) -> Manifest {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    app.state.session_id = Some(crate::state::sessions::new_id());
    app.save_session();
    let id = app.state.session_id.expect("a session");
    let link = scene.ssh.stall_link();
    let interrupts = Arc::clone(&app.runtime.handover_state.interrupts);
    let over = Arc::new(AtomicBool::new(false));
    let ctrl_c = std::thread::spawn({
        let over = Arc::clone(&over);
        move || {
            while !over.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(300));
                interrupts.fetch_add(1, SeqCst);
            }
        }
    });
    app.runtime.handover_state.far_wait = Some(Duration::from_secs(600));
    app.run_teardown();
    over.store(true, SeqCst);
    ctrl_c.join().expect("the ^c");
    says_it_left(scene, &app, n);
    let mut manifests = crate::state::sessions::load_manifests().into_iter();
    let mut manifest = manifests.find(|m| m.id == id).expect("the quit's save");
    let state = manifest.projects[0].tabs[0].program_state;
    let told = SavedProgramState::ToldToEnd;
    assert_ne!(state, told, "the shell was told nothing");
    std::mem::forget(link);
    scene.ssh.drop_link();
    drop(app);
    left_by_a_gone_spyc(&mut manifest);
    manifest
}

/// The pid of the shell in the first tab, as it says.
fn first_shells_pid(scene: &Scene, app: &mut App) -> i32 {
    let says = scene.dir.path().join("says");
    let line = format!("echo $$ > {}\r", says.display());
    let entry = &mut tabs(app).tabs_mut()[0];
    entry.pane.send_bytes(line.as_bytes()).expect("typed");
    pid_in(app, &says)
}

/// Tabs that landed as the quit came, no loop there to take them in, end side by side
/// too.
#[test]
fn a_quit_ends_tabs_that_just_landed_side_by_side() {
    let Some(mut scene) = Scene::new("rt-landed") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        for _ in 0..3 {
            app.dispatch_command(&format!("tab @{} {}", scene.name, scene.noting_alone()));
        }
        eventually("each tab to land", || {
            let landed = app.runtime.pane_starts.drain();
            let all = landed.len() == 3;
            app.runtime.pane_starts.put_back(landed);
            all && scene.starts().len() == 3
        });
        let link = scene.ssh.stall_link();
        app.runtime.handover_state.far_wait = Some(Duration::from_millis(200));
        take_asked();
        app.run_teardown();
        assert_eq!(take_asked(), [[Terminate; 3], [Kill; 3]].concat());
        says_it_left(scene, &app, 3);
        drop(link);
        scene.all_ended();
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
