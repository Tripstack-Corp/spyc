//! A jar that holds its lock and answers nothing (the 3.0 review, C3): its
//! tab reads `[not answering]` within a few of spyc's pings, not once some
//! buffer fills, and reads as live again once the jar answers, nothing typed.
//! The jar is stopped with `SIGSTOP` and continued by the test.

use super::jar_start::{built_jar, jar_app, land, short_dir, shows, tabs};
use super::*;
use std::time::Duration;

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

/// What the tab bar says of a tab whose jar doesn't answer.
const SILENT: &str = "not answering";

/// The tab bar's text, as the renderer lays it out.
fn bar(app: &mut App) -> String {
    super::super::mouse::tab_hit::tab_layout(tabs(app), false, 400)
        .into_iter()
        .map(|cell| cell.label_text)
        .collect()
}

/// Drain the panes until the tab bar says `SILENT` (`want`) or doesn't,
/// through [`crate::patience`]: the bug was 20 minutes of nothing, which its
/// hang guard tells from a few pings.
fn bar_says(app: &mut App, want: bool) {
    let mut patience = crate::patience::Patience::new(format!(
        "the tab bar to {} {SILENT:?}",
        if want { "say" } else { "stop saying" }
    ));
    loop {
        app.drain_pane_output();
        if bar(app).contains(SILENT) == want {
            return;
        }
        patience.tick(|| format!("it reads {:?}", bar(app)));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// C3: a jarred tab whose jar is stopped reads `[not answering]` within a
/// bound tied to spyc's pings (a few seconds; the review saw nothing for 20
/// minutes idle on macOS, 10 on Linux), and its jar continued, the tab is
/// live again with no key typed: its program's output shows.
#[test]
#[ignore = "red until #1428: fix/jar-silence-1428"]
fn a_stopped_jars_tab_reads_not_answering_and_live_again_once_it_answers() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let ticks =
            "sh -c 'printf ready; while :; do sleep 1; [ -e go ] && printf back && rm go; done'";
        assert!(app.open_pane_tab_in(ticks, dir.path()));
        land(&mut app);
        shows(&mut app, "ready");
        let socket = tabs(&mut app)
            .active()
            .jar_socket()
            .expect("a jarred tab")
            .to_path_buf();
        let fields = spyc_jar::client::describe(&socket).expect("the jar describes itself");
        let jar = fields
            .iter()
            .find(|(k, _)| k == "pid")
            .and_then(|(_, v)| v.parse().ok())
            .and_then(Pid::from_raw)
            .expect("the jar names its pid");
        kill_process(jar, Signal::STOP).unwrap();
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bar_says(&mut app, true);
        }));
        kill_process(jar, Signal::CONT).unwrap();
        if let Err(panic) = stopped {
            std::panic::resume_unwind(panic);
        }
        bar_says(&mut app, false);
        std::fs::write(dir.path().join("go"), "").unwrap();
        shows(&mut app, "back");
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}
