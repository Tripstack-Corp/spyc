//! #2788 on another host: a command that its save says had ended stays ended.

use super::ended_away::{Left, ended_saved_as, ended_with_no_spyc, kill, lands, left_ended};
use super::*;

/// spyc saw it end before it crashed.
#[test]
fn a_far_command_saved_as_ended_isnt_run_again() {
    let Some(scene) = Scene::new("rt-away-ended") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_with_no_spyc(scene, SavedProgramState::Ended, Left::Word);
        let says = "ended. Its output and exit";
        left_ended(scene, &mut app, "(exit unknown)", says);
    });
}

/// So it is for an agent there, and `^a R` starts it.
#[test]
fn a_far_agent_saved_as_ended_stays_ended() {
    let Some(scene) = Scene::new("rt-ended-agent") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_saved_as(scene, Left::Word, |tab| {
            tab.agent_hint = Some(crate::state::sessions::AgentKind::Claude);
            tab.program_state = SavedProgramState::Ended;
        });
        left_ended(
            scene,
            &mut app,
            "(exit unknown)",
            "ended. Its output and exit",
        );
        restart(&mut app);
        land(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// The save of `app`, restored by another spyc, landed.
fn restored_again(scene: &Scene, mut app: App) -> App {
    let (manifest, _) = saved(&mut app);
    std::mem::forget(app);
    let mut app = scene.app();
    app.restore_session(&manifest);
    lands(&mut app);
    app
}

/// It ended by itself, then spyc quit: the save the quit makes last, once its
/// jar has gone, says so still.
#[test]
fn a_far_command_that_ended_before_a_quit_isnt_run_again() {
    let Some(scene) = Scene::new("rt-ended-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        kill(first);
        eventually("the tab to have the end", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().is_closed()
        });
        app.save_session();
        app.run_teardown();
        drop(app);
        let mut manifest = crate::state::sessions::load_manifests().remove(0);
        left_by_a_gone_spyc(&mut manifest);

        let mut app = scene.app();
        app.restore_session(&manifest);
        lands(&mut app);
        left_ended(
            scene,
            &mut app,
            "(exit unknown)",
            "ended. Its output and exit",
        );
    });
}

/// A save whose jar spyc never heard has only the host's word that it ran, and
/// the next save goes on from that.
#[test]
fn a_far_command_never_heard_stays_ended_over_two_restores() {
    let Some(scene) = Scene::new("rt-away-unheard") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_saved_as(scene, Left::Word, |tab| {
            tab.remote.as_mut().expect("a far tab").instance.clear();
        });
        left_ended(
            scene,
            &mut app,
            "(exit unknown)",
            "ended. Its output and exit",
        );
        for _ in 0..2 {
            app = restored_again(scene, app);
            left_ended(
                scene,
                &mut app,
                "(exit unknown)",
                "ended. Its output and exit",
            );
        }
    });
}

/// The host says, as spyc quits, that a program it had no link to has gone. The
/// quit ended nothing, so its save goes on saying that the program ran.
#[test]
fn a_quit_that_finds_a_far_command_gone_doesnt_say_it_ran_nothing() {
    let Some(scene) = Scene::new("rt-gone-at-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        app.save_session();
        let info = tabs(&mut app).active_info();
        let (id, far) = (info.id.clone(), info.far.clone().expect("a far tab"));
        far.jar_gone();
        app.save_far_ends(&[(id, far)]);
        let saved = crate::state::sessions::load_manifests().remove(0);
        let tab = &saved.projects[0].tabs[0];
        assert_eq!(tab.program_state, SavedProgramState::Running, "{tab:?}");
        let remote = tab.remote.as_ref().expect("a far tab's");
        assert!(remote.socket.is_empty(), "it would be asked for: {tab:?}");
        kill(first);
    });
}
