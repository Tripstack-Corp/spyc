//! `:pane-info` on a live tab (#2244): the command spyc started is the
//! tab's, the foreground is whatever runs in front of its terminal now, read
//! off the loop and filled in when it lands, for a tab with a jar and one
//! without.

use super::jar_start::{built_jar, jar_app, land, short_dir, shows, tabs};
use super::*;
use std::time::Duration;

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

/// The program the shell runs in front of itself.
const FRONT: &str = "tail -f /dev/null";

fn pager_text(app: &App) -> String {
    let view = app.view.project().pager.as_ref().expect("a pager");
    view.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ask `:pane-info` and return the view once a read has landed, asked again
/// while a loaded machine's jar answers too slowly to be heard.
fn asked(app: &mut App) -> String {
    let mut patience = crate::patience::Patience::new("a jar to answer pane-info");
    loop {
        let shown = asked_once(app);
        if !shown.contains("the jar didn't answer") {
            return shown;
        }
        patience.tick(|| shown.clone());
    }
}

/// Ask `:pane-info`, check what shows before the read lands, run the read
/// as the loop does and return the view once it has landed.
fn asked_once(app: &mut App) -> String {
    let fx = app.dispatch_command("pane-info");
    assert_eq!(fx.len(), 1, "one read asked: {fx:?}");
    let pending = pager_text(app);
    assert!(pending.contains("(reading)"), "{pending}");
    assert!(pending.contains("started:    sh"), "{pending}");
    super::process_cwd::run(app, fx);
    let mut patience = crate::patience::Patience::new("the pane-info read to land");
    while !app
        .runtime
        .project_mut()
        .pane_info
        .results
        .wait(Duration::from_millis(50))
    {
        patience.tick(|| "nothing landed".to_string());
    }
    assert!(
        app.apply_pane_info_reads(),
        "the pager in view was filled in"
    );
    pager_text(app)
}

/// Wait until `FRONT` runs in front of the jarless tab's terminal, the shell
/// having started it, and return its pid.
fn in_front_of_the_pty(app: &mut App, shell: u32) -> u32 {
    let mut patience = crate::patience::Patience::new("the program to run in front");
    loop {
        let front = tabs(app).active().foreground_pgrp().filter(|p| *p != shell);
        if let Some(pid) = front
            && spyc_jar::process::command_of(pid) == FRONT
        {
            return pid;
        }
        patience.tick(|| format!("in front: {front:?}"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait until the jar at `socket` says `FRONT` runs in front of its terminal.
fn in_front_of_the_jar(socket: &std::path::Path) {
    let mut patience = crate::patience::Patience::new("the jar to see the program in front");
    loop {
        let fields = crate::pane::jar::place::describe(socket).unwrap_or_default();
        let front = fields
            .iter()
            .find(|(k, _)| k == "foreground_command")
            .map(|(_, v)| v.clone());
        if front.as_deref() == Some(FRONT) {
            return;
        }
        patience.tick(|| format!("the jar says {front:?}"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The value after `prefix` on the view's line that starts with it.
fn after<'a>(shown: &'a str, prefix: &str) -> &'a str {
    shown
        .lines()
        .find_map(|l| l.trim_start().strip_prefix(prefix).map(str::trim))
        .unwrap_or_else(|| panic!("no {prefix:?} line in:\n{shown}"))
}

/// A shell tab running a long command: the shell is what spyc started, the
/// command is the foreground, in the shell's directory.
#[test]
fn a_shell_tabs_long_command_is_its_foreground_and_the_shell_what_started() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        assert!(app.open_pane_tab_in("sh", &dir));
        let shell = tabs(&mut app)
            .active()
            .process_id()
            .expect("the shell runs");
        tabs(&mut app)
            .active_mut()
            .send_bytes(format!("{FRONT}\n").as_bytes())
            .unwrap();
        let front = in_front_of_the_pty(&mut app, shell);
        let shown = asked(&mut app);
        assert_eq!(after(&shown, "command:"), FRONT, "{shown}");
        assert!(shown.contains("jar:        none"), "{shown}");
        assert!(
            after(&shown, "pid ").starts_with(&format!("{shell}, started ")),
            "the started pid is the shell's:\n{shown}"
        );
        assert_eq!(
            after(&shown, "foreground: pid "),
            front.to_string(),
            "{shown}"
        );
        assert_eq!(after(&shown, "cwd:"), dir.display().to_string(), "{shown}");
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}

/// The same for a tab in a jar, answered by the jar's describe: its socket,
/// its pid, and its word on the program in front.
#[test]
fn a_jarred_tabs_foreground_is_the_jars_word() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("sh", dir.path()));
        land(&mut app);
        let socket = tabs(&mut app)
            .active()
            .jar_socket()
            .expect("the tab is in a jar")
            .to_path_buf();
        tabs(&mut app)
            .active_mut()
            .send_bytes(format!("echo ready; {FRONT}\n").as_bytes())
            .unwrap();
        shows(&mut app, "ready");
        in_front_of_the_jar(&socket);
        let shown = asked(&mut app);
        assert_eq!(after(&shown, "command:"), FRONT, "{shown}");
        assert_eq!(
            after(&shown, "jar:"),
            socket.display().to_string(),
            "{shown}"
        );
        let jar_pid = shown
            .lines()
            .skip_while(|l| !l.starts_with("jar:"))
            .nth(1)
            .and_then(|l| l.trim().strip_prefix("pid "))
            .and_then(|p| p.parse::<u32>().ok());
        assert!(jar_pid.is_some(), "the jar's pid:\n{shown}");
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}
