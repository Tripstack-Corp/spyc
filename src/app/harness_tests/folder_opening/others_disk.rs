//! A project on a healthy disk beside one whose disk doesn't answer (#2675):
//! no look at the one's folders waits for the other's. The watches hold each
//! look for a folder too, so one made on the loop's thread panics.

use super::jumps::{land_all, serve};
use super::*;
use crate::app::file_ops::FileOutcome;
use crate::app::state::{ProjectId, SwitcherRow};
use crate::app::worktree_ops::{WorktreeCompletion, WorktreeJobResult, WorktreeOutcome};
use crate::mcp_cmd::{McpCommand, McpResponse};

/// A project at `root/other` beside the one in view, its list not yet read: as
/// a restore leaves one whose disk didn't answer.
fn with_other_unread(on: &mut Loop) -> ProjectId {
    let other = on.other();
    let id = on.app.add_test_project(&other);
    let project = on.app.state.open_projects_mut().find(|p| p.id == id);
    project.unwrap().left.installs = 0;
    id
}

/// `Space n`, then `dir` in its prompt, then Enter.
fn space_n(on: &mut Loop, dir: &Path) {
    on.keys(" n");
    let Mode::Prompting(prompt) = &mut on.app.state.mode else {
        panic!("no prompt: {:?}", on.said());
    };
    prompt.buffer = dir.display().to_string();
    let typed = prompt.buffer.clone();
    if let Some(editor) = prompt.editor.as_mut() {
        editor.set_content(&typed);
    }
    on.press(KeyCode::Enter);
}

/// Open a project at `dir` and close it.
fn close_one_at(on: &mut Loop, dir: &Path) {
    let first = on.app.state.active;
    space_n(on, dir);
    land_all(on);
    assert_eq!(on.dir(), dir, "premise: it opened: {:?}", on.said());
    let id = on.app.state.active;
    on.app.switch_project(first);
    on.app.remove_test_project(id);
}

/// The closed projects `Space j` lists, once their rows have come.
fn closed_rows(on: &mut Loop) -> Vec<PathBuf> {
    on.keys(" j");
    let closed = |on: &Loop| -> Vec<PathBuf> {
        let rows = on.app.state.pending_projects.iter().flatten();
        rows.filter_map(|row| match row {
            SwitcherRow::Closed(closed) => Some(closed.project.anchor().to_path_buf()),
            SwitcherRow::Open(_) => None,
        })
        .collect()
    };
    crate::patience::until("the closed rows", Duration::from_millis(5), || {
        on.pass();
        !closed(on).is_empty()
    });
    closed(on)
}

fn switcher(on: &Loop) -> String {
    let pager = on.app.view.project().pager.as_ref().unwrap();
    let lines = pager.lines.iter().map(ToString::to_string);
    lines.collect::<Vec<_>>().join("\n")
}

/// `Space n` on a healthy disk opens, with another open project's disk dead.
#[test]
fn a_project_opens_while_another_open_ones_disk_is_dead() {
    with_loop(|on| {
        with_other_unread(on);
        let sub = on.sub.clone();
        let dead = ReadWatch::holding_looks(&on.other());
        space_n(on, &sub);
        crate::patience::until("the project", Duration::from_millis(5), || {
            on.pass();
            on.dir() == sub
        });
        assert_eq!(dead.reads(), 0, "the other's disk was asked");
    });
}

/// `Space j` lists the closed projects with the disk of one of them dead. That
/// one is listed too, and said not to have answered.
#[test]
fn closed_projects_are_listed_while_the_disk_of_one_is_dead() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        close_one_at(on, &sub);
        close_one_at(on, &other);
        let dead = ReadWatch::holding_looks(&other);
        assert_eq!(closed_rows(on), [other, sub]);
        let shown = switcher(on);
        assert_eq!(shown.matches("no answer").count(), 1, "{shown}");
        assert_eq!(dead.reads_on_this_thread(), 0);
    });
}

/// `Space j` again and again leaves one look at a dead disk, not one for each.
#[test]
fn a_dead_closed_project_listed_again_and_again_is_asked_once() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        close_one_at(on, &sub);
        close_one_at(on, &other);
        let dead = ReadWatch::holding_looks(&other);
        for _ in 0..5 {
            assert_eq!(closed_rows(on).len(), 2);
            on.keys("q");
        }
        assert_eq!(dead.reads(), 1);
        dead.let_go();
        crate::patience::until("the answer", Duration::from_millis(5), || {
            let rows = closed_rows(on).len();
            let shown = switcher(on);
            on.keys("q");
            rows == 2 && !shown.contains("no answer")
        });
    });
}

/// A closed project's disk that dies once a worker has looked at its folders:
/// it is reopened by what the worker saw.
#[test]
fn a_disk_that_dies_as_a_project_reopens_holds_nothing_up() {
    with_loop(|on| {
        let other = on.other();
        close_one_at(on, &other);
        let closed = on.app.state.closed_projects[0].clone();
        on.app.state.pending_projects = Some(vec![SwitcherRow::Closed(Box::new(closed))]);
        on.app.switch_to_pending_project(0);
        on.settle();
        // The project's own read, not a look at the list in view.
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("the read", Duration::from_millis(1), || {
            results.any(|(_, outcome)| matches!(outcome, FileOutcome::FolderOpened { .. }))
        });
        let dead = ReadWatch::holding_looks(&other);
        on.pass();
        assert_eq!(on.app.state.open_projects().count(), 2, "{:?}", on.said());
        assert_eq!(dead.reads_on_this_thread(), 0);
    });
}

/// An agent's connection finds its project by its folder, with no look at a
/// disk from the loop: neither its own project's nor another's.
#[test]
fn an_agent_is_bound_with_no_look_at_a_disk() {
    with_loop(|on| {
        let theirs = with_other_unread(on);
        let (here, other) = (on.here.clone(), on.other());
        // The looks for the columns' folders that the setup asked for end first.
        crate::patience::until("the setup's looks", Duration::from_millis(1), || {
            on.pass();
            on.app.runtime.project().gone_looks.is_empty()
        });
        let dead = [&here, &other].map(|dir| ReadWatch::holding_looks(dir));
        for (cwd, project) in [(here, on.app.state.active), (other, theirs)] {
            let cwd = Some(cwd);
            let bind = McpCommand::Bind { pane_id: None, cwd };
            let Ok(McpResponse::Ok { message }) = serve(on, bind, None).try_recv() else {
                panic!("not answered");
            };
            let bound: serde_json::Value = serde_json::from_str(&message).unwrap();
            assert_eq!(bound["project"], project.to_string());
        }
        assert_eq!(dead.map(|dead| dead.reads()), [0, 0]);
    });
}

/// An agent that made a worktree is answered while the disk of the list in
/// view doesn't answer.
#[test]
fn a_worktrees_answer_waits_for_no_list() {
    with_loop(|on| {
        let here = on.here.clone();
        let dead = ReadWatch::holding_looks(&here);
        let (reply, answer) = std::sync::mpsc::channel();
        on.app.runtime.worktree_results.land(WorktreeOutcome {
            result: WorktreeJobResult {
                response: McpResponse::Ok {
                    message: "made".into(),
                },
                flash: Some("made".into()),
                mutated: true,
                open_path: None,
                removed: None,
                leave_for: None,
                created_path: None,
            },
            completion: WorktreeCompletion::Mcp(reply),
            project: on.app.state.active,
            origin: None,
        });
        std::fs::write(here.join("new.txt"), "").unwrap();
        on.pass();
        assert!(matches!(answer.try_recv(), Ok(McpResponse::Ok { .. })));

        dead.let_go();
        crate::patience::until("the new list", Duration::from_millis(5), || {
            on.pass();
            super::meanwhile::lists(on, "new.txt")
        });
        assert_eq!(dead.reads_on_this_thread(), 0);
    });
}
