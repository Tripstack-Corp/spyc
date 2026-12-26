//! What the loop leaves to a worker: it reads neither the disk nor another
//! process for a delete's question, a look for agents in shell tabs or a
//! debounced autosave, so none of them holds up a key.

use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::reads_here::reads_of;

fn in_a_folder(body: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let dir = root.join("here");
    std::fs::create_dir(&dir).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        let mut app = App::test_app(dir.clone());
        body(&mut app, &dir);
    });
}

#[test]
fn asking_to_remove_a_folder_reads_nothing_on_the_loop() {
    in_a_folder(|app, dir| {
        std::fs::create_dir(dir.join("deep")).unwrap();
        std::fs::write(dir.join("deep/a.txt"), "").unwrap();
        app.state.refresh_listing();
        let reads = reads_of(|| {
            app.apply(&Action::RemovePrompt(None)).unwrap();
        });
        assert!(matches!(app.state.mode, Mode::Prompting(_)), "it asks");
        assert_eq!(reads, 0, "read on the loop");
    });
}

#[test]
fn a_look_for_an_agent_reads_nothing_on_the_loop() {
    in_a_folder(|app, dir| {
        // A loop to wake: without one, looks are taken where they are due.
        let (wake, _woken) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(wake);
        assert!(app.open_pane_tab_in("sh -ic 'sleep 600; :'", dir));
        let mut patience = crate::patience::Patience::new("the shell's job in front");
        let front = |app: &App| {
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            let pane = tabs.active();
            (pane.process_id(), pane.foreground_pgrp())
        };
        while !matches!(front(app), (Some(shell), Some(job)) if shell != job) {
            patience.tick(|| format!("{:?}", front(app)));
            std::thread::sleep(Duration::from_millis(10));
        }
        let due = app.view.started_at;
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().fg_check_due = Some(due);
        let reads = reads_of(|| {
            app.settle_shell_agents(due, &mut RunCtx::for_test());
        });
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(tabs.active_info().fg_checked_at, Some(due), "it looks");
        assert_eq!(reads, 0, "read on the loop");
    });
}

#[test]
fn an_autosave_reads_nothing_on_the_loop() {
    in_a_folder(|app, dir| {
        let claude = dir.join("claude");
        std::fs::create_dir_all(claude.join("sessions")).unwrap();
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(claude);
        assert!(app.open_pane_tab_in("cat", dir));
        assert!(app.open_pane_tab_in("cat", dir));
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        // A claude no hook has named, whose conversation is looked for; the
        // other tab is a shell's, saved where its shell is.
        tabs.tabs_mut()[0].info.command = "claude".into();
        let at: Instant = app.view.started_at;
        let mut ctx = RunCtx::for_test();
        let reads = reads_of(|| {
            app.settle_autosave(at, &mut ctx);
            app.settle_autosave(at + Duration::from_secs(3), &mut ctx);
        });
        assert_eq!(app.runtime.autosaves.awaited(), 1, "it saves");
        assert_eq!(reads, 0, "read on the loop");
        app.finish_autosave();
    });
}
