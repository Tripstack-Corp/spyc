//! With no thread to be had, as at the user's limit on processes, what a key
//! starts fails and says so, and spyc goes on (#2688).

use std::path::Path;
use std::sync::mpsc;

use super::*;
use crate::app::FlashKind;
use crate::app::clipboard::SaidIn;
use crate::app::git_view_session::{DiffScope, GitViewKind};
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::image_ops::ImageOutcome;
use crate::app::inventory_ops::{InventoryOp, YankSource};
use crate::app::landing::tests::with_no_threads;
use crate::app::mcp_routing::PaneInfoScope;
use crate::app::worktree_ops::WorktreeAnswer;
use crate::mcp_cmd::McpResponse;

/// What each says of it.
const NONE: &str = "no thread could be started for it";

/// spyc in a folder with `a.txt`.
fn with_app(test: impl FnOnce(&mut App, &Path)) {
    let tmp = super::jar_start::short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap().join("work");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.view.term_size = (100, 32);
        test(&mut app, &dir);
    });
}

/// The error on the status line, if that is what is there.
fn error(app: &App) -> Option<&str> {
    let flash = app.state.flash.as_ref();
    flash
        .filter(|flash| matches!(flash.kind, FlashKind::Error))
        .map(|flash| flash.text.as_str())
}

/// Starts something with the folder it is in, then lands what came of it.
type Case = (&'static str, fn(&mut App, &Path), fn(&mut App));

const CASES: &[Case] = &[
    (
        "a yank to the inventory",
        |app, dir| {
            app.spawn_inventory_op(InventoryOp::Yank {
                sources: vec![YankSource::plain(dir.join("a.txt"))],
            });
        },
        |app| {
            app.apply_inventory_outcomes();
        },
    ),
    (
        "a removal",
        |app, dir| {
            app.spawn_graveyard_op(GraveyardOp::Archive {
                paths: vec![dir.join("a.txt")],
            });
        },
        |app| {
            app.apply_graveyard_outcomes();
        },
    ),
    (
        "a copy to the clipboard",
        |app, _| {
            app.view.is_ssh = false;
            app.copy_and_say("text".into(), "yanked".into(), SaidIn::Status);
        },
        |app| {
            app.apply_clipboard_writes();
        },
    ),
    (
        "a middle click",
        |app, _| app.spawn_clipboard_read(),
        |app| {
            app.apply_clipboard_pastes();
        },
    ),
    (
        "an image",
        |app, _| {
            app.spawn_image_work(|_| ImageOutcome::NothingCaptured {
                tab_id: String::new(),
                paste: 0,
            });
        },
        |app| {
            app.apply_image_outcomes();
        },
    ),
    (
        "W l",
        |app, _| app.worktree_list(),
        |app| {
            app.apply_worktree_rows();
        },
    ),
    (
        "W n",
        |app, dir| {
            app.spawn_worktree_answer(WorktreeAnswer::New {
                dir: dir.to_path_buf(),
                branch: "b".into(),
                home: None,
            });
        },
        |app| {
            app.apply_worktree_outcomes();
        },
    ),
    (
        "the closed projects",
        |app, _| app.spawn_closed_rows(),
        |app| {
            app.apply_closed_rows();
        },
    ),
    (":grep", |app, _| app.open_grep_pager("one"), |_| {}),
    ("F", |app, _| app.open_find_picker(), |_| {}),
    (
        "disk use",
        |app, dir| app.open_disk_tree(dir.to_path_buf()),
        |_| {},
    ),
    (
        "gd",
        |app, dir| {
            app.open_git_view(
                GitViewKind::Diff {
                    repo_root: dir.to_path_buf(),
                    paths: vec!["a.txt".into()],
                    scope: DiffScope::HeadToWorktree,
                },
                "git diff a.txt".into(),
            );
        },
        |app| {
            app.drain_pending_git_view();
        },
    ),
    (
        "a tab",
        |app, dir| {
            assert!(!app.open_pane_tab_in("cat", dir), "a tab opens");
        },
        |_| {},
    ),
];

/// Each says that no thread could be had, and opens nothing.
#[test]
fn what_a_key_starts_fails_and_says_so() {
    let mut wrong = Vec::new();
    for (what, start, land) in CASES {
        with_app(|app, dir| {
            let start = std::panic::AssertUnwindSafe(|| with_no_threads(|| start(app, dir)));
            if std::panic::catch_unwind(start).is_err() {
                wrong.push(format!("{what}: it panics, or starts"));
                return;
            }
            land(app);
            if !error(app).is_some_and(|said| said.contains(NONE)) {
                wrong.push(format!("{what}: {:?}", app.flash_text()));
            }
            let open = app.view.project().pager.is_some() || app.runtime.find_picker.is_some();
            if open {
                wrong.push(format!("{what}: a pager opened"));
            }
            if !dir.join("a.txt").exists() {
                wrong.push(format!("{what}: the file is gone"));
            }
        });
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `J`'s prompt stays open, without its default.
#[test]
fn the_jump_prompt_stays_open() {
    with_app(|app, dir| {
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Jump, "jump to: "));
        let lines = vec!["a.txt".to_string()];
        with_no_threads(|| app.spawn_jump_default(lines, dir.to_path_buf()));
        app.apply_jump_defaults();
        assert!(
            error(app).is_some_and(|said| said.contains(NONE)),
            "{:?}",
            app.flash_text()
        );
        assert!(matches!(app.state.mode, Mode::Prompting(_)));
    });
}

/// The recap of a tab come back to is said to have failed, and none is
/// waited for.
#[test]
fn a_recap_is_waited_for_no_longer() {
    with_app(|app, dir| {
        app.state.active_project_mut().pane.pane_height_pct = 50;
        assert!(app.open_landed_tab_in("cat", dir));
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        let (pane_id, started) = (tabs.active_info().id.clone(), tabs.active_info().spawn_at);
        app.state.flash = None;
        with_no_threads(|| {
            app.start_away_recap(crate::app::away_recap::Absence {
                pane_id,
                turns: 1,
                left: started,
                done: started,
            });
        });
        app.apply_away_recaps();
        assert_eq!(app.runtime.away_recaps.out, 0);
        assert!(
            error(app).is_some_and(|said| said.contains(NONE)),
            "{:?}",
            app.flash_text()
        );
    });
}

/// An agent that asks is told, never left to its own time limit.
#[test]
fn an_agent_is_told_why_get_pane_info_failed() {
    with_app(|app, dir| {
        assert!(app.open_landed_tab_in("cat", dir));
        let (reply, answer) = mpsc::channel();
        with_no_threads(|| app.answer_pane_info(PaneInfoScope::All, reply));
        match answer.try_recv() {
            Ok(McpResponse::Error { message }) => assert!(message.contains(NONE), "{message}"),
            other => panic!("not an error: {other:?}"),
        }
    });
}

/// A task that can't become a tab stays a task, its program running.
#[test]
fn a_task_stays_a_task() {
    with_app(|app, _| {
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture();
        with_no_threads(|| app.promote_task_to_pane(None));
        assert!(
            error(app).is_some_and(|said| said.contains(NONE)),
            "{:?}",
            app.flash_text()
        );
        assert_eq!(app.runtime.background_tasks.tasks.len(), 1);
        app.promote_task_to_pane(None);
        assert_eq!(app.runtime.background_tasks.tasks.len(), 0);
        assert!(app.runtime.project().pane_tabs.is_some());
    });
}

/// It removes nothing, so what it was of is picked again.
#[test]
fn a_removal_that_gets_no_thread_leaves_its_picks() {
    with_app(|app, dir| {
        let file = dir.join("a.txt");
        app.state.cur_mut().picks.insert(&file);
        let side = app.state.focused_side();
        app.state.will_remove(side, std::slice::from_ref(&file));
        assert!(app.state.cur().picks.is_empty(), "premise");
        let paths = vec![file.clone()];
        with_no_threads(|| app.spawn_graveyard_op(GraveyardOp::Archive { paths }));
        app.apply_graveyard_outcomes();
        assert!(error(app).is_some_and(|said| said.contains(NONE)));
        assert_eq!(app.state.cur().picks.sorted(), [file]);
    });
}
