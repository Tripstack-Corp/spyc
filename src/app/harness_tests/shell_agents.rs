//! Shell tabs and the agents launched inside them (#544): the env a shell's
//! agents inherit, the config a consented project gets up front, and what a
//! report to a shell tab does before the tab knows which agent runs.

use super::jar_start::short_dir;
use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// The id of the only tab.
fn tab_id(app: &App) -> String {
    app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
        .info
        .id
        .clone()
}

/// An agent typed into a shell inherits the shell's env, so the shell tab has
/// to carry the socket and its own id for that agent to reach spyc and name
/// the tab.
#[test]
fn a_shell_tab_carries_the_agent_env() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let got = dir.join("env.txt");
        // Written beside the file and renamed into place: `>` creates the file
        // before `printf` writes it, and the wait below reads it once it exists.
        let cmd = format!(
            "sh -c 'printf \"%s|%s\" \"$SPYC_PANE_ID\" \"$SPYC_MCP_SOCK\" > {tmp}; mv {tmp} {got}; exec tail -f /dev/null'",
            tmp = dir.join("env.tmp").display(),
            got = got.display()
        );
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in(&cmd, &dir));
        let mut patience =
            crate::patience::Patience::new("the wait in a_shell_tab_carries_the_agent_env");
        while !got.exists() {
            patience.tick(|| "the shell never ran".to_string());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let sock = crate::mcp::socket_path().unwrap();
        assert_eq!(
            std::fs::read_to_string(&got).unwrap(),
            format!("{}|{}", tab_id(&app), sock.display())
        );
    });
}

/// A report reaching a shell tab is kept for the diagnostics but moves no dot:
/// until the tab knows which agent runs, it is evidence, not a status.
#[test]
fn a_report_to_a_shell_tab_is_recorded_not_applied() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        let response = app.execute_mcp_command(McpCommand::ReportStatus {
            pane_id: Some(tab_id(&app)),
            pane: None,
            status: "working".into(),
            ttl_ms: None,
            note: None,
            session_id: Some("11111111-1111-4111-8111-111111111111".into()),
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        });
        match response {
            McpResponse::Ok { message } => assert!(
                message.contains("not applied: no agent is running in this tab"),
                "{message}"
            ),
            McpResponse::Error { message } => panic!("report refused: {message}"),
        }
        let info = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .unwrap()
            .active_info();
        assert!(info.reported.is_none());
        assert_eq!(info.activity, crate::pane::AgentActivity::Unknown);
        assert!(info.last_reported.is_some(), "kept for :why-status");
        assert!(info.live_session_id.is_none());
    });
}

/// Fake agents for a shell to launch: `<dir>/bin/<name>`, links to `bash`, so
/// each runs as a process whose argv[0] is the agent's name without being a
/// new executable for macOS to scan on first run. Not links to `sleep`: where
/// coreutils is one multicall binary (uutils, as on Ubuntu 26.04), it picks the
/// utility by argv[0], so a `sleep` reached as `claude` exits at once.
pub(super) fn fake_agents(dir: &std::path::Path) -> std::path::PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["claude", "agy"] {
        std::os::unix::fs::symlink("/bin/bash", bin.join(name)).unwrap();
    }
    bin
}

/// The line that runs the fake agent at `path` in a shell tab, in the
/// foreground until `^C` ends it (`test_programs::dots_until_interrupted`).
/// A fake that never drew was seen only when the look its line's echo
/// scheduled came after it started; untrapped, a `^C` is lost often on a
/// loaded machine.
pub(super) fn run_fake_agent(path: &std::path::Path) -> String {
    crate::test_programs::dots_until_interrupted(path)
}

/// Type `text` into the tab, then drain output and settle until `done` holds.
fn type_until(app: &mut App, text: &str, what: &str, done: impl Fn(&crate::pane::TabInfo) -> bool) {
    app.runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .unwrap()
        .tabs_mut()[0]
        .pane
        .send_bytes(text.as_bytes())
        .unwrap();
    let mut patience = crate::patience::Patience::new(format!("the tab to show {what}"));
    loop {
        app.drain_pane_output();
        app.settle_shell_agents(std::time::Instant::now(), &mut RunCtx::for_test());
        if done(&app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info) {
            return;
        }
        patience.tick(|| {
            let now = std::time::Instant::now();
            let entry = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0];
            let info = &entry.info;
            format!(
                "running={:?} alive={:?}\nshell={:?} fg={:?} members={:?}\ndue_in={:?} checked_ago={:?} output_ago={:?}\nscreen:\n{}",
                info.running,
                info.running.map(|r| crate::proc_group::alive(r.pid)),
                entry.pane.process_id(),
                entry.pane.foreground_pgrp(),
                entry.pane.foreground_pgrp().map(crate::proc_group::members),
                info.fg_check_due.map(|d| d.saturating_duration_since(now)),
                info.fg_checked_at.map(|d| now.duration_since(d)),
                info.last_output_at.map(|d| now.duration_since(d)),
                entry.pane.visible_lines().join("\n"),
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

fn kind_of(info: &crate::pane::TabInfo) -> crate::state::sessions::AgentKind {
    info.agent().kind()
}

/// The issue's acceptance path: a shell launches an agent and the tab follows
/// it; the agent exits and the tab is a shell again, with nothing of that
/// agent left; a different agent launched next is a new one.
#[test]
fn a_shell_tab_follows_the_agent_it_runs_and_returns_to_a_shell() {
    use crate::state::sessions::AgentKind;
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let bin = fake_agents(&dir);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        type_until(&mut app, "", "the shell", |info| {
            kind_of(info) == AgentKind::Other
        });

        let claude = run_fake_agent(&bin.join("claude"));
        type_until(&mut app, &claude, "claude", |info| {
            kind_of(info) == AgentKind::Claude
        });
        let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
        assert_eq!(
            info.launched_agent().kind(),
            AgentKind::Other,
            "it is still a shell tab"
        );
        let first = info.running.expect("running").pid;

        // Reports apply now that the tab knows what it runs, and the session
        // the hook names is pinned.
        let response = app.execute_mcp_command(McpCommand::ReportStatus {
            pane_id: Some(tab_id(&app)),
            pane: None,
            status: "working".into(),
            ttl_ms: None,
            note: None,
            session_id: Some("11111111-1111-4111-8111-111111111111".into()),
            claude_home: None,
            claude_credential: None,
            hook_event: None,
        });
        assert!(
            matches!(response, McpResponse::Ok { ref message } if !message.contains("not applied"))
        );
        let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
        assert!(info.reported.is_some());
        assert!(info.live_session_id.is_some());

        type_until(&mut app, "\x03", "claude exit", |info| {
            info.running.is_none()
        });
        let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
        assert_eq!(kind_of(info), AgentKind::Other);
        assert!(
            info.reported.is_none() && info.last_reported.is_none(),
            "stale status"
        );
        assert!(info.live_session_id.is_none(), "stale session binding");

        let agy = run_fake_agent(&bin.join("agy"));
        type_until(&mut app, &agy, "agy", |info| {
            kind_of(info) == AgentKind::Agy
        });
        let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
        assert_ne!(info.running.expect("running").pid, first, "a new process");
        type_until(&mut app, "\x03", "agy exit", |info| info.running.is_none());
    });
}

/// A fake codex started with `--no-daemon` in the shell tab of `app`, its
/// argv read empty by the next `unread` looks, and the first of them taken:
/// when the loop wakes after it.
fn codex_caught_mid_exec(
    app: &mut App,
    dir: &std::path::Path,
    unread: u32,
) -> Option<std::time::Instant> {
    let codex = dir.join("codex");
    std::os::unix::fs::symlink("/bin/bash", &codex).unwrap();
    assert!(app.open_landed_tab_in("sh", dir));
    let line = run_fake_agent(&codex).replace('\r', " --no-daemon\r");
    shell_tab(app).pane.send_bytes(line.as_bytes()).unwrap();
    crate::patience::until_seen(
        "codex in front of the shell",
        std::time::Duration::from_millis(20),
        || {
            let front = shell_tab(app).pane.foreground_pgrp();
            front.is_some_and(|group| {
                crate::proc_group::members(group)
                    .iter()
                    .any(|m| m.argv.last().is_some_and(|a| a == "--no-daemon"))
            })
        },
        String::new,
    );
    crate::proc_group::ARGV_UNREAD.set(unread);
    look_when_due(app)
}

fn shell_tab(app: &mut App) -> &mut crate::pane::tabs::TabEntry {
    let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
    &mut tabs.tabs_mut()[0]
}

/// Drain output until a look at the tab is due, and take that look at once:
/// when the loop wakes after it.
fn look_when_due(app: &mut App) -> Option<std::time::Instant> {
    let mut patience = crate::patience::Patience::new("a look at the tab to fall due");
    let due = loop {
        app.drain_pane_output();
        if let Some(due) = shell_tab(app).info.fg_check_due {
            break due;
        }
        patience.tick(|| "no look is due".to_string());
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let mut ctx = RunCtx::for_test();
    app.settle_shell_agents(due, &mut ctx);
    // That time is still to come: the next look falls due by the clock's.
    shell_tab(app).info.fg_checked_at = None;
    ctx.scheduler.next()
}

/// Two shell tabs, a fake claude in front of the first, and a look at that one
/// taken by a worker and landed, not yet applied. Then `meanwhile`, and what
/// it saw applied: whether that changed anything.
pub(super) fn looked_as(
    app: &mut App,
    dir: &std::path::Path,
    meanwhile: impl FnOnce(&mut App),
) -> bool {
    let (wake, _woken) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(wake);
    let claude = fake_agents(dir).join("claude");
    assert!(app.open_landed_tab_in("sh", dir));
    assert!(app.open_landed_tab_in("sh", dir));
    let line = run_fake_agent(&claude);
    shell_tab(app).pane.send_bytes(line.as_bytes()).unwrap();
    crate::patience::until_seen(
        "claude in front of the shell",
        std::time::Duration::from_millis(20),
        || {
            let front = shell_tab(app).pane.foreground_pgrp();
            front.is_some_and(|group| {
                super::super::shell_agents::identify(&crate::proc_group::members(group)).is_some()
            })
        },
        String::new,
    );
    let due = app.view.started_at;
    shell_tab(app).info.fg_check_due = Some(due);
    let mut ctx = RunCtx::for_test();
    assert!(!app.settle_shell_agents(due, &mut ctx), "it waits");
    app.runtime.shell_looks.wait();
    meanwhile(app);
    app.settle_shell_agents(due, &mut ctx)
}

fn with_a_folder(body: impl FnOnce(&mut App, &std::path::Path)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        body(&mut App::test_app_in_jars(dir.clone(), &tmp), &dir);
    });
}

fn agents_running(app: &App) -> Vec<Option<crate::state::sessions::AgentKind>> {
    let tabs = app.runtime.project().pane_tabs.as_ref().unwrap().tabs();
    tabs.iter()
        .map(|t| t.info.running.map(|r| r.kind))
        .collect()
}

#[test]
fn what_a_worker_saw_reaches_its_tab_wherever_it_moved() {
    use crate::state::sessions::AgentKind;
    with_a_folder(|app, dir| {
        assert!(looked_as(app, dir, |app| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.tabs_mut().swap(0, 1);
        }));
        assert_eq!(agents_running(app), [None, Some(AgentKind::Claude)]);
    });
}

/// The tab next to it has its place by then.
#[test]
fn an_agent_seen_in_a_tab_that_has_closed_changes_nothing() {
    with_a_folder(|app, dir| {
        let changed = looked_as(app, dir, |app| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.switch_to(0);
            app.close_active_tab_now();
        });
        assert_eq!(agents_running(app), [None]);
        assert!(!changed, "a frame for nothing");
    });
}

/// `^a R` gives the tab a new program, and a new id with it.
#[test]
fn an_agent_seen_in_a_tab_since_restarted_changes_nothing() {
    with_a_folder(|app, dir| {
        let changed = looked_as(app, dir, |app| {
            shell_tab(app).info.id = "another".into();
        });
        assert_eq!(agents_running(app), [None, None]);
        assert!(!changed, "a frame for nothing");
    });
}

/// A tab due while a batch is out waits for it without a deadline in the past,
/// which the loop would spin on, and is looked at next.
#[test]
fn a_tab_due_while_a_look_is_out_is_looked_at_after_it() {
    with_a_folder(|app, dir| {
        assert!(app.open_landed_tab_in("cat", dir));
        let (due, mut ctx) = (app.view.started_at, RunCtx::for_test());
        shell_tab(app).info.fg_check_due = Some(due);
        let land = app.runtime.shell_looks.hold();
        app.settle_shell_agents(due, &mut ctx);
        assert_eq!(looked(app).1, Some(due), "it waits");
        assert_eq!(ctx.scheduler.next(), None, "a deadline that has passed");
        land();
        app.settle_shell_agents(due, &mut ctx);
        assert_eq!(looked(app).1, None, "looked at");
        assert_eq!(shell_tab(app).info.fg_checked_at, Some(due));
    });
}

/// The shell tab's agent and when its next look is due.
fn looked(
    app: &App,
) -> (
    Option<crate::pane::RunningAgent>,
    Option<std::time::Instant>,
) {
    let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
    (info.running, info.fg_check_due)
}

/// A look that lands while codex is mid-`exec` reads its name and no argv: it
/// says nothing of codex, and the tab is looked at again though codex draws
/// nothing more, so `:why-status` never says it was started without
/// `--no-daemon` (#1733).
#[test]
fn an_agent_caught_mid_exec_is_looked_at_again() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        let wake = codex_caught_mid_exec(&mut app, &dir, 1);
        let (running, due) = looked(&app);
        assert_eq!(running, None, "decided from an argv it didn't read");
        assert!(due.is_some(), "no other look unless codex draws");
        assert_eq!(wake, due, "the loop doesn't wake for that look");
        look_when_due(&mut app);
        let codex = looked(&app).0.expect("codex, once its argv reads");
        assert_eq!(codex.kind, crate::state::sessions::AgentKind::Codex);
        assert!(!codex.on_shared_daemon, "it was started with --no-daemon");
        type_until(&mut app, "\x03", "exit", |info| info.running.is_none());
    });
}

/// An argv that never reads doesn't have spyc look for ever: after a few looks
/// the names decide, no further look is armed, and an argv read later still
/// corrects what they said (#1733).
#[test]
fn an_argv_that_never_reads_is_looked_at_a_few_times_only() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        codex_caught_mid_exec(&mut app, &dir, u32::MAX);
        let mut looks = 1;
        while let (None, Some(_)) = looked(&app) {
            looks += 1;
            assert!(looks < 20, "it looks for ever");
            look_when_due(&mut app);
        }
        let (codex, due) = looked(&app);
        assert!(looks > 1, "the names decided at once");
        assert!(codex.expect("codex, by its name").on_shared_daemon);
        assert_eq!(due, None, "a look armed with nothing to look for");
        crate::proc_group::ARGV_UNREAD.set(0);
        look_when_due(&mut app);
        let codex = looked(&app).0.expect("codex, still");
        assert!(!codex.on_shared_daemon, "its argv reads now");
        type_until(&mut app, "\x03", "exit", |info| info.running.is_none());
    });
}

/// Shell job control is the shell's: `^Z` stops the agent and the tab reads
/// as its shell, keeping the agent; `fg` brings it back.
#[test]
fn a_stopped_agent_leaves_the_tab_a_shell_until_it_is_brought_back() {
    use crate::state::sessions::AgentKind;
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let bin = fake_agents(&dir);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        let claude = run_fake_agent(&bin.join("claude"));
        type_until(&mut app, &claude, "claude", |info| {
            kind_of(info) == AgentKind::Claude
        });

        type_until(&mut app, "\x1a", "^Z", |info| {
            info.running.is_some_and(|r| r.backgrounded)
        });
        let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
        assert_eq!(
            kind_of(info),
            AgentKind::Other,
            "the tab reads as its shell"
        );
        assert!(!info.suspended, "keys still reach the shell");

        type_until(&mut app, "fg\r", "fg", |info| {
            info.running.is_some_and(|r| !r.backgrounded)
        });
        assert_eq!(
            kind_of(&app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info),
            AgentKind::Claude
        );
        type_until(&mut app, "\x03", "exit", |info| info.running.is_none());
    });
}

/// An agent can take the foreground long after its line's echo, the output
/// the tab's look was scheduled on, as `make && claude` starts it once the
/// build is done. That look finds the build, and the agent's own drawing is
/// what schedules the look that finds the agent.
#[test]
fn an_agent_started_late_in_its_line_is_seen_once_it_draws() {
    use crate::state::sessions::AgentKind;
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let bin = fake_agents(&dir);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        let late = format!("sleep 1 && {}", run_fake_agent(&bin.join("claude")));
        type_until(&mut app, &late, "claude", |info| {
            kind_of(info) == AgentKind::Claude
        });
        type_until(&mut app, "\x03", "exit", |info| info.running.is_none());
    });
}

/// Restore relaunches the tab's command, so a shell tab running an agent is
/// saved as its shell, with no conversation for restore to type into it.
#[test]
fn a_shell_tab_running_an_agent_is_saved_as_its_shell() {
    use crate::state::sessions::AgentKind;
    let tmp = short_dir();
    let state_root = tmp.path().join("state");
    crate::state::with_state_root(&state_root, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let bin = fake_agents(&dir);
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        let claude = run_fake_agent(&bin.join("claude"));
        type_until(&mut app, &claude, "claude", |info| {
            kind_of(info) == AgentKind::Claude
        });
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .tabs_mut()[0]
            .info
            .live_session_id = Some("11111111-1111-4111-8111-111111111111".into());

        app.save_session();
        let file = std::fs::read_dir(state_root.join("sessions"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|x| x == "json"))
            .expect("the session was saved");
        let saved = parsed(serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap());
        let saved = &saved.projects[0];
        assert_eq!(saved.tabs[0].command, "sh");
        assert_eq!(saved.tabs[0].agent_kind, AgentKind::Other);
        assert_eq!(saved.tabs[0].agent_session_id, None);
        type_until(&mut app, "\x03", "exit", |info| info.running.is_none());
    });
}

/// The wiring env a test pins: a throwaway home, so nothing reaches the
/// developer's own agent configuration.
pub(super) fn wiring_env(root: &std::path::Path) -> crate::wiring::Env {
    crate::wiring::Env {
        home: root.join("home"),
        claude_config_dir: None,
        codex_home: root.join("home/.codex"),
        codex_mcp: true,
        managed_mcp: Vec::new(),
        managed_settings: Vec::new(),
        claude_cli: None,
        spyc: "spyc".to_string(),
    }
}

/// A shell tab writes nothing into its project, and neither does an agent the
/// user has wired: agents are wired in their own user configuration.
#[test]
fn a_shell_tab_and_its_agents_write_nothing_into_the_project() {
    use crate::state::sessions::AgentKind;
    let tmp = short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        crate::wiring::with_env(wiring_env(&root), || {
            let dir = root.join("project");
            std::fs::create_dir_all(&dir).unwrap();
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            app.view.mcp_running = true;
            assert!(app.open_landed_tab_in("sh", &dir));
            assert_eq!(
                std::fs::read_dir(&dir).unwrap().count(),
                0,
                "the shell wrote nothing"
            );

            for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Agy] {
                crate::state::wiring_consent::set(kind, Some(true));
                app.offer_wiring(kind);
            }
            assert_eq!(
                std::fs::read_dir(&dir).unwrap().count(),
                0,
                "a wired agent wrote nothing"
            );
        });
    });
}

/// `:hooks on!` wires claude, then restarts its tab — but restarting a shell
/// running claude would restart the shell, so that tab is left alone.
#[test]
fn hooks_on_bang_leaves_a_shell_tab_running_claude_alone() {
    let tmp = short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        crate::wiring::with_env(wiring_env(&root), || {
            let dir = root.join("project");
            std::fs::create_dir_all(&dir).unwrap();
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            assert!(app.open_landed_tab_in("sh", &dir));
            let shell = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
                .pane
                .process_id();
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .tabs_mut()[0]
                .info
                .running = Some(crate::pane::RunningAgent {
                kind: crate::state::sessions::AgentKind::Claude,
                pid: 1,
                started_epoch_secs: 1,
                backgrounded: false,
                on_shared_daemon: false,
            });

            app.dispatch_command("hooks on!");
            assert!(app.apply_wiring_outcomes());

            let entry = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0];
            assert_eq!(entry.info.command, "sh");
            assert_eq!(entry.pane.process_id(), shell, "the shell was restarted");
            assert!(
                root.join("home/.claude/settings.json").exists(),
                "hooks installed in user scope"
            );
            assert!(!dir.join(".claude").exists(), "nothing in the project");
            // The status line keeps an install that partly failed.
            app.settle_events();
            let mut events = app.state.events.iter();
            assert!(
                events.any(|e| e.text.contains("its next turn picks the hooks up")),
                "{:?}",
                app.flash_text()
            );
        });
    });
}
