//! #2066: an agent whose spyc has ended starts a new MCP proxy while another
//! spyc runs in a folder above, each folder a repo of its own. No call of its
//! that changes something runs in the other project, before `spyc -r` or
//! after, and once the tab is back the same proxy reaches its own spyc.

use rustix::process::Signal;

use super::held_calls::*;
use super::*;
use crate::fork_lock::Fork;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new(crate::fork_lock::tool("git"))
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .env("PATH", "/usr/bin:/bin")
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "{args:?} {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn repo_at(dir: &Path) {
    git(dir, &["init", "-q", "--initial-branch=main"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
}

fn branches(dir: &Path) -> Vec<String> {
    git(
        dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

/// `create_worktree` for `branch` as request `id`: whether it was made, and
/// the reply.
fn create(proxy: &mut Proxy, id: u32, branch: &str) -> (bool, serde_json::Value) {
    let ask = serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "create_worktree", "arguments": {"branch": branch}}});
    proxy.send(&ask.to_string());
    let reply = proxy.reply().expect("an answer to create_worktree");
    assert_eq!(reply["id"], id, "{reply}");
    let made = reply.get("error").is_none() && reply["result"]["isError"] != true;
    (made, reply)
}

/// A new proxy of the agent's, its `initialize` answered.
fn proxy(dirs: &Dirs, env: &[(String, String)]) -> Proxy {
    let mut proxy = Proxy::start(dirs, env);
    proxy.send(INIT);
    let init = proxy.reply().expect("an answer to initialize");
    assert!(init["result"].is_object(), "{init}");
    proxy.send(INITIALIZED);
    proxy
}

/// `env` with `name` as `value`, or without it.
fn with(env: &[(String, String)], name: &str, value: Option<&Path>) -> Vec<(String, String)> {
    let others = env.iter().filter(|(k, _)| k != name).cloned();
    let value = value.map(|v| (name.to_string(), v.display().to_string()));
    others.chain(value).collect()
}

/// What the agent's new proxy inherits of its pane's environment.
#[derive(Clone, Copy)]
enum Env {
    /// All of it.
    Whole,
    /// No jar's name: a tab under `[pane] jars = false`, and codex, whose
    /// entry passes its proxy the other two names alone.
    NoJar,
    /// The name of a jar that has gone.
    JarGone,
    /// The outer spyc's socket under the ended one's name, as when it took
    /// the same pid.
    PidTaken,
}

fn the_agents_calls_stay_in_its_own_project(end: Signal, given: Env) {
    let (_probe, mut dirs, mut left, mut inner, socket, env) = spyc_with_an_agent();
    let inner_dir = dirs.project.clone();
    let outer_dir = dirs.root.path().to_path_buf();
    repo_at(&outer_dir);
    repo_at(&inner_dir);
    // The outer spyc has no tab of its own.
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    dirs.project.clone_from(&outer_dir);
    let outer = Spyc::start(&dirs, &[]);
    left.0.push(outer.pid());
    dirs.project.clone_from(&inner_dir);
    let outer_socket = dirs.state.join(format!("spyc/mcp-{}.sock", outer.pid()));
    outer.eventually("the outer spyc serves", || {
        outer_socket.with_extension("root").exists()
    });
    let env = match given {
        Env::Whole => env,
        Env::NoJar => with(&env, "SPYC_JAR_SOCKET", None),
        Env::JarGone => {
            let gone = socket.with_file_name("0123456789abcdef.sock");
            with(&env, "SPYC_JAR_SOCKET", Some(&gone))
        }
        Env::PidTaken => with(&env, "SPYC_MCP_SOCK", Some(&outer_socket)),
    };

    signal(inner.pid(), end);
    inner_ends(&mut inner);
    eventually("the tab's jar has no owner", || {
        described(&socket, "owner_pid").is_none_or(|p| p.is_empty())
    });

    let mut agents = proxy(&dirs, &env);
    let (made, reply) = create(&mut agents, 2, "before");
    assert_eq!(
        (branches(&inner_dir), branches(&outer_dir)),
        (vec!["main".to_string()], vec!["main".to_string()]),
        "with no spyc on its tab, the agent's call ran: {reply}"
    );
    assert!(!made, "{reply}");
    let read = asked(&mut agents, 3);
    let pid = context_of(&read).and_then(|c| c["pid"].as_i64());
    assert_ne!(
        pid,
        Some(i64::from(outer.pid())),
        "another project's spyc: {read}"
    );

    let back = take_back(&dirs, &socket, &mut left);
    let mut later = proxy(&dirs, &env);
    for (agents, id, branch) in [(&mut agents, 4, "same"), (&mut later, 4, "later")] {
        let read = asked(agents, id);
        let context = context_of(&read).unwrap_or_default();
        assert_eq!(
            context["pid"].as_i64(),
            Some(i64::from(back.pid())),
            "{branch}: the tab is back, and its agent's call went elsewhere: {read}"
        );
        assert!(!context["pane"].is_null(), "{branch}: no pane in {read}");
        let (made, reply) = create(agents, id + 1, branch);
        assert!(made, "{branch}: {reply}");
    }
    assert_eq!(branches(&outer_dir), ["main"]);
    assert_eq!(branches(&inner_dir), ["later", "main", "same"]);
}

fn inner_ends(inner: &mut Spyc) {
    let mut patience = patience::Patience::new("the agent's spyc to end");
    while !inner.exited() {
        patience.tick(|| "it runs".to_string());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_new_proxy_after_its_terminal_closed_never_acts_in_the_folder_above() {
    the_agents_calls_stay_in_its_own_project(Signal::HUP, Env::Whole);
}

#[test]
fn a_new_proxy_after_a_sigterm_never_acts_in_the_folder_above() {
    the_agents_calls_stay_in_its_own_project(Signal::TERM, Env::Whole);
}

#[test]
fn a_new_proxy_after_a_crash_never_acts_in_the_folder_above() {
    the_agents_calls_stay_in_its_own_project(Signal::KILL, Env::Whole);
}

#[test]
fn a_new_proxy_given_no_jar_never_acts_in_the_folder_above() {
    the_agents_calls_stay_in_its_own_project(Signal::KILL, Env::NoJar);
}

#[test]
fn a_new_proxy_whose_jar_has_gone_never_acts_in_the_folder_above() {
    the_agents_calls_stay_in_its_own_project(Signal::KILL, Env::JarGone);
}

#[test]
fn a_new_proxy_whose_spycs_pid_another_took_never_acts_through_it() {
    the_agents_calls_stay_in_its_own_project(Signal::KILL, Env::PidTaken);
}

/// A tab moved by `:detach tab`, its new spyc then killed: a new proxy reads
/// in place at once and changes nothing through the spyc the tab left, which
/// still runs at the socket its environment names.
#[test]
fn a_new_proxy_of_a_moved_tab_never_acts_through_the_spyc_it_left() {
    let (_probe, dirs, mut left, first, socket, env) = spyc_with_an_agent();
    repo_at(&dirs.project);
    let moved = detach_tab(&first, &dirs, &socket, &mut left);
    let mut after = proxy(&dirs, &env);
    assert_eq!(after.answering_spyc(2), Ok(moved));
    kill(i32::try_from(moved).unwrap());
    first.eventually("the moved tab's jar has no owner", || {
        described(&socket, "owner_pid").is_none_or(|p| p.is_empty())
    });
    let mut again = proxy(&dirs, &env);
    let (made, reply) = create(&mut again, 2, "after");
    assert!(!made, "{reply}");
    assert_eq!(branches(&dirs.project), ["main"]);
}
