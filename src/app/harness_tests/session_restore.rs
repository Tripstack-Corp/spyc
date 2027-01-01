//! Restore refusals are isolated to the affected saved tab.

use super::jar_start::{end_stand_ins, short_dir};
use super::*;

/// The session's own `cwd` is the crate root, where the test process already
/// runs: restoring it `chdir`s the whole process, and a temp dir there would
/// leave every parallel test without a working directory once it is deleted.
/// The tabs keep `dir`, which only their spawned children use.
fn saved_session(
    dir: &std::path::Path,
    commands: &[String],
    active_tab: usize,
) -> crate::state::sessions::Manifest {
    parsed(serde_json::json!({
        "id": 991, "name": "RESTORE_ISOLATION", "saved_at": "", "epoch_secs": 0,
        "cwd": env!("CARGO_MANIFEST_DIR"),
        "tabs": commands.iter().enumerate().map(|(index, command)| serde_json::json!({
            "command": command, "label": format!("saved-{index}"), "cwd": dir,
            "agent_kind": "codex", "agent_session_id": "019e8b21-9e7c-7553-a118-d1cdada725fd",
            "codex_home": dir.join("codex-home"),
            "claim_owner": format!("saved-owner-{index}")
        })).collect::<Vec<_>>(),
        "active_tab": active_tab, "pane_height_pct": 75, "pane_focused": true
    }))
}

#[test]
fn mixed_restore_opens_valid_tabs_and_keeps_active_tab_identity() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let saved = saved_session(
            &dir,
            &[
                format!("{command} --future-option"),
                command.clone(),
                command,
            ],
            1,
        );
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&saved);
        app.land_starting_tabs();
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("supported tabs must restore");
        assert_eq!(tabs.tabs().len(), 2);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(
            tabs.tabs()[0]
                .info
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            "saved-1"
        );
        assert_eq!(tabs.tabs()[1].info.claim_owner, "saved-owner-2");
        assert_eq!(app.state.session_id, Some(saved.id));
        assert_eq!(app.state.active_project().pane.pane_height_pct, 75);
        assert!(
            agent_argv(&dir, "codex")
                .iter()
                .all(|arg| arg != "--future-option")
        );
        assert!(app.flash_text().unwrap().contains("kept saved"));
    });
}

fn read_saved(state_root: &std::path::Path, id: u64) -> crate::state::sessions::Manifest {
    parsed(
        serde_json::from_slice(
            &std::fs::read(state_root.join("sessions").join(format!("{id}.json"))).unwrap(),
        )
        .unwrap(),
    )
}

/// The first saved tab of `original`, the one a restore refuses, as a save
/// keeps it: unchanged, and marked unopened.
fn kept_record(original: &crate::state::sessions::Manifest) -> serde_json::Value {
    let mut kept = serde_json::to_value(&original.projects[0].tabs[0]).unwrap();
    kept["unopened"] = serde_json::Value::Bool(true);
    kept
}

#[test]
fn partial_restore_preserves_refused_metadata_on_save_and_second_restore() {
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let original = saved_session(
            &dir,
            &[
                format!("{command} --future-option"),
                command.clone(),
                command,
            ],
            1,
        );
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&original);
        app.land_starting_tabs();
        agent_argv(&dir, "codex");
        app.save_session();
        let mut first_save = read_saved(&state_root, original.id);
        assert_eq!(first_save.projects[0].tabs.len(), 3);
        assert_eq!(first_save.projects[0].active_tab, 1);
        assert_eq!(
            serde_json::to_value(&first_save.projects[0].tabs[0]).unwrap(),
            kept_record(&original)
        );
        app.show_session_info();
        let text = app
            .view
            .project()
            .pager
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>();
        assert!(text.contains("unopened tabs (kept saved)"));
        assert!(text.contains("saved tab 1 (saved-0)"));
        assert!(text.contains("unsupported Codex option"));
        end_stand_ins(app, &mut first_save.projects[0].tabs);
        // A restore reads the file again: one that differs is a newer save.
        crate::state::sessions::save_session(&first_save).unwrap();
        let mut again = App::test_app_in_jars(dir, &tmp);
        again.restore_session(&first_save);
        again.land_starting_tabs();
        let tabs = again.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(tabs.tabs().len(), 2);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(
            tabs.tabs()[0]
                .info
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            "saved-1"
        );
        again.save_session();
        let second_save = read_saved(&state_root, original.id);
        assert_eq!(second_save.projects[0].active_tab, 1);
        assert_eq!(
            serde_json::to_value(&second_save.projects[0].tabs[0]).unwrap(),
            kept_record(&original)
        );
        // Closing all live panes must not drop the unopened records.
        again.runtime.project_mut().pane_tabs = None;
        again.save_session();
        let last_save = read_saved(&state_root, original.id);
        assert_eq!(last_save.projects[0].tabs.len(), 1);
        assert_eq!(
            serde_json::to_value(&last_save.projects[0].tabs[0]).unwrap(),
            kept_record(&original)
        );
    });
}

#[test]
fn a_refused_selected_tab_falls_forward_and_new_restore_clears_old_refusals() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let original = saved_session(
            &dir,
            &[
                command.clone(),
                format!("{command} --future-option"),
                command.clone(),
            ],
            1,
        );
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&original);
        app.land_starting_tabs();
        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_index(),
            1
        );
        assert_eq!(app.state.active_project().deferred_tabs.len(), 1);
        app.state.note_flash_drawn();
        let supported = saved_session(&dir, &[command], 0);
        app.restore_session(&supported);
        app.land_starting_tabs();
        assert!(app.state.active_project().deferred_tabs.is_empty());
        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .tabs()
                .len(),
            1
        );
        assert_eq!(app.flash_text(), Some("session restored"));
    });
}

/// A saved tab that wasn't opened keeps its place in the file as the live ones
/// are put in another order around it, and the next restore brings that order
/// back.
#[test]
fn an_unopened_tab_keeps_its_place_as_the_others_move() {
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let refused = format!("{command} --future-option");
        let commands = [command.clone(), refused, command.clone(), command];
        let original = saved_session(&dir, &commands, 3);
        let labels = |saved: &crate::state::sessions::Manifest| {
            let tabs = saved.projects[0].tabs.iter();
            tabs.map(|t| (t.label.clone(), t.unopened))
                .collect::<Vec<_>>()
        };
        let live = |app: &App| {
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            let shown = tabs.tabs().iter().map(|t| t.info.shown_label());
            (shown.collect::<Vec<_>>(), tabs.active_index())
        };
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&original);
        app.land_starting_tabs();
        let restored = ["saved-0", "saved-2", "saved-3"].map(String::from);
        assert_eq!(live(&app), (restored.to_vec(), 2), "premise");
        app.dispatch_command("tab-order 1");
        app.save_session();
        let mut saved = read_saved(&state_root, original.id);
        let expected = [
            ("saved-3", false),
            ("saved-1", true),
            ("saved-0", false),
            ("saved-2", false),
        ];
        let expected = expected.map(|(label, unopened)| (label.to_owned(), unopened));
        assert_eq!(labels(&saved), expected);
        assert_eq!(saved.projects[0].active_tab, 0);

        end_stand_ins(app, &mut saved.projects[0].tabs);
        crate::state::sessions::save_session(&saved).unwrap();
        let mut again = App::test_app_in_jars(dir, &tmp);
        again.restore_session(&saved);
        again.land_starting_tabs();
        let moved = ["saved-3", "saved-0", "saved-2"].map(String::from);
        assert_eq!(live(&again), (moved.to_vec(), 0));
        again.dispatch_command("tab-order 3");
        again.save_session();
        let saved = read_saved(&state_root, original.id);
        let now: Vec<_> = labels(&saved).into_iter().map(|(label, _)| label).collect();
        assert_eq!(now, ["saved-0", "saved-1", "saved-2", "saved-3"]);
        assert_eq!(saved.projects[0].active_tab, 3);
    });
}

#[test]
fn unopened_tabs_survive_debounced_autosave_without_live_panes() {
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let original = saved_session(&dir, &[format!("{command} --future-option"), command], 1);
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.restore_session(&original);
        app.land_starting_tabs();
        app.runtime.project_mut().pane_tabs = None;
        let mut ctx = RunCtx::for_test();
        let now = std::time::Instant::now();
        app.settle_autosave(now, &mut ctx);
        app.settle_autosave(now + std::time::Duration::from_secs(3), &mut ctx);
        app.finish_autosave();
        let saved = read_saved(&state_root, original.id);
        assert_eq!(saved.projects[0].tabs.len(), 1);
        assert_eq!(
            serde_json::to_value(&saved.projects[0].tabs[0]).unwrap(),
            kept_record(&original)
        );
        // A change to unopened metadata must dirty the autosave baseline too.
        app.state.active_project_mut().deferred_tabs[0].tab.label = "renamed deferred".into();
        app.settle_autosave(now + std::time::Duration::from_secs(4), &mut ctx);
        app.settle_autosave(now + std::time::Duration::from_secs(7), &mut ctx);
        app.finish_autosave();
        assert_eq!(
            read_saved(&state_root, original.id).projects[0].tabs[0].label,
            "renamed deferred"
        );
    });
}

/// A restored claim's id isn't given again once the claim has gone, as its
/// agent, back in its conversation, may still release it.
#[test]
fn a_restored_claims_id_is_never_given_again() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let mut saved = saved_session(&dir, &[command], 0);
        saved
            .scope_claims
            .push(crate::state::scope_registry::ScopeClaim {
                id: 1,
                owner: "saved-owner-0".into(),
                owner_label: "codex".into(),
                paths: vec!["src/a.rs".into()],
                intent: crate::state::scope_registry::ScopeIntent::Editing,
                pr: None,
                note: None,
                claimed_at_secs: 1,
            });
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.restore_session(&saved);
        app.land_starting_tabs();
        assert_eq!(app.state.scope_registry, saved.scope_claims, "premise");
        app.execute_mcp_command(McpCommand::ReleaseScope { id: 1 });
        let answer = app.execute_mcp_command(McpCommand::RegisterScope {
            pane_id: None,
            pane: None,
            paths: vec!["src/b.rs".into()],
            intent: "editing".into(),
            pr: None,
            note: None,
        });
        assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
        assert_ne!(app.state.scope_registry[0].id, 1);
    });
}

#[test]
fn a_refused_tab_does_not_prevent_layout_or_scope_restore() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let right = dir.join("right");
        std::fs::create_dir(&right).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let mut saved = saved_session(&dir, &[format!("{command} --future-option"), command], 1);
        saved.projects[0].vsplit = Some(crate::state::sessions::SavedVsplit {
            width_pct: 65,
            full_height: true,
            focus_right: true,
            preview_path: None,
            right_cwd: Some(right.clone()),
            right_column: None,
        });
        saved
            .scope_claims
            .push(crate::state::scope_registry::ScopeClaim {
                id: 22,
                owner: "saved-owner-0".into(),
                owner_label: "unopened".into(),
                paths: vec!["src/app/session.rs".into()],
                intent: crate::state::scope_registry::ScopeIntent::Editing,
                pr: None,
                note: Some("keep orphan claim".into()),
                claimed_at_secs: 0,
            });
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.restore_session(&saved);
        app.land_starting_tabs();
        assert_eq!(
            app.state
                .active_project()
                .right
                .as_ref()
                .unwrap()
                .listing
                .dir,
            right
        );
        let split = app.state.active_project().vsplit.unwrap();
        assert_eq!(split.width_pct, 65);
        assert_eq!(split.mode, super::super::state::VsplitMode::FullHeight);
        assert_eq!(split.focus, super::super::state::Side::Right);
        assert_eq!(app.state.scope_registry, saved.scope_claims);
        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_info()
                .claim_owner,
            "saved-owner-1"
        );
    });
}

/// A restored tab takes back its saved pane id and launches its child with it.
/// An agent that outlived spyc (Claude Code's background sessions do) still
/// names that id, so its MCP connection and status hooks keep reaching the tab.
#[test]
fn a_restored_tab_takes_back_its_saved_pane_id() {
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let mut saved = saved_session(&dir, &[command], 0);
        saved.projects[0].tabs[0].pane_id = "saved-pane".into();

        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&saved);
        app.land_starting_tabs();
        agent_argv(&dir, "codex");
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("the tab restored");
        assert_eq!(tabs.tabs()[0].info.id, "saved-pane");
        let env = std::fs::read_to_string(dir.join("codex.argv.pane")).unwrap();
        assert_eq!(env.trim_end(), "saved-pane", "the child's SPYC_PANE_ID");

        app.save_session();
        assert_eq!(
            read_saved(&state_root, saved.id).projects[0].tabs[0].pane_id,
            "saved-pane"
        );
    });
}

/// Ids stay unique among live tabs: a saved id is taken back once, and an
/// older save with none restores with fresh ones.
#[test]
fn a_saved_pane_id_is_taken_back_only_once() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let command = fake_agent(&dir, "codex").display().to_string();
        let mut saved = saved_session(&dir, &[command.clone(), command.clone(), command], 0);
        saved.projects[0].tabs[0].pane_id = "dup".into();
        saved.projects[0].tabs[1].pane_id = "dup".into();

        let mut app = App::test_app_in_jars(dir, &tmp);
        app.restore_session(&saved);
        app.land_starting_tabs();
        let ids: Vec<&str> = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("the tabs restored")
            .tabs()
            .iter()
            .map(|t| t.info.id.as_str())
            .collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], "dup");
        assert!(ids[1] != "dup" && !ids[1].is_empty(), "{ids:?}");
        assert!(!ids[2].is_empty() && ids[2] != ids[1], "{ids:?}");
    });
}

/// A hookless agy tab restored onto its conversation keeps it through the next
/// save: the spawn command names it, so the tab is pinned to it. Otherwise the
/// second restart would find no id and start agy fresh.
#[test]
fn a_restored_agy_tab_keeps_its_conversation_through_the_next_save() {
    const SID: &str = "33333333-3333-4333-8333-333333333333";
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let home = dir.join("home");
        let transcript = crate::state::sessions::agy_transcript_path(&home, SID);
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, "{}\n").unwrap();
        crate::state::sessions::with_agy_home(&home, || {
            let command = fake_agent(&dir, "agy").display().to_string();
            let saved = parsed(serde_json::json!({
                "id": 992, "name": "AGY_RESTORE", "saved_at": "", "epoch_secs": 0,
                "cwd": env!("CARGO_MANIFEST_DIR"),
                "tabs": [{"command": command, "label": "agy", "cwd": dir,
                          "agent_kind": "agy", "agent_session_id": SID}],
                "active_tab": 0, "pane_height_pct": 50, "pane_focused": false
            }));

            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&saved);
            app.land_starting_tabs();
            assert_eq!(agent_argv(&dir, "agy"), ["--conversation", SID]);
            app.save_session();
            let again = read_saved(&state_root, saved.id);
            assert_eq!(
                again.projects[0].tabs[0].agent_session_id.as_deref(),
                Some(SID)
            );
        });
    });
}
