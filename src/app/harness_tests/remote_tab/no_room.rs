//! `^a R` on a remote tab while this machine can't keep the next start: its
//! token, who keeps that, or the tab's mark. The program on the host runs on,
//! the tab stays as it was, and a message names the folder.

use std::fs::{Permissions, set_permissions};
use std::os::unix::fs::PermissionsExt as _;

use super::*;

#[test]
fn a_restart_ends_nothing_on_its_host_where_its_start_cant_be_kept() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let Some(scene) = Scene::new("rt-no-room") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        for folder in ["tokens", "jar-token-owners", "remote-tabs"] {
            let folder = scene.dir.path().join(folder);
            set_permissions(&folder, Permissions::from_mode(0o500)).unwrap();
            assert!(restart(&mut app), "premise: it asks");
            let said = app.flash_text().unwrap_or_default().to_owned();
            eventually("what was begun to land", || {
                app.apply_pane_starts();
                !tabs(&mut app).active().starting()
            });
            set_permissions(&folder, Permissions::from_mode(0o700)).unwrap();
            let shown = shown(&mut app);
            assert!(
                alive(first),
                "{} ended it: {said} {shown}",
                folder.display()
            );
            assert!(tabs(&mut app).active().jarred(), "the tab changed: {shown}");
            assert!(said.contains(&folder.display().to_string()), "{said}");
        }
        restart(&mut app);
        lands_jarred(&mut app);
        scene.start(2);
        assert!(!alive(first), "two copies run");
        scene.close(&mut app);
    });
}

/// The folder this machine keeps its forwards' sockets in is missing and can't
/// be made: no restart could reach the host.
#[test]
fn a_restart_ends_nothing_on_its_host_with_nowhere_for_its_sockets_here() {
    let Some(scene) = Scene::new("rt-no-sockets") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let missing = scene.dir.path().join("missing").join("spyc");
        let place = app.runtime.jar_place.as_mut().unwrap();
        let dirs = std::mem::replace(&mut place.dirs, vec![missing.clone(), missing.join("jars")]);
        assert!(restart(&mut app), "premise: it asks");
        let said = app.flash_text().unwrap_or_default().to_owned();
        eventually("what was begun to land", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        app.runtime.jar_place.as_mut().unwrap().dirs = dirs;
        let shown = shown(&mut app);
        assert!(alive(first), "it was ended: {said} {shown}");
        assert!(tabs(&mut app).active().jarred(), "the tab changed: {shown}");
        assert!(said.contains(&missing.display().to_string()), "{said}");
        restart(&mut app);
        lands_jarred(&mut app);
        scene.start(2);
        assert!(!alive(first), "two copies run");
        scene.close(&mut app);
    });
}

/// The same where the folder shuts once the start has the tab, its host out
/// of reach until then: its worker asks last, ends nothing there and says why
/// in the tab, which `^a R` starts again once the folder is mended.
#[test]
fn a_folder_that_shuts_as_a_far_restart_waits_ends_nothing() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let Some(scene) = Scene::new("rt-no-room-late") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        scene.unreachable();
        restart(&mut app);
        assert!(tabs(&mut app).active().starting(), "premise: it waits");
        let tokens = scene.dir.path().join("tokens");
        set_permissions(&tokens, Permissions::from_mode(0o500)).unwrap();
        scene.note_way(None, &[]);
        eventually("the start to land", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
        });
        eventually("the tab to say why", || {
            shown(&mut app).contains("can't be written")
        });
        set_permissions(&tokens, Permissions::from_mode(0o700)).unwrap();
        assert!(alive(first), "it was ended: {}", shown(&mut app));
        assert_eq!(scene.starts().len(), 1);
        restart(&mut app);
        lands_jarred(&mut app);
        scene.start(2);
        assert!(!alive(first), "two copies run");
        scene.close(&mut app);
    });
}
