//! A column whose folder has gone goes home, whoever removed it (#60).

use super::*;
use crate::app::state::Side;

/// `test` with `a` at home, in `root/here`, and the other column in `sub`,
/// which `removed` takes away and a refresh then notices.
fn sent_home(home: impl Fn(&Loop) -> Option<PathBuf>, removed: impl Fn(&Loop)) -> SentHome {
    let mut end = None;
    with_loop(|on| {
        let sub = on.sub.clone();
        std::fs::create_dir(sub.join("deep")).unwrap();
        on.app.open_second_commander_at(&sub.join("deep"));
        on.app
            .state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = Side::Left;
        on.app.state.active_project_mut().home = home(on);
        let drawn = on.app.state.col(Side::Right).list_generation;
        removed(on);
        on.app.state.refresh_listing();
        on.app.land_open_folders();
        let root = on.here.parent().unwrap().to_path_buf();
        let b = on.app.state.col(Side::Right);
        assert_ne!(b.list_generation, drawn, "it still draws the old rows");
        let rel = |path: &Path| path.strip_prefix(&root).unwrap().display().to_string();
        end = Some(SentHome {
            b: rel(&b.listing.dir),
            rows: b.rows.iter().map(|r| r.display.clone()).collect(),
            a: rel(on.dir()),
            said: on.said().to_owned(),
        });
    });
    end.unwrap()
}

struct SentHome {
    b: String,
    rows: Vec<String>,
    a: String,
    said: String,
}

/// The rows are what is drawn and what the keys act on, so the folder alone
/// isn't enough. A column whose folder is there stays.
#[test]
fn a_column_in_a_removed_folder_goes_home_and_lists_it() {
    let home = |on: &Loop| Some(on.other());
    let end = sent_home(home, |on| std::fs::remove_dir_all(&on.sub).unwrap());
    assert_eq!((end.a.as_str(), end.b.as_str()), ("here", "other"));
    assert_eq!(end.rows, ["o.txt"]);
    assert!(end.said.contains("project home"), "{:?}", end.said);
}

/// With no home, or one that has gone as well, a column goes to the nearest
/// folder above its own that is there, so that none is left on a dead path.
#[test]
fn a_column_with_no_home_goes_to_the_nearest_folder_above() {
    for home in [None, Some("nowhere")] {
        let home = |on: &Loop| home.map(|name| on.here.join(name));
        let end = sent_home(home, |on| std::fs::remove_dir_all(&on.sub).unwrap());
        assert_eq!((end.a.as_str(), end.b.as_str()), ("here", "here"));
        assert!(end.said.contains("moved to"), "{:?}", end.said);
    }
}

/// The agent that removes a tree is answered once the column left in it is
/// home, with the context it reads next written.
#[test]
fn a_worktrees_removal_is_answered_once_its_column_is_home() {
    use crate::app::worktree_ops::{WorktreeCompletion, WorktreeJobResult, WorktreeOutcome};
    use crate::mcp_cmd::McpResponse;
    use std::sync::mpsc::{TryRecvError, channel};
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        on.keys("\n");
        on.land();
        assert_eq!(on.dir(), sub, "premise");
        on.app.state.active_project_mut().home = Some(other.clone());
        std::fs::remove_dir_all(&sub).unwrap();
        let slow = ReadWatch::holding(&other);
        let (reply, answer) = channel();
        on.app.runtime.worktree_results.land(WorktreeOutcome {
            result: WorktreeJobResult {
                response: McpResponse::Ok {
                    message: "removed".into(),
                },
                flash: Some("removed".into()),
                mutated: true,
                open_path: None,
                removed: Some(sub),
                leave_for: None,
                created_path: None,
            },
            completion: WorktreeCompletion::Mcp(reply),
            project: on.app.state.active,
            origin: None,
        });
        on.pass();
        while !on.app.state.a_folder_is_opening() {
            on.land();
        }
        slow.until_held();
        assert_eq!(answer.try_recv().unwrap_err(), TryRecvError::Empty);
        slow.let_go();
        while on.app.state.a_folder_is_opening() {
            on.land();
        }
        assert!(matches!(answer.try_recv(), Ok(McpResponse::Ok { .. })));
        assert_eq!(on.dir(), other);
        let context = on.app.view.project().last_context.as_ref().unwrap();
        assert_eq!(context.cwd, other);
    });
}
