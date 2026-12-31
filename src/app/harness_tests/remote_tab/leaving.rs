//! Leaving spyc, or closing a tab, while a host that answers nothing is being
//! tried: the try is given up at once, its `ssh` with it, and nothing waits for
//! the host.

use super::pressed::{HeldLogin, events, goes_on, is_back, pressing_ctrl_c, with_no_answer};
use super::stall::keeping_in_the_loop;
use super::*;
use crate::handover_fault::Point;

/// `:q` in the login: it says what it leaves there, and the next spyc has it.
fn leaves_its_program(scene: &Scene, app: &mut App, held: &HeldLogin, pid: i32) {
    let (manifest, _) = saved(app);
    with_no_answer(held, || app.run_teardown());
    let said = events(app);
    let names = format!("remote host {} was unavailable", scene.name);
    assert!(said.contains(&names), "{said}");
    assert!(!held.runs(), "the login's ssh runs on");
    assert_eq!(held.logins(), 1, "the quit logged in again");
    assert!(alive(pid), "premise: its host couldn't be asked");
    goes_on(scene, &manifest, pid);
}

#[test]
fn a_quit_in_a_login_goes_at_once_and_says_what_it_leaves() {
    let Some(scene) = Scene::new("rt-lq") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping_in_the_loop(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        leaves_its_program(scene, &mut app, &held, pid);
    });
}

/// The same of a restored tab in its first login, nothing known of its host yet.
#[test]
fn a_quit_in_a_restored_tabs_first_login_goes_at_once() {
    let Some(scene) = Scene::new("rt-lr") else {
        return;
    };
    scene.run(|scene| {
        let mut first = scene.app();
        let (pid, _) = keeping_in_the_loop(scene, &mut first);
        let (manifest, _) = saved(&mut first);
        tabs(&mut first).active().host.sever_jar();
        std::mem::forget(first);
        crate::remote::ssh::hosts().end(scene.name);
        let held = HeldLogin::at(scene);
        scene.note_way(Some(held.ssh.clone()), &[]);
        let mut app = scene.app_as_noted();
        app.restore_session(&manifest);
        eventually("the restored tab to log in", || held.logins() > 0);
        leaves_its_program(scene, &mut app, &held, pid);
    });
}

/// A new tab whose host is being tried has nothing there: the quit ends the
/// try and has nothing to say.
#[test]
fn a_quit_in_a_new_tabs_login_goes_at_once() {
    let Some(scene) = Scene::new("rt-ln") else {
        return;
    };
    scene.run(|scene| {
        let held = HeldLogin::at(scene);
        scene.note_way(Some(held.ssh.clone()), &[]);
        let mut app = scene.app_as_noted();
        app.dispatch_command(&format!("tab @rt-ln {}", scene.noting()));
        eventually("the new tab to log in", || held.logins() > 0);
        with_no_answer(&held, || app.run_teardown());
        assert!(!held.runs(), "the login's ssh runs on");
        let said = events(&mut app);
        assert!(!said.contains("unavailable"), "{said}");
        assert!(scene.starts().is_empty(), "{:?}", scene.starts());
    });
}

/// `^a x` in the login, then `^d` or `:upgrade`: it waits to end the closed
/// tab's program, says for which host, and `^c` leaves that.
#[test]
fn a_handover_that_waits_for_a_closed_tab_is_left_by_ctrl_c() {
    let Some(scene) = Scene::new("rt-lc") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        keeping_in_the_loop(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        app.close_active_tab_now();
        let ctrl_c = pressing_ctrl_c(&app);
        with_no_answer(&held, || app.see_closed_out("detach"));
        drop(ctrl_c);
        let said = events(&mut app);
        for words in [
            "(on rt-lc; ^c leaves",
            "remote host rt-lc was unavailable",
            "not waited for after ^c",
        ] {
            assert!(said.contains(words), "no {words:?}: {said}");
        }
        // The process would be gone by now: here its end goes on.
        held.go();
        scene.all_ended();
    });
}

/// `^a x` in the login, then `^d`: a `^c` as it still lets the jars go, in the wait for
/// a program to read its input say, leaves the closed tab's host as well (#2654).
#[test]
fn a_ctrl_c_as_the_jars_are_let_go_leaves_a_closed_tabs_host() {
    let Some(scene) = Scene::new("rt-lw").map(Scene::giving_up_soon) else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        keeping_in_the_loop(scene, &mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        app.close_active_tab_now();
        let saved = (app.save_released(Point::DetachSaved)).expect("saved as released");
        with_no_answer(&held, || {
            app.release_jars(saved, Point::DetachReleased);
            let interrupts = &app.runtime.handover_state.interrupts;
            interrupts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            app.see_closed_out("detach");
        });
        let said = events(&mut app);
        assert!(said.contains("not waited for after ^c"), "{said}");
        // The process would be gone by now: here its end goes on.
        held.go();
        scene.all_ended();
    });
}

/// `^c` leaves a quit's start on another host, whatever holds that, and never
/// one of this machine: nothing would end its program.
#[test]
fn ctrl_c_leaves_a_start_on_another_host_and_none_here() {
    let dir = short_dir();
    let jar = super::super::jar_start::gated_jar(dir.path());
    let root = dir.path().to_path_buf();
    crate::state::with_state_root(&root, || {
        let mut app = jar_app(&root, jar, Duration::from_secs(5));
        assert!(app.open_pane_tab_in("cat", &root));
        eventually("the start here to be under way", || {
            root.join("began").exists()
        });
        // One on another host that never lands.
        let _far = app.runtime.handover_state.far_starts.begins("silent");
        let _never = app.runtime.pane_starts.sender_awaited(Arc::new(|| {}));
        app.ctrl_c_leaves_far();
        let ctrl_c = pressing_ctrl_c(&app);
        let go = root.join("go");
        let lets_go = std::thread::spawn(move || {
            // Long past the first `^c`.
            std::thread::sleep(Duration::from_secs(1));
            crate::fork_lock::write_file(&go, b"").expect("let the start here go");
        });
        app.end_starts_in_flight();
        assert!(root.join("go").exists(), "^c left the start here");
        drop(ctrl_c);
        lets_go.join().expect("the start here");
        let said = events(&mut app);
        assert!(
            said.contains("2 tab(s) still starting, to end them (on silent; ^c leaves"),
            "{said}"
        );
    });
}

/// `^a x` in the login, then `^d`: the closed tab's start is over at once. The
/// login goes on for the other tab there and for the closed one's end, and is
/// the one login there is.
#[test]
fn a_closed_tabs_start_leaves_the_login_to_who_wants_it() {
    let Some(scene) = Scene::new("rt-lx") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (pid, _) = keeping_in_the_loop(scene, &mut app);
        app.dispatch_command("tab @rt-lx exec cat");
        land(&mut app);
        let held = HeldLogin::dropped_into(scene, &mut app);
        eventually("both tabs to wait for the host", || {
            super::stall::turn(&mut app);
            tabs(&mut app).tabs().iter().all(|e| e.pane.starting())
        });
        tabs(&mut app).switch_to(0);
        with_no_answer(&held, || {
            app.close_active_tab_now();
            app.end_closed_starts("test");
        });
        assert!(held.runs(), "the login ended with one of the two tabs");
        held.go();
        app.see_closes_out("test");
        assert!(
            !alive(pid),
            "the closed tab's runs on: {}",
            events(&mut app)
        );
        is_back(&mut app);
        assert_eq!(held.logins(), 1, "more than one login for the host");
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}

/// A tab closed and ended is remembered, for its project to be opened again.
/// That wants no login: a later tab closed in one ends it.
#[test]
fn a_tab_that_has_ended_keeps_no_later_login() {
    let Some(scene) = Scene::new("rt-lk") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        scene.close(&mut app);
        crate::remote::ssh::hosts().end(scene.name);
        let held = HeldLogin::at(scene);
        scene.note_way(Some(held.ssh.clone()), &[]);
        app.dispatch_command(&format!("tab @rt-lk {}", scene.noting()));
        eventually("the new tab to log in", || held.logins() > 0);
        with_no_answer(&held, || {
            app.close_active_tab_now();
            app.end_closed_starts("test");
        });
        assert!(!held.runs(), "the login goes on, wanted by nobody");
    });
}
