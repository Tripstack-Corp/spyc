//! `:pane-info` on a live tab (#2244): the command spyc started is the
//! tab's, the foreground is whatever runs in front of its terminal now, read
//! off the loop and filled in when it lands, for a tab with a jar and one
//! without; and `get_pane_info`, the same facts over MCP for an agent.

use super::jar_start::{built_jar, jar_app, land, short_dir, shows, tabs};
use super::shell_agents::{fake_agents, run_fake_agent};
use super::transcript_mermaid::agent_tab;
use super::*;
use crate::mcp::test_support::Conn;
use serde_json::{Value, json};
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
    landed(app)
}

/// Ask once more, run the read and return the view it fills in.
fn filled_in(app: &mut App) -> String {
    let fx = app.dispatch_command("pane-info");
    super::process_cwd::run(app, fx);
    landed(app)
}

/// The view once the read under way has landed.
fn landed(app: &mut App) -> String {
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

/// The value after `prefix`, looked for from the line that starts with `from`.
fn after_line<'a>(shown: &'a str, from: &str, prefix: &str) -> &'a str {
    let at = shown.find(&format!("\n{from}"));
    let at = at.unwrap_or_else(|| panic!("no {from:?} line in:\n{shown}"));
    after(&shown[at..], prefix)
}

/// Claude Code's record of its process `pid` in `home`, as it started
/// `started` (epoch seconds), naming `version`.
fn claude_record(home: &std::path::Path, pid: u32, started: u64, version: &Value) {
    let sessions = home.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let record = json!({"pid": pid, "startedAt": started * 1000, "version": version});
    std::fs::write(sessions.join(format!("{pid}.json")), record.to_string()).unwrap();
}

/// A Claude tab shows the version in the record of the process that runs:
/// not of an earlier one that had its number, nor text that is no version.
#[test]
fn a_claude_tabs_version_is_its_own_records() {
    let hostile = format!("2.1.354\u{1b}[2J{}", "9".repeat(4000));
    for (ago, version, want) in [
        (0, json!("2.1.354"), "2.1.354"),
        (3600, json!("2.1.300"), "unknown"),
        (0, json!(hostile), "unknown"),
        (0, Value::Null, "unknown"),
    ] {
        let tmp = short_dir();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let dir = std::fs::canonicalize(tmp.path()).unwrap();
            let mut app = App::test_app(dir.clone());
            let home = dir.join("claude-home");
            agent_tab(&mut app, &dir, "claude").claude_home = Some(home.clone());
            let pid = tabs(&mut app).active().process_id().expect("it runs");
            let started = crate::proc_group::started_epoch_secs(pid).expect("its start");
            claude_record(&home, pid, started - ago, &version);
            let _ = app.dispatch_command("pane-info");
            let pending = pager_text(&app);
            assert_eq!(after_line(&pending, "started:", "version "), "(reading)");
            let shown = filled_in(&mut app);
            assert_eq!(after_line(&shown, "started:", "version "), want, "{shown}");
            assert_eq!(after(&shown, "version:"), want, "{shown}");
            assert!(!shown.contains("9999"), "{shown}");
        });
    }
}

/// An agy tab shows the version its status line gave since agy started, and
/// not what one gave before.
#[test]
fn an_agy_tabs_version_is_its_status_lines() {
    use crate::agent::{agy_statusline::AgyStatusline, claude_statusline::Statusline};
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        agent_tab(&mut app, &dir, "agy");
        let pid = tabs(&mut app).active().process_id().expect("it runs");
        let started = crate::proc_group::started_epoch_secs(pid).expect("its start");
        let started = jiff::Timestamp::from_second(started.try_into().unwrap()).unwrap();
        let line = Statusline {
            agy: Some(AgyStatusline {
                version: Some("1.5.14".into()),
                ..AgyStatusline::default()
            }),
            ..Statusline::default()
        };
        for (ago, want) in [(0, "1.5.14"), (3600, "unknown")] {
            let at = started - jiff::SignedDuration::from_secs(ago);
            let info = tabs(&mut app).active_info_mut();
            info.land_statusline(line.clone(), at);
            let shown = filled_in(&mut app);
            assert_eq!(after_line(&shown, "started:", "version "), want, "{shown}");
        }
    });
}

/// A tab on another host: its pid names some process here, whose record is
/// never read for it.
#[test]
fn an_agent_on_another_host_has_an_unknown_version() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        let home = dir.join("claude-home");
        let info = agent_tab(&mut app, &dir, "claude");
        info.claude_home = Some(home.clone());
        info.far = Some(crate::pane::jar::remote::FarTab::new("tab", "studio", None));
        let pid = tabs(&mut app).active().process_id().expect("it runs");
        let started = crate::proc_group::started_epoch_secs(pid).expect("its start");
        claude_record(&home, pid, started, &json!("2.1.354"));
        let _ = app.dispatch_command("pane-info");
        let shown = filled_in(&mut app);
        let version = after_line(&shown, "started:", "version ");
        assert_eq!(version, "unknown", "{shown}");
        assert!(!shown.contains("2.1.354"), "{shown}");
    });
}

/// A shell tab where the user started Claude: the version is the front
/// program's, and the shell has none. An agent is told the same.
#[test]
fn an_agent_in_a_shell_is_shown_with_its_version() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        let home = dir.join("claude-home");
        tabs(&mut app).active_info_mut().claude_home = Some(home.clone());
        let line = run_fake_agent(&fake_agents(&dir).join("claude"));
        let tab = tabs(&mut app).active_mut();
        tab.send_bytes(line.as_bytes()).unwrap();
        let mut patience = crate::patience::Patience::new("claude in front of the shell");
        let (pid, started) = loop {
            let front = tabs(&mut app).active().foreground_pgrp();
            let members = front.map_or_else(Vec::new, crate::proc_group::members);
            let claude = crate::app::shell_agents::identify(&members);
            if let Some((_, member)) = claude {
                break (member.pid, member.started_epoch_secs);
            }
            patience.tick(|| format!("in front: {members:?}"));
            std::thread::sleep(Duration::from_millis(20));
        };
        claude_record(&home, pid, started, &json!("2.1.354"));
        app.write_context();
        let id = tabs(&mut app).active_info().id.clone();
        let (error, told) = over_mcp(&mut app, move |c| {
            c.initialize(Some(&id));
            pane_info_call(c, json!({}))
        });
        assert!(!error, "{told}");
        assert_eq!(after(&told, "version:"), "2.1.354", "{told}");
        assert_eq!(after(&told, "spyc:"), crate::VERSION, "{told}");
        let started = told.split("\njar:").next().unwrap();
        assert!(
            !started.contains("version"),
            "the shell's has a line: {told}"
        );
        for tab in tabs(&mut app).tabs_mut() {
            tab.pane.shutdown_reporting(END, || {});
        }
    });
}

/// A shell tab running a long command: the shell is what spyc started, the
/// command is the foreground, in the shell's directory.
#[test]
fn a_shell_tabs_long_command_is_its_foreground_and_the_shell_what_started() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        app.open_tab_outside_a_jar("sh", &dir);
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
        let version = after_line(&shown, "jar:", "version ");
        assert_eq!(version, crate::VERSION, "this build's own jar:\n{shown}");
        tabs(&mut app).active_mut().shutdown_reporting(END, || {});
    });
}

/// Serve `client`'s MCP connection to `app` with the loop's own drain until
/// the client is done, and return what it returns.
fn over_mcp<T: Send>(app: &mut App, client: impl FnOnce(&mut Conn) -> T + Send) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut conn = Conn::open(app.view.project().context_path.clone(), tx);
    let mut ctx = RunCtx::for_test();
    std::thread::scope(|s| {
        let client = s.spawn(move || client(&mut conn));
        while !client.is_finished() {
            match rx.try_recv() {
                Ok(req) => {
                    ctx.mcp_pending.push(req);
                    app.drain_mcp_pending(&mut ctx);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        client.join().expect("the client finishes")
    })
}

/// `get_pane_info`'s answer to `args`: whether it is an error, and its text,
/// a list of tabs' lines read back one line to a line.
fn pane_info_call(conn: &mut Conn, args: Value) -> (bool, String) {
    let resp = conn.call(
        "tools/call",
        json!({"name": "get_pane_info", "arguments": args}),
    );
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{resp}"))
        .to_string();
    let error = resp["result"]["isError"].as_bool().unwrap_or(false);
    if error {
        return (true, text);
    }
    let tabs: Vec<Vec<String>> = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("a list of tabs' lines: {e}: {text}"));
    let lines: Vec<String> = tabs.into_iter().flatten().collect();
    (false, lines.join("\n"))
}

/// Two shell tabs, the first running `FRONT`, the second focused and idle;
/// each tab's id and shell pid, and `FRONT`'s pid.
struct TwoShells {
    ids: [String; 2],
    shells: [u32; 2],
    front: u32,
}

fn two_shells(app: &mut App, dir: &std::path::Path) -> TwoShells {
    assert!(app.open_landed_tab_in("sh", dir));
    let busy = tabs(app).active().process_id().expect("the shell runs");
    tabs(app)
        .active_mut()
        .send_bytes(format!("{FRONT}\n").as_bytes())
        .unwrap();
    let front = in_front_of_the_pty(app, busy);
    assert!(app.open_landed_tab_in("sh", dir));
    let idle = tabs(app).active().process_id().expect("the shell runs");
    let ids = {
        let all = tabs(app).tabs();
        [all[0].info.id.clone(), all[1].info.id.clone()]
    };
    assert_eq!(
        tabs(app).active_index(),
        1,
        "premise: the idle tab is focused"
    );
    app.write_context();
    TwoShells {
        ids,
        shells: [busy, idle],
        front,
    }
}

/// `get_pane_info` from an agent's tab, over MCP: with no argument it
/// describes the caller's own tab, not the focused one, its long command in
/// the foreground; `pane_id` describes another tab; `all` lists both.
#[test]
fn get_pane_info_tells_an_agent_what_its_own_and_another_tab_run() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        let shells = two_shells(&mut app, &dir);
        let (own, other) = (shells.ids[0].clone(), shells.ids[1].clone());
        let ask_other = other.clone();
        let (mine, theirs, all) = over_mcp(&mut app, move |c| {
            c.initialize(Some(&own));
            (
                pane_info_call(c, json!({})),
                pane_info_call(c, json!({"pane_id": ask_other})),
                pane_info_call(c, json!({"all": true})),
            )
        });
        for (error, text) in [&mine, &theirs, &all] {
            assert!(!error, "{text}");
        }
        let (_, mine) = mine;
        assert_eq!(after(&mine, "id:"), shells.ids[0], "{mine}");
        assert!(mine.contains("started:    sh"), "{mine}");
        assert_eq!(after(&mine, "command:"), FRONT, "{mine}");
        assert_eq!(
            after(&mine, "foreground: pid "),
            shells.front.to_string(),
            "{mine}"
        );
        assert_eq!(after(&mine, "cwd:"), dir.display().to_string(), "{mine}");
        let (_, theirs) = theirs;
        assert_eq!(after(&theirs, "id:"), other, "{theirs}");
        assert_eq!(
            after(&theirs, "foreground: pid "),
            shells.shells[1].to_string(),
            "the idle shell is its own foreground:\n{theirs}"
        );
        let (_, all) = all;
        let listed: Vec<&str> = all
            .lines()
            .filter_map(|l| l.strip_prefix("id:"))
            .map(str::trim)
            .collect();
        assert_eq!(
            listed,
            shells.ids.iter().map(String::as_str).collect::<Vec<_>>(),
            "{all}"
        );
        for tab in tabs(&mut app).tabs_mut() {
            tab.pane.shutdown_reporting(END, || {});
        }
    });
}

/// A connection with no tab of its own that names none is refused, and told
/// why: never answered for the tab the user has focused (#2190).
#[test]
fn get_pane_info_from_a_connection_with_no_tab_is_refused() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        two_shells(&mut app, &dir);
        let (error, text) = over_mcp(&mut app, |c| {
            c.initialize(None);
            pane_info_call(c, json!({}))
        });
        assert!(error, "refused: {text}");
        assert!(text.contains("no tab of its own"), "{text}");
        assert!(!text.contains("pane-info @"), "no tab's view: {text}");
        for tab in tabs(&mut app).tabs_mut() {
            tab.pane.shutdown_reporting(END, || {});
        }
    });
}
