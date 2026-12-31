//! A tab in a folder of another host is told nothing by the folder here of the
//! same path (#2182): not the files changed in it, nor its branch. The host is
//! this machine, so each folder there is one here too, as the same checkout on
//! two machines is.

use super::column::{Column, with_column};
use super::new_tab::{answer, chord, close_all, no_tab, ran_in};
use super::*;
use crate::app::away_recap::Absence;
use crate::git::test_support::run_git;
use crate::keymap::ProjectAction;
use crate::mcp_cmd::McpCommand;
use crate::pane::AgentActivity;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

/// A claude on the host, in the folder its list shows.
fn claude_there(on: &mut Column) {
    crate::fork_lock::write_program(
        on.scene.ssh.far_bin().join("claude"),
        format!("#!/bin/sh\n{}\n", on.scene.noting()),
    )
    .unwrap();
    on.far();
    assert!(no_tab(on), "premise");
    chord(on, 'c');
    answer(on, "claude");
    assert_eq!(ran_in(on, 1), on.srv);
    assert!(
        tabs(&mut on.app).active_info().cwd.is_dir(),
        "premise: it is a folder here"
    );
}

/// The board and the recap say nothing of the repository here.
#[test]
fn no_branch_or_changed_file_here_is_its_own() {
    with_column("nh-branch", |on| {
        run_git(&on.srv, &["init", "-q", "--initial-branch", "only-here"]);
        run_git(&on.srv, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        // Before the file is written.
        let left = on.app.view.started_at;
        claude_there(on);
        std::fs::write(on.srv.join("changed"), "since").unwrap();

        let pane_id = tabs(&mut on.app).active_info().id.clone();
        on.app.start_away_recap(Absence {
            pane_id,
            turns: 1,
            left,
            done: left,
        });
        on.app.state.flash = None;
        eventually("the recap to land", || {
            on.app.apply_away_recaps();
            on.app.runtime.away_recaps.out == 0
        });
        assert!(on.said().contains("1 turn"), "premise: {}", on.said());
        assert!(!on.said().contains("changed"), "{}", on.said());

        // As a report of its own leaves it, for the board to list it.
        tabs(&mut on.app).active_tab_mut().info.activity = AgentActivity::Done;
        let board = Action::Project(ProjectAction::Board);
        on.app.apply(&board).unwrap();
        let mut ctx = RunCtx::for_test();
        on.app.settle_agent_board(left, &mut ctx);
        eventually("the look to land", || {
            on.app.settle_agent_board(left, &mut ctx);
            on.app.runtime.pickers.boards.places.all_landed()
        });
        let pager = on.app.view.project().pager.as_ref();
        let lines = pager.expect("the board is open").lines.iter();
        let lines: Vec<_> = lines.map(ToString::to_string).collect();
        assert!(
            lines.iter().any(|l| l.contains("claude@nh-branch")),
            "premise: {lines:#?}"
        );
        assert!(!lines.iter().any(|l| l.contains("only-here")), "{lines:#?}");
        on.app.view.project_mut().pager = None;
        close_all(on);
    });
}

/// What it claims by a relative path is no file of the folder here.
#[test]
fn its_claim_is_on_no_file_here() {
    with_column("nh-claim", |on| {
        std::fs::write(on.srv.join("both"), "").unwrap();
        claude_there(on);
        let pane = tabs(&mut on.app).active_info().id.clone();
        on.app.execute_mcp_command(McpCommand::RegisterScope {
            pane_id: Some(pane),
            pane: None,
            paths: vec!["both".into()],
            intent: "editing".into(),
            pr: None,
            note: None,
        });
        assert_eq!(on.app.state.scope_registry.len(), 1, "premise");

        on.app.state.chdir(&on.srv).unwrap();
        let c = on.app.state.cur_mut();
        let row = c.rows.iter().position(|row| row.path.ends_with("both"));
        c.cursor.index = row.expect("premise: it is in the list here");
        eventually("the claim's look to land", || {
            on.app.apply_claim_looks();
            on.app.settle_claimed_files();
            on.app.claims_are_known()
        });
        let mut screen = Terminal::new(TestBackend::new(200, 30)).unwrap();
        screen.draw(|frame| on.app.render(frame)).unwrap();
        let drawn = screen.backend().to_string();
        assert!(drawn.contains("both"), "premise: {drawn}");
        assert!(!drawn.contains("claimed:"), "{drawn}");
        close_all(on);
    });
}
