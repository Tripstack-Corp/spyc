//! A copy of a session another spyc on this machine still runs holds an
//! agent's tab whose command gives it a prompt or runs it once, as it holds a
//! plain program, and starts the rest fresh (#1997).

use super::*;
use crate::state::sessions::AgentKind;

/// The prompt a held tab's command gives its agent.
const PROMPT: &str = "fix the tests";

/// One saved agent tab: the agent, what its command adds after the program,
/// and the arguments it starts with in the copy, `None` when it is held.
struct Row {
    agent: &'static str,
    kind: AgentKind,
    args: &'static str,
    started: Option<&'static [&'static str]>,
}

const ROWS: &[Row] = &[
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " 'fix the tests'",
        started: None,
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " -p",
        started: None,
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --model opus",
        started: Some(&["--model", "opus"]),
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: "",
        started: Some(&[]),
    },
    Row {
        agent: "agy",
        kind: AgentKind::Agy,
        args: " 'fix the tests'",
        started: None,
    },
    Row {
        agent: "agy",
        kind: AgentKind::Agy,
        args: " --print",
        started: None,
    },
    Row {
        agent: "agy",
        kind: AgentKind::Agy,
        args: " --mode plan",
        started: Some(&["--mode", "plan"]),
    },
    Row {
        agent: "agy",
        kind: AgentKind::Agy,
        args: "",
        started: Some(&[]),
    },
    Row {
        agent: "zot",
        kind: AgentKind::Zot,
        args: " 'fix the tests'",
        started: None,
    },
    Row {
        agent: "zot",
        kind: AgentKind::Zot,
        args: " -p",
        started: None,
    },
    Row {
        agent: "zot",
        kind: AgentKind::Zot,
        args: " --model gpt-5",
        started: Some(&["--model", "gpt-5"]),
    },
    Row {
        agent: "zot",
        kind: AgentKind::Zot,
        args: "",
        started: Some(&[]),
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --add-dir ../a ../b",
        started: Some(&["--add-dir", "../a", "../b"]),
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --allowedTools Bash Edit",
        started: Some(&["--allowedTools", "Bash", "Edit"]),
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --allowedTools Bash Edit -- 'fix it'",
        started: None,
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --add-dir ../a --model opus 'fix it'",
        started: None,
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --effort high",
        started: Some(&["--effort", "high"]),
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --effort high 'fix it'",
        started: None,
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: " --cloud='fix it'",
        started: None,
    },
    Row {
        agent: "zot",
        kind: AgentKind::Zot,
        args: " -s chatty-lake --model gpt-5",
        started: Some(&["--model", "gpt-5"]),
    },
    Row {
        agent: "zot",
        kind: AgentKind::Zot,
        args: " --session-name chatty-lake",
        started: Some(&[]),
    },
    Row {
        agent: "claude",
        kind: AgentKind::Claude,
        args: ATTACH,
        started: None,
    },
];

/// A command that opens a session the original may have open.
const ATTACH: &str = " attach 7c5dcf5d";

/// The directory row `index`'s stand-in agent logs its arguments in.
fn row_dir(dir: &std::path::Path, index: usize) -> std::path::PathBuf {
    dir.join(format!("row-{index}"))
}

/// Whether row `index`'s stand-in agent has logged a start.
fn ran(dir: &std::path::Path, index: usize, agent: &str) -> bool {
    row_dir(dir, index).join(format!("{agent}.argv")).exists()
}

/// Save a session running here with a tab for each of [`ROWS`], each its
/// own stand-in agent, none built by spyc, and restore a copy of it.
fn copy_of_the_rows(jars: &TestDir, dir: &std::path::Path) -> App {
    let tabs = ROWS
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let exe = fake_agent(&row_dir(dir, index), row.agent);
            crate::state::sessions::SavedTab {
                agent_kind: row.kind,
                ..elsewhere::plain_tab(&format!("{}{}", exe.display(), row.args), dir)
            }
        })
        .collect();
    save_running_here(tabs);
    copy_of_the_session_running_here(jars, dir, ROWS.len())
}

/// A copy of a session running here starts an agent's tab with only flags,
/// or none, fresh with those flags, and holds one whose command gives its
/// agent a prompt or runs it once: claude, agy and zot alike. Neither held
/// tab's agent ran.
#[test]
fn a_copy_of_a_session_running_here_holds_agents_given_a_prompt() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut app = copy_of_the_rows(&tmp, &dir);
        for (index, row) in ROWS.iter().enumerate() {
            let what = format!("{}{}", row.agent, row.args);
            match row.started {
                Some(args) => {
                    assert!(!unstarted(&mut app, index), "{what:?} wasn't started");
                    let argv = agent_argv(&row_dir(&dir, index), row.agent);
                    assert_eq!(argv, args.to_vec(), "{what:?} started with other arguments");
                }
                None => assert!(
                    unstarted(&mut app, index),
                    "{what:?} started beside the original, which runs it already"
                ),
            }
        }
        for (index, row) in ROWS.iter().enumerate() {
            if row.started.is_none() {
                assert!(
                    !ran(&dir, index, row.agent),
                    "{}{}'s agent ran",
                    row.agent,
                    row.args
                );
            }
        }
    });
}

/// The tab held because its command goes to a session the original may have
/// open says that, and nothing of a prompt.
#[test]
fn a_tab_held_for_its_session_says_so() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut app = copy_of_the_rows(&tmp, &dir);
        let index = ROWS.iter().position(|row| row.args == ATTACH);
        let index = index.expect("a row that attaches");
        super::super::jar_start::tabs(&mut app).switch_to(index);
        super::super::jar_start::shows(&mut app, "may reach the original");
        let screen = super::super::jar_start::tabs(&mut app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents);
        assert!(!screen.contains("prompt"), "{screen}");
    });
}

/// The tab held for its prompt says the original runs here, that its command
/// may give a prompt, which holds for one spyc can't tell too, and that `^a R`
/// sends any prompt again, not that it continues a conversation; and `^a R`
/// starts it with that prompt.
#[test]
fn a_tab_held_for_its_prompt_says_so_and_a_restart_sends_it() {
    let tmp = short_dir();
    super::super::manifest_v2::in_temp_home(tmp.path(), |_| {
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        let mut app = copy_of_the_rows(&tmp, &dir);
        assert!(unstarted(&mut app, 0), "premise: the copy held the prompt");
        super::super::jar_start::tabs(&mut app).switch_to(0);
        super::super::jar_start::shows(&mut app, "this is a copy");
        super::super::jar_start::shows(&mut app, &format!("runs on {}", elsewhere::HERE));
        super::super::jar_start::shows(&mut app, "its command may send a prompt again");
        super::super::jar_start::shows(&mut app, "^a R starts it anyway");
        let screen = super::super::jar_start::tabs(&mut app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents);
        assert!(
            ["continues its", "continues a", "may continue a"]
                .iter()
                .all(|says| !screen.contains(&format!("{says} conversation"))),
            "a fresh agent's tab says it continues a conversation: {screen}"
        );
        app.restart_active_tab();
        assert!(unstarted(&mut app, 0), "it is asked about first");
        app.note_frame_drawn(app.runtime.inputs_handled);
        app.runtime.inputs_handled += 1;
        press(&mut app, KeyCode::Char('y'));
        app.land_starting_tabs();
        let argv = agent_argv(&row_dir(&dir, 0), "claude");
        assert_eq!(argv, vec![PROMPT.to_owned()], "^a R didn't send the prompt");
    });
}
