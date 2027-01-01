//! A tab on another host that `^z` stopped cleans up as it ends, as one here does
//! (#2865), by a close and by a quit, which asks each host's jars side by side.

use spyc_jar::proto::JarSignal::{Continue, Kill, Terminate};

use super::shells::pid_in;
use super::*;
use crate::pane::pty_host::take_asked;
use crate::test_programs::cleans_up_when_asked;

/// A tab on `scene`'s host whose program notes in `asked` that it cleaned up, stopped
/// by `^z`: its pid.
fn stopped_there(scene: &Scene, app: &mut App, asked: &Path, grace: Duration) -> i32 {
    let pid = scene.dir.path().join("pid");
    let _ = [&pid, asked].map(std::fs::remove_file);
    let clean = format!("echo yes > {}", asked.display());
    let start = format!("echo $$ > {}", pid.display());
    let cleans = cleans_up_when_asked("TERM", &clean, &start, scene.dir.path());
    let effects = app.dispatch_command(&format!("tab @{} sh -c '{cleans}'", scene.name));
    assert!(effects.is_empty(), "{effects:?}");
    land(app);
    lands_jarred(app);
    tabs(app).active_mut().host.end_grace = Some(grace);
    let pid = pid_in(app, &pid);
    // A shell's name on the line has a `^z` typed to it.
    let host = &tabs(app).active().host;
    host.suspend(false).expect("stop it");
    // The host is this machine.
    let there = u32::try_from(pid).unwrap();
    eventually("it to stop", || crate::proc_group::has_stopped(there));
    pid
}

#[test]
fn a_stopped_tab_on_another_host_cleans_up_as_it_ends() {
    let Some(scene) = Scene::new("rt-stopped") else {
        return;
    };
    scene.run(|scene| {
        let asked = scene.dir.path().join("asked");
        for quits in [false, true] {
            let mut app = scene.app();
            let pid = stopped_there(scene, &mut app, &asked, Duration::from_secs(20));
            app.runtime.handover_state.far_wait = Some(Duration::from_secs(60));
            take_asked();
            if quits {
                app.run_teardown();
                assert_eq!(take_asked(), [Terminate, Continue]);
            } else {
                app.close_active_tab_now();
                app.see_closes_out("test");
            }
            eventually("it to end", || !alive(pid));
            assert!(asked.exists(), "it was only killed, by a quit: {quits}");
        }
    });
}

/// One taken back by a later spyc, which closes it at once: its jar says that it is
/// stopped, whether or not the tab has shown it by then.
#[test]
fn a_stopped_tab_on_another_host_taken_back_cleans_up_as_spyc_quits() {
    let Some(scene) = Scene::new("rt-stopped-back") else {
        return;
    };
    scene.run(|scene| {
        let asked = scene.dir.path().join("asked");
        let mut app = scene.app();
        let pid = stopped_there(scene, &mut app, &asked, Duration::from_secs(20));
        let mut saved = app.build_manifest();
        saved.pid = None;
        saved.process_started = None;
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);
        let mut app = scene.app();
        app.restore_session(&saved);
        land(&mut app);
        lands_jarred(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        tabs(&mut app).active_mut().host.end_grace = Some(Duration::from_secs(20));
        app.runtime.handover_state.far_wait = Some(Duration::from_secs(60));
        take_asked();
        app.run_teardown();
        let sent = take_asked();
        eventually("it to end", || !alive(pid));
        assert!(asked.exists(), "it was only killed: {sent:?}");
        assert!(!sent.contains(&Kill), "{sent:?}");
    });
}
