//! #1977: every string an MCP answer carries that spyc didn't write reaches
//! the agent cleaned. A tab's label, a scope claim's note and PR, and a
//! file's, a branch's and a commit's text each hold a C1 control, a bidi
//! override and a zero-width space, and are read back through each tool over
//! the wire. Where they are stored they stay as given.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::git::test_support::run_git;
use crate::mcp::test_support::Conn;

/// A C1 CSI, a bidi override, a zero-width space and an escape, as a
/// program, another agent or a file's name can carry them.
const HOSTILE: &str = "\u{9b}31m\u{202e}\u{200b}\u{1b}[2Jevil";

/// The same, as git takes it in a branch's or an author's name, which holds
/// no ASCII control.
const HOSTILE_NAME: &str = "b\u{9b}\u{202e}\u{200b}evil";

/// A character an answer never holds as itself.
fn raw(c: char) -> bool {
    c.is_control() || spyc_jar::clean::unseen(c)
}

/// Every string in `answer`, its keys included.
fn strings(answer: &Value, out: &mut Vec<String>) {
    match answer {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(fields) => {
            for (key, value) in fields {
                out.push(key.clone());
                strings(value, out);
            }
        }
        _ => {}
    }
}

/// What is wrong with `tool`'s `answer`: a string holding a raw character,
/// or none holding the hostile text escaped, which would make the check empty.
fn faults(tool: &str, answer: &Value) -> Vec<String> {
    let mut all = Vec::new();
    strings(answer, &mut all);
    let mut out: Vec<String> = all
        .iter()
        .filter(|text| text.chars().any(raw))
        .map(|text| format!("{tool} answers raw: {text:?}"))
        .collect();
    if out.is_empty() && !all.iter().any(|text| text.contains(r"\u{202e}")) {
        out.push(format!("premise: {tool} carries no hostile text: {answer}"));
    }
    out
}

/// A repo whose branch, commit, author and files carry hostile text, with a
/// linked worktree, open in a project with two `cat` tabs labelled with it.
struct Hostile {
    app: App,
    repo: PathBuf,
    linked: PathBuf,
    panes: Vec<String>,
}

fn with_hostile(test: impl FnOnce(&mut Hostile)) {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let (state_dir, repo) = (base.join("state"), base.join("repo"));
    for dir in [&state_dir, &repo] {
        std::fs::create_dir_all(dir).unwrap();
    }
    run_git(
        &repo,
        &["init", "-q", &format!("--initial-branch={HOSTILE_NAME}")],
    );
    std::fs::write(
        repo.join(format!("{HOSTILE}.txt")),
        format!("needle {HOSTILE}\n"),
    )
    .unwrap();
    run_git(&repo, &["add", "."]);
    run_git(
        &repo,
        &[
            "commit",
            "-q",
            "-m",
            &format!("subject {HOSTILE}"),
            &format!("--author={HOSTILE_NAME} <a@example.com>"),
        ],
    );
    std::fs::write(repo.join(format!("new {HOSTILE}.txt")), "").unwrap();
    let linked = base.join("linked");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            &linked.display().to_string(),
        ],
    );
    crate::state::with_state_root(&state_dir, || {
        let mut app = App::test_app(repo.clone());
        let project = app.state.active;
        app.ready_test_project(project, &repo);
        let mut panes = Vec::new();
        for _ in 0..2 {
            panes.push(app.open_tab_in_project(project, &repo));
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_info_mut().relabel(HOSTILE);
        }
        app.state.session_name = Some(HOSTILE.into());
        app.write_context();
        test(&mut Hostile {
            app,
            repo,
            linked,
            panes,
        });
    });
}

impl Hostile {
    /// Drive `client` over one real connection, its commands served by the
    /// loop's own drain, worktree jobs landed and scope waits settled.
    fn wire<T: Send>(&mut self, client: impl FnOnce(&mut Conn) -> T + Send) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut conn = Conn::open(self.app.view.project().context_path.clone(), tx);
        let mut ctx = RunCtx::for_test();
        let app = &mut self.app;
        std::thread::scope(|s| {
            let client = s.spawn(move || client(&mut conn));
            while !client.is_finished() {
                if let Ok(req) = rx.recv_timeout(Duration::from_millis(5)) {
                    ctx.mcp_pending.push(req);
                    app.drain_mcp_pending(&mut ctx);
                }
                app.apply_worktree_outcomes();
                // A parked scope wait is settled at its own deadline, which
                // the loop's clock would reach.
                let due = app.runtime.scope_waiters.iter().map(|w| w.deadline).max();
                if let Some(due) = due {
                    app.settle_scope_waiters(due, &mut ctx);
                }
            }
            while let Ok(req) = rx.try_recv() {
                ctx.mcp_pending.push(req);
                app.drain_mcp_pending(&mut ctx);
            }
            client.join().expect("the client finishes")
        })
    }

    /// The answers tab `pane`'s agent gets to `calls`, each by its tool.
    fn answers(&mut self, pane: usize, calls: Vec<(&'static str, Value)>) -> Vec<(String, Value)> {
        let pane = self.panes[pane].clone();
        self.wire(move |c| {
            c.initialize(Some(&pane));
            calls
                .into_iter()
                .map(|(tool, args)| (tool.to_string(), c.tool(tool, args)))
                .collect()
        })
    }
}

/// Every tool's answer carries the hostile text escaped, never raw: a tab's
/// label, another tab's scope claim, a lock's reason, file, branch and
/// commit names, a path echoed in an error, and the context resource.
#[test]
fn every_answer_carries_text_spyc_did_not_write_cleaned() {
    with_hostile(|h| {
        let repo = h.repo.display().to_string();
        let linked = h.linked.display().to_string();
        let mut answers = Vec::new();
        // The second tab's merging claim, which the first tab's calls meet.
        h.answers(
            1,
            vec![(
                "register_scope",
                json!({"paths": [HOSTILE], "intent": "merging", "pr": HOSTILE, "note": HOSTILE}),
            )],
        );
        answers.extend(h.answers(
            0,
            vec![
                ("get_spyc_context", json!({})),
                ("search_paths", json!({"query": ""})),
                ("search_content", json!({"pattern": "needle"})),
                ("git_status", json!({})),
                ("git_log", json!({})),
                ("claim_worktree", json!({"path": linked, "reason": HOSTILE})),
                ("list_worktrees", json!({})),
                (
                    "register_scope",
                    json!({"paths": [HOSTILE], "intent": "editing"}),
                ),
                ("list_scopes", json!({})),
                (
                    "wait_for_scope_clear",
                    json!({"paths": [HOSTILE], "timeout_ms": 1}),
                ),
                ("navigate_to", json!({"path": repo})),
                (
                    "get_file_content",
                    json!({"path": format!("missing {HOSTILE}")}),
                ),
                (
                    "open_worktree",
                    json!({"path": format!("{repo}/missing {HOSTILE}")}),
                ),
                (
                    "create_worktree",
                    json!({"branch": format!("{HOSTILE_NAME}2")}),
                ),
            ],
        ));
        let pane = h.panes[0].clone();
        let (resource, unknown) = h.wire(move |c| {
            c.initialize(Some(&pane));
            let read = c.call("resources/read", json!({"uri": "spyc://context"}));
            let text = read["result"]["contents"][0]["text"]
                .as_str()
                .unwrap_or_default();
            let context = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
            let unknown = c.call("resources/read", json!({"uri": HOSTILE}));
            (context, unknown["error"]["message"].clone())
        });
        answers.push(("resources/read".into(), resource));
        answers.push(("resources/read's error".into(), unknown));
        let faults: Vec<String> = answers
            .iter()
            .flat_map(|(tool, answer)| faults(tool, answer))
            .collect();
        assert!(faults.is_empty(), "{}", faults.join("\n"));
        // Stored as given: the scope claims and the tab's label.
        let claims = &h.app.state.scope_registry;
        assert!(
            claims.iter().all(|c| c.owner_label == HOSTILE),
            "{claims:?}"
        );
        assert_eq!(claims[0].note.as_deref(), Some(HOSTILE), "{claims:?}");
        let tabs = h.app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(
            tabs.tabs()[0]
                .info
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            HOSTILE,
            "the label is kept as given"
        );
    });
}
