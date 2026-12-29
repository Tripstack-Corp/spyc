//! What a restore starts again and what it doesn't: a tab whose conversation
//! isn't known isn't started when that would send its prompt again (#2478),
//! and one spyc can't rebuild is taken back from its jar while that runs
//! (#2479). Every agent here is a fake.

use super::jar_orphans::{crash, drawn, look, offering, typed};
use super::jar_start::{
    built_jar, end, end_stand_ins, eventually, jar_app, land, script, short_dir, tabs, type_into,
};
use super::*;
use crate::app::state::restore::DeferredTab;
use crate::state::sessions::{Manifest, SavedTab};
use std::path::Path;

mod behind_a_shell;
mod handed_over;

/// The active project's tab at `i`, as a session saves it.
pub(super) fn saved_at(app: &mut App, i: usize) -> SavedTab {
    let mut claims = std::collections::HashMap::default();
    crate::app::session::claimed_saved_tab(&tabs(app).tabs()[i], &mut claims, None)
}

/// A session of `saved`, the crate's directory its own (see
/// `session_restore::saved_session`), as a spyc that has quit saved it.
pub(super) fn session_of(saved: &[SavedTab]) -> Manifest {
    let mut manifest = parsed(serde_json::json!({
        "id": 2478, "name": "PROMPTS", "saved_at": "", "epoch_secs": 0,
        "cwd": env!("CARGO_MANIFEST_DIR"), "tabs": saved,
        "active_tab": 0, "pane_height_pct": 50, "pane_focused": true
    }));
    left_by_a_gone_spyc(&mut manifest);
    manifest
}

/// A tab in `dir` running `command`, an agent of `kind`, its conversation unknown.
pub(super) fn agent_tab(dir: &Path, kind: &str, command: &str) -> SavedTab {
    serde_json::from_value(serde_json::json!({
        "command": command, "label": kind, "cwd": dir, "agent_kind": kind
    }))
    .unwrap()
}

/// Whether the tab at `i` runs nothing, as one never started.
fn unstarted(app: &mut App, i: usize) -> bool {
    let pane = &tabs(app).tabs()[i].pane;
    pane.process_id().is_none() && !pane.starting()
}

/// #2478: an ordinary restore starts no agent whose conversation isn't known
/// with the prompt its command gives, which it had when it first ran. `^a R`
/// is the person's word to send it again.
#[test]
fn a_restore_with_no_known_conversation_sends_no_prompt_again() {
    let mut sent = Vec::new();
    for agent in ["claude", "agy", "zot"] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let program = fake_agent(&dir, agent).display().to_string();
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&session_of(&[
                agent_tab(&dir, agent, &format!("{program} \"fix the tests\"")),
                agent_tab(&dir, "other", "cat"),
            ]));
            app.land_starting_tabs();
            assert_eq!(tabs(&mut app).tabs().len(), 2, "{agent}: a tab didn't open");
            if !unstarted(&mut app, 0) {
                sent.push(format!(
                    "{agent} was started with {:?}",
                    agent_argv(&dir, agent)
                ));
                return;
            }
            assert!(!unstarted(&mut app, 1), "{agent}: the shell tab starts");
            let flash = app.flash_text().unwrap_or_default().to_owned();
            assert!(flash.contains("1 tab(s) not started"), "{agent}: {flash}");

            app.restart_tab_now(0);
            app.land_starting_tabs();
            let argv = agent_argv(&dir, agent);
            assert!(
                argv.contains(&"fix the tests".to_owned()),
                "{agent}: `^a R` starts it with its prompt: {argv:?}"
            );
        });
    }
    assert!(sent.is_empty(), "{sent:#?}");
}

/// A tab held for its prompt is held again by the next restore, its record
/// as it was: no other tab's conversation given to it.
#[test]
fn a_tab_held_for_its_prompt_is_saved_as_it_was() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let command = format!("{program} \"fix the tests\"");
        let home = dir.join("claude-home");
        // A conversation in the same directory, written since the tab opened:
        // what a save guesses from when a live tab names none.
        let write = || super::claude_home::conversation(&home, &dir, OTHER, "hello", true);
        let mut saved = agent_tab(&dir, "claude", &command);
        saved.claude_home = Some(home.clone());
        for _ in 0..2 {
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&session_of(&[
                saved.clone(),
                agent_tab(&dir, "other", "cat"),
            ]));
            app.land_starting_tabs();
            assert!(unstarted(&mut app, 0), "the tab was started");
            write();
            saved = saved_at(&mut app, 0);
            assert_eq!(saved.command, command);
            assert_eq!(saved.agent_session_id, None, "another tab's conversation");
            assert_eq!(saved.copy_of, None, "it isn't a copy's");
        }
    });
}
const OTHER: &str = "c1a0de00-0000-4000-8000-0000000024a8";

/// A resume spyc can't tell from another option's value stays in the command,
/// and holds the tab even when its conversation is known: a start by it may go
/// on in some other conversation.
#[test]
fn a_tab_whose_resume_spyc_cant_tell_is_held() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let command = format!("{program} --unknown -c \"fix the tests\"");
        let home = dir.join("claude-home");
        super::claude_home::conversation(&home, &dir, OTHER, "hello", false);
        let mut saved = agent_tab(&dir, "claude", &command);
        saved.claude_home = Some(home);
        saved.agent_session_id = Some(OTHER.into());
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&session_of(&[saved]));
        app.land_starting_tabs();
        assert!(unstarted(&mut app, 0), "the tab was started");
        super::jar_start::shows(&mut app, "can't tell the resume flag");
        let again = saved_at(&mut app, 0);
        assert_eq!(again.command, command);
        assert_eq!(again.agent_session_id.as_deref(), Some(OTHER));
        app.fork_active_tab();
        assert_eq!(tabs(&mut app).tabs().len(), 1);
        app.restart_tab_now(0);
        app.land_starting_tabs();
        assert_eq!(
            agent_argv(&dir, "claude"),
            ["--unknown", "-c", "fix the tests"]
        );
    });
}

/// A tab whose fresh start gives its agent nothing to do starts as before,
/// and so does one that runs no agent.
#[test]
fn a_restore_starts_an_agent_given_no_prompt() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&session_of(&[agent_tab(
            &dir,
            "claude",
            &format!("{program} --model opus --resume gone"),
        )]));
        app.land_starting_tabs();
        assert_eq!(agent_argv(&dir, "claude"), ["--model", "opus"]);
        assert_eq!(app.flash_text(), Some("session restored"));
    });
}

/// A tab whose program still runs in its jar is taken back from it, its prompt
/// neither sent again nor a reason to hold it.
#[test]
fn a_tab_given_a_prompt_comes_back_while_its_jar_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = fake_agent(dir.path(), "claude").display().to_string();
        assert!(first.open_pane_tab_in(&format!("{program} \"fix the tests\""), dir.path()));
        land(&mut first);
        agent_argv(dir.path(), "claude");
        let pid = tabs(&mut first).active().process_id().unwrap();
        let saved = saved_at(&mut first, 0);
        assert_eq!(saved.agent_session_id, None, "premise: none is known");
        crash(first);
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[saved]));
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "it is taken back");
        assert_eq!(tabs(&mut app).active().process_id(), Some(pid));
        assert!(!tabs(&mut app).active_info().held_for_its_prompt);
        end(&mut app);
    });
}

/// A tab only to be taken back starts nothing when its jar goes between the
/// restore's look and the take-back.
#[test]
fn a_tab_only_taken_back_starts_nothing_once_its_jar_has_gone() {
    use crate::app::pane_starts::Record;
    use crate::app::pane_tabs::TabSlot;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let command = fake_agent(dir.path(), "claude").display().to_string();
        let mut saved = agent_tab(dir.path(), "claude", &format!("{command} \"fix it\""));
        saved.pane_id = "gone".into();
        saved.program_state = crate::state::sessions::SavedProgramState::Ended;
        saved.jar_socket = Some(dir.path().join("spyc").join("jars").join("gone.sock"));
        for jars in [true, false] {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.state.active_project_mut().config.pane.jars = jars;
            let opened = app.spawn_tab_for(
                &saved.command,
                dir.path(),
                TabSlot::Append,
                None,
                Record::TakingBack(&saved),
                None,
                crate::pane::tabs::StartEnv::Project,
            );
            assert_eq!(opened, jars, "without jars there is none to ask");
            if jars {
                land(&mut app);
                assert!(unstarted(&mut app, 0), "a program was started");
            }
            assert!(!dir.path().join("claude.argv").exists());
        }
        // The same record is started by an ordinary restore.
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            TabSlot::Append,
            None,
            Some(&saved),
            None
        ));
        land(&mut app);
        assert_eq!(agent_argv(dir.path(), "claude"), ["fix it"]);
        end(&mut app);
    });
}

/// A record that says its program may still run, naming nothing spyc can look
/// for, keeps saying so: neither the restore nor `^a R` starts a second one.
#[test]
fn a_tab_whose_program_may_still_run_isnt_only_held_for_its_prompt() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let mut saved = agent_tab(&dir, "claude", &format!("{program} \"fix the tests\""));
        saved.program_state = crate::state::sessions::SavedProgramState::Running;
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.restore_session(&session_of(&[saved]));
        app.land_starting_tabs();
        assert!(unstarted(&mut app, 0), "the restore started it");
        app.restart_tab_now(0);
        app.land_starting_tabs();
        assert!(unstarted(&mut app, 0), "^a R started it");
        assert!(
            tabs(&mut app).active().earlier().shown_ended().is_err(),
            "the tab forgot that its program may run"
        );
    });
}

/// A tab held for its prompt starts only by `^a R`: a fork says so.
#[test]
fn a_tab_held_for_its_prompt_is_not_forked() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let mut app = App::test_app(dir.clone());
        app.restore_session(&session_of(&[agent_tab(
            &dir,
            "claude",
            &format!("{program} \"fix the tests\""),
        )]));
        app.state.note_flash_drawn();
        app.fork_active_tab();
        assert_eq!(tabs(&mut app).tabs().len(), 1);
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("press ^a R first"), "{flash}");
    });
}

/// A codex, as codex itself is, whose environment macOS shows, which it doesn't
/// for a [`fake_agent`], a script the system's `sh` runs. `codex.argv` says it
/// has started.
fn codex_that_shows_its_home(dir: &Path) -> String {
    let program: Vec<String> = crate::pane::jar::test_dir::waits_for_its_input()
        .iter()
        .map(|word| crate::shell::shell_quote(word))
        .collect();
    let body = format!(
        "echo started > {} || exit 1\nexec {} > /dev/null\n",
        crate::shell::shell_quote(&dir.join("codex.argv").display().to_string()),
        program.join(" ")
    );
    script(dir, "codex", &body).display().to_string()
}

/// A codex tab in a jar whose save was taken before its home was known, its
/// spyc crashed: its record, its program's pid and the home it runs with.
fn codex_left_unresolved(dir: &Path) -> (SavedTab, u32, std::path::PathBuf) {
    let home = dir.join("custom");
    std::fs::create_dir_all(&home).unwrap();
    let home = home.canonicalize().unwrap();
    let mut first = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let command = codex_that_shows_its_home(dir);
    assert!(first.open_pane_tab_in_home(&command, dir, Some(&home)));
    land(&mut first);
    agent_argv(dir, "codex");
    let pid = tabs(&mut first).active().process_id().unwrap();
    tabs(&mut first).active_info_mut().codex_home = None;
    let saved = saved_at(&mut first, 0);
    assert!(saved.codex_home_unresolved, "premise: its home isn't known");
    assert!(saved.jar_socket.is_some(), "premise: its jar is recorded");
    crash(first);
    (saved, pid, home)
}

/// #2479: a save taken before a codex tab's home was known, its spyc
/// crashing next, still brings the tab back while its jar runs: the program
/// that ran, never a second one, and the home learned from it, so the next
/// save has it.
#[test]
fn a_codex_tab_saved_before_its_home_is_known_comes_back_after_a_crash() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (saved, pid, home) = codex_left_unresolved(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[saved]));
        assert!(
            app.runtime.project().pane_tabs.is_some(),
            "the tab didn't come back: {}",
            app.flash_text().unwrap_or_default()
        );
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "it is taken back");
        assert_eq!(tabs(&mut app).active().process_id(), Some(pid));
        assert!(app.state.active_project().deferred_tabs.is_empty());
        learn_its_home(&mut app);
        let again = saved_at(&mut app, 0);
        assert_eq!(again.codex_home, Some(home));
        assert!(!again.codex_home_unresolved, "the next save has its home");
        end(&mut app);
    });
}

/// The same record once its jar has gone starts nothing: spyc doesn't know
/// which home to start codex in.
#[test]
fn a_codex_tab_whose_home_was_never_known_stays_unopened_once_its_jar_has_gone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let command = fake_agent(dir.path(), "codex").display().to_string();
        let mut saved = agent_tab(dir.path(), "codex", &command);
        saved.codex_home_unresolved = true;
        saved.jar_socket = Some(dir.path().join("spyc").join("jars").join("gone.sock"));
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[saved, agent_tab(dir.path(), "other", "cat")]));
        assert_eq!(tabs(&mut app).tabs().len(), 1, "only the shell tab opens");
        assert_eq!(app.state.active_project().deferred_tabs.len(), 1);
        land(&mut app);
        end(&mut app);
    });
}

/// #2479: `r` at the offer of a jar that a tab kept unopened names takes
/// that tab back: the next save names the jar once, by the tab's own record.
#[test]
fn a_jar_restored_from_the_offer_is_named_once_in_the_next_save() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut saved, pid, _) = codex_left_unresolved(dir.path());
        saved.label = "reviewer".into();
        let socket = saved.jar_socket.clone().unwrap();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state
            .active_project_mut()
            .deferred_tabs
            .push(DeferredTab {
                saved_index: 0,
                tab: saved,
                reason: "its jar didn't answer".into(),
            });
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        drawn(&mut app);
        typed(&mut app, 'r');
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "it is taken back");
        assert_eq!(tabs(&mut app).active().process_id(), Some(pid));
        app.save_session();
        let named: Vec<String> = crate::state::sessions::load_manifests()
            .iter()
            .flat_map(|m| &m.projects)
            .flat_map(|p| &p.tabs)
            .filter(|t| t.jar_socket.as_deref() == Some(socket.as_path()))
            .map(|t| format!("{} (unopened: {})", t.label, t.unopened))
            .collect();
        assert_eq!(named, ["reviewer (unopened: false)"]);
        end(&mut app);
    });
}

/// The same for a tab another open project keeps: it comes back there.
#[test]
fn a_jar_offered_for_another_projects_kept_tab_comes_back_in_that_project() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut saved, pid, _) = codex_left_unresolved(dir.path());
        saved.label = "reviewer".into();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let keeps = app.state.active;
        app.state
            .active_project_mut()
            .deferred_tabs
            .push(DeferredTab {
                saved_index: 0,
                tab: saved,
                reason: "its jar didn't answer".into(),
            });
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        let config = app.state.active_project().config.clone();
        app.open_project_now(&other);
        assert_ne!(app.state.active, keeps, "premise: another is in view");
        app.state.active_project_mut().config = config;
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        drawn(&mut app);
        typed(&mut app, 'r');
        land(&mut app);
        let kept = app
            .state
            .open_projects()
            .map(|p| p.deferred_tabs.len())
            .sum::<usize>();
        assert_eq!(kept, 0, "the tab is kept beside the one that came back");
        app.in_project(keeps, |app| {
            assert_eq!(tabs(app).active().process_id(), Some(pid));
            assert_eq!(tabs(app).active_info().label.shown(), "reviewer");
            end(app);
        });
    });
}

/// A tab held for its prompt keeps the conversation its record names, which
/// claude hadn't written: once it has, `^a R` goes back to it.
#[test]
fn a_tab_held_for_its_prompt_keeps_the_conversation_its_record_names() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let mut saved = agent_tab(&dir, "claude", &format!("{program} \"fix the tests\""));
        saved.claude_home = Some(dir.join("claude-home"));
        saved.agent_session_id = Some(OTHER.into());
        let mut app = App::test_app(dir);
        app.restore_session(&session_of(&[saved]));
        assert!(unstarted(&mut app, 0), "premise: the tab is held");
        let again = saved_at(&mut app, 0);
        assert_eq!(again.agent_session_id.as_deref(), Some(OTHER));
    });
}

/// A wrapper spyc was told is an agent (#610) is started as written, its words
/// its own.
#[test]
fn a_wrapper_given_a_prompt_starts_as_written() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "wrap").display().to_string();
        let mut saved = agent_tab(&dir, "claude", &format!("{program} \"fix the tests\""));
        saved.agent_hint = Some(crate::state::sessions::AgentKind::Claude);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&session_of(&[saved]));
        app.land_starting_tabs();
        assert_eq!(agent_argv(&dir, "wrap"), ["fix the tests"]);
        assert_eq!(app.flash_text(), Some("session restored"));
    });
}

/// A tab with a prompt whose agent ended with its jar, while something the
/// agent left runs on, comes back `[detached]`, as one without a prompt does.
#[test]
fn a_tab_whose_program_left_something_running_comes_back_detached() {
    use crate::fork_lock::Fork as _;
    use std::os::unix::process::CommandExt;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut left = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .process_group(0)
            .fork_spawn()
            .unwrap();
        let command = fake_agent(dir.path(), "claude").display().to_string();
        let mut detached = Vec::new();
        for command in [format!("{command} \"fix it\""), command] {
            let mut saved = agent_tab(dir.path(), "claude", &command);
            saved.pane_id = "gone".into();
            saved.program_state = crate::state::sessions::SavedProgramState::Ended;
            saved.jar_socket = Some(dir.path().join("spyc").join("jars").join("gone.sock"));
            saved.jar_program = crate::pane::jar::process_of(left.id());
            assert!(saved.jar_program.is_some(), "premise: it runs");
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.restore_session(&session_of(&[saved]));
            detached.push(tabs(&mut app).active().detached());
        }
        let _ = left.kill();
        let _ = left.wait();
        assert_eq!(detached, [true, true], "with a prompt, and without");
        assert!(!dir.path().join("claude.argv").exists(), "one was started");
    });
}

/// A save taken while a tab's jar was starting names no jar: the tab is taken
/// back from the jar that start made.
#[test]
fn a_codex_tab_saved_while_its_jar_started_is_taken_back_from_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut saved, pid, _) = codex_left_unresolved(dir.path());
        saved.jar_socket = None;
        saved.jar_process = None;
        saved.jar_program = None;
        saved.program_state = crate::state::sessions::SavedProgramState::Starting;
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[saved]));
        assert!(
            app.runtime.project().pane_tabs.is_some(),
            "the tab didn't come back: {}",
            app.flash_text().unwrap_or_default()
        );
        land(&mut app);
        assert_eq!(tabs(&mut app).active().process_id(), Some(pid));
        end(&mut app);
    });
}

/// A codex tab this spyc started learns its home from what its launch wrote,
/// so one whose codex ended before the scan has it too.
#[test]
fn a_codex_tab_started_here_learns_its_home_though_its_codex_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let home = dir.path().join("custom");
        std::fs::create_dir_all(&home).unwrap();
        let home = home.canonicalize().unwrap();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let codex = script(dir.path(), "codex", "read line")
            .display()
            .to_string();
        assert!(app.open_pane_tab_in_home(&codex, dir.path(), Some(&home)));
        land(&mut app);
        let program = tabs(&mut app).active().host.jar_facts().program();
        let program = program.expect("premise: its program is known");
        type_into(&mut app, b"\n");
        eventually("codex to end", || !crate::pane::jar::runs(program));
        tabs(&mut app).active_info_mut().codex_home = None;
        learn_its_home(&mut app);
        assert_eq!(tabs(&mut app).active_info().codex_home, Some(home));
        end(&mut app);
    });
}

/// Scan until the active codex tab's home is learned.
fn learn_its_home(app: &mut App) {
    eventually("the tab's home to be learned", || {
        app.kick_codex_session_scan();
        app.runtime
            .codex_pin_pending
            .wait(std::time::Duration::from_millis(50));
        app.apply_codex_session_pins();
        tabs(app).active_info().codex_home.is_some()
    });
}

/// A tab whose conversation spyc knows goes back to it without the prompt the
/// conversation began with, however often it is restored or restarted.
#[test]
fn a_tab_whose_conversation_is_known_is_resumed_without_its_prompt() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let home = dir.join("claude-home");
        super::claude_home::conversation(&home, &dir, OTHER, "hello", false);
        let command = format!("{program} --model opus \"fix the tests\"");
        let mut saved = agent_tab(&dir, "claude", &command);
        saved.claude_home = Some(home);
        saved.agent_session_id = Some(OTHER.into());
        let resumed = |app: &mut App, what: &str| {
            assert_eq!(agent_argv(&dir, "claude"), ["--model", "opus"], "{what}");
            std::fs::remove_file(dir.join("claude.argv")).unwrap();
            assert!(
                tabs(app).tabs()[0].info.pending_resume_send.is_some(),
                "{what}: nothing goes back to the conversation"
            );
        };
        for what in ["a restore", "the next"] {
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&session_of(&[saved.clone()]));
            app.land_starting_tabs();
            resumed(&mut app, what);
            assert_eq!(app.flash_text(), Some("session restored"));
            app.restart_tab_now(0);
            app.land_starting_tabs();
            resumed(&mut app, "`^a R`");
            saved = saved_at(&mut app, 0);
            assert_eq!(saved.agent_session_id.as_deref(), Some(OTHER));
            end_stand_ins(app, [&mut saved]);
        }
    });
}

/// Agy too, which is given its conversation by an option.
#[test]
fn an_agy_tab_whose_conversation_is_known_is_resumed_without_its_prompt() {
    let tmp = short_dir();
    let agy = tmp.path().join("agy-home");
    crate::state::sessions::with_agy_home(&agy, || {
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let transcript = crate::state::sessions::agy_transcript_path(&agy, OTHER);
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(&transcript, "{}\n").unwrap();
            let program = fake_agent(&dir, "agy").display().to_string();
            let mut saved = agent_tab(&dir, "agy", &format!("{program} \"fix the tests\""));
            saved.agent_session_id = Some(OTHER.into());
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.restore_session(&session_of(&[saved]));
            app.land_starting_tabs();
            assert_eq!(agent_argv(&dir, "agy"), ["--conversation", OTHER]);
        });
    });
}

/// A command that runs claude once has no prompt to leave out: the tab is held,
/// though its conversation is known, and `^a R` starts it as saved.
#[test]
fn a_tab_whose_prompt_spyc_cant_leave_out_is_held() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        let home = dir.join("claude-home");
        super::claude_home::conversation(&home, &dir, OTHER, "hello", false);
        let mut saved = agent_tab(&dir, "claude", &format!("{program} -p hi"));
        saved.claude_home = Some(home);
        saved.agent_session_id = Some(OTHER.into());
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.restore_session(&session_of(&[saved]));
        app.land_starting_tabs();
        assert!(unstarted(&mut app, 0), "the tab was started");
        super::jar_start::shows(&mut app, "knows its conversation");
        app.restart_tab_now(0);
        app.land_starting_tabs();
        assert_eq!(agent_argv(&dir, "claude"), ["-p", "hi"]);
    });
}

/// A command with options and no prompt starts at every restore, whichever
/// they are, and says nothing of a prompt.
#[test]
fn a_command_with_options_and_no_prompt_starts_at_every_restore() {
    for (agent, args) in [
        (
            "zot",
            &["--provider", "anthropic", "--reasoning", "high"][..],
        ),
        ("agy", &["--add-dir", "../lib"]),
        ("claude", &["--advisor", "opus"]),
        ("claude", &["mcp", "serve"]),
    ] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let program = fake_agent(&dir, agent).display().to_string();
            let mut saved = agent_tab(&dir, agent, &format!("{program} {}", args.join(" ")));
            for day in ["the first", "the next"] {
                let mut app = App::test_app_in_jars(dir.clone(), &tmp);
                app.restore_session(&session_of(&[saved.clone()]));
                app.land_starting_tabs();
                assert!(!unstarted(&mut app, 0), "{agent} {args:?}: held on {day}");
                let argv = agent_argv(&dir, agent);
                assert!(
                    argv.starts_with(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
                );
                std::fs::remove_file(dir.join(format!("{agent}.argv"))).unwrap();
                let flash = app.flash_text().unwrap_or_default();
                assert!(!flash.contains("prompt"), "{agent} {args:?}: {flash}");
                saved = saved_at(&mut app, 0);
                end_stand_ins(app, [&mut saved]);
            }
        });
    }
}

/// A tab held for a word after an option spyc doesn't know says that spyc
/// can't tell, one held for its prompt that it has one, and the restore's
/// message fits both.
#[test]
fn a_held_tab_says_whether_it_has_a_prompt_or_spyc_cant_tell() {
    for (args, says, never) in [
        (
            "--unknown word",
            "whether it gives the agent a prompt",
            "gives the agent a prompt, or runs",
        ),
        (
            "\"fix the tests\"",
            "gives the agent a prompt, or runs",
            "whether it gives",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let program = fake_agent(&dir, "claude").display().to_string();
            let mut app = App::test_app(dir.clone());
            app.restore_session(&session_of(&[agent_tab(
                &dir,
                "claude",
                &format!("{program} {args}"),
            )]));
            assert!(unstarted(&mut app, 0), "premise: {args} is held");
            super::jar_start::shows(&mut app, says);
            let screen = tabs(&mut app)
                .active()
                .with_screen(crate::pane::engine::TerminalScreen::contents);
            assert!(!screen.contains(never), "{args}: {screen}");
            let flash = app.flash_text().unwrap_or_default();
            assert!(
                flash.contains("1 tab(s) not started: ^a R starts one, sending any prompt again"),
                "{args}: {flash}"
            );
        });
    }
}

/// A copy's tab that spyc can't rebuild leaves the original's jar alone: it
/// stays unopened, and the original's restore still takes it back.
#[test]
fn a_copys_unrebuildable_tab_leaves_the_originals_jar_alone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (saved, pid, _) = codex_left_unresolved(dir.path());
        let copys = SavedTab {
            copy_of: Some("the original".into()),
            ..saved.clone()
        };
        let mut copy = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        copy.restore_session(&session_of(&[copys, agent_tab(dir.path(), "other", "cat")]));
        land(&mut copy);
        assert_eq!(tabs(&mut copy).tabs().len(), 1, "only the other tab opens");
        assert_eq!(copy.state.active_project().deferred_tabs.len(), 1);
        end(&mut copy);
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&session_of(&[saved]));
        land(&mut app);
        assert_eq!(tabs(&mut app).active().process_id(), Some(pid));
        end(&mut app);
    });
}
