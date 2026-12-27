//! Leaving spyc, or closing a tab, while a host that answers nothing is being
//! tried: the try is given up at once, its `ssh` with it, and nothing waits for
//! the host.

use std::sync::mpsc;

use super::pressed::{HELD_FOR, HeldLogin, events, goes_on, is_back};
use super::stall::keeping;
use super::*;

/// What `leaves` returns, `held`'s host answering nothing meanwhile. Should
/// it wait for the host, the login goes on in the end and this fails.
fn with_no_answer<T>(held: &HeldLogin, leaves: impl FnOnce() -> T) -> T {
    let (left, has_left) = mpsc::channel();
    let go = held.go.clone();
    let answers = std::thread::spawn(move || {
        let waited = has_left.recv_timeout(HELD_FOR).is_err();
        if waited {
            crate::fork_lock::write_file(&go, b"").expect("let the login go");
        }
        waited
    });
    let came_to = leaves();
    let _ = left.send(());
    let waited = answers.join().expect("the host's side");
    assert!(!waited, "it waited for a host that answers nothing");
    came_to
}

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
        let (pid, _) = keeping(scene, &mut app);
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
        let (pid, _) = keeping(scene, &mut first);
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
        let (pid, _) = keeping(scene, &mut app);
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
