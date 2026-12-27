//! #2076 through a jarred agent tab: a call the proxy gives up on, held by a
//! spyc stopped past its wait, ends that call alone, and the proxy still
//! follows the tab's jar when the tab moves. A null-id answer a killed spyc
//! owed is not owed by the spyc that takes its jar back.

use super::*;

/// The agent's `initialize` and its notice that it is done.
pub const INIT: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}";
pub const INITIALIZED: &str = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}";

/// A spyc with one jarred agent tab, its wiring question answered, its tab's
/// jar, and the environment its agent sees.
pub fn spyc_with_an_agent() -> (
    tempfile::NamedTempFile,
    Dirs,
    Leftovers,
    Spyc,
    PathBuf,
    Vec<(String, String)>,
) {
    let probe = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    let env_file = probe.path().to_path_buf();
    let dirs = dirs_with_agent(&format!(
        "env > {}; printf ready-mark; exec cat",
        env_file.display()
    ));
    let mut left = Leftovers(Vec::new());
    let first = Spyc::start(&dirs, &[]);
    left.0.push(first.pid());
    first.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    first.eventually("the tab's output shows", || first.shows("ready-mark"));
    first.eventually("the agent-wiring question", || {
        squeezed(&first.since_last_screen()).contains("[y]yes[n]no")
    });
    first.type_keys(b"n");
    left.0.push(noted(&dirs.pidfile)[0]);
    let tab_socket = tab_jar(&dirs);
    if let Some(jar) = described(&tab_socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    let agent_env: Vec<(String, String)> = std::fs::read_to_string(&env_file)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| matches!(*k, "SPYC_MCP_SOCK" | "SPYC_PANE_ID" | "SPYC_JAR_SOCKET"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(agent_env.len(), 3, "{agent_env:?}");
    (probe, dirs, left, first, tab_socket, agent_env)
}

pub fn signal(pid: i32, sig: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    rustix::process::kill_process(pid, sig).unwrap();
}

/// Stop spyc `pid`, the test's child, and wait until it has stopped. `kill`
/// returns once the stop is sent, and a thread of the spyc not yet stopped
/// still answers a line that reaches it. The kernel tells the parent of the
/// stop once every thread has stopped.
fn stop(pid: i32) {
    signal(pid, rustix::process::Signal::STOP);
    let child = rustix::process::Pid::from_raw(pid).unwrap();
    let options = rustix::process::WaitOptions::UNTRACED | rustix::process::WaitOptions::NOHANG;
    eventually("every thread of the spyc stops", || {
        rustix::process::waitpid(Some(child), options)
            .unwrap()
            .is_some_and(|(_, status)| status.stopped())
    });
}

/// `get_spyc_context` as request `id`: its reply, which must answer `id`.
pub fn asked(proxy: &mut Proxy, id: u32) -> serde_json::Value {
    proxy.send(&format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"get_spyc_context\",\"arguments\":{{}}}}}}"
    ));
    let reply = proxy
        .reply()
        .unwrap_or_else(|| panic!("the proxy ended without a reply to {id}"));
    assert_eq!(
        reply["id"], id,
        "the reply to call {id} answers another: {reply}"
    );
    reply
}

pub fn context_of(reply: &serde_json::Value) -> Option<serde_json::Value> {
    reply["result"]["content"][0]["text"]
        .as_str()
        .and_then(|t| serde_json::from_str(t).ok())
}

/// `:detach tab 1` in `first`: the pid of the session's spyc, once it owns
/// the tab's jar.
pub fn detach_tab(first: &Spyc, dirs: &Dirs, tab_socket: &Path, left: &mut Leftovers) -> i64 {
    detaches_tab(b":detach tab 1\r", first, dirs, tab_socket, left)
}

/// [`detach_tab`] of the tab the user is on.
pub fn detach_active_tab(
    first: &Spyc,
    dirs: &Dirs,
    tab_socket: &Path,
    left: &mut Leftovers,
) -> i64 {
    detaches_tab(b":detach tab\r", first, dirs, tab_socket, left)
}

fn detaches_tab(
    keys: &[u8],
    first: &Spyc,
    dirs: &Dirs,
    tab_socket: &Path,
    left: &mut Leftovers,
) -> i64 {
    first.type_keys(keys);
    let mut session = None;
    first.eventually("a session jar", || {
        session = session_jar(dirs);
        session.is_some()
    });
    let (_, socket) = session.unwrap();
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    let mut moved = None;
    first.eventually("the session's spyc runs", || {
        moved = described(&socket, "program_pid").filter(|p| p != "0");
        moved.is_some()
    });
    let moved = moved.unwrap();
    left.0.push(moved.parse().unwrap());
    first.eventually("the session's spyc owns the tab's jar", || {
        described(tab_socket, "owner_pid").as_deref() == Some(moved.as_str())
    });
    moved.parse().unwrap()
}

/// `spyc -r`, once it has the tab's jar at `socket` back.
pub fn take_back(dirs: &Dirs, socket: &Path, left: &mut Leftovers) -> Spyc {
    let next = Spyc::start(dirs, &["-r"]);
    left.0.push(next.pid());
    eventually("the restore picker", || next.shows("Enter restore"));
    // Enter restores the newest session. A startup probe still waiting on its
    // answer may take a key typed meanwhile, so Enter goes again every 40th
    // look until the new spyc owns the jar.
    let mut looks = 0_u32;
    eventually("the new spyc owns the jar", || {
        if looks.is_multiple_of(40) {
            next.type_keys(b"\r");
        }
        looks += 1;
        described(socket, "owner_pid") == Some(next.pid().to_string())
    });
    next
}

/// #2076: a call held past the proxy's 20 s wait by a stopped spyc
/// (`SIGSTOP`, as `^z` of its shell), then the spyc resumed and the tab
/// moved by `:detach tab`. The held call reads as not answered in its wait,
/// its late answer is dropped, the same connection answers the next call, and
/// after the move the agent's calls reach the session's spyc, which knows
/// the agent's pane. No message for the held call reaches the agent again.
#[test]
fn a_call_held_by_a_stopped_spyc_leaves_the_connection_and_its_follow() {
    let (_probe, dirs, mut left, first, tab_socket, agent_env) = spyc_with_an_agent();
    let mut proxy = Proxy::start(&dirs, &agent_env);
    proxy.send(INIT);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    assert_eq!(proxy.answering_spyc(2), Ok(i64::from(first.pid())));

    stop(first.pid());
    let held = asked(&mut proxy, 3);
    signal(first.pid(), rustix::process::Signal::CONT);
    assert!(
        held["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("did not respond to this call within its wait")),
        "premise: the proxy gave up on the held call: {held}"
    );
    let log = dirs.state.join("spyc/mcp.log");
    first.eventually(
        "the held call's late answer reaches the proxy and is dropped",
        || {
            std::fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("dropped a reply to a request it isn't waiting on")
        },
    );
    let first_pid = first.pid().to_string();
    first.eventually("the resumed spyc owns the tab's jar", || {
        described(&tab_socket, "owner_pid").as_deref() == Some(first_pid.as_str())
    });
    let again = asked(&mut proxy, 4);
    assert_eq!(
        context_of(&again).and_then(|c| c["pid"].as_i64()),
        Some(i64::from(first.pid())),
        "the call after the wait ran out: {again}"
    );

    let moved = detach_tab(&first, &dirs, &tab_socket, &mut left);
    let lost = asked(&mut proxy, 5);
    let reached = asked(&mut proxy, 6);
    let context = context_of(&reached);
    assert_eq!(
        context.as_ref().and_then(|c| c["pid"].as_i64()),
        Some(moved),
        "the call after the move: {lost} then {reached}"
    );
    assert!(
        context.as_ref().is_some_and(|c| !c["pane"].is_null()),
        "the session's spyc doesn't know the agent's pane: {reached}"
    );
    assert!(
        proxy.replies.try_recv().is_err(),
        "a message no call asked for reached the agent"
    );
}

/// #2076: a line that isn't JSON, held past its wait by a stopped spyc, owes
/// a null-id answer on that spyc's connection alone. The spyc is then killed
/// with nothing answered and `spyc -r` takes the tab's jar back: the next
/// bad line gets the new spyc's parse error, not a timeout, the call after it
/// reaches the new spyc, and no message no call asked for reaches the agent.
#[test]
fn a_null_id_answer_a_killed_spyc_owed_is_not_owed_by_the_spyc_that_takes_its_jar() {
    let probe = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    let env_file = probe.path().to_path_buf();
    let dirs = dirs_running(&format!(
        "env > {}; printf ready-mark; exec cat",
        env_file.display()
    ));
    let mut left = Leftovers(Vec::new());
    let first = Spyc::start(&dirs, &[]);
    left.0.push(first.pid());
    first.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    eventually("the tab's output shows", || first.shows("ready-mark"));
    left.0.push(noted(&dirs.pidfile)[0]);
    let agent_env: Vec<(String, String)> = std::fs::read_to_string(&env_file)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| matches!(*k, "SPYC_MCP_SOCK" | "SPYC_PANE_ID" | "SPYC_JAR_SOCKET"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(agent_env.len(), 3, "{agent_env:?}");
    let mut socket = None;
    eventually("the session records the tab's jar", || {
        socket = saved_jar_socket(&dirs.state);
        socket.is_some()
    });
    let socket = socket.unwrap();
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }

    let mut proxy = Proxy::start(&dirs, &agent_env);
    proxy.send(INIT);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    assert_eq!(proxy.answering_spyc(2), Ok(i64::from(first.pid())));

    let first_pid = first.pid();
    stop(first_pid);
    proxy.send("this line is not JSON");
    let held = proxy.reply().expect("the proxy answers the held line");
    assert!(
        held["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("did not respond to this call within its wait")),
        "premise: the proxy gave up on the held line: {held}"
    );
    first.crash();
    let second = take_back(&dirs, &socket, &mut left);
    assert_ne!(first_pid, second.pid());

    proxy.send("another line that is not JSON");
    let next = proxy.reply().expect("the proxy answers the next bad line");
    assert_eq!(
        (&next["id"], &next["error"]["code"]),
        (&serde_json::Value::Null, &serde_json::json!(-32700)),
        "the next bad line didn't get the new spyc's parse error: {next}"
    );
    assert_eq!(
        proxy.answering_spyc(3),
        Ok(i64::from(second.pid())),
        "the call after reaches the spyc that took the jar back"
    );
    assert!(
        proxy.replies.try_recv().is_err(),
        "a message no call asked for reached the agent"
    );
}
