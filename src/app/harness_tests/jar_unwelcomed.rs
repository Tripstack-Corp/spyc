//! A new tab's jar that takes spyc's `hello` but never welcomes it within
//! the jar's hold (the 3.0 review, C11): spyc ends that jar, and any program
//! it had started with it, so the tab never says its program wasn't started.
//! The jar is made silent by stopping it (`SIGSTOP`) once it has bound its
//! socket; spyc's kill ends it.

use super::jar_start::{built_jar, jar_app, land, script, short_dir, tabs};
use super::*;
use std::time::Duration;

/// A `spyc-jar` that stops itself once its socket is bound: it takes a
/// connection and answers nothing.
fn silent_jar(dir: &std::path::Path) -> std::path::PathBuf {
    script(
        dir,
        "silent-jar",
        &format!(
            "( while [ -d '{dir}' ]; do for s in '{jars}'/*.sock; do [ -S \"$s\" ] && kill -STOP $ && exit 0; \
             done; sleep 0.02; done ) &\nexec '{jar}' \"$@\"\n",
            dir = dir.display(),
            jars = dir.join("spyc").join("jars").display(),
            jar = built_jar().display(),
        ),
    )
}

/// C11: a hold that runs out between a `hello` the jar took and its welcome
/// isn't reported as nothing started: spyc ended the jar, with whatever it
/// had started, and the tab says the jar was lost.
#[test]
#[ignore = "red until #1444 (C11): fix/jar-unwelcomed-1444"]
fn a_jar_that_never_welcomes_spyc_is_said_lost_not_unstarted() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), silent_jar(dir.path()), Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        land(&mut app);
        app.drain_pane_output();
        let label = tabs(&mut app).active_info().label.clone();
        assert!(
            label.ends_with("[jar lost]"),
            "a jar spyc ended unwelcomed reads {label:?}"
        );
    });
}
