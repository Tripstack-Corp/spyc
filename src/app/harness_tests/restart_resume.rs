//! #1608: `^a R` on an agent's tab starts the agent again in its slot and
//! picks its conversation back up: the one a session save records for the tab,
//! rebuilt as `spyc -r` rebuilds it. Updating an agent in a running tab is then
//! one key, not a restart and a hunt through `/resume`.

use super::claude_home::{app_with_default, claude_tab, conversation, hook_reports, with_rc_home};
use super::jar_start::short_dir;
use super::*;
use crate::mcp::test_support::Conn;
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
fn two_claude_tabs_in_one_directory_each_restart_into_their_own_conversation() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the first tab's conversation", false);
        conversation(&home, &dir, THEIRS, "the second tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, MINE);
            claude_on(&mut app, &dir, THEIRS);

            for (idx, sid) in [(0, MINE), (1, THEIRS)] {
                switch_to(&mut app, idx);
                std::fs::remove_file(dir.join("claude.argv")).unwrap();
                app.restart_active_tab_now();
                app.land_started_pane();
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

/// What the agent in the active tab is answered when it claims the worktree at
/// `wt`, over a connection of its own: whether it was refused, and the text.
fn claims_worktree(app: &mut App, wt: &Path) -> (bool, String) {
    let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
    let pane = tabs.active_info().id.clone();
    let args = json!({"path": wt, "reason": "agent A: merging"});
    let (tx, rx) = std::sync::mpsc::channel();
    let mut agent = Conn::open(app.view.project().context_path.clone(), tx);
    let mut ctx = crate::app::RunCtx::for_test();
    let reply = std::thread::scope(|s| {
        let agent = s.spawn(move || {
            agent.initialize(Some(&pane));
            agent.call(
                "tools/call",
                json!({"name": "claim_worktree", "arguments": args}),
            )
        });
        while !agent.is_finished() {
            if let Ok(request) = rx.recv_timeout(std::time::Duration::from_millis(5)) {
                ctx.mcp_pending.push(request);
                app.drain_mcp_pending(&mut ctx);
            }
        }
        agent.join().expect("the agent finishes")
    });
    let text = reply["result"]["content"][0]["text"].as_str();
    let text = text.unwrap_or_else(|| panic!("{reply}")).to_string();
    (reply["result"]["isError"] == true, text)
}

/// #2858: an agent that `^a R` starts again in its own conversation still has
/// the worktree it claimed, as it still has the files. One started afresh isn't
/// the agent that claimed it, and is told how to take the claim away.
#[test]
fn an_agent_restarted_into_its_conversation_still_has_its_worktree() {
    use crate::git::test_support::{fresh_repo, run_git};
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        let repo = fresh_repo(&dir);
        run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, MINE);
            let (refused, said) = claims_worktree(&mut app, &wt);
            assert!(!refused, "premise: {said}");

            app.restart_active_tab_now();
            app.land_started_pane();
            assert_eq!(resumes(&app, 0).as_deref(), Some(MINE), "premise");
            let (refused, said) = claims_worktree(&mut app, &wt);
            assert!(!refused, "{said}");
            assert!(said.contains("already"), "{said}");

            claude_tab(&mut app, &dir);
            let (refused, said) = claims_worktree(&mut app, &wt);
            assert!(refused, "another agent has it now: {said}");
            assert!(said.contains("release_worktree"), "{said}");
        });
    });
}

/// #2858: and so does one whose session another spyc took over, as after
/// `:upgrade` or `^d`: its tab is the same, though the project it is in opened
/// anew.
#[test]
fn an_agent_in_a_restored_tab_still_has_its_worktree() {
    use crate::git::test_support::{fresh_repo, run_git};
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = fresh_repo(&dir);
        run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab("cat"));
        let (refused, said) = claims_worktree(&mut app, &wt);
        assert!(!refused, "premise: {said}");
        let mut manifest = app.build_manifest();
        left_by_a_gone_spyc(&mut manifest);
        drop(app);

        let mut app = App::test_app_in_jars(dir, &tmp);
        app.restore_session(&manifest);
        let (refused, said) = claims_worktree(&mut app, &wt);
        assert!(!refused, "{said}");
        assert!(said.contains("already"), "{said}");
    });
}

/// #2009: a tab opened with the conversation joined to its flag saves without
/// it, and `^a R` starts claude without it and hands it the conversation once,
/// by `/resume`.
#[test]
fn a_claude_tab_opened_with_resume_equals_saves_and_restarts_without_it() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            let claude = fake_agent(&dir, "claude").display().to_string();
            let written = format!("{claude} --resume={MINE} --verbose");
            assert!(app.open_landed_tab_in(&written, &dir));
            assert_eq!(
                agent_argv(&dir, "claude"),
                [&format!("--resume={MINE}"), "--verbose"],
                "premise: the tab starts as written"
            );
            let pane = app.runtime.project().pane_tabs.as_ref().unwrap();
            let pane = pane.active_info().id.clone();
            hook_reports(
                &mut app,
                json!({"status": "idle", "pane_id": pane, "session_id": MINE}),
            );

            let saved = app.build_manifest().projects[0].tabs[0].clone();
            assert_eq!(saved.command, format!("{claude} --verbose"));
            assert_eq!(saved.agent_session_id.as_deref(), Some(MINE));

            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            assert_eq!(agent_argv(&dir, "claude"), ["--verbose"]);
            assert_eq!(resumes(&app, 0).as_deref(), Some(MINE));
        });
    });
}

/// A tab whose own conversation isn't known yet never takes another tab's,
/// even the one claude records as started beside it: it starts fresh.
#[test]
fn a_claude_tab_never_restarts_into_another_tabs_conversation() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, THEIRS, "the first tab's conversation", true);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, THEIRS);
            let _ = std::fs::remove_file(dir.join("claude.argv"));
            claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 1), None, "the second tab takes nothing");
        });
    });
}

/// Tabs in earlier projects, in switcher order, claim their conversations
/// first, as a save gives them out: a tab in a later project pinned to one an
/// earlier project's tab runs starts fresh.
#[test]
fn an_earlier_projects_tab_keeps_its_conversation() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let other = dir.join("other");
        std::fs::create_dir(&other).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the first project's tab", false);
        conversation(
            &home,
            &other,
            MINE,
            "the same conversation, seen from other",
            false,
        );
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, MINE);
            let config = app.state.active_project().config.clone();
            app.open_project_now(&other);
            let project = app.state.active_project_mut();
            project.config = config;
            project.pane.agent_hud.claude_home = Some(home.clone());
            let _ = std::fs::remove_file(other.join("claude.argv"));
            let pane = claude_tab(&mut app, &other);
            hook_reports(
                &mut app,
                json!({"status": "idle", "pane_id": pane, "session_id": MINE}),
            );
            std::fs::remove_file(other.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&other, "claude");
            assert_eq!(
                resumes(&app, 0),
                None,
                "the later project's tab takes nothing"
            );
        });
    });
}

/// A Claude tab with no conversation yet starts fresh, types nothing, and
/// says why.
#[test]
fn a_claude_tab_with_no_conversation_restarts_fresh_and_says_so() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        std::fs::create_dir_all(&home).unwrap();
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 0), None);
            let flash = app.flash_text().unwrap_or_default();
            assert!(
                flash.contains("with a new conversation"),
                "the flash says it starts fresh: {flash}"
            );
        });
    });
}

/// The confirm for a running agent's tab says what `y` does to it.
#[test]
fn the_confirm_for_a_running_claude_tab_says_it_resumes() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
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

/// `:hooks on!` restarts a Claude tab, whose hooks weren't wired so nothing
/// pinned its conversation, into the conversation claude records it running,
/// not the newest in its directory, and pins it.
#[test]
fn the_hooks_restart_resumes_the_tabs_own_conversation() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", true);
        conversation(&home, &dir, THEIRS, "a newer one beside it", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            let id = claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_claude_tab(&id);
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 0).as_deref(), Some(MINE));
            let info = app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_info();
            assert_eq!(
                info.live_session_id.as_deref(),
                Some(MINE),
                "the restart pins it"
            );
        });
    });
}

/// Two Claude tabs started together, neither pinned: the save gives the one
/// conversation claude records running to the first, so only the first
/// resumes it.
#[test]
fn two_unpinned_claude_tabs_give_one_conversation_to_the_first() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "one conversation", true);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            claude_tab(&mut app, &dir);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 1), None, "the second tab takes nothing");
            switch_to(&mut app, 0);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(
                resumes(&app, 0).as_deref(),
                Some(MINE),
                "the first keeps it"
            );
        });
    });
}

/// Two tabs pinned to one conversation (a `/resume` typed in the second):
/// it is the first's, as a save records it, and the second starts fresh.
#[test]
fn a_conversation_two_tabs_are_pinned_to_restarts_in_the_first() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "one conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, MINE);
            claude_on(&mut app, &dir, MINE);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 1), None, "the second tab takes nothing");
            switch_to(&mut app, 0);
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            assert_eq!(resumes(&app, 0).as_deref(), Some(MINE));
        });
    });
}

/// The confirm warns that an agent at work loses its turn.
#[test]
fn the_confirm_for_a_working_claude_tab_says_so() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, MINE);
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .active_info_mut()
                .activity = crate::pane::tabs::AgentActivity::Working;
            app.restart_active_tab();
            let Mode::Prompting(p) = &app.state.mode else {
                panic!("a running tab's restart asks first");
            };
            assert!(p.prefix.contains("is working"), "{}", p.prefix);
        });
    });
}

/// A Claude tab back in its conversation keeps the scope claims it made.
#[test]
fn a_resumed_tab_keeps_its_scope_claims() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("claude-home");
        conversation(&home, &dir, MINE, "the tab's conversation", false);
        with_rc_home(&dir, "", || {
            let mut app = app_with_default(&dir, &home);
            app.take_stand_in_jars(&tmp);
            claude_on(&mut app, &dir, MINE);
            let owner = app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_info()
                .claim_owner
                .clone();
            app.state
                .scope_registry
                .push(crate::state::scope_registry::ScopeClaim {
                    id: 1,
                    owner: owner.clone(),
                    owner_label: "claude".into(),
                    paths: vec!["src/x.rs".into()],
                    intent: crate::state::scope_registry::ScopeIntent::Editing,
                    pr: None,
                    note: None,
                    claimed_at_secs: 0,
                });
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            app.restart_active_tab_now();
            app.land_started_pane();
            agent_argv(&dir, "claude");
            let info = app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_info();
            assert_eq!(info.claim_owner, owner);
            assert_eq!(app.state.scope_registry.len(), 1, "the claim stays");
        });
    });
}

/// A codex tab whose home isn't known, as one left by a jar that failed to
/// start, still starts again when it is restarted unasked: fresh, in its own
/// command, as before.
#[test]
fn a_codex_tab_with_no_known_home_still_restarts_fresh() {
    use super::codex_home::launch;
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let mut app = App::test_app_in_jars(cwd.clone(), &tmp);
        launch(&mut app, &cwd, &cwd.join("custom"));
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .active_info_mut()
            .codex_home = None;
        app.restart_tab_now(0);
        app.land_started_pane();
        assert_eq!(agent_argv(&cwd, "codex"), ["--no-daemon"]);
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("fresh"), "{flash}");
    });
}

/// A codex tab restarts as `codex resume <its rollout>`, in its own home.
#[test]
fn a_codex_tab_restarts_into_its_rollout() {
    use super::codex_home::{SID, launch, rollout};
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let home = cwd.join("custom");
        let mut app = App::test_app_in_jars(cwd.clone(), &tmp);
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
        app.land_started_pane();
        assert_eq!(agent_argv(&cwd, "codex"), ["--no-daemon", "resume", SID]);
        assert_eq!(
            std::fs::read_to_string(cwd.join("codex.argv.home"))
                .unwrap()
                .trim(),
            home.to_str().unwrap()
        );
    });
}

/// #2680: a codex tab whose conversation spyc never learned restarts fresh and
/// says so, whether its program had ended or runs: `codex resume --last` would
/// open whichever was written last, another tab's here. The question a running
/// tab's restart asks promises no conversation.
#[test]
fn a_codex_tab_whose_conversation_isnt_known_restarts_fresh_and_says_so() {
    use super::codex_home::{launch, rollout};
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let cwd = tmp.path().canonicalize().unwrap();
        let home = cwd.join("custom");
        let mut app = App::test_app_in_jars(cwd.clone(), &tmp);
        launch(&mut app, &cwd, &home);
        rollout(&home, "another tab's conversation");
        let asked = app.restart_question("codex");
        assert!(!asked.contains("resume"), "{asked}");
        app.restart_active_tab_now();
        app.land_started_pane();
        assert_eq!(agent_argv(&cwd, "codex"), ["--no-daemon"]);
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("fresh") && flash.contains("know its conversation"),
            "{flash}"
        );
    });
}

/// A shell running an agent restarts its shell and types nothing: the agent's
/// conversation isn't the shell's to resume.
#[test]
fn a_shell_running_claude_restarts_its_shell_and_types_nothing() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        assert!(app.open_landed_tab("cat"));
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
        app.land_started_pane();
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
