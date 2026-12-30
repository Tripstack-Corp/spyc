//! #2698: a `^a R` that saw its program end and then got no thread, for the
//! new start or for the pane that says so: the tab can be started again, once
//! and in its conversation, by the next `^a R` and by the next spyc.

use super::saved::started_or_settled;
use super::survivors::{place_is_back, place_that_can_go, restart_shows, starts_one_copy};
use super::*;
use crate::pane::tabs::PendingResumeSend;
use crate::state::sessions::SavedProgramState;
use crate::threads::{with_no_threads, with_threads};

const CLAUDES: &str = "c1a0de00-0000-4000-8000-000000002698";

/// A tab running a claude in the conversation [`CLAUDES`], which notes its pid.
fn claudes_tab(app: &mut App, root: &Path) -> i32 {
    let home = root.join("claude-home");
    crate::app::harness_tests::claude_home::conversation(&home, root, CLAUDES, "hello", false);
    let body = format!("echo $$ >> {}\nexec cat\n", root.join("pid").display());
    let claude = crate::app::harness_tests::jar_start::script(root, "claude", &body);
    let (first, _) = tab_noting_its_pid(app, root, &claude.display().to_string());
    let info = tabs(app).active_info_mut();
    info.claude_home = Some(home);
    info.live_session_id = Some(CLAUDES.into());
    first
}

/// Restart the tab, its jar [`pausing_at`] `socket-gone`: the place for the new
/// jar goes as its program ends, and its landing has no thread to be had. Then
/// have both again.
fn restarts_with_no_thread_to_say_so(app: &mut App, root: &Path) {
    let gate = place_that_can_go(app, root);
    app.restart_tab_now(0);
    let holding = reached(&root.join("socket-gone"));
    std::fs::remove_dir_all(gate).unwrap();
    drop(holding);
    eventually("the restart to fail", || {
        app.runtime.pane_starts.wait(Duration::from_millis(20))
    });
    with_no_threads(|| app.apply_pane_starts());
    place_is_back(app);
    app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
}

/// The active tab doesn't say that it starts with nothing left to start it.
#[track_caller]
fn starts_no_more(app: &mut App, when: &str) {
    assert!(
        !tabs(app).active().starting(),
        "{when}: its start is over, and the tab still says that it is starting"
    );
}

/// The conversation `/resume` is to be typed for in the active tab.
fn resumes(app: &mut App) -> Option<String> {
    match &tabs(app).active_info().pending_resume_send {
        Some(PendingResumeSend::Text { sid, .. }) => Some(sid.clone()),
        _ => None,
    }
}

#[test]
fn a_restart_with_no_thread_to_say_it_failed_starts_at_the_next() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let jar = pausing_at(&root, "socket-gone");
        let mut app = jar_app(&root, jar, crate::pane::jar::place::HOLD);
        let first = claudes_tab(&mut app, &root);
        let _ends = Ends(vec![first]);
        restarts_with_no_thread_to_say_so(&mut app, &root);
        assert!(!runs(first), "premise: the restart ended the program");
        assert_eq!(starts(&root), vec![first], "premise: nothing started");
        starts_no_more(&mut app, "no thread to say it failed");
        starts_one_copy(&mut app, &root, first);
        assert_eq!(resumes(&mut app).as_deref(), Some(CLAUDES));
    });
}

#[test]
fn a_restart_with_no_thread_to_say_it_failed_starts_in_the_next_spyc() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let jar = pausing_at(&root, "socket-gone");
        let mut app = jar_app(&root, jar, crate::pane::jar::place::HOLD);
        let first = claudes_tab(&mut app, &root);
        let _ends = Ends(vec![first]);
        restarts_with_no_thread_to_say_so(&mut app, &root);
        assert!(!runs(first), "premise: the restart ended the program");
        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        app.restore_session(&saved);
        eventually("the restored tab to start or refuse", || {
            started_or_settled(&mut app, &root, 1)
        });
        let shown = held_text(&mut app).replace('\n', "");
        let all = starts(&root);
        let _started = Ends(all.clone());
        assert_eq!(all.len(), 2, "{shown}");
        lands(&mut app);
        assert_eq!(resumes(&mut app).as_deref(), Some(CLAUDES));
        assert_eq!(
            saved.projects[0].tabs[0].program_state,
            SavedProgramState::Ended
        );
    });
}

/// A restart with each number of threads left for what the loop starts of it,
/// and none for what lands: one copy runs after the next `^a R`, never two.
#[test]
fn a_restart_short_of_threads_at_any_point_runs_one_copy() {
    for left in 0..6 {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, _) = marked_tab(&mut app, dir.path());
            with_threads(left, || app.restart_tab_now(0));
            if tabs(&mut app).active().starting() {
                eventually("the restart to land", || {
                    app.runtime.pane_starts.wait(Duration::from_millis(20))
                });
                with_no_threads(|| app.apply_pane_starts());
                starts_no_more(&mut app, &format!("{left} left"));
            }
            let before = starts(dir.path()).len();
            let shown = restart_shows(&mut app, dir.path(), before);
            let all = starts(dir.path());
            let _started = Ends(all.clone());
            let running: Vec<i32> = all.iter().copied().filter(|p| runs(*p)).collect();
            assert_eq!(running.len(), 1, "{left} left: {all:?}: {shown}");
            assert!(!running.contains(&first), "{left} left: {shown}");
        });
    }
}
