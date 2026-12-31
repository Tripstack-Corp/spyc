//! `claim_worktree` and `release_worktree` between agents (#2858): a claim
//! never writes over another one, an agent that has the claim is told so,
//! and a release says whose claim it took away.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Barrier};

use super::*;
use crate::git::test_support::{fresh_repo, run_git};
use crate::mcp::test_support::Conn;
use crate::mcp_cmd::{McpRequest, McpResponse};

/// The one project [`fake_loop`] binds every connection to.
const PROJECT: &str = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6c";

/// Tabs the stand-in loop knows to be live, each an agent of its own.
const TABS: &[&str] = &[
    "tab-one",
    "tab-two",
    "tab-three",
    "tab-four",
    "tab-five",
    "tab-six",
    "tab-seven",
    "tab-eight",
];

/// A stand-in for the main loop: every tab in [`TABS`] is live in [`PROJECT`].
fn fake_loop() -> Sender<McpRequest> {
    let (tx, rx) = mpsc::channel::<McpRequest>();
    std::thread::spawn(move || {
        for McpRequest { command, reply, .. } in rx {
            let message = match &command {
                McpCommand::Bind { pane_id, .. } => {
                    let live = pane_id.as_deref().is_some_and(|p| TABS.contains(&p));
                    let owner = pane_id.as_ref().filter(|_| live);
                    json!({"pane": live, "owner": owner, "project": PROJECT}).to_string()
                }
                _ => "ok".into(),
            };
            let _ = reply.send(McpResponse::Ok { message });
        }
    });
    tx
}

/// A repo with one linked worktree, and the context file a server is started
/// with. The temp dir is returned to keep them.
fn a_worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = fresh_repo(tmp.path());
    run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "c1"]);
    let wt = crate::git::worktree::add(&repo, "feature", None).unwrap();
    let ctx = tmp.path().join("ctx.json");
    std::fs::write(&ctx, json!({ "cwd": repo }).to_string()).unwrap();
    (tmp, wt, ctx)
}

/// A connection over `ctx`, whose `initialize` names `tab` (or none).
fn agent(ctx: &Path, tx: &Sender<McpRequest>, tab: Option<&str>) -> Conn {
    let mut conn = Conn::open(ctx.to_path_buf(), tx.clone());
    conn.initialize(tab);
    conn
}

/// Whether the call was an error, and its text.
fn call(conn: &mut Conn, tool: &str, args: Value) -> (bool, String) {
    let resp = conn.call("tools/call", json!({"name": tool, "arguments": args}));
    let text = resp["result"]["content"][0]["text"].as_str();
    let text = text.unwrap_or_else(|| panic!("{resp}")).to_string();
    (resp["result"]["isError"] == true, text)
}

fn claim(conn: &mut Conn, wt: &Path, reason: &str) -> (bool, String) {
    call(
        conn,
        "claim_worktree",
        json!({"path": wt, "reason": reason}),
    )
}

#[test]
fn a_claim_on_a_tree_another_agent_claimed_is_refused_with_its_reason() {
    let (_tmp, wt, ctx) = a_worktree();
    let tx = fake_loop();
    let (mut first, mut second) = (
        agent(&ctx, &tx, Some("tab-one")),
        agent(&ctx, &tx, Some("tab-two")),
    );

    let (failed, said) = claim(&mut first, &wt, "agent A: merging");
    assert!(!failed, "{said}");
    let (failed, said) = claim(&mut second, &wt, "agent B: tidying");
    assert!(failed, "the second claim succeeded: {said}");
    assert!(said.contains("agent A: merging"), "{said}");
    assert!(said.contains("release_worktree"), "{said}");
    assert_eq!(
        crate::git::worktree::lock_reason(&wt).as_deref(),
        Some("agent A: merging"),
        "the first claim is still there"
    );
}

#[test]
fn an_agent_that_claims_its_own_tree_again_is_told_it_has_it() {
    let (_tmp, wt, ctx) = a_worktree();
    let tx = fake_loop();
    let mut first = agent(&ctx, &tx, Some("tab-one"));
    claim(&mut first, &wt, "agent A: merging");
    // Another connection from the same tab, as after the agent restarted.
    let mut again = agent(&ctx, &tx, Some("tab-one"));

    let (failed, said) = claim(&mut again, &wt, "agent A: again");
    assert!(!failed, "{said}");
    assert!(said.contains("already"), "{said}");
    assert!(said.contains("agent A: merging"), "{said}");
    assert_eq!(
        crate::git::worktree::lock_reason(&wt).as_deref(),
        Some("agent A: merging")
    );
}

/// A claim made by `git worktree lock`, and a connection tied to no tab: in
/// neither can spyc tell whose the claim is.
#[test]
fn a_claim_whose_owner_cant_be_known_is_refused_and_says_how_to_release() {
    let (_tmp, wt, ctx) = a_worktree();
    let tx = fake_loop();
    run_git(&wt, &["worktree", "lock", "--reason", "by hand", "."]);
    let mut known = agent(&ctx, &tx, Some("tab-one"));
    let (failed, said) = claim(&mut known, &wt, "agent A");
    assert!(failed, "a claim by git was written over: {said}");
    assert!(
        said.contains("by hand") && said.contains("release_worktree"),
        "{said}"
    );

    run_git(&wt, &["worktree", "unlock", "."]);
    claim(&mut known, &wt, "agent A: merging");
    let mut unknown = agent(&ctx, &tx, None);
    let (failed, said) = claim(&mut unknown, &wt, "who knows");
    assert!(
        failed,
        "a claim was taken by a connection with no tab: {said}"
    );
    assert!(said.contains("agent A: merging"), "{said}");
    assert!(said.contains("release_worktree"), "{said}");
}

/// Eight agents claim the same tree at the same moment: one has it.
#[test]
fn two_claims_at_the_same_moment_cannot_both_succeed() {
    let (_tmp, wt, ctx) = a_worktree();
    let tx = fake_loop();
    let start = Arc::new(Barrier::new(TABS.len()));
    // Every claim starts before any is waited for, or the barrier never opens.
    let mut claims = Vec::new();
    for tab in TABS {
        let mut conn = agent(&ctx, &tx, Some(tab));
        let (start, wt) = (Arc::clone(&start), wt.clone());
        claims.push(std::thread::spawn(move || {
            start.wait();
            claim(&mut conn, &wt, &format!("agent {tab}"))
        }));
    }
    let answers: Vec<_> = claims.into_iter().map(|c| c.join().unwrap()).collect();
    let won: Vec<_> = answers.iter().filter(|(failed, _)| !failed).collect();
    assert_eq!(won.len(), 1, "{answers:?}");
    let reason = crate::git::worktree::lock_reason(&wt).unwrap();
    assert!(
        won[0].1.contains(&reason),
        "{won:?} but the claim says {reason:?}"
    );
}

/// An agent that crashed leaves its claim: any other may take it away, and
/// is told whose it was and why.
#[test]
fn a_release_takes_anyones_claim_and_says_whose_and_why() {
    let (_tmp, wt, ctx) = a_worktree();
    let tx = fake_loop();
    let (mut first, mut second) = (
        agent(&ctx, &tx, Some("tab-one")),
        agent(&ctx, &tx, Some("tab-two")),
    );
    claim(&mut first, &wt, "agent A: merging");

    let (failed, said) = call(&mut second, "release_worktree", json!({"path": wt}));
    assert!(!failed, "{said}");
    assert!(said.contains("agent A: merging"), "{said}");
    assert!(said.contains("tab-one"), "it doesn't say whose: {said}");
    assert_eq!(crate::git::worktree::lock_reason(&wt), None);
    let (failed, said) = claim(&mut second, &wt, "agent B");
    assert!(!failed, "{said}");
}

/// The lock that says whose a claim is still reads as its reason alone to
/// `list_worktrees`, and `remove_worktree` still refuses it.
#[test]
fn a_claim_still_reads_as_its_reason_to_the_listing_and_the_removal() {
    let (_tmp, wt, ctx) = a_worktree();
    let tx = fake_loop();
    let mut first = agent(&ctx, &tx, Some("tab-one"));
    claim(&mut first, &wt, "agent A: merging");

    let list: Value = serde_json::from_str(&readers::list_worktrees_json(&ctx, None)).unwrap();
    let row = (list.as_array().unwrap().iter()).find(|e| e["branch"] == "feature");
    let row = row.expect("the worktree is listed");
    assert_eq!(row["lock_reason"], "agent A: merging", "{row}");
    let refused = crate::git::worktree::remove(&wt).expect_err("a claimed tree is removed");
    assert!(
        refused.to_string().contains("agent A: merging"),
        "{refused}"
    );
    assert!(!refused.to_string().contains("tab-one"), "{refused}");
}
