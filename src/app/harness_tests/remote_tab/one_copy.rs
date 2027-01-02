//! spyc's programs go to a host once, for every tab that waits for them (#2874):
//! the copy goes on through `^a R` and the close of the tab that began it, and
//! ends when no tab waits any more. `spyc` follows the jar that a tab waits for.

use super::super::super::run::RunCtx;
use super::*;
use crate::ui::start_steps::Bar;

/// An `ssh` that notes each program it sends, and where.
fn noting_copies(scene: &Scene) -> (PathBuf, PathBuf) {
    let dir = scene.dir.path();
    let (path, noted) = (dir.join("copying-ssh"), dir.join("copies"));
    // A script that sends one renames it to its name, then says it is placed.
    let body = format!(
        "#!/bin/sh\ncase \"$*\" in *'echo placed'*) case \"$*\" in\n\
         *'$e/spyc-jar\" || exit 4'*) echo spyc-jar;;\n\
         *'$e/spyc\" || exit 4'*) echo spyc;;\n\
         *) echo another;; esac >> '{}';; esac\nexec '{}' \"$@\"\n",
        noted.display(),
        scene.ssh.client().program.display()
    );
    crate::fork_lock::write_program(&path, body).expect("write the noting ssh");
    (path, noted)
}

/// The programs sent, in order.
fn copies(noted: &std::path::Path) -> Vec<String> {
    let noted = std::fs::read_to_string(noted).unwrap_or_default();
    noted.lines().map(str::to_owned).collect()
}

/// Wait until the first program, the jar that a tab waits for, is partly sent.
fn partly_sent(app: &mut App, noted: &std::path::Path) {
    eventually("a part of the copy to go", || {
        let mut ctx = RunCtx::for_test();
        app.settle_start_steps(ctx.last_refresh, &mut ctx);
        let bar = app.view.start_steps.as_ref().map(|start| start.bar);
        let sent = copies(noted);
        assert!(
            sent.is_empty() || sent == ["spyc-jar"],
            "sent {sent:?} while the tab shows {bar:?}"
        );
        !sent.is_empty() && matches!(bar, Some(Bar::Sent(at)) if at > 0.0 && at < 1.0)
    });
}

/// A scene over a slow link, and an app that opened a tab there.
fn copying(scene: &Scene) -> (App, PathBuf) {
    let mut app = scene.app();
    let (ssh, noted) = noting_copies(scene);
    scene.note_way(Some(ssh), &[]);
    scene.ssh.relay().set_round_trip(Duration::from_millis(400));
    opens(scene, &mut app);
    partly_sent(&mut app, &noted);
    (app, noted)
}

/// Hold the link still, so that even a small program is no further along by the
/// time a test has done the next thing. Its round trip at zero lets all go on.
fn stands_still(scene: &Scene) {
    let relay = scene.ssh.relay();
    relay.set_round_trip(Duration::from_secs(600));
}

fn opens(scene: &Scene, app: &mut App) {
    let command = format!("tab @{} {}", scene.name, scene.noting());
    assert!(app.dispatch_command(&command).is_empty());
}

#[test]
fn a_restart_sends_nothing_again() {
    let Some(scene) = Scene::through_a_relay("rt-copy-restart") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, noted) = copying(scene);
        stands_still(scene);
        restart(&mut app);
        partly_sent(&mut app, &noted);
        restart(&mut app);
        scene.ssh.relay().set_round_trip(Duration::ZERO);
        lands_jarred(&mut app);
        assert_eq!(copies(&noted), ["spyc-jar", "spyc"]);
        scene.start(1);
        scene.close(&mut app);
        app.run_teardown();
    });
}

#[test]
fn a_tab_that_closes_leaves_the_copy_to_the_next() {
    let Some(scene) = Scene::through_a_relay("rt-copy-closed") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, noted) = copying(scene);
        stands_still(scene);
        opens(scene, &mut app);
        tabs(&mut app).switch_to(0);
        app.close_active_tab_now();
        partly_sent(&mut app, &noted);
        scene.ssh.relay().set_round_trip(Duration::ZERO);
        lands_jarred(&mut app);
        assert_eq!(copies(&noted), ["spyc-jar", "spyc"]);
        scene.start(1);
        scene.close(&mut app);
        app.run_teardown();
    });
}

/// Its last tab closed, the copy is given up at once: no whole program lies there.
#[test]
fn a_copy_ends_with_the_last_tab_that_waits() {
    let Some(scene) = Scene::through_a_relay("rt-copy-last") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, noted) = copying(scene);
        restart(&mut app);
        app.close_active_tab_now();
        eventually("both starts to end", || {
            app.apply_pane_starts();
            app.runtime.pane_starts.awaited() == 0
        });
        assert!(crate::remote::ssh::hosts().connected(scene.name).is_none());
        assert_eq!(copies(&noted), ["spyc-jar"]);
        assert_eq!(scene.starts().len(), 0);
        app.see_closes_out("test");
        app.run_teardown();
    });
}
