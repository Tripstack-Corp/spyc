//! The jars of this machine's tabs take a new build whatever a tab on another host
//! does (#2874): one that waits for its host holds none of them up, and one that
//! stands before them in the list doesn't stop them.

use super::super::jar_upgrade_silent::{entry, open, upgrades};
use super::*;

#[test]
fn a_far_tab_that_waits_for_its_host_holds_up_no_upgrade_here() {
    let Some(scene) = Scene::new("rt-upgrades-wait") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        app.leave_far_starts();
        for tab in tabs(&mut app).tabs() {
            tab.pane.host.sever_jar();
        }
        std::mem::forget(app);
        scene.unreachable();
        let mut app = scene.app_as_noted();
        app.restore_session(&manifest);
        open(&mut app, scene.dir.path());
        assert!(app.jar_start_pending(), "premise: the far tab still waits");
        assert!(app.settled_for_upgrades(), "it holds the jars here up");
        // One that starts here still does.
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", scene.dir.path()));
        assert!(!app.settled_for_upgrades());
        land(&mut app);
        assert!(app.settled_for_upgrades());

        scene.note_way(None, &[]);
        crate::remote::ssh::hosts().hurry(scene.name);
        tabs(&mut app).switch_to(0);
        assert!(alive(pid));
        scene.close(&mut app);
        app.run_teardown();
    });
}

#[test]
fn a_far_tab_first_in_the_list_stops_no_upgrade_here() {
    let Some(scene) = Scene::new("rt-upgrades-first") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        scene.tab(&mut app);
        let new = entry(&scene.dir.path().join("store"), "new-build");
        let (first, _) = open(&mut app, scene.dir.path());
        let (second, _) = open(&mut app, scene.dir.path());
        assert!(
            tabs(&mut app).tabs()[0].info.far.is_some(),
            "premise: the far tab stands first"
        );
        // One at a time, in the list's order.
        upgrades(&mut app, &new, &first);
        upgrades(&mut app, &new, &second);
        tabs(&mut app).switch_to(0);
        scene.close(&mut app);
        app.run_teardown();
    });
}
