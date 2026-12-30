//! The debounced autosave when a save fails (#2100): what it says, when it
//! tries again, and that a handover that stays leaves nothing unsaved. Each
//! save here fails because a folder stands where the session's file goes.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::jar_start::short_dir;
use super::*;

const ID: u64 = 77;

/// A spyc with one tab, its session `ID`, and a loop that has nothing armed,
/// whose clock starts at `RunCtx::last_refresh`: before any time spyc reads.
fn with_a_tab(test: impl FnOnce(&mut App, &mut RunCtx)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(std::fs::canonicalize(tmp.path()).unwrap(), &tmp);
        app.state.session_id = Some(ID);
        open_a_tab(&mut app);
        test(&mut app, &mut RunCtx::for_test());
    });
}

/// Open a tab whose start isn't one to save at once (#2539), so its change
/// waits out the debounce as any other does.
fn open_a_tab(app: &mut App) {
    app.open_landed_tab("cat");
    app.runtime.autosave.start_landed = false;
    app.state.flash = None;
}

fn file() -> PathBuf {
    let dir = crate::state::sessions::sessions_dir().expect("the test's state directory");
    dir.join(format!("{ID}.json"))
}

/// Make every save of the session fail, whatever the state helper repairs.
fn block_saves() {
    let _ = std::fs::remove_file(file());
    std::fs::create_dir_all(file()).expect("put a folder where the session is saved");
}

fn let_saves_through() {
    std::fs::remove_dir(file()).expect("take the folder away");
}

/// The session as saved, if it is.
fn saved() -> Option<crate::state::sessions::Manifest> {
    let all = crate::state::sessions::load_manifests();
    all.into_iter().find(|m| m.id == ID)
}

/// The loop's next pass, at the moment its scheduler wakes it, nothing else
/// having happened, and the pass its autosave's landing wakes, at the same
/// moment.
fn wake(app: &mut App, ctx: &mut RunCtx) -> Instant {
    let at = ctx.scheduler.next().expect("nothing wakes the loop again");
    app.settle_autosave(at, ctx);
    app.finish_autosave();
    app.settle_autosave(at, ctx);
    at
}

/// Notes in the session's log that say `text`.
fn logged(app: &mut App, text: &str) -> usize {
    app.settle_events();
    app.state
        .events
        .iter()
        .filter(|e| e.text.contains(text))
        .count()
}

/// #2100: a save that fails is said, with its cause, and the loop wakes to
/// try again though nothing changes: the file is written once it can be. A
/// second failure says nothing new; the log says when a save works again.
#[test]
fn a_failed_autosave_is_said_once_and_tried_again_with_no_change() {
    with_a_tab(|app, ctx| {
        block_saves();
        app.settle_autosave(ctx.last_refresh, ctx);
        ctx.draw = crate::app::run::Draw::default();
        wake(app, ctx);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("Is a directory") && said.contains("tries again"),
            "a failed autosave wasn't said with its cause: {said:?}"
        );
        assert!(ctx.draw.is_dirty(), "the flash waits for another redraw");
        app.state.flash = None;
        ctx.draw = crate::app::run::Draw::default();
        wake(app, ctx);
        assert_eq!(app.flash_text(), None, "a second failure was said again");
        assert!(!ctx.draw.is_dirty(), "a silent retry drew a frame");
        let_saves_through();
        wake(app, ctx);
        let tabs = saved().map(|m| m.projects[0].tabs.len());
        assert_eq!(tabs, Some(1), "the session wasn't saved once it could be");
        assert_eq!(logged(app, "saved again"), 1, "the log ends at the failure");
        app.settle_autosave(ctx.last_refresh + Duration::from_secs(600), ctx);
        assert_eq!(ctx.scheduler.next(), None, "a saved session wakes the loop");
    });
}

/// #2100 with #2539: the save a landed start asks for goes at once, and when
/// it fails it is said and waits to be tried again, as any failed save does.
#[test]
fn a_landed_starts_save_that_fails_waits_to_be_tried_again() {
    with_a_tab(|app, ctx| {
        block_saves();
        app.runtime.autosave.start_landed = true;
        let landed = ctx.last_refresh;
        app.settle_autosave(landed, ctx);
        app.finish_autosave();
        app.settle_autosave(landed, ctx);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("tries again"), "unsaid: {said:?}");
        let next = ctx.scheduler.next().expect("nothing tries the save again");
        assert_eq!((next - landed).as_secs(), 2, "the wait before the next try");
        let_saves_through();
        wake(app, ctx);
        assert!(saved().is_some(), "the landed start is still unsaved");
    });
}

/// #2100: a full disk isn't met with a save every two seconds for as long as
/// it is full, and a session is never left more than a minute untried.
#[test]
fn a_save_that_keeps_failing_is_tried_ever_more_rarely_to_once_a_minute() {
    with_a_tab(|app, ctx| {
        block_saves();
        app.settle_autosave(ctx.last_refresh, ctx);
        let mut last = wake(app, ctx);
        let mut waits = Vec::new();
        for _ in 0..8 {
            let at = wake(app, ctx);
            waits.push((at - last).as_secs());
            last = at;
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60]);
    });
}

/// #2100: a try that is under way when the loop comes round, as each key brings
/// it, has the failure before it still in mind: when it fails too, a full disk
/// is neither said again nor met sooner.
#[test]
fn a_retry_that_fails_as_keys_are_typed_is_no_first_failure() {
    with_a_tab(|app, ctx| {
        block_saves();
        app.settle_autosave(ctx.last_refresh, ctx);
        wake(app, ctx);
        assert!(app.flash_text().is_some(), "premise: the failure is said");
        app.state.flash = None;
        let retry = ctx.scheduler.next().expect("a try again");
        app.settle_autosave(retry, ctx);
        assert_eq!(app.runtime.autosaves.awaited(), 1, "premise: under way");
        app.settle_autosave(retry, ctx);
        app.finish_autosave();
        app.settle_autosave(retry, ctx);
        assert_eq!(app.flash_text(), None, "the same failure was said again");
        let next = ctx.scheduler.next().expect("a try after that");
        assert_eq!((next - retry).as_secs(), 4, "the wait began anew");
    });
}

/// #2100: a save made in place, as a handover that stays makes one, that fails
/// is tried again after its wait, not when the change before it was due: that
/// one is what failed.
#[test]
fn a_save_in_place_that_fails_waits_to_be_tried_again() {
    with_a_tab(|app, ctx| {
        let changed = ctx.last_refresh;
        app.settle_autosave(changed, ctx);
        assert!(ctx.scheduler.next().is_some(), "premise: a save is due");
        block_saves();
        assert!(!app.autosave_now(), "premise: the save in place fails");
        let failed = changed + Duration::from_secs(1);
        app.settle_autosave(failed, ctx);
        let next = ctx.scheduler.next().expect("nothing tries the save again");
        assert_eq!((next - failed).as_secs(), 2, "the wait before the next try");
    });
}

/// #2100: a change is saved within the debounce, as with no failure behind
/// it, however long the wait for the next try had grown.
#[test]
fn a_change_while_saves_fail_is_tried_within_the_debounce() {
    with_a_tab(|app, ctx| {
        block_saves();
        app.settle_autosave(ctx.last_refresh, ctx);
        for _ in 0..6 {
            wake(app, ctx);
        }
        let failed = wake(app, ctx);
        let_saves_through();
        app.state.active_project_mut().pane.pane_height_pct = 33;
        let changed = failed + Duration::from_secs(5);
        app.settle_autosave(changed, ctx);
        let at = wake(app, ctx);
        assert_eq!(
            (at - changed).as_secs(),
            2,
            "the change waits for the retry"
        );
        assert_eq!(saved().map(|m| m.projects[0].pane_height_pct), Some(33));
    });
}

/// #2100: a failure behind it doesn't have an app with nothing left to
/// restore, and never saved, try for ever.
#[test]
fn a_failed_save_of_a_session_with_nothing_left_isnt_tried_for_ever() {
    with_a_tab(|app, ctx| {
        block_saves();
        app.settle_autosave(ctx.last_refresh, ctx);
        let failed = wake(app, ctx);
        app.runtime.project_mut().pane_tabs = None;
        app.settle_autosave(failed + Duration::from_secs(1), ctx);
        assert_eq!(ctx.scheduler.next(), None, "nothing to save wakes the loop");
        // A tab opened later is a session to save again: a failure is news.
        open_a_tab(app);
        app.settle_autosave(failed + Duration::from_secs(2), ctx);
        wake(app, ctx);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("Is a directory"), "unsaid: {said:?}");
    });
}

/// A change whose autosave came due while a `:detach`'s session jar started
/// is saved once that is over, though nothing changes after it: a save that
/// was held back is no save.
#[test]
fn a_change_held_back_by_a_detach_is_saved_once_it_stays() {
    with_a_tab(|app, ctx| {
        app.settle_autosave(ctx.last_refresh, ctx);
        wake(app, ctx);
        assert!(saved().is_some(), "premise: the session is saved");
        app.state.active_project_mut().pane.pane_height_pct = 33;
        app.settle_autosave(ctx.last_refresh, ctx);
        app.runtime.handover_state.moving = true;
        let held = wake(app, ctx);
        assert_ne!(
            saved().map(|m| m.projects[0].pane_height_pct),
            Some(33),
            "premise: the save was held back"
        );
        app.runtime.handover_state.moving = false;
        app.settle_autosave(held + Duration::from_millis(1), ctx);
        wake(app, ctx);
        assert_eq!(
            saved().map(|m| m.projects[0].pane_height_pct),
            Some(33),
            "the change is still unsaved"
        );
    });
}

/// #2100, `spyc/release`: a session kept because its answer wasn't written,
/// and which can't be saved as this spyc's again, says why, and is saved
/// again once it can be.
#[test]
fn a_kept_release_that_cant_be_saved_says_why_and_is_saved_later() {
    with_a_tab(|app, ctx| {
        app.settle_autosave(ctx.last_refresh, ctx);
        wake(app, ctx);
        app.settle_autosave(ctx.last_refresh, ctx);
        app.runtime.project_mut().pane_tabs = None;
        let (say, answer) = crate::mcp_cmd::ReleaseAnswer::new(None);
        let crate::mcp_cmd::McpResponse::Ok { .. } = app.release_session(answer) else {
            panic!("refused");
        };
        say.say(Err("its write failed: Broken pipe".into()));
        block_saves();
        assert!(!app.let_released_jars_go(), "spyc went on to quit");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("wasn't confirmed") && said.contains("Is a directory"),
            "the failed save's cause isn't said: {said:?}"
        );
        app.settle_autosave(ctx.last_refresh, ctx);
        assert_eq!(app.flash_text(), Some(said.as_str()), "said twice");
        let_saves_through();
        wake(app, ctx);
        assert_eq!(
            saved().map(|m| m.pid),
            Some(Some(std::process::id())),
            "the session isn't this spyc's again"
        );
    });
}

/// A project's list of hosts is worth a session with no tab open: it is saved
/// as it changes, and no prune takes the session for one with nothing in it.
#[test]
fn a_list_of_hosts_alone_is_saved() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(std::fs::canonicalize(tmp.path()).unwrap(), &tmp);
        app.state.session_id = Some(ID);
        let mut ctx = RunCtx::for_test();
        let first = ctx.last_refresh;
        app.settle_autosave(first, &mut ctx);
        assert_eq!(ctx.scheduler.next(), None, "premise: nothing to save");
        for hosts in [&["gpu"][..], &["gpu", "build"], &[]] {
            let hosts: Vec<String> = hosts.iter().map(|h| (*h).into()).collect();
            let project = app.state.active_project_mut();
            project.remote_hosts.clone_from(&hosts);
            app.settle_autosave(first, &mut ctx);
            wake(&mut app, &mut ctx);
            let saved = saved().expect("a session");
            assert_eq!(saved.projects[0].remote_hosts, hosts);
            let holds = saved.holds_more_than_tasks_and_a_directory();
            assert_eq!(holds, !hosts.is_empty(), "{hosts:?}");
        }
    });
}
