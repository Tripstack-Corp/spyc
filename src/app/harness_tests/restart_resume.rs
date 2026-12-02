//! #1608: `^a R` on an agent's tab starts the agent again in its slot and
//! picks its conversation back up: the one a session save records for the tab,
//! rebuilt as `spyc -r` rebuilds it. Updating an agent in a running tab is then
//! one key, not a restart and a hunt through `/resume`.

use super::claude_home::{app_with_default, claude_tab, conversation, hook_reports, with_rc_home};
use super::*;
use crate::pane::tabs::PendingResumeSend;
use serde_json::json;
use std::path::Path;

/// The conversation the first Claude tab runs.
const MINE: &str = "c1a0de00-0000-4000-8000-0000000001a1";
/// Another tab's conversation in the same directory, written after `MINE`,
/// so it is the newest there.
const THEIRS: &str = "c1a0de00-0000-4000-8000-0000000001b2";

/// What the tab at `idx` will type once its agent has drawn: the conversation
/// in its pending `/resume`, if any.
fn resumes(app: &App, idx: usize) -> Option<String> {
    let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[idx].info;
    match &info.pending_resume_send {
        Some(PendingResumeSend::Text { sid, .. }) => Some(sid.clone()),
        _ => None,
    }
}

fn switch_to(app: &mut App, idx: usize) {
    app.runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .unwrap()
        .switch_to(idx);
}

/// A Claude tab in `dir` whose hook has named `sid` as its conversation.
fn claude_on(app: &mut App, dir: &Path, sid: &str) {
    let _ = std::fs::remove_file(dir.join("claude.argv"));
    let pane = claude_tab(app, dir);
    hook_reports(
        app,
        json!({"status": "idle", "pane_id": pane, "session_id": sid}),
    );
}

/// Two Claude tabs in one directory: each restarts into its own conversation,
/// never the newest one there, and claude starts with no `--resume` (its flag
/// crashes at mount) and is handed the conversation by `/resume`.
#[test]
#[ignore = "red until ^a R resumes an agent's conversation (#1608)"]
fn two_claude_tabs_in_one_directory_each_restart_into_their_own_conversation() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the first tab's conversation", false);
        conversation(&home, &dir, THEIRS, "the second tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            claude_on(&mut app, &dir, MINE);
            claude_on(&mut app, &dir, THEIRS);

            for (idx, sid) in [(0, MINE), (1, THEIRS)] {
                switch_to(&mut app, idx);
                std::fs::remove_file(dir.join("claude.argv")).unwrap();
                app.restart_active_tab_now();
                assert!(
                    agent_argv(&dir, "claude").is_empty(),
                    "claude starts with no flags"
                );
                assert_eq!(resumes(&app, idx).as_deref(), Some(sid), "tab {}", idx + 1);
                let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[idx].info;
                assert_eq!(
                    info.live_session_id.as_deref(),
                    Some(sid),
                    "the restart pins it"
                );
            }
            let flash = app.flash_text().unwrap_or_default();
            assert!(
                flash.contains("resum"),
                "the flash says it resumes: {flash}"
            );
        });
    });
}

/// A tab whose own conversation isn't known yet never takes another tab's,
/// even the one claude records as started beside it: it starts fresh.
#[test]
fn a_claude_tab_never_restarts_into_another_tabs_conversation() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, THEIRS, "the first tab's conversation", true);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            claude_on(&mut app, &dir, THEIRS);
            let _ = std::fs::remove_file(dir.join("claude.argv"));
            claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 1), None, "the second tab takes nothing");
        });
    });
}

/// A Claude tab with no conversation yet starts fresh, types nothing, and
/// says why.
#[test]
#[ignore = "red until ^a R resumes an agent's conversation (#1608)"]
fn a_claude_tab_with_no_conversation_restarts_fresh_and_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        std::fs::create_dir_all(&home).unwrap();
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 0), None);
            let flash = app.flash_text().unwrap_or_default();
            assert!(
                flash.contains("fresh"),
                "the flash says it starts fresh: {flash}"
            );
        });
    });
}

/// The confirm for a running agent's tab says what `y` does to it.
#[test]
#[ignore = "red until ^a R resumes an agent's conversation (#1608)"]
fn the_confirm_for_a_running_claude_tab_says_it_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            claude_on(&mut app, &dir, MINE);
            app.restart_active_tab();
            match &app.state.mode {
                Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane) => {
                    assert!(p.prefix.contains("resume"), "{}", p.prefix);
                }
                _ => panic!("a running tab's restart asks first"),
            }
        });
    });
}

/// `:hooks on!` restarts a Claude tab into its own conversation too, not the
/// newest in its directory.
#[test]
#[ignore = "red until ^a R resumes an agent's conversation (#1608)"]
fn the_hooks_restart_resumes_the_tabs_own_conversation() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        conversation(&home, &dir, THEIRS, "a newer one beside it", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            claude_on(&mut app, &dir, MINE);
            let id = app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_info()
                .id
                .clone();
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_claude_tab(&id);
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 0).as_deref(), Some(MINE));
        });
    });
}

/// A codex tab restarts as `codex resume <its rollout>`, in its own home.
#[test]
#[ignore = "red until ^a R resumes an agent's conversation (#1608)"]
fn a_codex_tab_restarts_into_its_rollout() {
    use super::codex_home::{SID, launch, rollout};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let home = cwd.join("custom");
        let mut app = App::test_app(cwd.clone());
        launch(&mut app, &cwd, &home);
        rollout(&home, "the tab's conversation");
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut()
            .codex_session_id = Some(SID.into());
        app.restart_active_tab_now();
        assert_eq!(agent_argv(&cwd, "codex"), ["--no-daemon", "resume", SID]);
        assert_eq!(
            std::fs::read_to_string(cwd.join("codex.argv.home"))
                .unwrap()
                .trim(),
            home.to_str().unwrap()
        );
    });
}

/// A shell running an agent restarts its shell and types nothing: the agent's
/// conversation isn't the shell's to resume.
#[test]
fn a_shell_running_claude_restarts_its_shell_and_types_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir);
        app.open_pane_tab("cat");
        let info = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut();
        info.running = Some(crate::pane::RunningAgent {
            kind: crate::state::sessions::AgentKind::Claude,
            pid: 1,
            started_epoch_secs: 1,
            backgrounded: false,
            on_shared_daemon: false,
        });
        info.live_session_id = Some(MINE.into());
        app.restart_active_tab_now();
        let info = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .unwrap()
            .active_info();
        assert_eq!(info.command, "cat");
        assert_eq!(resumes(&app, 0), None);
    });
}
