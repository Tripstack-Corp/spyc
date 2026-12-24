//! #2611: codex clears the environment of an MCP server down to the names its
//! entry lists, so its proxy follows its tab only when spyc's entry lists the
//! tab's jar. Each proxy here is given what codex would pass it by the entry
//! this build installs, in a codex home of the test's own.

use super::held_calls::*;
use super::*;

/// What codex passes spyc's proxy of its tab's environment `env`: the names in
/// the entry's `env_vars`.
pub fn passed_by_codex(dirs: &Dirs, env: &[(String, String)]) -> Vec<(String, String)> {
    let codex_home = dirs.root.path().join("codex");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--install-agents=codex")
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(dirs.env())
        .env("CODEX_HOME", &codex_home)
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let config = std::fs::read_to_string(codex_home.join("config.toml")).unwrap();
    let config: toml::Value = toml::from_str(&config).unwrap();
    let names = config["mcp_servers"]["spyc"]["env_vars"]
        .as_array()
        .unwrap();
    let passed = |name: &str| names.iter().any(|n| n.as_str() == Some(name));
    env.iter().filter(|(k, _)| passed(k)).cloned().collect()
}

/// Codex's proxy, its session begun with the spyc `pid`.
fn codexs_proxy(dirs: &Dirs, env: &[(String, String)], pid: i32) -> Proxy {
    let mut proxy = Proxy::start(dirs, &passed_by_codex(dirs, env));
    proxy.send(INIT);
    assert!(proxy.reply().is_some(), "the proxy initialized");
    proxy.send(INITIALIZED);
    reaches(&mut proxy, 2, i64::from(pid));
    proxy
}

/// Call `id` is answered by the spyc `pid`, which knows codex's pane.
fn reaches(proxy: &mut Proxy, id: u32, pid: i64) {
    let reply = asked(proxy, id);
    let context = context_of(&reply).unwrap_or_default();
    assert_eq!(context["pid"].as_i64(), Some(pid), "{reply}");
    assert!(!context["pane"].is_null(), "no pane in {reply}");
}

#[test]
fn codexs_proxy_follows_its_tab_after_a_crash() {
    let (_probe, dirs, mut left, first, socket, env) = spyc_with_an_agent();
    let mut proxy = codexs_proxy(&dirs, &env, first.pid());
    first.crash();
    let second = take_back(&dirs, &socket, &mut left);
    reaches(&mut proxy, 3, i64::from(second.pid()));
}

#[test]
fn codexs_proxy_follows_its_tab_moved_away_and_back() {
    let (_probe, dirs, mut left, first, socket, env) = spyc_with_an_agent();
    let mut proxy = codexs_proxy(&dirs, &env, first.pid());
    let moved = detach_tab(&first, &dirs, &socket, &mut left);
    reaches(&mut proxy, 3, moved);

    let (name, _) = session_jar(&dirs).expect("the moved tab's session");
    first.type_keys(format!(":attach tab {name}\r").as_bytes());
    let first_pid = first.pid().to_string();
    first.eventually("this spyc owns the tab's jar again", || {
        described(&socket, "owner_pid").as_deref() == Some(first_pid.as_str())
    });
    let moved = i32::try_from(moved).unwrap();
    first.eventually("the session's spyc has gone", || !alive(moved));
    reaches(&mut proxy, 4, i64::from(first.pid()));
}

/// The pass spyc makes at startup touches codex's configuration only for a
/// user who said yes to codex. It comes to agy after codex, so once agy's hooks
/// are written it has passed codex by.
#[test]
fn the_startup_pass_wires_codex_only_for_a_user_who_said_yes() {
    let older = "[mcp_servers.spyc]\ncommand = \"spyc\"\nargs = [\"--mcp\"]\n\
                 env_vars = [\"SPYC_MCP_SOCK\", \"SPYC_PANE_ID\"]\n";
    let after = |answers: &str| {
        let dirs = dirs();
        let codex_home = dirs.home.join(".codex");
        std::fs::create_dir(&codex_home).unwrap();
        std::fs::write(codex_home.join("config.toml"), older).unwrap();
        let state = dirs.state.join("spyc");
        std::fs::create_dir(&state).unwrap();
        std::fs::write(state.join("wiring.json"), answers).unwrap();
        let mut left = Leftovers(Vec::new());
        let spyc = Spyc::start(&dirs, &[]);
        left.0.push(spyc.pid());
        let agy = dirs.home.join(".gemini/config/hooks.json");
        spyc.eventually("the startup pass wires agy", || agy.exists());
        spyc.crash();
        let config = std::fs::read_to_string(codex_home.join("config.toml")).unwrap();
        (config, codex_home.join("hooks.json").exists())
    };
    let (config, hooks) = after(r#"{"codex": true, "agy": true}"#);
    assert!(config.contains("SPYC_JAR_SOCKET") && hooks, "yes: {config}");
    for answers in [r#"{"codex": false, "agy": true}"#, r#"{"agy": true}"#] {
        assert_eq!(after(answers), (older.to_string(), false), "{answers}");
    }
}

/// `^d`, then `:upgrade` in the session's jar: a new spyc each time, the
/// second in the process of the first.
#[test]
fn codexs_proxy_follows_its_tab_through_ctrl_d_and_an_upgrade() {
    let probe = tempfile::NamedTempFile::new_in("/tmp").unwrap();
    let dirs = dirs_running(&format!(
        "env > {}; printf ready-mark; exec cat",
        probe.path().display()
    ));
    // A spyc at a path of the test's own, which an install can replace.
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let spyc = bin.join("spyc");
    copy_program(built, &spyc).unwrap();
    copy_program(built.with_file_name("spyc-jar"), bin.join("spyc-jar")).unwrap();
    let mut left = Leftovers(Vec::new());
    let mut first = Spyc::start_from(&spyc, &dirs, &[]);
    left.0.push(first.pid());
    first.eventually("the tab's output shows", || first.shows("ready-mark"));
    left.0.extend(noted(&dirs.pidfile));
    let tab_socket = tab_jar(&dirs);
    left.0
        .extend(described(&tab_socket, "pid").and_then(|p| p.parse::<i32>().ok()));
    let env: Vec<(String, String)> = std::fs::read_to_string(probe.path())
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.starts_with("SPYC_"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let mut proxy = codexs_proxy(&dirs, &env, first.pid());

    let (name, _, jar_spyc) = detach_plain(&mut first, &dirs, &mut left);
    let owned = || described(&tab_socket, "owner_pid").as_deref() == Some(jar_spyc.as_str());
    eventually("the session's spyc owns the tab's jar", owned);
    let pid: i64 = jar_spyc.parse().unwrap();
    reaches(&mut proxy, 3, pid);

    let back = Spyc::start_from(&spyc, &dirs, &["attach", &name]);
    left.0.push(back.pid());
    back.eventually("the session drawn", || {
        let shown = back.since_last_screen();
        shown.contains(&name) && shown.contains("ready-mark")
    });
    let next = bin.join("spyc.new");
    copy_program(built, &next).unwrap();
    std::fs::rename(&next, &spyc).unwrap();
    // Run once, so macOS has scanned it.
    let _ = std::process::Command::new(&spyc)
        .arg("--version")
        .fork_output();
    let screens = back.screens();
    back.type_keys(b":upgrade\r");
    back.eventually("the new spyc has the tab back", || {
        let shown = back.since_last_screen();
        back.screens() > screens && shown.contains("ready-mark") && owned()
    });
    reaches(&mut proxy, 4, pid);
}
