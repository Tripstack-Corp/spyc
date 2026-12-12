//! A new tab's jar that takes spyc's `hello` but never welcomes it (the
//! 3.0 review, C11): spyc waits for it while it runs, never on time alone
//! (#1473), and once it ends, the tab says its jar was lost, since it may
//! have started the program, never that nothing was started. The jar here is
//! a stand-in that only waits, and the test listens at the tab's socket for
//! it, taking connections and answering none.

use super::jar_start::{eventually, jar_app, land, script, short_dir, tabs};
use std::time::Duration;

/// C11: a jar that ends between a `hello` it took and its welcome isn't
/// reported as nothing started: the tab says the jar was lost.
#[test]
fn a_jar_that_ends_without_welcoming_spyc_is_said_lost_not_unstarted() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = script(
            dir.path(),
            "silent-jar",
            &format!(
                "echo $$ > '{began}'\nexec tail -f /dev/null\n",
                began = began.display()
            ),
        );
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        let socket = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        let mut pid = None;
        eventually("the jar began", || {
            pid = std::fs::read_to_string(&began)
                .ok()
                .and_then(|p| p.trim().parse::<i32>().ok());
            pid.is_some()
        });
        let listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (_hello, _) = listening.accept().unwrap();
        let jar = rustix::process::Pid::from_raw(pid.unwrap()).unwrap();
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
        land(&mut app);
        eventually("the tab is marked ended", || {
            app.drain_pane_output();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .ends_with(']')
        });
        let label = tabs(&mut app)
            .active_info()
            .label
            .as_given(crate::pane::tabs::AsGiven::ForTest)
            .to_owned();
        assert!(
            label.ends_with("[jar lost]"),
            "a jar that ended unwelcomed reads {label:?}"
        );
    });
}
