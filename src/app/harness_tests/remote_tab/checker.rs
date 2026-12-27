//! A checker's probe: a project closed while its tab on a slow host starts.

use super::*;

/// The project is there to open again while its remote tab's closed start still
/// waits for the host: nothing of this machine is in the way.
#[test]
fn a_project_whose_remote_tab_waits_for_its_host_reopens() {
    let Some(scene) = Scene::new("rt-xclose") else {
        panic!("no sshd: set SPYC_TEST_SSHD");
    };
    scene.run(|scene| {
        let (began, go) = (scene.dir.path().join("began"), scene.dir.path().join("go"));
        let path = scene.dir.path().join("slow-ssh");
        let ssh = scene.ssh.client().program;
        let body = crate::test_programs::ssh_holding_a_start(&began, &go, &ssh);
        crate::fork_lock::write_program(&path, body).expect("write the slow ssh");
        scene.note_way(Some(path), &[]);
        let mut app = scene.app_as_noted();
        let two = scene.dir.path().join("two");
        std::fs::create_dir_all(&two).unwrap();
        app.add_test_project(&two);
        app.dispatch_command(&format!("tab @rt-xclose {}", scene.noting()));
        eventually("the start to be on its way", || began.exists());
        app.close_project();
        if matches!(app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        let saved = app.state.closed_projects[0].project.clone();
        let held = std::time::Instant::now();
        let mut refused = None;
        // As long as a user would try: the host answers nothing.
        while held.elapsed() < Duration::from_secs(8) {
            app.apply_pane_starts();
            refused = app.as_its_starts_left_it(saved.clone()).err();
            if refused.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let took = held.elapsed();
        crate::fork_lock::write_file(&go, b"").expect("let the start go");
        app.see_closes_out("test");
        eventually("the start to land", || {
            app.apply_pane_starts();
            app.runtime.pane_starts.awaited() == 0
        });
        println!("refused for {took:?}: {refused:?}");
        assert_eq!(refused, None, "refused for {took:?}, its host silent");
    });
}
