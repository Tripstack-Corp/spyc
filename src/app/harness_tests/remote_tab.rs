//! A remote tab through the App (#2182), on a real OpenSSH host
//! (`tests/common/ssh_host.rs`): `:remote connect`, `:tab @<host>`, what is
//! typed read back, the host's master ended and the tab taken back once spyc
//! has read `[reconnecting to <host>]` and connected again, and an agent
//! there answered by this spyc's MCP through the forward back. It skips,
//! saying why, where OpenSSH can't run; on CI's Linux jobs it fails instead.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::jar_start::{
    built_jar, end, eventually, jar_app, land, short_dir, shows, tabs, type_into,
};
use super::*;
use crate::fork_lock::Fork as _;
use crate::pane::jar::remote::ssh_tests::ssh_host::SshHost;
use crate::remote::{Alive, Failure, Sources, Ssh, Target, Via};

/// The host's name, as `[remote.hosts]` gives it; spyc's registry of hosts
/// is the process's, so no other test names it.
const HOST: &str = "far-app";

/// This build's binaries, for this machine's own target only.
fn this_build(target: Target) -> Result<Sources, Failure> {
    let own = Target::own().expect("premise: the tests run on a target spyc ships for");
    if target != own {
        return Err(Failure::NotCarried {
            target,
            looked: PathBuf::from("/nowhere"),
        });
    }
    let jar = built_jar();
    let out = std::process::Command::new(&jar)
        .arg("build-info")
        .fork_output()
        .expect("the test's spyc-jar says its build");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines().map(str::to_string);
    Ok(Sources {
        spyc: jar.with_file_name("spyc"),
        build: (
            lines.next().unwrap_or_default(),
            lines.next().unwrap_or_default(),
        ),
        jar,
    })
}

/// Answer the MCP work `rx` holds as the loop does, until `agent` ends;
/// what it gave back.
fn answered<T>(
    app: &mut App,
    rx: &std::sync::mpsc::Receiver<crate::mcp_cmd::McpRequest>,
    agent: std::thread::JoinHandle<T>,
) -> T {
    let mut patience = crate::patience::Patience::new("the far agent's MCP calls to be answered");
    while !agent.is_finished() {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(req) => app.route_mcp_request(req),
            Err(_) => patience.tick(|| "no answer yet".to_string()),
        }
    }
    agent.join().expect("the far agent")
}

#[test]
fn a_remote_tab_runs_on_its_host_is_taken_back_and_its_agent_reaches_spyc() {
    let Some(ssh) = SshHost::start() else {
        return;
    };
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let client = ssh.client();
        // The host's master ends with the test, after the App, however the
        // test ends: spyc's registry of hosts is the process's.
        let _master = std::mem::DropGuard::new((), |()| {
            if let Some(master) = crate::remote::ssh::hosts().current(HOST) {
                master.end();
            }
        });
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let config = &mut app.state.active_project_mut().config;
        config
            .remote
            .hosts
            .insert(HOST.into(), client.host.to_string());
        app.runtime.project_mut().remote_via = Some(Via {
            ssh: Ssh {
                program: client.program,
                args: client.args,
                env: client.env,
                control_dir: dir.path().join("ctl"),
                alive: Alive {
                    interval_secs: 1,
                    count: 2,
                },
            },
            sources: Arc::new(this_build),
        });
        // This spyc's MCP, served on its socket and answered by the App.
        let ctx = dir.path().join("context.json");
        crate::fork_lock::write_file(&ctx, b"{}").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let local = crate::mcp::socket_path().expect("a state directory");
        std::fs::create_dir_all(local.parent().expect("a directory")).unwrap();
        crate::mcp::test_support::serve(UnixListener::bind(&local).unwrap(), ctx, tx);

        let effects = app.dispatch_command(&format!("remote connect {HOST}"));
        let [Effect::RemoteConnect(op)] = effects.as_slice() else {
            panic!("{effects:?}");
        };
        app.spawn_remote_connect(op.clone());
        eventually("the connect to land", || app.apply_remote_outcomes());
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(flash.contains("ready"), "{flash}\n{}", ssh.said());
        // The jar's worker names this spyc's MCP socket from the state
        // directory, which a test pins for its own thread only: the way back
        // over this master is asked for here first, as the worker finds it.
        let master = crate::remote::ssh::hosts()
            .current(HOST)
            .expect("the host's master runs");
        assert!(crate::pane::jar::mcp_back::of_master(&master).is_some());

        // The far side is this machine: the test reads what the far program
        // wrote, and plays the agent there.
        let said = dir.path().join("said");
        let program = format!(
            "sh -c 'printf \"%s %s\\n\" \"$SPYC_MCP_SOCK\" \"$SPYC_PANE_ID\" > {}; exec cat'",
            said.display()
        );
        assert!(
            app.dispatch_command(&format!("tab @{HOST} {program}"))
                .is_empty(),
            "{:?}",
            app.flash_text()
        );
        land(&mut app);
        let jar = tabs(&mut app).active().remote_jar().cloned();
        let screen = tabs(&mut app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents);
        assert_eq!(
            jar.as_ref().map(|j| j.host.as_str()),
            Some(HOST),
            "the tab runs here: {:?}\n{screen}\n{}",
            app.flash_text(),
            ssh.said()
        );
        type_into(&mut app, b"before\r");
        shows(&mut app, "before");

        eventually("the far program named its MCP socket", || {
            std::fs::read_to_string(&said).is_ok_and(|s| s.ends_with('\n'))
        });
        let line = std::fs::read_to_string(&said).unwrap();
        let (far_sock, pane) = line
            .trim()
            .split_once(' ')
            .unwrap_or_else(|| panic!("a socket and a tab: {line:?}"));
        assert_ne!(
            Some(PathBuf::from(far_sock)),
            Some(local),
            "a local socket there"
        );
        let (far_sock, pane) = (far_sock.to_string(), pane.to_string());
        let agent = std::thread::spawn(move || {
            let stream = UnixStream::connect(&far_sock).expect("the forward back");
            let mut agent = crate::mcp::test_support::Conn::over(stream);
            agent.initialize(Some(&pane));
            agent.tool("get_spyc_context", serde_json::json!({}))
        });
        let context = answered(&mut app, &rx, agent);
        assert_eq!(context["pane"]["host"], HOST, "{context}");

        // The master ended: the tab's link goes with it, and the tab is taken
        // back through a new master, saying meanwhile that it is reconnecting.
        let first = master;
        first.end();
        eventually("the tab's link to end", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        assert_eq!(
            tabs(&mut app).active().reconnecting().as_deref(),
            Some(HOST),
            "the tab doesn't say it is reconnecting"
        );
        land(&mut app);
        let again = crate::remote::ssh::hosts().current(HOST);
        assert!(
            again.is_some_and(|m| !Arc::ptr_eq(&m, &first)),
            "taken back without a new master"
        );
        assert_eq!(
            tabs(&mut app).active().remote_jar().cloned(),
            jar,
            "another jar: {}",
            ssh.said()
        );
        type_into(&mut app, b"after\r");
        shows(&mut app, "after");
        end(&mut app);
    });
}
