//! spyc's tools reached from a host (#2182): the tab's program is told of a
//! socket there, which leads to the tab's own door here and goes with the tab,
//! its link and spyc. What a call through it may do is `far_agent`'s.

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Receiver;

use serde_json::{Value, json};

use super::super::far_agent::serving;
use super::stall::turn;
use super::*;
use crate::mcp::test_support::Conn;
use crate::mcp_cmd::McpRequest;
use crate::pane::tabs::AgentActivity;

/// [`Scene::app`], its remote tabs' agents having tools, and what they ask.
fn app_with_tools(scene: &Scene) -> (App, Receiver<McpRequest>) {
    let mut app = scene.app();
    let (tx, asked) = std::sync::mpsc::channel();
    app.runtime.mcp.far_tools = Some(tx);
    (app, asked)
}

/// Open a tab whose program notes the socket and the tab it was told of: both,
/// once it has.
fn told(scene: &Scene, app: &mut App, nth: usize) -> (PathBuf, String) {
    let noted = scene.dir.path().join(format!("told{nth}"));
    let command = format!(
        "echo \"${{SPYC_MCP_SOCK:-none}} ${{SPYC_PANE_ID:-none}}\" > {}; {}",
        noted.display(),
        scene.noting()
    );
    app.dispatch_command(&format!("tab @{} {command}", scene.name));
    land(app);
    scene.start(nth);
    let said = std::fs::read_to_string(noted).unwrap();
    let (socket, tab) = said.trim().split_once(' ').unwrap();
    (socket.into(), tab.into())
}

/// `tool`'s answer to the agent at the host's `socket`.
fn call(app: &mut App, asked: &Receiver<McpRequest>, socket: &Path, args: (&str, Value)) -> Value {
    let stream = UnixStream::connect(socket).expect("the socket on the host answers");
    let mut conn = Conn::over(stream);
    serving(app, asked, move || conn.tool(args.0, args.1))
}

fn mode(path: &Path) -> u32 {
    path.metadata().unwrap().permissions().mode() & 0o777
}

/// Each tab's program is told of a socket of its own, which answers for that
/// tab alone, no other user of the host can reach it, and it goes as the tab
/// closes; the directory goes with the connection.
#[test]
fn an_agent_on_a_host_reaches_its_own_tab_until_it_closes() {
    let Some(scene) = Scene::new("rt-tools") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let (first, first_tab) = told(scene, &mut app, 1);
        let (second, second_tab) = told(scene, &mut app, 2);
        let ids: Vec<_> = tabs(&mut app)
            .tabs()
            .iter()
            .map(|t| t.info.id.clone())
            .collect();
        assert_eq!(ids, [first_tab.clone(), second_tab.clone()]);
        assert_ne!(first, second, "two tabs share a socket");
        let dir = first.parent().unwrap();
        assert_eq!((mode(dir), mode(&first)), (0o700, 0o600));

        for (socket, tab) in [(&first, &first_tab), (&second, &second_tab)] {
            let said = call(&mut app, &asked, socket, ("get_spyc_context", json!({})));
            assert_eq!(said["pane"]["id"], tab.as_str(), "{said}");
            assert_eq!(said["pane"]["host"], "rt-tools", "{said}");
        }
        let report = json!({ "status": "blocked", "pane_id": first_tab });
        call(&mut app, &asked, &first, ("report_status", report));
        let dots = |app: &mut App| {
            let tabs = tabs(app).tabs().iter();
            tabs.map(|t| t.info.activity).collect::<Vec<_>>()
        };
        settle_dots(&mut app);
        assert_eq!(
            dots(&mut app),
            [AgentActivity::Blocked, AgentActivity::Unknown]
        );

        // The second is active, and closes.
        app.close_active_tab_now();
        app.see_closes_out("test");
        eventually("the closed tab's socket to go", || !second.exists());
        let said = call(&mut app, &asked, &first, ("get_spyc_context", json!({})));
        assert_eq!(said["pane"]["id"], first_tab.as_str(), "{said}");
        crate::remote::ssh::hosts().end(scene.name);
        eventually("the host's directory to go", || !dir.exists());
        scene.note_way(None, &[]);
        app.close_active_tab_now();
        app.see_closes_out("test");
        scene.all_ended();
    });
}

/// They need nothing of the `spyc` that follows a jar to its host (#2874): an agent
/// that starts before that is there has them from its start.
#[test]
fn an_agent_has_its_tools_before_spyc_is_there() {
    let Some(scene) = Scene::new("rt-tools-first") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let _held = scene.holding_spyc();
        let (socket, tab) = told(scene, &mut app, 1);
        let said = call(&mut app, &asked, &socket, ("get_spyc_context", json!({})));
        assert_eq!(said["pane"]["id"], tab.as_str(), "{said}");
        let hosts = crate::remote::ssh::hosts();
        assert!(
            hosts.spyc_follows_for_sure(scene.name),
            "premise: it isn't there"
        );
        scene.close(&mut app);
        app.run_teardown();
    });
}

/// A tab whose link drops comes back with its tools: the jar names the new
/// socket, which leads to the same tab, and the old one leads nowhere.
#[test]
fn an_agents_tools_come_back_with_its_link() {
    let Some(scene) = Scene::new("rt-tools-back") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let (socket, tab) = told(scene, &mut app, 1);
        let jar = PathBuf::from(
            tabs(&mut app)
                .active_info()
                .far
                .as_ref()
                .unwrap()
                .jar()
                .socket,
        );
        let named = || crate::pane::jar::owner_mcp_answered(&jar).ok().flatten();
        eventually("the jar to name the socket", || {
            named().as_ref() == Some(&socket)
        });
        crate::remote::ssh::hosts().end(scene.name);
        eventually("the tab to be back with its tools", || {
            turn(&mut app);
            tabs(&mut app).active().jarred() && named().is_some_and(|now| now != socket)
        });
        assert!(!socket.exists(), "the old socket stayed");
        let now = named().unwrap();
        let said = call(&mut app, &asked, &now, ("get_spyc_context", json!({})));
        assert_eq!(said["pane"]["id"], tab.as_str(), "{said}");
        call(
            &mut app,
            &asked,
            &now,
            ("report_status", json!({ "status": "done" })),
        );
        settle_dots(&mut app);
        assert_eq!(tabs(&mut app).active_info().activity, AgentActivity::Done);
        scene.close(&mut app);
        eventually("the socket to go with its tab", || !now.exists());
    });
}

/// `^a R` gives the tab's next program a socket of its own, and the last one's
/// is closed.
#[test]
fn a_restarted_tabs_agent_has_a_socket_of_its_own() {
    let Some(scene) = Scene::new("rt-tools-again") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let (first, tab) = told(scene, &mut app, 1);
        assert!(restart(&mut app));
        land(&mut app);
        scene.start(2);
        let said = std::fs::read_to_string(scene.dir.path().join("told1")).unwrap();
        let (second, again) = said.trim().split_once(' ').unwrap();
        assert_eq!(again, tab, "a restart keeps the tab's id");
        assert_ne!(Path::new(second), first);
        eventually("the first socket to go", || !first.exists());
        let said = call(
            &mut app,
            &asked,
            Path::new(second),
            ("get_spyc_context", json!({})),
        );
        assert_eq!(said["pane"]["id"], tab.as_str(), "{said}");
        scene.close(&mut app);
    });
}

/// A host that brings no socket back still runs the tab: its program is told
/// of none.
#[test]
fn a_tab_starts_without_tools_where_none_can_be_had() {
    let Some(scene) = Scene::new("rt-toolless") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, _asked) = app_with_tools(scene);
        let refuses = scene.dir.path().join("no-reverse-ssh");
        let body = format!(
            "#!/bin/sh\ncase \" $* \" in *\" -R \"*) echo refused >&2; exit 255;; esac\n\
             exec '{}' \"$@\"\n",
            scene.ssh.client().program.display()
        );
        crate::fork_lock::write_program(&refuses, body).unwrap();
        scene.note_way(Some(refuses), &[]);
        let (socket, tab) = told(scene, &mut app, 1);
        assert_eq!((socket, tab.as_str()), (PathBuf::from("none"), "none"));
        scene.close(&mut app);
    });
}

/// A start whose tools have failed doesn't try for them again: its jar waits
/// for its tab, and only so long.
#[test]
fn a_tab_starts_after_one_failure_of_its_tools() {
    let Some(scene) = Scene::new("rt-tools-once") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, _asked) = app_with_tools(scene);
        let (fails, tries) = (
            scene.dir.path().join("no-dir-ssh"),
            scene.dir.path().join("tries"),
        );
        let body = format!(
            "#!/bin/sh\ncase \" $* \" in *spyc-tools-ready*) echo tried >> '{}'; exit 1;; esac\n\
             exec '{}' \"$@\"\n",
            tries.display(),
            scene.ssh.client().program.display()
        );
        crate::fork_lock::write_program(&fails, body).unwrap();
        scene.note_way(Some(fails), &[]);
        let (socket, _) = told(scene, &mut app, 1);
        assert_eq!(socket, PathBuf::from("none"));
        assert!(tabs(&mut app).active().jarred());
        assert_eq!(std::fs::read_to_string(&tries).unwrap(), "tried\n");
        scene.close(&mut app);
    });
}

/// spyc's own hook and proxy, run by an agent on the host, reach the tab: the
/// hook's report moves its dot, and the proxy's tools are the tab's.
#[test]
fn the_hook_and_the_proxy_on_a_host_reach_the_tab() {
    let Some(scene) = Scene::new("rt-tools-real") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let dir = scene.dir.path();
        let (agent, answered) = (dir.join("agent"), dir.join("answered"));
        let done = dir.join("done");
        let ask = |id: u32, method: &str, params: Value| {
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
        };
        let initialize = ask(1, "initialize", json!({}));
        let context = json!({ "name": "get_spyc_context", "arguments": {} });
        let body = format!(
            "#!/bin/sh\n'{spyc}' --report-status blocked < /dev/null\n\
             {{ echo '{initialize}'; echo '{}'; {wait}; }} \\\n\
             | '{spyc}' --mcp > '{out}'\n{}\n",
            ask(2, "tools/call", context),
            scene.noting(),
            spyc = built_jar().with_file_name("spyc").display(),
            wait = crate::test_programs::held_until(&done),
            out = answered.display(),
        );
        crate::fork_lock::write_program(&agent, body).unwrap();
        app.dispatch_command(&format!("tab @rt-tools-real {}", agent.display()));
        land(&mut app);
        serving(&mut app, &asked, || {
            eventually("the proxy's answer", || {
                std::fs::read_to_string(&answered).is_ok_and(|said| said.contains("rt-tools-real"))
            });
            std::fs::write(&done, "").unwrap();
        });
        // The hook may have left before its door read what it sent.
        reports_blocked(&mut app, &asked);
        let id = tabs(&mut app).active_info().id.clone();
        let said = std::fs::read_to_string(&answered).unwrap();
        assert!(said.contains(&id), "another tab's context: {said}");
        settle_dots(&mut app);
        let dot = tabs(&mut app).active_info().activity;
        assert_eq!(dot, AgentActivity::Blocked);
        scene.start(1);
        scene.close(&mut app);
    });
}

/// An agent on a host is heard from its first word: its jar there answers
/// nothing until its hook has reported and its proxy has answered, and spyc
/// hasn't landed the tab. The hook still moves the dot, and the proxy's
/// answers are the tab's, not those of a proxy that found no spyc.
#[test]
fn an_agent_on_a_host_is_heard_before_its_jar_answers() {
    let Some(mut scene) = Scene::new("rt-first-word") else {
        return;
    };
    let points = scene.dir.path().join("points");
    std::fs::create_dir(&points).unwrap();
    let silent = points.join("describe-reads");
    let made = std::process::Command::new("mkfifo")
        .arg(&silent)
        .fork_status()
        .unwrap();
    assert!(made.success());
    let set = [
        ("SPYC_JAR_PAUSE", "describe-reads"),
        ("SPYC_JAR_PAUSE_DIR", points.to_str().unwrap()),
    ];
    scene.ssh = SshHost::start_far_env(&set).expect("a host, as before");
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let dir = scene.dir.path();
        let (agent, answered) = (dir.join("agent"), dir.join("answered"));
        let said_all = dir.join("said-all");
        let ask = |id: u32, method: &str, params: Value| {
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
        };
        let context = json!({ "name": "get_spyc_context", "arguments": {} });
        let body = format!(
            "#!/bin/sh\n'{spyc}' --report-status blocked < /dev/null\n\
             {{ echo '{}'; echo '{}'; }} | '{spyc}' --mcp > '{}'\n: > '{}'\n{}\n",
            ask(1, "initialize", json!({})),
            ask(2, "tools/call", context),
            answered.display(),
            said_all.display(),
            scene.noting(),
            spyc = built_jar().with_file_name("spyc").display(),
        );
        crate::fork_lock::write_program(&agent, body).unwrap();
        app.dispatch_command(&format!("tab @rt-first-word {}", agent.display()));
        serving(&mut app, &asked, || {
            eventually("the agent to have said all it has to", || said_all.exists());
        });
        // The hook may have left before its door read what it sent.
        reports_blocked(&mut app, &asked);
        drop(spyc_jar::pause::Gate::open(&silent).expect("the jar was asked"));
        land(&mut app);
        let id = tabs(&mut app).active_info().id.clone();
        settle_dots(&mut app);
        let dot = tabs(&mut app).active_info().activity;
        let said = std::fs::read_to_string(&answered).unwrap();
        scene.start(1);
        scene.close(&mut app);
        let of_the_tab = said.contains(&id) && said.contains("rt-first-word");
        assert_eq!((dot, of_the_tab), (AgentActivity::Blocked, true), "{said}");
    });
}

/// A program in one tab names another's, or runs beside a jar that isn't its
/// tab's: neither tab's dot moves. Its own report moves its own alone.
#[test]
fn a_report_from_a_host_moves_no_dot_but_its_own_tabs() {
    let Some(scene) = Scene::new("rt-own-dot") else {
        return;
    };
    scene.run(|scene| {
        let (mut app, asked) = app_with_tools(scene);
        let (_, other) = told(scene, &mut app, 1);
        let dir = scene.dir.path();
        let file = |name: &str| dir.join(name);
        let body = format!(
            "#!/bin/sh\n{told}\n\
             SPYC_PANE_ID={other} '{spyc}' --report-status blocked < /dev/null\n\
             SPYC_JAR_SOCKET='{gone}' '{spyc}' --report-status blocked < /dev/null\n\
             : > '{strays}'\n{seen}\n\
             '{spyc}' --report-status blocked < /dev/null\n: > '{own}'\n{noting}\n",
            told = crate::test_programs::held_until(&file("told-its-tab")),
            gone = file("0123456789abcdef.sock").display(),
            strays = file("strays").display(),
            seen = crate::test_programs::held_until(&file("seen")),
            own = file("own").display(),
            noting = scene.noting(),
            spyc = built_jar().with_file_name("spyc").display(),
        );
        crate::fork_lock::write_program(file("agent"), body).unwrap();
        app.dispatch_command(&format!("tab @rt-own-dot {}", file("agent").display()));
        land(&mut app);
        let (id, far) = {
            let info = tabs(&mut app).active_info();
            (info.id.clone(), info.far.clone().expect("a remote tab"))
        };
        app.settle_jar_info();
        eventually("the jar there to know its tab", || {
            let jar = PathBuf::from(far.jar().socket);
            super::super::jar_start::jar_says(&jar, "pane_id").as_ref() == Some(&id)
        });
        std::fs::write(file("told-its-tab"), "").unwrap();
        serving(&mut app, &asked, || {
            eventually("the stray reports", || file("strays").exists());
        });
        let dots = |app: &mut App| {
            settle_dots(app);
            let tabs = tabs(app).tabs().iter();
            tabs.map(|tab| tab.info.activity).collect::<Vec<_>>()
        };
        let none = AgentActivity::Unknown;
        assert_eq!(dots(&mut app), [none, none], "a stray report landed");
        std::fs::write(file("seen"), "").unwrap();
        serving(&mut app, &asked, || {
            eventually("its own report", || file("own").exists());
        });
        reports_blocked(&mut app, &asked);
        assert_eq!(dots(&mut app), [none, AgentActivity::Blocked]);
        scene.start(2);
        app.close_active_tab_now();
        app.see_closes_out("test");
        scene.close(&mut app);
    });
}

/// Serve what the doors still send until the active tab's dot says `blocked`.
fn reports_blocked(app: &mut App, asked: &Receiver<McpRequest>) {
    let mut ctx = RunCtx::for_test();
    eventually("the report to move the tab's dot", || {
        ctx.mcp_pending.extend(asked.try_iter());
        app.drain_mcp_pending(&mut ctx);
        settle_dots(app);
        tabs(app).active_info().activity == AgentActivity::Blocked
    });
}

/// Settle every tab's dot, as the loop does before each frame.
fn settle_dots(app: &mut App) {
    let now = app.view.started_at;
    app.settle_agent_activity(now, &mut RunCtx::for_test());
}
