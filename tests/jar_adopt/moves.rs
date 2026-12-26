//! `:detach project` and `:detach tab` move what runs into a session of its
//! own, and `:attach` brings it back.

use super::*;

/// `:detach project NAME` moves a project into a session of its own. Its
/// tab's program runs on, taken back by the spyc the new session's jar
/// starts, and the spyc it left runs on without it. The agent's MCP proxy
/// follows its jar there, its scope claim goes with it, and so does the
/// `blocked` it reported before the move, which it won't report again. Then
/// `:attach project NAME` asks, as a terminal has that session, and a yes brings
/// it all back, the session's spyc gone and its file with it.
#[test]
fn detach_project_moves_a_project_and_its_agent_into_a_session_of_its_own() {
    let probe = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    let env_file = probe.path().to_path_buf();
    let dirs = dirs_with_agent(&format!(
        "env > {}; printf ready-mark; exec cat",
        env_file.display()
    ));
    let elsewhere = dirs.root.path().join("elsewhere-proj");
    std::fs::create_dir(&elsewhere).unwrap();
    let mut left = Leftovers(Vec::new());
    let first = Spyc::start(&dirs, &[]);
    left.0.push(first.pid());
    first.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    first.eventually("the tab's output shows", || first.shows("ready-mark"));
    // spyc asks once whether to wire Claude up; no.
    first.eventually("the agent-wiring question", || {
        squeezed(&first.since_last_screen()).contains("[y]yes[n]no")
    });
    first.type_keys(b"n");
    let agent = noted(&dirs.pidfile)[0];
    left.0.push(agent);
    let mut tab_socket = None;
    eventually("the session records the tab's jar", || {
        tab_socket = saved_jar_socket(&dirs.state);
        tab_socket.is_some()
    });
    let tab_socket = tab_socket.unwrap();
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

    // The agent claims a file and blocks on a prompt.
    let mut proxy = Proxy::start(&dirs, &agent_env);
    proxy.send("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}");
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}");
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"register_scope\",\"arguments\":{\"paths\":[\"src/moved.rs\"],\"intent\":\"editing\"}}}",
    );
    let claimed = proxy.reply().unwrap();
    assert!(claimed.get("error").is_none(), "{claimed}");
    let blocked = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["--report-status", "blocked"])
        .current_dir(&dirs.home)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .envs(agent_env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .fork_output()
        .unwrap();
    assert!(blocked.status.success(), "{blocked:?}");

    // A second project, then the first detached by its name.
    first.type_keys(b" n");
    first.eventually("the open-project prompt", || first.shows("open project:"));
    // The prompt starts at the directory in view: cleared first.
    first.type_keys(format!("\x15{}\r", elsewhere.display()).as_bytes());
    first.eventually("the second project opens", || {
        std::fs::read_dir(dirs.state.join("spyc"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".spyc-context-")
            })
            .any(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("elsewhere-proj")))
    });
    // Its startup tab is this spyc's before the move, so what the moved
    // session's spyc asks at its start is about its own tabs alone (#1781).
    let jars = dirs.runtime.join("spyc").join("jars");
    let this_spyc = first.pid().to_string();
    first.eventually("the second project's tab is this spyc's", || {
        sockets_under(&jars)
            .iter()
            .filter(|s| **s != tab_socket)
            .any(|s| described(s, "owner_pid").as_deref() == Some(this_spyc.as_str()))
    });
    let project = dirs
        .project
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    first.type_keys(format!(":detach project {project}\r").as_bytes());
    let mut session = None;
    first.eventually("a session jar", || {
        session = session_jar(&dirs);
        session.is_some()
    });
    let (name, socket) = session.unwrap();
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    let mut moved_spyc = None;
    first.eventually("the session's spyc runs", || {
        moved_spyc = described(&socket, "program_pid").filter(|p| p != "0");
        moved_spyc.is_some()
    });
    let moved_spyc = moved_spyc.unwrap();
    left.0.push(moved_spyc.parse().unwrap());
    first.eventually("the session's spyc owns the tab's jar", || {
        described(&tab_socket, "owner_pid").as_deref() == Some(moved_spyc.as_str())
    });
    first.eventually("the spyc it left says where it went", || {
        squeezed(&first.since_last_screen()).contains(&format!("runsonassession{name}"))
    });
    assert!(alive(agent), "the tab's program ended with the move");
    assert_eq!(
        described(&tab_socket, "program_pid"),
        Some(agent.to_string()),
        "the tab's program was started again"
    );
    assert!(alive(first.pid()), "the spyc it left runs on");

    // The agent's next tool call reaches the spyc it left, which answers it
    // "not run: this pane moved" and closes (`mcp::panes_moved`). The proxy
    // follows the jar and sends that call, once, to the new spyc (#2107): the
    // agent's first call after the move is answered there, with no error.
    assert_eq!(
        proxy.answering_spyc(3),
        Ok(moved_spyc.parse::<i64>().unwrap()),
        "the agent's first call after the move"
    );
    // The new spyc has its claim.
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"list_scopes\",\"arguments\":{}}}",
    );
    let scopes = proxy.reply().unwrap().to_string();
    assert!(
        scopes.contains("src/moved.rs"),
        "the claim stayed behind: {scopes}"
    );

    // And it knows the agent is blocked, though the agent said so only before.
    let back = Spyc::start(&dirs, &["attach", &name]);
    left.0.push(back.pid());
    back.eventually("the session drawn, its tab with it", || {
        let shown = squeezed(&back.since_last_screen());
        shown.contains(&name) && shown.contains("ready-mark")
    });
    back.type_keys(b":activity dump\r");
    back.eventually("the tab's dot is blocked", || {
        squeezed(&back.since_last_screen()).contains("dot=blocked")
    });

    // And back: `:attach` lists the session, and `:attach project NAME`
    // brings its project home, its tab, claim and blocked agent with it.
    first.type_keys(b":attach\r");
    first.eventually("the session listed, attached", || {
        squeezed(&first.since_last_screen()).contains(&format!("{name}attached"))
    });
    first.type_keys(b"q");
    // A terminal has it, so spyc asks first; any key but `y` leaves it there.
    let asked = squeezed(&format!("{name} is open in another terminal"));
    let times = |said: &str| squeezed(&first.since_last_screen()).matches(said).count();
    first.type_keys(format!(":attach project {name}\r").as_bytes());
    first.eventually("spyc asks before it takes the session", || {
        times(&asked) == 1
    });
    first.type_keys(b"n");
    first.eventually("the session stays", || times("stayswhereitis") == 1);
    assert_eq!(
        described(&tab_socket, "owner_pid").as_deref(),
        Some(moved_spyc.as_str()),
        "the tab left a session the user said no to"
    );
    first.type_keys(format!(":attach project {name}\r").as_bytes());
    first.eventually("spyc asks again", || times(&asked) == 2);
    first.type_keys(b"y");
    let first_pid = first.pid().to_string();
    first.eventually("this spyc owns the tab's jar again", || {
        described(&tab_socket, "owner_pid").as_deref() == Some(first_pid.as_str())
    });
    let moved_pid: i32 = moved_spyc.parse().unwrap();
    eventually("the session's spyc has gone", || !alive(moved_pid));
    // The terminal attached to that session says where it went (#2192).
    let moved_on = squeezed(&format!("session {name} moved into another spyc"));
    back.eventually("the client says that the spyc it showed has ended", || {
        squeezed(&back.since_last_screen()).ends_with("[theprogramexited]")
    });
    assert!(
        squeezed(&back.since_last_screen()).contains(&moved_on),
        "the attached terminal wasn't told its session moved"
    );
    assert_eq!(
        described(&tab_socket, "program_pid"),
        Some(agent.to_string()),
        "the tab's program was started again"
    );
    assert_eq!(
        proxy.answering_spyc(5),
        Ok(i64::from(first.pid())),
        "the agent's MCP followed its jar home"
    );
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"list_scopes\",\"arguments\":{}}}",
    );
    let scopes = proxy.reply().unwrap().to_string();
    assert!(
        scopes.contains("src/moved.rs"),
        "the claim stayed behind: {scopes}"
    );
    let dumped = squeezed(&first.since_last_screen())
        .matches("dot=blocked")
        .count();
    first.type_keys(b":activity dump\r");
    first.eventually("the tab's dot is blocked here too", || {
        squeezed(&first.since_last_screen())
            .matches("dot=blocked")
            .count()
            > dumped
    });
    let named = format!("\"name\": \"{name}\"");
    let left_behind: Vec<_> = saved_session_files(&dirs.state)
        .into_iter()
        .filter(|path| std::fs::read_to_string(path).is_ok_and(|t| t.contains(&named)))
        .collect();
    assert!(
        left_behind.is_empty(),
        "{name}'s file stayed: {left_behind:?}"
    );
}

/// `:detach tab` moves one tab into a session of its own, its program running
/// on, its claim and MCP going with it, while its project stays here.
/// `:attach project` won't take a project that is open here too, and points
/// to `:attach tab NAME`, which brings the tab back into the project in view,
/// the session's spyc gone and its file with it.
#[test]
fn detach_tab_moves_one_tab_into_a_session_and_attach_tab_brings_it_back() {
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
    let agent = noted(&dirs.pidfile)[0];
    left.0.push(agent);
    let mut tab_socket = None;
    eventually("the session records the tab's jar", || {
        tab_socket = saved_jar_socket(&dirs.state);
        tab_socket.is_some()
    });
    let tab_socket = tab_socket.unwrap();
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
    let mut proxy = Proxy::start(&dirs, &agent_env);
    proxy.send("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}");
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}");
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"register_scope\",\"arguments\":{\"paths\":[\"src/tab.rs\"],\"intent\":\"editing\"}}}",
    );
    let claimed = proxy.reply().unwrap();
    assert!(claimed.get("error").is_none(), "{claimed}");

    first.type_keys(b":detach tab 1\r");
    let mut session = None;
    first.eventually("a session jar", || {
        session = session_jar(&dirs);
        session.is_some()
    });
    let (name, socket) = session.unwrap();
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    let mut moved_spyc = None;
    first.eventually("the session's spyc runs", || {
        moved_spyc = described(&socket, "program_pid").filter(|p| p != "0");
        moved_spyc.is_some()
    });
    let moved_spyc = moved_spyc.unwrap();
    left.0.push(moved_spyc.parse().unwrap());
    first.eventually("the session's spyc owns the tab's jar", || {
        described(&tab_socket, "owner_pid").as_deref() == Some(moved_spyc.as_str())
    });
    first.eventually("the spyc it left says where it went", || {
        squeezed(&first.since_last_screen()).contains(&format!("runsonassession{name}"))
    });
    assert!(alive(agent), "the tab's program ended with the move");
    assert!(alive(first.pid()), "the spyc it left runs on");
    // The agent's next tool call reaches the spyc it left, which answers it
    // "not run: this pane moved" and closes (`mcp::panes_moved`). The proxy
    // follows the jar and sends that call, once, to the new spyc (#2107): the
    // agent's first call after the move is answered there, with no error.
    assert_eq!(
        proxy.answering_spyc(3),
        Ok(moved_spyc.parse::<i64>().unwrap()),
        "the agent's first call after the move"
    );
    // The new spyc has its claim.
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"list_scopes\",\"arguments\":{}}}",
    );
    let scopes = proxy.reply().unwrap().to_string();
    assert!(
        scopes.contains("src/tab.rs"),
        "the claim stayed behind: {scopes}"
    );

    // Its project is still open here, so only `:attach tab` takes it back.
    first.type_keys(format!(":attach project {name}\r").as_bytes());
    first.eventually("attach project is refused, pointing to attach tab", || {
        squeezed(&first.since_last_screen()).contains(&format!(":attachtab{name}"))
    });
    first.type_keys(format!(":attach tab {name}\r").as_bytes());
    let first_pid = first.pid().to_string();
    first.eventually("this spyc owns the tab's jar again", || {
        described(&tab_socket, "owner_pid").as_deref() == Some(first_pid.as_str())
    });
    let moved_pid: i32 = moved_spyc.parse().unwrap();
    eventually("the session's spyc has gone", || !alive(moved_pid));
    assert_eq!(
        described(&tab_socket, "program_pid"),
        Some(agent.to_string()),
        "the tab's program was started again"
    );
    first.eventually("the tab's output shows again", || first.shows("ready-mark"));
    assert_eq!(
        proxy.answering_spyc(5),
        Ok(i64::from(first.pid())),
        "the agent's MCP followed its jar home"
    );
    proxy.send(
        "{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"list_scopes\",\"arguments\":{}}}",
    );
    let scopes = proxy.reply().unwrap().to_string();
    assert!(
        scopes.contains("src/tab.rs"),
        "the claim stayed behind: {scopes}"
    );
    let named = format!("\"name\": \"{name}\"");
    let left_behind: Vec<_> = saved_session_files(&dirs.state)
        .into_iter()
        .filter(|path| std::fs::read_to_string(path).is_ok_and(|t| t.contains(&named)))
        .collect();
    assert!(
        left_behind.is_empty(),
        "{name}'s file stayed: {left_behind:?}"
    );
}
