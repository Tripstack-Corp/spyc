//! #2788: a session of every kind of tab, restored once the machine has started
//! again, every jar and program gone with it.

use super::ended_away::command_tab;
use super::*;
use crate::app::harness_tests::restore_prompts::session_of;
use crate::proc_group::table::{INITIAL_PID_NS, Whereabouts};
use crate::state::sessions::{AgentKind, SavedTab, SavedTask};

/// A tab saved as it ran `command`, by `id`, all of it gone since.
fn gone(dir: &Path, id: &str, command: &str) -> SavedTab {
    let mut tab = command_tab(dir);
    tab.command = command.into();
    tab.pane_id = id.into();
    tab.jar_socket = Some(dir.join(format!("{id}.sock")));
    tab
}

/// The shell, the agent, the agent behind a `cd` and the wrapper that its
/// `agent` names start again. The command and the task don't, and the command's
/// tab says that the machine has restarted, and which keys run it.
#[test]
fn after_a_restart_of_the_machine_only_the_command_waits() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let agent = fake_agent(dir.path(), "claude").display().to_string();
        let mut told = gone(dir.path(), "agent", &agent);
        told.agent_kind = AgentKind::Claude;
        let mut hinted = gone(dir.path(), "hinted", "cat");
        hinted.agent_hint = Some(AgentKind::Codex);
        let mut saved = session_of(&[
            gone(dir.path(), "shell", "sh"),
            told,
            gone(dir.path(), "cd", &format!("cd / && {agent}")),
            hinted,
            gone(dir.path(), "dev", &marking(dir.path())),
        ]);
        saved.tasks = vec![SavedTask {
            title: "watch".into(),
            cmd_display: marking(dir.path()),
            jar_socket: dir.path().join("task.sock"),
        }];
        saved.process_table = crate::proc_group::table::here();
        // A container can't tell a boot of its own from another machine, and there
        // the machine is taken to have stayed up.
        let table = &saved.process_table;
        let tells = table.place.is_some() && table.pid_ns.is_none_or(|ns| ns == INITIAL_PID_NS);
        if tells {
            saved.process_table.boot = Some(uuid::Uuid::from_u128(1));
            assert_eq!(saved.whereabouts(), Some(Whereabouts::EarlierBoot));
        }

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&saved);
        app.land_starting_tabs();
        app.drain_pane_output();
        tabs(&mut app).mark_exited();
        let runs: Vec<bool> = (tabs(&mut app).tabs().iter())
            .map(|entry| entry.pane.process_id().is_some())
            .collect();
        assert_eq!(runs, [true, true, true, true, false]);
        assert!(starts(dir.path()).is_empty(), "the command or the task ran");

        tabs(&mut app).switch_to(4);
        let said = held_text(&mut app);
        assert_eq!(
            said.contains("The machine has restarted since"),
            tells,
            "{said}"
        );
        for says in ["^a R runs it again", ":start-held"] {
            assert!(said.contains(says), "{says:?}: {said}");
        }
        for entry in tabs(&mut app).tabs_mut() {
            entry.pane.shutdown_reporting(END, || {});
        }
    });
}

/// A failed start's mark that reads as an earlier boot's, as one of a cloned
/// machine that shares this home does, while its jar runs: the jar's lock, or its
/// process, says that it does, so no save takes the mark or the token.
#[test]
fn a_mark_of_an_earlier_boot_stays_while_its_jar_runs() {
    let table = crate::proc_group::table::here();
    // A container can't tell a boot of its own from another machine.
    if table.place.is_none() || table.pid_ns.is_some_and(|ns| ns != INITIAL_PID_NS) {
        return;
    }
    for named in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, socket) = marked_tab(&mut app, dir.path());
            let _ends = Ends(vec![first]);
            let id = tabs(&mut app).active_info().id.clone();
            let mark = super::starts_again::mark_of(&app, &id);
            let text = std::fs::read(&mark).expect("premise: its start's mark");
            let mut said: serde_json::Value = serde_json::from_slice(&text).unwrap();
            said["pid"] = 1.into();
            said["process_boot"] = uuid::Uuid::from_u128(1).to_string().into();
            let start = said["start"].as_object_mut().unwrap();
            start.insert("told".into(), true.into());
            if !named {
                start.remove("jar");
                start.remove("program");
            }
            std::fs::write(&mark, serde_json::to_vec(&said).unwrap()).unwrap();
            app.listed_in_a_save(&session_of(&[gone(dir.path(), "another", "sh")]));
            let kept = (mark.exists(), token_of(&app, &socket).exists());
            assert!(runs(first), "premise: its program runs");
            assert_eq!(kept, (true, true), "(mark, token), its jar named: {named}");
        });
    }
}
