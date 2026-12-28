//! An agent given its prompt behind `sh -c`, a pipe or `cd x &&` (#2787): the
//! command doesn't begin with it, and a restore sends its prompt again no more
//! than it does one's whose command does.

use super::*;
use crate::app::{Mode, PromptKind};
use crate::pane::jar::test_dir::TestDir;

/// `test`, given a folder for stand-in jars, a directory with a fake claude in
/// it and its path.
fn with_a_claude(test: impl FnOnce(&TestDir, &Path, &str)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let program = fake_agent(&dir, "claude").display().to_string();
        test(&tmp, &dir, &program);
    });
}

fn restored(jars: &TestDir, dir: &Path, commands: &[String]) -> App {
    let saved: Vec<_> = (commands.iter())
        .map(|command| agent_tab(dir, "other", command))
        .collect();
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    app.restore_session(&session_of(&saved));
    app.land_starting_tabs();
    app
}

fn press(app: &mut App, code: KeyCode) {
    let key = KeyEvent::new(code, KeyModifiers::empty());
    app.handle_key(key).unwrap();
}

fn behind(dir: &Path, program: &str) -> [String; 3] {
    [
        format!("sh -c '{program} \"fix the tests\"'"),
        format!("echo fix the tests | {program} -p"),
        format!("cd {} && {program} \"fix the tests\"", dir.display()),
    ]
}

/// What the question open now is about, if it is `^a R`'s.
fn asks_to_start(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane) => Some(p.prefix.clone()),
        _ => None,
    }
}

#[test]
fn a_restore_sends_no_prompt_again_to_an_agent_behind_a_shell() {
    let mut sent = Vec::new();
    for n in 0..3 {
        with_a_claude(|jars, dir, program| {
            let command = behind(dir, program)[n].clone();
            let mut app = restored(jars, dir, std::slice::from_ref(&command));
            if !unstarted(&mut app, 0) {
                // A pane's shell `exec`s the first program, here `cd`, so
                // nothing after `&&` runs.
                let ran = !command.starts_with("cd ");
                let argv = ran.then(|| agent_argv(dir, "claude"));
                sent.push(format!("{command}: started, the agent with {argv:?}"));
                return;
            }
            super::super::jar_start::shows(&mut app, "wasn't started");
            let again = saved_at(&mut app, 0);
            assert_eq!(again.command, command);
            let app = &mut restored(jars, dir, &[again.command]);
            assert!(unstarted(app, 0), "{command}: held again");
        });
    }
    assert!(sent.is_empty(), "{sent:#?}");
}

/// The same with no prompt starts, and so does what only names an agent.
#[test]
fn a_command_that_gives_an_agent_no_prompt_starts_again() {
    with_a_claude(|jars, dir, program| {
        let commands = [
            format!("cd {} && {program}", dir.display()),
            format!("sh -c 'exec {program}'"),
            format!("echo {program} fix the tests; exec cat"),
        ];
        let mut app = restored(jars, dir, &commands);
        for (i, command) in commands.iter().enumerate() {
            assert!(!unstarted(&mut app, i), "{command}: held");
        }
    });
}

/// `^a R` on a tab held for its prompt asks before it sends that again:
/// nothing of it runs, so it is no running tab's restart, which asks too.
#[test]
fn a_restart_of_a_tab_held_for_its_prompt_asks_first() {
    with_a_claude(|jars, dir, program| {
        let [behind_sh, ..] = behind(dir, program);
        let commands = [behind_sh, format!("{program} \"fix the tests\"")];
        for (i, command) in commands.iter().enumerate() {
            let mut saved = agent_tab(dir, ["other", "claude"][i], command);
            saved.cwd = dir.to_path_buf();
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            app.restore_session(&session_of(&[saved]));
            assert!(unstarted(&mut app, 0), "premise: {command} is held");
            app.restart_active_tab();
            let asked = asks_to_start(&app).unwrap_or_else(|| panic!("{command}: not asked"));
            assert!(asked.contains("prompt again"), "{asked}");
            press(&mut app, KeyCode::Char('n'));
            assert!(unstarted(&mut app, 0), "{command}: `n` started it");
            app.restart_active_tab();
            press(&mut app, KeyCode::Char('y'));
            app.land_starting_tabs();
            assert!(!unstarted(&mut app, 0), "{command}: `y` didn't start it");
            let argv = agent_argv(dir, "claude");
            assert!(argv.contains(&"fix the tests".to_owned()), "{argv:?}");
            std::fs::remove_file(dir.join("claude.argv")).ok();
        }
    });
}

/// `:start-held` starts them too, asked once with each named, though no copy
/// held them.
#[test]
fn start_held_starts_the_tabs_held_for_their_prompts() {
    with_a_claude(|jars, dir, program| {
        let command = format!("{program} \"fix the tests\"");
        let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
        app.restore_session(&session_of(&[
            agent_tab(dir, "claude", &command),
            agent_tab(dir, "other", "cat"),
        ]));
        app.land_starting_tabs();
        assert!(unstarted(&mut app, 0), "premise: it is held");
        let _ = app.dispatch_command("start-held");
        let Mode::Prompting(asked) = &app.state.mode else {
            panic!("it doesn't ask: {:?}", app.flash_text());
        };
        let PromptKind::StartHeld { tabs, .. } = &asked.kind else {
            panic!("it asks something else");
        };
        assert_eq!(tabs.len(), 1, "{tabs:?}");
        assert!(tabs[0].row.contains("sends any prompt again"), "{tabs:?}");
        assert!(!tabs[0].row.contains("may still run"), "{tabs:?}");
        assert!(!asked.prefix.contains("copy"), "{}", asked.prefix);
        app.note_frame_drawn(app.runtime.inputs_handled);
        app.runtime.inputs_handled += 1;
        press(&mut app, KeyCode::Char('y'));
        app.land_starting_tabs();
        assert!(!unstarted(&mut app, 0), "{:?}", app.flash_text());
        let argv = agent_argv(dir, "claude");
        assert_eq!(argv, ["fix the tests"]);
    });
}
