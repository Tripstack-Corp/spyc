//! A new tab's jar that takes spyc's `hello` but never welcomes it within
//! the jar's hold (the 3.0 review, C11): spyc ends that jar, and any program
//! it had started with it, so the tab never says its program wasn't started.
//! The jar here is a stand-in that only sleeps, and the test listens at the
//! tab's socket for it, taking connections and answering none.

use super::jar_start::{eventually, jar_app, land, script, short_dir, tabs};
use std::time::Duration;

/// C11: a hold that runs out between a `hello` the jar took and its welcome
/// isn't reported as nothing started: spyc ended the jar, with whatever it
/// had started, and the tab says the jar was lost.
#[test]
#[ignore = "red until #1444 (C11): fix/jar-unwelcomed-1444"]
fn a_jar_that_never_welcomes_spyc_is_said_lost_not_unstarted() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = script(
            dir.path(),
            "silent-jar",
            &format!(": > '{}'\nexec tail -f /dev/null\n", began.display()),
        );
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        let socket = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        eventually("the jar began", || began.exists());
        let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        land(&mut app);
        eventually("the tab is marked ended", || {
            app.drain_pane_output();
            tabs(&mut app).active_info().label.ends_with(']')
        });
        let label = tabs(&mut app).active_info().label.clone();
        assert!(
            label.ends_with("[jar lost]"),
            "a jar spyc ended unwelcomed reads {label:?}"
        );
    });
}
