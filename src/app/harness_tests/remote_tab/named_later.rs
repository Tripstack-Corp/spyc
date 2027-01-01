//! #2816: a restored tab whose host the settings didn't name starts once they do, once, and as
//! the restore would have started it.

use super::*;
use crate::state::sessions;

/// The session as a quit saves it, with a tab on the scene's host whose program that quit
/// ended.
fn quit_with_a_tab(scene: &Scene) -> Manifest {
    let mut app = scene.app();
    let first = scene.tab(&mut app);
    app.state.session_id = Some(sessions::new_id());
    app.save_session();
    let id = app.state.session_id.expect("a session");
    app.run_teardown();
    assert!(!alive(first), "premise: the quit ended it");
    let mut quit = (sessions::load_manifests().into_iter())
        .find(|m| m.id == id)
        .expect("the quit's save");
    left_by_a_gone_spyc(&mut quit);
    quit
}

/// An App whose settings name no host, with `manifest` restored.
fn restored_unnamed(scene: &Scene, manifest: &Manifest) -> App {
    crate::remote::ssh::hosts().forget_way(scene.name);
    let mut app = jar_app(scene.dir.path(), built_jar(), Duration::from_secs(5));
    app.restore_session(manifest);
    app
}

/// The start can't go on for want of the host, and its tab says so: once it has failed, or,
/// where the program may still run there, as it goes on trying.
fn failed_unnamed(app: &mut App) {
    land(app);
    super::back::says_on_screen(app, "knows no host named");
}

/// The settings are read again and name the host, `production` or not, which the test's own
/// `ssh` reaches.
fn named_now(scene: &Scene, app: &mut App, production: bool) {
    scene.note_way(None, &[]);
    let mut config = app.state.active_project().config.clone();
    let alias = scene.ssh.client().host.to_string();
    config.remote.hosts.insert(scene.name.into(), alias);
    if production {
        config.remote.production.insert(scene.name.into());
    }
    app.adopt_config(config);
}

/// It starts in its own place, leaving the keys where they are, and a second reload starts
/// nothing more.
#[test]
fn a_tab_starts_once_the_settings_name_its_host() {
    let Some(scene) = Scene::new("rt-named") else {
        return;
    };
    scene.run(|scene| {
        let manifest = quit_with_a_tab(scene);
        let id = manifest.projects[0].tabs[0].pane_id.clone();
        let mut app = restored_unnamed(scene, &manifest);
        failed_unnamed(&mut app);
        app.set_pane_focus(false);

        named_now(scene, &mut app, false);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(said.contains("reloaded"), "the reload's word: {said:?}");
        assert!(!app.state.pane_focused(), "it took the keys");
        lands_jarred(&mut app);
        scene.start(2);
        assert_eq!(tabs(&mut app).len(), 1);
        assert_eq!(tabs(&mut app).active_info().id, id, "another tab's id");

        named_now(scene, &mut app, false);
        assert!(!tabs(&mut app).active().starting(), "started again");
        assert!(tabs(&mut app).active().jarred());
        scene.close(&mut app);
        assert_eq!(scene.starts().len(), 2);
    });
}

/// The reload may be read before the start has failed: that failure is the one that looks.
#[test]
fn a_tab_starts_when_its_host_was_named_before_its_start_failed() {
    let Some(scene) = Scene::new("rt-named-first") else {
        return;
    };
    scene.run(|scene| {
        let manifest = quit_with_a_tab(scene);
        let mut app = restored_unnamed(scene, &manifest);
        eventually("the start to fail", || !app.runtime.pane_starts.is_empty());
        named_now(scene, &mut app, false);
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
        assert_eq!(scene.starts().len(), 2);
    });
}

/// A tab of a project out of view starts there.
#[test]
fn a_tab_of_a_project_out_of_view_starts_once_its_host_is_named() {
    let Some(scene) = Scene::new("rt-named-away") else {
        return;
    };
    scene.run(|scene| {
        let manifest = quit_with_a_tab(scene);
        let mut app = restored_unnamed(scene, &manifest);
        failed_unnamed(&mut app);
        let one = app.state.active;
        let two = scene.dir.path().join("two");
        std::fs::create_dir_all(&two).unwrap();
        let two = app.add_test_project(&two);
        app.switch_project(two);
        app.land_in(one, |app| named_now(scene, app, false));
        assert_eq!(app.state.active, two);
        app.switch_project(one);
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// Where the program may still run on the host, `^a R` asks, so the tab waits for it, and its
/// program is left as it is.
#[test]
fn a_tab_whose_program_may_run_waits_for_its_restart_key() {
    let Some(scene) = Scene::new("rt-named-runs") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);
        let mut app = restored_unnamed(scene, &manifest);
        failed_unnamed(&mut app);

        named_now(scene, &mut app, false);
        assert!(!tabs(&mut app).active().starting(), "it didn't wait");
        assert!(alive(first));
        assert!(restart(&mut app), "premise: `^a R` asks");
        lands_jarred(&mut app);
        eventually("the first to end", || !alive(first));
        scene.start(2);
        scene.close(&mut app);
    });
}

/// `^a R` asks on a production host, so a tab there waits for it too.
#[test]
fn a_tab_whose_host_is_named_a_production_one_waits_for_its_restart_key() {
    let Some(scene) = Scene::new("rt-named-prod") else {
        return;
    };
    scene.run(|scene| {
        let manifest = quit_with_a_tab(scene);
        let mut app = restored_unnamed(scene, &manifest);
        failed_unnamed(&mut app);
        named_now(scene, &mut app, true);
        assert!(!tabs(&mut app).active().starting(), "it didn't wait");
        assert_eq!(scene.starts().len(), 1);
        assert!(restart(&mut app), "premise: `^a R` asks");
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}
