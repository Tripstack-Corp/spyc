#![cfg(unix)]
//! `spyc --mcp` as a stdio proxy: which spyc it reaches, and the pane it names
//! in `initialize`.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

#[path = "../src/patience.rs"]
mod patience;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::Fork;

const SHARED_DAEMON: &[&str] = &["codex", "app-server", "--managed-daemon"];

/// Run `spyc --mcp` in `cwd` under a parent whose argv is `parent_args`, as
/// codex's shared daemon runs a session's MCP server under itself.
fn spawn_mcp(parent_args: &[&str], cwd: &Path, state_home: &Path) -> Command {
    let mut script = vec!["-c", "\"$0\" --mcp; :", env!("CARGO_BIN_EXE_spyc")];
    script.extend_from_slice(parent_args);
    let mut command = Command::new(crate::fork_lock::tool("sh"));
    command
        .args(&script)
        .current_dir(cwd)
        .env("XDG_STATE_HOME", state_home)
        .env("HOME", state_home)
        .env_remove("SPYC_MCP_SOCK")
        .env_remove("SPYC_PANE_ID")
        .env_remove("SPYC_JAR_SOCKET")
        .env_remove("SPYC_CONTEXT")
        .env_remove("SPYC_MCP_DEBUG")
        .stdin(Stdio::piped());
    command
}

fn reap(mut parent: Child) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while parent.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = parent.kill();
    let _ = parent.wait();
}

/// The spyc a proxy connected to.
#[derive(Debug, PartialEq, Eq)]
enum Reached {
    /// The one its inherited `SPYC_MCP_SOCK` names.
    Inherited,
    /// The one rooted at its cwd, found by discovery.
    Discovered,
}

/// Run `spyc --mcp` under a parent whose argv is `parent_args`, inheriting
/// `SPYC_MCP_SOCK` and `SPYC_PANE_ID=tab-1` from one live spyc while another
/// is rooted at its cwd; send it an `initialize` and return the spyc it
/// reached and what it forwarded there.
fn forwarded_initialize(parent_args: &[&str]) -> (Reached, Value) {
    forwarded_initialize_from(parent_args, "")
}

/// [`forwarded_initialize`], run in `below`, a folder of the project's that a
/// gone spyc's record names, when it isn't empty.
fn forwarded_initialize_from(parent_args: &[&str], below: &str) -> (Reached, Value) {
    // Each directory 0700, as spyc makes its own: `spyc --mcp` reaches no
    // socket in a directory open to others.
    let temp = tempfile::Builder::new()
        .prefix("spyc-proxy-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let inherited_socket = temp.path().join("inherited.sock");
    let inherited = UnixListener::bind(&inherited_socket).unwrap();
    // A spyc rooted at the project, registered as `record_root` registers
    // one: a socket and a root sidecar in the state dir, under a live pid.
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let state = temp.path().join("state/spyc");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .unwrap();
    let pid = std::process::id();
    std::fs::write(
        state.join(format!("mcp-{pid}.root")),
        project.to_str().unwrap(),
    )
    .unwrap();
    let discovered = UnixListener::bind(state.join(format!("mcp-{pid}.sock"))).unwrap();
    let cwd = project.join(below);
    if !below.is_empty() {
        std::fs::create_dir(&cwd).unwrap();
        // Above any pid a system gives.
        std::fs::write(state.join("mcp-999999973.root"), cwd.to_str().unwrap()).unwrap();
    }
    inherited.set_nonblocking(true).unwrap();
    discovered.set_nonblocking(true).unwrap();

    let mut parent = spawn_mcp(parent_args, &cwd, &temp.path().join("state"))
        .env("SPYC_MCP_SOCK", &inherited_socket)
        .env("SPYC_PANE_ID", "tab-1")
        .stdout(Stdio::null())
        .fork_spawn()
        .unwrap();
    let mut stdin = parent.stdin.take().unwrap();
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
        .unwrap();
    let mut patience = patience::Patience::new("the proxy to reach a spyc");
    let (reached, stream): (Reached, UnixStream) = loop {
        if let Ok((stream, _)) = inherited.accept() {
            break (Reached::Inherited, stream);
        }
        if let Ok((stream, _)) = discovered.accept() {
            break (Reached::Discovered, stream);
        }
        patience.tick(|| "the proxy reached no spyc".to_string());
        std::thread::sleep(Duration::from_millis(10));
    };
    // macOS hands an accepted socket its listener's non-blocking flag.
    stream.set_nonblocking(false).unwrap();
    // Only the hang guard bounds the read: a slow proxy is waited for (#1594).
    stream.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
    let mut reader = BufReader::new(stream);
    let mut length = None;
    loop {
        let mut header = String::new();
        assert!(reader.read_line(&mut header).unwrap() > 0, "proxy closed");
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.strip_prefix("Content-Length:") {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.unwrap()];
    reader.read_exact(&mut body).unwrap();
    drop(stdin);
    drop(reader);
    reap(parent);
    (reached, serde_json::from_slice(&body).unwrap())
}

/// The proxy reaches the spyc that launched its agent and names its pane, so
/// the connection binds to its tab.
#[test]
fn the_proxy_reaches_its_spyc_and_names_its_pane() {
    let (reached, initialize) = forwarded_initialize(&["agent"]);
    assert_eq!(reached, Reached::Inherited);
    assert_eq!(
        initialize["params"]["_meta"]["spyc/paneId"], "tab-1",
        "{initialize}"
    );
}

/// Under codex's shared daemon the inherited socket and pane are those of
/// whichever tab started the daemon, which can belong to another spyc. The
/// daemon starts a session's MCP server in that session's cwd, so the proxy
/// finds its spyc there and names no pane.
#[test]
fn under_codex_shared_daemon_the_proxy_reaches_the_spyc_rooted_at_its_cwd() {
    let (reached, initialize) = forwarded_initialize(SHARED_DAEMON);
    assert_eq!(reached, Reached::Discovered);
    assert!(
        initialize["params"]["_meta"]["spyc/paneId"].is_null(),
        "{initialize}"
    );
}

/// #2066: an agent of no pane finds the spyc of the folder above when the one
/// of its own folder has gone.
#[test]
fn under_codex_shared_daemon_a_gone_spyc_hides_none_rooted_above() {
    let (reached, _) = forwarded_initialize_from(SHARED_DAEMON, "sub");
    assert_eq!(reached, Reached::Discovered);
}

/// What `get_spyc_context` answers when no spyc is reachable, from a
/// `spyc --mcp` that inherited `SPYC_CONTEXT`. `launched` gives it the pane env
/// of an agent spyc launched, whose spyc has since gone.
fn context_with_no_spyc_reachable(parent_args: &[&str], launched: bool) -> String {
    let temp = tempfile::Builder::new()
        .prefix("spyc-direct-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let context = temp.path().join("starter-context.json");
    std::fs::write(&context, r#"{"cwd":"/starter/project","picks":[]}"#).unwrap();
    let mut command = spawn_mcp(parent_args, temp.path(), &temp.path().join("state"));
    command.env("SPYC_CONTEXT", &context);
    if launched {
        command
            .env("SPYC_MCP_SOCK", temp.path().join("gone.sock"))
            .env("SPYC_PANE_ID", "tab-1");
    }
    let mut parent = command.stdout(Stdio::piped()).fork_spawn().unwrap();
    let mut stdin = parent.stdin.take().unwrap();
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"get_spyc_context\",\"arguments\":{}}}\n",
        )
        .unwrap();
    drop(stdin);
    let mut out = String::new();
    parent
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    reap(parent);
    out
}

/// An agent spyc launched keeps read-only tools after its spyc has gone, served
/// from the context file its pane named. A session on codex's shared daemon
/// may not be one spyc launched, and with no spyc rooted at it gets no tools.
#[test]
fn a_launched_agent_outliving_its_spyc_keeps_read_only_tools() {
    let answer = context_with_no_spyc_reachable(&["agent"], true);
    assert!(answer.contains("/starter/project"), "{answer}");

    let answer = context_with_no_spyc_reachable(SHARED_DAEMON, true);
    let reply: Value = serde_json::from_str(answer.trim()).unwrap();
    assert_eq!(reply["id"], 1, "{answer}");
    assert!(reply["error"].is_object(), "{answer}");
    assert!(!answer.contains("/starter/project"), "{answer}");
}

/// An agent spyc didn't launch gets a server with nothing in it, even inside
/// the tree a running spyc is rooted at: no tools to call and no instructions
/// steering it toward them. Wired into an agent's user configuration, spyc's
/// entry starts in every session of that agent, and a spyc rooted at `$HOME`
/// would otherwise answer every one of them.
#[test]
fn an_agent_spyc_did_not_launch_gets_no_tools() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-outside-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let state = temp.path().join("state/spyc");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .unwrap();
    let pid = std::process::id();
    std::fs::write(
        state.join(format!("mcp-{pid}.root")),
        project.to_str().unwrap(),
    )
    .unwrap();
    let running = UnixListener::bind(state.join(format!("mcp-{pid}.sock"))).unwrap();
    running.set_nonblocking(true).unwrap();

    let mut parent = spawn_mcp(&["agent"], &project, &temp.path().join("state"))
        .stdout(Stdio::piped())
        .fork_spawn()
        .unwrap();
    let mut stdin = parent.stdin.take().unwrap();
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n\
              {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
              {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n\
              {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"navigate_to\",\"arguments\":{\"path\":\"/\"}}}\n",
        )
        .unwrap();
    drop(stdin);
    let mut out = String::new();
    parent
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    reap(parent);

    match running.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("it reached the running spyc: {other:?}"),
    }
    let replies: Vec<Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 3, "{out}");
    assert!(
        replies[0]["result"]["capabilities"]["tools"].is_object(),
        "{out}"
    );
    assert!(replies[0]["result"].get("instructions").is_none(), "{out}");
    assert_eq!(
        replies[1]["result"]["tools"],
        serde_json::json!([]),
        "{out}"
    );
    assert!(replies[2]["error"].is_object(), "{out}");
}

/// A spyc started before its state directory was kept private left it as
/// the umask had it, `0755` at 022, with its MCP socket inside. An agent in
/// one of its tabs that runs a later `spyc --mcp` still reaches it: the
/// proxy's own start closes this user's state directory to `0700`, saying
/// so once, before it connects.
#[test]
fn a_proxy_reaches_a_spyc_whose_state_directory_was_left_open() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-open-state-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let state = temp.path().join("state/spyc");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .unwrap();
    let socket = state.join(format!("mcp-{}.sock", std::process::id()));
    let earlier = UnixListener::bind(&socket).unwrap();
    earlier.set_nonblocking(true).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut parent = spawn_mcp(&["agent"], temp.path(), &temp.path().join("state"))
        .env("SPYC_MCP_SOCK", &socket)
        .env("SPYC_PANE_ID", "tab-1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .fork_spawn()
        .unwrap();
    let (tx, lines) = std::sync::mpsc::channel();
    let stderr = parent.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { return };
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let mut stdin = parent.stdin.take().unwrap();
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
        .unwrap();
    let mut said = Vec::new();
    let mut patience = patience::Patience::new("the proxy to reach the earlier spyc");
    let reached = loop {
        if let Ok((stream, _)) = earlier.accept() {
            break stream;
        }
        said.extend(lines.try_iter());
        assert!(
            !said.iter().any(|l| l.contains("won't use it")),
            "the proxy refused the earlier spyc's socket: {said:?}"
        );
        patience.tick(|| format!("the proxy said {said:?}"));
        std::thread::sleep(Duration::from_millis(10));
    };
    let mode = std::fs::metadata(&state).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "the state directory was left open");
    drop(stdin);
    drop(reached);
    reap(parent);
    patience::until(
        "the proxy's stderr to close",
        Duration::from_millis(10),
        || loop {
            match lines.try_recv() {
                Ok(line) => said.push(line),
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return true,
            }
        },
    );
    assert!(
        said.iter().any(|l| l.contains("was open to other users")),
        "the proxy didn't say it closed the directory: {said:?}"
    );
}

/// One Content-Length framed message from the proxy, as a stand-in spyc
/// reads it; `None` once the connection has ended.
fn read_framed(reader: &mut BufReader<UnixStream>) -> Option<Value> {
    let mut length = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// A stand-in spyc's answer, framed as spyc frames it.
fn write_framed(writer: &mut UnixStream, msg: &Value) {
    let body = msg.to_string();
    let _ = write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len());
}

/// #2076: a spyc that stops answering for longer than the proxy's wait, as
/// one stopped by `^z` or a laptop asleep does, and then answers again. The
/// agent hears the held call's outcome is unknown once the proxy's 20 s wait
/// runs out, and `spyc --mcp` goes on: the agent's next call reaches the
/// spyc and is answered. Takes that 20 s wait.
#[test]
fn a_call_held_past_the_proxys_wait_leaves_the_next_call_answered() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-held-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let socket = temp.path().join("spyc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    let spyc = std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
        let mut writer = conn.try_clone().unwrap();
        let mut reader = BufReader::new(conn);
        let mut heard = Vec::new();
        while let Some(msg) = read_framed(&mut reader) {
            heard.push(msg.clone());
            let Some(id) = msg.get("id").cloned() else {
                continue;
            };
            let result = if msg["method"] == "initialize" {
                serde_json::json!({"protocolVersion": "2024-11-05",
                                   "capabilities": {"tools": {}},
                                   "serverInfo": {"name": "a stand-in spyc", "version": "0"}})
            } else {
                if msg["method"] == "ping" {
                    // Stopped until the agent has heard the proxy give up on it.
                    let _ = resumed.recv_timeout(patience::HANG_GUARD);
                }
                serde_json::json!({"answers": id})
            };
            let answer = serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result});
            write_framed(&mut writer, &answer);
        }
        heard
    });
    let mut parent = spawn_mcp(&["agent"], temp.path(), &temp.path().join("state"))
        .env("SPYC_MCP_SOCK", &socket)
        .env("SPYC_PANE_ID", "tab-1")
        .stdout(Stdio::piped())
        .fork_spawn()
        .unwrap();
    let mut stdin = parent.stdin.take().unwrap();
    let stdout = parent.stdout.take().unwrap();
    let (tx, lines) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(msg) = line.map(|l| serde_json::from_str(&l).unwrap()) else {
                return;
            };
            if tx.send(msg).is_err() {
                return;
            }
        }
    });
    // The agent's answer to its request `id`; `None` once the proxy has ended.
    let hear = |id: u64| loop {
        match lines.recv_timeout(patience::HANG_GUARD) {
            Ok(msg) if msg["id"] == id => return Some(msg),
            Ok(_) => {}
            Err(_) => return None,
        }
    };
    let _ = stdin.write_all(
        b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"initialize\",\"params\":{}}\n\
          {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
          {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
    );
    let held = hear(1);
    let _ = resume.send(());
    let _ = stdin.write_all(
        b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_spyc_context\",\"arguments\":{}}}\n",
    );
    let next = hear(2);
    drop(stdin);
    reap(parent);
    let said = held
        .as_ref()
        .and_then(|h| h["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(
        said.contains("whether the call took effect is unknown"),
        "premise: the proxy gave up on the held call: {held:#?}"
    );
    assert_eq!(
        next.as_ref().map(|n| &n["result"]["answers"]),
        Some(&serde_json::json!(2)),
        "the agent's next call wasn't answered by the spyc: {next:#?}"
    );
    let heard = spyc.join().unwrap();
    let pings = heard.iter().filter(|m| m["method"] == "ping").count();
    assert_eq!(
        pings, 1,
        "the held call reached the spyc {pings} times: {heard:#?}"
    );
}

/// One framed message from the proxy as it came, JSON or not; `None` once the connection has ended.
fn read_raw(reader: &mut BufReader<UnixStream>) -> Option<String> {
    let mut length = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        if header == "\r\n" {
            break;
        }
        if let Some(value) = header.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

/// #2076, through `spyc --mcp` at its own 20 s wait: an agent line
/// that isn't JSON, held past the wait by a stopped spyc, and the agent's
/// next call made while the spyc is still stopped. Resumed, the spyc answers
/// the line with a null-id parse error, as spyc's dispatch does, then the
/// call. The call must get its own answer.
#[test]
fn a_line_that_isnt_json_held_past_the_proxys_wait_leaves_the_next_call_its_own_answer() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-held-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let socket = temp.path().join("spyc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    let (seen_tx, seen) = std::sync::mpsc::channel::<String>();
    let spyc = std::thread::spawn(move || {
        let (conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
        let mut writer = conn.try_clone().unwrap();
        let (heard_tx, heard_rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(conn);
            while let Some(msg) = read_raw(&mut reader) {
                let _ = seen_tx.send(msg.clone());
                if heard_tx.send(msg).is_err() {
                    return;
                }
            }
        });
        let mut heard = Vec::new();
        for msg in heard_rx {
            heard.push(msg.clone());
            let answer = match serde_json::from_str::<Value>(&msg) {
                Err(_) => {
                    let _ = resumed.recv_timeout(patience::HANG_GUARD);
                    serde_json::json!({"jsonrpc": "2.0", "id": null,
                                       "error": {"code": -32700, "message": "Parse error"}})
                }
                Ok(m) => {
                    let Some(id) = m.get("id").cloned() else {
                        continue;
                    };
                    let result = if m["method"] == "initialize" {
                        serde_json::json!({"protocolVersion": "2024-11-05",
                                           "capabilities": {"tools": {}},
                                           "serverInfo": {"name": "a stand-in spyc", "version": "0"}})
                    } else {
                        serde_json::json!({"answers": id})
                    };
                    serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result})
                }
            };
            write_framed(&mut writer, &answer);
        }
        heard
    });
    let mut parent = spawn_mcp(&["agent"], temp.path(), &temp.path().join("state"))
        .env("SPYC_MCP_SOCK", &socket)
        .env("SPYC_PANE_ID", "tab-1")
        .stdout(Stdio::piped())
        .fork_spawn()
        .unwrap();
    let mut stdin = parent.stdin.take().unwrap();
    let stdout = parent.stdout.take().unwrap();
    let (tx, lines) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(msg) = line.map(|l| serde_json::from_str::<Value>(&l).unwrap()) else {
                return;
            };
            if tx.send(msg).is_err() {
                return;
            }
        }
    });
    let next = || lines.recv_timeout(patience::HANG_GUARD).ok();
    let _ = stdin.write_all(
        b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"initialize\",\"params\":{}}\n\
          {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
    );
    let init = next();
    let _ = stdin.write_all(b"this line is not JSON\n");
    let held = next();
    let _ = stdin.write_all(
        b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_spyc_context\",\"arguments\":{}}}\n",
    );
    // The stand-in's read timeout bounds the wait.
    let heard_call = seen.iter().any(|msg| msg.contains("\"id\":2"));
    assert!(
        heard_call,
        "the stand-in stopped reading before it heard call 2"
    );
    let _ = resume.send(());
    let answer = next();
    drop(stdin);
    let later = next();
    reap(parent);
    let heard = spyc.join().unwrap();
    assert_eq!(
        init.as_ref().map(|i| &i["id"]),
        Some(&serde_json::json!(0)),
        "premise: initialize answered: {init:#?}"
    );
    assert!(
        held.as_ref()
            .and_then(|h| h["error"]["message"].as_str())
            .is_some_and(|m| m.contains("within its wait")),
        "premise: the proxy gave up on the line: {held:#?}"
    );
    assert_eq!(
        answer.as_ref().map(|a| (&a["id"], &a["result"]["answers"])),
        Some((&serde_json::json!(2), &serde_json::json!(2))),
        "call 2 got another message's answer: {answer:#?}; then: {later:#?}; the spyc heard {heard:#?}"
    );
}

/// A proxy whose jar doesn't answer has asked it once when it answers its agent's
/// `initialize`: an agent gives a server's start 10 s or so, and each asking may
/// take 5.
#[test]
fn an_initialize_waits_on_a_silent_jar_once() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-proxy-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    // A jar's folder and the one it is in are to be this user's alone.
    let jars = temp.path().join("jars");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&jars)
        .unwrap();
    let jar = jars.join("0123456789abcdef.sock");
    let listener = UnixListener::bind(&jar).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut parent = spawn_mcp(&["sh"], temp.path(), &temp.path().join("state"))
        .env("SPYC_MCP_SOCK", temp.path().join("gone.sock"))
        .env("SPYC_PANE_ID", "tab-1")
        .env("SPYC_JAR_SOCKET", &jar)
        .stdout(Stdio::piped())
        .fork_spawn()
        .unwrap();
    let mut stdin = parent.stdin.take().unwrap();
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
        .unwrap();
    let stdout = parent.stdout.take().unwrap();
    let (tx, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let mut asked = 0;
    let mut patience = patience::Patience::new("the answer to initialize");
    let answer = loop {
        // Closed unanswered at once.
        while listener.accept().is_ok() {
            asked += 1;
        }
        if let Ok(line) = answered.try_recv() {
            break line;
        }
        patience.tick(|| format!("the jar was asked {asked} times"));
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(stdin);
    reap(parent);
    assert!(answer.contains("serverInfo"), "{answer}");
    assert_eq!(asked, 1, "askings of the jar");
}

/// The proxy waits for its agent in no read, which on macOS can miss the agent
/// shutting its side: the proxy would then outlive it. With an input whose reads
/// never wait, one made with nothing there fails, and the proxy ends on it.
#[test]
fn the_proxy_waits_for_its_agent_in_no_read() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-proxy-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let socket = temp.path().join("spyc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (mut agent, input) = UnixStream::pair().unwrap();
    input.set_nonblocking(true).unwrap();
    let parent = spawn_mcp(&["agent"], temp.path(), &temp.path().join("state"))
        .env("SPYC_MCP_SOCK", &socket)
        .env("SPYC_PANE_ID", "tab-1")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(input)))
        .stdout(Stdio::null())
        .fork_spawn()
        .unwrap();
    let (spyc, _) = listener.accept().unwrap();
    spyc.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
    let mut spyc = BufReader::new(spyc);
    let heard: Vec<bool> = (0..50)
        .map(|n| {
            let line = format!("{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/n{n}\"}}");
            // A proxy that has ended refuses it, and the spyc hears that end.
            let _ = writeln!(agent, "{line}");
            read_raw(&mut spyc).is_some_and(|msg| msg == line)
        })
        .collect();
    agent.shutdown(std::net::Shutdown::Write).unwrap();
    let ended = read_raw(&mut spyc).is_none();
    drop(agent);
    reap(parent);
    assert!(
        heard.iter().all(|h| *h),
        "an agent still there was given up on"
    );
    assert!(ended, "the proxy said more than its agent");
}

/// A proxy whose input is a FIFO ends as the last writer closes it, which a
/// `poll` on macOS never says.
#[test]
fn a_proxy_ends_with_an_input_that_is_a_fifo() {
    let temp = tempfile::Builder::new()
        .prefix("spyc-proxy-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let socket = temp.path().join("spyc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let fifo = temp.path().join("input");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success());
    // Open both ways, it waits for no other end.
    let both = std::fs::File::options()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    let input = std::fs::File::open(&fifo).unwrap();
    let mut agent = std::fs::File::options().write(true).open(&fifo).unwrap();
    drop(both);
    // Run by itself, so the kill below reaches it.
    let mut parent = Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--mcp")
        .current_dir(temp.path())
        .env("XDG_STATE_HOME", temp.path().join("state"))
        .env("HOME", temp.path().join("state"))
        .env_remove("SPYC_JAR_SOCKET")
        .env_remove("SPYC_CONTEXT")
        .env("SPYC_MCP_SOCK", &socket)
        .env("SPYC_PANE_ID", "tab-1")
        .stdin(Stdio::from(input))
        .stdout(Stdio::null())
        .fork_spawn()
        .unwrap();
    let (spyc, _) = listener.accept().unwrap();
    spyc.set_read_timeout(Some(patience::HANG_GUARD)).unwrap();
    let mut spyc = BufReader::new(spyc);
    let line = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/n\"}";
    writeln!(agent, "{line}").unwrap();
    assert_eq!(read_raw(&mut spyc).as_deref(), Some(line));
    drop(agent);
    // Its connection ends with it, or the read's hang guard does.
    let ended = spyc.read(&mut [0]);
    let _ = parent.kill();
    let _ = parent.wait();
    assert!(
        matches!(ended, Ok(0)),
        "the proxy outlived its agent: {ended:?}"
    );
}
