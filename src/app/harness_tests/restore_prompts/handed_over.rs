//! A tab whose program has ended, in a session another spyc handed over, comes
//! back ended; after a quit it starts again. Each save here is as 3.0.0 writes
//! it: a handover's names no spyc, a quit's names the one that saved it.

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
/// starts the agent, back in its conversation. A quit's save starts it at once.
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
