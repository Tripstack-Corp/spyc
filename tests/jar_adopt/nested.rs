//! #2066: an agent whose spyc has ended starts a new MCP proxy while another
//! spyc runs in a folder above, each folder a repo of its own. No call of its
//! that changes something runs in the other project, before `spyc -r` or
//! after, and once the tab is back the same proxy reaches its own spyc. Nor
//! does one of an agent whose spyc runs in another spyc's pane, whose
//! environment may name that pane's jar, or that pane, beside its own.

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
    /// No jar's name: a tab under `[pane] jars = false`, and codex with an
    /// entry a 3.0.0 spyc wrote, which passes its proxy the other two alone.
    NoJar,
    /// The pane's jar, gone: its name, in a folder no jar is in.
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
            let folder = socket.with_file_name("gone");
            let gone = folder.join(socket.file_name().unwrap());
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
    let said = reply["result"]["content"][0]["text"].as_str();
    for told in [
        "no spyc that answers has this agent's tab",
        "is stopped",
        "`spyc -r`",
        "try again",
    ] {
        assert!(said.is_some_and(|s| s.contains(told)), "{told:?}: {reply}");
    }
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
    let mut unnamed = proxy(&dirs, &with(&env, "SPYC_PANE_ID", None));
    assert_eq!(unnamed.answering_spyc(2), Ok(moved), "told no pane");
    kill(i32::try_from(moved).unwrap());
    first.eventually("the moved tab's jar has no owner", || {
        described(&socket, "owner_pid").is_none_or(|p| p.is_empty())
    });
    let mut again = proxy(&dirs, &env);
    let (made, reply) = create(&mut again, 2, "after");
    assert!(!made, "{reply}");
    assert_eq!(branches(&dirs.project), ["main"]);
}

/// A spyc run from a shell in another spyc's jarred tab, in a repo of its
/// own, with two tabs: an agent's, and one of a script spyc knows for neither
/// an agent nor a shell. Or with a `!` capture and no tab.
struct InAPane {
    outer: Spyc,
    left: Leftovers,
    dirs: Dirs,
    outer_dir: PathBuf,
    /// The jar of the outer spyc's tab.
    outer_jar: PathBuf,
    /// The `SPYC_*` variables the inner spyc's two tabs see; of a capture,
    /// `script` alone.
    agent: Vec<(String, String)>,
    script: Vec<(String, String)>,
}

/// What the inner spyc starts.
#[derive(Clone, Copy)]
enum Starts {
    Tabs {
        jars: bool,
    },
    /// The script's tab alone, in a jar, that spyc held with the script
    /// running and the jar not yet told what it holds. The jar stops at
    /// [`OWNER_LEAVING`] once a test makes its FIFO in the root.
    HeldScript,
    Capture {
        jars: bool,
    },
}

/// Its owner's connection has closed, and the jar hasn't yet said so.
const OWNER_LEAVING: &str = "owner-leaving";

fn mkfifo(path: &Path) {
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(path)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo");
}

/// Tell the jar at `jar`, which no spyc owns, the first thing a spyc tells a
/// tab's jar, and no more: spyc sends each pair by itself, and may end between
/// two.
fn told_in_part(dirs: &Dirs, jar: &Path) {
    use spyc_jar::proto::{Msg, Role};
    let tokens = dirs.state.join("spyc/jar-tokens");
    let token = std::fs::read(tokens.join(jar.file_stem().unwrap())).unwrap();
    let (owner, _) =
        spyc_jar::client::Client::connect(jar, Role::Owner, patience::HANG_GUARD / 2, &token)
            .unwrap();
    let is = Msg::SetInfo {
        key: "is".into(),
        value: "pane".into(),
    };
    owner.send(&is).unwrap();
    eventually("the jar is told that it holds a tab", || {
        described(jar, "is").as_deref() == Some("pane")
    });
    drop(owner);
}

/// The variable `name` in `env`.
fn given(env: &[(String, String)], name: &str) -> Option<PathBuf> {
    let found = env.iter().find(|(k, _)| k == name);
    found.map(|(_, v)| PathBuf::from(v))
}

fn spyc_in_a_pane(jars: bool) -> InAPane {
    nested(Starts::Tabs { jars }, false)
}

/// The shell script in `root` that starts the inner spyc, whose home and
/// repo are there too, as what it starts notes its environment.
fn inner_script(root: &Path, starts: Starts) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let at = |name: &str| root.join(name);
    let (home, inner_dir) = (at("h2"), at("p2"));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&inner_dir).unwrap();
    repo_at(&inner_dir);
    let notes = |name: &str| {
        let file = at(name).display().to_string();
        format!("env > {file}.part; mv {file}.part {file}; exec cat")
    };
    let script = at("script");
    fork_lock::write_file(&script, format!("#!/bin/sh\n{}\n", notes("script.env"))).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut held = String::new();
    let (jars, args) = match starts {
        Starts::Tabs { jars } => (jars, String::new()),
        // No test lets it go on.
        Starts::HeldScript => {
            let point = "tab.jar-started";
            mkfifo(&at(point));
            let dir = root.display();
            held = format!(
                "SPYC_PAUSE={point} SPYC_PAUSE_DIR={dir} \
                 SPYC_JAR_PAUSE={OWNER_LEAVING} SPYC_JAR_PAUSE_DIR={dir} "
            );
            (true, String::new())
        }
        // It reads no terminal, and runs until the test ends.
        Starts::Capture { jars } => {
            let noted = notes("script.env").replace("exec cat", "exec tail -f /dev/null");
            (jars, format!(" -c '!{noted}'"))
        }
    };
    let script = format!("\n[[pane.tab]]\ncommand = \"{}\"\n", script.display());
    let agent = notes("agent.env");
    let agent = format!("\n[[pane.tab]]\ncommand = \"sh -c '{agent}'\"\nagent = \"claude\"\n");
    let tabs = match starts {
        Starts::Tabs { .. } => script + &agent,
        Starts::HeldScript => script,
        Starts::Capture { .. } => String::new(),
    };
    let rc = format!("[pane]\njars = {jars}\n{tabs}");
    std::fs::write(home.join(".spycrc.toml"), rc).unwrap();
    let start = at("inner.sh");
    std::fs::write(
        &start,
        format!(
            "cd {}\n{held}HOME={} {}{args}\nexec cat\n",
            inner_dir.display(),
            home.display(),
            env!("CARGO_BIN_EXE_spyc")
        ),
    )
    .unwrap();
    start
}

/// The outer spyc rooted at the folder above the inner's when `above`, else
/// at one beside it.
fn nested(starts: Starts, above: bool) -> InAPane {
    let mut dirs = dirs();
    if above {
        dirs.project = dirs.root.path().to_path_buf();
    }
    let at = |name: &str| dirs.root.path().join(name);
    let inner_dir = at("p2");
    repo_at(&dirs.project);
    let start = inner_script(dirs.root.path(), starts);
    std::fs::write(
        dirs.home.join(".spycrc.toml"),
        format!("[pane]\njars = true\ntabs = [\"sh {}\"]\n", start.display()),
    )
    .unwrap();
    let mut left = Leftovers(Vec::new());
    let outer = Spyc::start(&dirs, &[]);
    left.0.push(outer.pid());
    let seen = |name: &str| {
        let file = at(name);
        outer.eventually("the inner spyc's tab runs", || file.exists());
        let text = std::fs::read_to_string(&file).unwrap();
        let vars = text.lines().filter_map(|l| l.split_once('='));
        vars.filter(|(k, _)| k.starts_with("SPYC_"))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>()
    };
    let script = seen("script.env");
    let outer_socket = dirs.state.join(format!("spyc/mcp-{}.sock", outer.pid()));
    let mut agent = Vec::new();
    if matches!(starts, Starts::Tabs { .. }) {
        agent = seen("agent.env");
        let own = given(&agent, "SPYC_MCP_SOCK").expect("the inner agent is told its spyc");
        assert_ne!(own, outer_socket, "premise: that spyc is the inner one");
    }
    let owner = outer.pid().to_string();
    let mut outer_jar = None;
    outer.eventually("the outer spyc owns its tab's jar", || {
        let jars = sockets_under(&dirs.runtime);
        outer_jar = (jars.into_iter()).find(|s| described(s, "owner_pid").as_ref() == Some(&owner));
        outer_jar.is_some()
    });
    let outer_dir = std::mem::replace(&mut dirs.project, inner_dir);
    InAPane {
        outer,
        left,
        dirs,
        outer_dir,
        outer_jar: outer_jar.expect("the wait saw it"),
        agent,
        script,
    }
}

impl InAPane {
    /// A new proxy given `env` makes its worktree in the inner spyc's repo.
    fn acts_in_its_own_project(&self, env: &[(String, String)]) {
        let mut agents = proxy(&self.dirs, env);
        let (made, reply) = create(&mut agents, 2, "own");
        assert_eq!(
            (branches(&self.outer_dir), branches(&self.dirs.project)),
            (
                vec!["main".to_string()],
                vec!["main".to_string(), "own".to_string()]
            ),
            "the outer repo's branches, then the agent's own; {env:?}: {reply}{}",
            self.how_it_looked(env)
        );
        assert!(made, "{reply}");
    }

    /// What the proxies logged of the spycs they asked, and what the jar in `env` says
    /// of itself now.
    fn how_it_looked(&self, env: &[(String, String)]) -> String {
        let log = std::fs::read_to_string(self.dirs.state.join("spyc/mcp.log"));
        let jar = given(env, "SPYC_JAR_SOCKET").map(|jar| spyc_jar::client::describe(&jar));
        format!(
            "\nthe jar now: {jar:?}\nthe MCP log:\n{}",
            log.unwrap_or_default()
        )
    }

    /// A new proxy given `env` makes no worktree `branch`, in the outer
    /// repo or its own.
    fn acts_nowhere(&self, env: &[(String, String)], branch: &str) {
        let mut agents = proxy(&self.dirs, env);
        let (made, reply) = create(&mut agents, 2, branch);
        assert_eq!(branches(&self.outer_dir), ["main"], "{env:?}: {reply}");
        assert!(!made, "{reply}");
        let own = branches(&self.dirs.project);
        assert!(!own.iter().any(|b| b == branch), "{own:?}: {reply}");
    }

    /// The pid of the inner spyc, with tabs.
    fn inner_pid(&self) -> i32 {
        let context = given(&self.script, "SPYC_CONTEXT").unwrap();
        let pid = context
            .file_name()
            .and_then(|s| s.to_str()?.strip_prefix(".spyc-context-"))
            .and_then(|s| s.split(['-', '.']).next());
        let inner: i32 = pid.unwrap().parse().unwrap();
        assert_ne!(inner, self.outer.pid(), "premise: the inner spyc's");
        inner
    }

    /// The inner spyc, with tabs, is killed.
    fn inner_ends(&self) {
        let inner = self.inner_pid();
        kill(inner);
        let ended = || !alive(inner);
        self.outer.eventually("the inner spyc ends", ended);
    }

    /// The outer spyc leaves by `^d`, and its session's spyc, whose pid is
    /// another, has the tab the inner one runs in.
    fn outer_leaves(&mut self) {
        let (_, _, now) = detach_plain(&mut self.outer, &self.dirs, &mut self.left);
        let now: i64 = now.parse().unwrap();
        let pane = given(&self.script, "SPYC_PANE_ID").expect("the outer pane's id");
        let tab = with(&[], "SPYC_PANE_ID", Some(&pane));
        let tab = with(&tab, "SPYC_JAR_SOCKET", Some(&self.outer_jar));
        eventually("the outer session's spyc has its tab", || {
            let read = asked(&mut proxy(&self.dirs, &tab), 2);
            let context = context_of(&read).unwrap_or_default();
            context["pid"].as_i64() == Some(now) && !context["pane"].is_null()
        });
    }
}

#[test]
fn an_agent_of_a_spyc_in_a_pane_with_no_jars_acts_in_its_own_project() {
    let nested = spyc_in_a_pane(false);
    assert_eq!(given(&nested.agent, "SPYC_JAR_SOCKET"), None);
    nested.acts_in_its_own_project(&nested.agent);
}

/// Codex run by a script in such a spyc's jarred tab: the pane and the spyc
/// its proxy is told are the outer ones, and the jar alone is its own (#2611).
#[test]
fn codex_in_a_script_of_a_spyc_in_a_pane_acts_in_its_own_project() {
    let nested = spyc_in_a_pane(true);
    let env = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.acts_in_its_own_project(&env);
}

/// Once the outer spyc has left by `^d`, that codex's calls run nowhere: its
/// entry passes no context file, by which a script's tab names its own spyc.
#[test]
fn codex_in_a_script_whose_outer_spyc_left_never_acts_in_the_outer_project() {
    let mut nested = nested(Starts::Tabs { jars: true }, true);
    let env = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.outer_leaves();
    nested.acts_nowhere(&env, "later");
}

/// Codex run by a `!` capture, the same: in its own project while the outer
/// spyc runs, and nowhere once it has left.
#[test]
fn codex_in_a_capture_of_a_spyc_in_a_pane_never_acts_in_the_outer_project() {
    let mut nested = nested(Starts::Capture { jars: true }, true);
    let env = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.acts_in_its_own_project(&env);
    nested.outer_leaves();
    nested.acts_nowhere(&env, "later");
}

/// A tab an earlier spyc started, which passed the outer pane's jar on.
#[test]
fn an_agent_told_the_outer_panes_jar_acts_in_its_own_project() {
    let nested = spyc_in_a_pane(false);
    let env = with(&nested.agent, "SPYC_JAR_SOCKET", Some(&nested.outer_jar));
    nested.acts_in_its_own_project(&env);
}

/// The same tab, its spyc gone and its agent alive still: the outer spyc,
/// which owns the jar the agent is told of, never had its pane.
#[test]
fn an_agent_told_the_outer_panes_jar_whose_spyc_ended_acts_nowhere() {
    let nested = spyc_in_a_pane(false);
    let env = with(&nested.agent, "SPYC_JAR_SOCKET", Some(&nested.outer_jar));
    nested.inner_ends();
    nested.acts_nowhere(&env, "own");
}

/// The same tab again, taken back in the outer pane by a new inner spyc,
/// which has it under the id it had: the agent's environment names the spyc
/// that went.
#[test]
fn an_agent_told_the_outer_panes_jar_whose_tab_is_back_acts_in_its_own_project() {
    let nested = spyc_in_a_pane(false);
    // No process has this pid.
    let gone = |name: &str, file: &str| {
        let now = given(&nested.agent, name).unwrap();
        now.with_file_name(file)
    };
    let sock = gone("SPYC_MCP_SOCK", "mcp-999999999.sock");
    let context = gone("SPYC_CONTEXT", ".spyc-context-999999999.json");
    let env = with(&nested.agent, "SPYC_JAR_SOCKET", Some(&nested.outer_jar));
    let env = with(&env, "SPYC_MCP_SOCK", Some(&sock));
    let env = with(&env, "SPYC_CONTEXT", Some(&context));
    nested.acts_in_its_own_project(&env);
}

/// The ended spyc's pid is a third one's now, whose socket has the name the
/// agent knows. It is asked for the pane, though the jar named has an owner.
#[test]
fn an_agent_told_the_outer_panes_jar_whose_spycs_pid_another_took_acts_nowhere() {
    let mut nested = spyc_in_a_pane(false);
    nested.inner_ends();
    let third = nested.dirs.root.path().join("p3");
    std::fs::create_dir(&third).unwrap();
    repo_at(&third);
    // It has no tab of its own.
    let rc = nested.dirs.home.join(".spycrc.toml");
    std::fs::write(rc, "[pane]\njars = true\n").unwrap();
    let own = std::mem::replace(&mut nested.dirs.project, third.clone());
    let other = Spyc::start(&nested.dirs, &[]);
    nested.left.0.push(other.pid());
    nested.dirs.project = own;
    let state = nested.dirs.state.join("spyc");
    let socket = state.join(format!("mcp-{}.sock", other.pid()));
    other.eventually("the third spyc serves", || {
        socket.with_extension("root").exists()
    });
    let env = with(&nested.agent, "SPYC_JAR_SOCKET", Some(&nested.outer_jar));
    let env = with(&env, "SPYC_MCP_SOCK", Some(&socket));
    nested.acts_nowhere(&env, "own");
    assert_eq!(branches(&third), ["main"], "the third spyc's repo");
}

/// A jarred tab spyc gives no pane's id names the outer pane still, and that
/// pane's spyc; its own jar says whose tab it is.
#[test]
fn a_script_in_a_jar_of_a_spyc_in_a_pane_acts_in_its_own_project() {
    let nested = spyc_in_a_pane(true);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    assert_ne!(jar, nested.outer_jar, "premise: a jar of its own");
    nested.acts_in_its_own_project(&nested.script);
}

/// The outer spyc has left by `^d`, and its session's spyc, rooted above, has
/// the pane the script's tab names.
#[test]
fn a_script_in_a_jar_whose_outer_spyc_left_acts_in_its_own_project() {
    let mut nested = nested(Starts::Tabs { jars: true }, true);
    nested.outer_leaves();
    nested.acts_in_its_own_project(&nested.script);
}

/// A jar that runs and answers nothing, until dropped.
struct Silent(i32);

impl Silent {
    fn the_jar_of(env: &[(String, String)]) -> Self {
        let jar = given(env, "SPYC_JAR_SOCKET").expect("a jarred tab");
        let pid = described(&jar, "pid").expect("premise: the jar answers");
        let silent = Self(pid.parse().unwrap());
        signal(silent.0, Signal::STOP);
        eventually("the jar answers nothing", || {
            described(&jar, "pid").is_none()
        });
        silent
    }
}

impl Drop for Silent {
    fn drop(&mut self) {
        signal(self.0, Signal::CONT);
    }
}

/// A script's own jar that doesn't answer in time may be any pane's: the call runs
/// nowhere, and in the script's own project once the jar answers.
fn a_script_whose_jar_is_silent_waits_for_it(nested: &InAPane, env: &[(String, String)]) {
    let silent = Silent::the_jar_of(env);
    let mut agents = proxy(&nested.dirs, env);
    let (made, reply) = create(&mut agents, 2, "silent");
    let now = || (branches(&nested.outer_dir), branches(&nested.dirs.project));
    let only = || vec!["main".to_string()];
    assert_eq!(
        now(),
        (only(), only()),
        "the outer repo's, then its own: {reply}"
    );
    assert!(!made, "{reply}");
    // Its spyc runs, and has the tab.
    let said = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        said.contains("ry again") && !said.contains("spyc -r"),
        "{said}"
    );
    drop(silent);
    // A jar held for long lets its owner go, which comes back to it.
    let mut id = 2;
    eventually("the call runs once the jar names its spyc", || {
        id += 1;
        create(&mut agents, id, "own").0
    });
    assert_eq!(
        now(),
        (only(), vec!["main".into(), "own".into()]),
        "the outer repo's, then its own"
    );
}

#[test]
fn a_script_whose_jar_is_silent_never_acts_in_the_outer_project() {
    let nested = spyc_in_a_pane(true);
    a_script_whose_jar_is_silent_waits_for_it(&nested, &nested.script);
}

#[test]
fn a_script_whose_jar_is_silent_never_acts_in_the_project_of_the_outer_session() {
    let mut nested = nested(Starts::Tabs { jars: true }, true);
    nested.outer_leaves();
    a_script_whose_jar_is_silent_waits_for_it(&nested, &nested.script);
}

/// Codex passes no context file on.
#[test]
fn codex_in_a_script_whose_jar_is_silent_never_acts_in_the_outer_project() {
    let nested = spyc_in_a_pane(true);
    let env = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    a_script_whose_jar_is_silent_waits_for_it(&nested, &env);
}

/// Its jar has its pane's name, and its spyc says it holds the pane.
#[test]
fn an_agent_whose_jar_is_silent_acts_in_its_own_project() {
    let nested = spyc_in_a_pane(true);
    let _silent = Silent::the_jar_of(&nested.agent);
    nested.acts_in_its_own_project(&nested.agent);
}

/// A program the script leaves running (`nohup`) outlives the script's jar. That jar
/// can't say it isn't the outer pane's, so a new proxy of the program's acts nowhere.
#[test]
fn a_script_whose_jar_is_gone_never_acts_in_the_outer_project() {
    let nested = spyc_in_a_pane(true);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    let pid = described(&jar, "pid").expect("premise: the jar answers");
    let pid: i32 = pid.parse().unwrap();
    kill(pid);
    eventually("the jar has gone", || !alive(pid));
    let codex = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.acts_nowhere(&nested.script, "script");
    nested.acts_nowhere(&codex, "codex");
}

/// Its own spyc has ended, and the outer one has the pane it names.
#[test]
fn a_script_in_a_jar_whose_spyc_ended_acts_nowhere() {
    let nested = spyc_in_a_pane(true);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    nested.inner_ends();
    eventually("the script's jar has no owner", || {
        described(&jar, "owner_pid").is_none_or(|p| p.is_empty())
    });
    nested.acts_nowhere(&nested.script, "own");
}

/// The same, its spyc killed before it told the jar what it holds, as in the
/// first moments of a tab on a slow machine: the jar can't say that it isn't
/// the outer pane's.
#[test]
fn a_script_in_a_jar_told_nothing_whose_spyc_ended_acts_nowhere() {
    let nested = nested(Starts::HeldScript, false);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    assert_ne!(jar, nested.outer_jar, "premise: a jar of its own");
    nested.inner_ends();
    eventually("the script's jar has no owner", || {
        described(&jar, "owner_pid").is_none_or(|p| p.is_empty())
    });
    let said = spyc_jar::client::describe(&jar).expect("premise: the jar answers");
    let told = |key: &str| said.iter().any(|(k, v)| k == key && !v.is_empty());
    assert!(!told("is") && !told("pane_id"), "premise: {said:?}");
    // Codex is told less: no context file, which names its own spyc.
    let codex = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.acts_nowhere(&nested.script, "untold");
    nested.acts_nowhere(&codex, "codex-untold");

    told_in_part(&nested.dirs, &jar);
    eventually("the script's jar has no owner again", || {
        described(&jar, "owner_pid").is_none_or(|p| p.is_empty())
    });
    assert_eq!(described(&jar, "pane_id"), None, "premise: not told which");
    nested.acts_nowhere(&nested.script, "in-part");
    nested.acts_nowhere(&codex, "codex-in-part");
}

/// While its spyc runs, a jar told nothing yet costs codex nothing.
#[test]
fn codex_in_a_script_in_a_jar_told_nothing_acts_in_its_own_project() {
    let nested = nested(Starts::HeldScript, false);
    let env = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.acts_in_its_own_project(&env);
}

/// The same, the call made before the jar has seen its spyc end: the jar names
/// that spyc still, and no other is taken in its place.
#[test]
fn a_script_in_a_jar_that_hasnt_seen_its_spyc_end_acts_nowhere() {
    let nested = nested(Starts::HeldScript, false);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    let leaving = nested.dirs.root.path().join(OWNER_LEAVING);
    mkfifo(&leaving);
    let inner = nested.inner_pid().to_string();
    nested.inner_ends();
    let codex = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.acts_nowhere(&nested.script, "early");
    nested.acts_nowhere(&codex, "codex-early");
    assert_eq!(described(&jar, "owner_pid"), Some(inner), "premise: unseen");
    let mut go_on = std::fs::OpenOptions::new()
        .write(true)
        .open(&leaving)
        .unwrap();
    go_on.write_all(b"!").unwrap();
    eventually("the script's jar has no owner", || {
        described(&jar, "owner_pid").is_none_or(|p| p.is_empty())
    });
    nested.acts_nowhere(&nested.script, "late");
}

/// Its own spyc runs, the jar told nothing yet, and the outer spyc has left by
/// `^d`. The jar names the inner spyc, which codex isn't told launched it, so
/// the outer session's spyc is judged too: not taken, by the jar's name.
#[test]
fn a_script_in_a_jar_told_nothing_whose_outer_spyc_left_never_acts_there() {
    let mut nested = nested(Starts::HeldScript, true);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    let codex = codex_entry::passed_by_codex(&nested.dirs, &nested.script);
    nested.outer_leaves();
    let inner = nested.inner_pid().to_string();
    assert_eq!(described(&jar, "owner_pid"), Some(inner), "premise: owned");
    assert_eq!(described(&jar, "pane_id"), None, "premise: told nothing");
    nested.acts_nowhere(&codex, "later");
    nested.acts_in_its_own_project(&nested.script);
}

/// Its own spyc runs, but its socket is gone: the outer spyc, whose socket the
/// environment names, isn't taken in its place.
#[test]
fn a_script_in_a_jar_whose_spyc_cannot_be_reached_acts_nowhere() {
    let nested = spyc_in_a_pane(true);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred tab");
    let socket = given(&nested.agent, "SPYC_MCP_SOCK").unwrap();
    assert_eq!(
        described(&jar, "owner_mcp").map(PathBuf::from).as_ref(),
        Some(&socket),
        "premise: the jar names its own spyc"
    );
    std::fs::remove_file(&socket).unwrap();
    nested.acts_nowhere(&nested.script, "own");
}

/// A `!` capture is told less than a script's tab: nothing of its own spyc
/// but its jar. Once the outer spyc has left, nothing says whether that jar is
/// its own or the outer pane's, so its agent's calls run nowhere.
#[test]
fn a_capture_whose_outer_spyc_left_never_acts_in_the_outer_project() {
    let mut nested = nested(Starts::Capture { jars: true }, true);
    let jar = given(&nested.script, "SPYC_JAR_SOCKET").expect("a jarred capture");
    assert_ne!(jar, nested.outer_jar, "premise: a jar of its own");
    nested.acts_in_its_own_project(&nested.script);
    nested.outer_leaves();
    nested.acts_nowhere(&nested.script, "later");
}

/// Without a jar, such a tab is told of no pane, as in a spyc that runs in
/// none, but of the jar it is in at last, by which `spyc attach` refuses.
#[test]
fn a_script_of_a_spyc_in_a_pane_with_no_jars_is_not_taken_for_the_outer_pane() {
    let nested = spyc_in_a_pane(false);
    let mut agents = proxy(&nested.dirs, &nested.script);
    let (made, reply) = create(&mut agents, 2, "own");
    assert_eq!(branches(&nested.outer_dir), ["main"], "{reply}");
    assert!(!made, "{reply}");
    let env = &nested.script;
    for name in ["SPYC_MCP_SOCK", "SPYC_PANE_ID"] {
        assert_eq!(given(env, name), None, "{name}");
    }
    let jar = given(env, "SPYC_JAR_SOCKET");
    assert_eq!(jar.as_ref(), Some(&nested.outer_jar));
}

/// Nor is a capture without a jar, which is told no context file of its own.
#[test]
fn a_capture_of_a_spyc_in_a_pane_with_no_jars_is_told_only_the_jar_it_is_in() {
    let nested = nested(Starts::Capture { jars: false }, false);
    let env = &nested.script;
    for name in ["SPYC_MCP_SOCK", "SPYC_PANE_ID", "SPYC_CONTEXT"] {
        assert_eq!(given(env, name), None, "{name}");
    }
    let jar = given(env, "SPYC_JAR_SOCKET");
    assert_eq!(jar.as_ref(), Some(&nested.outer_jar));
}
