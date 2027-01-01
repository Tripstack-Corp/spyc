//! A prompt on a remote agent's command line is sent once, as a local tab's is.

use super::*;

/// A `claude` that notes each start as [`Scene::noting`] does, then waits.
fn fake_claude(scene: &Scene) -> PathBuf {
    let agent = scene.dir.path().join("claude");
    let body = format!(
        "#!/bin/sh\necho \"$$ $HOME $PWD\" >> {}\nexec cat\n",
        scene.noted().display()
    );
    crate::fork_lock::write_program(&agent, body).expect("write the fake claude");
    agent
}

/// `:tab @<host> claude [prompt]`, landed: its pid.
fn agent_tab(scene: &Scene, app: &mut App, prompt: &str) -> i32 {
    let agent = fake_claude(scene);
    app.dispatch_command(&format!("tab @{} {}{prompt}", scene.name, agent.display()));
    lands_jarred(app);
    scene.start(1)
}

const PROMPT: &str = " 'delete the old branches'";

/// `:q` then `spyc -r`: the tab is there, not started, and says that `^a R`
/// sends its prompt again, which `^a R` does.
#[test]
fn a_restore_sends_a_remote_agent_no_prompt_again() {
    let Some(scene) = Scene::new("rt-prompt") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        agent_tab(scene, &mut app, PROMPT);
        let (as_it_ran, _) = saved(&mut app);
        app.state.session_id = Some(crate::state::sessions::new_id());
        app.save_session();
        let id = app.state.session_id.expect("a session");
        app.run_teardown();
        drop(app);
        let mut quit = crate::state::sessions::load_manifests()
            .into_iter()
            .find(|m| m.id == id)
            .expect("the quit's save");
        left_by_a_gone_spyc(&mut quit);
        // As the quit saved it, and as a crash just before would have.
        for manifest in [&quit, &as_it_ran] {
            let mut app = scene.app();
            app.restore_session(manifest);
            eventually("the tab to settle", || {
                app.apply_pane_starts();
                !tabs(&mut app).active().starting()
            });
            eventually("the tab to say how its prompt goes", || {
                shown(&mut app).contains("send its prompt again")
            });
            assert_eq!(scene.starts().len(), 1, "sent again");
            assert_eq!(host_of(&mut app).as_deref(), Some("rt-prompt"));
            drop(app);
        }
        let mut app = scene.app();
        app.restore_session(&quit);
        assert_eq!(app.unstarted_for_their_prompts(), 1, "not counted as held");
        restart(&mut app);
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// Held where spyc can't tell what the command starts, the tab says that, and
/// calls it no agent.
#[test]
fn a_remote_tab_whose_program_spyc_cant_tell_says_so() {
    let Some(scene) = Scene::new("rt-prompt-what") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let agent = fake_claude(scene);
        let command = format!("env $NOTHING_SET {} 'fix it'", agent.display());
        app.dispatch_command(&format!("tab @{} {command}", scene.name));
        lands_jarred(&mut app);
        scene.start(1);
        let (as_it_ran, _) = saved(&mut app);
        app.run_teardown();
        drop(app);
        let mut app = scene.app();
        app.restore_session(&as_it_ran);
        eventually("the tab to say why it is held", || {
            app.apply_pane_starts();
            shown(&mut app).contains("wasn't started, as that might send a prompt again")
        });
        let said = shown(&mut app);
        assert!(!said.contains("agent"), "{said}");
        assert_eq!(scene.starts().len(), 1, "sent again");
    });
}

/// While its program runs there, the tab is taken back, prompt or none.
#[test]
fn a_remote_agent_given_a_prompt_is_taken_back_while_it_runs() {
    let Some(scene) = Scene::new("rt-prompt-back") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = agent_tab(scene, &mut app, PROMPT);
        let (manifest, _) = saved(&mut app);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);
        let mut app = scene.app();
        app.restore_session(&manifest);
        lands_jarred(&mut app);
        assert_eq!(scene.start(1), first);
        scene.close(&mut app);
    });
}

/// An agent given no prompt starts again, as a local one does.
#[test]
fn a_remote_agent_given_no_prompt_starts_again() {
    let Some(scene) = Scene::new("rt-no-prompt") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        agent_tab(scene, &mut app, " --model opus");
        let (manifest, _) = saved(&mut app);
        app.run_teardown();
        drop(app);
        let mut app = scene.app();
        app.restore_session(&manifest);
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
    });
}

/// `^a F` on a remote agent that has its prompt opens no copy that would be
/// sent it again, and says why.
#[test]
fn a_fork_sends_a_remote_agents_prompt_to_no_other_copy() {
    let Some(scene) = Scene::new("rt-prompt-f") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        agent_tab(scene, &mut app, PROMPT);
        app.fork_active_tab();
        assert_eq!(tabs(&mut app).len(), 1, "a fork sent the prompt again");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("prompt"), "{said}");
        scene.start(1);
        scene.close(&mut app);
    });
}
