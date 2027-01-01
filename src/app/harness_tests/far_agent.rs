//! An agent on another host, by its tab's own door here (`mcp::far`, #2182):
//! what it may call, for which tab, and what it learns of this machine. The
//! far side is this test, on the door's socket, as ssh would bring it; the
//! hosts' own ssh is `remote_tab/tools.rs`'s.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use serde_json::{Value, json};

use super::jar_start::short_dir;
use super::*;
use crate::config::remote_map::PathMap;
use crate::mcp::far::{Door, FarCaller};
use crate::mcp::test_support::Conn;
use crate::mcp_cmd::McpRequest;
use crate::pane::TabInfo;
use crate::pane::jar::remote::FarTab;
use crate::pane::tabs::AgentActivity;

mod repositories;

/// The tools a far agent may call, by name: a tool added to spyc is refused
/// until it is listed, here and in `mcp::far`.
const MAY_CALL: [&str; 12] = [
    "get_spyc_context",
    "report_status",
    "register_scope",
    "list_scopes",
    "release_scope",
    "wait_for_scope_clear",
    "get_file_content",
    "search_paths",
    "search_content",
    "git_status",
    "git_log",
    "git_diff",
];

/// Two tabs on hosts of their own in the project in view, and one of this
/// machine's in another project.
struct Far {
    app: App,
    base: PathBuf,
    /// The tab the door is for, and its neighbour.
    own: String,
    other: String,
    elsewhere: String,
    door: Door,
    requests: Receiver<McpRequest>,
}

fn with_far(test: impl FnOnce(&mut Far)) {
    let tmp = short_dir();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    for dir in ["state", "a", "b", "doors", "app/src", "secret"] {
        std::fs::create_dir_all(base.join(dir)).unwrap();
    }
    std::fs::write(base.join("app/src/a.rs"), "fn needle() {}\n").unwrap();
    std::fs::write(base.join("secret/key"), "needle in secret\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        let own = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(base.join("doors"), own).unwrap();
    }
    crate::state::with_state_root(&base.join("state"), || {
        let home = base.join("a");
        let mut app = App::test_app_in_jars(home.clone(), &tmp);
        let a = app.state.active;
        app.ready_test_project(a, &home);
        let b = app.add_test_project(&base.join("b"));
        let own = app.open_tab_in_project(a, &home);
        let other = app.open_tab_in_project(a, &home);
        let elsewhere = app.open_tab_in_project(b, &base.join("b"));
        for (id, host) in [(&own, "box"), (&other, "gpu")] {
            let tab = info(&mut app, id);
            *tab = TabInfo::new("claude", &home);
            tab.id.clone_from(id);
            tab.far = Some(FarTab::new(id, host, Some("/srv/app")));
        }
        let (tx, requests) = std::sync::mpsc::channel();
        let who = FarCaller {
            pane_id: own.clone(),
            host: "box".into(),
            cwd: Some("/srv/app".into()),
        };
        let door = Door::open(&base.join("doors/d.sock"), who, tx).unwrap();
        test(&mut Far {
            app,
            base,
            own,
            other,
            elsewhere,
            door,
            requests,
        });
    });
}

fn info<'a>(app: &'a mut App, id: &str) -> &'a mut TabInfo {
    let sets = app.runtime.every_tab_set_mut();
    let mut tabs = sets.flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut());
    let tab = tabs.find(|tab| tab.info.id == id).expect("the tab");
    &mut tab.info
}

/// Serve the loop's side of what doors send to `requests` until `client` is
/// done.
pub(super) fn serving<T: Send>(
    app: &mut App,
    requests: &Receiver<McpRequest>,
    client: impl FnOnce() -> T + Send,
) -> T {
    let mut ctx = RunCtx::for_test();
    std::thread::scope(|s| {
        let client = s.spawn(client);
        while !client.is_finished() {
            if let Ok(req) = requests.recv_timeout(Duration::from_millis(5)) {
                ctx.mcp_pending.push(req);
                app.drain_mcp_pending(&mut ctx);
            }
            // A wait is settled at its own deadline, which the loop's clock
            // would reach.
            let waits = app.runtime.scope_waiters.iter();
            if let Some(due) = waits.map(|w| w.deadline).max() {
                app.settle_scope_waiters(due, &mut ctx);
            }
        }
        client.join().expect("the client finishes")
    })
}

impl Far {
    fn map(&mut self, pairs: &[(&str, &str)]) {
        let pairs = pairs
            .iter()
            .map(|(there, here)| ((*there).to_string(), self.base.join(here)))
            .collect();
        let maps = &mut self.app.state.active_project_mut().config.remote.maps;
        maps.insert("box".into(), PathMap::new(pairs));
    }

    fn connect(&self) -> UnixStream {
        UnixStream::connect(self.base.join("doors/d.sock")).expect("the door is open")
    }

    fn serving<T: Send>(&mut self, client: impl FnOnce() -> T + Send) -> T {
        serving(&mut self.app, &self.requests, client)
    }

    /// The whole reply to one tool call.
    fn reply(&mut self, tool: &str, args: Value) -> Value {
        let mut conn = Conn::over(self.connect());
        let params = json!({ "name": tool, "arguments": args });
        self.serving(move || conn.call("tools/call", params))
    }

    /// A call that is answered: its text, parsed when it is JSON.
    fn call(&mut self, tool: &str, args: Value) -> Value {
        let reply = self.reply(tool, args);
        assert!(reply["result"]["isError"].is_null(), "{tool}: {reply}");
        let text = text_of(&reply);
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    }

    /// A call that is refused: why.
    fn refused(&mut self, tool: &str, args: Value) -> String {
        let reply = self.reply(tool, args);
        assert_eq!(reply["result"]["isError"], true, "{tool} ran: {reply}");
        let why = text_of(&reply);
        self.shows_nothing_here(&why);
        why
    }

    /// `said` names no path of this machine's.
    fn shows_nothing_here(&self, said: &str) {
        let here = self.base.to_str().unwrap();
        assert!(!said.contains(here), "a path of this machine's: {said}");
    }

    /// The dot of the tab `id`, as the loop settles it.
    fn dot(&mut self, id: &str) -> AgentActivity {
        let now = self.app.view.started_at;
        self.app.settle_agent_activity(now, &mut RunCtx::for_test());
        info(&mut self.app, id).activity
    }

    fn claims(&self) -> Vec<(u64, String)> {
        let claims = self.app.state.scope_registry.iter();
        claims.map(|c| (c.id, c.paths.join(" "))).collect()
    }
}

fn text_of(reply: &Value) -> String {
    let text = reply["result"]["content"][0]["text"].as_str();
    text.unwrap_or_else(|| panic!("{reply}")).to_string()
}

/// What isn't listed is refused, spyc's own requests to a spyc included, and
/// changes nothing; the catalogue shows the listed tools and no other.
#[test]
fn a_far_agent_is_refused_what_isnt_listed() {
    with_far(|far| {
        far.map(&[("/srv/app", "app")]);
        let all = crate::mcp::tool_schemas::tools();
        let mut names: Vec<String> = all["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        for listed in MAY_CALL {
            assert!(names.iter().any(|n| n == listed), "{listed} is no tool");
        }
        names.push("a_tool_added_later".into());
        let before = far.app.state.cur().listing.dir.clone();
        for name in names.iter().filter(|n| !MAY_CALL.contains(&n.as_str())) {
            let args = json!({ "path": "/srv/app", "branch": "x", "all": true, "patterns": ["*"] });
            let why = far.refused(name, args);
            assert!(why.contains("isn't for an agent on another host"), "{why}");
        }
        assert_eq!(far.app.state.cur().listing.dir, before);
        assert!(far.app.state.cur().picks.is_empty());

        let mut conn = Conn::over(far.connect());
        let (shown, answered) = far.serving(move || {
            let shown = conn.call("tools/list", json!({}));
            let mut answered = Vec::new();
            for method in [
                "resources/read",
                "spyc/behind",
                "spyc/detach",
                "spyc/holds",
                "spyc/release",
                "spyc/shutdown",
                "spyc/statusline",
                "spyc/unwritten",
                "spyc/upgrade",
                "added/later",
            ] {
                let reply = conn.call(method, json!({ "uri": "spyc://context" }));
                if reply.get("error").is_none() {
                    answered.push(method);
                }
            }
            (shown, answered)
        });
        assert_eq!(answered, Vec::<&str>::new());
        let shown: Vec<&str> = shown["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(shown, listed_in_order(&all));
        assert!(!far.app.state.should_quit);
    });
}

/// [`MAY_CALL`] in the catalogue's order.
fn listed_in_order(all: &Value) -> Vec<&str> {
    let names = all["tools"].as_array().unwrap().iter();
    let names = names.map(|tool| tool["name"].as_str().unwrap());
    names.filter(|n| MAY_CALL.contains(n)).collect()
}

/// A report moves the dot of the door's own tab, whatever the far side names
/// as it connects; one naming another tab, of this project or another's, is
/// refused.
#[test]
fn a_far_agent_reports_for_its_own_tab_alone() {
    with_far(|far| {
        let (own, other, elsewhere) = (far.own.clone(), far.other.clone(), far.elsewhere.clone());
        let mut conn = Conn::over(far.connect());
        let claimed = other.clone();
        far.serving(move || {
            conn.initialize_with(json!({ "spyc/paneId": claimed, "spyc/cwd": "/" }));
            conn.tool("report_status", json!({ "status": "blocked" }))
        });
        assert_eq!(far.dot(&own), AgentActivity::Blocked);
        for named in [&other, &elsewhere] {
            let args = json!({ "status": "done", "pane_id": named });
            far.refused("report_status", args);
            assert!(info(&mut far.app, named).last_reported.is_none());
        }
        for number in [2, 9] {
            far.refused("report_status", json!({ "status": "done", "pane": number }));
        }
        assert!(info(&mut far.app, &other).last_reported.is_none());
        // Its own, as its hook names it.
        let args = json!({ "status": "done", "pane_id": own, "pane": 1 });
        far.call("report_status", args);
        assert_eq!(far.dot(&own), AgentActivity::Done);
    });
}

/// What a far hook says of its own machine's files is no fact of this one's:
/// the tab takes no conversation, Claude home or credential from it.
#[test]
fn a_far_report_pins_nothing_of_this_machines() {
    with_far(|far| {
        let own = far.own.clone();
        far.call(
            "report_status",
            json!({
                "status": "working",
                "pane_id": own,
                "session_id": "../../../etc/passwd",
                "claude_home": "/etc",
                "claude_credential": "ApiKey",
                "hook_event": { "hook_event_name": "UserPromptSubmit" },
            }),
        );
        assert_eq!(far.dot(&own), AgentActivity::Working);
        let info = info(&mut far.app, &own);
        assert_eq!(info.live_session_id, None);
        assert_eq!(info.claude_home, None);
        assert!(info.claude_credential.is_none());
    });
}

/// Its claims are its own tab's: it lists and releases no other's, and learns
/// of another's only the paths the map gives.
#[test]
fn a_far_agents_claims_are_its_own_tabs() {
    with_far(|far| {
        far.map(&[("/srv/app", "app")]);
        let (other, base) = (far.other.clone(), far.base.clone());
        let theirs = far
            .app
            .execute_mcp_command(crate::mcp_cmd::McpCommand::RegisterScope {
                pane_id: Some(other),
                pane: None,
                paths: vec![
                    base.join("app/src/a.rs").display().to_string(),
                    base.join("secret/key").display().to_string(),
                ],
                intent: "merging".into(),
                pr: Some("private#7".into()),
                note: None,
            });
        assert!(matches!(theirs, crate::mcp_cmd::McpResponse::Ok { .. }));
        let paths = json!(["/srv/app/src/a.rs"]);
        let args = json!({ "paths": paths, "intent": "editing", "note": "mine" });
        let made = far.call("register_scope", args);
        assert_eq!(
            made["conflicting_merges"],
            json!([{ "paths": ["/srv/app/src/a.rs"], "not_shown": 1 }])
        );
        let own = made["claim_id"].as_u64().expect("an id");
        let listed = far.call("list_scopes", json!({}));
        assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
        assert_eq!(listed[0]["paths"], paths, "{listed}");
        let waited = far.call(
            "wait_for_scope_clear",
            json!({ "paths": paths, "timeout_ms": 1 }),
        );
        assert_eq!(waited["outcome"], "timed_out", "{waited}");
        assert!(!waited.to_string().contains("private"), "{waited}");
        far.shows_nothing_here(&waited.to_string());

        let theirs = far.claims()[0].0;
        far.refused("release_scope", json!({ "id": theirs }));
        assert_eq!(far.claims().len(), 2, "another tab's claim went");
        far.call("release_scope", json!({ "id": own }));
        assert_eq!(far.claims().len(), 1);
    });
}

/// A tab can't fill the registry, which every wait goes through.
#[test]
fn a_far_agents_claims_are_bounded() {
    with_far(|far| {
        let many: Vec<String> = (0..33).map(|n| format!("src/{n}")).collect();
        let claim = |paths: Value| json!({ "paths": paths, "intent": "merging" });
        far.refused("register_scope", claim(json!(many)));
        far.refused("register_scope", claim(json!(["x".repeat(300)])));
        // Two sets, as the same set again renews the claim made with it.
        for set in [&many[..32], &many[1..]] {
            far.call("register_scope", claim(json!(set)));
        }
        let why = far.refused("register_scope", claim(json!(["one/more"])));
        assert!(why.contains("Release a claim"), "{why}");
        assert_eq!(far.claims().len(), 2);
    });
}

/// With no map nothing of this machine's is read, and the refusal says what
/// would allow it.
#[test]
fn without_a_map_a_far_agent_reads_nothing() {
    with_far(|far| {
        let app = far.base.join("app").display().to_string();
        for (tool, args) in [
            ("search_paths", json!({ "query": "a" })),
            ("search_content", json!({ "pattern": "needle" })),
            ("git_status", json!({})),
            ("git_log", json!({})),
            ("git_diff", json!({})),
        ] {
            for root in [json!(null), json!("/srv/app"), json!("/"), json!(app)] {
                let mut args = args.clone();
                args["root"] = root.clone();
                let reply = far.reply(tool, args);
                let why = text_of(&reply);
                assert_eq!(reply["result"]["isError"], true, "{tool} {root}: {why}");
                assert!(why.contains("[remote.hosts.box]"), "{why}");
            }
        }
        let why = far.refused("get_file_content", json!({ "path": "src/a.rs" }));
        assert!(why.contains("`map`"), "{why}");
    });
}

/// An argument a tool doesn't take is refused with those it does, as a local
/// agent's is. A report's names are let by: a hook there sends its own.
#[test]
fn a_far_agent_is_told_of_an_argument_the_tool_doesnt_take() {
    with_far(|far| {
        far.map(&[("/srv/app", "app")]);
        for (tool, args, name, meant) in [
            ("git_diff", json!({ "path": "src" }), "path", "paths"),
            ("search_paths", json!({ "qurey": "a" }), "qurey", "query"),
            ("list_scopes", json!({ "all": true }), "all", "no arguments"),
        ] {
            let why = far.refused(tool, args);
            assert!(why.contains(&format!("`{name}`")), "{tool}: {why}");
            assert!(why.contains(meant), "{tool}: {why}");
        }
        far.call("list_scopes", json!({ "_meta": {} }));
        let report = json!({ "status": "working", "a_later_hooks_own": 1 });
        far.call("report_status", report);
    });
}

/// The map's directories are read as the host's, and nothing beside them:
/// by a path that climbs, a link that leads out, one of this machine's own
/// or a repository's configuration.
#[test]
fn a_far_agent_reads_what_the_map_gives_alone() {
    with_far(|far| {
        far.map(&[("/srv/app", "app")]);
        std::os::unix::fs::symlink(far.base.join("secret"), far.base.join("app/out")).unwrap();
        std::fs::create_dir(far.base.join("app/.git")).unwrap();
        std::fs::write(far.base.join("app/.git/config"), "needle password\n").unwrap();

        for path in ["src/a.rs", "/srv/app/src/a.rs"] {
            let text = far.call("get_file_content", json!({ "path": path }));
            assert_eq!(text, "fn needle() {}\n", "{path}");
        }
        let found = far.call("search_paths", json!({ "query": "a.rs" }));
        assert_eq!(found, json!(["src/a.rs"]));
        let args = json!({ "pattern": "needle", "root": "/srv/app/src" });
        let hits = far.call("search_content", args);
        assert_eq!(hits[0]["path"], "a.rs", "{hits}");
        let hits = far.call("search_content", json!({ "pattern": "needle" }));
        assert_eq!(hits.as_array().map(Vec::len), Some(1), "{hits}");
        let file = far.base.join("app/src/a.rs");
        let away = crate::fs::not_here::stand_in::NotHere::of(&file);
        let hits = far.call("search_content", json!({ "pattern": "needle" }));
        let passed = json!([{ "not_on_this_mac": { "files": 1, "folders": 0 } }]);
        assert_eq!(hits, passed, "it isn't downloaded");
        drop(away);

        let here = far.base.join("app/src/a.rs").display().to_string();
        for path in [
            "../secret/key",
            "/srv/app/../secret/key",
            "out/key",
            "/srv/app/out/key",
            "/srv/other",
            "/srv/app/nothing",
            ".git/config",
            "/etc/hosts",
        ] {
            far.refused("get_file_content", json!({ "path": path }));
        }
        let reply = far.reply("get_file_content", json!({ "path": here }));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        for root in ["/srv/app/out", "/srv", "/", "/srv/app/.git"] {
            far.refused(
                "search_content",
                json!({ "pattern": "needle", "root": root }),
            );
        }
        let why = far.refused("search_content", json!({ "pattern": "(" }));
        assert!(why.contains("regex"), "{why}");
    });
}

/// git answers for a repository the map gives whole, and not for one it gives a
/// part of, whose other files it would name.
#[test]
fn a_far_agents_git_stays_in_a_mapped_repository() {
    with_far(|far| {
        let run_git = crate::git::test_support::run_git;
        let repo = far.base.join("app");
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);
        std::fs::write(repo.join("beside"), "x").unwrap();

        far.map(&[("/srv/app", "app")]);
        let status = far.call("git_status", json!({}));
        assert!(status.to_string().contains("beside"), "{status}");
        let log = far.call("git_log", json!({ "root": "/srv/app/src" }));
        assert_eq!(log[0]["subject"], "v1", "{log}");
        far.refused("git_diff", json!({ "base": "no/such" }));

        far.map(&[("/srv/app", "app/src")]);
        for tool in ["git_status", "git_log", "git_diff"] {
            let why = far.refused(tool, json!({}));
            assert!(why.contains("a part of this repository"), "{why}");
        }
    });
}

/// A link in a mapped repository shows as the link it is, as git has it, never
/// as what it leads to: one git doesn't know, one a branch committed, and one
/// put in a directory's place.
#[test]
fn a_far_agents_diff_follows_no_link() {
    use std::os::unix::fs::symlink;
    with_far(|far| {
        let run_git = crate::git::test_support::run_git;
        let (repo, secret) = (far.base.join("app"), far.base.join("secret"));
        std::fs::create_dir(repo.join("conf")).unwrap();
        std::fs::write(repo.join("conf/key"), "ours\n").unwrap();
        run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "v1"]);
        symlink("../secret/key", repo.join("committed")).unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-q", "-m", "v2"]);
        symlink("../secret/key", repo.join("untracked")).unwrap();
        std::fs::remove_dir_all(repo.join("conf")).unwrap();
        symlink(&secret, repo.join("conf")).unwrap();

        far.map(&[("/srv/app", "app")]);
        for args in [
            json!({}),
            json!({ "unstaged": true }),
            json!({ "base": "HEAD~1" }),
            json!({ "paths": ["untracked"] }),
            json!({ "paths": ["conf/key"] }),
        ] {
            let patch = far.call("git_diff", args.clone());
            let patch = patch.as_str().expect("a patch");
            assert!(!patch.contains("needle in secret"), "{args}: {patch}");
            assert!(!patch.is_empty(), "{args}: nothing was compared");
        }
        let patch = far.call("git_diff", json!({ "paths": ["untracked"] }));
        assert!(patch.to_string().contains("+../secret/key"), "{patch}");
        let patch = far.call("git_diff", json!({ "paths": ["conf/key"] }));
        assert!(patch.as_str().unwrap().contains("\n-ours"), "{patch}");
    });
}

/// A patch nobody takes keeps its place among the tab's reads until it has gone
/// out, so readers that stall hold two of them at the most.
#[test]
fn a_far_agents_stalled_patches_are_two_at_the_most() {
    with_far(|far| {
        let repo = far.base.join("app");
        crate::git::test_support::run_git(&repo, &["init", "-q", "--initial-branch=main"]);
        // More than a socket holds unread.
        let line = format!("{}\n", "x".repeat(99));
        std::fs::write(repo.join("large"), line.repeat(20_000)).unwrap();
        far.map(&[("/srv/app", "app")]);
        let mut stalled = [far.connect(), far.connect()];
        far.serving(|| {
            let params = json!({ "name": "git_diff", "arguments": {} });
            let call =
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
            let call = call.to_string();
            for stream in &mut stalled {
                write!(stream, "Content-Length: {}\r\n\r\n{call}", call.len()).unwrap();
                // Its answer is on the way: the read itself is over.
                std::io::Read::read_exact(stream, &mut [0; 1]).unwrap();
            }
        });
        let why = far.refused("git_diff", json!({}));
        assert!(why.contains("reads under way"), "{why}");
    });
}

/// A far agent can't feel out this machine's paths by what a pattern meets: a
/// relative one holds no wildcard, and so meets no absolute path.
#[test]
fn a_far_agents_patterns_meet_no_path_it_cant_name() {
    with_far(|far| {
        let claim = crate::mcp_cmd::McpCommand::RegisterScope {
            pane_id: Some(far.other.clone()),
            pane: None,
            paths: vec![far.base.join("secret/key").display().to_string()],
            intent: "merging".into(),
            pr: None,
            note: None,
        };
        far.app.execute_mcp_command(claim);
        for pattern in ["*", "*secret*", "?*", "[/]*", "src/*"] {
            let paths = json!([pattern]);
            let wait = json!({ "paths": paths, "timeout_ms": 1 });
            let why = far.refused("wait_for_scope_clear", wait);
            assert!(why.contains("whole path"), "{why}");
            let args = json!({ "paths": paths, "intent": "merging" });
            far.refused("register_scope", args);
        }
        let wait = json!({ "paths": ["/*", "src/a.rs"], "timeout_ms": 1 });
        let waited = far.call("wait_for_scope_clear", wait);
        assert_eq!(waited["outcome"], "cleared", "{waited}");
    });
}

/// A path that spells a host is no far agent's to give: spyc keeps a claim of
/// another host's file by such a name, and would tell of it.
#[test]
fn a_far_agents_claim_spells_no_other_host() {
    with_far(|far| {
        let claim = crate::mcp_cmd::McpCommand::RegisterScope {
            pane_id: Some(far.other.clone()),
            pane: None,
            paths: vec!["gpu:/srv/app/x".into()],
            intent: "merging".into(),
            pr: None,
            note: None,
        };
        far.app.execute_mcp_command(claim);
        for path in ["gpu:/srv/app/x", "nobody:/x", "box:/srv/app/x", "a/gpu:/x"] {
            let wait = json!({ "paths": [path], "timeout_ms": 1 });
            let why = far.refused("wait_for_scope_clear", wait);
            assert!(why.contains("spells a host"), "{why}");
            let args = json!({ "paths": ["src/a.rs", path], "intent": "merging" });
            far.refused("register_scope", args);
        }
        assert_eq!(far.claims().len(), 1);
        // A colon in a name is no host's, and a whole path is this one's own.
        let args = json!({ "paths": ["a:b.rs", "/srv/gpu:/x"], "intent": "editing" });
        far.call("register_scope", args);
    });
}

/// A host's reports, however many, notify at most once in a few seconds for
/// one tab: the first at once, the rest joined into one that says how the tab
/// stands then. Turns that change no faster each notify, as a local tab's do.
#[test]
fn a_far_tabs_notifications_are_joined() {
    with_far(|far| {
        let (own, other) = (far.own.clone(), far.other.clone());
        let start = far.app.view.started_at;
        let report = |far: &mut Far, id: &str, status: &str| {
            let command = crate::mcp_cmd::McpCommand::ReportStatus {
                pane_id: Some(id.to_string()),
                pane: None,
                status: status.into(),
                ttl_ms: None,
                note: None,
                session_id: None,
                claude_home: None,
                claude_credential: None,
                hook_event: None,
            };
            far.app.execute_mcp_command(command);
        };
        let mut ctx = RunCtx::for_test();
        let mut said = |far: &mut Far, at_ms: u64| {
            let now = start + Duration::from_millis(at_ms);
            let (_, effects) = far.app.settle_agent_activity(now, &mut ctx);
            let notes = effects.into_iter().filter_map(|fx| match fx {
                Effect::Notify { system, osc9, .. } => Some(format!("{system:?} {osc9:?}")),
                _ => None,
            });
            (notes.collect::<Vec<_>>(), ctx.scheduler.next())
        };
        let mut all = Vec::new();
        for n in 0..=60 {
            report(far, &own, if n % 2 == 0 { "blocked" } else { "done" });
            all.extend(said(far, n * 100).0);
        }
        assert_eq!(all.len(), 2, "in six seconds: {all:?}");

        // The other tab's are its own.
        report(far, &other, "blocked");
        assert_eq!(said(far, 6_100).0.len(), 1);

        // What was held is said once, as the tab stands, and the loop wakes
        // for it.
        report(far, &own, "done");
        let (notes, wakes) = said(far, 6_200);
        assert_eq!(notes, Vec::<String>::new());
        let due = wakes.expect("the loop wakes for what is held");
        assert!(due <= start + Duration::from_secs(12), "{due:?}");
        let (notes, _) = said(far, 12_000);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("done"), "{notes:?}");
        assert_eq!(said(far, 18_000).0, Vec::<String>::new(), "said twice");

        // One the agent has gone on from isn't said.
        for (at, status, heard) in [
            (30_000, "blocked", 1),
            (40_000, "done", 1),
            (41_000, "blocked", 0),
            (42_000, "working", 0),
            (50_000, "working", 0),
        ] {
            report(far, &own, status);
            assert_eq!(said(far, at).0.len(), heard, "at {at}");
        }
    });
}

/// A remote tab has one wait at a time in the loop, whichever door it came by:
/// a link that drops and comes back leaves none behind. A local tab's agents
/// may each have one.
#[test]
fn a_far_agents_new_wait_ends_its_last() {
    use crate::mcp_cmd::McpCommand;
    with_far(|far| {
        let (own, other) = (far.own.clone(), far.other.clone());
        info(&mut far.app, &other).far = None;
        for (id, path) in [(&other, "x"), (&own, "y")] {
            let claim = McpCommand::RegisterScope {
                pane_id: Some(id.clone()),
                pane: None,
                paths: vec![path.into()],
                intent: "merging".into(),
                pr: None,
                note: None,
            };
            far.app.execute_mcp_command(claim);
        }
        let mut wait = |id: &String, path: &str| {
            let (reply, answer) = std::sync::mpsc::channel();
            let paths = vec![path.to_string()];
            far.app
                .handle_scope_wait(Some(id.clone()), None, paths, 600_000, reply, None);
            (answer, far.app.runtime.scope_waiters.len())
        };
        let (first, _held) = wait(&own, "x");
        let (_second, waiting) = wait(&own, "x");
        assert_eq!(waiting, 1, "the first wait stayed");
        let ended = first.try_recv();
        assert_eq!(
            ended.err(),
            Some(std::sync::mpsc::TryRecvError::Disconnected)
        );
        let _local = (wait(&other, "y"), wait(&other, "y"));
        assert_eq!(far.app.runtime.scope_waiters.len(), 3);
    });
}

/// Its context is its own tab, its host and what it may read, and nothing of
/// what the user looks at.
#[test]
fn a_far_agents_context_is_its_own_tab() {
    with_far(|far| {
        far.map(&[("/srv/app", "app")]);
        let said = far.call("get_spyc_context", json!({}));
        assert_eq!(said["pane"]["id"], far.own.as_str(), "{said}");
        assert_eq!(said["pane"]["host"], "box", "{said}");
        assert_eq!(said["pane"]["cwd"], "/srv/app", "{said}");
        assert_eq!(said["readable"], json!(["/srv/app"]), "{said}");
        let keys: Vec<_> = said.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["pane", "readable"]);
        far.shows_nothing_here(&said.to_string());
    });
}

/// A door whose tab has closed answers nothing for any other, and one that
/// closes takes its connections and its socket with it.
#[test]
fn a_far_agents_door_goes_with_its_tab() {
    with_far(|far| {
        let (own, active) = (far.own.clone(), far.app.state.active);
        far.app.as_project(active, |app| {
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .tabs_mut()
                .iter_mut()
                .find(|tab| tab.info.id == own)
                .unwrap()
                .info
                .id = "gone".into();
        });
        for (tool, args) in [
            ("get_spyc_context", json!({})),
            ("report_status", json!({ "status": "done" })),
            (
                "register_scope",
                json!({ "paths": ["a"], "intent": "editing" }),
            ),
            ("search_paths", json!({ "query": "a" })),
        ] {
            far.refused(tool, args);
        }
        assert_eq!(far.claims(), vec![]);
        let mut waiting = Conn::over(far.connect());
        far.serving(|| waiting.call("ping", json!({})));
        let socket = far.base.join("doors/d.sock");
        let (tx, _) = std::sync::mpsc::channel();
        let who = FarCaller {
            pane_id: String::new(),
            host: String::new(),
            cwd: None,
        };
        let spare = Door::open(&far.base.join("doors/e.sock"), who, tx).unwrap();
        drop(std::mem::replace(&mut far.door, spare));
        assert!(waiting.has_ended(), "its connection outlived the door");
        assert!(!socket.exists(), "its socket outlived the door");
    });
}

/// A stalled peer, one that sends what is no message, a huge one and more
/// connections than a tab may hold: each costs its own tab alone, the loop
/// hears nothing of it, and a good connection is answered once there is room.
#[test]
fn a_hostile_far_side_costs_the_loop_nothing() {
    with_far(|far| {
        let flash = far.app.flash_text().map(str::to_string);
        let mut held = Vec::new();
        for start in ["", "Content-Length: 10", "Content-Length: 1000\r\n\r\nhalf"] {
            let mut stream = far.connect();
            stream.write_all(start.as_bytes()).unwrap();
            held.push(stream);
        }
        for whole in [
            "Content-Length: 99999999999\r\n\r\n".to_string(),
            "Content-Length: 2000000\r\n\r\n".to_string(),
            "no frame\r\n\r\n".to_string(),
            "{\"jsonrpc\":\"2.0\"}\n".to_string(),
            "x".repeat(100_000),
        ] {
            let mut stream = far.connect();
            // It may close before all of it is written.
            let _ = stream.write_all(whole.as_bytes());
            let what = &whole[..whole.len().min(40)];
            assert!(ends(&mut stream), "still open after {what:?}");
        }
        // Up to the most a tab may hold, then one more.
        while held.len() < 16 {
            let mut conn = Conn::over(far.connect());
            far.serving(|| conn.call("ping", json!({})));
            held.push(conn.into_stream());
        }
        assert!(ends(&mut far.connect()), "one past the most was held");
        assert!(far.requests.try_recv().is_err(), "the loop was told");
        held.clear();
        let mut patience = crate::patience::Patience::new("room for a connection");
        loop {
            let mut stream = far.connect();
            let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
            let _ = write!(stream, "Content-Length: {}\r\n\r\n{ping}", ping.len());
            let mut first = [0; 1];
            if matches!(std::io::Read::read(&mut stream, &mut first), Ok(1)) {
                break;
            }
            patience.tick(String::new);
        }
        assert_eq!(far.app.flash_text(), flash.as_deref(), "it was said");
    });
}

/// Whether the other side closes `stream`, with nothing said first.
fn ends(stream: &mut UnixStream) -> bool {
    // macOS sets no option of a socket whose other side has closed.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let read = std::io::Read::read(stream, &mut [0; 16]);
    match read {
        Ok(n) => n == 0,
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
    }
}

/// A door's socket is this user's alone, and one in a directory others may
/// enter isn't opened.
#[test]
fn a_door_is_this_users_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    with_far(|far| {
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&far.base.join("doors/d.sock")), 0o600);
        let open = far.base.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (tx, _) = std::sync::mpsc::channel();
        let who = FarCaller {
            pane_id: far.own.clone(),
            host: "box".into(),
            cwd: None,
        };
        assert!(Door::open(&open.join("d.sock"), who, tx).is_err());
    });
}
