use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Gate, RemotePane, gate, translated_back};
use crate::config::remote_map::PathMap;

fn pane(map: &[(&str, &str)]) -> RemotePane {
    RemotePane {
        host: "buildbox".into(),
        map: PathMap::new(
            map.iter()
                .map(|(there, here)| ((*there).to_string(), PathBuf::from(here)))
                .collect(),
        ),
    }
}

fn call(name: &str, args: Value) -> Value {
    json!({"name": name, "arguments": args})
}

fn refused(g: Gate) -> String {
    match g {
        Gate::Refuse(why) => why,
        Gate::Pass(p) => panic!("served: {p}"),
    }
}

fn served(g: Gate) -> Value {
    match g {
        Gate::Pass(p) => p,
        Gate::Refuse(why) => panic!("refused: {why}"),
    }
}

/// Every worktree tool is refused for a remote tab, saying where it runs,
/// with a map or without.
#[test]
fn a_remote_tabs_worktree_tools_are_refused() {
    for map in [&[][..], &[("/srv", "/Users/me/srv")][..]] {
        for name in [
            "list_worktrees",
            "create_worktree",
            "open_worktree",
            "claim_worktree",
            "release_worktree",
            "remove_worktree",
            "clean_worktree",
        ] {
            let why = refused(gate(
                &call(name, json!({"path": "/srv/x"})),
                &pane(map),
                || None,
            ));
            assert!(why.contains(name) && why.contains("buildbox"), "{why}");
        }
    }
}

/// With no map, each search and git tool is refused with a message naming
/// the map to add; the tools that read nothing of this machine's go on.
#[test]
fn without_a_map_the_search_and_git_tools_are_refused_naming_it() {
    for name in [
        "search_paths",
        "search_content",
        "get_file_content",
        "git_status",
        "git_log",
        "git_diff",
    ] {
        let why = refused(gate(
            &call(name, json!({"root": "/srv/app"})),
            &pane(&[]),
            || None,
        ));
        assert!(
            why.contains("[remote.hosts.buildbox]") && why.contains("map"),
            "{why}"
        );
    }
    for name in ["report_status", "list_scopes", "register_scope"] {
        let params = call(name, json!({"status": "working"}));
        assert_eq!(served(gate(&params, &pane(&[]), || None)), params);
    }
}

/// Through the map, a root there and an absolute path there go in as the
/// same checkout here; with no root the tab's cwd there is the root; a path
/// outside every root is refused naming the roots.
#[test]
fn the_map_takes_a_remote_tabs_paths_to_the_checkout_here() {
    let p = pane(&[("/srv/app", "/Users/me/app")]);
    let args = served(gate(
        &call(
            "search_content",
            json!({"pattern": "x", "root": "/srv/app/src"}),
        ),
        &p,
        || None,
    ));
    assert_eq!(args["arguments"]["root"], "/Users/me/app/src");
    assert_eq!(args["arguments"]["pattern"], "x");
    let args = served(gate(&call("git_status", json!({})), &p, || {
        Some("/srv/app".into())
    }));
    assert_eq!(args["arguments"]["root"], "/Users/me/app");
    let args = served(gate(
        &call("get_file_content", json!({"path": "/srv/app/README.md"})),
        &p,
        || Some("/srv/app".into()),
    ));
    assert_eq!(args["arguments"]["path"], "/Users/me/app/README.md");
    let why = refused(gate(
        &call("search_paths", json!({"root": "/etc"})),
        &p,
        || None,
    ));
    assert!(why.contains("/etc") && why.contains("/srv/app"), "{why}");
    let why = refused(gate(&call("git_log", json!({})), &p, || {
        Some("/home/me".into())
    }));
    assert!(why.contains("/home/me"), "{why}");
    let why = refused(gate(&call("git_log", json!({})), &p, || None));
    assert!(why.contains("cwd"), "{why}");
}

/// The answer's paths under a checkout here go back as the host's, inside
/// a tool's JSON text; text that isn't JSON, and paths outside, are left.
#[test]
fn the_answers_paths_go_back_as_the_hosts() {
    let p = pane(&[("/srv/app", "/Users/me/app")]);
    let text = json!({"root": "/Users/me/app", "files": ["/Users/me/app/a.rs", "b.rs", "/tmp/c"]});
    let frame = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text.to_string()}]}});
    let back: Value = serde_json::from_str(&translated_back(&frame.to_string(), &p.map)).unwrap();
    let inner: Value =
        serde_json::from_str(back["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        inner,
        json!({"root": "/srv/app", "files": ["/srv/app/a.rs", "b.rs", "/tmp/c"]})
    );
    let plain = json!({"jsonrpc": "2.0", "id": 2, "result": {"content": [{"type": "text", "text": "diff /Users/me/app/a"}]}});
    assert_eq!(
        translated_back(&plain.to_string(), &p.map),
        plain.to_string()
    );
}
