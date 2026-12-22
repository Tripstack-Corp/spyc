//! The debounced autosave writes off the loop (#2101): a sync is as slow as
//! the disk, and no key waits for one. The saves still reach the file in the
//! order they were made.

use std::time::Duration;

use super::*;
use crate::fs::atomic::steps_of;

const ID: u64 = 991;

/// An app with a variable to save, in a state directory of its own.
fn with_something_to_save(body: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(std::fs::canonicalize(tmp.path()).unwrap());
        app.state.session_id = Some(ID);
        set(&mut app, "one");
        body(&mut app);
    });
}

fn set(app: &mut App, value: &str) {
    app.dispatch_command(&format!("setenv -p SPYC_AUTOSAVE_TEST={value}"));
}

/// The loop's autosave: the change seen, then its debounce run out, on
/// instants from the start of the app rather than the clock.
fn settle(app: &mut App, ctx: &mut RunCtx) {
    let at = app.view.started_at;
    app.settle_autosave(at, ctx);
    app.settle_autosave(at + Duration::from_secs(3), ctx);
}

#[test]
fn the_loop_waits_for_no_sync_of_an_autosave() {
    with_something_to_save(|app| {
        let on_the_loop = steps_of(|| settle(app, &mut RunCtx::for_test()));
        assert_eq!(on_the_loop, [], "the loop itself wrote the session");
    });
}
