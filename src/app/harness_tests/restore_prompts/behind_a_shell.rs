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

/// `code`, read after a frame has shown the question that is up.
fn answer(app: &mut App, code: KeyCode) {
    app.note_frame_drawn(app.runtime.inputs_handled);
    app.runtime.inputs_handled += 1;
    press(app, code);
}

/// Those of `commands`, `CLAUDE` standing for the agent, that a restore starts
/// again, with what the agent was then given.
fn started_again(commands: &[&str]) -> Vec<String> {
    let mut started = Vec::new();
    for command in commands {
        with_a_claude(|jars, dir, program| {
            let command = command.replace("CLAUDE", program);
            let mut app = restored(jars, dir, std::slice::from_ref(&command));
            if !unstarted(&mut app, 0) {
                let argv = agent_argv(dir, "claude");
                started.push(format!("{command}: the agent with {argv:?}"));
            }
        });
    }
    started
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

#[test]
fn a_shell_named_by_a_variable_is_a_shell() {
    let started = started_again(&[
        r#"${SHELL:-/bin/sh} -c 'CLAUDE "fix it"'"#,
        r#""${SHELL:-/bin/sh}" -c 'CLAUDE "fix it"'"#,
    ]);
    assert!(started.is_empty(), "{started:#?}");
}

#[test]
fn a_prompt_with_a_path_in_it_is_seen_in_the_script_eval_is_given() {
    let started = started_again(&[
        r#"sh -c 'eval "CLAUDE fix/it"'"#,
        r#"sh -c 'eval "CLAUDE /init"'"#,
        r#"sh -c 'eval "cd / &&" CLAUDE fix'"#,
    ]);
    assert!(started.is_empty(), "{started:#?}");
}

#[test]
fn an_agent_in_the_words_given_to_a_script_is_seen() {
    let started = started_again(&[
        r#"sh -c '"$@"' _ CLAUDE "fix it""#,
        r#"sh -c 'exec "$0" "$@"' CLAUDE "fix it""#,
        r#"sh -c 'cd "$1"; shift; "$@"' _ / CLAUDE "fix it""#,
    ]);
    assert!(started.is_empty(), "{started:#?}");
}

#[test]
fn an_apostrophe_in_a_comment_or_a_here_document_hides_no_command() {
    let started = started_again(&[
        "sh -c \"# don't wait\nCLAUDE fix\"",
        "sh -c \"cat <<EOF\ndon't\nEOF\nCLAUDE fix\"",
    ]);
    assert!(started.is_empty(), "{started:#?}");
}

#[test]
fn an_agent_is_seen_in_each_way_a_shell_line_starts_it() {
    let started = started_again(&[
        r#"env $NOTHING_SET CLAUDE "fix it""#,
        "bash -c $'cd /\\nCLAUDE fix'",
        r#"bash -c 'function f { CLAUDE "$1"; }; f fix'"#,
        r#"sh -c 'x=$(echo ")"); CLAUDE "fix it"'"#,
        r#"bash -c -o pipefail 'CLAUDE "fix it"'"#,
    ]);
    assert!(started.is_empty(), "{started:#?}");
}

#[test]
fn an_apostrophe_in_a_substituted_here_document_sends_no_prompt_again() {
    // Not `sh`, which is bash 3.2 on macOS and can't read this itself.
    let started = started_again(&[
        "zsh -c \"N=\\$(cat <<EOF\ndon't stop\nEOF\n)\nCLAUDE \\\"\\$N\\\" --allowedTools 'Edit'\"",
    ]);
    assert!(started.is_empty(), "{started:#?}");
}

/// The same for a command that begins with its agent.
#[test]
fn a_here_document_in_an_options_value_sends_no_prompt_again() {
    with_a_claude(|jars, dir, program| {
        let system = "\"$(cat <<'EOF'\nDon't stop\nEOF\n)\"";
        let command = format!("{program} --append-system-prompt {system} 'fix it'");
        // Not `sh`, which is bash 3.2 on macOS and can't read this itself.
        crate::shell::with_test_shell("/bin/zsh", || {
            let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
            app.restore_session(&session_of(&[agent_tab(dir, "claude", &command)]));
            app.land_starting_tabs();
            let held = unstarted(&mut app, 0);
            assert!(held, "started again with {:?}", agent_argv(dir, "claude"));
        });
    });
}

#[test]
fn an_options_value_with_a_blank_sends_no_prompt_again() {
    let started = started_again(&[r#"bash -c 'exec -a "my claude" CLAUDE "fix it"'"#]);
    assert!(started.is_empty(), "{started:#?}");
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

/// What only the shell can tell, in a line that names no agent, holds no tab.
#[test]
fn a_dev_server_behind_a_variable_starts_again() {
    with_a_claude(|jars, dir, _| {
        let npm = fake_agent(dir, "npm").display().to_string();
        std::fs::write(dir.join("vars"), "PORT=3000\n").unwrap();
        let vars = dir.join("vars").display().to_string();
        let commands = [
            format!("env $(cat {vars} | xargs) {npm} run dev"),
            format!("env $NOTHING_SET {npm} run dev"),
            format!("$(echo {npm}) run dev"),
        ];
        let mut app = restored(jars, dir, &commands);
        let held: Vec<_> = (commands.iter().enumerate())
            .filter(|(i, _)| unstarted(&mut app, *i))
            .collect();
        assert!(held.is_empty(), "{held:#?}");
        assert_eq!(agent_argv(dir, "npm"), ["run", "dev"]);
    });
}

/// Where spyc can't tell what a held tab's command starts, neither the tab nor
/// `:start-held` calls it an agent.
#[test]
fn a_held_tab_whose_program_spyc_cant_tell_is_called_no_agent() {
    for command in [
        "$NOTHING_SET \"fix it\"",
        "env $NOTHING_SET CLAUDE \"fix it\"",
        "echo notes | xargs -0 grep claude",
    ] {
        with_a_claude(|jars, dir, program| {
            let command = command.replace("CLAUDE", program);
            let mut app = restored(jars, dir, std::slice::from_ref(&command));
            assert!(unstarted(&mut app, 0), "premise: {command} is held");
            super::super::jar_start::shows(&mut app, "might send a prompt again");
            super::super::jar_start::shows(&mut app, "^a R starts it");
            let screen = tabs(&mut app)
                .active()
                .with_screen(crate::pane::engine::TerminalScreen::contents);
            assert!(!screen.contains("agent"), "{command}: {screen}");
            let _ = app.dispatch_command("start-held");
            let Mode::Prompting(asked) = &app.state.mode else {
                panic!("{command}: not asked");
            };
            assert!(!asked.prefix.contains("agent"), "{}", asked.prefix);
        });
    }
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
            answer(&mut app, KeyCode::Char('n'));
            assert!(unstarted(&mut app, 0), "{command}: `n` started it");
            app.restart_active_tab();
            answer(&mut app, KeyCode::Char('y'));
            app.land_starting_tabs();
            assert!(!unstarted(&mut app, 0), "{command}: `y` didn't start it");
            let argv = agent_argv(dir, "claude");
            assert!(argv.contains(&"fix the tests".to_owned()), "{argv:?}");
            std::fs::remove_file(dir.join("claude.argv")).ok();
        }
    });
}

/// A `y` read before a frame showed the question is no answer to it.
#[test]
fn a_y_typed_ahead_of_the_question_starts_no_held_tab() {
    with_a_claude(|jars, dir, program| {
        let mut app = restored(jars, dir, &behind(dir, program)[..1]);
        assert!(unstarted(&mut app, 0), "premise: it is held");
        app.note_frame_drawn(app.runtime.inputs_handled);
        app.restart_active_tab();
        assert!(asks_to_start(&app).is_some(), "premise: it asks");
        app.runtime.inputs_handled += 1;
        press(&mut app, KeyCode::Char('y'));
        assert!(unstarted(&mut app, 0), "the key typed ahead started it");
        assert!(asks_to_start(&app).is_some(), "the question is still up");
        answer(&mut app, KeyCode::Char('y'));
        app.land_starting_tabs();
        assert!(!unstarted(&mut app, 0), "`y` didn't start it");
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
        answer(&mut app, KeyCode::Char('y'));
        app.land_starting_tabs();
        assert!(!unstarted(&mut app, 0), "{:?}", app.flash_text());
        let argv = agent_argv(dir, "claude");
        assert_eq!(argv, ["fix the tests"]);
    });
}
