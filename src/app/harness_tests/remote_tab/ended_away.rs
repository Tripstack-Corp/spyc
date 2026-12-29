//! #2788 on another host: a command that ended there with no spyc here isn't
//! run again by `spyc -r`, unless a quit ended it.

use super::*;
use crate::state::sessions::SavedTab;

/// What is left of a tab's command once its program has ended there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Left {
    /// Its jar, which has the end.
    Jar,
    /// Nothing but the host's word that it has gone.
    Word,
}

/// A tab's program ends on its host with no spyc here, its save saying
/// `state`, and `left` of it; then a restore, landed.
pub(super) fn ended_with_no_spyc(scene: &Scene, state: SavedProgramState, left: Left) -> App {
    ended_saved_as(scene, left, |tab| tab.program_state = state)
}

/// [`ended_with_no_spyc`], its save, which says that it runs, changed by `edit`.
pub(super) fn ended_saved_as(scene: &Scene, left: Left, edit: impl FnOnce(&mut SavedTab)) -> App {
    let mut app = scene.app();
    let first = scene.tab(&mut app);
    let (mut manifest, tab) = saved(&mut app);
    assert_eq!(tab.program_state, SavedProgramState::Running, "premise");
    edit(&mut manifest.projects[0].tabs[0]);
    let socket = PathBuf::from(tab.remote.expect("premise: a far tab").socket);
    crate::remote::ssh::hosts().end(scene.name);
    tabs(&mut app).active().host.sever_jar();
    std::mem::forget(app);
    let jar: i32 = (super::super::jar_start::jar_says(&socket, "pid"))
        .and_then(|pid| pid.parse().ok())
        .expect("premise: its jar runs");
    kill(first);
    eventually("the jar to have the end", || {
        super::super::jar_start::jar_says(&socket, "exit").is_some()
    });
    if left == Left::Word {
        kill(jar);
        eventually("the jar to go", || !alive(jar));
    }
    let mut app = scene.app();
    app.restore_session(&manifest);
    lands(&mut app);
    app
}

/// Do what the loop does until the active tab has landed.
pub(super) fn lands(app: &mut App) {
    eventually("the tab to land", || {
        app.apply_pane_starts();
        app.drain_pane_output();
        tabs(app).mark_exited();
        let pane = tabs(app).active();
        !pane.starting() && (pane.is_closed() || pane.process_id().is_some() || pane.jarred())
    });
}

pub(super) fn kill(pid: i32) {
    let pid = rustix::process::Pid::from_raw(pid).expect("a pid");
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
}

fn label(app: &mut App) -> String {
    let label = &tabs(app).active_info().label;
    label.as_given(crate::pane::tabs::AsGiven::ForTest).into()
}

/// The tab shows its end, and nothing ran a second time.
pub(super) fn left_ended(scene: &Scene, app: &mut App, mark: &str, says: &str) {
    eventually("the tab to read its end, or another start", || {
        app.drain_pane_output();
        tabs(app).mark_exited();
        scene.starts().len() > 1 || label(app).ends_with(']') && shown(app).contains(says)
    });
    assert_eq!(scene.starts().len(), 1, "it ran again: {}", shown(app));
    assert!(label(app).ends_with(mark), "{}", label(app));
}

#[test]
fn a_far_command_whose_jar_has_its_end_isnt_run_again() {
    let Some(scene) = Scene::new("rt-away-jar") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_with_no_spyc(scene, SavedProgramState::Running, Left::Jar);
        let says = "this ended while no spyc was here. ^a R runs it again";
        left_ended(scene, &mut app, "[exited signal 9]", says);
    });
}

/// Nothing has the end: `:start-held` runs it, once.
#[test]
fn a_far_command_whose_jar_has_gone_isnt_run_again() {
    let Some(scene) = Scene::new("rt-away-gone") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_with_no_spyc(scene, SavedProgramState::Running, Left::Word);
        let says = "wasn't run again";
        left_ended(scene, &mut app, "[exit unknown]", says);
        let _ = app.dispatch_command("start-held");
        assert!(matches!(app.state.mode, Mode::Prompting(_)), "not offered");
        app.note_frame_drawn(app.runtime.inputs_handled);
        app.runtime.inputs_handled += 1;
        app.handle_key(key('y')).expect("answer y");
        land(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// The save says that a quit told it to end: it runs again.
#[test]
fn a_far_command_a_quit_ended_is_run_again() {
    let Some(scene) = Scene::new("rt-away-quit") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_with_no_spyc(scene, SavedProgramState::ToldToEnd, Left::Jar);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// A signal that no quit sent ends an agent there: its tab starts again, as one
/// here does.
#[test]
fn a_far_agent_a_signal_ended_starts_again() {
    let Some(scene) = Scene::new("rt-away-agent") else {
        return;
    };
    scene.run(|scene| {
        let mut app = ended_saved_as(scene, Left::Jar, |tab| {
            tab.agent_hint = Some(crate::state::sessions::AgentKind::Claude);
        });
        eventually("its end, or another start", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            scene.starts().len() > 1 || label(&mut app).ends_with(']')
        });
        let said = shown(&mut app);
        assert_eq!(scene.starts().len(), 2, "it was left ended: {said}");
        scene.close(&mut app);
    });
}
