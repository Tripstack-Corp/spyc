//! A tab whose program has ended, in a session another spyc handed over, comes
//! back ended. After a quit it does where the save says that it had ended and
//! names what ran, and starts again otherwise. A handover's save names no spyc,
//! as 3.0.0 writes it, and a quit's names the one that saved it.

use super::*;
use crate::pane::tabs::PendingResumeSend;
use crate::state::sessions::SavedProgramState;

/// [`session_of`], saved by a handover, or by a spyc that has quit since.
fn saved_by(saved: &[SavedTab], handover: bool) -> Manifest {
    let mut manifest = session_of(saved);
    if handover {
        manifest.pid = None;
        manifest.process_started = None;
    }
    assert_eq!(manifest.handed_over(), handover);
    manifest
}

/// A process that has ended, by the pid and start it had.
fn ended_process() -> crate::state::sessions::JarProcess {
    use crate::fork_lock::Fork as _;
    let mut child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .fork_spawn()
        .unwrap();
    let process = crate::pane::jar::process_of(child.id()).expect("premise: it runs");
    child.kill().unwrap();
    child.wait().unwrap();
    process
}

/// `dir`'s claude, whose conversation is [`OTHER`], as a save names it once it
/// has ended: its exit seen, or its jar gone since the save.
fn ended_claude(dir: &Path, state: SavedProgramState) -> SavedTab {
    let home = dir.join("claude-home");
    super::super::claude_home::conversation(&home, dir, OTHER, "hello", false);
    let program = fake_agent(dir, "claude").display().to_string();
    let mut saved = agent_tab(dir, "claude", &program);
    saved.claude_home = Some(home);
    saved.agent_session_id = Some(OTHER.into());
    saved.pane_id = "its-pane".into();
    saved.claim_owner = "its-owner".into();
    saved.program_state = state;
    if state != SavedProgramState::Ended {
        saved.jar_program = Some(ended_process());
        saved.jar_socket = Some(dir.join("gone.sock"));
    }
    saved
}

/// An agent's tab comes back from a handover ended, itself in every way: `^a R`
/// starts the agent, back in its conversation. A quit's save, which names nothing
/// that ran here or has it running, starts it at once.
#[test]
fn an_ended_agents_tab_comes_back_ended_from_a_handover_alone() {
    use SavedProgramState::{Ended, Running, ToldToEnd};
    for state in [Ended, Running, ToldToEnd] {
        for handover in [true, false] {
            let tmp = short_dir();
            crate::state::with_state_root(&tmp.path().join("state"), || {
                let dir = std::fs::canonicalize(tmp.path()).unwrap();
                let saved = ended_claude(&dir, state);
                let mut app = App::test_app_in_jars(dir, &tmp);
                app.restore_session(&saved_by(std::slice::from_ref(&saved), handover));
                app.land_starting_tabs();
                if !handover {
                    assert!(!unstarted(&mut app, 0), "{state:?}: a quit's tab starts");
                    return;
                }
                assert!(unstarted(&mut app, 0), "{state:?}: the handover started it");
                let entry = &tabs(&mut app).tabs()[0];
                assert!(entry.info.pending_resume_send.is_none(), "nothing is typed");
                assert_eq!(entry.info.id, "its-pane");
                assert_eq!(entry.info.claim_owner, "its-owner");
                let again = saved_at(&mut app, 0);
                assert_eq!(again.program_state, SavedProgramState::Ended);
                assert_eq!(again.agent_session_id.as_deref(), Some(OTHER));
                assert_eq!(again.command, saved.command);

                app.restart_tab_now(0);
                app.land_starting_tabs();
                assert!(!unstarted(&mut app, 0), "{state:?}: ^a R starts it");
                let info = tabs(&mut app).active_info();
                assert!(!info.came_back_ended);
                assert!(
                    matches!(&info.pending_resume_send,
                        Some(PendingResumeSend::Text { sid, .. }) if sid == OTHER),
                    "{state:?}: back in its conversation"
                );
            });
        }
    }
}

/// A tab whose conversation spyc never knew isn't given another tab's: codex,
/// asked by where and when it started, would name the newest.
#[test]
fn an_ended_tab_with_no_known_conversation_is_given_none() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut saved = ended_claude(&dir, SavedProgramState::Ended);
        saved.agent_session_id = None;
        let home = saved.claude_home.clone().unwrap();
        let mut app = App::test_app(dir.clone());
        app.restore_session(&saved_by(&[saved], true));
        super::super::claude_home::conversation(&home, &dir, OTHER, "hello", true);
        assert_eq!(saved_at(&mut app, 0).agent_session_id, None);
    });
}

/// It comes back at the size its split leaves the pane, as a tab that starts
/// does: drawing it changes nothing.
#[test]
fn an_ended_tab_comes_back_at_the_size_its_split_leaves_it() {
    use ratatui::{Terminal, backend::TestBackend};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut manifest = saved_by(&[ended_claude(&dir, SavedProgramState::Ended)], true);
        manifest.projects[0].vsplit = Some(crate::state::sessions::SavedVsplit {
            width_pct: 40,
            full_height: true,
            focus_right: false,
            preview_path: None,
            right_cwd: Some(dir.clone()),
            right_column: None,
        });
        let mut app = App::test_app(dir);
        app.view.term_size = (120, 40);
        app.restore_session(&manifest);
        assert!(unstarted(&mut app, 0), "premise: it came back ended");
        let size = |app: &mut App| tabs(app).tabs()[0].pane.host.last_size;
        let opened = size(&mut app);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        assert_eq!(opened, size(&mut app));
        assert!(opened.1 < 120, "premise: the split narrows the pane");
    });
}

/// `dir`'s `agent`, claude or codex, as a quit saves one that had ended by itself.
fn ended_before_the_quit(dir: &Path, agent: &str) -> SavedTab {
    let mut saved = ended_claude(dir, SavedProgramState::Ended);
    saved.jar_program = Some(ended_process());
    saved.jar_socket = Some(dir.join("gone.sock"));
    if agent == "codex" {
        saved.command = fake_agent(dir, "codex").display().to_string();
        saved.agent_kind = crate::state::sessions::AgentKind::Codex;
        saved.claude_home = None;
        let home = dir.join("codex-home");
        std::fs::create_dir(&home).unwrap();
        saved.codex_home = Some(home);
    }
    saved
}

/// An agent its spyc saw end stays ended after a quit too, where its save names
/// what ran. The tab is itself in every way, and `^a R` starts the agent, back in
/// its conversation: claude's typed to it, codex's in its command.
#[test]
fn an_agent_saved_as_ended_stays_ended_after_a_quit() {
    for agent in ["claude", "codex"] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let saved = ended_before_the_quit(&dir, agent);
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&saved_by(std::slice::from_ref(&saved), false));
            app.land_starting_tabs();
            assert!(unstarted(&mut app, 0), "{agent}: it was started");
            let entry = &tabs(&mut app).tabs()[0];
            assert!(entry.info.pending_resume_send.is_none(), "nothing is typed");
            assert_eq!(entry.info.id, "its-pane");
            assert_eq!(entry.info.claim_owner, "its-owner");
            let again = saved_at(&mut app, 0);
            assert_eq!(again.program_state, SavedProgramState::Ended);
            assert!(again.says_it_ran(), "the next restore would start it");
            assert_eq!(again.agent_session_id.as_deref(), Some(OTHER));
            assert_eq!(again.command, saved.command);

            app.restart_tab_now(0);
            app.land_starting_tabs();
            assert!(!unstarted(&mut app, 0), "{agent}: ^a R starts it");
            if agent == "codex" {
                let argv = agent_argv(&dir, agent);
                assert!(argv.ends_with(&["resume".into(), OTHER.into()]), "{argv:?}");
            } else {
                assert!(
                    matches!(&tabs(&mut app).active_info().pending_resume_send,
                        Some(PendingResumeSend::Text { sid, .. }) if sid == OTHER),
                    "back in its conversation"
                );
            }
        });
    }
}

/// The session of a spyc that runs, beside this one, whose tab is `tab`'s agent in
/// the same conversation.
fn another_spyc_went_on_with(tab: &SavedTab) {
    let mut running = session_of(&[SavedTab {
        program_state: SavedProgramState::Running,
        pane_id: "their-pane".into(),
        ..tab.clone()
    }]);
    let live = std::os::unix::process::parent_id();
    running.id = 8;
    running.name = "RUNNING".into();
    running.pid = Some(live);
    running.process_started = Some(super::super::manifest_v2::started_at(live));
    assert!(running.running(), "premise: that spyc runs");
    crate::state::sessions::save_session(&running).unwrap();
}

/// An agent left ended whose conversation the user went on with in another spyc:
/// `^a R` and `:start-held` start it fresh and say why, as a restore does, never
/// a second agent in that conversation (SPYC-TRAP `restore-skips-held-conversations`).
#[test]
fn an_ended_agent_whose_conversation_another_spyc_has_starts_fresh() {
    for (agent, by_hand) in [
        ("codex", true),
        ("codex", false),
        ("claude", true),
        ("claude", false),
    ] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let saved = ended_before_the_quit(&dir, agent);
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&saved_by(std::slice::from_ref(&saved), false));
            app.land_starting_tabs();
            assert!(unstarted(&mut app, 0), "premise: {agent} is left ended");
            another_spyc_went_on_with(&saved);

            app.state.flash = None;
            if by_hand {
                app.restart_tab_now(0);
            } else {
                let _ = app.dispatch_command("start-held");
                app.note_frame_drawn(app.runtime.inputs_handled);
                app.runtime.inputs_handled += 1;
                app.handle_key(key('y')).unwrap();
            }
            let said = app.flash_text().unwrap_or_default().to_owned();
            app.land_starting_tabs();
            let said = format!("{said}; {}", app.flash_text().unwrap_or_default());
            assert!(!unstarted(&mut app, 0), "{agent}: not started: {said}");
            let typed = &tabs(&mut app).active_info().pending_resume_send;
            assert!(typed.is_none(), "{agent}, {by_hand}: a second one resumes");
            if agent == "codex" {
                let argv = agent_argv(&dir, agent);
                assert!(!argv.contains(&"resume".into()), "{by_hand}: {argv:?}");
            }
            assert!(
                said.contains("another spyc has its conversation"),
                "{agent}, {by_hand}: {said}"
            );
        });
    }
}

/// Such an agent whose command gives it a prompt is asked about first, as any held
/// tab's is: a fresh start sends that prompt again, which a resume doesn't.
#[test]
fn an_ended_agent_that_would_start_fresh_is_asked_about_its_prompt() {
    for elsewhere in [true, false] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let mut saved = ended_before_the_quit(&dir, "claude");
            saved.command.push_str(" 'fix the tests'");
            let mut app = App::test_app_in_jars(dir, &tmp);
            app.restore_session(&saved_by(std::slice::from_ref(&saved), false));
            app.land_starting_tabs();
            assert!(unstarted(&mut app, 0), "premise: it is left ended");
            if elsewhere {
                another_spyc_went_on_with(&saved);
            }
            app.restart_active_tab();
            let asked = matches!(&app.state.mode, Mode::Prompting(p)
                if p.prefix.contains("sends any prompt again"));
            assert_eq!(asked, elsewhere, "{:?}", app.flash_text());
        });
    }
}
