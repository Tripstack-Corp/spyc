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
            let said = shown(&mut app);
            assert_eq!(scene.starts().len(), 1, "sent again: {said}");
            assert!(said.contains("sends any prompt again"), "{said}");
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

/// `^a R` and `^a F` on a remote agent that has its prompt: the restart's
/// question says it is sent again, on an ended one too, and a fork sends
/// it to no other copy.
#[test]
fn a_restart_or_a_fork_says_so_before_it_sends_a_prompt_again() {
    let Some(scene) = Scene::new("rt-prompt-r") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = agent_tab(scene, &mut app, PROMPT);
        app.fork_active_tab();
        assert_eq!(tabs(&mut app).len(), 1, "a fork sent the prompt again");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("prompt"), "{said}");
        for ended in [false, true] {
            if ended {
                type_into(&mut app, b"\x04");
                eventually("the agent to end", || {
                    app.drain_pane_output();
                    !alive(first) && tabs(&mut app).active().is_closed()
                });
                tabs(&mut app).active_mut().try_harvest_exit_status();
            }
            app.restart_active_tab();
            let Mode::Prompting(p) = &app.state.mode else {
                panic!("sent again unasked, ended {ended}");
            };
            assert!(p.prefix.contains("sends its prompt again"), "{}", p.prefix);
            app.handle_key(key('n')).expect("answer n");
        }
        assert_eq!(scene.starts().len(), 1);
        scene.close_ended(&mut app);
    });
}
